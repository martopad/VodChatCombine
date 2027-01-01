//! Three kinds of time, all in milliseconds. Each has its own type, so mixing them up does not compile:
//!
//! ```compile_fail
//! use vcc_core::time::{Clock, Pos};
//! let over = Pos(7_200_000) > Clock(1_798_759_554_758);
//! ```
//!
//! The difference between two times of the same kind is a length of time, and a plain number.
use std::ops::{Add, Sub};

macro_rules! kind_of_time {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
        pub struct $name(pub i64);

        impl Add<i64> for $name {
            type Output = Self;
            fn add(self, length: i64) -> Self {
                Self(self.0 + length)
            }
        }
        impl Sub<i64> for $name {
            type Output = Self;
            fn sub(self, length: i64) -> Self {
                Self(self.0 - length)
            }
        }
        impl Sub for $name {
            type Output = i64;
            fn sub(self, earlier: Self) -> i64 {
                self.0 - earlier.0
            }
        }
    };
}
kind_of_time! {
    /// A moment of the stream: when it was broadcast, in Unix time. The same on both sites.
    Clock
}
kind_of_time! {
    /// A place in one video: how far it is from the beginning.
    Pos
}
kind_of_time! {
    /// The present, in Unix time. Only for waiting, and for how long ago something was.
    Now
}

impl Pos {
    pub fn from_secs(s: f64) -> Self {
        Self((s * 1000.) as i64)
    }
    pub fn secs(self) -> f64 {
        self.0 as f64 / 1000.
    }
    /// As links and Twitch want it.
    pub fn whole_secs(self) -> i64 {
        self.0.max(0) / 1000
    }
}

impl Now {
    /// The moment that was broadcast this long ago.
    pub fn ago(self, length: i64) -> Clock {
        Clock(self.0 - length)
    }
}

/// Parses `2026-12-31T23:25:54.758Z` or `2026-12-31T13:05:17+00:00`.
pub fn parse_iso(s: &str) -> Option<Clock> {
    let num = |s: &str| s.parse::<u16>().ok().map(i64::from);
    let (date, rest) = s.split_once('T')?;
    let mut d = date.splitn(3, '-').map(num);
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let (clock, offset_min) = if let Some(c) = rest.strip_suffix('Z') {
        (c, 0)
    } else {
        let at = rest.rfind(['+', '-'])?;
        let (c, o) = rest.split_at(at);
        let (h, mi) = o[1..].split_once(':')?;
        let mins = num(h)? * 60 + num(mi)?;
        (c, if o.starts_with('-') { -mins } else { mins })
    };
    let mut t = clock.splitn(3, ':');
    let (h, mi) = (num(t.next()?)?, num(t.next()?)?);
    let secs = t.next()?.parse::<f64>().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) || !(0. ..61.).contains(&secs) {
        return None;
    }
    // Days since 1970-01-01 in the proleptic Gregorian calendar.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(Clock((days * 1440 + h * 60 + mi - offset_min) * 60_000 + (secs * 1000.).round() as i64))
}

/// A length of time in `1:02:03` style, for display.
pub fn hms(length: i64) -> String {
    let s = length.max(0) / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_formats() {
        assert_eq!(parse_iso("1970-01-01T00:00:00Z"), Some(Clock(0)));
        assert_eq!(parse_iso("2026-12-31T23:25:54.758Z"), Some(Clock(1_798_759_554_758)));
        assert_eq!(parse_iso("2024-02-29T12:00:00+00:00"), Some(Clock(1_709_208_000_000)));
        assert_eq!(parse_iso("2024-02-29T12:00:00+02:00"), parse_iso("2024-02-29T10:00:00Z"));
        assert_eq!(parse_iso("2024-02-29T12:00:00+05:30"), parse_iso("2024-02-29T06:30:00Z"));
        assert_eq!(parse_iso("2024-02-29T12:00:00-03:30"), parse_iso("2024-02-29T15:30:00Z"));
        for bad in ["nonsense", "2024-13-01T00:00:00Z", "2024-00-01T00:00:00Z", "2024-01-32T00:00:00Z", "2024-01-00T00:00:00Z"] {
            assert_eq!(parse_iso(bad), None, "{bad}");
        }
        assert_eq!(parse_iso("2024-01-01T00:00:infZ"), None);
    }

    #[test]
    fn knows_the_calendar() {
        let mut t = Clock(0);
        for y in 1970..2110 {
            let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
            for (m, days) in [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31].into_iter().enumerate() {
                for d in 1..=days {
                    let s = format!("{y}-{:02}-{d:02}T00:00:00Z", m + 1);
                    assert_eq!(parse_iso(&s), Some(t), "{s}");
                    t = t + 86_400_000;
                }
            }
        }
    }

    #[test]
    fn conversions() {
        assert_eq!((Pos::from_secs(61.5), Pos(61_500).secs(), Pos(61_999).whole_secs()), (Pos(61_500), 61.5, 61));
        assert_eq!(Pos(-5_000).whole_secs(), 0, "no site knows places before the beginning");
        assert_eq!(Now(10_000).ago(4_000), Clock(6_000));
    }

    #[test]
    fn formats() {
        assert_eq!(hms(3_723_000), "1:02:03");
        assert_eq!(hms(63_000), "1:03");
    }
}
