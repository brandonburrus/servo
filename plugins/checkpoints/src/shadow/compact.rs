//! Keeping the shadow small: its own objects in one pack, and nothing that no restore
//! point holds.
//!
//! Git's `repack` would do for a repository that stands alone. This one borrows most of
//! what it holds, so `repack` either copies the whole checkout or leaves out each object
//! that the checkout has by now, and the checkout's own collection may delete that one
//! later. So the objects to pack are named here: the ones that are the shadow's own.

use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::{PRUNE_DUE, Shadow, io_refusal};
use crate::git::Refusal;

/// With fewer objects than this in files of their own, packing them is not worth the time
/// it adds to the end of a session.
const FEW: usize = 100;

/// A larger object stays in a file of its own. Git would compress it again to pack it,
/// which takes long and gains nothing.
const LARGE: u64 = 1024 * 1024;

/// An object in a file of its own.
struct Loose {
    id: String,
    bytes: u64,
}

/// The objects of the repository at `git_dir` that are in files of their own.
fn loose(git_dir: &Path) -> Vec<Loose> {
    let entries = |dir: &Path| fs::read_dir(dir).into_iter().flatten().flatten();
    entries(&git_dir.join("objects"))
        .filter_map(|folder| Some((folder.path(), folder.file_name().into_string().ok()?)))
        .filter(|(_, start)| start.len() == 2)
        .flat_map(|(folder, start)| entries(&folder).map(move |file| (file, start.clone())))
        .filter_map(|(file, start)| {
            let rest = file.file_name().into_string().ok()?;
            // Git writes an object under a temporary name first.
            let whole = rest.bytes().all(|byte| byte.is_ascii_hexdigit());
            whole.then_some(Loose {
                id: start + &rest,
                bytes: file.metadata().ok()?.len(),
            })
        })
        .collect()
}

/// Whether there is something for [`Shadow::compact`] to do for the history under
/// `plugin_dir`.
pub(crate) fn compacting_is_due(plugin_dir: &Path) -> bool {
    plugin_dir.join(PRUNE_DUE).is_file() || small(&loose(&plugin_dir.join("repo"))).count() >= FEW
}

fn small(loose: &[Loose]) -> impl Iterator<Item = &Loose> {
    loose.iter().filter(|object| object.bytes < LARGE)
}

impl Shadow {
    /// [`compact`](Self::compact), if [`compacting_is_due`]. Whether it ran.
    pub(crate) fn compact_if_due(&self) -> Result<bool, Refusal> {
        let _guard = self.guard();
        if !compacting_is_due(&self.plugin_dir) {
            return Ok(false);
        }
        self.compact()?;
        Ok(true)
    }

    /// Put the shadow's own objects into one pack, and delete the ones that nothing holds.
    ///
    /// An object that a snapshot has written but not yet pointed a ref at looks as if
    /// nothing held it, so the caller holds the lock. A second process that shares the
    /// shadow would not be held back by it.
    pub(super) fn compact(&self) -> Result<(), Refusal> {
        // Before the pack, which needs some room of its own on a disk that may be full.
        self.repo.run(&["prune", "--expire=now"])?;
        self.repack()?;
        let marker = self.plugin_dir.join(PRUNE_DUE);
        match fs::remove_file(&marker) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                Err(io_refusal("remove", &marker, &error))
            }
            _ => Ok(()),
        }
    }

    /// Leave one pack of the shadow's own objects that are held and not large.
    fn repack(&self) -> Result<(), Refusal> {
        let git_dir = self.plugin_dir.join("repo");
        let packs = self.packs()?;
        let mut packed = HashSet::new();
        for pack in &packs {
            packed.extend(self.objects_in(pack)?);
        }
        let loose = loose(&git_dir);
        let own: HashSet<&str> = small(&loose)
            .map(|object| object.id.as_str())
            .chain(packed.iter().map(String::as_str))
            .collect();
        // An object that the checkout has deleted since is missing here too. The restore
        // points that need it are refused, and the others are still worth keeping small.
        let held = self
            .repo
            .output(
                &[
                    "rev-list",
                    "--objects",
                    "--all",
                    "--indexed-objects",
                    "--missing=allow-any",
                ],
                b"",
            )?
            .bytes()?;
        // Each line is an object and the path it was found at, which tells Git what to
        // compare it with.
        let mut wanted = Vec::new();
        let mut count = 0;
        for line in held.split(|byte| *byte == b'\n') {
            let id = line.split(|byte| *byte == b' ').next().unwrap_or_default();
            if std::str::from_utf8(id).is_ok_and(|id| own.contains(id)) {
                wanted.extend_from_slice(line);
                wanted.push(b'\n');
                count += 1;
            }
        }
        // It is one pack of just these already.
        let same = packs.len() == 1 && count == packed.len() && own.len() == packed.len();
        if same {
            return Ok(());
        }
        self.pack(&wanted, &packs)
    }

    /// Write one pack of the `wanted` objects, and then remove the ones that were there
    /// `before`.
    fn pack(&self, wanted: &[u8], before: &[PathBuf]) -> Result<(), Refusal> {
        let base = self.plugin_dir.join("repo/objects/pack/pack");
        let mut written = None;
        if !wanted.is_empty() {
            // Relative to the work tree, where git runs, it would be another folder.
            let base = base.to_string_lossy();
            let args = ["pack-objects", "--quiet", &*base];
            let name = self.repo.output(&args, wanted)?.text()?;
            written = Some(PathBuf::from(format!("{base}-{}.idx", name.trim())));
        }
        for index in before
            .iter()
            .filter(|index| Some(*index) != written.as_ref())
        {
            // The index first: without it, git does not look for the rest.
            for kind in ["idx", "rev", "pack"] {
                let file = index.with_extension(kind);
                match fs::remove_file(&file) {
                    Err(error) if error.kind() != ErrorKind::NotFound => {
                        return Err(io_refusal("remove", &file, &error));
                    }
                    _ => {}
                }
            }
        }
        self.repo.run(&["prune-packed", "--quiet"]).map(drop)
    }

    /// The indexes of the shadow's packs.
    fn packs(&self) -> Result<Vec<PathBuf>, Refusal> {
        let dir = self.plugin_dir.join("repo/objects/pack");
        let entries = match fs::read_dir(&dir) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries.map_err(|error| io_refusal("read", &dir, &error))?,
        };
        Ok(entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|kind| kind == "idx"))
            .collect())
    }

    /// The ids of the objects in the pack that `index` is of.
    fn objects_in(&self, index: &Path) -> Result<Vec<String>, Refusal> {
        let bytes = fs::read(index).map_err(|error| io_refusal("read", index, &error))?;
        let listed = self.repo.output(&["show-index"], &bytes)?.text()?;
        // `<offset> <id> (<checksum>)`
        Ok(listed
            .lines()
            .filter_map(|line| line.split(' ').nth(1).map(str::to_owned))
            .collect())
    }
}
