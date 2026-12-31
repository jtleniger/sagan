//! `BackupJob` — uploads new captures to Backblaze B2.
//!
//! Its cadence is the Backups interval saved on the Configuration page, so the *stored*
//! interval drives the schedule: a scheduler cron expression is static YAML and cannot.

use chrono::{DateTime, Duration, Local, Utc};
use loco_rs::{app::AppContext, prelude::*};

use crate::{
    backups::{self, BackupSettings},
    jobs::{capture::CaptureConfig, PeriodicJob},
    models::app_settings,
};

/// The backup job: uploads capture JPEGs not already in the configured bucket.
pub struct BackupJob;

impl BackupJob {
    /// The stored Backups section; a database with no row yet reads as disabled.
    async fn settings(ctx: &AppContext) -> Result<BackupSettings> {
        Ok(app_settings::Model::backup_settings(&ctx.db).await?)
    }
}

#[async_trait]
impl PeriodicJob for BackupJob {
    fn name(&self) -> &'static str {
        "backup"
    }

    fn detail(&self) -> &'static str {
        "Uploads new captures to Backblaze B2."
    }

    fn stale_after(&self) -> Duration {
        // A backup lists the bucket and uploads only files missing there. Two hours leaves
        // room for a large first upload on a slow link while still catching a dead process.
        Duration::hours(2)
    }

    async fn interval(&self, ctx: &AppContext) -> Result<String> {
        let settings = Self::settings(ctx).await?;
        if settings.enabled {
            Ok(settings.interval.describe())
        } else {
            Ok("Disabled".to_string())
        }
    }

    async fn latest_slot(
        &self,
        ctx: &AppContext,
        now: DateTime<Local>,
    ) -> Result<Option<DateTime<Utc>>> {
        let settings = Self::settings(ctx).await?;
        if settings.enabled {
            Ok(settings.interval.latest_slot(now))
        } else {
            Ok(None)
        }
    }

    async fn next_slot(
        &self,
        ctx: &AppContext,
        now: DateTime<Local>,
    ) -> Result<Option<DateTime<Utc>>> {
        let settings = Self::settings(ctx).await?;
        if settings.enabled {
            Ok(settings.interval.next_slot(now))
        } else {
            Ok(None)
        }
    }

    /// # Errors
    /// When backups are disabled, the stored settings are incomplete, or the bucket cannot be
    /// listed or a capture uploaded — recorded as a failed run rather than a backup that never
    /// happened.
    async fn run(&self, ctx: &AppContext) -> Result<String> {
        let settings = Self::settings(ctx).await?;
        if !settings.enabled {
            return Err(Error::string("backup is disabled"));
        }
        if !settings.is_complete() {
            return Err(Error::string("backup settings are incomplete"));
        }

        let dir = CaptureConfig::from_context(&ctx.config)?.dir;
        let summary = backups::upload_missing(&settings, &dir).await?;
        Ok(summary.detail())
    }
}
