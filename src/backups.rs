//! The Backups section: how often captures are uploaded to Backblaze B2, and the
//! configuration and bucket summaries the pages show.
//!
//! The shape of the `backup` row's JSON payload and the rules the page's form enforces.
//! `crate::models::app_settings` stores it; `crate::jobs::backup` reads the interval to
//! decide which schedule slot a tick belongs to.

use std::collections::HashSet;
use std::path::Path;

use chrono::{DateTime, Utc};
use loco_rs::{Error, Result};
use serde::{Deserialize, Serialize};

use crate::captures::{self, parse_interval, CaptureInterval};

/// The `section` value the Backups payload is stored under.
pub const SECTION: &str = "backup";

/// The key prefix every backed-up capture is stored under.
pub const PREFIX: &str = "captures/";

/// How old the newest backed-up file may be before the dashboard tile reports Problem.
pub const FRESH_HOURS: i64 = 24;

/// How long a page's bucket listing may take before it counts as unavailable.
pub const SUMMARY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// How long a backup job's bucket listing and uploads may take.
pub const JOB_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// The Backups section's configuration, stored as JSON under [`SECTION`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupSettings {
    pub enabled: bool,
    pub interval: CaptureInterval,
    pub endpoint: String,
    pub bucket: String,
    pub access_key: String,
    pub secret_key: String,
}

impl Default for BackupSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            interval: CaptureInterval::Hourly,
            endpoint: String::new(),
            bucket: String::new(),
            access_key: String::new(),
            secret_key: String::new(),
        }
    }
}

impl std::fmt::Debug for BackupSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BackupSettings")
            .field("enabled", &self.enabled)
            .field("interval", &self.interval)
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("access_key", &self.access_key)
            .field("secret_key", &"<redacted>")
            .finish()
    }
}

impl BackupSettings {
    /// Whether every field enabling a backup is present.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        !self.endpoint.trim().is_empty()
            && !self.bucket.trim().is_empty()
            && !self.access_key.trim().is_empty()
            && !self.secret_key.trim().is_empty()
    }
}

/// The one-line state the Configuration and Backups pages show.
#[must_use]
pub fn current_label(settings: &BackupSettings) -> String {
    if settings.enabled {
        format!("Enabled, {}", settings.interval.describe())
    } else {
        "Disabled".to_string()
    }
}

/// The Backups section's form, as submitted.
#[derive(Debug, Deserialize)]
pub struct BackupParams {
    /// The checkbox: present when checked.
    #[serde(default)]
    pub enabled: Option<String>,
    /// The radio: one of [`crate::captures::KINDS`].
    #[serde(default)]
    pub kind: String,
    /// The number input — read only when `kind` is `every_minutes`.
    pub minutes: Option<String>,
    /// The `time` input, `HH:MM` — read only when `kind` is `daily_at`.
    pub at: Option<String>,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub access_key: String,
    #[serde(default)]
    pub secret_key: String,
}

impl BackupParams {
    /// The settings the form describes against what is already stored.
    ///
    /// The interval is parsed first; an empty secret keeps the stored one. When enabled, all
    /// four Backblaze fields are required and the endpoint must be an `http`/`https` URL with
    /// a host. When disabled, incomplete fields are accepted and saved as typed.
    ///
    /// # Errors
    /// The message to show on the page when the submission cannot be saved.
    pub fn settings(&self, stored: &BackupSettings) -> Result<BackupSettings, String> {
        let interval = parse_interval(
            &self.kind,
            self.minutes.as_deref(),
            self.at.as_deref(),
            "Choose how often backups should run.",
        )?;

        let endpoint = self.endpoint.trim().trim_end_matches('/').to_string();
        let bucket = self.bucket.trim().to_string();
        let access_key = self.access_key.trim().to_string();
        let typed_secret = self.secret_key.trim();
        let secret_key = if typed_secret.is_empty() {
            stored.secret_key.clone()
        } else {
            typed_secret.to_string()
        };
        let enabled = self.enabled.is_some();

        if enabled {
            if endpoint.is_empty() {
                return Err(
                    "Enter the Backblaze endpoint, for example https://s3.us-west-004.backblazeb2.com."
                        .to_string(),
                );
            }
            if bucket.is_empty() {
                return Err("Enter the Backblaze bucket name.".to_string());
            }
            if access_key.is_empty() {
                return Err("Enter the Backblaze access key.".to_string());
            }
            if secret_key.trim().is_empty() {
                return Err("Enter the Backblaze secret key.".to_string());
            }
            if !valid_endpoint(&endpoint) {
                return Err(
                    "Enter a valid endpoint URL, for example https://s3.us-west-004.backblazeb2.com."
                        .to_string(),
                );
            }
        }

        Ok(BackupSettings {
            enabled,
            interval,
            endpoint,
            bucket,
            access_key,
            secret_key,
        })
    }
}

