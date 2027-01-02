//! The projects that an app groups sessions by, and the files in them.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::Warning;

/// List the projects that the owner has worked in.
///
/// After this the app hears of each [`WorkspacesChanged`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListWorkspaces {}

/// The projects, the one that was last worked in first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Workspaces {
    pub workspaces: Vec<Workspace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
}

impl Workspaces {
    #[must_use]
    pub fn new(workspaces: Vec<Workspace>) -> Self {
        Self {
            workspaces,
            warnings: Vec::new(),
        }
    }

    with_fields!(with_warnings => warnings: Vec<Warning>);
}

/// A repository or a folder with what its owner calls it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Workspace {
    /// The main checkout of the repository, or the folder where there is none.
    pub root: PathBuf,
    /// What its owner calls it, or the name of the folder.
    pub name: String,
    /// The name of an icon that an app has. One that it does not know is the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// The name of a color, as for `icon`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Whether the owner has trusted it. What has changed there since is still asked about
    /// when a session is opened.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trusted: bool,
    /// Whether the folder is gone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
}

impl Workspace {
    #[must_use]
    pub fn new(root: PathBuf, name: impl Into<String>) -> Self {
        Self {
            root,
            name: name.into(),
            icon: None,
            color: None,
            trusted: false,
            missing: false,
        }
    }

    with_fields!(
        with_icon => icon: Option<String>,
        with_color => color: Option<String>,
        with_trusted => trusted: bool,
        with_missing => missing: bool,
    );
}

/// Find the pull request of each branch of a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListPulls {
    /// As [`Workspace::root`] has it, or a worktree of one.
    pub root: PathBuf,
    /// Ask GitHub now, and do not take what it said within the last 5 minutes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refresh: bool,
}

impl ListPulls {
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            refresh: false,
        }
    }

    with_fields!(with_refresh => refresh: bool);
}

/// Find the issues and pull requests that finish a number, as `complete` does in a session, for
/// a message that starts one. It answers at once with what is known: an app asks again while
/// `reading` says that more is on its way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FindReferences {
    /// As [`Workspace::root`] has it, or a worktree of one.
    pub root: PathBuf,
    /// The digits typed after the `#`.
    pub typed: String,
}

impl FindReferences {
    #[must_use]
    pub fn new(root: PathBuf, typed: impl Into<String>) -> Self {
        Self {
            root,
            typed: typed.into(),
        }
    }
}

/// The pull requests of a project's branches, as they were at most 5 minutes ago.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BranchPulls {
    /// `owner/name`, once the project is known to have a repository on GitHub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// The newest one of each branch, by the name of the branch.
    pub pulls: Vec<BranchPull>,
    /// Why there are none to show, when that is not because there are none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<NoPulls>,
    /// What went wrong, when `why` is `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl BranchPulls {
    #[must_use]
    pub fn new(pulls: Vec<BranchPull>) -> Self {
        Self {
            pulls,
            ..Self::default()
        }
    }

    /// None, because of `why`.
    #[must_use]
    pub fn none(why: NoPulls) -> Self {
        Self {
            why: Some(why),
            ..Self::default()
        }
    }

    with_fields!(
        with_repository => repository: Option<String>,
        with_reason => reason: Option<String>,
    );
}

/// A branch's pull request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BranchPull {
    pub branch: String,
    pub number: u64,
    /// On one line. Whoever opened the pull request wrote it.
    pub title: String,
    pub state: PullState,
    /// The page of it at the host of the repository.
    pub url: String,
}

