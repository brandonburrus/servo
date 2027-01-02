//! The skills of the owner and of a trusted project, by the rules of their agents.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_plugin_agents::hash_of;
use servo_agent_plugin_sdk::protocol::rpc::{
    DefinedSkills, DeleteSkill, ListSkills, ReadSkill, SkillText, SkillWritten, WriteSkill,
};
use servo_agent_plugin_sdk::{ConfigScope, EmptyResult, Error, ErrorCode, RpcError};
use servo_agent_plugin_skills as skills;

use super::agents::{Place, changed};
use super::workspaces::{Result, beside};
use super::{App, refusal};

const FOLDER: &str = "skills";
const FILE: &str = "SKILL.md";

pub(super) async fn list(app: Arc<App>, asked: ListSkills) -> Result<DefinedSkills> {
    beside(move || {
        let (config, editable) = app.defined_in(FOLDER, asked.cwd.as_deref())?;
        skills::defined(&config, &editable).map_err(refusal)
    })
    .await
}

pub(super) async fn read(app: Arc<App>, asked: ReadSkill) -> Result<SkillText> {
    beside(move || {
        let (config, editable) = app.defined_in(FOLDER, asked.cwd.as_deref())?;
        let found = skills::defined_at(&config, &editable, &asked.path).map_err(refusal)?;
        let (skill, text, instructions) = found.ok_or_else(|| missing(&asked.path))?;
        Ok(SkillText::new(skill, instructions, hash_of(&text)))
    })
    .await
}

pub(super) async fn write(app: Arc<App>, asked: WriteSkill) -> Result<SkillWritten> {
    beside(move || {
        let place = app.place(FOLDER, asked.scope, asked.cwd.as_deref())?;
        // Said first, since the name becomes part of a path.
        skills::written(None, &asked).map_err(unwritten)?;
        let dir = place.folder.join(&asked.name);
        let file = dir.join(FILE);
        let old = match std::fs::read_to_string(&file) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(refusal(Error::Other(format!(
                    "the skill could not be read: {error}"
                ))));
            }
        };
        if old.as_deref().map(hash_of) != asked.hash {
            return Err(changed(&file));
        }
        // They would be trusted with the skill, and nobody was asked about them.
        let is_taken = std::fs::read_dir(&dir).is_ok_and(|mut files| files.next().is_some());
        if asked.scope == ConfigScope::Project && old.is_none() && is_taken {
            return Err(RpcError::of(
                ErrorCode::Denied,
                format!("{} has other files in it", dir.display()),
                "choose another name, or move those files away",
            ));
        }
        let new = skills::written(old.as_deref(), &asked).map_err(unwritten)?;
        app.replace(&within(place, dir), &file, &old, Some(&new))?;
        Ok(SkillWritten::new(file, hash_of(&new)))
    })
    .await
}

pub(super) async fn delete(app: Arc<App>, asked: DeleteSkill) -> Result<EmptyResult> {
    beside(move || {
        let file = &asked.path;
        let dir = file.parent().unwrap_or(Path::new("")).to_path_buf();
        let is_in = |place: &Place| dir.parent() == Some(place.folder.as_path());
        let mut place = app.place(FOLDER, ConfigScope::User, None)?;
        if !is_in(&place) && asked.cwd.is_some() {
            place = app.place(FOLDER, ConfigScope::Project, asked.cwd.as_deref())?;
        }
        let is_plain = dir.file_name().is_some() && file.file_name().is_some_and(|it| it == FILE);
        if !is_in(&place) || !is_plain {
            return Err(RpcError::of(
                ErrorCode::Denied,
                format!("{} is no skill that an app can delete", file.display()),
                "delete it yourself, or name one that skills.list calls editable",
            ));
        }
        let old = std::fs::read_to_string(file).map_err(|_| missing(file))?;
        if hash_of(&old) != asked.hash {
            return Err(changed(file));
        }
        app.replace(&within(place, dir.clone()), file, &Some(old), None)?;
        // It stays when other files are in it.
        let _ = std::fs::remove_dir(&dir);
        Ok(EmptyResult::new())
    })
    .await
}

/// `place` with the folder of the skill itself, which may not be a link either.
fn within(mut place: Place, dir: PathBuf) -> Place {
    place.inside.push(dir);
    place
}

fn unwritten(problem: String) -> RpcError {
    refusal(Error::Invalid(format!(
        "the skill was not written: {problem}"
    )))
}

fn missing(file: &Path) -> RpcError {
    RpcError::of(
        ErrorCode::NotFound,
        format!("{} is no skill here", file.display()),
        "list the skills again",
    )
}
