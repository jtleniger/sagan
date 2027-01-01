//! The Raspberry Pi subsystems — an on/off case fan, the `SoC` temperature, an I2C BME280, the
//! camera — behind traits the rest of the app holds without a Pi under it.
//!
//! Every host the app runs on gets a [`Hardware`] bundle: on a Pi build the real camera and fan
//! drivers plus the sysfs `SoC` temperature reader, and the mock for the BME280 whose Pi driver has
//! not landed yet; everywhere else the mock in [`mock`]. `Hooks::after_context` builds it once and
//! puts it in `shared_store`; [`Hardware::of`] is the only reader.
//!
//! The fan controller itself lives in [`crate::fan`]. [`Hardware::tick_fan`] reads one
//! temperature, asks the hysteresis law for the next state, drives the fan when it changes, and
//! records the snapshot the System page shows.

use std::{
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use loco_rs::{app::AppContext, config::Config, Error, Result};
use serde::Deserialize;

use crate::fan::{FanControlStatus, Hysteresis};

pub mod mock;
pub mod pi;
pub mod pi_fan;
pub mod pi_temp;

/// Whether this build includes the Raspberry Pi drivers.
///
/// The deploy targets are Linux on aarch64 (64-bit Pi OS) and arm (32-bit Pi OS).
const PI_DRIVERS: bool = cfg!(all(
    target_os = "linux",
    any(target_arch = "aarch64", target_arch = "arm")
));

/// A hardware call that did not do what the caller asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HardwareError {
    /// This host has no such hardware (a `driver: pi` build started on a machine with no Pi
    /// peripheral behind the syscall).
    Unavailable,
    /// The OS or the device refused the call; the string is the underlying message.
    Io(String),
}

impl std::fmt::Display for HardwareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => write!(f, "hardware is not available on this host"),
            Self::Io(message) => write!(f, "hardware I/O failed: {message}"),
        }
    }
}

impl std::error::Error for HardwareError {}

impl From<std::io::Error> for HardwareError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

/// One ambient reading, in the units the field names carry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Readings {
    /// Air temperature, °C.
    pub celsius: f32,
    /// Relative humidity, 0.0..=100.0 %.
    pub humidity_percent: f32,
    /// Barometric pressure, hPa — the BME280's compensated output unit.
    pub pressure_hpa: f32,
    /// Unix milliseconds from the server clock.
    pub taken_at_ms: i64,
}

/// A binary fan output with no PWM and no tachometer.
#[async_trait]
pub trait Fan: Send + Sync {
    /// Turn the fan on (`true`, GPIO high) or off (`false`, GPIO low).
    ///
    /// The Pi fan is switched by a low-side transistor on GPIO17, so high enables it.
    ///
    /// # Errors
    /// [`HardwareError::Io`] when the GPIO line cannot be requested or written;
    /// [`HardwareError::Unavailable`] when no GPIO device is present.
    async fn set_on(&self, on: bool) -> Result<(), HardwareError>;

    /// The state last commanded or read from the pin. There is no tachometer to measure RPM.
    ///
    /// # Errors
    /// [`HardwareError::Io`] when the GPIO line cannot be requested or read;
    /// [`HardwareError::Unavailable`] when no GPIO device is present.
    async fn is_on(&self) -> Result<bool, HardwareError>;
}

/// The input the fan controller regulates: the Pi's `SoC` temperature.
#[async_trait]
pub trait TemperatureSensor: Send + Sync {
    /// The current `SoC` temperature, °C.
    ///
    /// # Errors
    /// [`HardwareError::Unavailable`] when no readable `SoC` sensor exists;
    /// [`HardwareError::Io`] when a sensor exists but cannot be read.
    async fn celsius(&self) -> Result<f32, HardwareError>;
}

#[async_trait]
pub trait EnvironmentSensor: Send + Sync {
    /// # Errors
    /// [`HardwareError::Unavailable`] when no chip answers on the configured I2C bus;
    /// [`HardwareError::Io`] when the chip answers but the transfer fails.
    async fn readings(&self) -> Result<Readings, HardwareError>;
}

