//! The folder of a plan: read once, inside the sandbox, into a copy that no command can change.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::{RunLimits, SessionCtx, SpawnSpec};

use crate::parse::{self, Draft};
use crate::words::{SCRATCH, folder};

/// The file that is the plan.
pub(crate) const PLAN: &str = "plan.md";
/// The most bytes that it has. It stays in the model's context for as long as the plan runs.
const LONGEST: usize = 64 * 1024;
/// How many other files come with it, and the most bytes that all have.
const FILES: usize = 20;
const ALL: usize = 10 * 1024 * 1024;
const TIME: Duration = Duration::from_secs(10);

/// A file that comes with a plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct File {
    /// From the plan's folder, with `/`.
    pub(crate) name: String,
    pub(crate) bytes: u64,
    pub(crate) kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Markdown,
    Text,
    Picture { width: u32, height: u32 },
}

/// What a plan's folder had when it was proposed.
pub(crate) struct Taken {
    pub(crate) draft: Draft,
    pub(crate) files: Vec<File>,
}

/// Copy the folder of plan `id`, which is at `from`, to `to`, and read the plan in it.
///
/// # Errors
///
/// What the model has to change.
pub(crate) async fn take(
    ctx: &SessionCtx,
    id: u32,
    from: &Path,
    to: &Path,
) -> Result<Taken, String> {
    let names = names(ctx, id, from).await?;
    if !names.iter().any(|name| name == PLAN) {
        return Err(format!(
            "there is no plan.md in {}. `plan --help` has its form",
            folder(id)
        ));
    }
    if names.len() > FILES + 1 {
        return Err(format!(
            "{} has {} files beside plan.md, and at most {FILES} come with a plan",
            folder(id),
            names.len() - 1
        ));
    }
    let mut left = ALL;
    let mut read = Vec::with_capacity(names.len());
    for name in names {
        let most = if name == PLAN { LONGEST } else { left };
        let Some(bytes) = cat(ctx, from, &name, most).await? else {
            return Err(match name == PLAN {
                true => "plan.md is longer than 64 KiB. Move details to other files in its \
                         folder, and link to them"
                    .to_owned(),
                false => "the files of the plan are larger than 10 MiB together".to_owned(),
            });
        };
        left -= bytes.len().min(left);
        read.push((name, bytes));
    }
    let mut files = Vec::new();
    let mut whole = Vec::new();
    let mut draft = None;
    for (name, bytes) in read {
        let kind = kind(&name, &bytes)?;
        let bytes = match kind {
            Kind::Picture { .. } => bytes,
            Kind::Markdown | Kind::Text => {
                let text =
                    String::from_utf8(bytes).map_err(|_| format!("{name} is no text in UTF-8"))?;
                let text = ctx.redact(&text);
                if kind == Kind::Markdown {
                    stays_behind(ctx, id, &name, &text)?;
                }
                if name == PLAN {
                    draft = Some(parse::read(&text).map_err(|problem| {
                        format!("plan.md can't be read as a plan: {problem}")
                    })?);
                }
                text.into_bytes()
            }
        };
        if name != PLAN {
            files.push(File {
                name: name.clone(),
                bytes: bytes.len() as u64,
                kind,
            });
        }
        whole.push((name, bytes));
    }
    let draft = draft.ok_or("plan.md is not Markdown")?;
    keep(to, &whole).map_err(|error| format!("the plan couldn't be kept: {error}"))?;
    Ok(Taken { draft, files })
}

/// Write `whole` to a new folder.
fn keep(to: &Path, whole: &[(String, Vec<u8>)]) -> std::io::Result<()> {
    for (name, bytes) in whole {
        let file = to.join(name);
        files::private_dir(file.parent().unwrap_or(to))?;
        files::replace(&file, bytes)?;
    }
    Ok(())
}

/// Every file in the folder, sorted.
async fn names(ctx: &SessionCtx, id: u32, from: &Path) -> Result<Vec<String>, String> {
    let all = find(ctx, from, &["!", "-type", "d"]).await?;
    let plain = find(ctx, from, &["-type", "f"]).await?;
    if let Some(other) = all.iter().find(|name| !plain.contains(name)) {
        return Err(format!(
            "{other} in {} is a link or no file. Copy what it leads to there instead",
            folder(id)
        ));
    }
    Ok(plain)
}

