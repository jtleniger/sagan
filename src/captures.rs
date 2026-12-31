//! The Captures section: how often the camera takes a picture, and the files
//! it has written.
//!
//! The shape of the `captures` row's JSON payload and the rules the page's form enforces.
//! `crate::models::app_settings` stores it; `crate::jobs::capture` reads the interval to
//! decide which schedule slot a tick belongs to. The `/captures` page reads the
//! capture directory's `<taken_at_ms>.jpg` files directly, with no database table.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::time_range::TimeRange;

/// The `section` value the Captures payload is stored under.
pub const SECTION: &str = "captures";

/// The slowest `every_minutes` interval: a day. Anything slower is `DailyAt`.
pub const MAX_MINUTES: u32 = 1440;

/// The form's three radio values, in the order the page shows them. The radios in
/// `assets/views/configuration/index.html` are these, spelled the same way.
pub const KINDS: [&str; 3] = ["every_minutes", "hourly", "daily_at"];

/// The Captures section's configuration. A key added later is a new field with
/// `#[serde(default)]`, so a row written before the key existed still reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureSettings {
    pub interval: CaptureInterval,
}

/// Capture cards listed per page.
pub const CAPTURES_PER_PAGE: u64 = 24;

/// The rolling window the dashboard's Captures tile counts, in hours.
pub const DASHBOARD_WINDOW_HOURS: i64 = 24;

/// The query-string contract of `GET /captures`.
#[derive(Debug, Clone, Deserialize)]
pub struct CapturesParams {
    pub page: Option<u64>,
    pub from: Option<String>,
    pub to: Option<String>,
}

/// [`CapturesParams`] after parsing: the filter and the page the reader actually uses.
#[derive(Debug, Clone, Default)]
pub struct CapturesQuery {
    /// 1-based; 0 becomes 1.
    pub page: u64,
    /// The shared UTC time range.
    pub range: TimeRange,
}

impl CapturesQuery {
    /// Drops invalid values so a hand-edited URL still renders the captures.
    #[must_use]
    pub fn from_params(params: &CapturesParams) -> Self {
        Self {
            page: params.page.unwrap_or(1).max(1),
            range: TimeRange::from_params(params.from.as_deref(), params.to.as_deref()),
        }
    }
}

/// One stored capture: its file name and the instant the name carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureEntry {
    pub filename: String,
    pub taken_at: DateTime<Utc>,
}

impl CaptureEntry {
    /// The file's path inside `dir`; the name was validated when the entry was made.
    #[must_use]
    pub fn path(&self, dir: &Path) -> PathBuf {
        dir.join(&self.filename)
    }

    /// Parses `<taken_at_ms>.jpg`; everything else is foreign to this page.
    fn from_name(name: &str) -> Option<Self> {
        let stem = name.strip_suffix(".jpg")?;
        if stem.is_empty() || !stem.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let taken_at_ms = stem.parse::<i64>().ok()?;
        let taken_at = DateTime::from_timestamp_millis(taken_at_ms)?;
        Some(Self {
            filename: name.to_string(),
            taken_at,
        })
    }
}

/// One rendered page of captures, with the totals the pager needs.
#[derive(Debug, Clone)]
pub struct CapturePage {
    pub entries: Vec<CaptureEntry>,
    pub page: u64,
    pub total_pages: u64,
    pub total_items: u64,
}

/// Every valid `<taken_at_ms>.jpg` file in `dir`, unsorted.
///
/// A missing or unreadable directory is empty, never an error: the pages must
/// still render before the first capture. Partial files (`.partial.jpg`),
/// foreign names and files whose name is not a representable timestamp are
/// skipped.
fn valid_entries(dir: &Path) -> Vec<CaptureEntry> {
    let mut entries = Vec::new();

    if let Ok(read_dir) = std::fs::read_dir(dir) {
        for entry in read_dir.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if let Some(capture) = CaptureEntry::from_name(name) {
                entries.push(capture);
            }
        }
    }

    entries
}

/// Every valid `<taken_at_ms>.jpg` file in `dir`, oldest first.
///
/// Uses the same name validation as [`read_page`]: a missing or unreadable directory is
/// empty, and foreign names, partial files and non-files are excluded.
#[must_use]
pub fn all_entries(dir: &Path) -> Vec<CaptureEntry> {
    let mut entries = valid_entries(dir);
    entries.sort_unstable_by_key(|entry| entry.taken_at);
    entries
}

