//! `cargo loco task hardware_check` — probe the Pi subsystems without a browser.
//!
//! One `SoC` temperature reading, one BME280 reading, a fan toggled on and read back, and one
//! camera frame written to a directory the operator can look in.

use std::path::PathBuf;

use loco_rs::prelude::*;

use crate::{
    camera_lock::CameraLock,
    hardware::{CaptureKind, Hardware, HardwareError},
};

pub struct HardwareCheck;

#[async_trait]
impl Task for HardwareCheck {
    fn task(&self) -> TaskInfo {
        TaskInfo {
            name: "hardware_check".to_string(),
            detail: "Probe the Pi subsystems: SoC and BME280 readings, the fan switched on and \
                     read back, one camera frame. Usage: cargo loco task hardware_check dir:target"
                .to_string(),
        }
    }

    async fn run(&self, ctx: &AppContext, vars: &task::Vars) -> Result<()> {
        let hardware = Hardware::of(ctx)?;
        // `Unavailable` is a fact about this host, not a failure: the mock camera frames, so a
        // laptop writes a file too; `Unavailable` is the Pi driver's answer when no camera is
        // attached, and the probe still exits 0. Anything else means hardware that should have
        // answered did not, and the task fails with the reasons.
        let mut failures: Vec<String> = Vec::new();

        match hardware.temperature.celsius().await {
            Ok(celsius) => tracing::info!(celsius, "SoC temperature"),
            Err(HardwareError::Unavailable) => {
                tracing::warn!("no SoC temperature sensor on this host");
            }
            Err(err) => failures.push(format!("temperature: {err}")),
        }

        match hardware.environment.readings().await {
            Ok(reading) => tracing::info!(
                celsius = reading.celsius,
                humidity_percent = reading.humidity_percent,
                pressure_hpa = reading.pressure_hpa,
                "bme280 reading"
            ),
            Err(HardwareError::Unavailable) => {
                tracing::warn!("no environment sensor on this host");
            }
            Err(err) => failures.push(format!("sensor: {err}")),
        }

        match hardware.fan.is_on().await {
            Ok(previous) => {
                match hardware.fan.set_on(true).await {
                    Ok(()) => match hardware.fan.is_on().await {
                        Ok(true) => tracing::info!("fan switched on and read back"),
                        Ok(false) => {
                            failures.push("fan: set on but read back off".to_string());
                        }
                        Err(err) => failures.push(format!("fan: {err}")),
                    },
                    Err(err) => failures.push(format!("fan: {err}")),
                }
                if let Err(err) = hardware.fan.set_on(previous).await {
                    failures.push(format!("fan restore: {err}"));
                }
            }
            Err(err) => failures.push(format!("fan: {err}")),
        }

        let dir = PathBuf::from(vars.cli_arg("dir").unwrap_or("target"));
        let filename = format!(
            "hardware-check-{}.jpg",
            chrono::Utc::now().timestamp_millis()
        );
        // The camera is one resource: the live view's on-demand capture takes the same lock
        // (`crate::camera_lock`), so the probe frames only when the camera is free.
        let _lock = CameraLock::acquire().await?;
        // The driver writes the file itself, the way the Pi camera tools do; the probe only names
        // a path the operator can open. Use the bounded live mode so a probe in a dark scene
        // does not hold the camera for a minute-long still exposure.
        match hardware
            .camera
            .capture(&dir, &filename, CaptureKind::Live)
            .await
        {
            Ok(()) => {
                tracing::info!(path = %dir.join(&filename).display(), "capture written");
            }
            Err(HardwareError::Unavailable) => {
                tracing::warn!("no camera on this host");
            }
            Err(err) => failures.push(format!("camera: {err}")),
        }

        if failures.is_empty() {
            Ok(())
        } else {
            Err(Error::string(&format!(
                "hardware probe failed: {}",
                failures.join("; ")
            )))
        }
    }
}
