//! The Raspberry Pi camera driver: shells out to the still-capture tool shipped by Raspberry Pi OS.
//!
//! Raspberry Pi OS Bookworm and later ship libcamera's still capture as `rpicam-still`; Bullseye
//! ships `libcamera-still`, and older images ship the legacy `raspistill`. All three accept
//! `-n -o <path>` and infer JPEG from the `.jpg` extension, so the driver prefers the modern name
//! and falls back for older images.
//!
//! Shelling out is deliberate. A Rust binding to libcamera would link the C++ stack and its
//! version-dependent ABI, and cross-compiling it for the deploy targets needs a matching
//! cross-built libcamera. The command-line tool ships with the OS, is the supported interface,
//! and already matches the [`Camera`] trait's file-on-disk contract.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use async_trait::async_trait;

use super::{Camera, CaptureKind, HardwareError};

/// The still-capture tools, in preference order.
const TOOLS: &[&str] = &["rpicam-still", "libcamera-still", "raspistill"];

/// A [`Camera`] backed by the Raspberry Pi OS camera command-line tools.
pub struct PiCamera {
    /// The resolved tool on `PATH`, or `None` when this host has none installed.
    tool: Option<PathBuf>,
    /// The all-sky tuning files matching this host's libcamera pipeline.
    tuning: TuningFiles,
}

impl PiCamera {
    /// Resolves the first available Pi still-capture tool on `PATH`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            tool: find_tool(),
            tuning: tuning_files(),
        }
    }
}

impl Default for PiCamera {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Camera for PiCamera {
    async fn capture(
        &self,
        dir: &Path,
        filename: &str,
        kind: CaptureKind,
    ) -> Result<(), HardwareError> {
        let Some(tool) = self.tool.clone() else {
            return Err(HardwareError::Unavailable);
        };

        std::fs::create_dir_all(dir)?;
        let output = dir.join(filename);
        let tool_for_task = tool.clone();
        let output_for_task = output.clone();
        let tuning = self.tuning;

        // The command blocks for as long as the camera exposes a frame; keep that wait off the
        // runtime worker, the same way `crate::camera_lock` waits for the flock.
        let result = tokio::task::spawn_blocking(move || {
            run_capture(&tool_for_task, kind, tuning, &output_for_task)
        })
        .await
        .map_err(|err| HardwareError::Io(format!("camera capture task failed: {err}")))?;

        if result.is_err() {
            // A failed capture must not leave a file behind that a caller mistakes for a frame.
            let _ = std::fs::remove_file(&output);
        }
        result
    }
}

/// The first executable still-capture tool on `PATH`, preferring [`TOOLS`] order.
fn find_tool() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    TOOLS.iter().find_map(|name| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|candidate| is_executable(candidate))
    })
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && (metadata.permissions().mode() & 0o111) != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// The binned IMX708 sensor mode: 2x2 binning improves low-light sensitivity over full 12 MP
/// and keeps the JPEGs small enough for frequent captures.
const CAPTURE_WIDTH: &str = "2304";
const CAPTURE_HEIGHT: &str = "1296";

/// The VC4-pipeline IMX708 tuning file (Pi 1–4, Zero, CM4), installed next to
/// `config/production.yaml` by the deploy script and resolved from the service's working
/// directory.
const TUNING_FILE_VC4: &str = "config/imx708.json";
/// The PiSP-pipeline IMX708 tuning file used by Pi 5 / CM5.
const TUNING_FILE_PISP: &str = "config/imx708-pisp.json";
/// The live-view variant of [`TUNING_FILE_VC4`]: same tuning with the `long` profile's shutter
/// capped at 1 s so a live poll cannot hold the camera for tens of seconds.
const LIVE_TUNING_FILE_VC4: &str = "config/imx708-live.json";
/// The live-view variant of [`TUNING_FILE_PISP`], capped at 1 s.
const LIVE_TUNING_FILE_PISP: &str = "config/imx708-pisp-live.json";

/// The still and live tuning files for one libcamera pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TuningFiles {
    still: &'static str,
    live: &'static str,
}

const TUNING_VC4: TuningFiles = TuningFiles {
    still: TUNING_FILE_VC4,
    live: LIVE_TUNING_FILE_VC4,
};