/// Lists the valid capture files in `dir`, newest first, and slices out the
/// requested page.
///
/// A missing or unreadable directory is an empty page, never an error: the page
/// must still render before the first capture. Partial files (`.partial.jpg`),
/// foreign names and files whose name is not a representable timestamp are
/// skipped.
#[must_use]
pub fn read_page(dir: &Path, query: &CapturesQuery) -> CapturePage {
    let mut entries = valid_entries(dir);
    entries.retain(|entry| query.range.contains(entry.taken_at));

    entries.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.taken_at));

    let total_items = entries.len() as u64;
    let total_pages = total_items.div_ceil(CAPTURES_PER_PAGE).max(1);
    let page = query.page.clamp(1, total_pages);
    let page_offset = usize::try_from((page - 1) * CAPTURES_PER_PAGE).unwrap_or(usize::MAX);
    let mut page_entries = entries.split_off(page_offset.min(entries.len()));
    page_entries.truncate(usize::try_from(CAPTURES_PER_PAGE).unwrap_or(usize::MAX));

    CapturePage {
        entries: page_entries,
        page,
        total_pages,
        total_items,
    }
}

/// What the dashboard's Captures tile reads: succeeded capture runs in the rolling window and
/// the schedule slots the configured interval placed in the same window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureActivity {
    pub count: u64,
    /// `None` when the latest slot cannot be resolved on the server's clock (a spring-forward
    /// gap), so the tile shows Unknown rather than a fabricated expectation.
    pub expected: Option<u64>,
}

impl CaptureActivity {
    /// Pairs a recorded success count for `[now - window, now]` with the schedule slots the
    /// configured interval expected over the same window.
    #[must_use]
    pub fn new(
        count: u64,
        interval: CaptureInterval,
        now: DateTime<Local>,
        window: Duration,
    ) -> Self {
        Self {
            count,
            expected: interval.slots_in_window(now, window),
        }
    }
}

/// Finds one valid capture in `dir`, rejecting traversal and foreign file names.
#[must_use]
pub fn find(dir: &Path, filename: &str) -> Option<CaptureEntry> {
    let entry = CaptureEntry::from_name(filename)?;
    entry.path(dir).is_file().then_some(entry)
}

/// How often the camera takes a picture, stored as `{"kind": …}`.
///
/// `Hourly` is spelled out rather than left as `every_minutes` with 60 minutes: it is one of the
/// three choices the page offers, and a row should say which one the reader picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptureInterval {
    /// Every `minutes` minutes, 1..=`MAX_MINUTES`.
    EveryMinutes { minutes: u32 },
    /// Once an hour.
    Hourly,
    /// Once a day at `hour`:`minute`, on the server's own clock.
    DailyAt { hour: u8, minute: u8 },
}

impl Default for CaptureInterval {
    /// What an unsaved Captures section runs on: hourly. Cheap on a Pi, frequent enough to be
    /// visibly working.
    fn default() -> Self {
        Self::Hourly
    }
}