impl BranchPull {
    #[must_use]
    pub fn new(branch: String, number: u64, title: String, state: PullState, url: String) -> Self {
        Self {
            branch,
            number,
            title,
            state,
            url,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PullState {
    Draft,
    Open,
    Merged,
    Closed,
    /// One that this build does not know.
    #[default]
    #[serde(other)]
    Other,
}

/// Why a project's pull requests are not shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NoPulls {
    /// The `github` plugin is off there.
    Off,
    /// The owner has not trusted the project, whose files say which repository is asked.
    Untrusted,
    /// It has no repository on GitHub.
    NoRepository,
    /// Nobody is signed in to GitHub.
    SignedOut,
    /// GitHub does not show the repository to this sign-in, or it is gone.
    NotVisible,
    /// Something else, or a reason that this build does not know.
    #[serde(other)]
    Failed,
}

/// Change what a project is called and how it is shown. What is left out stays as it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SetWorkspace {
    /// As [`Workspace::root`] has it.
    pub root: PathBuf,
    /// At most 80 characters. An empty one goes back to the name of the folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// At most 40 letters, digits, `.`, and `-`. An empty one goes back to the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// As for `icon`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Whether it and its sessions are left out of the lists, which ends when a session is
    /// started there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
}

impl SetWorkspace {
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            name: None,
            icon: None,
            color: None,
            hidden: None,
        }
    }

    with_fields!(
        with_name => name: Option<String>,
        with_icon => icon: Option<String>,
        with_color => color: Option<String>,
        with_hidden => hidden: Option<bool>,
    );
}

/// Make the folder of a new project, which is trusted, since nothing is in it.
///
/// Refused with `exists` when something is at `path`. The folder it is made in has to be
/// there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CreateWorkspace {
    pub path: PathBuf,
    /// As [`SetWorkspace::name`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Whether to make it a git repository, which has no commit yet.
    #[serde(default)]
    pub git: bool,
}

impl CreateWorkspace {
    #[must_use]
    pub fn new(path: PathBuf, git: bool) -> Self {
        Self {
            path,
            name: None,
            git,
        }
    }

    with_fields!(with_name => name: Option<String>);
}

/// A folder that the calls about files take from here on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FolderRoot {
    /// The folder as it really is, with every link followed.
    pub root: PathBuf,
}

impl FolderRoot {
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
}

/// Something about the projects changed, here or in another process: list them again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkspacesChanged {}

impl WorkspacesChanged {
    #[must_use]
    pub fn new() -> Self {
        Self {}
    }
}

/// List the folders in one, for an owner who looks for a project and an app that cannot show
/// the dialog of the system.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListFolders {
    /// Left out, the projects and the home folder are listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

impl ListFolders {
    #[must_use]
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { path }
    }
}

/// Folders, without hidden ones and without any file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FolderList {
    pub folders: Vec<ListedFolder>,
    /// Whether there are more than the 1,000 that are listed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

impl FolderList {
    #[must_use]
    pub fn new(folders: Vec<ListedFolder>, more: bool) -> Self {
        Self { folders, more }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListedFolder {
    pub path: PathBuf,
    /// Whether a git repository starts there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub repository: bool,
}

impl ListedFolder {
    #[must_use]
    pub fn new(path: PathBuf, repository: bool) -> Self {
        Self { path, repository }
    }
}

/// Let the calls about files read the folder at `path`, which the owner chose in the app.
///
/// A project of [`Workspaces`] and the worktrees of one need none of this.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OpenFolder {
    pub path: PathBuf,
}

impl OpenFolder {
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

/// List one folder of a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListFiles {
    /// A [`Workspace::root`], one of its worktrees, or a [`FolderRoot::root`].
    pub root: PathBuf,
    /// The folder, from `root` on and with `/` between its names. Empty for `root` itself.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// The name that the page before this one ended with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

impl ListFiles {
    #[must_use]
    pub fn new(root: PathBuf, path: impl Into<String>) -> Self {
        Self {
            root,
            path: path.into(),
            after: None,
        }
    }

