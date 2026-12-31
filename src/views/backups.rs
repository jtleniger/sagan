//! The `/backups` page's view objects.

use serde::Serialize;

use crate::{
    backups::{current_label, BackupSettings, BucketSummary},
    views::jobs::RunRowView,
};

/// Everything `assets/views/backups/index.html` reads beyond the shell's `user`/`active`.
#[derive(Debug, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct BackupsView {
    /// Backups are switched on.
    pub enabled: bool,
    /// Every field enabling a backup has a value.
    pub configured: bool,
    /// One line describing the stored backup state, e.g. `Enabled, Every hour`.
    pub current: String,
    pub endpoint: String,
    pub bucket: String,
    /// Objects under `captures/`, or `None` when unconfigured or the bucket read failed.
    pub object_count: Option<u64>,
    /// Latest backed-up object's modification time, RFC 3339, for `local-time.js`.
    pub latest_utc: Option<String>,
    /// The ascii fallback for the same instant, `YYYY-MM-DD HH:MM:SS UTC`.
    pub latest_label: Option<String>,
    /// Set to the page's fixed sentence when the live bucket listing failed.
    pub bucket_error: Option<String>,
    /// The newest `backup` run, reusing `/jobs`' row shape.
    pub last_run: Option<RunRowView>,
    /// A manual request is queued, or a fresh run is still working.
    pub busy: bool,
    /// The run button is enabled only when configured, enabled and not busy.
    pub can_run: bool,
}

impl BackupsView {
    /// Builds the summary from the stored settings, an optional live bucket reading, and the
    /// newest run.
    #[must_use]
    pub fn new(
        settings: &BackupSettings,
        bucket: Option<BucketSummary>,
        bucket_error: Option<String>,
        last_run: Option<RunRowView>,
        busy: bool,
    ) -> Self {
        let (object_count, latest_utc, latest_label) =
            bucket.map_or((None, None, None), |summary| {
                let latest_utc = summary.latest.map(|at| at.to_rfc3339());
                let latest_label = summary
                    .latest
                    .map(|at| at.format("%Y-%m-%d %H:%M:%S UTC").to_string());
                (Some(summary.count), latest_utc, latest_label)
            });
        let enabled = settings.enabled;
        let configured = settings.is_complete();
        Self {
            enabled,
            configured,
            current: current_label(settings),
            endpoint: settings.endpoint.clone(),
            bucket: settings.bucket.clone(),
            object_count,
            latest_utc,
            latest_label,
            bucket_error,
            last_run,
            busy,
            can_run: enabled && configured && !busy,
        }
    }
}