impl CaptureInterval {
    /// The form radio this interval is chosen by — always one of [`KINDS`].
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::EveryMinutes { .. } => "every_minutes",
            Self::Hourly => "hourly",
            Self::DailyAt { .. } => "daily_at",
        }
    }

    /// The number input's value, `None` when the interval is not an `every_minutes` one.
    #[must_use]
    pub const fn minutes(&self) -> Option<u32> {
        match *self {
            Self::EveryMinutes { minutes } => Some(minutes),
            _ => None,
        }
    }

    /// The `time` input's value, `None` when the interval is not a `daily_at` one.
    #[must_use]
    pub fn at(&self) -> Option<String> {
        match *self {
            Self::DailyAt { hour, minute } => Some(format!("{hour:02}:{minute:02}")),
            _ => None,
        }
    }

    /// One line for the Captures section, e.g. `Every 5 minutes`.
    #[must_use]
    pub fn describe(&self) -> String {
        match *self {
            Self::EveryMinutes { minutes: 1 } => "Every minute".to_string(),
            Self::EveryMinutes { minutes } => format!("Every {minutes} minutes"),
            Self::Hourly => "Every hour".to_string(),
            Self::DailyAt { hour, minute } => format!("Every day at {hour:02}:{minute:02}"),
        }
    }

    /// The most recent schedule slot at or before `now`, on the server's own clock, as UTC.
    ///
    /// The interval is whole minutes on the server's clock — the clock the page's
    /// `Every day at 03:00` is written against. Minutes count from midnight, so an interval
    /// that does not divide a day (7 minutes, say) restarts at midnight rather than drifting
    /// across it. `EveryMinutes{n}` therefore lands on `floor(minute_of_day / n) * n`: a tick
    /// that arrives late still resolves to the slot it was meant for.
    ///
    /// `None` when that wall-clock instant does not exist — a slot inside a spring-forward
    /// gap. The plan accepts the resulting skip rather than adding zone machinery.
    #[must_use]
    pub fn latest_slot(&self, now: DateTime<Local>) -> Option<DateTime<Utc>> {
        to_utc(self.latest_local(now))
    }

    /// The next schedule slot strictly after `now`, on the server's own clock, as UTC.
    ///
    /// Display only — the page's "next due" column. `None` under the same clock edge as
    /// [`CaptureInterval::latest_slot`].
    #[must_use]
    pub fn next_slot(&self, now: DateTime<Local>) -> Option<DateTime<Utc>> {
        to_utc(self.next_local(now))
    }

    /// The latest slot as a wall-clock instant, before zone resolution.
    fn latest_local(self, now: DateTime<Local>) -> NaiveDateTime {
        let date = now.date_naive();
        let minute_of_day = now.hour() * 60 + now.minute();
        match self {
            Self::EveryMinutes { minutes } => {
                let minutes = minutes.max(1);
                at_minute(date, minute_of_day / minutes * minutes)
            }
            Self::Hourly => at_minute(date, now.hour() * 60),
            Self::DailyAt { hour, minute } => {
                let today = at_minute(date, u32::from(hour) * 60 + u32::from(minute));
                if now.naive_local() >= today {
                    today
                } else {
                    today - Duration::days(1)
                }
            }
        }
    }

    /// How many schedule slots fall in `[now - window, now]`, following the same wall-clock
    /// grid as [`CaptureInterval::latest_slot`].
    ///
    /// `None` when a slot cannot resolve on the server's zone (a spring-forward gap). The walk
    /// steps one slot at a time from the latest slot, so the accepted minimum interval bounds
    /// the loop at a day's worth of slots.
    #[must_use]
    pub fn slots_in_window(&self, now: DateTime<Local>, window: Duration) -> Option<u64> {
        let cutoff = now.with_timezone(&Utc) - window;
        let mut slot = self.latest_slot(now)?;
        let mut count: u64 = 0;
        while slot >= cutoff {
            count += 1;
            let earlier = (slot - Duration::seconds(1)).with_timezone(&Local);
            let previous = self.latest_slot(earlier)?;
            if previous >= slot {
                return None;
            }
            slot = previous;
        }
        Some(count)
    }

    /// The next slot as a wall-clock instant, before zone resolution.
    fn next_local(self, now: DateTime<Local>) -> NaiveDateTime {
        let date = now.date_naive();
        let minute_of_day = now.hour() * 60 + now.minute();
        match self {
            Self::EveryMinutes { minutes } => {
                let minutes = minutes.max(1);
                let next = (minute_of_day / minutes + 1) * minutes;
                if next >= 1440 {
                    at_minute(date + Duration::days(1), next - 1440)
                } else {
                    at_minute(date, next)
                }
            }
            Self::Hourly => {
                if now.hour() == 23 {
                    at_minute(date + Duration::days(1), 0)
                } else {
                    at_minute(date, (now.hour() + 1) * 60)
                }
            }
            Self::DailyAt { hour, minute } => {
                let today = at_minute(date, u32::from(hour) * 60 + u32::from(minute));
                if now.naive_local() < today {
                    today
                } else {
                    today + Duration::days(1)
                }
            }
        }
    }
}

/// `date` at `minute_of_day` minutes past midnight, on the second.
fn at_minute(date: NaiveDate, minute_of_day: u32) -> NaiveDateTime {
    let hour = minute_of_day / 60;
    let minute = minute_of_day % 60;
    date.and_hms_opt(hour, minute, 0).unwrap_or_else(|| {
        date.and_hms_opt(0, 0, 0)
            .expect("midnight is always a valid time")
    })
}

