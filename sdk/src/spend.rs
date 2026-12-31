//! What a session and everything below it spend, and the limits on it.
//!
//! The host keeps one account for a tree of sessions, because only the host sees all
//! of them. A plugin that enforces limits says which ones its config sets with
//! [`Registry::limit_spending`](crate::Registry::limit_spending), and asks the
//! account before a request through [`SessionCtx::spending`](crate::SessionCtx::spending).
//! What happens when a limit is reached stays the plugin's decision.

use std::fmt;
use std::ops::AddAssign;

use async_trait::async_trait;

use crate::Result;
use crate::protocol::{SessionId, SpendLimits};

/// Units of [`Spend::cost`] in a US dollar.
///
/// A price is micro-USD per million tokens, so tokens times price is a whole number
/// of trillionths of a dollar, and adding those up is exact where adding dollars as
/// floats drifts.
pub const COST_UNITS_PER_USD: f64 = 1.0e12;

const COST_UNITS_PER_MICRO: u128 = 1_000_000;

/// Model requests and what they used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Spend {
    pub requests: u64,
    /// Input and output tokens together.
    pub tokens: u64,
    /// Trillionths of a US dollar.
    pub cost: u128,
}

impl Spend {
    #[must_use]
    pub const fn new(requests: u64, tokens: u64, cost: u128) -> Self {
        Self {
            requests,
            tokens,
            cost,
        }
    }

    /// The cost in millionths of a US dollar, to the nearest.
    #[must_use]
    pub fn cost_micros(&self) -> u64 {
        let micros = self.cost.saturating_add(COST_UNITS_PER_MICRO / 2) / COST_UNITS_PER_MICRO;
        u64::try_from(micros).unwrap_or(u64::MAX)
    }
}

/// Saturates: a total at the top of its range is past every limit already.
impl AddAssign for Spend {
    fn add_assign(&mut self, other: Self) {
        self.requests = self.requests.saturating_add(other.requests);
        self.tokens = self.tokens.saturating_add(other.tokens);
        self.cost = self.cost.saturating_add(other.cost);
    }
}

/// The most a session and everything below it may spend. What is left out has no
/// limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SpendCap {
    pub requests: Option<u64>,
    pub tokens: Option<u64>,
    /// Trillionths of a US dollar.
    pub cost: Option<u128>,
}

impl SpendCap {
    #[must_use]
    pub const fn new(requests: Option<u64>, tokens: Option<u64>, cost: Option<u128>) -> Self {
        Self {
            requests,
            tokens,
            cost,
        }
    }

    /// Whether nothing is limited.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// A limit on cost alone, in millionths of a US dollar. `None` limits nothing.
    #[must_use]
    pub fn cost_micros(micros: Option<u64>) -> Self {
        Self {
            cost: micros.map(|micros| u128::from(micros) * COST_UNITS_PER_MICRO),
            ..Self::default()
        }
    }

    /// Whether how large a request is decides if it fits.
    #[must_use]
    pub fn limits_size(&self) -> bool {
        self.tokens.is_some() || self.cost.is_some()
    }
}

impl From<SpendLimits> for SpendCap {
    fn from(limits: SpendLimits) -> Self {
        Self::new(
            limits.requests,
            limits.tokens,
            limits
                .cost_micros
                .map(|micros| u128::from(micros) * COST_UNITS_PER_MICRO),
        )
    }
}

/// Where a limit was set, which decides what it is called and how it is raised.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LimitSource {
    /// In the session's config.
    Config,
    /// Where the session was started, as an agent's limits are.
    Given,
    /// As an option of this process's run, so what was used before the run does not count
    /// toward it.
    Run,
    /// By the person, for that session alone, in place of the cost limit in its config.
    Chosen,
}

/// One limit a session's requests have to fit.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SpendLimit {
    /// The session it is on, when that is one above the session that asks.
    pub above: Option<SessionId>,
    /// Where it was set.
    pub source: LimitSource,
    pub cap: SpendCap,
}

impl SpendLimit {
    #[must_use]
    pub const fn new(above: Option<SessionId>, given: bool, cap: SpendCap) -> Self {
        let source = if given {
            LimitSource::Given
        } else {
            LimitSource::Config
        };
        Self { above, source, cap }
    }

    /// A limit that the person set for one session. `above` is that session, when it is one
    /// above the session that asks.
    #[must_use]
    pub const fn chosen(above: Option<SessionId>, cap: SpendCap) -> Self {
        Self {
            above,
            source: LimitSource::Chosen,
            cap,
        }
    }

    /// A limit on what one run spends. `above` is the session the run is of, when that
    /// is one above the session that asks.
    #[must_use]
    pub const fn for_run(above: Option<SessionId>, cap: SpendCap) -> Self {
        Self {
            above,
            source: LimitSource::Run,
            cap,
        }
    }

    /// The first of requests, tokens, and cost that `used` has used up.
    #[must_use]
    pub fn reached(&self, used: Spend) -> Option<LimitReached> {
        [
            (
                SpendKind::Requests,
                used.requests.into(),
                self.cap.requests.map(u128::from),
            ),
            (
                SpendKind::Tokens,
                used.tokens.into(),
                self.cap.tokens.map(u128::from),
            ),
            (SpendKind::Cost, used.cost, self.cap.cost),
        ]
        .into_iter()
        .find_map(|(kind, used, cap)| {
            let cap = cap.filter(|cap| used >= *cap)?;
            Some(self.at(kind, used, cap, false))
        })
    }