/// How a caller will use a capture, so a driver can trade exposure time against latency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureKind {
    /// A periodic or still capture: may use the full multi-second low-light exposure.
    Still,
    /// The live view: bounded latency, with the driver capping long exposures.
    Live,
}

#[async_trait]
pub trait Camera: Send + Sync {
    /// Take one still and write it to `dir`/`filename`, creating `dir` if it is missing.
    ///
    /// The Pi's camera tools are command-line programs whose only output is a file on disk, so
    /// the image is never handed back in memory: the caller names the destination, and the
    /// driver's success is the file's existence. `kind` selects between the full still-exposure
    /// tuning ([`CaptureKind::Still`]) and the bounded live-view tuning ([`CaptureKind::Live`]).
    ///
    /// # Errors
    /// [`HardwareError::Unavailable`] when no camera is attached; [`HardwareError::Io`] when the
    /// capture command runs and fails, or the destination cannot be written.
    async fn capture(
        &self,
        dir: &Path,
        filename: &str,
        kind: CaptureKind,
    ) -> Result<(), HardwareError>;
}

/// The `settings.hardware` block, deserialized once at boot.
///
/// Every field defaults, so an absent `settings:` block (or an absent `hardware:` key) boots as
/// `driver: auto` and the default hysteresis band rather than failing.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct HardwareConfig {
    /// Which implementation to build.
    pub driver: Driver,
    /// Fan pin and control-law settings.
    pub fan: FanConfig,
}

/// The fan wiring and hysteresis settings under `settings.hardware.fan`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct FanConfig {
    /// BCM GPIO number wired to the low-side transistor; high turns the fan on.
    pub gpio_pin: u8,
    /// Turn the fan on at or above this temperature, °C.
    pub turn_on_celsius: f32,
    /// Turn the fan off at or below this temperature, °C.
    pub turn_off_celsius: f32,
    /// How often the server process re-evaluates the temperature, in seconds.
    pub poll_seconds: u64,
}

impl Default for FanConfig {
    fn default() -> Self {
        Self {
            gpio_pin: 17,
            turn_on_celsius: crate::fan::DEFAULT_TURN_ON_CELSIUS,
            turn_off_celsius: crate::fan::DEFAULT_TURN_OFF_CELSIUS,
            poll_seconds: 5,
        }
    }
}

impl FanConfig {
    fn thresholds(&self) -> Result<Hysteresis> {
        Hysteresis::new(self.turn_on_celsius, self.turn_off_celsius)
            .map_err(|message| Error::string(&format!("settings.hardware.fan: {message}")))
    }

    fn poll_interval(&self) -> Result<Duration> {
        if self.poll_seconds == 0 {
            return Err(Error::string(
                "settings.hardware.fan.poll_seconds must be at least 1",
            ));
        }
        Ok(Duration::from_secs(self.poll_seconds))
    }
}

/// The implementations a build can be asked for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Driver {
    /// The Pi drivers when this build has them, the mock everywhere else. The default.
    #[default]
    Auto,
    /// The mock, on any host — including a Pi whose hardware is being serviced.
    Mock,
    /// The Pi drivers, or a boot error in a build that has none.
    Pi,
}

impl HardwareConfig {
    /// # Errors
    /// When the `settings:` block exists but does not match this schema (for example an unknown
    /// `driver` value) — a typo must fail the boot, not silently fall back to `auto`.
    pub fn from_context(config: &Config) -> Result<Self> {
        config.settings()
    }
}

/// The subsystems, built once per process by `Hooks::after_context`.
pub struct Hardware {
    pub fan: Arc<dyn Fan>,
    pub temperature: Arc<dyn TemperatureSensor>,
    pub environment: Arc<dyn EnvironmentSensor>,
    pub camera: Arc<dyn Camera>,
    thresholds: Hysteresis,
    poll_interval: Duration,
    source: &'static str,
    fan_status: Mutex<Option<FanControlStatus>>,
}

