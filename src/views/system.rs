use serde::Serialize;

use crate::{
    fan::{Decision, FanControlStatus, Phase, ALGORITHM_NAME},
    hardware::Readings,
    monitor::{DiskSample, SystemInfo, SystemSample, TempSample},
};

/// `/system`'s host tiles.
#[derive(Debug, Serialize)]
pub struct SystemInfoView {
    pub hostname: String,
    pub os: String,
    pub arch: String,
}

#[derive(Debug, Serialize)]
pub struct CoreView {
    /// The core's OS name, e.g. `cpu0`.
    pub name: String,
    /// 0.0..=100.0, for the bar width and the chart.
    pub usage: f32,
    /// `12.3%`.
    pub usage_label: String,
}

#[derive(Debug, Serialize)]
pub struct MemView {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    /// 0.0..=100.0, for the chart.
    pub used_percent: f32,
    pub used_percent_label: String,
    pub used_label: String,
    pub total_label: String,
    pub available_label: String,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    /// `0 B / 2.0 GiB`; only rendered when `swap_total_bytes > 0`.
    pub swap_label: String,
}

#[derive(Debug, Serialize)]
pub struct DiskView {
    /// The mount point the reading came from, e.g. `/`.
    pub mount_point: String,
    /// The filesystem type, e.g. `ext4`.
    pub file_system: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    /// 0.0..=100.0, used by the `Memory` card's sibling line and the dashboard tile's rule.
    pub used_percent: f32,
    pub used_percent_label: String,
    pub used_label: String,
    pub total_label: String,
    pub available_label: String,
}