const TUNING_PISP: TuningFiles = TuningFiles {
    still: TUNING_FILE_PISP,
    live: LIVE_TUNING_FILE_PISP,
};

/// Picks the tuning files whose `target` matches the running host's libcamera pipeline.
fn tuning_files() -> TuningFiles {
    let compatible = std::fs::read("/proc/device-tree/compatible").unwrap_or_default();
    tuning_files_for_compatible(&String::from_utf8_lossy(&compatible))
}

/// Pi 5 and its derivatives use the `PiSP` pipeline; every earlier Pi uses VC4.
fn tuning_files_for_compatible(compatible: &str) -> TuningFiles {
    if compatible
        .split('\0')
        .any(|entry| entry.starts_with("raspberrypi,5"))
    {
        TUNING_PISP
    } else {
        TUNING_VC4
    }
}

/// Which command-line dialect the resolved tool speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flavor {
    /// `rpicam-still` and `libcamera-still`: the libcamera option names.
    Libcamera,
    /// Legacy `raspistill`, which uses different names for the same intent.
    Legacy,
}

impl Flavor {
    fn of(tool: &Path) -> Self {
        if tool.file_name().is_some_and(|name| name == "raspistill") {
            Self::Legacy
        } else {
            Self::Libcamera
        }
    }

    /// The arguments for one all-sky capture.
    ///
    /// No `--shutter` or `--gain` is passed: those would turn auto exposure off.
    /// `--zsl` puts `rpicam-still` / `libcamera-still` in zero-shutter-lag mode, which configures
    /// the still stream together with the viewfinder. Without it the viewfinder pins
    /// `FrameDurationLimits` to the default 30 fps (33.3 ms), libcamera derives
    /// `maxExposureTime` from that limit, and AGC can never reach the tuning's multi-second
    /// `long` shutter stages even at 16x gain. ZSL leaves the frame-duration limits open
    /// (100 us..1e9 us) and avoids stopping and reconfiguring the camera between settling and
    /// the still capture. `-n` only hides the preview window; the tool still runs its settle
    /// period (libcamera's default 5 s timeout) so the AE/AWB algorithms see frames before the
    /// capture. That timeout is checked after each completed frame, so a long exposure stretches
    /// the settle period naturally without making daylight captures wait longer.
    /// `--exposure long` biases auto exposure toward longer shutter times and lower gain for a
    /// dark night sky while still settling on short frames in daylight. `--awb daylight` pins
    /// white balance because a mostly uniform night sky gives auto white balance no neutral
    /// reference. `--tuning-file` supplies the all-sky tuning file: [`CaptureKind::Still`] uses
    /// the file whose `long` profile reaches 48.8 s at 4x gain before raising gain to 16x;
    /// [`CaptureKind::Live`] uses the live variant whose `long` profile caps shutter at 1 s so a
    /// live poll stays bounded. Its target must match the host pipeline (VC4 or `PiSP`).
    fn capture_args(self, kind: CaptureKind, tuning: TuningFiles) -> Vec<&'static str> {
        match self {
            Self::Libcamera => vec![
                "-n",
                "--zsl",
                "--width",
                CAPTURE_WIDTH,
                "--height",
                CAPTURE_HEIGHT,
                "--exposure",
                "long",
                "--awb",
                "daylight",
                "--tuning-file",
                match kind {
                    CaptureKind::Still => tuning.still,
                    CaptureKind::Live => tuning.live,
                },
            ],
            // raspistill calls the long-exposure AE preset `night` and daylight `sunny`.
            Self::Legacy => vec![
                "-n",
                "--width",
                CAPTURE_WIDTH,
                "--height",
                CAPTURE_HEIGHT,
                "--exposure",
                "night",
                "--awb",
                "sunny",
            ],
        }
    }
}

