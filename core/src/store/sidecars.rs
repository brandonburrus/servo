use super::*;

/// The pid the current lock holder wrote, if it wrote one.
pub(super) fn read_pid(path: &Path) -> Option<u32> {
    String::from_utf8(read_private(path).ok()?)
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// What a `dropped` sidecar holds.
///
/// The offset and length together identify the one torn tail the total already
/// accounts for. The offset alone would not: a log truncated at `at` that then
/// takes a fresh torn tail at that same `at` is byte-for-byte the shape of a
/// scan that never truncated at all, so the length is what tells the two apart.
///
/// The identity lives only as long as the tail it names: a record is written
/// with it before the truncation, so a scan retried after a crash recognises the
/// bytes it already counted, and rewritten without it once the truncation has
/// happened, so the next tear at that offset starts a new count instead of
/// hiding behind this one.
///
/// Both are absent for a record written before the offset was kept, and for one
/// whose tail is gone: such a record knows how much was lost but not which tail
/// it counted, so the next scan counts the tail it finds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct DroppedRecord {
    /// Where the already-counted torn tail begins in the log, when known.
    pub(super) tail_at: Option<u64>,
    /// How long that torn tail was, when known.
    pub(super) tail_len: u64,
    /// Every dropped byte no resume has recorded yet.
    pub(super) total: u64,
}

impl DroppedRecord {
    /// Parse the one-line record: `at 128, len 42, total 42` when the counted
    /// tail is known, or a bare `42` for a legacy record.
    pub(super) fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if let Ok(total) = text.parse::<u64>() {
            return Some(Self {
                tail_at: None,
                tail_len: 0,
                total,
            });
        }
        let (at, rest) = text.strip_prefix("at ")?.split_once(',')?;
        let (len, total) = rest.trim().strip_prefix("len ")?.split_once(',')?;
        let total = total.trim().strip_prefix("total ")?;
        Some(Self {
            tail_at: Some(at.trim().parse().ok()?),
            tail_len: len.trim().parse().ok()?,
            total: total.trim().parse().ok()?,
        })
    }

    /// Whether this record already accounts for the tail a scan found.
    pub(super) fn counts(&self, good: u64, dropped: u64) -> bool {
        self.tail_at == Some(good) && self.tail_len == dropped
    }
}

impl std::fmt::Display for DroppedRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.tail_at {
            Some(at) => write!(f, "at {at}, len {}, total {}", self.tail_len, self.total),
            None => write!(f, "{}", self.total),
        }
    }
}

/// What the log has lost to torn tails and no resume has recorded yet.
///
/// A missing or unreadable record reads as nothing dropped: a lost count costs
/// a warning once, while failing here would cost the session.
pub(super) fn read_dropped(dir: &Path) -> DroppedRecord {
    read_private(&dir.join(DROPPED_FILE))
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| DroppedRecord::parse(&text))
        .unwrap_or_default()
}

/// Write the record in one step, so a crash leaves either the previous one or
/// the new one and never half of either.
pub(super) fn write_dropped(
    dir: &Path,
    record: DroppedRecord,
    sync: SyncMode,
) -> Result<(), StoreError> {
    let path = dir.join(DROPPED_FILE);
    durable::atomic_write(&path, format!("{record}\n").as_bytes(), sync)
        .map_err(|error| StoreError::io(&path, error))
}

/// Forget the count once the resume that reports it is committed.
pub(super) fn clear_dropped(dir: &Path) {
    // A count that outlives its record repeats a warning once; it cannot make
    // the log wrong, so a failed removal is not worth failing an append over.
    let _ = fs::remove_file(dir.join(DROPPED_FILE));
}

/// One outcome from a `run/` record, in the shape this directory stores it.
///
/// A private mirror rather than a `serde` derive on the executor's own type: the
/// plugin contract says how an outcome looks to a plugin, not how servo keeps one
/// on disk, and the two change for different reasons.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum StoredReaped {
    Stopped { pid: u32 },
    Unverified { pid: u32, reason: String },
    Gone,
}

