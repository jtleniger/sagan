use fluent_templates::{ArcLoader, FluentLoader};
use loco_rs::{
    controller::views::{engines, ViewRenderer},
    prelude::data,
};

/// Builds the view engine exactly as `ViewEngineInitializer` does at boot:
/// same template directory, same i18n `t()` function registration.
///
/// Tera resolves `{% extends %}` and function references when a template is
/// added, so this also proves the `base.html → auth/login.html` chain loads.
fn engine() -> engines::TeraView {
    let loader = std::sync::Arc::new(
        ArcLoader::builder("assets/i18n", unic_langid::langid!("en-US"))
            .shared_resources(Some(&["assets/shared.ftl".into()]))
            .customize(|bundle| bundle.set_use_isolating(false))
            .build()
            .expect("locales should load"),
    );

    engines::TeraView::build_with_post_process(move |tera| {
        tera.register_function("t", FluentLoader::new(loader.clone()));
        Ok(())
    })
    .expect("view engine should build")
}

#[test]
fn renders_login_form_with_error() {
    let view = engine();

    let rendered = view
        .render(
            "auth/login.html",
            data!({"email": "", "error": Some("nope")}),
        )
        .expect("login view should render");

    assert!(
        rendered.contains(r#"name="email""#),
        "expected the email field, got: {rendered}"
    );
    assert!(
        rendered.contains(r#"name="password""#),
        "expected the password field, got: {rendered}"
    );
    assert!(
        rendered.contains("nope"),
        "expected the error message, got: {rendered}"
    );
}

#[test]
fn renders_dashboard_inside_the_app_shell() {
    let view = engine();

    let rendered = view
        .render(
            "dashboard/index.html",
            data!({
                "user": {"pid": "p", "name": "Test User", "email": "t@example.com"},
                "active": "dashboard",
                // The same object `DashboardView` serializes; every key the template reads.
                "dashboard": {
                    "status": [
                        {
                            "name": "Captures",
                            "status": "Good",
                            "status_css": "bg-emerald-100 text-emerald-800",
                            "text": "14 captures in the last 24 hours"
                        },
                        {
                            "name": "Disk",
                            "status": "OK",
                            "status_css": "bg-amber-100 text-amber-800",
                            "text": "3.0 GiB free of 24.0 GiB"
                        }
                    ]
                },
                // The Live card's own payload, a top-level key like the system page's `sample`.
                // No frame yet, so the card shows the placeholder and why.
                "live": {
                    "frame": null,
                    "note": "Waiting for the first frame from the camera."
                }
            }),
        )
        .expect("dashboard view should render");

    assert!(
        rendered.contains(r#"href="/""#),
        "expected the dashboard nav link from the shell, got: {rendered}"
    );
    // The shell's nav is what every page renders, so a page added to the sidebar
    // must be reachable from here, not only from itself.
    assert!(
        rendered.contains(r#"href="/logs""#),
        "expected the logs nav link from the shell, got: {rendered}"
    );
    assert!(
        rendered.contains(r#"href="/captures""#),
        "expected the captures nav link from the shell, got: {rendered}"
    );
    assert!(
        rendered.contains(r#"href="/system""#),
        "expected the system nav link from the shell, got: {rendered}"
    );
    assert!(
        rendered.contains(r#"action="/logout""#),
        "expected the sign-out form from the shell, got: {rendered}"
    );
    assert!(
        rendered.contains("t@example.com"),
        "expected the user's email, got: {rendered}"
    );

    for expected in [
        // Live: the paused-by-default card, its poll target and resume control, the placeholder,
        // why it is empty, and the scripts that make a frame's caption local and swap the card in.
        r#"id="live-view""#,
        r#"hx-get="/live""#,
        r#"hx-trigger="none""#,
        r#"data-live-state="paused""#,
        r#"data-live-toggle"#,
        "Resume",
        "Paused",
        r#"src="/static/img/no-capture-available.svg""#,
        "Waiting for the first frame from the camera.",
        r#"src="https://cdn.jsdelivr.net/npm/htmx.org@2.0.11/dist/htmx.min.js""#,
        r#"src="/static/js/live.js""#,
        r#"src="/static/js/local-time.js""#,
        // Status: the name, the text and the badge colour of a tile.
        "Captures",
        "14 captures in the last 24 hours",
        "bg-emerald-100 text-emerald-800",
        "Disk",
        "3.0 GiB free of 24.0 GiB",
        "bg-amber-100 text-amber-800",
    ] {
        assert!(
            rendered.contains(expected),
            "expected {expected:?} in the rendered page, got: {rendered}"
        );
    }
}

#[test]
fn renders_the_live_card_with_a_captured_frame() {
    let view = engine();

    let rendered = view
        .render(
            "dashboard/index.html",
            data!({
                "user": {"pid": "p", "name": "Test User", "email": "t@example.com"},
                "active": "dashboard",
                "dashboard": {"status": []},
                // `crate::live::Live`'s payload with a frame: the image is named by the frame's
                // instant (a cache-buster), and the caption is the `<time>` local-time.js rewrites.
                "live": {
                    "frame": {
                        "taken_at_ms": 1_790_510_400_000_i64,
                        "taken_at_utc": "2026-09-27T12:00:00Z",
                        "taken_at": "2026-09-27 12:00:00 UTC"
                    },
                    "note": null
                }
            }),
        )
        .expect("dashboard view should render");

    assert!(
        rendered.contains(r#"src="/live/image?at=1790510400000""#),
        "expected the frame's image, got: {rendered}"
    );
    assert!(
        rendered.contains(
            r#"<time datetime="2026-09-27T12:00:00Z" data-local-time>2026-09-27 12:00:00 UTC</time>"#
        ),
        "expected the frame's instant both as `datetime` and as the UTC fallback, got: {rendered}"
    );
    assert!(
        !rendered.contains("no-capture-available.svg"),
        "a captured frame replaces the placeholder, got: {rendered}"
    );
    assert!(
        !rendered.contains("Waiting for the first frame from the camera."),
        "a captured frame carries no waiting note, got: {rendered}"
    );
}

/// The `data-sample="…"` attribute value, HTML-unescaped the way a browser decodes it,
/// parsed back into the JSON the charts see.
fn parse_data_sample(rendered: &str) -> serde_json::Value {
    let marker = r#"data-sample=""#;
    let start = rendered
        .find(marker)
        .expect("the panel should carry the chart payload")
        + marker.len();
    let end = start
        + rendered[start..]
            .find('"')
            .expect("the payload attribute should be closed");
    let escaped = &rendered[start..end];

    let unescaped = escaped
        .replace("&quot;", "\"")
        .replace("&#34;", "\"")
        .replace("&amp;", "&");

    serde_json::from_str(&unescaped).expect("the payload should be valid json")
}

/// The `sample` object the system page reads, with `disk` as the only variation.
fn system_sample(disk: &serde_json::Value) -> serde_json::Value {
    data!({
        "taken_at_ms": 1_758_000_000_000_i64,
        "cpu_total": 42.0,
        "cpu_total_label": "42.0%",
        "cores": [
            {"name": "cpu0", "usage": 42.0, "usage_label": "42.0%"},
            {"name": "cpu1", "usage": 7.5, "usage_label": "7.5%"}
        ],
        "memory": {
            "total_bytes": 8_589_934_592_u64,
            "used_bytes": 3_221_225_472_u64,
            "available_bytes": 5_368_709_120_u64,
            "used_percent": 37.5,
            "used_percent_label": "37.5%",
            "used_label": "3.0 GiB",
            "total_label": "8.0 GiB",
            "available_label": "5.0 GiB",
            "swap_total_bytes": 0_u64,
            "swap_used_bytes": 0_u64,
            "swap_label": "0 B / 0 B"
        },
        "temps": [{"label": "coretemp Package id 0", "celsius": 45.0, "celsius_label": "45.0 °C"}],
        "disk": disk
    })
}

#[test]
fn renders_system_page_with_metrics_and_chart_payload() {
    let view = engine();

    // The same object the controller builds; every field the templates read.
    let sample = system_sample(&data!({
        "mount_point": "/",
        "file_system": "ext4",
        "total_bytes": 25_769_803_776_u64,
        "used_bytes": 18_361_767_936_u64,
        "available_bytes": 7_408_035_840_u64,
        "used_percent": 71.3,
        "used_percent_label": "71.3%",
        "used_label": "17.1 GiB",
        "total_label": "24.0 GiB",
        "available_label": "6.9 GiB"
    }));
    let sample_json = serde_json::to_string(&sample).expect("the sample should serialize");

    let rendered = view
        .render(
            "system/index.html",
            data!({
                "user": {"pid": "p", "name": "Test User", "email": "t@example.com"},
                "active": "system",
                "info": {"hostname": "host-1", "os": "Debian GNU/Linux 13", "arch": "x86_64"},
                "sample": sample,
                "sample_json": sample_json,
                "hardware": {
                    "fan": {
                        "on": true,
                        "state_label": "On",
                        "temperature_label": "47.5 °C",
                        "algorithm_label": "Hysteresis",
                        "control_state_label": "Cooling",
                        "decision_label": "Held on: above 45.0 °C",
                        "thresholds_label": "On at 50.0 °C / Off at 45.0 °C",
                        "source_label": "mock"
                    },
                    "environment": {
                        "humidity_label": "45.0%",
                        "pressure_label": "1013.0 hPa"
                    }
                }
            }),
        )
        .expect("system view should render");

    for expected in [
        "host-1",
        "Debian GNU/Linux 13",
        "x86_64",
        r#"hx-get="/system/metrics""#,
        r#"id="cpu-chart""#,
        r#"id="temp-chart""#,
        "cpu1",
        "3.0 GiB",
        "coretemp Package id 0",
        "6.9 GiB available · / (ext4)",
        "24.0 GiB",
        // The hardware card: the fan controller's state and the ambient reading.
        "Fan control",
        "Fan state",
        ">On</dd>",
        "SoC temperature",
        "47.5 °C",
        "Algorithm",
        "Hysteresis",
        "Control state",
        "Cooling",
        "Last decision",
        "Held on: above 45.0 °C",
        "Thresholds",
        "On at 50.0 °C / Off at 45.0 °C",
        "Input source",
        ">mock</dd>",
        "Humidity",
        "45.0%",
        "Pressure",
        "1013.0 hPa",
    ] {
        assert!(
            rendered.contains(expected),
            "expected {expected:?} in the rendered page, got: {rendered}"
        );
    }

    // The payload the charts read is the sample itself, not a re-encoding of it.
    let payload = parse_data_sample(&rendered);
    assert_eq!(payload["cpu_total"], data!(42.0));
    assert_eq!(payload["memory"]["used_percent"], data!(37.5));
    assert_eq!(payload["temps"][0]["celsius"], data!(45.0));
    assert_eq!(payload["disk"]["mount_point"], data!("/"));
}

#[test]
fn renders_system_page_without_a_disk() {
    let view = engine();
    let sample = system_sample(&data!(null));
    let sample_json = serde_json::to_string(&sample).expect("the sample should serialize");

    let rendered = view
        .render(
            "system/index.html",
            data!({
                "user": {"pid": "p", "name": "Test User", "email": "t@example.com"},
                "active": "system",
                "info": {"hostname": "host-1", "os": "Debian GNU/Linux 13", "arch": "x86_64"},
                "sample": sample,
                "sample_json": sample_json,
                "hardware": {"fan": null, "environment": null}
            }),
        )
        .expect("the system view should render without a disk");

    assert!(
        rendered.contains("No disks reported by this host."),
        "expected the no-disk text, got: {rendered}"
    );
    assert!(
        rendered.contains("No fan or environment sensor reported by this host."),
        "expected the no-hardware note, got: {rendered}"
    );
}

#[test]
fn renders_logs_page_with_entries_and_pager() {
    let view = engine();

    // The same object `LogsPageView` serializes; every key the template reads.
    let rendered = view
        .render(
            "logs/index.html",
            data!({
                "user": {"pid": "p", "name": "Test User", "email": "t@example.com"},
                "active": "logs",
                "logs": {
                    "entries": [{
                        "timestamp": "2026-09-26 10:02:00.000",
                        "timestamp_utc": "2026-09-26T10:02:00.000Z",
                        "level": "WARN",
                        "level_css": "bg-amber-100 text-amber-800",
                        "target": "sagan::test",
                        "message": "disk almost full",
                        "extra": r#"{"k":"v"}"#
                    }],
                    "pager": {
                        "page": 2,
                        "total_pages": 3,
                        "total_items": 120,
                        "prev_url": "/logs?page=1&level=warn",
                        "next_url": "/logs?page=3&level=warn",
                        "first_url": "/logs?page=1&level=warn",
                        "last_url": "/logs?page=3&level=warn"
                    },
                    "truncated": false,
                    "dir": "logs",
                    "enabled": true,
                    "level_value": "warn",
                    "from": {
                        "date": "2026-09-26",
                        "time": "10:00:00",
                        "utc": "2026-09-26T10:00:00"
                    },
                    "to": {"date": "", "time": "", "utc": ""}
                }
            }),
        )
        .expect("logs view should render");

    for expected in [
        "bg-amber-100 text-amber-800",
        "disk almost full",
        "&quot;k&quot;:&quot;v&quot;",
        "2026-09-26 10:02:00.000",
        // The row's timestamp: the instant for the browser, the UTC text as the fallback.
        r#"<time datetime="2026-09-26T10:02:00.000Z" data-local-time>"#,
        // The filter boundary the local-time script converts: the UTC instant on the group,
        // the split UTC values in the two controls the reader edits, and the hidden input
        // that is the only part of the boundary submitted.
        r#"id="logs-from" data-utc="2026-09-26T10:00:00""#,
        r#"id="logs-from-date" aria-label="From date" value="2026-09-26""#,
        r#"id="logs-from-time" aria-label="From time" step="1" value="10:00:00""#,
        r#"id="logs-from-utc" name="from" value="2026-09-26T10:00:00">"#,
        r#"src="/static/js/time-filter.js""#,
        // The pager keeps the active filters, HTML-escaped in the attribute.
        r#"href="/logs?page=3&amp;level=warn""#,
        r#"href="/logs?page=1&amp;level=warn""#,
        "Page 2 of 3",
        "120 entries",
        // The sidebar link, added by this page's `nav` block override.
        r#"href="/logs""#,
    ] {
        assert!(
            rendered.contains(expected),
            "expected {expected:?} in the rendered page, got: {rendered}"
        );
    }

    assert!(
        rendered.contains(r#"href="/system""#),
        "the overridden nav block should keep the shell's other links, got: {rendered}"
    );
    assert!(
        rendered.contains(r#"<option value="warn"  selected>"#),
        "the level select should echo the active filter, got: {rendered}"
    );
}

#[test]
fn renders_logs_empty_state() {
    let view = engine();

    let rendered = view
        .render(
            "logs/index.html",
            data!({
                "user": {"pid": "p", "name": "Test User", "email": "t@example.com"},
                "active": "logs",
                "logs": {
                    "entries": [],
                    "pager": {
                        "page": 1,
                        "total_pages": 1,
                        "total_items": 0,
                        "prev_url": null,
                        "next_url": null,
                        "first_url": null,
                        "last_url": null
                    },
                    "truncated": false,
                    "dir": "logs",
                    "enabled": false,
                    "level_value": "all",
                    "from": {"date": "", "time": "", "utc": ""},
                    "to": {"date": "", "time": "", "utc": ""}
                }
            }),
        )
        .expect("the empty logs view should render");

    assert!(
        rendered.contains("No log entries match these filters."),
        "expected the empty state, got: {rendered}"
    );
    assert!(
        rendered.contains("File logging is disabled"),
        "expected the disabled-logger note, got: {rendered}"
    );
}

#[test]
fn renders_captures_page_with_grid_and_pager() {
    let view = engine();

    let rendered = view
        .render(
            "captures/index.html",
            data!({
                "user": {"pid": "p", "name": "Test User", "email": "t@example.com"},
                "active": "captures",
                "captures": {
                    "entries": [{
                        "filename": "1790557200000.jpg",
                        "timestamp": "2026-09-27 12:00:00 UTC",
                        "timestamp_utc": "2026-09-27T12:00:00Z",
                        "view_url": "/captures/1790557200000.jpg",
                        "image_url": "/captures/1790557200000.jpg/image",
                        "download_url": "/captures/1790557200000.jpg/download"
                    }],
                    "pager": {
                        "page": 2,
                        "total_pages": 3,
                        "total_items": 50,
                        "prev_url": "/captures?page=1&from=2026-09-26T10:00:00",
                        "next_url": "/captures?page=3&from=2026-09-26T10:00:00",
                        "first_url": "/captures?page=1&from=2026-09-26T10:00:00",
                        "last_url": "/captures?page=3&from=2026-09-26T10:00:00"
                    },
                    "dir": "captures",
                    "from": {
                        "date": "2026-09-26",
                        "time": "10:00:00",
                        "utc": "2026-09-26T10:00:00"
                    },
                    "to": {"date": "", "time": "", "utc": ""}
                }
            }),
        )
        .expect("captures view should render");

    for expected in [
        // The sidebar link and active page.
        r#"href="/captures""#,
        r#"class="block rounded-md px-3 py-2 text-sm font-medium bg-slate-100 text-slate-900">Captures</a>"#,
        "Images written to captures.",
        // The grid cell links to the larger view and displays the image and local-time hook.
        r#"href="/captures/1790557200000.jpg""#,
        r#"src="/captures/1790557200000.jpg/image""#,
        r#"<time datetime="2026-09-27T12:00:00Z" data-local-time>2026-09-27 12:00:00 UTC</time>"#,
        // The shared filter boundary and script.
        r#"id="captures-from" data-utc="2026-09-26T10:00:00" data-time-boundary"#,
        r#"id="captures-from-date" aria-label="From date" value="2026-09-26""#,
        r#"id="captures-from-time" aria-label="From time" step="1" value="10:00:00""#,
        r#"id="captures-from-utc" name="from" value="2026-09-26T10:00:00">"#,
        r#"src="/static/js/time-filter.js""#,
        // The shared pager keeps the active filter and uses the logs page's count wording.
        r#"href="/captures?page=3&amp;from=2026-09-26T10:00:00""#,
        "Page 2 of 3",
        "50 entries",
    ] {
        assert!(
            rendered.contains(expected),
            "expected {expected:?} in the rendered page, got: {rendered}"
        );
    }
}

#[test]
fn renders_captures_empty_state() {
    let view = engine();

    let rendered = view
        .render(
            "captures/index.html",
            data!({
                "user": {"pid": "p", "name": "Test User", "email": "t@example.com"},
                "active": "captures",
                "captures": {
                    "entries": [],
                    "pager": {
                        "page": 1,
                        "total_pages": 1,
                        "total_items": 0,
                        "prev_url": null,
                        "next_url": null,
                        "first_url": null,
                        "last_url": null
                    },
                    "dir": "captures",
                    "from": {"date": "", "time": "", "utc": ""},
                    "to": {"date": "", "time": "", "utc": ""}
                }
            }),
        )
        .expect("empty captures view should render");

    assert!(
        rendered.contains("No captures match these filters."),
        "expected the empty state, got: {rendered}"
    );
    assert!(
        rendered.contains("Nothing was read from captures."),
        "expected the empty state to name the directory, got: {rendered}"
    );
}

#[test]
fn renders_capture_detail_page_with_download() {
    let view = engine();

    let rendered = view
        .render(
            "captures/show.html",
            data!({
                "user": {"pid": "p", "name": "Test User", "email": "t@example.com"},
                "active": "captures",
                "capture": {
                    "filename": "1790557200000.jpg",
                    "timestamp": "2026-09-27 12:00:00 UTC",
                    "timestamp_utc": "2026-09-27T12:00:00Z",
                    "view_url": "/captures/1790557200000.jpg",
                    "image_url": "/captures/1790557200000.jpg/image",
                    "download_url": "/captures/1790557200000.jpg/download"
                }
            }),
        )
        .expect("capture detail view should render");

    for expected in [
        r#"href="/captures""#,
        r#"src="/captures/1790557200000.jpg/image""#,
        r#"href="/captures/1790557200000.jpg/download""#,
        r#"<time datetime="2026-09-27T12:00:00Z" data-local-time>2026-09-27 12:00:00 UTC</time>"#,
        "Download JPEG",
        "1790557200000.jpg",
        r#"src="/static/js/local-time.js""#,
    ] {
        assert!(
            rendered.contains(expected),
            "expected {expected:?} in the capture detail page, got: {rendered}"
        );
    }
}

#[test]
fn renders_jobs_page_with_summary_and_history() {
    let view = engine();

    let rendered = view
        .render(
            "jobs/index.html",
            data!({
                "user": {"pid": "p", "name": "Test User", "email": "t@example.com"},
                "active": "jobs",
                "jobs": jobs_object(
                    &[job_summary(
                        "capture",
                        "Every 5 minutes",
                        "succeeded",
                        "2026-09-27T23:00:00+00:00",
                        "12.0 s",
                        "2026-09-27T23:05:00+00:00",
                        false
                    )],
                    &[run_row("capture", "succeeded", "1790557201099.jpg (350 bytes)")],
                    1,
                    2,
                    26,
                    None,
                    Some("/jobs?page=2")
                )
            }),
        )
        .expect("jobs view should render");

    for expected in [
        // The sidebar link this page's shell adds.
        r#"href="/jobs""#,
        "Periodic jobs",
        // The one registered job, its cadence and its newest run.
        "capture",
        "Every 5 minutes",
        "Takes a still image from the camera and stores it in the file store.",
        ">succeeded<",
        // The timestamp carries the instant for the browser and the UTC text as the fallback.
        r#"<time datetime="2026-09-27T23:00:00+00:00" data-local-time>"#,
        "2026-09-27 23:00:00 UTC",
        "(12.0 s ago)",
        r#"src="/static/js/local-time.js""#,
        // The run history: the row's detail, and the pager with more to come.
        "Runs",
        "1790557201099.jpg (350 bytes)",
        "Page 1 of 2",
        "26 runs",
        "Next",
        "/jobs?page=2",
        // This page overrides `head`, so it has to keep the base's own head — without
        // `super()` the Tailwind build is dropped and the page renders unstyled.
        "https://cdn.jsdelivr.net/npm/@tailwindcss/browser@4",
    ] {
        assert!(
            rendered.contains(expected),
            "expected {expected:?} in the rendered page, got: {rendered}"
        );
    }

    assert!(
        !rendered.contains("bg-amber-50"),
        "a job whose newest run is the due slot is not highlighted: {rendered}"
    );
    assert!(
        !rendered.contains("Previous"),
        "the first page offers no previous link: {rendered}"
    );
}

#[test]
fn renders_jobs_page_with_overdue_job_and_no_runs() {
    let view = engine();

    // A job that has never run, with a slot due now: the row is highlighted, the status reads
    // `never`, and the history is the empty state rather than an empty table.
    let rendered = view
        .render(
            "jobs/index.html",
            data!({
                "user": {"pid": "p", "name": "Test User", "email": "t@example.com"},
                "active": "jobs",
                "jobs": jobs_object(
                    &[job_summary(
                        "capture",
                        "Every hour",
                        "never",
                        "",
                        "",
                        "2026-09-27T23:01:00+00:00",
                        true
                    )],
                    &[],
                    1,
                    1,
                    0,
                    None,
                    None
                )
            }),
        )
        .expect("jobs view should render an overdue job");

    for expected in [
        "Every hour",
        ">never<",
        "No run has been recorded yet.",
        "2026-09-27 23:01:00 UTC",
    ] {
        assert!(
            rendered.contains(expected),
            "expected {expected:?} in the rendered page, got: {rendered}"
        );
    }
    assert!(
        rendered.contains("bg-amber-50"),
        "an overdue job is highlighted: {rendered}"
    );
}

#[test]
fn renders_jobs_page_second_page_with_a_previous_link() {
    let view = engine();

    let rendered = view
        .render(
            "jobs/index.html",
            data!({
                "user": {"pid": "p", "name": "Test User", "email": "t@example.com"},
                "active": "jobs",
                "jobs": jobs_object(
                    &[job_summary(
                        "capture",
                        "Every hour",
                        "failed",
                        "2026-09-27T23:00:00+00:00",
                        "1m 00s",
                        "2026-09-28T00:00:00+00:00",
                        false
                    )],
                    &[
                        run_row("capture", "failed", "hardware is not available on this host"),
                        run_row("capture", "running", "")
                    ],
                    2,
                    2,
                    26,
                    Some("/jobs?page=1"),
                    None
                )
            }),
        )
        .expect("jobs view should render the second page");

    for expected in [
        "Page 2 of 2",
        "Previous",
        "First",
        "/jobs?page=1",
        // Each status keeps its own badge.
        "bg-red-100 text-red-800",
        "bg-sky-100 text-sky-800",
        ">failed<",
        ">running<",
        "hardware is not available on this host",
    ] {
        assert!(
            rendered.contains(expected),
            "expected {expected:?} in the rendered page, got: {rendered}"
        );
    }
}

/// One job summary row as `JobSummaryView` serializes it.
fn job_summary(
    name: &str,
    interval: &str,
    last_status: &str,
    last_utc: &str,
    last_age: &str,
    next_utc: &str,
    overdue: bool,
) -> serde_json::Value {
    let last_status_css = match last_status {
        "running" => "bg-sky-100 text-sky-800",
        "succeeded" => "bg-emerald-100 text-emerald-800",
        "failed" => "bg-red-100 text-red-800",
        _ => "bg-slate-100 text-slate-700",
    };
    let last_label = if last_utc.is_empty() {
        ""
    } else {
        "2026-09-27 23:00:00 UTC"
    };
    let next_label = if next_utc.is_empty() {
        ""
    } else {
        "2026-09-27 23:01:00 UTC"
    };

    data!({
        "name": name,
        "detail": "Takes a still image from the camera and stores it in the file store.",
        "interval": interval,
        "last_status": last_status,
        "last_status_css": last_status_css,
        "last_utc": last_utc,
        "last_label": last_label,
        "last_age": last_age,
        "next_utc": next_utc,
        "next_label": next_label,
        "overdue": overdue
    })
}

/// One run row as `RunRowView` serializes it.
fn run_row(job: &str, status: &str, detail: &str) -> serde_json::Value {
    let status_css = match status {
        "running" => "bg-sky-100 text-sky-800",
        "succeeded" => "bg-emerald-100 text-emerald-800",
        "failed" => "bg-red-100 text-red-800",
        _ => "bg-slate-100 text-slate-700",
    };

    data!({
        "job": job,
        "status": status,
        "status_css": status_css,
        "slot_utc": "2026-09-27T23:00:00+00:00",
        "slot_label": "2026-09-27 23:00:00 UTC",
        "started_utc": "2026-09-27T23:00:01+00:00",
        "started_label": "2026-09-27 23:00:01 UTC",
        "elapsed_label": "12.0 s",
        "detail": detail
    })
}

/// The `jobs` object the template reads, with the summary, history and pager as the variation.
fn jobs_object(
    jobs: &[serde_json::Value],
    runs: &[serde_json::Value],
    page: u64,
    total_pages: u64,
    total_items: u64,
    prev_url: Option<&str>,
    next_url: Option<&str>,
) -> serde_json::Value {
    let first_url = if page > 1 { Some("/jobs?page=1") } else { None };
    let last_url = if page < total_pages {
        Some(format!("/jobs?page={total_pages}"))
    } else {
        None
    };

    data!({
        "jobs": jobs,
        "runs": runs,
        "page": page,
        "total_pages": total_pages,
        "total_items": total_items,
        "prev_url": prev_url,
        "next_url": next_url,
        "first_url": first_url,
        "last_url": last_url
    })
}
