//! `/captures` — the file-backed capture grid, its filters, pager, detail
//! view, image bytes, and download.

use chrono::DateTime;
use loco_rs::{app::AppContext, testing::prelude::*, TestServer};
use sagan::{
    app::App,
    captures::CAPTURES_PER_PAGE,
    models::users::{self, Model, RegisterParams},
};
use serial_test::serial;

const EMAIL: &str = "test@loco.com";
const PASSWORD: &str = "1234";

/// Where `config/test.yaml` points `settings.capture.dir`; the route resolves
/// the same relative path against the same process CWD.
const CAPTURE_DIR: &str = "target/test-captures";

/// A minimal byte sequence the route echoes back. The browser smoke test uses
/// real JPEGs; these request tests only prove which file each route selected.
const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xD9];

/// The request harness drops cookies between calls unless asked to keep them.
fn session() -> RequestConfig {
    RequestConfigBuilder::new().save_cookies(true).build()
}

async fn create_user(ctx: &AppContext) -> users::Model {
    Model::create_with_password(
        &ctx.db,
        &RegisterParams {
            email: EMAIL.to_string(),
            password: PASSWORD.to_string(),
            name: "loco".to_string(),
        },
    )
    .await
    .expect("the test user should be created")
}

async fn login(request: &TestServer, ctx: &AppContext) {
    create_user(ctx).await;
    let res = request
        .post("/login")
        .form(&[("email", EMAIL), ("password", PASSWORD)])
        .await;
    assert_eq!(res.status_code(), 303);
}

fn reset_captures() {
    let _ = std::fs::remove_dir_all(CAPTURE_DIR);
    std::fs::create_dir_all(CAPTURE_DIR).expect("the fixture dir should be creatable");
}

fn capture_ms(timestamp: &str) -> i64 {
    DateTime::parse_from_rfc3339(timestamp)
        .expect("the fixture timestamp should parse")
        .timestamp_millis()
}

fn capture_name(timestamp: &str) -> String {
    format!("{}.jpg", capture_ms(timestamp))
}

fn write_capture(timestamp: &str, bytes: &[u8]) -> String {
    let name = capture_name(timestamp);
    std::fs::write(std::path::Path::new(CAPTURE_DIR).join(&name), bytes)
        .expect("the fixture capture should be writable");
    name
}