fn valid_endpoint(endpoint: &str) -> bool {
    url::Url::parse(endpoint).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some_and(|host| !host.is_empty())
    })
}

/// The latest backed-up capture's timestamp and the number of objects stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BucketSummary {
    pub count: u64,
    pub latest: Option<DateTime<Utc>>,
}

/// What the dashboard's Backup tile reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupReading {
    Disabled,
    Unconfigured,
    Unavailable,
    Listed(BucketSummary),
}

/// The S3 signing region for a Backblaze B2 S3 endpoint.
///
/// `s3.<region>.backblazeb2.com` names the region in its host; every other endpoint,
/// including local S3 mocks, defaults to `us-east-1`.
#[must_use]
pub fn region_for_endpoint(endpoint: &str) -> String {
    let Ok(url) = url::Url::parse(endpoint) else {
        return "us-east-1".to_string();
    };
    let Some(host) = url.host_str() else {
        return "us-east-1".to_string();
    };
    let Some(prefix) = host.strip_suffix(".backblazeb2.com") else {
        return "us-east-1".to_string();
    };

    prefix
        .split('.')
        .collect::<Vec<_>>()
        .windows(2)
        .find_map(|pair| (pair[0] == "s3" && !pair[1].is_empty()).then(|| pair[1].to_string()))
        .unwrap_or_else(|| "us-east-1".to_string())
}

/// Builds a path-style S3 bucket client for the configured endpoint.
fn bucket(settings: &BackupSettings, timeout: std::time::Duration) -> Result<Box<s3::Bucket>> {
    let credentials = s3::creds::Credentials::new(
        Some(&settings.access_key),
        Some(&settings.secret_key),
        None,
        None,
        None,
    )
    .map_err(|err| Error::string(&format!("could not prepare backup credentials: {err}")))?;
    let region = s3::Region::Custom {
        region: region_for_endpoint(&settings.endpoint),
        endpoint: settings.endpoint.clone(),
    };
    let bucket = s3::Bucket::new(&settings.bucket, region, credentials)
        .map_err(|err| Error::string(&format!("could not prepare backup bucket: {err}")))?
        .with_path_style();
    bucket
        .with_request_timeout(timeout)
        .map_err(|err| Error::string(&format!("could not configure backup bucket: {err}")))
}

/// Reads the bucket live: how many objects sit under [`PREFIX`] and the newest modification
/// time among them. Never mutates the bucket.
///
/// # Errors
/// When the bucket cannot be listed within [`SUMMARY_TIMEOUT`].
pub async fn bucket_summary(settings: &BackupSettings) -> Result<BucketSummary> {
    let bucket = bucket(settings, SUMMARY_TIMEOUT)?;
    let pages = bucket
        .list(PREFIX.to_string(), None)
        .await
        .map_err(|err| Error::string(&format!("could not list backup bucket: {err}")))?;

    let mut count = 0_u64;
    let mut latest: Option<DateTime<Utc>> = None;
    for page in pages {
        for object in page.contents {
            if !object.key.starts_with(PREFIX) {
                continue;
            }
            count += 1;
            if let Ok(parsed) = DateTime::parse_from_rfc3339(&object.last_modified) {
                let at = parsed.with_timezone(&Utc);
                latest = Some(latest.map_or(at, |current| current.max(at)));
            }
        }
    }

    Ok(BucketSummary { count, latest })
}

/// What one backup run did: files uploaded and files already present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadSummary {
    pub uploaded: u64,
    pub already_backed_up: u64,
}

impl UploadSummary {
    /// The detail recorded on the run row.
    #[must_use]
    pub fn detail(&self) -> String {
        format!(
            "{} uploaded, {} already backed up",
            self.uploaded, self.already_backed_up
        )
    }
}