    with_fields!(with_after => after: Option<String>);
}

/// What is in a folder: folders first, and at most 1,000 in one answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FileList {
    pub entries: Vec<FileEntry>,
    /// Whether others come after these.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

impl FileList {
    #[must_use]
    pub fn new(entries: Vec<FileEntry>, more: bool) -> Self {
        Self { entries, more }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FileEntry {
    pub name: String,
    pub kind: EntryKind,
    /// How large a file is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// Whether git ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignored: bool,
    /// Whether it is one of those that Servo keeps from being read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub denied: bool,
}

impl FileEntry {
    #[must_use]
    pub fn new(name: impl Into<String>, kind: EntryKind) -> Self {
        Self {
            name: name.into(),
            kind,
            bytes: None,
            ignored: false,
            denied: false,
        }
    }

    with_fields!(
        with_bytes => bytes: Option<u64>,
        with_ignored => ignored: bool,
        with_denied => denied: bool,
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum EntryKind {
    Folder,
    File,
    /// It is not followed, wherever it leads.
    Link,
    /// Something else, such as a socket, or a kind that this build does not know.
    #[serde(other)]
    Other,
}

/// Find files and folders of a project by their names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FindFiles {
    /// As [`ListFiles::root`].
    pub root: PathBuf,
    pub text: String,
    /// Find files alone, hidden ones too, first by their own names and then by those of
    /// their folders.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_name: bool,
    /// Also find what git ignores, after the rest.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignored: bool,
}

impl FindFiles {
    #[must_use]
    pub fn new(root: PathBuf, text: impl Into<String>) -> Self {
        Self {
            root,
            text: text.into(),
            by_name: false,
            ignored: false,
        }
    }

    with_fields!(with_by_name => by_name: bool, with_ignored => ignored: bool);
}

/// Paths, from the root of the project on, the best match first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FoundFiles {
    /// At most 100, each folder with a `/` at its end. What is hidden or ignored is only
    /// among them when asked for, and in a very large project not every file is looked at.
    pub paths: Vec<String>,
    /// Those of `paths` that git ignores.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignored: Vec<String>,
}

impl FoundFiles {
    #[must_use]
    pub fn new(paths: Vec<String>) -> Self {
        Self {
            paths,
            ignored: Vec::new(),
        }
    }

    with_fields!(with_ignored => ignored: Vec<String>);
}

/// Read a file of a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadFile {
    /// As [`ListFiles::root`].
    pub root: PathBuf,
    /// As [`ListFiles::path`].
    pub path: String,
}

impl ReadFile {
    #[must_use]
    pub fn new(root: PathBuf, path: impl Into<String>) -> Self {
        Self {
            root,
            path: path.into(),
        }
    }
}

/// Read a stretch of a file of a project, whatever is in it and however large it is, so that
/// an app can show a part of it or put it together.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadFilePart {
    /// As [`ListFiles::root`].
    pub root: PathBuf,
    /// As [`ListFiles::path`].
    pub path: String,
    /// Where to start, in bytes.
    #[serde(default)]
    pub offset: u64,
    /// How many bytes to read, at most 2 MiB, which it also is when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    /// The [`FilePart::version`] of the parts before this one. A file that is another one by
    /// now is refused as `changed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl ReadFilePart {
    #[must_use]
    pub fn new(root: PathBuf, path: impl Into<String>, offset: u64) -> Self {
        Self {
            root,
            path: path.into(),
            offset,
            limit: None,
            version: None,
        }
    }

    with_fields!(with_limit => limit: Option<u64>, with_version => version: Option<String>);
}

/// A stretch of a file of a project.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FilePart {
    /// Base64 of this part alone. It is empty from the end of the file on.
    pub data_b64: String,
    /// How many bytes the whole file has.
    pub bytes: u64,
    /// Another one once the file changes. It says nothing else.
    pub version: String,
}

impl FilePart {
    #[must_use]
    pub fn new(data_b64: impl Into<String>, bytes: u64, version: impl Into<String>) -> Self {
        Self {
            data_b64: data_b64.into(),
            bytes,
            version: version.into(),
        }
    }
}

/// Prints the sizes, never what is in the file.
impl std::fmt::Debug for FilePart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilePart")
            .field("data_b64", &self.data_b64.len())
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

/// Save a text that the owner edited in an app.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WriteFile {
    /// As [`ListFiles::root`].
    pub root: PathBuf,
    /// As [`ListFiles::path`].
    pub path: String,
    /// All of the text, at most 4 MiB.
    pub text: String,
    /// The [`FileContent::sha256`] of what the owner edited. A file that is another one by now is
    /// left as it is. Without it there may be no file yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

impl WriteFile {
    #[must_use]
    pub fn new(root: PathBuf, path: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            root,
            path: path.into(),
            text: text.into(),
            sha256: None,
        }
    }

