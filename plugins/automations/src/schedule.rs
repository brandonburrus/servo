//! When an automation starts by the clock: `cron`, `every`, and `once`.
//!
//! All of it is reckoned in the zone of the time that is asked about. A local time that a
//! change of the clock skips is taken as much later as the clock moved, and one that comes
//! twice is the first of the two.

use std::collections::BTreeSet;
use std::time::Duration;

use jiff::civil::{Date, DateTime, Time};
use jiff::{SignedDuration, Timestamp, ZonedDateTime};

/// The least time between two runs that `every` asks for.
const LEAST: Duration = Duration::from_secs(5 * 60);

/// How many days ahead a `cron` line is looked through. February 29 can be eight years off.
const AHEAD: usize = 366 * 9;

/// What starts an automation at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Schedule {
    Cron(Cron),
    Every(Duration),
    /// Once, at this local time.
    Once(DateTime),
}

impl Schedule {
    pub(crate) fn cron(line: &str) -> Result<Self, String> {
        Cron::parse(line).map(Self::Cron)
    }

    pub(crate) fn every(text: &str) -> Result<Self, String> {
        let every = duration(text).ok_or_else(|| {
            format!("every is \"{text}\", which is not a time such as 30m, 2h, or 1d")
        })?;
        if every < LEAST {
            return Err(format!("every is {text}, and the least is 5m"));
        }
        Ok(Self::Every(every))
    }

    pub(crate) fn once(text: &str) -> Result<Self, String> {
        text.parse().map(Self::Once).map_err(|_| {
            format!("once is \"{text}\", which is not a local time such as 2027-01-04T09:00")
        })
    }

    /// The first time after `after`, for an automation that was turned on at `since`.
    /// `None` when there is none any more.
    pub(crate) fn next(&self, since: Timestamp, after: &ZonedDateTime) -> Option<ZonedDateTime> {
        match self {
            Self::Cron(cron) => cron.next(after),
            Self::Every(every) => {
                let every = i64::try_from(every.as_secs()).ok()?;
                let gone = after.timestamp().duration_since(since).as_secs().max(0);
                let next = SignedDuration::from_secs(every.checked_mul(gone / every + 1)?);
                let next = since.checked_add(next).ok()?;
                Some(next.to_zoned_datetime(after.time_zone().clone()))
            }
            Self::Once(at) => {
                let at = at.to_zoned_datetime(after.time_zone().clone()).ok()?;
                (at > *after).then_some(at)
            }
        }
    }

    /// The last time after `after` and up to `now`, and whether there were others before it.
    pub(crate) fn due(
        &self,
        since: Timestamp,
        after: &ZonedDateTime,
        now: &ZonedDateTime,
    ) -> Option<(ZonedDateTime, bool)> {
        if let Self::Every(every) = self {
            // Counted and not walked through, because a machine can be off for months.
            let first = self.next(since, after).filter(|first| first <= now)?;
            let every = i64::try_from(every.as_secs()).ok()?;
            let more = now.timestamp().duration_since(first.timestamp()).as_secs() / every;
            let last = first
                .timestamp()
                .checked_add(SignedDuration::from_secs(every * more))
                .ok()?;
            return Some((last.to_zoned_datetime(now.time_zone().clone()), more > 0));
        }
        let mut last = self.next(since, after).filter(|first| first <= now)?;
        // A line that runs each minute has this many in a week. Which of them was the last
        // one is no more use after that.
        let mut others = false;
        for _ in 0..60 * 24 * 7 {
            match self.next(since, &last).filter(|next| next <= now) {
                Some(next) => (last, others) = (next, true),
                None => break,
            }
        }
        Some((last, others))
    }

    /// The setting as a person reads it.
    pub(crate) fn words(&self) -> String {
        match self {
            Self::Cron(cron) => cron.words(),
            Self::Every(every) => format!("Every {}", spelled(*every)),
            Self::Once(at) => format!("Once, on {}", at.strftime("%B %-d, %Y at %H:%M")),
        }
    }
}

