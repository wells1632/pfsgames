//! Date cleanup: turns the several date styles Paizo shows into ISO
//! `yyyy-mm-dd`. That form sorts correctly even as plain text (CSV), and the
//! Excel writer turns it into a real date cell.

use chrono::{Datelike, Duration, NaiveDate};

const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// Understand the date styles the site uses. `today` is passed in (rather than
/// read from the clock) so the weekday-only dates can be tested.
pub fn parse_date(date_str: &str, today: NaiveDate) -> Option<NaiveDate> {
    let trimmed = date_str.trim();

    // "Saturday" / "Monday" etc.: the most recent such day within the last week.
    if WEEKDAYS.contains(&trimmed) {
        return (0..7)
            .map(|days_ago| today - Duration::days(days_ago))
            .find(|d| d.format("%A").to_string() == trimmed);
    }

    // "Sat, Oct 3, 2026" (single-digit day), "Sat, Mar 15, 2025" (two-digit
    // day), the older "15-Mar-25", and ISO "2025-03-15".
    [
        "%a, %b %e, %Y",
        "%a, %b %d, %Y",
        "%b %e, %Y", // older sessions: no weekday, e.g. "Oct 3, 2017"
        "%b %d, %Y",
        "%B %e, %Y",
        "%d-%b-%y",
        "%Y-%m-%d",
    ]
    .iter()
    .find_map(|fmt| NaiveDate::parse_from_str(trimmed, fmt).ok())
}

/// ISO `yyyy-mm-dd`, or the original text (trimmed) if it isn't a date.
pub fn normalize_date(date_str: &str, today: NaiveDate) -> String {
    match parse_date(date_str, today) {
        Some(d) => d.format("%Y-%m-%d").to_string(),
        None => date_str.trim().to_string(),
    }
}

/// Reads an ISO date back as (year, month, day); None if it isn't one.
pub fn parse_iso(s: &str) -> Option<(u16, u8, u8)> {
    let d = NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok()?;
    Some((
        u16::try_from(d.year()).ok()?,
        d.month() as u8,
        d.day() as u8,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixed "today": Wednesday 7 October 2026.
    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 10, 7).unwrap()
    }

    #[test]
    fn test_long_date_zero_padded() {
        assert_eq!(normalize_date("Sat, Mar 15, 2025", today()), "2025-03-15");
    }

    #[test]
    fn test_long_date_single_digit() {
        assert_eq!(normalize_date("Sat, Oct 3, 2026", today()), "2026-10-03");
    }

    #[test]
    fn test_date_without_weekday_is_converted() {
        assert_eq!(normalize_date("Oct 3, 2017", today()), "2017-10-03");
        assert_eq!(normalize_date("Mar 15, 2017", today()), "2017-03-15");
        assert_eq!(normalize_date("October 3, 2017", today()), "2017-10-03");
    }

    #[test]
    fn test_old_dd_mmm_yy_form_is_converted() {
        assert_eq!(normalize_date("03-Oct-26", today()), "2026-10-03");
    }

    #[test]
    fn test_iso_is_left_alone() {
        assert_eq!(normalize_date("2026-10-03", today()), "2026-10-03");
    }

    #[test]
    fn test_fallback_unknown() {
        assert_eq!(normalize_date("  some garbage  ", today()), "some garbage");
    }

    #[test]
    fn test_whitespace_trimming() {
        assert_eq!(
            normalize_date("  Sat, Oct 3, 2026  ", today()),
            "2026-10-03"
        );
    }

    #[test]
    fn weekday_names_resolve_relative_to_today() {
        assert_eq!(normalize_date("Saturday", today()), "2026-10-03");
        assert_eq!(normalize_date("Thursday", today()), "2026-10-01"); // 6 days back
        assert_eq!(normalize_date("Wednesday", today()), "2026-10-07"); // today itself
    }

    #[test]
    fn normalized_dates_sort_in_time_order_as_text() {
        let mut dates = vec![
            normalize_date("Fri, Jan 2, 2026", today()),
            normalize_date("Mon, Dec 1, 2025", today()),
            normalize_date("Sat, Oct 3, 2026", today()),
        ];
        dates.sort();
        assert_eq!(dates, ["2025-12-01", "2026-01-02", "2026-10-03"]);
    }

    #[test]
    fn parse_iso_round_trip() {
        assert_eq!(parse_iso("2026-10-03"), Some((2026, 10, 3)));
        assert_eq!(parse_iso("Saturday"), None);
        assert_eq!(parse_iso("03-Oct-26"), None);
    }
}
