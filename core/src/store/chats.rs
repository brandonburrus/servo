//! The folders of chats: sessions that belong to no project ([ADR-0108]).
//!
//! A chat works in `app/chats/<session id>/` in the home of Servo, so the path of a session's
//! folder says whether it is one, and whose. What a command writes there can never be config,
//! since nothing is read from it as a project's.
//!
//! [ADR-0108]: https://github.com/brandonburrus/servo/blob/main/spec/adr/0108-a-chat-is-a-session-in-a-folder-of-its-own.md

use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _, symlink};

use servo_agent_sdk::CHATS_DIR;

use super::*;

/// The folder of all chats in the home of Servo, as a session's folder is spelled.
#[must_use]
pub fn chats_folder(home: &Path) -> PathBuf {
    let folder = home.join(CHATS_DIR);
    fs::canonicalize(&folder).unwrap_or_else(|_| match fs::canonicalize(home) {
        Ok(home) => home.join(CHATS_DIR),
        Err(_) => folder,
    })
}

/// Whether `folder` is that of a chat, in one, or the folder of all chats. No project is there.
#[must_use]
pub fn is_in_chats(home: &Path, folder: &Path) -> bool {
    let chats = chats_folder(home);
    folder.starts_with(&chats)
        || folder.starts_with(home.join(CHATS_DIR))
        || fs::canonicalize(folder).is_ok_and(|folder| folder.starts_with(&chats))
}

/// Whether the session `id` that works in `folder` is a chat.
#[must_use]
pub fn is_chat(folder: &str, id: &SessionId) -> bool {
    Path::new(folder).ends_with(Path::new(CHATS_DIR).join(id.as_str()))
}

/// The folder of a chat that is being started. It goes with this, unless a session has it.
#[derive(Debug)]
pub struct NewChat {
    id: SessionId,
    folder: PathBuf,
    is_kept: bool,
}

impl NewChat {
    /// Where the chat works.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    fn keep(mut self) {
        self.is_kept = true;
    }
}

impl Drop for NewChat {
    fn drop(&mut self) {
        if !self.is_kept {
            let _ = remove_tree(&self.folder);
        }
    }
}

impl SessionStore {
    /// Where the chat `id` works, or did.
    pub(crate) fn chat_folder(&self, id: &SessionId) -> Option<PathBuf> {
        validate_id(id).ok()?;
        Some(chats_folder(self.root.parent()?).join(id.as_str()))
    }

    /// Make the empty folder of a new chat.
    ///
    /// # Errors
    ///
    /// The home of Servo cannot be written to, or the folders of chats are not the owner's.
    pub fn new_chat(&self) -> Result<NewChat, StoreError> {
        self.new_chat_of(crate::id::new_session_id())
    }

    fn new_chat_of(&self, id: SessionId) -> Result<NewChat, StoreError> {
        let folder = self
            .chat_folder(&id)
            .ok_or_else(|| StoreError::NotFound(id.clone()))?;
        if let Some(chats) = folder.parent() {
            ensure_private_dir(chats).map_err(|error| StoreError::io(chats, error))?;
        }
        create_new_dir_private(&folder).map_err(|error| StoreError::io(&folder, error))?;
        Ok(NewChat {
            id,
            folder,
            is_kept: false,
        })
    }

    /// Make the session of `chat`, which works in its folder whatever `new` says.
    ///
    /// # Errors
    ///
    /// As [`create`](Self::create). The folder is gone then.
    pub fn create_chat(
        &self,
        chat: NewChat,
        new: NewSession,
        unsaved: bool,
    ) -> Result<OpenSession, StoreError> {
        let id = chat.id.clone();
        let new = NewSession {
            cwd: chat.folder.display().to_string(),
            ..new
        };
        let made = self.create_under(id.clone(), new, None, unsaved.then_some(id))?;
        // From here on it goes with the session.
        chat.keep();
        Ok(made)
    }

    /// Give the fork `id` of a chat a folder with a copy of the files in `from`, which is that
    /// chat's. It goes with the fork.
    ///
    /// # Errors
    ///
    /// A file cannot be copied, and nothing is left of it.
    pub fn fork_chat(&self, id: &SessionId, from: &Path) -> Result<PathBuf, StoreError> {
        let chat = self.new_chat_of(id.clone())?;
        copy_files(from, &chat.folder)?;
        let folder = chat.folder.clone();
        chat.keep();
        Ok(folder)
    }

    /// What the files of the chat `id` take, or nothing for a session that is none.
    pub(crate) fn chat_space(&self, id: &SessionId) -> io::Result<u64> {
        match self.chat_folder(id) {
            Some(folder) => crate::storage::space(&folder),
            None => Ok(0),
        }
    }

    /// Remove the folder of the chat `id`. One that is gone is no error.
    ///
    /// # Errors
    ///
    /// Something in it cannot be removed.
    pub fn remove_chat_folder(&self, id: &SessionId) -> Result<(), StoreError> {
        let Some(folder) = self.chat_folder(id) else {
            return Ok(());
        };
        remove_tree(&folder).map_err(|error| StoreError::io(&folder, error))
    }
}

/// Copy what is in the folder `from` to the folder `to`, which is there. A link is copied as a
/// link, and what is neither a file nor a folder is left out.
///
/// # Errors
///
/// Something cannot be read or written, or is in the way.
pub fn copy_files(from: &Path, to: &Path) -> Result<(), StoreError> {
    for entry in fs::read_dir(from).map_err(|error| StoreError::io(from, error))? {
        let entry = entry.map_err(|error| StoreError::io(from, error))?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry
            .file_type()
            .map_err(|error| StoreError::io(&source, error))?;
        if kind.is_dir() {
            create_new_dir_private(&target).map_err(|error| StoreError::io(&target, error))?;
            copy_files(&source, &target)?;
            // Last, since it may forget the right to write to it.
            let meta = fs::symlink_metadata(&source);
            meta.and_then(|meta| fs::set_permissions(&target, meta.permissions()))
                .map_err(|error| StoreError::io(&target, error))?;
        } else if kind.is_symlink() {
            fs::read_link(&source)
                .and_then(|leads_to| symlink(leads_to, &target))
                .map_err(|error| StoreError::io(&target, error))?;
        } else if kind.is_file() {
            copy_file(&source, &target)?;
        }
    }
    Ok(())
}

fn copy_file(from: &Path, to: &Path) -> Result<(), StoreError> {
    // A command can put a link or a pipe there after the folder was read.
    let flags = nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK;
    let mut source = OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(from)
        .map_err(|error| StoreError::io(from, error))?;
    let meta = source
        .metadata()
        .map_err(|error| StoreError::io(from, error))?;
    if !meta.is_file() {
        return Ok(());
    }
    let copied = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)
        .and_then(|mut target| {
            io::copy(&mut source, &mut target)?;
            let mode = meta.permissions().mode() & 0o777;
            target.set_permissions(fs::Permissions::from_mode(mode))
        });
    copied.map_err(|error| StoreError::io(to, error))
}
