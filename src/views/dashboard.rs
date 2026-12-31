use chrono::{DateTime, Duration, Utc};
use serde::Serialize;

use crate::{
    backups::{BackupReading, FRESH_HOURS},
    captures::{CaptureActivity, DASHBOARD_WINDOW_HOURS},
    monitor::{DiskSample, SystemSample},
    views::system::{bytes, percent},
};

/// A disk at or above these limits is what the `Disk` tile calls out. The percentages are the
/// ones the System page's bars already use, so "nearly full" means the same thing on both pages;
/// the byte floors catch a small volume that is at a modest percentage while having almost no
/// room left for captures.
const DISK_PROBLEM_PERCENT: f32 = 90.0;
const DISK_OK_PERCENT: f32 = 75.0;
const DISK_PROBLEM_FREE_BYTES: u64 = 1024 * 1024 * 1024;
const DISK_OK_FREE_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// A dashboard status tile's severity — the colour of its badge.
#[derive(Debug, Clone, Copy)]
enum StatusLevel {
    /// Everything is as it should be. Green badge.
    Good,
    /// Worth watching, but not failing. Yellow badge.
    Ok,
    /// Needs attention. Red badge.
    Problem,
    /// No reading was taken, so no state can be claimed. Slate badge.
    Unknown,
}

impl StatusLevel {
    /// The badge's Tailwind classes: green, yellow or red, in that order.
    const fn css(self) -> &'static str {
        match self {
            Self::Good => "bg-emerald-100 text-emerald-800",
            Self::Ok => "bg-amber-100 text-amber-800",
            Self::Problem => "bg-red-100 text-red-800",
            Self::Unknown => "bg-slate-100 text-slate-600",
        }
    }

    /// The badge's text.
    const fn label(self) -> &'static str {
        match self {
            Self::Good => "Good",
            Self::Ok => "OK",
            Self::Problem => "Problem",
            Self::Unknown => "Unknown",
        }
    }
}

/// One tile in the dashboard's `Status` section.
#[derive(Debug, Serialize)]
pub struct StatusItemView {
    /// Display name, e.g. `Captures`.
    pub name: String,
    /// The badge's text, e.g. `Good`.
    pub status: String,
    /// The badge's Tailwind classes: green, yellow or red.
    pub status_css: String,
    /// The line under the name, e.g. `14 captures today`.
    pub text: String,
}

impl StatusItemView {
    fn new(name: &str, level: StatusLevel, text: &str) -> Self {
        Self {
            name: name.to_string(),
            status: level.label().to_string(),
            status_css: level.css().to_string(),
            text: text.to_string(),
        }
    }
}

/// The `Disk` tile: the room left on the volume the binary runs from.
fn disk_status(disk: Option<&DiskSample>) -> StatusItemView {
    let Some(disk) = disk else {
        return StatusItemView::new(
            "Disk",
            StatusLevel::Unknown,
            "No disk reported by this host",
        );
    };

    let used_percent = percent(disk.used_bytes, disk.total_bytes);
    let level =
        if used_percent >= DISK_PROBLEM_PERCENT || disk.available_bytes < DISK_PROBLEM_FREE_BYTES {
            StatusLevel::Problem
        } else if used_percent >= DISK_OK_PERCENT || disk.available_bytes < DISK_OK_FREE_BYTES {
            StatusLevel::Ok
        } else {
            StatusLevel::Good
        };

    StatusItemView::new(
        "Disk",
        level,
        &format!(
            "{} free of {}",
            bytes(disk.available_bytes),
            bytes(disk.total_bytes)
        ),
    )
}

/// The `Captures` tile: succeeded capture runs in the rolling window against the schedule's
/// expected slots. Caught up is Good, one missing is OK, two or more missing is a Problem; a
/// schedule edge the server's clock cannot resolve is Unknown.
fn captures_status(activity: &CaptureActivity) -> StatusItemView {
    let level = match activity.expected {
        None => StatusLevel::Unknown,
        Some(expected) if activity.count >= expected => StatusLevel::Good,
        Some(expected) if expected - activity.count == 1 => StatusLevel::Ok,
        Some(_) => StatusLevel::Problem,
    };
    let noun = if activity.count == 1 {
        "capture"
    } else {
        "captures"
    };
    let text = format!(
        "{} {noun} in the last {DASHBOARD_WINDOW_HOURS} hours",
        activity.count
    );
    StatusItemView::new("Captures", level, &text)
}

