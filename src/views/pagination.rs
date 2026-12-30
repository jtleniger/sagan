use serde::Serialize;

/// The pager shown under a paginated list: the page the reader is on, the
/// totals, and the links that keep the active filters.
#[derive(Debug, Serialize)]
pub struct PaginationView {
    pub page: u64,
    pub total_pages: u64,
    pub total_items: u64,
    pub prev_url: Option<String>,
    pub next_url: Option<String>,
    pub first_url: Option<String>,
    pub last_url: Option<String>,
}

impl PaginationView {
    /// Builds the pager for an already-clamped page.
    ///
    /// `url` turns a page number into its link, including whatever filters the
    /// page carries. Links that would leave the range stay absent.
    #[must_use]
    pub fn new<F>(page: u64, total_pages: u64, total_items: u64, mut url: F) -> Self
    where
        F: FnMut(u64) -> String,
    {
        let total_pages = total_pages.max(1);
        let page = page.clamp(1, total_pages);

        Self {
            page,
            total_pages,
            total_items,
            prev_url: (page > 1).then(|| url(page - 1)),
            next_url: (page < total_pages).then(|| url(page + 1)),
            first_url: (page > 1).then(|| url(1)),
            last_url: (page < total_pages).then(|| url(total_pages)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_links_only_in_the_direction_of_travel() {
        let middle = PaginationView::new(2, 3, 120, |page| format!("/things?page={page}&from=x"));

        assert_eq!(middle.first_url.as_deref(), Some("/things?page=1&from=x"));
        assert_eq!(middle.prev_url.as_deref(), Some("/things?page=1&from=x"));
        assert_eq!(middle.next_url.as_deref(), Some("/things?page=3&from=x"));
        assert_eq!(middle.last_url.as_deref(), Some("/things?page=3&from=x"));

        let single = PaginationView::new(99, 0, 0, |page| format!("/things?page={page}"));

        assert_eq!(single.page, 1);
        assert_eq!(single.total_pages, 1);
        assert_eq!(single.first_url, None);
        assert_eq!(single.next_url, None);
    }
}