impl From<&Reaped> for StoredReaped {
    fn from(reaped: &Reaped) -> Self {
        match reaped {
            Reaped::Stopped { pid } => Self::Stopped { pid: *pid },
            Reaped::Unverified { pid, reason } => Self::Unverified {
                pid: *pid,
                reason: reason.clone(),
            },
            Reaped::Gone => Self::Gone,
            _ => Self::Gone,
        }
    }
}

impl From<StoredReaped> for Reaped {
    fn from(stored: StoredReaped) -> Self {
        match stored {
            StoredReaped::Stopped { pid } => Self::Stopped { pid },
            StoredReaped::Unverified { pid, reason } => Self::Unverified { pid, reason },
            StoredReaped::Gone => Self::Gone,
        }
    }
}

/// One entry of the `reaped` sidecar: a verdict and the record that settled it.
///
/// The record's file name is what makes a fresh verdict the same fact as a
/// pending one on it. `Gone` names no process, and the number a record names can
/// belong to something else by the next resume, so the name is the only identity
/// that outlives the executor deleting the record.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct StoredOutcome {
    pub(super) verdict: StoredReaped,
    /// Absent in a file this build wrote for a verdict whose record it could not
    /// name, and in every file written before names were kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) record: Option<String>,
}

/// What the sidecar held before a verdict was kept against its record: a bare
/// verdict. It still parses, because a file left by an earlier build must not
/// fail a resume.
#[derive(serde::Deserialize)]
#[serde(untagged)]
pub(super) enum StoredEntry {
    Named(StoredOutcome),
    Bare(StoredReaped),
}

/// Outcomes a resume reached and has not recorded yet.
///
/// A missing file is no outcomes, because there is nothing an earlier resume had
/// to keep. A file that exists and cannot be read or parsed is an error rather
/// than an empty list: it may hold a verdict about a group still running, and a
/// caller that read it as nothing would go on to overwrite the only account of
/// that command.
pub(super) fn read_reaped(dir: &Path) -> Result<Vec<(Reaped, Option<String>)>, StoreError> {
    let path = dir.join(REAPED_FILE);
    let bytes = match read_private(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(StoreError::io(&path, error)),
    };
    let stored: Vec<StoredEntry> =
        serde_json::from_slice(&bytes).map_err(|error| StoreError::Corrupt {
            path,
            reason: error.to_string(),
        })?;
    Ok(stored
        .into_iter()
        .map(|entry| match entry {
            StoredEntry::Named(outcome) => (Reaped::from(outcome.verdict), outcome.record),
            StoredEntry::Bare(reaped) => (Reaped::from(reaped), None),
        })
        .collect())
}

/// Record the outcomes in one step, so a crash leaves either the previous list
/// or the new one and never a torn file.
pub(super) fn write_reaped(
    dir: &Path,
    reaped: &[(Reaped, Option<String>)],
    sync: SyncMode,
) -> Result<(), StoreError> {
    let path = dir.join(REAPED_FILE);
    let stored: Vec<StoredOutcome> = reaped
        .iter()
        .map(|(verdict, record)| StoredOutcome {
            verdict: StoredReaped::from(verdict),
            record: record.clone(),
        })
        .collect();
    let bytes = serde_json::to_vec_pretty(&stored).map_err(|error| StoreError::Corrupt {
        path: path.clone(),
        reason: error.to_string(),
    })?;
    durable::atomic_write(&path, &bytes, sync).map_err(|error| StoreError::io(&path, error))
}

/// Forget the outcomes once the log records them.
pub(super) fn clear_reaped(dir: &Path) {
    // As with `dropped`, an outcome that outlives its record repeats a line and
    // cannot make the log wrong, so a failed removal is not worth a failure.
    let _ = fs::remove_file(dir.join(REAPED_FILE));
}