#[tokio::test]
#[serial]
async fn captures_redirects_to_login_without_cookie() {
    request_with_config::<App, _, _>(session(), |request, _ctx| async move {
        let res = request.get("/captures").await;

        assert_eq!(res.status_code(), 303);
        assert_eq!(res.header("location"), "/login");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn capture_bytes_and_download_require_a_session() {
    reset_captures();
    let name = write_capture("2026-09-26T10:00:00Z", JPEG);

    request::<App, _, _>(|request, _ctx| async move {
        for path in [
            format!("/captures/{name}/image"),
            format!("/captures/{name}/download"),
        ] {
            let res = request.get(&path).await;
            assert_eq!(res.status_code(), 401, "{path} must require a session");
        }
    })
    .await;
}

#[tokio::test]
#[serial]
async fn captures_lists_cards_newest_first_and_filters_by_time() {
    request_with_config::<App, _, _>(session(), |request, ctx| async move {
        login(&request, &ctx).await;
        reset_captures();
        let oldest = write_capture("2026-09-26T10:00:00Z", JPEG);
        let inside = write_capture("2026-09-26T10:01:00.500Z", JPEG);
        let newest = write_capture("2026-09-26T10:02:00Z", JPEG);

        let res = request.get("/captures").await;

        assert_eq!(res.status_code(), 200);
        let body = res.text();
        for expected in [
            "Captures",
            "Page 1 of 1",
            "3 entries",
            r#"href="/captures""#,
            &format!(r#"href="/captures/{newest}""#),
            &format!(r#"src="/captures/{newest}/image""#),
            r#"src="/static/js/time-filter.js""#,
        ] {
            assert!(
                body.contains(expected),
                "expected {expected:?} in the rendered page, got: {body}"
            );
        }
        let newest_at = body
            .find(&newest)
            .expect("the newest capture should be rendered");
        let oldest_at = body
            .find(&oldest)
            .expect("the oldest capture should be rendered");
        assert!(
            newest_at < oldest_at,
            "captures were not newest first: {body}"
        );

        // Both ends are inclusive to the whole named second, so the .500 capture is inside.
        let filtered = request
            .get("/captures?from=2026-09-26T10:01:00&to=2026-09-26T10:01:00")
            .await;
        assert_eq!(filtered.status_code(), 200);
        let filtered = filtered.text();
        assert!(
            filtered.contains(&inside),
            "expected the capture inside the range, got: {filtered}"
        );
        assert!(
            !filtered.contains(&oldest) && !filtered.contains(&newest),
            "expected captures outside the range to be filtered out, got: {filtered}"
        );
        for expected in [
            r#"id="captures-from" data-utc="2026-09-26T10:01:00" data-time-boundary"#,
            r#"id="captures-from-date" aria-label="From date" value="2026-09-26""#,
            r#"id="captures-from-time" aria-label="From time" step="1" value="10:01:00""#,
            r#"id="captures-from-utc" name="from" value="2026-09-26T10:01:00">"#,
            r#"id="captures-to-utc" name="to" value="2026-09-26T10:01:00">"#,
        ] {
            assert!(
                filtered.contains(expected),
                "expected {expected:?} in the filter, got: {filtered}"
            );
        }

        // A hand-edited filter the reader cannot use is ignored, never a 400.
        let ignored = request.get("/captures?from=yesterday&to=not-a-time").await;
        assert_eq!(ignored.status_code(), 200);
        let ignored = ignored.text();
        assert!(
            ignored.contains(&oldest) && ignored.contains(&newest),
            "expected every capture, got: {ignored}"
        );
    })
    .await;
}

#[tokio::test]
#[serial]
async fn captures_paginates_with_entry_count_and_keeps_filters() {
    request_with_config::<App, _, _>(session(), |request, ctx| async move {
        login(&request, &ctx).await;
        reset_captures();
        let total = CAPTURES_PER_PAGE + 1;
        for minute in 0..total {
            let timestamp = format!("2026-09-26T10:{minute:02}:00Z");
            write_capture(&timestamp, JPEG);
        }
        let oldest = capture_name("2026-09-26T10:00:00Z");
        let newest = capture_name(&format!("2026-09-26T10:{:02}:00Z", total - 1));

        let first = request
            .get("/captures?from=2026-09-26T10:00:00&to=2026-09-26T12:00:00")
            .await;
        assert_eq!(first.status_code(), 200);
        let first_body = first.text();
        for expected in [
            &format!("{total} entries"),
            "Page 1 of 2",
            &format!(
                r#"href="/captures?page=2&amp;from=2026-09-26T10:00:00&amp;to=2026-09-26T12:00:00""#
            ),
        ] {
            assert!(
                first_body.contains(expected),
                "expected {expected:?} on page 1, got: {first_body}"
            );
        }
        assert!(
            first_body.contains(&newest),
            "the newest capture belongs on page 1"
        );
        assert!(
            !first_body.contains(&oldest),
            "the oldest capture belongs on page 2"
        );

        let second = request
            .get("/captures?page=2&from=2026-09-26T10:00:00&to=2026-09-26T12:00:00")
            .await;
        assert_eq!(second.status_code(), 200);
        let second_body = second.text();
        for expected in [
            "Page 2 of 2",
            "Previous",
            &format!(
                r#"href="/captures?page=1&amp;from=2026-09-26T10:00:00&amp;to=2026-09-26T12:00:00""#
            ),
        ] {
            assert!(
                second_body.contains(expected),
                "expected {expected:?} on page 2, got: {second_body}"
            );
        }
        assert!(
            second_body.contains(&oldest),
            "the oldest capture belongs on page 2"
        );
    })
    .await;
}

#[tokio::test]
#[serial]
async fn capture_detail_displays_the_image_and_downloads_it() {
    request_with_config::<App, _, _>(session(), |request, ctx| async move {
        login(&request, &ctx).await;
        reset_captures();
        let name = write_capture("2026-09-26T10:00:00Z", JPEG);

        let detail = request.get(&format!("/captures/{name}")).await;
        assert_eq!(detail.status_code(), 200);
        let body = detail.text();
        for expected in [
            &format!(r#"src="/captures/{name}/image""#),
            &format!(r#"href="/captures/{name}/download""#),
            "Download JPEG",
            &name,
            "2026-09-26 10:00:00 UTC",
        ] {
            assert!(
                body.contains(expected),
                "expected {expected:?} in the detail page, got: {body}"
            );
        }

        let image = request.get(&format!("/captures/{name}/image")).await;
        assert_eq!(image.status_code(), 200);
        let content_type = image
            .header("content-type")
            .to_str()
            .expect("the content type should be ascii")
            .to_string();
        assert!(
            content_type.starts_with("image/jpeg"),
            "expected a jpeg, got: {content_type}"
        );
        assert_eq!(image.as_bytes(), JPEG);

        let download = request.get(&format!("/captures/{name}/download")).await;
        assert_eq!(download.status_code(), 200);
        assert_eq!(
            download
                .header("content-disposition")
                .to_str()
                .expect("the disposition should be ascii"),
            format!("attachment; filename=\"{name}\"")
        );
        assert_eq!(download.as_bytes(), JPEG);

        for missing in [
            "/captures/123.jpg",
            "/captures/not-a-capture",
            "/captures/..%2Fsecret.jpg",
        ] {
            let res = request.get(missing).await;
            assert_eq!(res.status_code(), 404, "{missing} must not resolve");
        }
    })
    .await;
}

#[tokio::test]
#[serial]
async fn captures_empty_state_without_the_directory() {
    request_with_config::<App, _, _>(session(), |request, ctx| async move {
        login(&request, &ctx).await;
        let _ = std::fs::remove_dir_all(CAPTURE_DIR);

        let res = request.get("/captures").await;

        assert_eq!(res.status_code(), 200);
        let body = res.text();
        assert!(
            body.contains("No captures match these filters."),
            "expected the empty state, got: {body}"
        );
        assert!(
            body.contains(CAPTURE_DIR),
            "expected the empty state to name the directory, got: {body}"
        );
    })
    .await;
}
