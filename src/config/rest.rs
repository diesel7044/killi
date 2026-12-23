use std::time::{SystemTime, UNIX_EPOCH};

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestUntil {
    at: u64,
    month: usize,
    day: u32,
    clock: Option<(u32, u32)>,
}

impl RestUntil {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (date, clock) = match text.find(['T', 't', ' ']) {
            Some(at) => (&text[..at], Some(&text[at + 1..])),
            None => (text, None),
        };
        let mut parts = date.split('-');
        let year: i64 = parts.next()?.parse().ok()?;
        let month: u32 = parts.next()?.parse().ok()?;
        let day: u32 = parts.next()?.parse().ok()?;
        if parts.next().is_some() || !(1..=12).contains(&month) || day == 0 {
            return None;
        }
        if day > days_in_month(year, month) || year < 1970 {
            return None;
        }
        let mut secs = days_from_civil(year, month, day) * 86_400;
        let parsed_clock = match clock {
            None => None,
            Some(clock) => {
                let (time, offset) = split_offset(clock)?;
                let mut fields = time.split(':');
                let hour: i64 = fields.next()?.parse().ok()?;
                let minute: i64 = fields.next()?.parse().ok()?;
                let second: i64 = match fields.next() {
                    Some(second) => second.split('.').next()?.parse().ok()?,
                    None => 0,
                };
                if fields.next().is_some() || hour > 23 || minute > 59 || second > 60 {
                    return None;
                }
                secs += hour * 3600 + minute * 60 + second - offset;
                Some((hour as u32, minute as u32))
            }
        };
        if secs < 0 {
            return None;
        }
        Some(Self {
            at: secs as u64,
            month: month as usize,
            day,
            clock: parsed_clock,
        })
    }

    pub fn is_resting(self) -> bool {
        self.at > now_secs()
    }

    pub fn label(self) -> String {
        let date = format!("{} {}", MONTHS[self.month - 1], self.day);
        match self.clock {
            Some((hour, minute)) => format!("{date} {hour:02}:{minute:02}"),
            None => date,
        }
    }
}

fn split_offset(clock: &str) -> Option<(&str, i64)> {
    let clock = clock.trim();
    if let Some(time) = clock.strip_suffix(['Z', 'z']) {
        return Some((time, 0));
    }
    let at = clock.rfind(['+', '-'])?;
    let (time, offset) = clock.split_at(at);
    let sign = if offset.starts_with('-') { -1 } else { 1 };
    let offset = &offset[1..];
    let (hours, minutes) = match offset.split_once(':') {
        Some((hours, minutes)) => (hours, minutes),
        None if offset.len() == 4 => (&offset[..2], &offset[2..]),
        None => (offset, "0"),
    };
    let hours: i64 = hours.parse().ok()?;
    let minutes: i64 = minutes.parse().ok()?;
    Some((time, sign * (hours * 3600 + minutes * 60)))
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if leap(year) => 29,
        _ => 28,
    }
}

fn leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted = (month as i64 + 9) % 12;
    let day_of_year = (153 * shifted + 2) / 5 + day as i64 - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_or_an_rfc3339_time_is_read() {
        let date = RestUntil::parse("2027-01-07").unwrap();
        assert_eq!(date.label(), "Jan 7");
        assert_eq!(date.at, 1_799_280_000);
        let time = RestUntil::parse("2027-01-07T09:30:00Z").unwrap();
        assert_eq!(time.label(), "Jan 7 09:30");
        assert_eq!(time.at, date.at + 9 * 3600 + 30 * 60);
        let offset = RestUntil::parse("2027-01-07T09:30:00+02:00").unwrap();
        assert_eq!(offset.at, time.at - 2 * 3600);
    }

    #[test]
    fn nothing_that_is_not_a_date_is_read() {
        for text in [
            "",
            "tomorrow",
            "2027-13-01",
            "2027-02-30",
            "2027-01-07T25:00:00Z",
            "2027-01-07 9",
            "1969-12-31",
        ] {
            assert!(RestUntil::parse(text).is_none(), "{text:?}");
        }
        assert!(RestUntil::parse("2024-02-29").is_some());
        assert!(RestUntil::parse("2027-02-29").is_none());
    }

    #[test]
    fn a_past_date_is_not_resting() {
        let past = RestUntil::parse("2020-01-01").unwrap();
        assert!(!past.is_resting());
        let future = RestUntil::parse("2999-01-01").unwrap();
        assert!(future.is_resting());
    }
}
