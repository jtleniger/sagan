use chrono::{DateTime, Utc};
use serde::Serialize;

/// One end of a list page's UTC time range: the two controls the reader edits,
/// and the instant they stand for.
///
/// All three are UTC. `date` and `time` are the controls' initial values — what
/// a reader without JavaScript sees, and what the script replaces with the same
/// instant on their own clock. `utc` is the value the boundary's hidden input
/// starts with and the only part of the boundary that is submitted.
#[derive(Debug, Default, Serialize)]
pub struct TimeBoundaryView {
    /// `2026-09-26`; empty when this end of the range is unset.
    pub date: String,
    /// `10:00:00`; empty when this end of the range is unset.
    pub time: String,
    /// `2026-09-26T10:00:00`; empty when this end of the range is unset.
    pub utc: String,
}

impl From<Option<DateTime<Utc>>> for TimeBoundaryView {
    fn from(value: Option<DateTime<Utc>>) -> Self {
        value.map_or_else(Self::default, |value| Self {
            date: value.format("%Y-%m-%d").to_string(),
            time: value.format("%H:%M:%S").to_string(),
            utc: value.format("%Y-%m-%dT%H:%M:%S").to_string(),
        })
    }
}
