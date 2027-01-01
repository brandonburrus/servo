//! What the owner decides about a suggestion, from the terminal or from an app.

use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::rpc::SuggestionPlace;

use crate::branch::{self, Made, Opened, Repository, To};
use crate::kept::now;
use crate::page::Redact;
use crate::pass::Reflection;
use crate::pull::{self, Accepted, Words};
use crate::suggest::{Does, Draft, Maker, State, Suggestion, says};

/// What is said when what was shown is not what is there.
pub(crate) const CHANGED: &str = "It changed meanwhile. Read it once more";
/// The folder in the plugin's own where commits are made.
const SCRATCH: &str = "commits";

type Said<T> = Result<T, String>;

impl Suggestion {
    /// The branch that it went to, and its pull request.
    pub(crate) fn branch(&self) -> Option<(&str, Option<&Opened>)> {
        match &self.made {
            Some(Made::Branch { name, pull, .. }) => Some((name, pull.as_ref())),
            _ => None,
        }
    }

    /// Whether the change that it led to can be taken back, as far as its own notes say.
    pub(crate) fn can_undo(&self) -> bool {
        match &self.made {
            Some(Made::Branch { pull, .. }) => pull.is_none(),
            Some(Made::Files { edits }) => !edits.is_empty(),
            None => false,
        }
    }
}

impl Reflection {
    /// The git repository of the project, when it has one.
    pub(crate) fn repository(&self) -> Option<Repository> {
        self.look_for_repository().ok().flatten()
    }

    /// The same, where it matters whether there is none or it cannot be read.
    pub(crate) fn look_for_repository(&self) -> Said<Option<Repository>> {
        let scratch = self.kept.folder().join(SCRATCH);
        match &self.root {
            Some(root) => Repository::at(root, &scratch),
            None => Ok(None),
        }
    }

    /// What a new branch with what `does` does is called. `None` for what is in no file of the
    /// project, and without git. It runs git.
    pub(crate) fn new_branch(&self, does: &Does) -> Option<String> {
        let repository = self.repository();
        let repository = repository.filter(|_| !matches!(does, Does::Correct(_)))?;
        repository.free(&title(does)).ok()
    }

    /// The branch that the last accepted suggestion went to, while there is no pull request for
    /// it and another one can go there. It runs git.
    pub(crate) fn last_branch(&self) -> Option<String> {
        let there = self.suggestions();
        let accepted = there.iter().filter(|one| one.state == State::Accepted);
        let last = accepted
            .filter(|one| one.branch().is_some())
            .max_by_key(|one| one.decided)?;
        let (name, _) = last.branch()?;
        let of_it = there.iter().filter_map(Suggestion::branch);
        let is_open = of_it
            .into_iter()
            .all(|(one, pull)| one != name || pull.is_none());
        let repository = self.repository()?;
        (is_open && repository.takes_more(name)).then(|| name.to_owned())
    }

    /// Make the change `draft` of `suggestion` where `to` says, and note that.
    pub(crate) async fn accept(
        self: &Arc<Self>,
        maker: &Maker,
        suggestion: &Suggestion,
        draft: &Draft,
        to: SuggestionPlace,
    ) -> Said<Made> {
        let does = &suggestion.does;
        let made = match to {
            SuggestionPlace::OpenFiles => match maker.make(does, draft).await? {
                true => Made::Files {
                    edits: draft.edits(),
                },
                false => return Err(CHANGED.to_owned()),
            },
            _ => {
                if maker.draft(does).await != *draft {
                    return Err(CHANGED.to_owned());
                }
                let (own, does) = (Arc::clone(self), does.clone());
                let (edits, is_new) = (draft.edits(), to == SuggestionPlace::NewBranch);
                let add = move || own.commit(&does, &edits, is_new);
                let added = tokio::task::spawn_blocking(add).await;
                let (name, commit) = added.map_err(|error| error.to_string())??;
                let pull = None;
                Made::Branch { name, commit, pull }
            }
        };
        let noted = self.note(suggestion, State::Accepted, Some(made.clone()));
        if let Err(why) = noted.await {
            // Somebody decided on it meanwhile, so nothing of this one stays.
            self.unmake(maker, suggestion, &made).await?;
            return Err(why);
        }
        Ok(made)
    }

    fn commit(
        &self,
        does: &Does,
        edits: &[crate::suggest::Edit],
        is_new: bool,
    ) -> Said<(String, String)> {
        let repository = self.repository();
        let repository = repository.ok_or("The project is not in git, so it has no branches")?;
        let root = self.root.as_deref().ok_or("There is no project here")?;
        let last = self.last_branch().filter(|_| !is_new);
        let to = match (&last, is_new) {
            (Some(last), _) => To::Last(last),
            (None, true) => To::New,
            (None, false) => return Err("Your last branch takes no more. Use a new one".to_owned()),
        };
        let message = format!(
            "{}\n\n{}",
            branch::subject(does, edits, root),
            branch::body(does)
        );
        repository.add(to, &title(does), edits, &message)
    }