impl From<&DiskSample> for DiskView {
    fn from(disk: &DiskSample) -> Self {
        let used_percent = percent(disk.used_bytes, disk.total_bytes);
        Self {
            mount_point: disk.mount_point.clone(),
            file_system: disk.file_system.clone(),
            total_bytes: disk.total_bytes,
            used_bytes: disk.used_bytes,
            available_bytes: disk.available_bytes,
            used_percent,
            used_percent_label: format!("{used_percent:.1}%"),
            used_label: bytes(disk.used_bytes),
            total_label: bytes(disk.total_bytes),
            available_label: bytes(disk.available_bytes),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct TempView {
    pub label: String,
    pub celsius: f32,
    /// `45.0 °C`.
    pub celsius_label: String,
}

/// The fan controller's current state as the System page shows it.
#[derive(Debug, Serialize)]
pub struct FanView {
    /// Whether the fan output is currently on.
    pub on: bool,
    /// `On` or `Off`.
    pub state_label: String,
    /// `47.5 °C`.
    pub temperature_label: String,
    /// The control law, e.g. `Hysteresis`.
    pub algorithm_label: String,
    /// `Idle`, `Holding off`, `Cooling`, or `Holding on`.
    pub control_state_label: String,
    /// What the latest evaluation decided, with the threshold that triggered it.
    pub decision_label: String,
    /// `On at 50.0 °C / Off at 45.0 °C`.
    pub thresholds_label: String,
    /// `pi` or `mock`.
    pub source_label: String,
}

impl FanView {
    /// Builds the page's view from the controller's latest snapshot and the hardware source.
    #[must_use]
    pub fn from_status(status: &FanControlStatus, source: &str) -> Self {
        let temperature = round1(status.temperature_celsius);
        let turn_on = round1(status.thresholds.turn_on_celsius);
        let turn_off = round1(status.thresholds.turn_off_celsius);
        let state_label = if status.fan_on { "On" } else { "Off" };
        let control_state_label = match status.phase {
            Phase::Idle => "Idle",
            Phase::HoldingOff => "Holding off",
            Phase::Cooling => "Cooling",
            Phase::HoldingOn => "Holding on",
        };
        let decision_label = match status.decision {
            Decision::TurnOn => format!("Turned on: reached {turn_on:.1} °C"),
            Decision::TurnOff => format!("Turned off: dropped to {turn_off:.1} °C"),
            Decision::HeldOn => format!("Held on: above {turn_off:.1} °C"),
            Decision::HeldOff => format!("Held off: below {turn_on:.1} °C"),
        };

        Self {
            on: status.fan_on,
            state_label: state_label.to_string(),
            temperature_label: format!("{temperature:.1} °C"),
            algorithm_label: ALGORITHM_NAME.to_string(),
            control_state_label: control_state_label.to_string(),
            decision_label,
            thresholds_label: format!("On at {turn_on:.1} °C / Off at {turn_off:.1} °C"),
            source_label: source.to_string(),
        }
    }
}

/// The BME280's ambient reading as the page shows it — the humidity and pressure the host
/// temperature sensors cannot provide.
#[derive(Debug, Serialize)]
pub struct EnvironmentView {
    /// `45.0%`.
    pub humidity_label: String,
    /// `1013.0 hPa`.
    pub pressure_label: String,
}

impl From<Readings> for EnvironmentView {
    fn from(reading: Readings) -> Self {
        Self {
            humidity_label: format!("{:.1}%", round1(reading.humidity_percent)),
            pressure_label: format!("{:.1} hPa", round1(reading.pressure_hpa)),
        }
    }
}

/// The hardware bundle's contribution to the live panel: each subsystem is `None` when this host
/// has none (or it failed to answer), which the fragment renders as a note rather than a zero.
#[derive(Debug, Serialize)]
pub struct HardwareView {
    pub fan: Option<FanView>,
    pub environment: Option<EnvironmentView>,
}

/// Exactly what the polling fragment and the charts' `data-sample` payload carry.
#[derive(Debug, Serialize)]
pub struct SystemSampleView {
    pub taken_at_ms: i64,
    pub cpu_total: f32,
    pub cpu_total_label: String,
    pub cores: Vec<CoreView>,
    pub memory: MemView,
    /// `None` on a host that reports no disks; the template says so instead of showing zero.
    pub disk: Option<DiskView>,
    pub temps: Vec<TempView>,
}

impl From<&SystemInfo> for SystemInfoView {
    fn from(info: &SystemInfo) -> Self {
        Self {
            hostname: info.hostname.clone(),
            os: info.os.clone(),
            arch: info.arch.clone(),
        }
    }
}

impl From<&SystemSample> for SystemSampleView {
    fn from(sample: &SystemSample) -> Self {
        let used_percent = percent(sample.memory.used_bytes, sample.memory.total_bytes);

        Self {
            taken_at_ms: sample.taken_at_ms,
            cpu_total: round1(sample.cpu_total),
            cpu_total_label: format!("{:.1}%", round1(sample.cpu_total)),
            cores: sample
                .cores
                .iter()
                .map(|core| CoreView {
                    name: core.name.clone(),
                    usage: round1(core.usage),
                    usage_label: format!("{:.1}%", round1(core.usage)),
                })
                .collect(),
            memory: MemView {
                total_bytes: sample.memory.total_bytes,
                used_bytes: sample.memory.used_bytes,
                available_bytes: sample.memory.available_bytes,
                used_percent,
                used_percent_label: format!("{used_percent:.1}%"),
                used_label: bytes(sample.memory.used_bytes),
                total_label: bytes(sample.memory.total_bytes),
                available_label: bytes(sample.memory.available_bytes),
                swap_total_bytes: sample.memory.swap_total_bytes,
                swap_used_bytes: sample.memory.swap_used_bytes,
                swap_label: format!(
                    "{} / {}",
                    bytes(sample.memory.swap_used_bytes),
                    bytes(sample.memory.swap_total_bytes)
                ),
            },
            disk: sample.disk.as_ref().map(DiskView::from),
            temps: sample.temps.iter().map(TempView::from).collect(),
        }
    }
}

impl From<&TempSample> for TempView {
    fn from(temp: &TempSample) -> Self {
        Self {
            label: temp.label.clone(),
            celsius: round1(temp.celsius),
            celsius_label: format!("{:.1} °C", round1(temp.celsius)),
        }
    }
}

/// One decimal: the chart and the label beside it must not disagree.
fn round1(value: f32) -> f32 {
    (value * 10.0).round() / 10.0
}

/// Byte counters are far below `2^53`, and the page shows one decimal, so the lossy
/// `u64`-as-float casts these helpers need cannot be observed.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn percent(part: u64, whole: u64) -> f32 {
    if whole == 0 {
        return 0.0;
    }
    round1((part as f32 / whole as f32) * 100.0)
}

/// Binary units, one decimal: `5.9 GiB`, `512.0 KiB`, `900 B`.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn bytes(value: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;

    let value_f = value as f64;
    if value_f >= GIB {
        format!("{:.1} GiB", value_f / GIB)
    } else if value_f >= MIB {
        format!("{:.1} MiB", value_f / MIB)
    } else if value_f >= KIB {
        format!("{:.1} KiB", value_f / KIB)
    } else {
        format!("{value} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_switches_unit_at_the_boundary() {
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1.0 KiB");
        assert_eq!(bytes(1536), "1.5 KiB");
        assert_eq!(bytes(1024 * 1024), "1.0 MiB");
        assert_eq!(bytes(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }

    #[test]
    fn percent_does_not_divide_by_zero() {
        assert!(percent(0, 0).abs() < f32::EPSILON);
        assert!((percent(3, 8) - 37.5).abs() < 0.05);
    }

    #[test]
    fn hardware_views_round_the_labels_the_page_shows() {
        let status = FanControlStatus {
            temperature_celsius: 47.54,
            fan_on: false,
            phase: Phase::HoldingOff,
            decision: Decision::HeldOff,
            thresholds: crate::fan::Hysteresis::new(50.0, 45.0)
                .expect("50/45 is a valid hysteresis band"),
        };
        let fan = FanView::from_status(&status, "mock");
        assert!(!fan.on);
        assert_eq!(fan.state_label, "Off");
        assert_eq!(fan.temperature_label, "47.5 °C");
        assert_eq!(fan.algorithm_label, "Hysteresis");
        assert_eq!(fan.control_state_label, "Holding off");
        assert_eq!(fan.decision_label, "Held off: below 50.0 °C");
        assert_eq!(fan.thresholds_label, "On at 50.0 °C / Off at 45.0 °C");
        assert_eq!(fan.source_label, "mock");

        let environment = EnvironmentView::from(Readings {
            celsius: 22.0,
            humidity_percent: 45.04,
            pressure_hpa: 1013.06,
            taken_at_ms: 0,
        });
        assert_eq!(environment.humidity_label, "45.0%");
        assert_eq!(environment.pressure_label, "1013.1 hPa");
    }
}