impl Hardware {
    fn bundle(
        fan: Arc<dyn Fan>,
        temperature: Arc<dyn TemperatureSensor>,
        environment: Arc<dyn EnvironmentSensor>,
        camera: Arc<dyn Camera>,
        thresholds: Hysteresis,
        poll_interval: Duration,
        source: &'static str,
    ) -> Self {
        Self {
            fan,
            temperature,
            environment,
            camera,
            thresholds,
            poll_interval,
            source,
            fan_status: Mutex::new(None),
        }
    }

    /// The mock bundle: the four subsystems with nothing behind them.
    #[must_use]
    pub fn mock() -> Self {
        let config = FanConfig::default();
        Self::bundle(
            Arc::new(mock::MockFan::new()),
            Arc::new(mock::MockSoCTemperature::new()),
            Arc::new(mock::MockEnvironmentSensor::new()),
            Arc::new(mock::MockCamera),
            Hysteresis::default(),
            Duration::from_secs(config.poll_seconds),
            "mock",
        )
    }

    fn mock_with(config: &FanConfig) -> Result<Self> {
        Ok(Self::bundle(
            Arc::new(mock::MockFan::new()),
            Arc::new(mock::MockSoCTemperature::new()),
            Arc::new(mock::MockEnvironmentSensor::new()),
            Arc::new(mock::MockCamera),
            config.thresholds()?,
            config.poll_interval()?,
            "mock",
        ))
    }

    /// The Pi bundle: the real camera, GPIO fan, and `SoC` temperature drivers, with the BME280
    /// still on the mock until its driver lands.
    fn pi(config: &FanConfig) -> Result<Self> {
        Ok(Self::bundle(
            Arc::new(pi_fan::PiFan::new(config.gpio_pin)),
            Arc::new(pi_temp::PiSoCTemperature::new()),
            Arc::new(mock::MockEnvironmentSensor::new()),
            Arc::new(pi::PiCamera::new()),
            config.thresholds()?,
            config.poll_interval()?,
            "pi",
        ))
    }

    /// Builds the bundle named by [`HardwareConfig::driver`].
    ///
    /// # Errors
    /// A boot error when `driver: pi` names drivers this build does not contain, or when the
    /// fan's temperature band or poll interval is invalid.
    pub fn from_config(config: &HardwareConfig) -> Result<Self> {
        let use_pi = match config.driver {
            Driver::Mock => false,
            Driver::Auto => PI_DRIVERS,
            Driver::Pi if PI_DRIVERS => true,
            Driver::Pi => {
                return Err(Error::string(
                    "hardware.driver: pi requires a build with the Raspberry Pi drivers \
                     (target_os = linux, target_arch = aarch64 or arm); use `auto` or `mock`",
                ));
            }
        };
        if use_pi {
            tracing::info!(driver = "pi", "hardware");
            Self::pi(&config.fan)
        } else {
            tracing::info!(driver = "mock", "hardware");
            Self::mock_with(&config.fan)
        }
    }

    /// The bundle `Hooks::after_context` registered — the same accessor shape as
    /// `crate::controllers::monitor`.
    ///
    /// # Errors
    /// [`Error::InternalServerError`] when the app did not boot through `Hooks::after_context`
    /// (every boot path, including `cargo loco task`, does).
    pub fn of(ctx: &AppContext) -> Result<Arc<Self>> {
        ctx.shared_store
            .get::<Arc<Self>>()
            .ok_or(Error::InternalServerError)
    }