    with_fields!(with_sha256 => sha256: Option<String>);
}

/// Prints the size of the text, never what is in it.
impl std::fmt::Debug for WriteFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteFile")
            .field("path", &self.path)
            .field("bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

/// A file that was saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WrittenFile {
    /// As [`FileContent::sha256`], for the next time that it is saved.
    pub sha256: String,
}

impl WrittenFile {
    #[must_use]
    pub fn new(sha256: impl Into<String>) -> Self {
        Self {
            sha256: sha256.into(),
        }
    }
}

/// Read a file that the owner attaches to a message, from wherever they have it. What Servo
/// keeps from being read is refused, and so is what no message can carry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AttachFile {
    /// The folder that the session works in, or that a new one would.
    pub folder: PathBuf,
    /// The file: absolute, from `~/` on, or from `folder` on.
    pub path: String,
}

impl AttachFile {
    #[must_use]
    pub fn new(folder: PathBuf, path: impl Into<String>) -> Self {
        Self {
            folder,
            path: path.into(),
        }
    }
}

/// A file that a message can carry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FileToAttach {
    pub name: String,
    /// Where it is: from the folder on, or absolute for one outside of it.
    pub path: String,
    /// A text, which a message names with an `@`. All others, a PDF and a recording among them,
    /// have their `media_type` and `data_b64`, to upload.
    pub content: FileContent,
}

impl FileToAttach {
    #[must_use]
    pub fn new(name: impl Into<String>, path: impl Into<String>, content: FileContent) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
            content,
        }
    }
}

/// What is in a file, when an app can show it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FileContent {
    pub kind: ContentKind,
    pub bytes: u64,
    /// All of it, for a [`ContentKind::Text`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// How many lines the text has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<u64>,
    /// The hash of its bytes in lower-case hex, for a text or a picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Such as `image/png`, for a [`ContentKind::Picture`] and every file to upload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// Base64 of a [`ContentKind::Picture`] and every file to upload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_b64: Option<String>,
}

impl FileContent {
    #[must_use]
    pub fn new(kind: ContentKind, bytes: u64) -> Self {
        Self {
            kind,
            bytes,
            text: None,
            lines: None,
            sha256: None,
            media_type: None,
            data_b64: None,
        }
    }

    with_fields!(
        with_text => text: Option<String>,
        with_lines => lines: Option<u64>,
        with_sha256 => sha256: Option<String>,
        with_media_type => media_type: Option<String>,
        with_data => data_b64: Option<String>,
    );
}

/// Prints what kind it is and the size, never what is in it.
impl std::fmt::Debug for FileContent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileContent")
            .field("kind", &self.kind)
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ContentKind {
    Text,
    Picture,
    /// It has more than the 4 MiB of a text or the 32 MiB of a picture that are read.
    Large,
    /// Neither text nor a picture, or a kind that this build does not know.
    #[serde(other)]
    Other,
}

/// Be told when files of a project change. Each of these takes the place of the last.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WatchFiles {
    /// As [`ListFiles::root`].
    pub root: PathBuf,
    /// The folders and files, as [`ListFiles::path`], at most 200. None ends the watch. A
    /// folder changes when something in it is made, removed, or renamed.
    pub paths: Vec<String>,
}

impl WatchFiles {
    #[must_use]
    pub fn new(root: PathBuf, paths: Vec<String>) -> Self {
        Self { root, paths }
    }
}

/// These of the watched files and folders changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FilesChanged {
    pub root: PathBuf,
    pub paths: Vec<String>,
}

impl FilesChanged {
    #[must_use]
    pub fn new(root: PathBuf, paths: Vec<String>) -> Self {
        Self { root, paths }
    }
}