/// Runs one capture with the configured all-sky flags; `-o` names the file.
fn run_capture(
    tool: &Path,
    kind: CaptureKind,
    tuning: TuningFiles,
    output: &Path,
) -> Result<(), HardwareError> {
    // Remove any previous file first so a success cannot be an old frame, and a failure cannot
    // leave one behind.
    let _ = std::fs::remove_file(output);

    let result = Command::new(tool)
        .args(Flavor::of(tool).capture_args(kind, tuning))
        .arg("-o")
        .arg(output)
        .output()
        .map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => HardwareError::Unavailable,
            _ => HardwareError::Io(format!("{}: {err}", tool.display())),
        })?;

    if !result.status.success() {
        let message = failure_message(&result.stdout, &result.stderr);
        if camera_absent(&message) {
            return Err(HardwareError::Unavailable);
        }
        return Err(HardwareError::Io(if message.is_empty() {
            format!("{} failed ({})", tool.display(), result.status)
        } else {
            format!("{} failed ({}): {message}", tool.display(), result.status)
        }));
    }

    match output.metadata() {
        Ok(metadata) if metadata.is_file() && metadata.len() > 0 => Ok(()),
        Ok(_) => Err(HardwareError::Io(format!(
            "{} exited successfully but wrote no data to {}",
            tool.display(),
            output.display()
        ))),
        Err(err) => Err(HardwareError::Io(format!(
            "{} exited successfully but {} is missing: {err}",
            tool.display(),
            output.display()
        ))),
    }
}