/// Uploads every valid local capture JPEG whose remote key is not already in the bucket.
///
/// Append-only: existing keys are never overwritten, and no object is ever deleted. An error
/// stops the run; the objects already uploaded stay, and the next run's remote listing skips
/// them.
///
/// # Errors
/// When the bucket cannot be listed or a capture cannot be read or uploaded.
pub async fn upload_missing(
    settings: &BackupSettings,
    capture_dir: &Path,
) -> Result<UploadSummary> {
    let bucket = bucket(settings, JOB_TIMEOUT)?;
    let pages = bucket
        .list(PREFIX.to_string(), None)
        .await
        .map_err(|err| Error::string(&format!("could not list backup bucket: {err}")))?;

    let existing: HashSet<String> = pages
        .into_iter()
        .flat_map(|page| page.contents)
        .map(|object| object.key)
        .filter(|key| key.starts_with(PREFIX))
        .collect();

    let mut summary = UploadSummary {
        uploaded: 0,
        already_backed_up: 0,
    };
    for entry in captures::all_entries(capture_dir) {
        let key = format!("{PREFIX}{}", entry.filename);
        if existing.contains(&key) {
            summary.already_backed_up += 1;
            continue;
        }

        let bytes = {
            let _lock = crate::camera_lock::CameraLock::acquire().await?;
            std::fs::read(entry.path(capture_dir)).map_err(|err| {
                Error::string(&format!("could not read capture {}: {err}", entry.filename))
            })?
        };

        let response = bucket
            .put_object_with_content_type(&key, &bytes, "image/jpeg")
            .await
            .map_err(|err| Error::string(&format!("could not upload backup {key}: {err}")))?;
        let status = response.status_code();
        if !(200..300).contains(&status) {
            return Err(Error::string(&format!(
                "could not upload backup {key}: HTTP {status}"
            )));
        }
        summary.uploaded += 1;
        tracing::info!(key, bytes = bytes.len(), "backup uploaded");
    }

    Ok(summary)
}

