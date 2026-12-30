//! Shared UTC time-range filtering for the log and capture list pages.
//!
//! The query-string contract matches the Logs page: `from` and `to` are
//! `YYYY-MM-DDTHH:MM:SS` (or minute precision) in UTC. Both ends are inclusive,
//! and `to` includes the whole named second. A value the reader cannot parse is
//! ignored rather than rejected, so a stale link still renders the page.

use chrono::{DateTime, Duration, NaiveDateTime, Utc};

/// An optional UTC range, parsed from a list page's `from`/`to` query values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TimeRange {
    /// Inclusive lower bound.
    pub from: Option<DateTime<Utc>>,
    /// Inclusive upper bound, to the end of the named second.
    pub to: Option<DateTime<Utc>>,
}

impl TimeRange {
    /// Parses both ends; an absent or unreadable value clears that end.
    #[must_use]
    pub fn from_params(from: Option<&str>, to: Option<&str>) -> Self {
        Self {
            from: from.and_then(parse_datetime_local),
            to: to.and_then(parse_datetime_local),
        }
    }

    /// Whether `at` falls inside the range.
    ///
    /// `to` names a whole second, so a timestamp at `10:00:00.500` is inside a
    /// range ending at `10:00:00`.
    #[must_use]
    pub fn contains(&self, at: DateTime<Utc>) -> bool {
        if self.from.is_some_and(|from| at < from) {
            return false;
        }
        if self.to.is_some_and(|to| at >= to + Duration::seconds(1)) {
            return false;
        }
        true
    }

    /// Appends the active bounds to a pager URL as query parameters.
    pub fn push_query(&self, url: &mut String) {
        if let Some(from) = self.from {
            url.push_str("&from=");
            url.push_str(&from.format("%Y-%m-%dT%H:%M:%S").to_string());
        }
        if let Some(to) = self.to {
            url.push_str("&to=");
            url.push_str(&to.format("%Y-%m-%dT%H:%M:%S").to_string());
        }
    }
}

/// `2026-09-26T10:00:00` (a `datetime-local` with `step="1"`) or
/// `2026-09-26T10:00` (minute granularity). Treated as UTC.
fn parse_datetime_local(value: &str) -> Option<DateTime<Utc>> {
    NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M"))
        .ok()
        .map(|value| value.and_utc())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .expect("the fixture instant should parse")
            .with_timezone(&Utc)
    }

    #[test]
    fn parses_both_boundaries_and_ignores_unreadable_values() {
        let range = TimeRange::from_params(Some("2026-09-26T10:00"), Some("bad"));

        assert_eq!(range.from, Some(at("2026-09-26T10:00:00Z")));
        assert_eq!(range.to, None);
        assert_eq!(
            TimeRange::from_params(Some(""), Some("")),
            TimeRange::default()
        );
    }

    #[test]
    fn includes_both_bounds_and_the_whole_to_second() {
        let range =
            TimeRange::from_params(Some("2026-09-26T10:00:00"), Some("2026-09-26T10:00:01"));

        assert!(!range.contains(at("2026-09-26T09:59:59.999Z")));
        assert!(range.contains(at("2026-09-26T10:00:00.000Z")));
        assert!(range.contains(at("2026-09-26T10:00:01.500Z")));
        assert!(!range.contains(at("2026-09-26T10:00:02.000Z")));
    }

    #[test]
    fn appends_only_the_active_bounds() {
        let range = TimeRange::from_params(Some("2026-09-26T10:00:00"), None);
        let mut url = String::from("/captures?page=2");

        range.push_query(&mut url);

        assert_eq!(url, "/captures?page=2&from=2026-09-26T10:00:00");
    }
}
