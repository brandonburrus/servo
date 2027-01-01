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

/// How far the byte estimate is trusted to be wrong in either direction.
const RATIO_RANGE: (f64, f64) = (0.25, 4.0);

/// How an estimate compares with what the provider counted for the same request, when
/// both are known. A provider that reports no usage says zero, which is not a
/// measurement.
#[must_use]
pub fn calibration(counted_tokens: u64, estimate: u64) -> Option<f64> {
    if counted_tokens == 0 || estimate == 0 {
        return None;
    }
    let ratio = counted_tokens as f64 / estimate as f64;
    Some(ratio.clamp(RATIO_RANGE.0, RATIO_RANGE.1))
}

/// `estimate` scaled by `ratio`, rounded up so that it never errs low by a rounding.
#[must_use]
pub fn scaled(estimate: u64, ratio: f64) -> u64 {
    (estimate as f64 * ratio).ceil() as u64
}

#[cfg(test)]
mod tests;
