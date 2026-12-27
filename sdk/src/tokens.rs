//! Estimates a token count from a byte count.

/// A token count from a byte count.
///
/// `bytes / 4` is the estimate the spec fixes. It is not a tokenizer: it is close
/// for prose and code, and low for text such as hashes. What has to be exact reads
/// the usage a provider reports instead, or scales this by it.
#[must_use]
pub fn estimate_tokens(bytes: usize) -> u64 {
    u64::try_from(bytes / 4).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
