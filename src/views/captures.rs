//! The `/captures` page's view objects.

use std::path::Path;

use chrono::SecondsFormat;
use serde::Serialize;

use crate::{
    captures::{CaptureEntry, CapturePage, CapturesQuery},
    views::{pagination::PaginationView, time_filter::TimeBoundaryView},
};

/// One capture card, and the URLs its grid cell and detail page link to.
#[derive(Debug, Serialize)]
pub struct CaptureView {
    pub filename: String,
    /// UTC text — the fallback a reader without JavaScript keeps.
    pub timestamp: String,
    /// RFC 3339 UTC, for the `<time datetime>` that `static/js/local-time.js` renders.
    pub timestamp_utc: String,
    /// The larger-view page.
    pub view_url: String,
    /// The JPEG bytes displayed by the grid and the larger view.
    pub image_url: String,
    /// The same JPEG sent as an attachment.
    pub download_url: String,
}

impl From<&CaptureEntry> for CaptureView {
    fn from(entry: &CaptureEntry) -> Self {
        let filename = entry.filename.clone();
        Self {
            timestamp: entry.taken_at.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
            timestamp_utc: entry.taken_at.to_rfc3339_opts(SecondsFormat::Secs, true),
            view_url: format!("/captures/{filename}"),
            image_url: format!("/captures/{filename}/image"),
            download_url: format!("/captures/{filename}/download"),
            filename,
        }
    }
}

/// Everything `assets/views/captures/index.html` reads beyond the shell's
/// `user`/`active`.
#[derive(Debug, Serialize)]
pub struct CapturesPageView {
    pub entries: Vec<CaptureView>,
    pub pager: PaginationView,
    /// The directory being read, so the page can name it — including when empty.
    pub dir: String,
    /// The filter's two time boundaries.
    pub from: TimeBoundaryView,
    pub to: TimeBoundaryView,
}

impl CapturesPageView {
    /// `page` has already been clamped to the range by [`crate::captures::read_page`],
    /// so the pager's links are derived from the page actually rendered.
    #[must_use]
    pub fn new(dir: &Path, page: CapturePage, query: &CapturesQuery) -> Self {
        let CapturePage {
            entries,
            page: current,
            total_pages,
            total_items,
        } = page;

        Self {
            entries: entries.iter().map(CaptureView::from).collect(),
            pager: PaginationView::new(current, total_pages, total_items, |page| {
                page_url(page, query)
            }),
            dir: dir.display().to_string(),
            from: query.range.from.into(),
            to: query.range.to.into(),
        }
    }
}

/// A pager link that keeps the active time filter.
fn page_url(page: u64, query: &CapturesQuery) -> String {
    let mut url = format!("/captures?page={page}");
    query.range.push_query(&mut url);
    url
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Utc};

    use super::*;
    use crate::{
        captures::{CaptureEntry, CapturePage},
        time_range::TimeRange,
    };

    fn at(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .expect("the fixture timestamp should parse")
            .with_timezone(&Utc)
    }

    #[test]
    fn capture_urls_and_timestamp_are_derived_from_the_file() {
        let entry = CaptureEntry {
            filename: "1790557200000.jpg".to_string(),
            taken_at: at("2026-09-27T12:00:00Z"),
        };

        let view = CaptureView::from(&entry);

        assert_eq!(view.filename, "1790557200000.jpg");
        assert_eq!(view.timestamp, "2026-09-27 12:00:00 UTC");
        assert_eq!(view.timestamp_utc, "2026-09-27T12:00:00Z");
        assert_eq!(view.view_url, "/captures/1790557200000.jpg");
        assert_eq!(view.image_url, "/captures/1790557200000.jpg/image");
        assert_eq!(view.download_url, "/captures/1790557200000.jpg/download");
    }

    #[test]
    fn pager_links_keep_the_active_time_range() {
        let query = CapturesQuery {
            page: 2,
            range: TimeRange {
                from: Some(at("2026-09-26T10:00:00Z")),
                to: None,
            },
        };
        let page = CapturePage {
            entries: Vec::new(),
            page: 2,
            total_pages: 3,
            total_items: 50,
        };

        let view = CapturesPageView::new(Path::new("captures"), page, &query);

        assert_eq!(view.from.utc, "2026-09-26T10:00:00");
        assert_eq!(view.to.utc, "");
        assert_eq!(
            view.pager.next_url.as_deref(),
            Some("/captures?page=3&from=2026-09-26T10:00:00")
        );
        assert_eq!(
            view.pager.prev_url.as_deref(),
            Some("/captures?page=1&from=2026-09-26T10:00:00")
        );
    }
}