    /// The first of tokens and cost that `next` would take past its limit, on top of
    /// `used`.
    ///
    /// What a request writes is not known before its reply, so this is a floor: one
    /// that fits can still pass the limit, and [`reached`](Self::reached) then stops
    /// the one after it.
    #[must_use]
    pub fn exceeded(&self, used: Spend, next: Spend) -> Option<LimitReached> {
        let mut after = used;
        after += next;
        [
            (
                SpendKind::Tokens,
                after.tokens.into(),
                self.cap.tokens.map(u128::from),
            ),
            (SpendKind::Cost, after.cost, self.cap.cost),
        ]
        .into_iter()
        .find_map(|(kind, after, cap)| {
            let cap = cap.filter(|cap| after > *cap)?;
            Some(self.at(kind, after, cap, true))
        })
    }

    fn at(&self, kind: SpendKind, used: u128, cap: u128, estimated: bool) -> LimitReached {
        LimitReached {
            kind,
            used,
            cap,
            estimated,
            above: self.above.clone(),
            source: self.source,
        }
    }
}

/// What a limit counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpendKind {
    Requests,
    Tokens,
    Cost,
}

/// A limit that leaves no room for another request.
///
/// It prints as how much of the limit is used, and whose limit it is when that is the
/// run's or a session's above the one that asked.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LimitReached {
    pub kind: SpendKind,
    /// In the unit of `kind`, as `cap` is: a count, or trillionths of a US dollar.
    pub used: u128,
    pub cap: u128,
    /// Whether `used` takes in the estimated input of requests with no reply yet.
    pub estimated: bool,
    /// See [`SpendLimit::above`].
    pub above: Option<SessionId>,
    /// See [`SpendLimit::source`].
    pub source: LimitSource,
}

impl fmt::Display for LimitReached {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let dollars = |units: u128| format_usd(units as f64 / COST_UNITS_PER_USD);
        match (self.kind, self.estimated) {
            (SpendKind::Requests, _) => write!(
                f,
                "{} of {} requests",
                format_count(self.used),
                format_count(self.cap)
            ),
            (SpendKind::Tokens, false) => write!(
                f,
                "{} of {} tokens",
                format_count(self.used),
                format_count(self.cap)
            ),
            (SpendKind::Tokens, true) => write!(
                f,
                "the next request would bring tokens to about {} of {}",
                format_count(rounded_up(self.used)),
                format_count(self.cap)
            ),
            (SpendKind::Cost, false) => {
                write!(f, "{} of {}", dollars(self.used), dollars(self.cap))
            }
            (SpendKind::Cost, true) => write!(
                f,
                "the next request would bring cost to about {} of {}",
                dollars(self.used),
                dollars(self.cap)
            ),
        }?;
        match &self.above {
            _ if self.source == LimitSource::Run => f.write_str(", the limit on this run"),
            Some(above) => write!(f, ", the limit on session {above} above"),
            None => Ok(()),
        }
    }
}

/// A figure that is already an estimate, rounded up to the thousand so it does not
/// claim a precision it lacks. Up, so it never reads as equal to the limit it is
/// over; below ten thousand it is left exact, where a thousand is a large error.
fn rounded_up(tokens: u128) -> u128 {
    if tokens < 10_000 {
        return tokens;
    }
    tokens.div_ceil(1_000).saturating_mul(1_000)
}

/// A count with a comma between each group of three digits.
#[must_use]
pub fn format_count(count: impl Into<u128>) -> String {
    group_digits(&count.into().to_string())
}

/// A USD amount as every usage and budget surface shows it: four places under a
/// dollar, two from a dollar up, with thousands separators in the whole part.
///
/// A request costs fractions of a cent, which two places would show as `$0.00` and
/// so as free; from a dollar up the cents are the whole of what is worth reading.
#[must_use]
pub fn format_usd(usd: f64) -> String {
    let places = if usd < 1.0 { 4 } else { 2 };
    let text = format!("{usd:.places$}");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    format!("${}.{fraction}", group_digits(whole))
}

fn group_digits(digits: &str) -> String {
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// The account a session shares with every session above and below it, as the session
/// asks it.
///
/// A request is reserved before it is sent. The host does the rest: it gives the
/// request back when it is never sent, and adds what it used when its reply is in.
#[async_trait]
pub trait Spending: fmt::Debug + Send + Sync {
    /// Every limit a request of this session has to fit: its own, then those of each
    /// session above it, nearest first.
    fn limits(&self) -> Vec<SpendLimit>;

    /// Count what the sessions under those limits used before this process had them
    /// open, from their logs. There is nothing to read once that is done.
    ///
    /// # Errors
    ///
    /// A log that cannot be read. The totals are then too low to judge a limit by,
    /// and the next call tries again.
    async fn restore(&self) -> Result<()>;

    /// What this session and everything below it cost so far, in millionths of a US dollar.
    /// `None` when some of it has no known price, and before the first reply.
    fn cost_micros(&self) -> Option<u64> {
        None
    }

    /// The first limit that is used up.
    fn reached(&self) -> Option<LimitReached>;

    /// Count a request this session is about to send, or say which limit leaves no
    /// room for it.
    ///
    /// Checking every limit and counting the request is one step, so sessions that
    /// ask at once cannot pass a limit together. With `next`, the estimated input of
    /// the request, it also has to fit beside the requests that are waiting for a
    /// reply.
    fn reserve(&self, next: Option<Spend>) -> Option<LimitReached>;
}

#[cfg(test)]
mod tests;
