//! `/backups` — the summary page, the manual-run queue, and the dispatcher executing it.

use std::net::TcpListener;
use std::path::Path;

use chrono::{Duration, Local, Utc};
use loco_rs::{app::AppContext, testing::prelude::*};
use sagan::{
    app::App,
    backups::BackupSettings,
    captures::CaptureInterval,
    jobs::{self, PeriodicJob},
    models::{
        app_settings,
        job_runs::{self, Model, Status},
        users::{self, RegisterParams},
    },
    tasks::periodic_work::dispatch,
};
use sea_orm::EntityTrait;
use serial_test::serial;

use crate::support::s3::MockS3;

const EMAIL: &str = "backups@loco.com";
const PASSWORD: &str = "1234";
const CAPTURE_DIR: &str = "target/test-captures";

fn session() -> RequestConfig {
    RequestConfigBuilder::new().save_cookies(true).build()
}

async fn create_user(ctx: &AppContext) {
    users::Model::create_with_password(
        &ctx.db,
        &RegisterParams {
            email: EMAIL.to_string(),
            password: PASSWORD.to_string(),
            name: "loco".to_string(),
        },
    )
    .await
    .expect("the test user should be created");
}

fn settings_for(mock: &MockS3) -> BackupSettings {
    BackupSettings {
        enabled: true,
        interval: CaptureInterval::Hourly,
        endpoint: mock.endpoint().to_string(),
        bucket: mock.bucket().to_string(),
        access_key: "ak".to_string(),
        secret_key: "sk".to_string(),
    }
}

fn unreachable_endpoint() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free local port should bind");
    let addr = listener
        .local_addr()
        .expect("the listener should have an address");
    drop(listener);
    format!("http://{addr}")
}