    /// Which implementation built this bundle: `"pi"` or `"mock"`.
    #[must_use]
    pub const fn source(&self) -> &'static str {
        self.source
    }

    /// How often the server process re-evaluates the fan temperature.
    #[must_use]
    pub const fn fan_poll_interval(&self) -> Duration {
        self.poll_interval
    }

    /// The most recent fan evaluation, or `None` before the first successful tick.
    #[must_use]
    pub fn fan_status(&self) -> Option<FanControlStatus> {
        *self
            .fan_status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads one `SoC` temperature, evaluates the hysteresis law against the fan's current state,
    /// drives the fan when that state changes, and records the snapshot for the System page.
    ///
    /// # Errors
    /// The sensor or fan error, leaving the previous snapshot in place.
    pub async fn tick_fan(&self) -> Result<FanControlStatus, HardwareError> {
        let temperature_celsius = self.temperature.celsius().await?;
        let current_on = self.fan.is_on().await?;
        let evaluation = self.thresholds.evaluate(current_on, temperature_celsius);

        if evaluation.changed {
            self.fan.set_on(evaluation.fan_on).await?;
        }

        let status = FanControlStatus {
            temperature_celsius,
            fan_on: evaluation.fan_on,
            phase: evaluation.phase,
            decision: evaluation.decision,
            thresholds: self.thresholds,
        };
        *self
            .fan_status
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(status);
        Ok(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    async fn auto_and_mock_build_driving_bundles() {
        for driver in [Driver::Auto, Driver::Mock] {
            let config = HardwareConfig {
                driver,
                ..HardwareConfig::default()
            };
            let hardware = Hardware::from_config(&config).expect("both drivers build here");
            assert_eq!(hardware.source(), "mock");

            hardware
                .fan
                .set_on(true)
                .await
                .expect("the mock fan switches");
            assert!(hardware.fan.is_on().await.expect("read back"));
            hardware
                .fan
                .set_on(false)
                .await
                .expect("the mock fan switches");
            assert!(!hardware.fan.is_on().await.expect("read back"));

            let celsius = hardware
                .temperature
                .celsius()
                .await
                .expect("the mock temperature reads");
            assert!((41.5..=53.5).contains(&celsius), "temperature {celsius}");
            hardware
                .environment
                .readings()
                .await
                .expect("the mock sensor always reads");

            if driver == Driver::Mock || !PI_DRIVERS {
                let dir = scratch("bundle-camera");
                hardware
                    .camera
                    .capture(&dir, "frame.jpg", CaptureKind::Still)
                    .await
                    .expect("the mock camera always writes");
                let bytes = std::fs::read(dir.join("frame.jpg")).expect("the frame is on disk");
                assert!(bytes.starts_with(&[0xFF, 0xD8]));
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }

    #[tokio::test]
    async fn tick_fan_drives_the_mock_fan_and_records_status() {
        let config = HardwareConfig {
            driver: Driver::Mock,
            fan: FanConfig {
                // Any temperature is at or above this band, so the mock turns on deterministically.
                turn_on_celsius: 0.0,
                turn_off_celsius: -1.0,
                ..FanConfig::default()
            },
        };
        let hardware = Hardware::from_config(&config).expect("the mock bundle builds");

        let status = hardware.tick_fan().await.expect("the mock tick succeeds");

        assert!(status.fan_on);
        assert!(hardware.fan.is_on().await.expect("read back"));
        assert_eq!(hardware.fan_status(), Some(status));
        assert_eq!(status.thresholds.turn_on_celsius, 0.0);
        assert_eq!(hardware.fan_poll_interval(), Duration::from_secs(5));
    }

    #[test]
    fn invalid_fan_thresholds_fail_boot() {
        let config = HardwareConfig {
            driver: Driver::Mock,
            fan: FanConfig {
                turn_on_celsius: 45.0,
                turn_off_celsius: 50.0,
                ..FanConfig::default()
            },
        };
        assert!(Hardware::from_config(&config).is_err());
    }

    #[test]
    fn pi_driver_boots_only_in_a_build_that_has_it() {
        let config = HardwareConfig {
            driver: Driver::Pi,
            ..HardwareConfig::default()
        };
        assert_eq!(Hardware::from_config(&config).is_ok(), PI_DRIVERS);
    }

    #[test]
    fn an_unknown_driver_is_rejected() {
        assert!(
            serde_json::from_value::<HardwareConfig>(serde_json::json!({"driver": "gpio"}))
                .is_err()
        );
    }
}