/// The `Backup` tile: the live bucket reading's age against [`FRESH_HOURS`].
fn backup_status(reading: &BackupReading, now: DateTime<Utc>) -> StatusItemView {
    match reading {
        BackupReading::Disabled => {
            StatusItemView::new("Backup", StatusLevel::Unknown, "Backup is disabled")
        }
        BackupReading::Unconfigured => {
            StatusItemView::new("Backup", StatusLevel::Unknown, "Backup is not configured")
        }
        BackupReading::Unavailable => StatusItemView::new(
            "Backup",
            StatusLevel::Unknown,
            "Could not reach the backup bucket",
        ),
        BackupReading::Listed(summary) => {
            let Some(latest) = summary.latest else {
                return if summary.count == 0 {
                    StatusItemView::new("Backup", StatusLevel::Problem, "No files backed up yet")
                } else {
                    StatusItemView::new(
                        "Backup",
                        StatusLevel::Unknown,
                        "Could not read the latest backup time",
                    )
                };
            };

            let age = (now - latest).max(Duration::zero());
            let level = if age > Duration::hours(FRESH_HOURS) {
                StatusLevel::Problem
            } else {
                StatusLevel::Good
            };
            let noun = if summary.count == 1 { "file" } else { "files" };
            StatusItemView::new(
                "Backup",
                level,
                &format!(
                    "{} {noun} backed up; latest {}",
                    summary.count,
                    age_label(age)
                ),
            )
        }
    }
}

/// A backup's age for the tile: minutes under an hour, hours under a day, then days.
fn age_label(age: Duration) -> String {
    let seconds = age.num_seconds().max(0);
    if seconds < 60 {
        return "just now".to_string();
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        let noun = if minutes == 1 { "minute" } else { "minutes" };
        return format!("{minutes} {noun} ago");
    }
    let hours = minutes / 60;
    if hours < 24 {
        let noun = if hours == 1 { "hour" } else { "hours" };
        return format!("{hours} {noun} ago");
    }
    let days = hours / 24;
    let noun = if days == 1 { "day" } else { "days" };
    format!("{days} {noun} ago")
}

/// Everything `assets/views/dashboard/index.html` reads beyond the shell's
/// `user`/`active` and the Live card's own `live` key (`crate::live`).
#[derive(Debug, Serialize)]
pub struct DashboardView {
    pub status: Vec<StatusItemView>,
}

