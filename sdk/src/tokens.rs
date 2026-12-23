//! Estimates a token count from a byte count.

/// A token count from a byte count.
///
/// `bytes / 4` is the estimate the spec fixes. It is not a tokenizer: the budget
/// is soft, and the number is recalibrated per provider from the usage of the
/// first response.
#[must_use]
pub fn estimate_tokens(bytes: usize) -> u64 {
    u64::try_from(bytes / 4).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