    /// Note that `suggestion` stands as `state`, and where it went.
    pub(crate) async fn note(
        &self,
        suggestion: &Suggestion,
        state: State,
        made: Option<Made>,
    ) -> Said<()> {
        let kept = self.kept.change_suggestions(&self.project, |there| {
            let as_it_was = |one: &Suggestion| {
                one.id == suggestion.id
                    && one.does == suggestion.does
                    && one.state == suggestion.state
            };
            let Some(at) = there.iter().position(as_it_was) else {
                return false;
            };
            if made.is_some() {
                // What files said before is long, and only the last change can be undone.
                for one in there.iter_mut() {
                    if let Some(Made::Files { edits }) = &mut one.made {
                        edits.clear();
                    }
                }
            }
            let one = &mut there[at];
            one.state = state;
            one.decided = (state == State::Accepted).then(now);
            one.made = made;
            true
        });
        match kept.await {
            Ok(true) => Ok(()),
            Ok(false) => Err(CHANGED.to_owned()),
            Err(error) => Err(format!(
                "What you decided could not be written down: {error}"
            )),
        }
    }

    /// Take back what the owner decided about `suggestion`, with the change that it made.
    pub(crate) async fn take_back(
        self: &Arc<Self>,
        maker: &Maker,
        suggestion: &Suggestion,
    ) -> Said<()> {
        match (&suggestion.state, &suggestion.made) {
            (State::Waits | State::Declined, _) => {}
            (State::Accepted, Some(Made::Branch { pull: Some(_), .. })) => {
                return Err("It is in a pull request already. Close that one instead".to_owned());
            }
            (State::Accepted, Some(made)) if suggestion.can_undo() => {
                self.unmake(maker, suggestion, made).await?;
            }
            (State::Accepted, _) => {
                return Err("Servo does not know any more what was there before".to_owned());
            }
        }
        self.note(suggestion, State::Waits, None).await
    }

    /// Take away what accepting `suggestion` made.
    async fn unmake(
        self: &Arc<Self>,
        maker: &Maker,
        suggestion: &Suggestion,
        made: &Made,
    ) -> Said<()> {
        match made {
            Made::Branch { name, commit, .. } => {
                let others = self.suggestions().into_iter();
                let mut others = others.filter(|one| one.id != suggestion.id);
                let is_last = !others.any(|one| one.branch().is_some_and(|(it, _)| it == name));
                let (own, name, commit) = (Arc::clone(self), name.clone(), commit.clone());
                let back = move || match own.repository() {
                    Some(repository) => repository.take_back(&name, &commit, is_last),
                    None => Err("The project is not in git any more".to_owned()),
                };
                let done = tokio::task::spawn_blocking(back).await;
                done.map_err(|error| error.to_string())?
            }
            Made::Files { edits } => match maker.restore(&suggestion.does, edits).await? {
                true => Ok(()),
                false => Err("The file was changed since, so it stays as it is".to_owned()),
            },
        }
    }

    /// Push the branch `name` and open a pull request for what was accepted there.
    pub(crate) async fn pull(&self, name: &str, redact: &Redact) -> Said<Opened> {
        let there = self.suggestions();
        let on_it = |one: &&Suggestion| one.branch().is_some_and(|(it, _)| it == name);
        let on_it: Vec<&Suggestion> = there.iter().filter(on_it).collect();
        if on_it.is_empty() {
            return Err(format!("Nothing that you accepted is on {name}"));
        }
        if let Some(pull) = on_it.iter().find_map(|one| one.branch()?.1) {
            return Ok(pull.clone());
        }
        let github = self.github.get();
        let github = github.ok_or("The github plugin is off, so Servo cannot open one")?;
        let repository = self.repository();
        let repository = repository.ok_or("The project is not in git any more")?;
        let commits = on_it.iter().filter_map(|one| match &one.made {
            Some(Made::Branch { commit, .. }) => Some(commit.clone()),
            _ => None,
        });
        let accepted = Accepted {
            words: words(&on_it),
            commits: commits.collect(),
        };
        let opened = pull::open(&*github, &repository, name, &accepted, redact).await?;
        let kept = self.kept.change_suggestions(&self.project, |there| {
            for one in there.iter_mut() {
                if let Some(Made::Branch { name: it, pull, .. }) = &mut one.made
                    && it == name
                {
                    *pull = Some(opened.clone());
                }
            }
        });
        // It is there, whatever is noted of it.
        let _ = kept.await;
        Ok(opened)
    }
}

/// What the branch of what `does` does is called after.
fn title(does: &Does) -> String {
    match does {
        Does::Line { line, .. } => line.clone(),
        _ => says(does),
    }
}

/// The words of a pull request for `all`.
fn words(all: &[&Suggestion]) -> Words {
    let subject = |one: &Suggestion| branch::subject(&one.does, &[], "".as_ref());
    match all {
        [one] => Words {
            title: subject(one),
            body: branch::body(&one.does),
        },
        many => {
            let lines = many.iter().map(|one| {
                let body = branch::body(&one.does);
                match body.lines().next() {
                    Some(first) => format!("- {}: {first}", subject(one)),
                    None => format!("- {}", subject(one)),
                }
            });
            Words {
                title: match many.len() {
                    2 => format!("{}, and 1 more change", subject(many[0])),
                    count => format!("{}, and {} more changes", subject(many[0]), count - 1),
                },
                body: lines.collect::<Vec<_>>().join("\n"),
            }
        }
    }
}

#[cfg(test)]
mod tests;
