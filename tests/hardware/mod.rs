//! The hardware bundle `Hooks::after_context` registers: `config/test.yaml` forces
//! `settings.hardware.driver: mock`, so every subsystem is the mock on every host.

use loco_rs::testing::prelude::*;
use sagan::{
    app::App,
    hardware::{CaptureKind, Hardware},
};
use serial_test::serial;

#[tokio::test]
#[serial]
async fn boot_registers_a_bundle_the_pages_can_drive() {
    let boot = boot_test::<App>().await.expect("the app should boot");
    let hardware = Hardware::of(&boot.app_context).expect("after_context must register the bundle");

    assert_eq!(hardware.source(), "mock");

    // The mock fan is on/off only: it round-trips the switch state.
    hardware
        .fan
        .set_on(true)
        .await
        .expect("the mock fan switches on");
    assert!(hardware.fan.is_on().await.expect("read back"));
    hardware
        .fan
        .set_on(false)
        .await
        .expect("the mock fan switches off");
    assert!(!hardware.fan.is_on().await.expect("read back"));

    let celsius = hardware
        .temperature
        .celsius()
        .await
        .expect("the mock SoC temperature always reads");
    assert!((41.5..=53.5).contains(&celsius), "celsius {celsius}");

    let reading = hardware
        .environment
        .readings()
        .await
        .expect("the mock sensor always reads");
    assert!((20.0..=24.0).contains(&reading.celsius));
    assert!((35.0..=55.0).contains(&reading.humidity_percent));
    assert!((1008.0..=1018.0).contains(&reading.pressure_hpa));

    // No ribbon on this host, and the mock still writes: the capture path runs here.
    let dir = std::env::temp_dir().join(format!("sagan-hardware-test-{}", std::process::id()));
    hardware
        .camera
        .capture(&dir, "frame.jpg", CaptureKind::Still)
        .await
        .expect("the mock camera writes");
    let bytes = std::fs::read(dir.join("frame.jpg")).expect("the frame is on disk");
    assert_eq!(bytes.len(), 350);
    assert!(bytes.starts_with(&[0xFF, 0xD8]));
    let _ = std::fs::remove_dir_all(&dir);
}