/// A wall-clock instant on the server's zone, as UTC.
///
/// `None` when the zone has no such instant (a spring-forward gap); an ambiguous instant
/// (fall-back) resolves to the earlier of the two, which is the one a slot boundary means.
fn to_utc(local: NaiveDateTime) -> Option<DateTime<Utc>> {
    Local
        .from_local_datetime(&local)
        .earliest()
        .map(|at| at.with_timezone(&Utc))
}

/// The Captures section's form, as submitted.
#[derive(Debug, Deserialize)]
pub struct CaptureParams {
    /// The radio: one of [`KINDS`]. Empty when a hand-made POST names no radio.
    #[serde(default)]
    pub kind: String,
    /// The number input — read only when `kind` is `every_minutes`.
    pub minutes: Option<String>,
    /// The `time` input, `HH:MM` — read only when `kind` is `daily_at`.
    pub at: Option<String>,
}

impl CaptureParams {
    /// The interval the form describes.
    ///
    /// The field rules live here, not in the handler, so the page and any future reader reject the
    /// same input with the same words.
    ///
    /// # Errors
    /// The message to show on the page when the submission cannot be read as an interval.
    pub fn interval(&self) -> Result<CaptureInterval, String> {
        parse_interval(
            &self.kind,
            self.minutes.as_deref(),
            self.at.as_deref(),
            "Choose how often the camera should capture.",
        )
    }
}

/// Parses an interval-form submission shared by the Captures and Backups forms.
///
/// `choose_message` is the page-specific message shown when no known radio was chosen.
///
/// # Errors
/// The message to show on the page when the submission cannot be read as an interval.
pub fn parse_interval(
    kind: &str,
    minutes: Option<&str>,
    at: Option<&str>,
    choose_message: &str,
) -> Result<CaptureInterval, String> {
    match kind {
        "hourly" => Ok(CaptureInterval::Hourly),
        "every_minutes" => {
            let minutes = minutes
                .unwrap_or_default()
                .trim()
                .parse::<u32>()
                .map_err(|_| "Enter a whole number of minutes.".to_string())?;
            if !(1..=MAX_MINUTES).contains(&minutes) {
                return Err(format!("Minutes must be between 1 and {MAX_MINUTES}."));
            }
            Ok(CaptureInterval::EveryMinutes { minutes })
        }
        "daily_at" => parse_time(at.unwrap_or_default()),
        _ => Err(choose_message.to_string()),
    }
}

