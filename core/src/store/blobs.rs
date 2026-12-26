use super::*;

/// The bytes a blob reference stands for, from a session directory that need not
/// be open.
///
/// Blobs are content-addressed, so this needs no lock and no index: a reader that
/// must not disturb a running session — `servo session inspect request` replaying
/// a prompt the writer still owns — resolves the name the log cites directly.
///
/// The name is checked before it is joined to the directory. A reference can come
/// out of a log a person or a crash wrote, and a path-shaped one would otherwise
/// name a file outside `blobs/` — `/dev/zero`, a FIFO, another session's log —
/// which reading would hang on or exhaust memory with before the content ever
/// got compared with its hash. A content address is sixty-four lowercase hex
/// digits and nothing else, so anything that is not one is refused here.
pub(crate) fn read_blob_in(dir: &Path, blob: &BlobRef) -> Result<Vec<u8>, StoreError> {
    let path = blob_path_in(dir, blob)?;
    read_private(&path).map_err(|error| StoreError::io(&path, error))
}

/// Where the session directory `dir` keeps `blob`.
pub(super) fn blob_path_in(dir: &Path, blob: &BlobRef) -> Result<PathBuf, StoreError> {
    let name = blob
        .as_str()
        .strip_prefix("sha256:")
        .filter(|name| is_blob_name(name))
        .ok_or_else(|| StoreError::InvalidBlob(blob.clone()))?;
    Ok(dir.join(BLOBS_DIR).join(name))
}

/// Whether `name` is the one shape a blob file has: sixty-four lowercase hex
/// digits, the sha256 of the bytes it holds. No separators, no dots, no case
/// variants, so it cannot step outside the directory it is joined to.
pub(super) fn is_blob_name(name: &str) -> bool {
    name.len() == 64
        && name
            .chars()
            .all(|ch| ch.is_ascii_digit() || ('a'..='f').contains(&ch))
}
/// Verify an existing file under a blob name hashes to that name and is a
/// regular, readable file. A missing or invalid file is simply not a copy yet.
pub(super) fn blob_matches(path: &Path, name: &str) -> bool {
    read_private(path).is_ok_and(|bytes| sha256_hex(&bytes).as_str() == name)
}

/// The file name of a blob a record cites, checked to be a content address
/// before it is joined to a directory.
pub(super) fn blob_name(blob: &BlobRef) -> Result<&str, StoreError> {
    blob.as_str()
        .strip_prefix("sha256:")
        .filter(|name| is_blob_name(name))
        .ok_or_else(|| StoreError::InvalidBlob(blob.clone()))
}