fn failure_message(stdout: &[u8], stderr: &[u8]) -> String {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    [stderr.trim(), stdout.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}

/// Whether the tool's error output means no camera is attached, rather than a failed transfer.
fn camera_absent(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "no cameras available",
        "no camera available",
        "no camera present",
        "camera not detected",
        "camera not found",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn scratch(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is past the epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("sagan-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("the scratch directory is creatable");
        dir
    }

    #[cfg(unix)]
    fn fake_tool(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join("fake-rpicam-still");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("the fake tool is writable");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("the fake tool is executable");
        path
    }

    #[tokio::test]
    async fn capture_writes_the_file_the_tool_produces() {
        #[cfg(unix)]
        {
            let dir = scratch("pi-camera");
            let tool = fake_tool(
                &dir,
                r#"out=
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o) out=$2; shift 2 ;;
    *) shift ;;
  esac
done
printf '\377\330fake\377\331' > "$out""#,
            );
            let camera = PiCamera {
                tool: Some(tool),
                tuning: TUNING_VC4,
            };
            let output_dir = dir.join("nested").join("frames");

            camera
                .capture(&output_dir, "frame.jpg", CaptureKind::Still)
                .await
                .expect("the fake tool writes the named file");

            let bytes = std::fs::read(output_dir.join("frame.jpg")).expect("the frame is on disk");
            assert_eq!(bytes, [0xFF, 0xD8, b'f', b'a', b'k', b'e', 0xFF, 0xD9]);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test]
    async fn capture_pins_long_exposure_and_daylight_awb_while_keeping_auto_exposure() {
        #[cfg(unix)]
        {
            let dir = scratch("pi-camera-args");
            let tool = fake_tool(
                &dir,
                r#"out=
flags=
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o) out=$2; shift 2 ;;
    *) flags="$flags $1"; shift ;;
  esac
done
printf '%s' "${flags# }" > "$out.args"
printf '\377\330fake\377\331' > "$out""#,
            );
            let camera = PiCamera {
                tool: Some(tool),
                tuning: TUNING_VC4,
            };
            let output_dir = dir.join("frames");

            camera
                .capture(&output_dir, "frame.jpg", CaptureKind::Still)
                .await
                .expect("the fake tool writes the named file");

            let args = std::fs::read_to_string(output_dir.join("frame.jpg.args"))
                .expect("the fake tool records its arguments");
            assert_eq!(
                args,
                "-n --zsl --width 2304 --height 1296 --exposure long --awb daylight \
                 --tuning-file config/imx708.json"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn legacy_raspistill_uses_its_own_exposure_and_awb_names() {
        assert_eq!(Flavor::of(Path::new("/usr/bin/raspistill")), Flavor::Legacy);
        assert_eq!(
            Flavor::of(Path::new("/usr/bin/rpicam-still")),
            Flavor::Libcamera
        );
        assert_eq!(
            Flavor::Libcamera.capture_args(CaptureKind::Still, TUNING_VC4),
            [
                "-n",
                "--zsl",
                "--width",
                "2304",
                "--height",
                "1296",
                "--exposure",
                "long",
                "--awb",
                "daylight",
                "--tuning-file",
                "config/imx708.json"
            ]
        );
        assert_eq!(
            Flavor::Libcamera.capture_args(CaptureKind::Still, TUNING_PISP),
            [
                "-n",
                "--zsl",
                "--width",
                "2304",
                "--height",
                "1296",
                "--exposure",
                "long",
                "--awb",
                "daylight",
                "--tuning-file",
                "config/imx708-pisp.json"
            ]
        );
        assert_eq!(
            Flavor::Libcamera.capture_args(CaptureKind::Live, TUNING_VC4),
            [
                "-n",
                "--zsl",
                "--width",
                "2304",
                "--height",
                "1296",
                "--exposure",
                "long",
                "--awb",
                "daylight",
                "--tuning-file",
                "config/imx708-live.json"
            ]
        );
        assert_eq!(
            Flavor::Libcamera.capture_args(CaptureKind::Live, TUNING_PISP),
            [
                "-n",
                "--zsl",
                "--width",
                "2304",
                "--height",
                "1296",
                "--exposure",
                "long",
                "--awb",
                "daylight",
                "--tuning-file",
                "config/imx708-pisp-live.json"
            ]
        );
        assert_eq!(
            Flavor::Legacy.capture_args(CaptureKind::Still, TUNING_VC4),
            [
                "-n",
                "--width",
                "2304",
                "--height",
                "1296",
                "--exposure",
                "night",
                "--awb",
                "sunny"
            ]
        );
    }

    #[test]
    fn chooses_the_tuning_file_for_the_pi_pipeline() {
        for compatible in [
            "raspberrypi,5-model-b\0brcm,bcm2712",
            "raspberrypi,5-compute-module\0brcm,bcm2712",
            "raspberrypi,500\0brcm,bcm2712",
        ] {
            assert_eq!(tuning_files_for_compatible(compatible), TUNING_PISP);
        }
        for compatible in [
            "raspberrypi,4-model-b\0brcm,bcm2711",
            "raspberrypi,3-model-b\0brcm,bcm2837",
            "raspberrypi,2-model-b\0brcm,bcm2836",
            "raspberrypi,model-zero-w\0brcm,bcm2835",
            "",
        ] {
            assert_eq!(tuning_files_for_compatible(compatible), TUNING_VC4);
        }
    }

    #[tokio::test]
    async fn a_missing_tool_is_unavailable() {
        let camera = PiCamera {
            tool: None,
            tuning: TUNING_VC4,
        };
        let dir =
            std::env::temp_dir().join(format!("sagan-pi-camera-missing-{}", std::process::id()));
        assert_eq!(
            camera.capture(&dir, "frame.jpg", CaptureKind::Still).await,
            Err(HardwareError::Unavailable)
        );
    }

    #[tokio::test]
    async fn no_camera_attached_is_unavailable_and_leaves_no_file() {
        #[cfg(unix)]
        {
            let dir = scratch("pi-camera-absent");
            let tool = fake_tool(
                &dir,
                r#"echo 'ERROR: *** no cameras available ***' >&2
exit 1"#,
            );
            let camera = PiCamera {
                tool: Some(tool),
                tuning: TUNING_VC4,
            };

            assert_eq!(
                camera.capture(&dir, "frame.jpg", CaptureKind::Still).await,
                Err(HardwareError::Unavailable)
            );
            assert!(
                !dir.join("frame.jpg").exists(),
                "a failed capture must not leave a frame behind"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test]
    async fn a_failed_tool_reports_io_with_its_message() {
        #[cfg(unix)]
        {
            let dir = scratch("pi-camera-fail");
            let tool = fake_tool(
                &dir,
                r#"echo 'camera pipeline failed' >&2
exit 1"#,
            );
            let camera = PiCamera {
                tool: Some(tool),
                tuning: TUNING_VC4,
            };

            let err = camera
                .capture(&dir, "frame.jpg", CaptureKind::Still)
                .await
                .expect_err("a failed capture must error");
            match err {
                HardwareError::Io(message) => {
                    assert!(message.contains("camera pipeline failed"), "{message}");
                }
                other => panic!("expected Io, got {other:?}"),
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn absent_camera_messages_are_recognized() {
        assert!(camera_absent("ERROR: *** no cameras available ***"));
        assert!(camera_absent("No camera present"));
        assert!(!camera_absent("camera pipeline failed"));
    }
}
