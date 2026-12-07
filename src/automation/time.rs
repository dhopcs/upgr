//! Times and intervals that rules are written in.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::human::join_and;

/// A duration between scheduled runs, written like `30m`, `6h`, `1d` or `1h30m`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Interval(pub u32);

/// Units an [`Interval`] can be edited in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeUnit {
    Minutes,
    Hours,
    Days,
}

impl TimeUnit {
    /// Every unit, smallest first.
    pub const ALL: [Self; 3] = [Self::Minutes, Self::Hours, Self::Days];

    /// Minutes in one unit.
    pub fn minutes(self) -> u32 {
        match self {
            Self::Minutes => 1,
            Self::Hours => 60,
            Self::Days => 24 * 60,
        }
    }

    /// Plural label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Minutes => "minutes",
            Self::Hours => "hours",
            Self::Days => "days",
        }
    }
}

impl Interval {
    pub const fn hours(n: u32) -> Self {
        Self(n * 60)
    }

    /// The interval in the largest unit that divides it exactly.
    pub fn split(self) -> (u32, TimeUnit) {
        TimeUnit::ALL
            .into_iter()
            .rev()
            .find(|unit| self.0.is_multiple_of(unit.minutes()))
            .map_or((self.0, TimeUnit::Minutes), |unit| {
                (self.0 / unit.minutes(), unit)
            })
    }

    pub fn duration(self) -> jiff::SignedDuration {
        jiff::SignedDuration::from_mins(i64::from(self.0))
    }

    /// In words: "6 hours", "day", "90 minutes".
    pub fn describe(self) -> String {
        let (count, unit) = self.split();
        let singular = &unit.label()[..unit.label().len() - 1];
        if count == 1 {
            singular.to_owned()
        } else {
            format!("{count} {}", unit.label())
        }
    }
}

impl fmt::Display for Interval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (days, hours, minutes) = (self.0 / 1440, self.0 / 60 % 24, self.0 % 60);
        let mut any = false;
        for (value, suffix) in [(days, 'd'), (hours, 'h'), (minutes, 'm')] {
            if value > 0 {
                write!(f, "{value}{suffix}")?;
                any = true;
            }
        }
        if !any {
            f.write_str("0m")?;
        }
        Ok(())
    }
}

impl FromStr for Interval {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let invalid = || format!("invalid interval `{text}`; write it like 30m, 6h, 1d or 1h30m");
        let mut total: u32 = 0;
        let mut digits = String::new();
        for c in text.trim().chars() {
            if c.is_ascii_digit() {
                digits.push(c);
                continue;
            }
            let unit = match c {
                'd' => TimeUnit::Days,
                'h' => TimeUnit::Hours,
                'm' => TimeUnit::Minutes,
                _ => return Err(invalid()),
            };
            let value: u32 = digits.parse().map_err(|_| invalid())?;
            digits.clear();
            total = value
                .checked_mul(unit.minutes())
                .and_then(|minutes| total.checked_add(minutes))
                .ok_or_else(invalid)?;
        }
        if !digits.is_empty() || total == 0 {
            return Err(invalid());
        }
        Ok(Self(total))
    }
}

impl Serialize for Interval {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Interval {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// A local time of day, written `HH:MM`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClockTime {
    /// 0 to 23.
    pub hour: u8,
    /// 0 to 59.
    pub minute: u8,
}

impl ClockTime {
    /// A time of day; out-of-range parts are clamped.
    pub fn new(hour: u8, minute: u8) -> Self {
        Self {
            hour: hour.min(23),
            minute: minute.min(59),
        }
    }

    pub fn civil(self) -> jiff::civil::Time {
        jiff::civil::Time::new(self.hour.cast_signed(), self.minute.cast_signed(), 0, 0)
            .expect("hour and minute are kept in range")
    }
}

impl fmt::Display for ClockTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

impl FromStr for ClockTime {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let invalid = || format!("invalid time `{text}`; write it like 03:00 or 21:30");
        let (hour, minute) = text.trim().split_once(':').ok_or_else(invalid)?;
        let hour: u8 = hour.parse().map_err(|_| invalid())?;
        let minute: u8 = minute.parse().map_err(|_| invalid())?;
        if hour > 23 || minute > 59 {
            return Err(invalid());
        }
        Ok(Self { hour, minute })
    }
}

impl Serialize for ClockTime {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ClockTime {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// A day of the week.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Day {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Day {
    /// Monday first.
    pub const ALL: [Self; 7] = [
        Self::Mon,
        Self::Tue,
        Self::Wed,
        Self::Thu,
        Self::Fri,
        Self::Sat,
        Self::Sun,
    ];

    /// Three-letter name.
    pub fn short(self) -> &'static str {
        match self {
            Self::Mon => "Mon",
            Self::Tue => "Tue",
            Self::Wed => "Wed",
            Self::Thu => "Thu",
            Self::Fri => "Fri",
            Self::Sat => "Sat",
            Self::Sun => "Sun",
        }
    }

    pub fn from_weekday(weekday: jiff::civil::Weekday) -> Self {
        use jiff::civil::Weekday as W;
        match weekday {
            W::Monday => Self::Mon,
            W::Tuesday => Self::Tue,
            W::Wednesday => Self::Wed,
            W::Thursday => Self::Thu,
            W::Friday => Self::Fri,
            W::Saturday => Self::Sat,
            W::Sunday => Self::Sun,
        }
    }
}

/// "Every day", "Weekdays", "Sat and Sun"…
pub(super) fn describe_days(days: &[Day]) -> String {
    let mut sorted = days.to_vec();
    sorted.sort();
    sorted.dedup();
    match sorted.as_slice() {
        [] => "Every day".into(),
        all if all.len() == 7 => "Every day".into(),
        [Day::Mon, Day::Tue, Day::Wed, Day::Thu, Day::Fri] => "Weekdays".into(),
        [Day::Sat, Day::Sun] => "Weekends".into(),
        days => format!(
            "On {}",
            join_and(
                &days
                    .iter()
                    .map(|d| d.short().to_owned())
                    .collect::<Vec<_>>()
            )
        ),
    }
}
