//! A pull request for a branch with accepted suggestions.
//!
//! Git never uses the network in a project, because commands can write its configuration. So
//! the commits are made again on GitHub, from what they say here, and the branch is only made
//! there when each came out as the same commit.

use jiff::Timestamp;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::{GitHubMethod, GitHubReader, GitHubRefusal, GitHubWriter};

use crate::branch::{Commit, Opened, Person, Repository};
use crate::page::Redact;

/// The words of a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Words {
    pub(crate) title: String,
    pub(crate) body: String,
}

/// What the owner accepted on a branch.
#[derive(Clone, Debug)]
pub(crate) struct Accepted {
    pub(crate) words: Words,
    pub(crate) commits: Vec<String>,
}

type Said<T> = Result<T, String>;

const DEFAULT: &str = "query($owner: String!, $name: String!) \
     { repository(owner: $owner, name: $name) { defaultBranchRef { name } } }";

fn refused(refusal: &GitHubRefusal) -> String {
    let says = |value: &Value| value.get("message")?.as_str().map(str::to_owned);
    let why = refusal.answer.as_ref().and_then(|answer| {
        let first = answer.pointer("/errors/0").and_then(says);
        first.or_else(|| says(answer))
    });
    match why {
        Some(why) => format!("GitHub refused it: {}", crate::line(&why, 300)),
        None => refusal.problem.to_string(),
    }
}

async fn post(writer: &dyn GitHubWriter, path: &str, body: Value) -> Said<Value> {
    let sent = writer.send(GitHubMethod::Post, path, body).await;
    sent.map_err(|refusal| refused(&refusal))
}

fn id_of(answer: &Value) -> Said<String> {
    let id = answer.get("sha").and_then(Value::as_str);
    id.map(str::to_owned).ok_or_else(unreadable)
}

fn unreadable() -> String {
    "GitHub gave an answer that Servo does not know".to_owned()
}

fn person(one: &Person) -> Said<Value> {
    let at = Timestamp::from_second(one.at).map_err(|error| error.to_string())?;
    Ok(json!({ "name": one.name, "email": one.email, "date": at.to_string() }))
}

/// Make `commit` on GitHub, which has what it follows.
async fn make(writer: &dyn GitHubWriter, commit: &Commit) -> Said<()> {
    let files = commit.files.iter().map(|(path, mode, text)| match text {
        Some(text) => json!({ "path": path, "mode": mode, "type": "blob", "content": text }),
        None => json!({ "path": path, "mode": mode, "type": "blob", "sha": null }),
    });
    let files: Vec<Value> = files.collect();
    let tree = json!({ "base_tree": commit.parents_tree, "tree": files });
    let tree = id_of(&post(writer, "git/trees", tree).await?)?;
    let wanted = json!({
        "message": commit.message,
        "tree": tree,
        "parents": [commit.parent],
        "author": person(&commit.author)?,
        "committer": person(&commit.committer)?,
    });
    match id_of(&post(writer, "git/commits", wanted).await?)? == commit.id {
        true => Ok(()),
        false => Err(
            "GitHub made another commit of it, so nothing was pushed. Push the branch yourself, \
             and then create the pull request"
                .to_owned(),
        ),
    }
}

/// Have GitHub take `branch`, when it does not have it, and open a pull request for it.
pub(crate) async fn open(
    reader: &dyn GitHubReader,
    repository: &Repository,
    branch: &str,
    accepted: &Accepted,
    redact: &Redact,
) -> Said<Opened> {
    let there = reader.repository().await;
    let there = there.ok_or("The project has no repository on GitHub that Servo can use")?;
    let writer = reader.owners_writer().await;
    let writer = writer.map_err(|problem| problem.to_string())?;
    let (own, name) = (repository.clone(), branch.to_owned());
    let read = tokio::task::spawn_blocking(move || (own.tip(&name), own.default_branch()));
    let (tip, into) = read.await.map_err(|error| error.to_string())?;
    let tip = tip?;
    let into = match into {
        Some(into) => into,
        None => {
            let about = reader.query(DEFAULT, None).await;
            let about = about.map_err(|problem| problem.to_string())?;
            let into = about.pointer("/repository/defaultBranchRef/name");
            let into = into.and_then(Value::as_str);
            into.map(str::to_owned).ok_or_else(unreadable)?
        }
    };
    let heads = reader
        .get(&format!("git/matching-refs/heads/{branch}"))
        .await;
    let heads = heads.map_err(|problem| problem.to_string())?;
    let named = format!("refs/heads/{branch}");
    let heads = heads.as_array().map(Vec::as_slice).unwrap_or_default();
    let head = heads.iter().find(|head| head["ref"] == named);
    match head.map(|head| head.pointer("/object/sha").and_then(Value::as_str)) {
        Some(Some(id)) if id == tip => {}
        Some(_) => {
            return Err(format!(
                "GitHub has another branch called {branch}. Push yours under another name"
            ));
        }
        None => {
            let (own, last) = (repository.clone(), tip.clone());
            let known = accepted.commits.clone();
            let read = tokio::task::spawn_blocking(move || own.to_push(&last, &known));
            let commits = read.await.map_err(|error| error.to_string())??;
            for text in commits.iter().flat_map(|it| [&it.added, &it.message]) {
                if redact(text) != *text {
                    return Err(
                        "There is something like a secret in it, so Servo does not push \
                                it. Look at the branch first"
                            .to_owned(),
                    );
                }
            }
            for commit in &commits {
                make(&*writer, commit).await?;
            }
            post(&*writer, "git/refs", json!({ "ref": named, "sha": tip })).await?;
            let (own, name) = (repository.clone(), branch.to_owned());
            let _ = tokio::task::spawn_blocking(move || own.is_pushed(&name, &tip)).await;
        }
    }
    let wanted = json!({
        "head": branch,
        "base": into,
        "title": accepted.words.title,
        "body": accepted.words.body,
    });
    let made = post(&*writer, "pulls", wanted).await?;
    let number = made.get("number").and_then(Value::as_u64);
    let number = number.ok_or_else(unreadable)?;
    Ok(Opened {
        number,
        url: there.pull_url(number),
    })
}

#[cfg(test)]
pub(crate) mod tests;
