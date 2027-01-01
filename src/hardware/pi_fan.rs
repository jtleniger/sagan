//! The Raspberry Pi on/off fan driver.
//!
//! The fan is switched by a low-side transistor on GPIO17: driving the line high turns the fan
//! on, driving it low turns it off. There is no PWM and no tachometer, so the driver keeps a
//! single boolean state and reads it back from the GPIO line.
//!
//! The GPIO character device is held for the process lifetime once the first operation requests
//! it. The kernel does not guarantee a line's state after its descriptor is closed, so a
//! long-running controller must keep the request alive; [`crate::app::App::before_run`] owns that
//! controller loop in the server process.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, PoisonError,
};

use async_trait::async_trait;

use super::{Fan, HardwareError};

/// The Pi's main GPIO controller. BCM line offsets, including GPIO17, live on chip 0.
const GPIO_CHIP: &str = "/dev/gpiochip0";

/// A [`Fan`] backed by a GPIO line through the Linux GPIO character device.
pub struct PiFan {
    /// BCM GPIO number (17 for the case fan).
    pin: u8,
    /// The line request, held for the process lifetime after the first operation.
    #[cfg(target_os = "linux")]
    request: Mutex<Option<gpiocdev::Request>>,
    /// Last commanded state, also used on hosts with no GPIO character device.
    on: AtomicBool,
}

impl PiFan {
    /// Creates a lazy driver; the GPIO line is requested on the first read or write.
    #[must_use]
    pub const fn new(pin: u8) -> Self {
        Self {
            pin,
            #[cfg(target_os = "linux")]
            request: Mutex::new(None),
            on: AtomicBool::new(false),
        }
    }

    #[cfg(target_os = "linux")]
    fn ensure_request(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Option<gpiocdev::Request>>, HardwareError> {
        let mut request = self.request.lock().unwrap_or_else(PoisonError::into_inner);
        if request.is_none() {
            let line = u32::from(self.pin);
            let opened = gpiocdev::Request::builder()
                .on_chip(GPIO_CHIP)
                .with_line(line)
                .as_output(gpiocdev::line::Value::Inactive)
                .request()
                .map_err(|err| {
                    HardwareError::Io(format!("requesting GPIO{line} on {GPIO_CHIP}: {err}"))
                })?;
            *request = Some(opened);
        }
        Ok(request)
    }
}

#[async_trait]
impl Fan for PiFan {
    async fn set_on(&self, on: bool) -> Result<(), HardwareError> {
        #[cfg(target_os = "linux")]
        {
            let request = self.ensure_request()?;
            let line = u32::from(self.pin);
            let value = if on {
                gpiocdev::line::Value::Active
            } else {
                gpiocdev::line::Value::Inactive
            };
            request
                .as_ref()
                .ok_or(HardwareError::Unavailable)?
                .set_value(line, value)
                .map_err(|err| HardwareError::Io(format!("setting GPIO{line}: {err}")))?;
            self.on.store(on, Ordering::Relaxed);
            drop(request);
            Ok(())
        }

        #[cfg(not(target_os = "linux"))]
        {
            let _ = on;
            Err(HardwareError::Unavailable)
        }
    }

    async fn is_on(&self) -> Result<bool, HardwareError> {
        #[cfg(target_os = "linux")]
        {
            let request = self.ensure_request()?;
            let line = u32::from(self.pin);
            let value = request
                .as_ref()
                .ok_or(HardwareError::Unavailable)?
                .value(line)
                .map_err(|err| HardwareError::Io(format!("reading GPIO{line}: {err}")))?;
            let on = value == gpiocdev::line::Value::Active;
            self.on.store(on, Ordering::Relaxed);
            drop(request);
            Ok(on)
        }

        #[cfg(not(target_os = "linux"))]
        {
            Ok(self.on.load(Ordering::Relaxed))
        }
    }
}
