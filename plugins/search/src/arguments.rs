//! What the model typed after `search`.

use crate::text::plain;

const LIMIT: usize = 5;
const LIMIT_MAX: usize = 10;
const QUERY_MAX: usize = 400;
const HOSTS_MAX: usize = 10;

/// How old a result may be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Since {
    Day,
    Week,
    Month,
    Year,
}

impl Since {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::Year => "year",
        }
    }

    pub(crate) fn days(self) -> i64 {
        match self {
            Self::Day => 1,
            Self::Week => 7,
            Self::Month => 31,
            Self::Year => 365,
        }
    }
}

/// One search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Query {
    pub(crate) words: String,
    pub(crate) limit: usize,
    /// The only hosts that results may come from, or those that they may not. One of the two
    /// is empty.
    pub(crate) sites: Vec<String>,
    pub(crate) excluded: Vec<String>,
    pub(crate) since: Option<Since>,
    pub(crate) json: bool,
}

impl Query {
    /// The same search without what narrows it.
    pub(crate) fn unfiltered(&self) -> Self {
        Self {
            sites: Vec::new(),
            excluded: Vec::new(),
            since: None,
            ..self.clone()
        }
    }

    /// Read `argv`, or say what is wrong with it.
    pub(crate) fn read(argv: &[String]) -> Result<Self, String> {
        let mut words = Vec::new();
        let mut query = Self {
            words: String::new(),
            limit: LIMIT,
            sites: Vec::new(),
            excluded: Vec::new(),
            since: None,
            json: false,
        };
        let mut rest = argv.iter();
        while let Some(argument) = rest.next() {
            if argument == "--" {
                words.extend(rest.by_ref().map(String::as_str));
                break;
            }
            if !argument.starts_with('-') || argument == "-" {
                words.push(argument.as_str());
                continue;
            }
            let (name, joined) = match argument.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (argument.as_str(), None),
            };
            if name == "--json" && joined.is_none() {
                query.json = true;
                continue;
            }
            if !matches!(name, "--limit" | "--site" | "--exclude" | "--since") {
                return Err(format!(
                    "unknown option {argument}. Put -- before a query with words that start with -"
                ));
            }
            let value = joined
                .or_else(|| rest.next().cloned())
                .ok_or_else(|| format!("{name} needs a value"))?;
            match name {
                "--limit" => query.limit = limit(&value)?,
                "--site" => query.sites.push(host(name, &value)?),
                "--exclude" => query.excluded.push(host(name, &value)?),
                _ => query.since = Some(since(&value)?),
            }
        }
        if !query.sites.is_empty() && !query.excluded.is_empty() {
            return Err("--site and --exclude cannot be used together".to_owned());
        }
        if query.sites.len().max(query.excluded.len()) > HOSTS_MAX {
            return Err(format!(
                "--site and --exclude take at most {HOSTS_MAX} hosts"
            ));
        }
        query.words = plain(&words.join(" "));
        match query.words.chars().count() {
            0 => Err("there is no query".to_owned()),
            long if long > QUERY_MAX => Err(format!(
                "the query has {long} characters, and at most {QUERY_MAX} are allowed"
            )),
            _ => Ok(query),
        }
    }
}

fn limit(value: &str) -> Result<usize, String> {
    let read = value.parse().ok();
    read.filter(|limit| (1..=LIMIT_MAX).contains(limit))
        .ok_or_else(|| format!("--limit must be a number from 1 to {LIMIT_MAX}"))
}

fn since(value: &str) -> Result<Since, String> {
    [Since::Day, Since::Week, Since::Month, Since::Year]
        .into_iter()
        .find(|since| since.as_str() == value)
        .ok_or_else(|| "--since must be day, week, month, or year".to_owned())
}

/// A host name such as `docs.rs`, in small letters.
fn host(option: &str, value: &str) -> Result<String, String> {
    let host = value.to_ascii_lowercase();
    let is_label = |label: &str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    };
    let valid = host.len() <= 253 && host.contains('.') && host.split('.').all(is_label);
    valid.then_some(host).ok_or_else(|| {
        format!("{option} takes a host name such as docs.rs, without https:// or a path")
    })
}

#[cfg(test)]
mod tests;