/// `HH:MM` on the server's clock → a `daily_at` interval.
fn parse_time(text: &str) -> Result<CaptureInterval, String> {
    const MESSAGE: &str = "Enter a time of day as HH:MM.";
    let (hour, minute) = text
        .trim()
        .split_once(':')
        .ok_or_else(|| MESSAGE.to_string())?;
    let hour = hour.trim().parse::<u8>().map_err(|_| MESSAGE.to_string())?;
    let minute = minute
        .trim()
        .parse::<u8>()
        .map_err(|_| MESSAGE.to_string())?;
    if hour > 23 || minute > 59 {
        return Err(MESSAGE.to_string());
    }
    Ok(CaptureInterval::DailyAt { hour, minute })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A form as the page would submit it.
    fn params(kind: &str, minutes: Option<&str>, at: Option<&str>) -> CaptureParams {
        CaptureParams {
            kind: kind.to_string(),
            minutes: minutes.map(ToString::to_string),
            at: at.map(ToString::to_string),
        }
    }

    #[test]
    fn stored_shape_is_the_on_disk_contract() {
        assert_eq!(
            serde_json::to_string(&CaptureSettings {
                interval: CaptureInterval::Hourly
            })
            .expect("the settings serialize"),
            r#"{"interval":{"kind":"hourly"}}"#
        );
        assert_eq!(
            serde_json::to_string(&CaptureSettings {
                interval: CaptureInterval::EveryMinutes { minutes: 5 }
            })
            .expect("the settings serialize"),
            r#"{"interval":{"kind":"every_minutes","minutes":5}}"#
        );
        assert_eq!(
            serde_json::to_string(&CaptureSettings {
                interval: CaptureInterval::DailyAt { hour: 3, minute: 0 }
            })
            .expect("the settings serialize"),
            r#"{"interval":{"kind":"daily_at","hour":3,"minute":0}}"#
        );
    }

    #[test]
    fn an_unsaved_section_runs_hourly() {
        assert_eq!(CaptureSettings::default().interval, CaptureInterval::Hourly);
    }

    #[test]
    fn every_kind_is_one_of_the_form_radios() {
        for interval in [
            CaptureInterval::EveryMinutes { minutes: 5 },
            CaptureInterval::Hourly,
            CaptureInterval::DailyAt { hour: 3, minute: 0 },
        ] {
            assert!(
                KINDS.contains(&interval.kind()),
                "{} is not a radio value",
                interval.kind()
            );
        }
    }

    #[test]
    fn describe_reads_as_the_page_shows_it() {
        assert_eq!(
            CaptureInterval::EveryMinutes { minutes: 1 }.describe(),
            "Every minute"
        );
        assert_eq!(
            CaptureInterval::EveryMinutes { minutes: 5 }.describe(),
            "Every 5 minutes"
        );
        assert_eq!(CaptureInterval::Hourly.describe(), "Every hour");
        assert_eq!(
            CaptureInterval::DailyAt { hour: 3, minute: 0 }.describe(),
            "Every day at 03:00"
        );
    }

    #[test]
    fn accepts_the_intervals_the_form_offers() {
        assert_eq!(
            params("every_minutes", Some("5"), None)
                .interval()
                .expect("5 minutes is valid"),
            CaptureInterval::EveryMinutes { minutes: 5 }
        );
        assert_eq!(
            params("hourly", None, None)
                .interval()
                .expect("hourly needs no fields"),
            CaptureInterval::Hourly
        );
        assert_eq!(
            params("daily_at", None, Some("03:00"))
                .interval()
                .expect("03:00 is a valid time"),
            CaptureInterval::DailyAt { hour: 3, minute: 0 }
        );
        assert_eq!(
            params("daily_at", None, Some("23:59"))
                .interval()
                .expect("23:59 is a valid time"),
            CaptureInterval::DailyAt {
                hour: 23,
                minute: 59
            }
        );
    }

    #[test]
    fn rejects_what_the_form_cannot_read() {
        assert_eq!(
            params("", Some(""), None)
                .interval()
                .expect_err("no radio is not an interval"),
            "Choose how often the camera should capture."
        );
        for minutes in ["", "abc"] {
            assert_eq!(
                params("every_minutes", Some(minutes), None)
                    .interval()
                    .expect_err("a non-number is not a minute count"),
                "Enter a whole number of minutes."
            );
        }
        for minutes in ["0", "1441"] {
            assert_eq!(
                params("every_minutes", Some(minutes), None)
                    .interval()
                    .expect_err("an out-of-range count is rejected"),
                "Minutes must be between 1 and 1440."
            );
        }
        for at in ["24:00", "03:60", "3"] {
            assert_eq!(
                params("daily_at", None, Some(at))
                    .interval()
                    .expect_err("an invalid time is rejected"),
                "Enter a time of day as HH:MM."
            );
        }
    }

    /// A wall-clock instant on the server's own zone.
    ///
    /// September has no transition in the zones CI runs in, so construction is unambiguous;
    /// `.single()` keeps that a fact rather than an assumption.
    fn local(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(year, month, day, hour, minute, second)
            .single()
            .expect("an unambiguous local time")
    }

    /// The instant a slot on the server's zone stands for, built the way `latest_slot` builds
    /// it — so the expectation cannot drift from the arithmetic under test.
    fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
        local(year, month, day, hour, minute, 0).with_timezone(&Utc)
    }

    #[test]
    fn latest_slot_lands_on_the_grid_at_or_before_now() {
        let now = local(2026, 9, 27, 13, 37, 12);
        assert_eq!(
            CaptureInterval::EveryMinutes { minutes: 5 }.latest_slot(now),
            Some(utc(2026, 9, 27, 13, 35))
        );
        // Minutes count from midnight: an interval longer than an hour still lands.
        assert_eq!(
            CaptureInterval::EveryMinutes { minutes: 120 }.latest_slot(now),
            Some(utc(2026, 9, 27, 12, 0))
        );
        assert_eq!(
            CaptureInterval::Hourly.latest_slot(now),
            Some(utc(2026, 9, 27, 13, 0))
        );
    }

    #[test]
    fn a_daily_slot_is_today_once_the_time_has_passed_and_yesterday_before() {
        let daily = CaptureInterval::DailyAt {
            hour: 3,
            minute: 30,
        };
        assert_eq!(
            daily.latest_slot(local(2026, 9, 27, 9, 0, 0)),
            Some(utc(2026, 9, 27, 3, 30)),
            "after the time of day, today's slot is the latest"
        );
        assert_eq!(
            daily.latest_slot(local(2026, 9, 27, 1, 0, 0)),
            Some(utc(2026, 9, 26, 3, 30)),
            "before the time of day, yesterday's slot is the latest"
        );
        assert_eq!(
            daily.latest_slot(local(2026, 9, 27, 3, 30, 0)),
            Some(utc(2026, 9, 27, 3, 30)),
            "the boundary instant itself belongs to today"
        );
    }

    #[test]
    fn next_slot_is_the_first_boundary_strictly_after_now() {
        let now = local(2026, 9, 27, 13, 37, 12);
        assert_eq!(
            CaptureInterval::EveryMinutes { minutes: 5 }.next_slot(now),
            Some(utc(2026, 9, 27, 13, 40))
        );
        assert_eq!(
            CaptureInterval::Hourly.next_slot(now),
            Some(utc(2026, 9, 27, 14, 0))
        );

        let daily = CaptureInterval::DailyAt {
            hour: 3,
            minute: 30,
        };
        assert_eq!(
            daily.next_slot(local(2026, 9, 27, 1, 0, 0)),
            Some(utc(2026, 9, 27, 3, 30))
        );
        assert_eq!(
            daily.next_slot(local(2026, 9, 27, 9, 0, 0)),
            Some(utc(2026, 9, 28, 3, 30))
        );
    }

    #[test]
    fn a_boundary_exactly_at_now_is_not_the_next_slot() {
        assert_eq!(
            CaptureInterval::EveryMinutes { minutes: 5 }.next_slot(local(2026, 9, 27, 13, 35, 0)),
            Some(utc(2026, 9, 27, 13, 40))
        );
        assert_eq!(
            CaptureInterval::EveryMinutes { minutes: 5 }.next_slot(local(2026, 9, 27, 23, 59, 30)),
            Some(utc(2026, 9, 28, 0, 0)),
            "a slot past midnight rolls the day over"
        );
        assert_eq!(
            CaptureInterval::Hourly.next_slot(local(2026, 9, 27, 23, 10, 0)),
            Some(utc(2026, 9, 28, 0, 0)),
            "hour 23 rolls to midnight rather than hour 24"
        );
    }

    #[test]
    fn counts_the_slots_expected_in_a_rolling_day() {
        let now = local(2026, 9, 27, 13, 37, 12);
        let day = Duration::hours(24);
        assert_eq!(CaptureInterval::Hourly.slots_in_window(now, day), Some(24));
        assert_eq!(
            CaptureInterval::EveryMinutes { minutes: 5 }.slots_in_window(now, day),
            Some(288)
        );
        assert_eq!(
            CaptureInterval::EveryMinutes { minutes: 1 }.slots_in_window(now, day),
            Some(1440)
        );
        assert_eq!(
            CaptureInterval::DailyAt {
                hour: 3,
                minute: 30
            }
            .slots_in_window(now, day),
            Some(1)
        );
        // Before today's daily time, yesterday's slot is the only one inside the day.
        assert_eq!(
            CaptureInterval::DailyAt {
                hour: 3,
                minute: 30
            }
            .slots_in_window(local(2026, 9, 27, 1, 0, 0), day),
            Some(1)
        );
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;

    fn fixture_dir() -> PathBuf {
        std::env::temp_dir().join(format!("sagan-captures-{}", uuid::Uuid::new_v4()))
    }

    fn capture_ms(value: &str) -> i64 {
        DateTime::parse_from_rfc3339(value)
            .expect("the fixture timestamp should parse")
            .timestamp_millis()
    }

    fn write_capture(dir: &Path, timestamp: &str, bytes: &[u8]) {
        std::fs::create_dir_all(dir).expect("the fixture dir should be creatable");
        let name = format!("{}.jpg", capture_ms(timestamp));
        std::fs::write(dir.join(name), bytes).expect("the fixture capture should be writable");
    }

    fn query(page: u64) -> CapturesQuery {
        CapturesQuery {
            page,
            ..CapturesQuery::default()
        }
    }

    #[test]
    fn lists_newest_first_and_ignores_foreign_or_partial_files() {
        let dir = fixture_dir();
        write_capture(&dir, "2026-09-26T10:00:00Z", b"old");
        write_capture(&dir, "2026-09-26T10:02:00Z", b"new");
        std::fs::write(dir.join("notes.txt"), b"foreign").expect("foreign file");
        std::fs::write(dir.join("1790000000.partial.jpg"), b"partial").expect("partial file");
        std::fs::write(dir.join("not-a-timestamp.jpg"), b"bad name").expect("bad name");

        let page = read_page(&dir, &query(1));
        let names: Vec<String> = page.entries.iter().map(|e| e.filename.clone()).collect();

        assert_eq!(
            names,
            vec![
                format!("{}.jpg", capture_ms("2026-09-26T10:02:00Z")),
                format!("{}.jpg", capture_ms("2026-09-26T10:00:00Z")),
            ]
        );
        assert_eq!(page.total_items, 2);
        assert_eq!(page.total_pages, 1);
    }

    #[test]
    fn filters_by_time_range_to_the_whole_to_second() {
        let dir = fixture_dir();
        write_capture(&dir, "2026-09-26T09:59:59Z", b"before");
        write_capture(&dir, "2026-09-26T10:00:00.500Z", b"inside");
        write_capture(&dir, "2026-09-26T10:00:01.500Z", b"after");

        let page = read_page(
            &dir,
            &CapturesQuery {
                page: 1,
                range: TimeRange::from_params(
                    Some("2026-09-26T10:00:00"),
                    Some("2026-09-26T10:00:00"),
                ),
            },
        );

        assert_eq!(page.entries.len(), 1);
        assert_eq!(
            page.entries[0].taken_at,
            DateTime::from_timestamp_millis(capture_ms("2026-09-26T10:00:00.500Z"))
                .expect("valid instant")
        );
    }

    #[test]
    fn all_entries_lists_oldest_first_and_ignores_foreign_files() {
        let dir = fixture_dir();
        write_capture(&dir, "2026-09-26T10:02:00Z", b"new");
        write_capture(&dir, "2026-09-26T10:00:00Z", b"old");
        std::fs::write(dir.join("notes.txt"), b"foreign").expect("foreign file");
        std::fs::write(dir.join("123.partial.jpg"), b"partial").expect("partial file");

        let names: Vec<String> = all_entries(&dir)
            .into_iter()
            .map(|entry| entry.filename)
            .collect();

        assert_eq!(
            names,
            vec![
                format!("{}.jpg", capture_ms("2026-09-26T10:00:00Z")),
                format!("{}.jpg", capture_ms("2026-09-26T10:02:00Z")),
            ]
        );
    }

    #[test]
    fn paginates_clamps_and_reports_totals() {
        let dir = fixture_dir();
        for minute in 0..26_u32 {
            write_capture(&dir, &format!("2026-09-26T10:{minute:02}:00Z"), b"frame");
        }

        let first = read_page(&dir, &query(1));
        assert_eq!(first.entries.len(), 24);
        assert_eq!(first.total_items, 26);
        assert_eq!(first.total_pages, 2);
        assert_eq!(
            first.entries[0].taken_at,
            DateTime::parse_from_rfc3339("2026-09-26T10:25:00Z")
                .expect("valid instant")
                .with_timezone(&Utc)
        );

        let second = read_page(&dir, &query(2));
        assert_eq!(second.entries.len(), 2);
        assert_eq!(second.page, 2);

        let clamped = read_page(&dir, &query(99));
        assert_eq!(clamped.page, 2);
        assert_eq!(clamped.entries.len(), 2);
    }

    #[test]
    fn missing_directory_is_an_empty_page() {
        let dir = fixture_dir();
        let page = read_page(&dir, &query(1));

        assert!(page.entries.is_empty());
        assert_eq!(page.total_items, 0);
        assert_eq!(page.total_pages, 1);
    }

    #[test]
    fn find_rejects_traversal_foreign_names_and_missing_files() {
        let dir = fixture_dir();
        write_capture(&dir, "2026-09-26T10:00:00Z", b"frame");
        let filename = format!("{}.jpg", capture_ms("2026-09-26T10:00:00Z"));

        assert!(find(&dir, &filename).is_some());
        for bad in [
            "../secret.jpg",
            "..%2Fsecret.jpg",
            "notes.txt",
            "1.partial.jpg",
            "999999999999999999999.jpg",
            "123.jpg",
        ] {
            assert!(find(&dir, bad).is_none(), "{bad} must not resolve");
        }
    }
}
