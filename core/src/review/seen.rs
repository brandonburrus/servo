//! What a reviewer is shown, trimmed to what fits.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use servo_agent_sdk::{
    EarlierCommand, FlagEntry, OwnerRefusal, ReviewContext, ReviewPlace, ReviewRequest,
    ReviewedScript, Said, estimate_tokens,
};

use crate::config::AutoConfig;
use crate::plugins::RedactionBoundary;

/// The most a reviewer is sent. Jev's normal limit is 32,000, and it gets less
/// accurate as the content grows.
const MOST_TOKENS: u64 = 24_000;
/// The largest script whose text is shown.
const MOST_SCRIPT_BYTES: u64 = 32 * 1024;

/// Everything there is to show, before it is trimmed.
#[derive(Clone, Debug, Default)]
pub(crate) struct Seen {
    pub(crate) line: String,
    pub(crate) parts: Vec<String>,
    pub(crate) facts: Vec<String>,
    pub(crate) place: ReviewPlace,
    /// Oldest first, as are the two below.
    pub(crate) said: Vec<Said>,
    pub(crate) earlier: Vec<EarlierCommand>,
    pub(crate) refused: Vec<OwnerRefusal>,
    pub(crate) scripts: Vec<ReviewedScript>,
}

/// The room that is left, in tokens.
struct Room(u64);

impl Room {
    fn take(&mut self, text: &str) -> bool {
        // Some of it goes to what is written around the text.
        let size = estimate_tokens(text.len()) + 8;
        let fits = size <= self.0;
        if fits {
            self.0 -= size;
        }
        fits
    }
}

impl Seen {
    /// The request for a model that reads `window` tokens at once, or `None` when the
    /// line with the policy does not fit by itself.
    pub(crate) fn request(
        mut self,
        auto: &AutoConfig,
        window: Option<u64>,
        redaction: &RedactionBoundary,
    ) -> Option<ReviewRequest> {
        self.redact(redaction);
        // The questions and the answer need room as well.
        let most = window.map_or(MOST_TOKENS, |window| MOST_TOKENS.min(window / 4 * 3));
        let mut room = Room(most);
        let mut request = ReviewRequest::new(self.line);
        if !room.take(&request.line) {
            return None;
        }
        request.allow = auto.allow.iter().map(|entry| entry.text.clone()).collect();
        request.flag = auto
            .flag
            .iter()
            .map(|entry| FlagEntry::new(entry.text.clone(), entry.from_project))
            .collect();
        let policy = request.allow.iter();
        let policy = policy.chain(request.flag.iter().map(|entry| &entry.text));
        for text in policy
            .chain(&self.facts)
            .chain(self.refused.iter().map(|refused| &refused.line))
        {
            if !room.take(text) {
                return None;
            }
        }
        // The line alone, when it has many parts, says enough.
        if self.parts.iter().all(|part| room.take(part)) {
            request.parts = self.parts;
        }
        request.facts = self.facts;
        request.place = self.place;
        request.refused = self.refused;

        let all = self.said.len();
        request.said = newest(self.said, |said| {
            room.take(&said.text) && said.question.as_ref().is_none_or(|text| room.take(text))
        });
        let left = all - request.said.len();
        if left > 0 {
            request
                .left_out
                .push(format!("{left} earlier messages did not fit."));
        }
        if auto.context != ReviewContext::Minimal {
            let all = self.earlier.len();
            request.earlier = newest(self.earlier, |command| room.take(&command.line));
            let left = all - request.earlier.len();
            if left > 0 {
                request
                    .left_out
                    .push(format!("{left} earlier commands did not fit."));
            }
        }
        for script in self.scripts {
            if room.take(&script.text) {
                request.scripts.push(script);
            } else {
                request.left_out.push(format!(
                    "The text of the script {} did not fit.",
                    script.path
                ));
            }
        }
        Some(request)
    }

    fn redact(&mut self, redaction: &RedactionBoundary) {
        let Some(pass) = redaction.pass() else {
            return;
        };
        let texts = std::iter::once(&mut self.line)
            .chain(&mut self.parts)
            .chain(&mut self.facts)
            .chain(
                self.said
                    .iter_mut()
                    .flat_map(|said| std::iter::once(&mut said.text).chain(said.question.as_mut())),
            )
            .chain(self.earlier.iter_mut().map(|command| &mut command.line))
            .chain(self.refused.iter_mut().flat_map(|refused| {
                std::iter::once(&mut refused.line).chain(refused.reason.as_mut())
            }))
            .chain(
                self.scripts
                    .iter_mut()
                    .flat_map(|script| [&mut script.path, &mut script.text]),
            )
            .chain([&mut self.place.project, &mut self.place.dir])
            .chain(self.place.branch.as_mut());
        for text in texts {
            pass.text(text);
        }
    }
}

/// The newest of `all` that fit, oldest first.
fn newest<T>(all: Vec<T>, mut fits: impl FnMut(&T) -> bool) -> Vec<T> {
    let mut kept: Vec<T> = all.into_iter().rev().take_while(|one| fits(one)).collect();
    kept.reverse();
    kept
}

/// The text of each of `files` that is a script inside `project`.
pub(crate) fn read_scripts(files: &[PathBuf], project: &Path) -> Vec<ReviewedScript> {
    let Ok(project) = project.canonicalize() else {
        return Vec::new();
    };
    files
        .iter()
        .filter_map(|file| {
            let real = file.canonicalize().ok()?;
            let shown = real.strip_prefix(&project).ok()?.display().to_string();
            // Opening anything but a file, such as a pipe, could wait for ever.
            if !real.metadata().ok()?.is_file() {
                return None;
            }
            let mut bytes = Vec::new();
            std::fs::File::open(&real)
                .ok()?
                .take(MOST_SCRIPT_BYTES + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() as u64 > MOST_SCRIPT_BYTES || bytes.contains(&0) {
                return None;
            }
            Some(ReviewedScript::new(shown, String::from_utf8(bytes).ok()?))
        })
        .collect()
}

/// The branch checked out in `checkout`, read from its files so that nothing runs.
pub(crate) fn branch(checkout: &Path) -> Option<String> {
    let git = checkout.join(".git");
    let folder = if git.is_dir() {
        git
    } else {
        // A worktree has a file that says where its own is.
        let written = std::fs::read_to_string(&git).ok()?;
        checkout.join(written.trim().strip_prefix("gitdir:")?.trim())
    };
    let head = std::fs::read_to_string(folder.join("HEAD")).ok()?;
    Some(head.trim().strip_prefix("ref: refs/heads/")?.to_owned())
}
