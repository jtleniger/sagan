use axum::http::StatusCode;
use chrono::Utc;
use serde::Deserialize;

use crate::{
    backups,
    controllers::current_user,
    jobs::{self, PeriodicJob},
    models::{app_settings, job_runs},
    views::{backups::BackupsView, jobs::RunRowView, user::UserView},
};
use loco_rs::prelude::*;

/// The query string `POST /backups/run` redirects to after queueing a request.
#[derive(Debug, Deserialize)]
pub struct BackupsParams {
    pub queued: Option<String>,
}

/// `GET /backups` — the backup summary, newest run and manual-run button.
#[debug_handler]
async fn index(
    ViewEngine(v): ViewEngine<TeraView>,
    auth: Option<auth::JWT>,
    State(ctx): State<AppContext>,
    Query(params): Query<BackupsParams>,
) -> Result<Response> {
    let Some(user) = current_user(&ctx, auth).await? else {
        return format::redirect("/login");
    };

    render_page(&v, &ctx, &user, params.queued.is_some(), None).await
}

/// `POST /backups/run` — queue a manual backup request for the next dispatcher tick.
///
/// Success returns immediately (303) with the request row waiting in `job_runs`; a rejected
/// request re-renders the full page with its message and a 422.
#[debug_handler]
async fn run(
    ViewEngine(v): ViewEngine<TeraView>,
    auth: Option<auth::JWT>,
    State(ctx): State<AppContext>,
) -> Result<Response> {
    let Some(user) = current_user(&ctx, auth).await? else {
        return format::redirect("/login");
    };

    let settings = app_settings::Model::backup_settings(&ctx.db).await?;
    if !settings.enabled {
        return render_page(
            &v,
            &ctx,
            &user,
            false,
            Some("Enable backups before running one."),
        )
        .await;
    }
    if !settings.is_complete() {
        return render_page(
            &v,
            &ctx,
            &user,
            false,
            Some("Backup settings are incomplete."),
        )
        .await;
    }

    let now = Utc::now();
    if is_busy(&ctx, now).await? {
        return render_page(
            &v,
            &ctx,
            &user,
            false,
            Some("A backup is already queued or running."),
        )
        .await;
    }

    let requested = job_runs::Model::request(&ctx.db, jobs::BACKUP.name(), now).await?;
    if requested.is_none() {
        return render_page(
            &v,
            &ctx,
            &user,
            false,
            Some("A backup is already queued or running."),
        )
        .await;
    }

    format::redirect("/backups?queued=1")
}

/// Whether a queued request exists or a fresh run is still working.
async fn is_busy(ctx: &AppContext, now: chrono::DateTime<Utc>) -> Result<bool> {
    if job_runs::Model::queued(&ctx.db, jobs::BACKUP.name())
        .await?
        .is_some()
    {
        return Ok(true);
    }
    Ok(job_runs::Model::running(&ctx.db, jobs::BACKUP.name())
        .await?
        .is_some_and(|row| row.age(now) < jobs::BACKUP.stale_after()))
}

/// Renders the full page; `error` turns the response into a 422 with the banner.
async fn render_page(
    v: &TeraView,
    ctx: &AppContext,
    user: &UserView,
    queued: bool,
    error: Option<&str>,
) -> Result<Response> {
    let settings = app_settings::Model::backup_settings(&ctx.db).await?;
    let now = Utc::now();
    let last = job_runs::Model::newest(&ctx.db, jobs::BACKUP.name()).await?;
    let busy = is_busy(ctx, now).await?;

    let mut bucket = None;
    let mut bucket_error = None;
    if settings.is_complete() {
        match backups::bucket_summary(&settings).await {
            Ok(summary) => bucket = Some(summary),
            Err(err) => {
                tracing::warn!(error = %err, "could not read the backup bucket");
                bucket_error = Some("Could not read the backup bucket.".to_string());
            }
        }
    }

    let view = BackupsView::new(
        &settings,
        bucket,
        bucket_error,
        last.as_ref().map(|row| RunRowView::new(row, now)),
        busy,
    );
    let status = if error.is_some() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };

    format::render().status(status).view(
        v,
        "backups/index.html",
        data!({
            "user": user,
            "active": "backups",
            "backup": view,
            "queued": queued,
            "error": error,
        }),
    )
}

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/backups")
        .add("/", get(index))
        .add("/run", post(run))
}
