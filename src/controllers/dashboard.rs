use axum::{body::Body, http::StatusCode};
use chrono::{Duration, Local, Utc};

use crate::{
    backups,
    captures::{self, CaptureActivity},
    controllers::{current_user, monitor},
    jobs::{self, PeriodicJob},
    live::{self, LiveConfig},
    models::{app_settings, job_runs},
    views::dashboard::DashboardView,
};
use loco_rs::prelude::*;

/// `GET /` — the signed-in home page.
///
/// HTML, so a missing/expired/forged cookie must land on the login form, not on
/// a 401 JSON body: the resolution in `controllers::current_user` returns `None`
/// for every token failure instead of rejecting, which is exactly this behaviour.
#[debug_handler]
async fn index(
    ViewEngine(v): ViewEngine<TeraView>,
    auth: Option<auth::JWT>,
    State(ctx): State<AppContext>,
) -> Result<Response> {
    let Some(user) = current_user(&ctx, auth).await? else {
        return format::redirect("/login");
    };

    let monitor = monitor(&ctx)?;
    let settings = app_settings::Model::capture_settings(&ctx.db).await?;
    let now = Local::now();
    let end = now.with_timezone(&Utc);
    let window = Duration::hours(captures::DASHBOARD_WINDOW_HOURS);
    let count =
        job_runs::Model::count_succeeded_between(&ctx.db, jobs::CAPTURE.name(), end - window, end)
            .await?;
    let captures = CaptureActivity::new(count, settings.interval, now, window);
    let backup_settings = app_settings::Model::backup_settings(&ctx.db).await?;
    let backup = backups::dashboard_reading(&backup_settings).await;

    format::render().view(
        &v,
        "dashboard/index.html",
        data!({
            "user": user,
            "active": "dashboard",
            "dashboard": DashboardView::new(&monitor.sample(), &captures, &backup, end.with_timezone(&Utc)),
            // The Live card's own payload, a top-level key like the system page's `sample`.
            "live": live::snapshot(&ctx)?,
        }),
    )
}

/// `GET /live` — the Live card's fragment, polled by `static/js/live.js` while resumed
/// (`dashboard/_live.html`).
///
/// Deliberately does not resolve the user row (that would be a query per poll), the way
/// `/system/metrics` does not.
#[debug_handler]
async fn live_view(
    ViewEngine(v): ViewEngine<TeraView>,
    auth: Option<auth::JWT>,
    State(ctx): State<AppContext>,
) -> Result<Response> {
    if auth.is_none() {
        // htmx follows `HX-Redirect` instead of swapping a 401 body.
        return format::render()
            .status(StatusCode::UNAUTHORIZED)
            .header("HX-Redirect", "/login")
            .empty();
    }

    let live = live::refresh(&ctx).await?;
    format::render().view(&v, "dashboard/_live.html", data!({ "live": live }))
}

/// `GET /live/image` — the newest live frame's bytes.
///
/// The `at` query the card appends is a cache-buster only; what is served is the newest frame, so
/// a poll and the image it named can never disagree about which file exists.
#[debug_handler]
async fn live_image(auth: Option<auth::JWT>, State(ctx): State<AppContext>) -> Result<Response> {
    if auth.is_none() {
        return format::render().status(StatusCode::UNAUTHORIZED).empty();
    }

    let dir = LiveConfig::from_context(&ctx.config)?.dir;
    let Some(frame) = live::newest(&dir) else {
        return format::render().status(StatusCode::NOT_FOUND).empty();
    };

    format::render()
        .header("content-type", "image/jpeg")
        .header("cache-control", "no-store")
        .response()
        .body(Body::from(std::fs::read(frame.path)?))
        .map_err(Error::from)
}

pub fn routes() -> Routes {
    Routes::new()
        .add("/", get(index))
        .add("/live", get(live_view))
        .add("/live/image", get(live_image))
}
