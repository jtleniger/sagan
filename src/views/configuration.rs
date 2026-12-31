use serde::Serialize;

use crate::{
    backups::{current_label, BackupParams, BackupSettings},
    captures::{CaptureInterval, CaptureParams, KINDS, MAX_MINUTES},
};

/// What the number input shows when the stored interval is not an `every_minutes` one: switching
/// the radio lands on a usable interval instead of an empty box.
const DEFAULT_MINUTES: u32 = 15;
/// The same, for the `time` input.
const DEFAULT_AT: &str = "12:00";

/// The Configuration page's Captures section: the interval in effect, and the values its form
/// opens with.
#[derive(Debug, Serialize)]
pub struct CapturesView {
    /// One line describing the stored interval, e.g. `Every hour`.
    pub current: String,
    /// The radio to check — always one of `captures::KINDS`.
    pub kind: String,
    /// The `number` input's value.
    pub minutes: u32,
    /// The `number` input's `min` attribute.
    pub minutes_min: u32,
    /// The `number` input's `max` attribute.
    pub minutes_max: u32,
    /// The `time` input's value, `HH:MM`.
    pub at: String,
}

impl CapturesView {
    /// The section as the page opens it: the stored interval fills the form.
    #[must_use]
    pub fn from_interval(interval: &CaptureInterval) -> Self {
        Self {
            current: interval.describe(),
            kind: interval.kind().to_string(),
            minutes: interval.minutes().unwrap_or(DEFAULT_MINUTES),
            minutes_min: 1,
            minutes_max: MAX_MINUTES,
            at: interval.at().unwrap_or_else(|| DEFAULT_AT.to_string()),
        }
    }

    /// The section after a rejected save: the *stored* interval is still what `current` describes,
    /// and the form keeps what was typed, so the reader edits rather than retypes. A submission
    /// naming no known radio leaves the stored one checked, so the radios always have a selection.
    #[must_use]
    pub fn rejected(stored: &CaptureInterval, params: &CaptureParams) -> Self {
        let mut view = Self::from_interval(stored);

        if KINDS.contains(&params.kind.as_str()) {
            view.kind.clone_from(&params.kind);
        }
        if let Some(minutes) = params
            .minutes
            .as_deref()
            .and_then(|minutes| minutes.trim().parse::<u32>().ok())
        {
            view.minutes = minutes;
        }
        if let Some(at) = params.at.as_deref().filter(|at| !at.trim().is_empty()) {
            view.at = at.to_string();
        }

        view
    }
}

/// The Configuration page's Backups section: whether backups are enabled, the interval and
/// Backblaze fields the form opens with. The stored secret is never part of this view.
#[derive(Debug, Serialize)]
pub struct BackupView {
    /// The `Enable backups` checkbox.
    pub enabled: bool,
    /// One line describing the stored backup state, e.g. `Enabled, Every hour`.
    pub current: String,
    /// The interval form, shared with Captures.
    pub interval: CapturesView,
    pub endpoint: String,
    pub bucket: String,
    pub access_key: String,
    /// Whether a secret is stored; the form never renders it.
    pub secret_stored: bool,
}

impl BackupView {
    /// The section as the page opens it: the stored settings fill the form.
    #[must_use]
    pub fn from_settings(settings: &BackupSettings) -> Self {
        Self {
            enabled: settings.enabled,
            current: current_label(settings),
            interval: CapturesView::from_interval(&settings.interval),
            endpoint: settings.endpoint.clone(),
            bucket: settings.bucket.clone(),
            access_key: settings.access_key.clone(),
            secret_stored: !settings.secret_key.is_empty(),
        }
    }

    /// The section after a rejected save: `current` still describes what is stored, while the
    /// form keeps what was typed. The secret is never echoed back.
    #[must_use]
    pub fn rejected(stored: &BackupSettings, params: &BackupParams) -> Self {
        let capture_params = CaptureParams {
            kind: params.kind.clone(),
            minutes: params.minutes.clone(),
            at: params.at.clone(),
        };
        Self {
            enabled: params.enabled.is_some(),
            current: current_label(stored),
            interval: CapturesView::rejected(&stored.interval, &capture_params),
            endpoint: params.endpoint.clone(),
            bucket: params.bucket.clone(),
            access_key: params.access_key.clone(),
            secret_stored: !stored.secret_key.is_empty(),
        }
    }
}
