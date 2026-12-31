use crate::{
    backups::BackupParams,
    captures::{CaptureParams, CaptureSettings},
    controllers::current_user,
    jobs::{self, PeriodicJob},
    models::{app_settings, job_runs},
    views::{
        configuration::{BackupView, CapturesView},
        user::UserView,
    },
};
use axum::http::StatusCode;
use loco_rs::prelude::*;
use serde::Deserialize;

/// The redirect marker `save_captures` sets, so a reload after a save re-reads instead of
/// re-posting the form.
#[derive(Debug, Deserialize)]
pub struct PageParams {
    pub saved: Option<String>,
}

/// `GET /configuration` — the runtime settings, section by section.
#[debug_handler]
async fn index(
    ViewEngine(v): ViewEngine<TeraView>,
    auth: Option<auth::JWT>,
    State(ctx): State<AppContext>,
    Query(params): Query<PageParams>,
) -> Result<Response> {
    let Some(user) = current_user(&ctx, auth).await? else {
        return format::redirect("/login");
    };

    let settings = app_settings::Model::capture_settings(&ctx.db).await?;
    let backup_settings = app_settings::Model::backup_settings(&ctx.db).await?;

    render_page(
        &v,
        &user,
        &CapturesView::from_interval(&settings.interval),
        &BackupView::from_settings(&backup_settings),
        None,
        params.saved.is_some(),
    )
}

/// `POST /configuration/captures` — save the Captures interval.
///
/// A rejected submission re-renders the page (422) with the message and the values as typed; a
/// saved one redirects, so a reload re-reads.
#[debug_handler]
async fn save_captures(
    ViewEngine(v): ViewEngine<TeraView>,
    auth: Option<auth::JWT>,
    State(ctx): State<AppContext>,
    Form(params): Form<CaptureParams>,
) -> Result<Response> {
    let Some(user) = current_user(&ctx, auth).await? else {
        return format::redirect("/login");
    };

    let settings = app_settings::Model::capture_settings(&ctx.db).await?;

    let interval = match params.interval() {
        Ok(interval) => interval,
        Err(message) => {
            let backup_settings = app_settings::Model::backup_settings(&ctx.db).await?;
            return render_page(
                &v,
                &user,
                &CapturesView::rejected(&settings.interval, &params),
                &BackupView::from_settings(&backup_settings),
                Some(&message),
                false,
            );
        }
    };

    app_settings::Model::save_capture_settings(&ctx.db, &CaptureSettings { interval }).await?;

    format::redirect("/configuration?saved=1")
}

/// `POST /configuration/backups` — save the Backups settings.
///
/// A rejected submission re-renders the page (422) with the message and the values as typed; a
/// saved one redirects. Disabling backups cancels any queued manual request.
#[debug_handler]
async fn save_backups(
    ViewEngine(v): ViewEngine<TeraView>,
    auth: Option<auth::JWT>,
    State(ctx): State<AppContext>,
    Form(params): Form<BackupParams>,
) -> Result<Response> {
    let Some(user) = current_user(&ctx, auth).await? else {
        return format::redirect("/login");
    };

    let stored = app_settings::Model::backup_settings(&ctx.db).await?;

    let settings = match params.settings(&stored) {
        Ok(settings) => settings,
        Err(message) => {
            let capture_settings = app_settings::Model::capture_settings(&ctx.db).await?;
            return render_page(
                &v,
                &user,
                &CapturesView::from_interval(&capture_settings.interval),
                &BackupView::rejected(&stored, &params),
                Some(&message),
                false,
            );
        }
    };

    app_settings::Model::save_backup_settings(&ctx.db, &settings).await?;

    if !settings.enabled {
        job_runs::Model::cancel_queued(&ctx.db, jobs::BACKUP.name()).await?;
    }

    format::redirect("/configuration?saved=1")
}

/// Renders the page; a message means the submission was rejected, which is a 422 rather than a
/// successful 200 with an error banner.
fn render_page(
    v: &TeraView,
    user: &UserView,
    captures: &CapturesView,
    backup: &BackupView,
    error: Option<&str>,
    saved: bool,
) -> Result<Response> {
    let status = if error.is_some() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };

    format::render().status(status).view(
        v,
        "configuration/index.html",
        data!({
            "user": user,
            "active": "configuration",
            "captures": captures,
            "backup": backup,
            "error": error,
            "saved": saved,
        }),
    )
}

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/configuration")
        .add("/", get(index))
        .add("/captures", post(save_captures))
        .add("/backups", post(save_backups))
}
