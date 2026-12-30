use axum::{body::Body, http::StatusCode};

use crate::{
    captures::{self, CapturesParams, CapturesQuery},
    controllers::current_user,
    jobs::capture::CaptureConfig,
    views::captures::{CaptureView, CapturesPageView},
};
use loco_rs::prelude::*;

/// `GET /captures` — the stored camera captures, newest first.
///
/// The files are written by the capture job into `settings.capture.dir`; there
/// is no database table, so the handler resolves the user, parses the filter,
/// and hands the directory and query to `captures::read_page`.
#[debug_handler]
async fn index(
    ViewEngine(v): ViewEngine<TeraView>,
    auth: Option<auth::JWT>,
    State(ctx): State<AppContext>,
    Query(params): Query<CapturesParams>,
) -> Result<Response> {
    let Some(user) = current_user(&ctx, auth).await? else {
        return format::redirect("/login");
    };

    let dir = CaptureConfig::from_context(&ctx.config)?.dir;
    let query = CapturesQuery::from_params(&params);
    let page = captures::read_page(&dir, &query);
    let view = CapturesPageView::new(&dir, page, &query);

    format::render().view(
        &v,
        "captures/index.html",
        data!({"user": user, "active": "captures", "captures": view}),
    )
}

/// `GET /captures/{filename}` — the larger single-image view and its download action.
#[debug_handler]
async fn show(
    ViewEngine(v): ViewEngine<TeraView>,
    Path(filename): Path<String>,
    auth: Option<auth::JWT>,
    State(ctx): State<AppContext>,
) -> Result<Response> {
    let Some(user) = current_user(&ctx, auth).await? else {
        return format::redirect("/login");
    };

    let dir = CaptureConfig::from_context(&ctx.config)?.dir;
    let Some(entry) = captures::find(&dir, &filename) else {
        return empty_status(StatusCode::NOT_FOUND);
    };

    format::render().view(
        &v,
        "captures/show.html",
        data!({"user": user, "active": "captures", "capture": CaptureView::from(&entry)}),
    )
}

/// `GET /captures/{filename}/image` — the JPEG bytes for the grid and larger view.
#[debug_handler]
async fn image(
    Path(filename): Path<String>,
    auth: Option<auth::JWT>,
    State(ctx): State<AppContext>,
) -> Result<Response> {
    if current_user(&ctx, auth).await?.is_none() {
        return empty_status(StatusCode::UNAUTHORIZED);
    }

    let Some((_, bytes)) = read_capture(&ctx, &filename)? else {
        return empty_status(StatusCode::NOT_FOUND);
    };

    format::render()
        .header("content-type", "image/jpeg")
        .header("cache-control", "private, max-age=31536000, immutable")
        .response()
        .body(Body::from(bytes))
        .map_err(Error::from)
}

/// `GET /captures/{filename}/download` — the JPEG bytes as an attachment.
#[debug_handler]
async fn download(
    Path(filename): Path<String>,
    auth: Option<auth::JWT>,
    State(ctx): State<AppContext>,
) -> Result<Response> {
    if current_user(&ctx, auth).await?.is_none() {
        return empty_status(StatusCode::UNAUTHORIZED);
    }

    let Some((entry, bytes)) = read_capture(&ctx, &filename)? else {
        return empty_status(StatusCode::NOT_FOUND);
    };
    let disposition = format!("attachment; filename=\"{}\"", entry.filename);

    format::render()
        .header("content-type", "image/jpeg")
        .header("content-disposition", &disposition)
        .header("cache-control", "no-store")
        .response()
        .body(Body::from(bytes))
        .map_err(Error::from)
}

/// Resolves a validated capture file and reads its bytes.
///
/// `captures::find` only accepts a `<milliseconds>.jpg` name inside the configured
/// directory, so a hand-edited URL cannot escape it.
fn read_capture(
    ctx: &AppContext,
    filename: &str,
) -> Result<Option<(captures::CaptureEntry, Vec<u8>)>> {
    let dir = CaptureConfig::from_context(&ctx.config)?.dir;
    let Some(entry) = captures::find(&dir, filename) else {
        return Ok(None);
    };

    match std::fs::read(entry.path(&dir)) {
        Ok(bytes) => Ok(Some((entry, bytes))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn empty_status(status: StatusCode) -> Result<Response> {
    format::render().status(status).empty()
}

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/captures")
        .add("/", get(index))
        .add("/{filename}", get(show))
        .add("/{filename}/image", get(image))
        .add("/{filename}/download", get(download))
}
