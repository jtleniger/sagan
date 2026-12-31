//! The backup job against the real filesystem and the in-process S3 mock.

use std::path::Path;

use loco_rs::testing::prelude::*;
use sagan::{
    app::App,
    backups::BackupSettings,
    captures::CaptureInterval,
    jobs::{self, PeriodicJob},
    models::app_settings,
};
use serial_test::serial;

use crate::support::s3::MockS3;

/// Where `config/test.yaml` points `settings.capture.dir`.
const CAPTURE_DIR: &str = "target/test-captures";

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

fn write_capture(name: &str, bytes: &[u8]) {
    std::fs::create_dir_all(CAPTURE_DIR).expect("the capture directory should be creatable");
    std::fs::write(Path::new(CAPTURE_DIR).join(name), bytes).expect("the capture should write");
}

#[tokio::test]
#[serial]
async fn upload_is_append_only_and_skips_existing_keys() {
    let boot = boot_test::<App>().await.expect("the app should boot");
    let ctx = &boot.app_context;
    let _ = std::fs::remove_dir_all(CAPTURE_DIR);

    let first = "1790000000000.jpg";
    let second = "1790000060000.jpg";
    write_capture(first, b"first-bytes");
    write_capture(second, b"second-bytes");
    write_capture("notes.txt", b"foreign");

    let mock = MockS3::start().await;
    mock.seed_with_bytes(
        &format!("captures/{first}"),
        b"remote-first",
        "2026-09-27T12:00:00Z",
    );
    app_settings::Model::save_backup_settings(&ctx.db, &settings_for(&mock))
        .await
        .expect("the settings should save");

    let detail = jobs::BACKUP.run(ctx).await.expect("the backup should run");
    assert_eq!(detail, "1 uploaded, 1 already backed up");
    assert_eq!(mock.puts(), vec![format!("captures/{second}")]);
    assert_eq!(mock.deletes(), 0);
    assert_eq!(
        mock.object(&format!("captures/{first}")).as_deref(),
        Some(&b"remote-first"[..]),
        "an existing key must never be overwritten"
    );
    assert_eq!(
        mock.object(&format!("captures/{second}")).as_deref(),
        Some(&b"second-bytes"[..]),
        "the missing capture is uploaded with its bytes"
    );

    let detail = jobs::BACKUP
        .run(ctx)
        .await
        .expect("the second backup should run");
    assert_eq!(detail, "0 uploaded, 2 already backed up");
    assert_eq!(mock.puts().len(), 1, "existing keys are never re-PUT");
    assert_eq!(mock.deletes(), 0);
}

#[tokio::test]
#[serial]
async fn backup_refuses_disabled_and_incomplete_settings() {
    let boot = boot_test::<App>().await.expect("the app should boot");
    let ctx = &boot.app_context;

    let disabled = jobs::BACKUP
        .run(ctx)
        .await
        .expect_err("disabled backups do not run");
    assert_eq!(disabled.to_string(), "backup is disabled");

    app_settings::Model::save_backup_settings(
        &ctx.db,
        &BackupSettings {
            enabled: true,
            ..BackupSettings::default()
        },
    )
    .await
    .expect("the settings should save");

    let incomplete = jobs::BACKUP
        .run(ctx)
        .await
        .expect_err("incomplete backups do not run");
    assert_eq!(incomplete.to_string(), "backup settings are incomplete");
}
