//! The fan control law: a two-point hysteresis controller for an on/off fan.
//!
//! The controller is deliberately stateless: the fan's current on/off state *is* the memory.
//! A caller reads the current state from the [`Fan`](crate::hardware::Fan), asks this module
//! whether the reading crosses a threshold, and applies the returned state. If the process
//! restarts, the next reading re-derives the state from the temperature and the actual pin.

/// The algorithm name the System page presents.
pub const ALGORITHM_NAME: &str = "Hysteresis";

/// Default temperature at which the fan switches on, °C.
pub const DEFAULT_TURN_ON_CELSIUS: f32 = 50.0;

/// Default temperature at which the fan switches off, °C.
pub const DEFAULT_TURN_OFF_CELSIUS: f32 = 45.0;

/// The two temperature thresholds and the control law around them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hysteresis {
    /// Turn the fan on at or above this temperature, °C.
    pub turn_on_celsius: f32,
    /// Turn the fan off at or below this temperature, °C.
    pub turn_off_celsius: f32,
}

impl Default for Hysteresis {
    fn default() -> Self {
        Self {
            turn_on_celsius: DEFAULT_TURN_ON_CELSIUS,
            turn_off_celsius: DEFAULT_TURN_OFF_CELSIUS,
        }
    }
}

impl Hysteresis {
    /// Builds a hysteresis band, rejecting NaN, infinities, and an inverted or zero-width band.
    ///
    /// # Errors
    /// A static message describing which threshold rule failed.
    pub fn new(turn_on_celsius: f32, turn_off_celsius: f32) -> Result<Self, &'static str> {
        if !turn_on_celsius.is_finite() || !turn_off_celsius.is_finite() {
            return Err("temperature thresholds must be finite");
        }
        if turn_on_celsius <= turn_off_celsius {
            return Err("turn-on temperature must be above turn-off temperature");
        }
        Ok(Self {
            turn_on_celsius,
            turn_off_celsius,
        })
    }

    /// Evaluates one temperature reading against the current fan state.
    ///
    /// Between the thresholds the current state is held, so a fan that is already on stays on
    /// until the low threshold and one that is off stays off until the high threshold.
    #[must_use]
    pub const fn evaluate(&self, current_on: bool, celsius: f32) -> Evaluation {
        let (fan_on, changed, decision) = if current_on {
            if celsius <= self.turn_off_celsius {
                (false, true, Decision::TurnOff)
            } else {
                (true, false, Decision::HeldOn)
            }
        } else if celsius >= self.turn_on_celsius {
            (true, true, Decision::TurnOn)
        } else {
            (false, false, Decision::HeldOff)
        };

        let phase = if fan_on {
            if celsius >= self.turn_on_celsius {
                Phase::Cooling
            } else {
                Phase::HoldingOn
            }
        } else if celsius <= self.turn_off_celsius {
            Phase::Idle
        } else {
            Phase::HoldingOff
        };

        Evaluation {
            fan_on,
            changed,
            decision,
            phase,
        }
    }
}

/// What one evaluation decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// The fan crossed the high threshold and must switch on.
    TurnOn,
    /// The fan crossed the low threshold and must switch off.
    TurnOff,
    /// The fan was already on and stays on.
    HeldOn,
    /// The fan was already off and stays off.
    HeldOff,
}

/// Where the controller is in its cycle after an evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Fan off, temperature at or below the turn-off threshold.
    Idle,
    /// Fan off, temperature inside the hysteresis band.
    HoldingOff,
    /// Fan on, temperature at or above the turn-on threshold.
    Cooling,
    /// Fan on, temperature inside the hysteresis band.
    HoldingOn,
}

/// The result of evaluating one temperature reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Evaluation {
    /// The fan state to apply.
    pub fan_on: bool,
    /// Whether this evaluation changed the fan state.
    pub changed: bool,
    /// What the controller decided.
    pub decision: Decision,
    /// The controller's phase after the evaluation.
    pub phase: Phase,
}

/// One evaluated snapshot, shared with the System page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FanControlStatus {
    /// The `SoC` temperature that was evaluated, °C.
    pub temperature_celsius: f32,
    /// The fan state after evaluation.
    pub fan_on: bool,
    /// The controller's phase after evaluation.
    pub phase: Phase,
    /// What the evaluation decided.
    pub decision: Decision,
    /// The thresholds used for this evaluation.
    pub thresholds: Hysteresis,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn band() -> Hysteresis {
        Hysteresis::new(50.0, 45.0).expect("50/45 is a valid band")
    }

    #[test]
    fn rejects_invalid_bands() {
        assert!(Hysteresis::new(45.0, 50.0).is_err());
        assert!(Hysteresis::new(50.0, 50.0).is_err());
        assert!(Hysteresis::new(f32::NAN, 45.0).is_err());
        assert!(Hysteresis::new(50.0, f32::INFINITY).is_err());
    }

    #[test]
    fn turns_on_at_the_high_threshold() {
        let evaluation = band().evaluate(false, 50.0);

        assert!(evaluation.fan_on);
        assert!(evaluation.changed);
        assert_eq!(evaluation.decision, Decision::TurnOn);
        assert_eq!(evaluation.phase, Phase::Cooling);
    }

    #[test]
    fn holds_off_inside_the_band() {
        let evaluation = band().evaluate(false, 47.5);

        assert!(!evaluation.fan_on);
        assert!(!evaluation.changed);
        assert_eq!(evaluation.decision, Decision::HeldOff);
        assert_eq!(evaluation.phase, Phase::HoldingOff);
    }

    #[test]
    fn holds_on_inside_the_band() {
        let evaluation = band().evaluate(true, 47.5);

        assert!(evaluation.fan_on);
        assert!(!evaluation.changed);
        assert_eq!(evaluation.decision, Decision::HeldOn);
        assert_eq!(evaluation.phase, Phase::HoldingOn);
    }

    #[test]
    fn turns_off_at_the_low_threshold() {
        let evaluation = band().evaluate(true, 45.0);

        assert!(!evaluation.fan_on);
        assert!(evaluation.changed);
        assert_eq!(evaluation.decision, Decision::TurnOff);
        assert_eq!(evaluation.phase, Phase::Idle);
    }

    #[test]
    fn stays_idle_below_the_low_threshold() {
        let evaluation = band().evaluate(false, 44.9);

        assert!(!evaluation.fan_on);
        assert!(!evaluation.changed);
        assert_eq!(evaluation.decision, Decision::HeldOff);
        assert_eq!(evaluation.phase, Phase::Idle);
    }

    #[test]
    fn does_not_flap_while_the_temperature_stays_inside_the_band() {
        let band = band();
        let mut fan_on = false;

        for celsius in [49.9, 50.0, 49.9, 48.0, 45.1, 45.0, 45.1] {
            let evaluation = band.evaluate(fan_on, celsius);
            if evaluation.changed {
                assert_ne!(evaluation.fan_on, fan_on);
            }
            fan_on = evaluation.fan_on;
        }

        // 49.9 -> off, 50.0 -> on, stays on through 45.1, turns off at 45.0, stays off at 45.1.
        assert!(!fan_on);
    }
}