async fn find(ctx: &SessionCtx, from: &Path, tests: &[&str]) -> Result<Vec<String>, String> {
    let mut spec = SpawnSpec::new("find", from);
    let args = [".", "-name", ".DS_Store", "-prune", "-o"];
    spec.args = args.iter().chain(tests).map(ToString::to_string).collect();
    spec.args.push("-print0".to_owned());
    let found = run(ctx, spec, 256 * 1024).await?;
    if found.cut {
        return Err("the plan's folder has too many files".to_owned());
    }
    let names = String::from_utf8(found.output)
        .map_err(|_| "a file in the plan's folder has a name that is no text".to_owned())?;
    let names = names.split('\0').filter(|name| !name.is_empty());
    let mut names: Vec<String> = names
        .map(|name| name.strip_prefix("./").unwrap_or(name).to_owned())
        .collect();
    names.sort();
    Ok(names)
}

/// What the file has, or `None` when that is more than `most` bytes.
async fn cat(
    ctx: &SessionCtx,
    from: &Path,
    name: &str,
    most: usize,
) -> Result<Option<Vec<u8>>, String> {
    let mut spec = SpawnSpec::new("cat", from);
    spec.args = vec![format!("./{name}")];
    let read = run(ctx, spec, most).await?;
    if !read.success() {
        return Err(format!("{name} can't be read"));
    }
    Ok((!read.cut).then_some(read.output))
}

/// The sandbox reads, so that a link which a command puts there in between leads nowhere that
/// a command can't read itself.
async fn run(
    ctx: &SessionCtx,
    mut spec: SpawnSpec,
    most: usize,
) -> Result<servo_agent_plugin_sdk::Finished, String> {
    spec.errors_apart = true;
    let confinement = ctx.confinement().ok_or("this session runs no commands")?;
    let ran = confinement
        .run_to_end(spec, RunLimits::new(TIME, most))
        .await;
    ran.map_err(|error| format!("the plan's folder can't be read: {error}"))
}

/// What `name` is, from its ending and its first bytes.
fn kind(name: &str, bytes: &[u8]) -> Result<Kind, String> {
    let ending = Path::new(name)
        .extension()
        .map(|ending| ending.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match ending.as_str() {
        "md" | "markdown" => return Ok(Kind::Markdown),
        "png" | "jpg" | "jpeg" | "gif" | "webp" => {
            let size = crate::picture::size(bytes);
            let (width, height) =
                size.ok_or_else(|| format!("{name} is no picture that can be shown"))?;
            return Ok(Kind::Picture { width, height });
        }
        "html" | "htm" => {}
        _ if !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok() => return Ok(Kind::Text),
        _ => {}
    }
    Err(format!(
        "{name} can't come with a plan. Markdown, other text, PNG, JPEG, GIF, and WebP can"
    ))
}

/// Refuse a text that names a path which doesn't go with the plan.
fn stays_behind(ctx: &SessionCtx, id: u32, name: &str, text: &str) -> Result<(), String> {
    let mut places = vec![
        format!("{SCRATCH}/"),
        "${SESSION}/scratch/".to_owned(),
        "$TMPDIR/".to_owned(),
        "${TMPDIR}/".to_owned(),
    ];
    if let Some(dir) = session_dir(ctx) {
        places.extend(["scratch", "tmp"].map(|sub| format!("{}/", dir.join(sub).display())));
    }
    let found = places
        .iter()
        .filter_map(|place| text.find(place.as_str()))
        .min();
    let Some(at) = found else {
        return Ok(());
    };
    let ends = |c: char| c.is_whitespace() || ")]>`\"',;".contains(c);
    let path = text[at..].split(ends).next().unwrap_or_default();
    let path = path.trim_end_matches(['.', ':']);
    Err(format!(
        "{name} names {path}, which doesn't go with the plan. Copy it to {} and name it there.",
        folder(id)
    ))
}

/// The folder of the session, which has those of its plans.
pub(crate) fn session_dir(ctx: &SessionCtx) -> Option<PathBuf> {
    ctx.session()?.dir()
}

#[cfg(test)]
mod tests;
