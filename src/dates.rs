//! Date cleanup: turns the several date styles Paizo shows into `dd-mmm-yy`.

use chrono::{Duration, Local, NaiveDate};

/// Normalize date strings to `dd-mmm-yy`.
pub fn normalize_date(date_str: &str) -> String {
    let today = Local::now().date_naive();
    let trimmed = date_str.trim();

    // Format 1: "Saturday" / "Monday" etc. (within last week)
    let weekdays = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    if weekdays.contains(&trimmed) {
        for days_ago in 0..7 {
            let candidate = today - Duration::days(days_ago);
            let weekday_name = candidate.format("%A").to_string();
            if weekday_name == trimmed {
                return candidate.format("%d-%b-%y").to_string();
            }
        }
    }

    // Format 2: "Sat, Oct 3, 2026" (single-digit day from <time> element)
    if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%a, %b %e, %Y") {
        return d.format("%d-%b-%y").to_string();
    }

    // Format 3: "Sat, Mar 15, 2025" (two-digit day)
    if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%a, %b %d, %Y") {
        return d.format("%d-%b-%y").to_string();
    }

    // Format 4: Already in "15-Mar-25" form
    if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%d-%b-%y") {
        return d.format("%d-%b-%y").to_string();
    }

    // Fallback
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_long_date_zero_padded() {
        assert_eq!(normalize_date("Sat, Mar 15, 2025"), "15-Mar-25");
    }

    #[test]
    fn test_long_date_single_digit() {
        assert_eq!(normalize_date("Sat, Oct 3, 2026"), "03-Oct-26");
    }

    #[test]
    fn test_already_normalized() {
        assert_eq!(normalize_date("03-Oct-26"), "03-Oct-26");
    }

    #[test]
    fn test_fallback_unknown() {
        assert_eq!(normalize_date("  some garbage  "), "some garbage");
    }

    #[test]
    fn test_whitespace_trimming() {
        assert_eq!(normalize_date("  Sat, Oct 3, 2026  "), "03-Oct-26");
    }
}
