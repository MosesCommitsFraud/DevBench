//! Times in transcripts: milliseconds since 1970, parsed from ISO strings.

use std::time::{SystemTime, UNIX_EPOCH};

use jiff::Timestamp;

/// Now, in milliseconds since 1970.
pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_millis() as i64).unwrap_or(0)
}

/// An ISO time with a zone ("…Z", "…+01:00") or a bare day (read as UTC midnight); anything else
/// is not a time.
pub fn parse_ms(value: &str) -> Option<i64> {
    let value = value.trim();
    if let Ok(at) = value.parse::<Timestamp>() {
        return Some(at.as_millisecond());
    }
    if value.len() == 10 {
        let day: jiff::civil::Date = value.parse().ok()?;
        return day.to_zoned(jiff::tz::TimeZone::UTC).ok().map(|at| at.timestamp().as_millisecond());
    }
    None
}

/// Milliseconds as whole seconds since 1970, none before it.
pub fn secs(ms: i64) -> u64 {
    ms.max(0) as u64 / 1000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_times_and_days() {
        let ms = parse_ms("2026-03-01T10:00:00Z").unwrap();
        assert_eq!(parse_ms("2026-03-01T11:00:00.250+01:00"), Some(ms + 250));
        assert_eq!(parse_ms("2026-03-01"), parse_ms("2026-03-01T00:00:00Z"));
        assert_eq!(parse_ms("yesterday"), None);
        assert_eq!(secs(ms + 999), secs(ms));
    }
}
