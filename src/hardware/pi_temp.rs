//! The Raspberry Pi `SoC` temperature driver.
//!
//! Newer Pi kernels expose the `SoC` sensor as a hwmon device named `cpu_thermal` with a
//! `temp1_input` file; older ones expose it under `/sys/class/thermal` as `cpu-thermal` or
//! `cpu_thermal`. Both report millidegrees Celsius, so this driver checks hwmon first, then the
//! thermal zones, and finally accepts any readable thermal zone. A host with no readable sensor
//! reports [`HardwareError::Unavailable`] rather than a fabricated zero.

use std::path::{Path, PathBuf};

use async_trait::async_trait;

use super::{HardwareError, TemperatureSensor};

/// Reads the Raspberry Pi `SoC` temperature from sysfs.
pub struct PiSoCTemperature {
    /// `/sys` on a Pi; tests substitute a scratch tree.
    root: PathBuf,
}

impl PiSoCTemperature {
    /// Creates a reader for the running host's `/sys`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            root: PathBuf::from("/sys"),
        }
    }

    #[cfg(test)]
    fn with_root(root: PathBuf) -> Self {
        Self { root }
    }

    fn read_celsius(&self) -> Result<f32, HardwareError> {
        read_celsius(&self.root)
    }
}

impl Default for PiSoCTemperature {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl TemperatureSensor for PiSoCTemperature {
    async fn celsius(&self) -> Result<f32, HardwareError> {
        self.read_celsius()
    }
}

/// Finds the first usable `SoC` reading under a sysfs root.
fn read_celsius(root: &Path) -> Result<f32, HardwareError> {
    for hwmon in matching_entries(&root.join("class/hwmon"), "hwmon") {
        let Some(name) = read_trimmed(&hwmon.join("name")) else {
            continue;
        };
        if is_soc_name(&name) {
            if let Some(celsius) = read_millidegrees(&hwmon.join("temp1_input")) {
                return Ok(celsius);
            }
        }
    }

    let mut fallback = None;
    for zone in matching_entries(&root.join("class/thermal"), "thermal_zone") {
        let zone_type = read_trimmed(&zone.join("type")).unwrap_or_default();
        let Some(celsius) = read_millidegrees(&zone.join("temp")) else {
            continue;
        };
        let lower = zone_type.to_ascii_lowercase();
        if lower.contains("cpu") || lower.contains("soc") {
            return Ok(celsius);
        }
        if fallback.is_none() {
            fallback = Some(celsius);
        }
    }

    fallback.ok_or(HardwareError::Unavailable)
}

fn is_soc_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("cpu_thermal") || lower.contains("cpu-thermal") || lower.contains("soc_thermal")
}

fn matching_entries(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(prefix))
        })
        .collect();
    paths.sort();
    paths
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

fn read_millidegrees(path: &Path) -> Option<f32> {
    let millidegrees: f32 = read_trimmed(path)?.parse().ok()?;
    let celsius = millidegrees / 1000.0;
    celsius.is_finite().then_some(celsius)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is past the epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("sagan-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).expect("the scratch sysfs root is creatable");
        root
    }

    fn write_file(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent directories are creatable");
        }
        std::fs::write(path, content).expect("the fixture file is writable");
    }

    #[test]
    fn prefers_a_hwmon_cpu_thermal_sensor() {
        let root = scratch("pi-temp-hwmon");
        let hwmon = root.join("class/hwmon/hwmon0");
        write_file(&hwmon.join("name"), "cpu_thermal\n");
        write_file(&hwmon.join("temp1_input"), "51234\n");
        let zone = root.join("class/thermal/thermal_zone0");
        write_file(&zone.join("type"), "cpu-thermal\n");
        write_file(&zone.join("temp"), "49000\n");

        assert_eq!(
            read_celsius(&root).expect("the hwmon sensor should read"),
            51.234
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn falls_back_to_a_preferred_thermal_zone() {
        let root = scratch("pi-temp-zone");
        let other = root.join("class/thermal/thermal_zone0");
        write_file(&other.join("type"), "acpitz\n");
        write_file(&other.join("temp"), "30000\n");
        let cpu = root.join("class/thermal/thermal_zone1");
        write_file(&cpu.join("type"), "cpu-thermal\n");
        write_file(&cpu.join("temp"), "47500\n");

        assert_eq!(read_celsius(&root).expect("the cpu zone should read"), 47.5);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn falls_back_to_any_readable_thermal_zone() {
        let root = scratch("pi-temp-any");
        let zone = root.join("class/thermal/thermal_zone0");
        write_file(&zone.join("type"), "unknown\n");
        write_file(&zone.join("temp"), "43000\n");

        assert_eq!(read_celsius(&root).expect("the zone should read"), 43.0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_sensor_is_unavailable() {
        let root = scratch("pi-temp-none");
        assert_eq!(read_celsius(&root), Err(HardwareError::Unavailable));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn trait_reads_the_sensor() {
        let root = scratch("pi-temp-trait");
        let zone = root.join("class/thermal/thermal_zone0");
        write_file(&zone.join("type"), "cpu_thermal\n");
        write_file(&zone.join("temp"), "46250\n");

        let reading = PiSoCTemperature::with_root(root.clone())
            .celsius()
            .await
            .expect("the trait should read the fixture");
        assert_eq!(reading, 46.25);
        let _ = std::fs::remove_dir_all(&root);
    }
}