/// Reads the bucket for the dashboard tile: disabled and unconfigured settings never touch the
/// network, and a failed listing is reported as [`BackupReading::Unavailable`].
pub async fn dashboard_reading(settings: &BackupSettings) -> BackupReading {
    if !settings.enabled {
        return BackupReading::Disabled;
    }
    if !settings.is_complete() {
        return BackupReading::Unconfigured;
    }
    match bucket_summary(settings).await {
        Ok(summary) => BackupReading::Listed(summary),
        Err(err) => {
            tracing::warn!(error = %err, "could not read the backup bucket");
            BackupReading::Unavailable
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored() -> BackupSettings {
        BackupSettings {
            enabled: true,
            interval: CaptureInterval::Hourly,
            endpoint: "https://s3.us-west-004.backblazeb2.com".to_string(),
            bucket: "bucket".to_string(),
            access_key: "ak".to_string(),
            secret_key: "sk".to_string(),
        }
    }

    fn enabled_params() -> BackupParams {
        BackupParams {
            enabled: Some("on".to_string()),
            kind: "every_minutes".to_string(),
            minutes: Some("15".to_string()),
            at: None,
            endpoint: " https://s3.us-west-004.backblazeb2.com/ ".to_string(),
            bucket: " b ".to_string(),
            access_key: " ak ".to_string(),
            secret_key: " sk ".to_string(),
        }
    }

    #[test]
    fn default_settings_serialize_to_the_on_disk_contract() {
        assert_eq!(
            serde_json::to_string(&BackupSettings::default()).expect("the settings serialize"),
            r#"{"enabled":false,"interval":{"kind":"hourly"},"endpoint":"","bucket":"","access_key":"","secret_key":""}"#
        );
    }

    #[test]
    fn debug_never_prints_the_secret() {
        let rendered = format!("{:?}", stored());

        assert!(rendered.contains("<redacted>"), "{rendered}");
        assert!(!rendered.contains("sk"), "{rendered}");
    }

    #[test]
    fn completeness_requires_all_four_fields_after_trimming() {
        assert!(!BackupSettings::default().is_complete());
        assert!(stored().is_complete());
        assert!(!BackupSettings {
            bucket: "   ".to_string(),
            ..stored()
        }
        .is_complete());
    }

    #[test]
    fn current_label_describes_enabled_and_disabled_states() {
        assert_eq!(current_label(&stored()), "Enabled, Every hour");
        assert_eq!(
            current_label(&BackupSettings {
                enabled: false,
                ..stored()
            }),
            "Disabled"
        );
    }

    #[test]
    fn region_for_endpoint_reads_backblaze_hosts() {
        assert_eq!(
            region_for_endpoint("https://s3.us-west-004.backblazeb2.com"),
            "us-west-004"
        );
        assert_eq!(
            region_for_endpoint("https://s3.eu-central-003.backblazeb2.com/"),
            "eu-central-003"
        );
        assert_eq!(region_for_endpoint("http://127.0.0.1:9000"), "us-east-1");
        assert_eq!(
            region_for_endpoint("https://s3.backblazeb2.com"),
            "us-east-1"
        );
        assert_eq!(region_for_endpoint("https://example.com"), "us-east-1");
        assert_eq!(region_for_endpoint("not a url"), "us-east-1");
    }

    #[test]
    fn enabled_settings_trim_fields_and_parse_the_interval() {
        let settings = enabled_params()
            .settings(&BackupSettings::default())
            .expect("valid settings");

        assert!(settings.enabled);
        assert_eq!(
            settings.interval,
            CaptureInterval::EveryMinutes { minutes: 15 }
        );
        assert_eq!(settings.endpoint, "https://s3.us-west-004.backblazeb2.com");
        assert_eq!(settings.bucket, "b");
        assert_eq!(settings.access_key, "ak");
        assert_eq!(settings.secret_key, "sk");
    }

    #[test]
    fn an_empty_secret_keeps_the_stored_secret() {
        let mut params = enabled_params();
        params.secret_key = "   ".to_string();

        let settings = params.settings(&stored()).expect("valid settings");

        assert_eq!(settings.secret_key, "sk");
    }

    #[test]
    fn disabled_settings_accept_incomplete_fields_and_save_what_was_typed() {
        let params = BackupParams {
            enabled: None,
            kind: "hourly".to_string(),
            minutes: None,
            at: None,
            endpoint: "  https://example.com/  ".to_string(),
            bucket: " bucket ".to_string(),
            access_key: String::new(),
            secret_key: String::new(),
        };

        let settings = params.settings(&stored()).expect("disabled settings save");

        assert!(!settings.enabled);
        assert_eq!(settings.interval, CaptureInterval::Hourly);
        assert_eq!(settings.endpoint, "https://example.com");
        assert_eq!(settings.bucket, "bucket");
        assert_eq!(settings.secret_key, "sk");
    }

    #[test]
    fn enabled_settings_reject_missing_fields_in_order_with_exact_messages() {
        let cases = [
            (
                "",
                "b",
                "ak",
                "sk",
                "Enter the Backblaze endpoint, for example https://s3.us-west-004.backblazeb2.com.",
            ),
            (
                "https://s3.us-west-004.backblazeb2.com",
                "",
                "ak",
                "sk",
                "Enter the Backblaze bucket name.",
            ),
            (
                "https://s3.us-west-004.backblazeb2.com",
                "b",
                "",
                "sk",
                "Enter the Backblaze access key.",
            ),
            (
                "https://s3.us-west-004.backblazeb2.com",
                "b",
                "ak",
                "",
                "Enter the Backblaze secret key.",
            ),
        ];
        for (endpoint, bucket, access_key, secret_key, expected) in cases {
            let mut params = enabled_params();
            params.endpoint = endpoint.to_string();
            params.bucket = bucket.to_string();
            params.access_key = access_key.to_string();
            params.secret_key = secret_key.to_string();

            assert_eq!(
                params
                    .settings(&BackupSettings::default())
                    .expect_err("missing field is rejected"),
                expected
            );
        }
    }

    #[test]
    fn enabled_settings_reject_non_http_endpoints() {
        for endpoint in ["ftp://example.com", "https://", "not a url"] {
            let mut params = enabled_params();
            params.endpoint = endpoint.to_string();

            assert_eq!(
                params
                    .settings(&BackupSettings::default())
                    .expect_err("invalid endpoint is rejected"),
                "Enter a valid endpoint URL, for example https://s3.us-west-004.backblazeb2.com."
            );
        }
    }

    #[test]
    fn invalid_interval_reports_the_backup_choose_message() {
        let mut params = enabled_params();
        params.kind = String::new();

        assert_eq!(
            params
                .settings(&BackupSettings::default())
                .expect_err("no radio is not an interval"),
            "Choose how often backups should run."
        );
    }

    #[test]
    fn upload_detail_reads_as_the_run_row_shows_it() {
        assert_eq!(
            UploadSummary {
                uploaded: 1,
                already_backed_up: 1
            }
            .detail(),
            "1 uploaded, 1 already backed up"
        );
    }
}