/// A `cron` line of five fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cron {
    line: String,
    minutes: BTreeSet<i8>,
    hours: BTreeSet<i8>,
    days: BTreeSet<i8>,
    months: BTreeSet<i8>,
    /// From Sunday, which is 0.
    weekdays: BTreeSet<i8>,
    /// Whether a day has to fit both of its fields. When neither says `*`, one is enough.
    both: bool,
}

/// One field of a `cron` line.
struct Field {
    name: &'static str,
    from: i8,
    to: i8,
    /// Names for the numbers from `from` on.
    names: &'static [&'static str],
}

const FIELDS: [Field; 5] = [
    Field {
        name: "minute",
        from: 0,
        to: 59,
        names: &[],
    },
    Field {
        name: "hour",
        from: 0,
        to: 23,
        names: &[],
    },
    Field {
        name: "day of the month",
        from: 1,
        to: 31,
        names: &[],
    },
    Field {
        name: "month",
        from: 1,
        to: 12,
        names: &[
            "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
        ],
    },
    Field {
        name: "weekday",
        from: 0,
        // Sunday is 7 as well.
        to: 7,
        names: &["sun", "mon", "tue", "wed", "thu", "fri", "sat"],
    },
];

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

impl Cron {
    fn parse(line: &str) -> Result<Self, String> {
        let written: Vec<&str> = line.split_whitespace().collect();
        let Ok(written) = <[&str; 5]>::try_from(written) else {
            return Err(format!(
                "cron is \"{line}\", and needs five fields: minute, hour, day of the month, \
                 month, and weekday"
            ));
        };
        let mut read = Vec::with_capacity(5);
        for (field, text) in FIELDS.iter().zip(written) {
            read.push(field.read(text).ok_or_else(|| {
                format!(
                    "cron is \"{line}\", and its {} cannot be {text}",
                    field.name
                )
            })?);
        }
        let Ok([minutes, hours, days, months, mut weekdays]) = <[_; 5]>::try_from(read) else {
            unreachable!("each of the five fields was read");
        };
        if weekdays.remove(&7) {
            weekdays.insert(0);
        }
        let cron = Self {
            line: written.join(" "),
            minutes,
            hours,
            days,
            months,
            weekdays,
            both: written[2].starts_with('*') || written[4].starts_with('*'),
        };
        // February 30, say.
        let start = jiff::civil::date(2024, 1, 1);
        if !start
            .series(jiff::ToSpan::day(1))
            .take(AHEAD)
            .any(|day| cron.on(day))
        {
            return Err(format!(
                "cron is \"{line}\", which is on no day of any year"
            ));
        }
        Ok(cron)
    }

    fn on(&self, day: Date) -> bool {
        if !self.months.contains(&day.month()) {
            return false;
        }
        let of_month = self.days.contains(&day.day());
        let of_week = self
            .weekdays
            .contains(&day.weekday().to_sunday_zero_offset());
        match self.both {
            true => of_month && of_week,
            false => of_month || of_week,
        }
    }

    fn next(&self, after: &ZonedDateTime) -> Option<ZonedDateTime> {
        // A time of the day before can have been moved past midnight.
        let start = after.date().yesterday().unwrap_or(after.date());
        for day in start.series(jiff::ToSpan::day(1)).take(AHEAD) {
            if !self.on(day) {
                continue;
            }
            for hour in &self.hours {
                for minute in &self.minutes {
                    let at = day.to_datetime(Time::constant(*hour, *minute, 0, 0));
                    let at = at.to_zoned_datetime(after.time_zone().clone()).ok()?;
                    if at > *after {
                        return Some(at);
                    }
                }
            }
        }
        None
    }