#[tokio::test]
#[serial]
async fn backups_redirects_to_login_without_cookie() {
    request_with_config::<App, _, _>(session(), |request, _ctx| async move {
        let res = request.get("/backups").await;

        assert_eq!(res.status_code(), 303);
        assert_eq!(res.header("location"), "/login");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn backups_page_shows_the_bucket_summary_last_run_and_button() {
    request_with_config::<App, _, _>(session(), |request, ctx| async move {
        create_user(&ctx).await;
        let mock = MockS3::start().await;
        mock.seed("captures/1790000000000.jpg", "2026-09-27T12:00:00Z");
        app_settings::Model::save_backup_settings(&ctx.db, &settings_for(&mock))
            .await
            .expect("the settings should save");

        let now = Utc::now();
        let claimed = Model::claim(&ctx.db, jobs::BACKUP.name(), now, now)
            .await
            .expect("the claim runs")
            .expect("the slot is free");
        Model::finish(
            &ctx.db,
            claimed.id,
            Status::Succeeded,
            Some("1 uploaded, 0 already backed up"),
            now,
        )
        .await
        .expect("the run closes");
        let login = request
            .post("/login")
            .form(&[("email", EMAIL), ("password", PASSWORD)])
            .await;
        assert_eq!(login.status_code(), 303);

        let res = request.get("/backups").await;

        assert_eq!(res.status_code(), 200);
        let body = res.text();
        for expected in [
            "Backups",
            "Enabled, Every hour",
            mock.endpoint(),
            mock.bucket(),
            "Backed-up files",
            ">1</dd>",
            "2026-09-27 12:00:00 UTC",
            ">succeeded<",
            "1 uploaded, 0 already backed up",
            "Run backup now",
        ] {
            assert!(
                body.contains(expected),
                "expected {expected:?} on the backups page, got: {body}"
            );
        }
        assert!(
            body.contains(r#"src="/static/js/local-time.js""#),
            "expected the local-time script, got: {body}"
        );
    })
    .await;
}

#[tokio::test]
#[serial]
async fn backups_page_survives_an_unreachable_bucket() {
    request_with_config::<App, _, _>(session(), |request, ctx| async move {
        create_user(&ctx).await;
        let settings = BackupSettings {
            enabled: true,
            interval: CaptureInterval::Hourly,
            endpoint: unreachable_endpoint(),
            bucket: "bucket".to_string(),
            access_key: "ak".to_string(),
            secret_key: "sk".to_string(),
        };
        app_settings::Model::save_backup_settings(&ctx.db, &settings)
            .await
            .expect("the settings should save");
        let login = request
            .post("/login")
            .form(&[("email", EMAIL), ("password", PASSWORD)])
            .await;
        assert_eq!(login.status_code(), 303);

        let res = request.get("/backups").await;

        assert_eq!(res.status_code(), 200);
        let body = res.text();
        assert!(
            body.contains("Could not read the backup bucket."),
            "expected the bucket error, got: {body}"
        );
        assert!(body.contains("Unavailable"), "{body}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn manual_run_queues_executes_and_rejects_a_second_request() {
    request_with_config::<App, _, _>(session(), |request, ctx| async move {
        create_user(&ctx).await;
        let _ = std::fs::remove_dir_all(CAPTURE_DIR);
        std::fs::create_dir_all(CAPTURE_DIR).expect("the capture directory should be creatable");
        let capture = "1790000000000.jpg";
        std::fs::write(Path::new(CAPTURE_DIR).join(capture), b"capture-bytes")
            .expect("the capture should write");
        let mock = MockS3::start().await;
        app_settings::Model::save_backup_settings(&ctx.db, &settings_for(&mock))
            .await
            .expect("the settings should save");
        let login = request
            .post("/login")
            .form(&[("email", EMAIL), ("password", PASSWORD)])
            .await;
        assert_eq!(login.status_code(), 303);

        let queued = request.post("/backups/run").await;
        assert_eq!(queued.status_code(), 303);
        assert_eq!(queued.header("location"), "/backups?queued=1");

        let row = Model::queued(&ctx.db, jobs::BACKUP.name())
            .await
            .expect("the read runs")
            .expect("a queued row exists");
        assert_eq!(row.status, job_runs::QUEUED);
        assert_eq!(row.detail.as_deref(), Some("manual"));

        let duplicate = request.post("/backups/run").await;
        assert_eq!(duplicate.status_code(), 422);
        assert!(
            duplicate
                .text()
                .contains("A backup is already queued or running."),
            "expected the duplicate-run message"
        );

        let page = request.get("/backups?queued=1").await.text();
        assert!(
            page.contains(
                "Backup queued. It will start on the next scheduler tick (within a minute)."
            ),
            "expected the queued banner, got: {page}"
        );

        // Mark the capture job's current slot done so this dispatch only runs the queued backup.
        let now = Local::now();
        if let Some(slot) = jobs::CAPTURE
            .latest_slot(&ctx, now)
            .await
            .expect("capture slot reads")
        {
            if let Some(claimed) = Model::claim(&ctx.db, jobs::CAPTURE.name(), slot, Utc::now())
                .await
                .expect("capture slot claim runs")
            {
                Model::finish(
                    &ctx.db,
                    claimed.id,
                    Status::Succeeded,
                    Some("ok"),
                    Utc::now(),
                )
                .await
                .expect("capture run closes");
            }
        }

        dispatch(&ctx, &jobs::configured(), now)
            .await
            .expect("dispatch runs");

        let finished = job_runs::Entity::find_by_id(row.id)
            .one(&ctx.db)
            .await
            .expect("the row reads")
            .expect("the queued row still exists");
        assert_eq!(finished.status, Status::Succeeded.as_str());
        assert_eq!(
            finished.detail.as_deref(),
            Some("1 uploaded, 0 already backed up")
        );
        assert_eq!(mock.puts(), vec![format!("captures/{capture}")]);

        // A fresh running row blocks another manual request too.
        let running_slot = Utc::now() + Duration::minutes(5);
        Model::claim(&ctx.db, jobs::BACKUP.name(), running_slot, Utc::now())
            .await
            .expect("the claim runs")
            .expect("the slot is free");
        let blocked = request.post("/backups/run").await;
        assert_eq!(blocked.status_code(), 422);
        assert!(
            blocked
                .text()
                .contains("A backup is already queued or running."),
            "expected the running-run message"
        );
    })
    .await;
}

#[tokio::test]
#[serial]
async fn disabling_backups_cancels_a_queued_request() {
    request_with_config::<App, _, _>(session(), |request, ctx| async move {
        create_user(&ctx).await;
        let mock = MockS3::start().await;
        app_settings::Model::save_backup_settings(&ctx.db, &settings_for(&mock))
            .await
            .expect("the settings should save");
        let login = request
            .post("/login")
            .form(&[("email", EMAIL), ("password", PASSWORD)])
            .await;
        assert_eq!(login.status_code(), 303);

        let queued = request.post("/backups/run").await;
        assert_eq!(queued.status_code(), 303);
        assert!(Model::queued(&ctx.db, jobs::BACKUP.name())
            .await
            .expect("the read runs")
            .is_some());

        let disabled = request
            .post("/configuration/backups")
            .form(&[
                ("kind", "hourly"),
                ("endpoint", mock.endpoint()),
                ("bucket", mock.bucket()),
                ("access_key", "ak"),
                ("secret_key", ""),
            ])
            .await;
        assert_eq!(disabled.status_code(), 303);

        assert!(
            Model::queued(&ctx.db, jobs::BACKUP.name())
                .await
                .expect("the read runs")
                .is_none(),
            "disabling backups must cancel a queued request"
        );
        let stored = app_settings::Model::backup_settings(&ctx.db)
            .await
            .expect("the settings read");
        assert!(!stored.enabled);
        assert_eq!(stored.secret_key, "sk");
    })
    .await;
}
