//! The words on a card.

use std::time::{Duration, SystemTime};

use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::Heading;

/// A length as a clock shows it: `1:05`, `1:02:05`.
pub fn length_text(length: Duration) -> String {
    let seconds = length.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// A file's size in the largest unit that keeps it at 1 or more.
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64 / 1024.;
    let mut unit = 0;
    while size >= 1024. && unit + 1 < UNITS.len() {
        size /= 1024.;
        unit += 1;
    }
    // One decimal while the number is short, none once it has three digits.
    if size < 99.95 {
        format!("{size:.1} {}", UNITS[unit])
    } else {
        format!("{size:.0} {}", UNITS[unit])
    }
}

/// When an item was made, as much as its heading leaves unsaid: the time
/// under Today and Yesterday, the weekday and time under This week, and
/// the date under the rest.
pub fn when_text(made: SystemTime, heading: Heading, zone: &TimeZone) -> String {
    let Ok(made) = Timestamp::try_from(made) else {
        return String::new();
    };
    let format = match heading {
        Heading::Today | Heading::Yesterday => "%H:%M",
        Heading::ThisWeek => "%a %H:%M",
        Heading::ThisMonth | Heading::Older => "%b %-d, %Y",
    };
    zone.to_datetime(made).strftime(format).to_string()
}

/// How a match id reads on a card and in the player: `Match 81038409`.
pub fn match_text(match_id: &str) -> String {
    format!("Match {match_id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_reads_as_minutes_and_seconds_with_hours_when_there_are_any() {
        assert_eq!(length_text(Duration::from_secs(5)), "0:05");
        assert_eq!(length_text(Duration::from_secs(65)), "1:05");
        assert_eq!(length_text(Duration::from_millis(65_900)), "1:05");
        assert_eq!(length_text(Duration::from_secs(3725)), "1:02:05");
    }

    #[test]
    fn a_size_is_in_the_unit_that_fits_it() {
        assert_eq!(size_text(512), "512 B");
        assert_eq!(size_text(1536), "1.5 KB");
        assert_eq!(size_text(20 * 1024 * 1024), "20.0 MB");
        assert_eq!(size_text(250 * 1024 * 1024), "250 MB");
        assert_eq!(size_text(1024 * 1024 * 1024 * 3 / 2), "1.5 GB");
        assert_eq!(size_text(5000 * 1024 * 1024 * 1024 * 1024), "5000 TB");
    }

    #[test]
    fn when_says_what_the_heading_does_not() {
        let zone = TimeZone::fixed(jiff::tz::offset(2));
        // Tuesday 8 December 2026, 19:03 UTC: 21:03 in the zone.
        let made = SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_756_580);
        let when = |heading| when_text(made, heading, &zone);

        assert_eq!(when(Heading::Today), "21:03");
        assert_eq!(when(Heading::Yesterday), "21:03");
        assert_eq!(when(Heading::ThisWeek), "Tue 21:03");
        assert_eq!(when(Heading::ThisMonth), "Dec 8, 2026");
        assert_eq!(when(Heading::Older), "Dec 8, 2026");
    }
}
