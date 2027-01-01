//! The subsystems with no hardware behind them: what a laptop, CI, and `driver: mock` on a Pi
//! run.
//!
//! Compiled for every host — not a test-only double: on a machine without the peripherals this is
//! the running implementation, so the app boots and pages render.

use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

use async_trait::async_trait;

use super::{
    Camera, CaptureKind, EnvironmentSensor, Fan, HardwareError, Readings, TemperatureSensor,
};

/// A [`Fan`] with no wire behind it: it remembers the on/off state it was last given, and starts
/// stopped.
pub struct MockFan {
    /// The commanded state. An atomic, not a `Mutex`: `set_on(&self)` needs no lock and the
    /// trait object stays `Sync`.
    on: AtomicBool,
}

impl MockFan {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            on: AtomicBool::new(false),
        }
    }
}

impl Default for MockFan {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Fan for MockFan {
    async fn set_on(&self, on: bool) -> Result<(), HardwareError> {
        self.on.store(on, Ordering::Relaxed);
        Ok(())
    }

    async fn is_on(&self) -> Result<bool, HardwareError> {
        Ok(self.on.load(Ordering::Relaxed))
    }
}

/// An [`EnvironmentSensor`] with no chip behind it.
///
/// It reports a plausible indoor reading that drifts on a slow sine of the time since the process
/// started, so successive samples differ and a chart drawn from them has a shape.
pub struct MockEnvironmentSensor {
    started: Instant,
}

impl MockEnvironmentSensor {
    #[must_use]
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl Default for MockEnvironmentSensor {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl EnvironmentSensor for MockEnvironmentSensor {
    async fn readings(&self) -> Result<Readings, HardwareError> {
        let (celsius, humidity_percent, pressure_hpa) =
            simulated(self.started.elapsed().as_secs_f32());
        Ok(Readings {
            celsius,
            humidity_percent,
            pressure_hpa,
            taken_at_ms: chrono::Utc::now().timestamp_millis(),
        })
    }
}

/// A [`TemperatureSensor`] with no `SoC` behind it.
///
/// It reports a plausible `SoC` temperature that swings across the default 50/45 °C hysteresis band
/// on a slow sine of the time since the process started, so the dev server and System page show
/// the fan controller changing state rather than a constant.
pub struct MockSoCTemperature {
    started: Instant,
}

impl MockSoCTemperature {
    #[must_use]
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl Default for MockSoCTemperature {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl TemperatureSensor for MockSoCTemperature {
    async fn celsius(&self) -> Result<f32, HardwareError> {
        Ok(simulated_soc_celsius(self.started.elapsed().as_secs_f32()))
    }
}

/// The simulated `SoC` temperature at `elapsed_s` seconds after the process started:
/// 41.5..=53.5 °C, with a period of roughly 126 s. Pure, so its range is unit-tested without a
/// clock; `simulated_soc_celsius(0.0)` is exactly `47.5`.
fn simulated_soc_celsius(elapsed_s: f32) -> f32 {
    6.0f32.mul_add((elapsed_s / 20.0).sin(), 47.5)
}

/// The simulated `(celsius, humidity_percent, pressure_hpa)` at `elapsed_s` seconds after the
/// process started: 20.0..=24.0 °C, 35.0..=55.0 %, 1008.0..=1018.0 hPa. Pure, so its shape is
/// unit-tested without a clock; `simulated(0.0)` is exactly `(22.0, 45.0, 1013.0)`.
fn simulated(elapsed_s: f32) -> (f32, f32, f32) {
    (
        2.0f32.mul_add((elapsed_s / 600.0).sin(), 22.0),
        10.0f32.mul_add((elapsed_s / 900.0).sin(), 45.0),
        5.0f32.mul_add((elapsed_s / 1800.0).sin(), 1013.0),
    )
}

/// The frame every mock capture writes: a 64x48 JPEG (350 bytes), embedded so a host with no
/// camera still exercises the capture path. Regenerate with
/// `magick -size 64x48 gradient:'#334155'-'#94a3b8' -quality 60 jpeg:-` (see the plan's Appendix B
/// for the bytes and their SHA-256).
const FRAME_JPEG: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00, 0x00, 0x01,
    0x00, 0x01, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x0D, 0x09, 0x0A, 0x0B, 0x0A, 0x08, 0x0D,
    0x0B, 0x0A, 0x0B, 0x0E, 0x0E, 0x0D, 0x0F, 0x13, 0x20, 0x15, 0x13, 0x12, 0x12, 0x13, 0x27, 0x1C,
    0x1E, 0x17, 0x20, 0x2E, 0x29, 0x31, 0x30, 0x2E, 0x29, 0x2D, 0x2C, 0x33, 0x3A, 0x4A, 0x3E, 0x33,
    0x36, 0x46, 0x37, 0x2C, 0x2D, 0x40, 0x57, 0x41, 0x46, 0x4C, 0x4E, 0x52, 0x53, 0x52, 0x32, 0x3E,
    0x5A, 0x61, 0x5A, 0x50, 0x60, 0x4A, 0x51, 0x52, 0x4F, 0xFF, 0xDB, 0x00, 0x43, 0x01, 0x0E, 0x0E,
    0x0E, 0x13, 0x11, 0x13, 0x26, 0x15, 0x15, 0x26, 0x4F, 0x35, 0x2D, 0x35, 0x4F, 0x4F, 0x4F, 0x4F,
    0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F,
    0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F,
    0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0x4F, 0xFF, 0xC0,
    0x00, 0x11, 0x08, 0x00, 0x30, 0x00, 0x40, 0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11,
    0x01, 0xFF, 0xC4, 0x00, 0x16, 0x00, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x06, 0xFF, 0xC4, 0x00, 0x15, 0x10, 0x01, 0x01,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x13,
    0xFF, 0xC4, 0x00, 0x15, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0xFF, 0xC4, 0x00, 0x14, 0x11, 0x01, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xDA, 0x00,
    0x0C, 0x03, 0x01, 0x00, 0x02, 0x11, 0x03, 0x11, 0x00, 0x3F, 0x00, 0xCD, 0xCC, 0x9A, 0xB9, 0x93,
    0x5D, 0x24, 0x93, 0x26, 0xAE, 0x64, 0xC1, 0x24, 0xC9, 0xAB, 0x99, 0x30, 0x49, 0x32, 0x6A, 0xE6,
    0x4C, 0x15, 0x4C, 0x9A, 0xA9, 0x93, 0x04, 0xB3, 0x26, 0xAA, 0x64, 0xC1, 0x2C, 0xC9, 0xAA, 0x99,
    0x30, 0x4B, 0x32, 0x6A, 0xA6, 0x4C, 0x15, 0xCC, 0x9A, 0xA9, 0x93, 0x04, 0xB3, 0x26, 0xAA, 0x64,
    0xC1, 0x2C, 0xC9, 0xAA, 0x99, 0x30, 0x4B, 0x32, 0x6A, 0xA6, 0x4C, 0x1F, 0xFF, 0xD9,
];

/// A [`Camera`] with no ribbon behind it.
///
/// It writes the same JPEG frame on every call — with whatever name the caller chose — so the
/// capture path, the dashboard, and the `hardware_check` task run on a laptop, in CI, or on a Pi
/// whose camera is being serviced. A host that *has* a camera which cannot be used is the Pi
/// driver's `HardwareError::Unavailable` / `HardwareError::Io`, not this type.
pub struct MockCamera;

#[async_trait]
impl Camera for MockCamera {
    async fn capture(
        &self,
        dir: &Path,
        filename: &str,
        _kind: CaptureKind,
    ) -> Result<(), HardwareError> {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join(filename), FRAME_JPEG)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fan_starts_off_and_remembers_the_state_it_was_given() {
        let fan = MockFan::new();
        assert!(!fan.is_on().await.expect("a mock fan always reads"));

        fan.set_on(true).await.expect("the mock fan switches on");
        assert!(fan.is_on().await.expect("a mock fan always reads"));

        fan.set_on(false).await.expect("the mock fan switches off");
        assert!(!fan.is_on().await.expect("a mock fan always reads"));
    }

    #[test]
    fn simulated_soc_temperature_swings_across_the_default_band() {
        assert!((simulated_soc_celsius(0.0) - 47.5).abs() < f32::EPSILON);

        for step in 0..=720u16 {
            let celsius = simulated_soc_celsius(f32::from(step));
            assert!((41.5..=53.5).contains(&celsius), "celsius {celsius}");
        }
    }

    #[tokio::test]
    async fn soc_temperature_reads_in_the_simulated_range() {
        let celsius = MockSoCTemperature::new()
            .celsius()
            .await
            .expect("the mock SoC always reads");
        assert!((41.5..=53.5).contains(&celsius), "celsius {celsius}");
    }

    #[test]
    fn simulated_readings_stay_plausible() {
        assert_eq!(simulated(0.0), (22.0, 45.0, 1013.0));

        // An hour of samples, five seconds apart: the sine terms must stay inside the ranges
        // documented on `simulated`.
        for step in 0..=720u16 {
            let (celsius, humidity, pressure) = simulated(f32::from(step) * 5.0);
            assert!((20.0..=24.0).contains(&celsius), "celsius {celsius}");
            assert!((35.0..=55.0).contains(&humidity), "humidity {humidity}");
            assert!((1008.0..=1018.0).contains(&pressure), "pressure {pressure}");
        }
    }

    #[tokio::test]
    async fn readings_carry_a_server_timestamp() {
        let reading = MockEnvironmentSensor::new()
            .readings()
            .await
            .expect("the mock sensor always reads");

        let now_ms = chrono::Utc::now().timestamp_millis();
        assert!(
            (reading.taken_at_ms - now_ms).abs() < 1_000,
            "taken_at_ms {} is not within a second of {now_ms}",
            reading.taken_at_ms
        );
    }

    /// A directory under the system temp dir that no other test shares. The mock camera writes
    /// real files, so each test gets its own.
    fn scratch(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is past the epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("sagan-{tag}-{}-{nanos}", std::process::id()))
    }

    #[tokio::test]
    async fn camera_writes_a_jpeg_frame_to_the_named_file() {
        let dir = scratch("mock-camera");
        MockCamera
            .capture(&dir, "frame.jpg", CaptureKind::Still)
            .await
            .expect("the mock camera always writes");

        let bytes = std::fs::read(dir.join("frame.jpg")).expect("the frame is on disk");
        assert_eq!(bytes.len(), 350);
        assert!(bytes.starts_with(&[0xFF, 0xD8]), "a JPEG starts with SOI");
        assert!(bytes.ends_with(&[0xFF, 0xD9]), "and ends with EOI");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