impl DashboardView {
    /// The dashboard's tiles. `Captures` counts succeeded capture runs against the configured
    /// schedule, `Disk` is the live reading from the shared monitor, and `Backup` reads the
    /// configured bucket; `Reclaim` still stands in for a reading that is not wired up yet.
    #[must_use]
    pub fn new(
        sample: &SystemSample,
        captures: &CaptureActivity,
        backup: &BackupReading,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            status: vec![
                captures_status(captures),
                disk_status(sample.disk.as_ref()),
                backup_status(backup, now),
                StatusItemView::new(
                    "Reclaim",
                    StatusLevel::Good,
                    "Last reclaimed space at 2026-09-27 04:30:00 UTC; 1.2 GB freed",
                ),
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * MIB;

    /// A `DiskSample` with the fields the tile reads.
    fn disk(total: u64, available: u64) -> DiskSample {
        DiskSample {
            mount_point: "/".to_string(),
            file_system: "ext4".to_string(),
            total_bytes: total,
            used_bytes: total - available,
            available_bytes: available,
        }
    }

    #[test]
    fn every_status_level_gets_its_own_badge_colour() {
        let good = StatusLevel::Good.css();
        let ok = StatusLevel::Ok.css();
        let problem = StatusLevel::Problem.css();
        let unknown = StatusLevel::Unknown.css();

        assert!(good.contains("emerald"), "good should be green: {good}");
        assert!(ok.contains("amber"), "ok should be yellow: {ok}");
        assert!(problem.contains("red"), "problem should be red: {problem}");
        assert!(
            unknown.contains("slate"),
            "unknown should be grey: {unknown}"
        );
        // A tile that is good, ok and a problem must not look the same.
        assert_ne!(good, ok);
        assert_ne!(ok, problem);
        assert_ne!(good, problem);
    }

    #[test]
    fn disk_status_shows_the_free_and_total_space() {
        let item = disk_status(Some(&disk(24 * GIB, 10 * GIB)));

        assert_eq!(item.name, "Disk");
        assert_eq!(item.status, "Good");
        assert_eq!(item.text, "10.0 GiB free of 24.0 GiB");
    }

    #[test]
    fn disk_status_warns_at_three_quarters_used() {
        // 750 GiB of 1000 GiB used: the percentage alone decides, the free-space floor cannot.
        let item = disk_status(Some(&disk(1000 * GIB, 250 * GIB)));

        assert_eq!(item.status, "OK");
    }

    #[test]
    fn disk_status_fails_at_ninety_percent_used() {
        let item = disk_status(Some(&disk(1000 * GIB, 100 * GIB)));

        assert_eq!(item.status, "Problem");
    }

    #[test]
    fn disk_status_fails_on_a_large_volume_with_almost_no_room_left() {
        // 0.05% used is not the point: a capture will not fit.
        let item = disk_status(Some(&disk(1024 * GIB, 512 * MIB)));

        assert_eq!(item.status, "Problem");
        assert_eq!(item.text, "512.0 MiB free of 1024.0 GiB");
    }

    #[test]
    fn disk_status_warns_on_a_volume_with_little_room_left() {
        // 70% used, so the percentage alone would say Good: the free-space floor is the
        // only thing that makes this worth watching.
        let item = disk_status(Some(&disk(10 * GIB, 3 * GIB)));

        assert_eq!(item.status, "OK");
    }

    #[test]
    fn disk_status_claims_no_state_without_a_reading() {
        let item = disk_status(None);

        assert_eq!(item.name, "Disk");
        assert_eq!(item.status, "Unknown");
        assert_eq!(item.text, "No disk reported by this host");
    }

    #[test]
    fn captures_status_counts_a_rolling_day_and_marks_missing_slots() {
        let caught_up = captures_status(&CaptureActivity {
            count: 24,
            expected: Some(24),
        });
        assert_eq!(caught_up.name, "Captures");
        assert_eq!(caught_up.status, "Good");
        assert_eq!(caught_up.text, "24 captures in the last 24 hours");

        let one_missing = captures_status(&CaptureActivity {
            count: 23,
            expected: Some(24),
        });
        assert_eq!(one_missing.status, "OK");
        assert_eq!(one_missing.text, "23 captures in the last 24 hours");

        let behind = captures_status(&CaptureActivity {
            count: 14,
            expected: Some(24),
        });
        assert_eq!(behind.status, "Problem");
        assert_eq!(behind.text, "14 captures in the last 24 hours");

        let single = captures_status(&CaptureActivity {
            count: 1,
            expected: Some(24),
        });
        assert_eq!(single.status, "Problem");
        assert_eq!(single.text, "1 capture in the last 24 hours");
    }

    #[test]
    fn captures_status_is_unknown_when_the_schedule_cannot_resolve() {
        let item = captures_status(&CaptureActivity {
            count: 3,
            expected: None,
        });

        assert_eq!(item.name, "Captures");
        assert_eq!(item.status, "Unknown");
        assert_eq!(item.text, "3 captures in the last 24 hours");
    }

    fn instant(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .expect("the fixture instant should parse")
            .with_timezone(&Utc)
    }

    #[test]
    fn backup_status_names_disabled_unconfigured_and_unreachable_states() {
        let now = instant("2026-09-27T12:00:00Z");

        let disabled = backup_status(&BackupReading::Disabled, now);
        assert_eq!(disabled.name, "Backup");
        assert_eq!(disabled.status, "Unknown");
        assert_eq!(disabled.text, "Backup is disabled");

        let unconfigured = backup_status(&BackupReading::Unconfigured, now);
        assert_eq!(unconfigured.status, "Unknown");
        assert_eq!(unconfigured.text, "Backup is not configured");

        let unavailable = backup_status(&BackupReading::Unavailable, now);
        assert_eq!(unavailable.status, "Unknown");
        assert_eq!(unavailable.text, "Could not reach the backup bucket");
    }

    #[test]
    fn backup_status_problems_on_an_empty_bucket() {
        let now = instant("2026-09-27T12:00:00Z");
        let item = backup_status(
            &BackupReading::Listed(crate::backups::BucketSummary {
                count: 0,
                latest: None,
            }),
            now,
        );

        assert_eq!(item.status, "Problem");
        assert_eq!(item.text, "No files backed up yet");
    }

    #[test]
    fn backup_status_is_unknown_when_the_latest_time_is_unreadable() {
        let now = instant("2026-09-27T12:00:00Z");
        let item = backup_status(
            &BackupReading::Listed(crate::backups::BucketSummary {
                count: 2,
                latest: None,
            }),
            now,
        );

        assert_eq!(item.status, "Unknown");
        assert_eq!(item.text, "Could not read the latest backup time");
    }

    #[test]
    fn backup_status_stays_good_at_exactly_the_freshness_boundary() {
        let now = instant("2026-09-27T12:00:00Z");
        let item = backup_status(
            &BackupReading::Listed(crate::backups::BucketSummary {
                count: 1,
                latest: Some(now - Duration::hours(FRESH_HOURS)),
            }),
            now,
        );

        assert_eq!(item.name, "Backup");
        assert_eq!(item.status, "Good");
        assert_eq!(item.text, "1 file backed up; latest 1 day ago");
    }

    #[test]
    fn backup_status_problems_when_the_latest_is_older_than_a_day() {
        let now = instant("2026-09-27T12:00:00Z");
        let item = backup_status(
            &BackupReading::Listed(crate::backups::BucketSummary {
                count: 4,
                latest: Some(now - Duration::hours(25)),
            }),
            now,
        );

        assert_eq!(item.status, "Problem");
        assert_eq!(item.text, "4 files backed up; latest 1 day ago");
    }

    #[test]
    fn backup_age_labels_use_minutes_hours_and_days() {
        assert_eq!(age_label(Duration::seconds(59)), "just now");
        assert_eq!(age_label(Duration::minutes(1)), "1 minute ago");
        assert_eq!(age_label(Duration::minutes(59)), "59 minutes ago");
        assert_eq!(age_label(Duration::hours(1)), "1 hour ago");
        assert_eq!(age_label(Duration::hours(23)), "23 hours ago");
        assert_eq!(age_label(Duration::hours(24)), "1 day ago");
        assert_eq!(age_label(Duration::hours(49)), "2 days ago");
    }
}