    fn words(&self) -> String {
        let all = |set: &BTreeSet<i8>, field: usize| {
            let field = &FIELDS[field];
            set.len() == usize::try_from(field.to - field.from + 1).unwrap_or_default()
        };
        // One of the two fields is enough here, so a full one is every day.
        let either = !self.both && (all(&self.days, 2) || self.weekdays.len() == 7);
        let any_weekday = either || self.weekdays.len() == 7;
        let every_day = (either || all(&self.days, 2)) && any_weekday && all(&self.months, 3);
        let time = match (self.hours.len(), self.minutes.len()) {
            (hours, minutes) if hours * minutes <= 4 => {
                let times: Vec<String> = self
                    .hours
                    .iter()
                    .flat_map(|hour| self.minutes.iter().map(move |minute| (hour, minute)))
                    .map(|(hour, minute)| format!("{hour:02}:{minute:02}"))
                    .collect();
                format!("at {}", listed(&times))
            }
            (24, 1) if self.minutes.contains(&0) => "every hour".to_owned(),
            _ => return format!("By the cron line {}", self.line),
        };
        let on = if every_day {
            "Every day".to_owned()
        } else if all(&self.days, 2) && all(&self.months, 3) {
            let days: Vec<i8> = self.weekdays.iter().copied().collect();
            match days[..] {
                [1, 2, 3, 4, 5] => "Monday to Friday".to_owned(),
                _ => {
                    // The week begins on Monday here, as in the line above.
                    let mut days = days;
                    days.sort_by_key(|day| (*day + 6) % 7);
                    let days = days.iter().map(|day| WEEKDAYS[*day as usize].to_owned());
                    format!("Every {}", listed(&days.collect::<Vec<_>>()))
                }
            }
        } else {
            return format!("By the cron line {}", self.line);
        };
        format!("{on} {time}")
    }
}

impl Field {
    /// The numbers that `text` stands for, unless it is none of this field.
    fn read(&self, text: &str) -> Option<BTreeSet<i8>> {
        let mut set = BTreeSet::new();
        for part in text.split(',') {
            let (range, step) = match part.split_once('/') {
                Some((range, step)) => (range, step.parse::<usize>().ok().filter(|by| *by > 0)?),
                None => (part, 1),
            };
            let (from, to) = match range.split_once('-') {
                _ if range == "*" => (
                    self.from,
                    self.to.min(if self.to == 7 { 6 } else { self.to }),
                ),
                Some((from, to)) => (self.number(from)?, self.number(to)?),
                // `5/15` goes on from 5, as `5-59/15` does.
                None if part.contains('/') => (self.number(range)?, self.to),
                None => (self.number(range)?, self.number(range)?),
            };
            if from > to {
                return None;
            }
            set.extend((from..=to).step_by(step));
        }
        Some(set)
    }

    fn number(&self, text: &str) -> Option<i8> {
        let named = self
            .names
            .iter()
            .position(|name| name.eq_ignore_ascii_case(text))
            .and_then(|at| i8::try_from(at).ok())
            .map(|at| at + self.from);
        let written = || {
            let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
            digits.then(|| text.parse().ok()).flatten()
        };
        named
            .or_else(written)
            .filter(|number| (self.from..=self.to).contains(number))
    }
}

/// `a, b, and c`.
fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [first @ .., last] => format!("{}, and {last}", first.join(", ")),
    }
}

/// A length of time such as `90s`, `10m`, `2h`, or `1d`.
pub(crate) fn duration(text: &str) -> Option<Duration> {
    let unit = text.chars().next_back()?;
    let seconds = match unit {
        's' => 1,
        'm' => 60,
        'h' => 60 * 60,
        'd' => 24 * 60 * 60,
        _ => return None,
    };
    let count = &text[..text.len() - 1];
    if count.is_empty() || !count.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let seconds = count.parse::<u64>().ok()?.checked_mul(seconds)?;
    // A century is longer than anything here is for, and still fits every clock.
    (1..=100 * 366 * 24 * 60 * 60)
        .contains(&seconds)
        .then(|| Duration::from_secs(seconds))
}

/// `time` in the largest unit that it is a whole number of.
pub(crate) fn spelled(time: Duration) -> String {
    let seconds = time.as_secs();
    let (count, unit) = [(24 * 60 * 60, "day"), (60 * 60, "hour"), (60, "minute")]
        .into_iter()
        .find(|(size, _)| seconds >= *size && seconds.is_multiple_of(*size))
        .map_or((seconds, "second"), |(size, unit)| (seconds / size, unit));
    match count {
        1 => format!("1 {unit}"),
        _ => format!("{count} {unit}s"),
    }
}

#[cfg(test)]
mod tests;
