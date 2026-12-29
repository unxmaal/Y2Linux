//! What the buttons and the clock mean while the session owns Power: a state machine without I/O.
//! Times are seconds on the monotonic clock.
// SPDX-License-Identifier: GPL-2.0-only

/// The screen goes dark after this long without a button or the wheel.
const IDLE: f64 = 60.0;
const HOLD_POWER: f64 = 3.0;
const HOLD_BACK: f64 = 0.8;
/// From a dark screen (or a program that no longer needs the player awake) to asking for sleep.
const SETTLE: f64 = 3.0;
/// Between two sleep requests while the player stays dark (the platform refused, or woke briefly).
const RETRY: f64 = 60.0;
/// The Power press that woke the player arrives as a key too.
const WAKE_PRESS: f64 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Power,
    Back,
    /// Any other button, or the wheel.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    ScreenOff,
    ScreenOn,
    Sleep,
    PowerOff,
    /// To the home, with its apps open.
    Leave,
}

#[derive(Debug)]
pub struct Policy {
    app: bool,
    lit: bool,
    last_use: f64,
    power_since: Option<f64>,
    back_since: Option<f64>,
    /// Power presses before this belong to the wake.
    awake_press_until: f64,
    /// The program said its screen is off (nothing sleeps before).
    screen_confirmed: bool,
    /// The program needs the player awake (it plays sound, it copies).
    keep_awake: bool,
    sleep_at: Option<f64>,
}

impl Policy {
    pub fn new(app: bool, now: f64) -> Self {
        Self {
            app,
            lit: true,
            last_use: now,
            power_since: None,
            back_since: None,
            awake_press_until: now,
            screen_confirmed: false,
            keep_awake: false,
            sleep_at: None,
        }
    }

    pub fn lit(&self) -> bool {
        self.lit
    }

    /// Whether the player may sleep now: dark, and the program confirmed it.
    pub fn dark_confirmed(&self) -> bool {
        !self.lit && self.screen_confirmed
    }

    fn darken(&mut self) -> Act {
        self.lit = false;
        self.screen_confirmed = false;
        self.sleep_at = None;
        Act::ScreenOff
    }

    fn light(&mut self, now: f64) -> Act {
        self.lit = true;
        self.last_use = now;
        self.sleep_at = None;
        Act::ScreenOn
    }

    pub fn key(&mut self, key: Key, down: bool, now: f64) -> Option<Act> {
        if self.lit {
            self.last_use = now;
        }
        match (key, down) {
            (Key::Power, true) => {
                if !self.lit {
                    return Some(self.light(now));
                }
                if now >= self.awake_press_until {
                    self.power_since = Some(now);
                }
                None
            }
            (Key::Power, false) => {
                let pressed = self.power_since.take()?;
                (self.lit && now - pressed < HOLD_POWER).then(|| self.darken())
            }
            (Key::Back, true) => {
                self.back_since = (self.app && self.lit).then_some(now);
                None
            }
            (Key::Back, false) => {
                self.back_since = None;
                None
            }
            // A button pressed in a pocket never lights the screen.
            (Key::Other, _) => None,
        }
    }

    /// The program's screen is off.
    pub fn screen_is_off(&mut self, now: f64) {
        if !self.lit {
            self.screen_confirmed = true;
            self.settle(now);
        }
    }

    pub fn keep_awake(&mut self, on: bool, now: f64) {
        self.keep_awake = on;
        self.settle(now);
    }

    fn settle(&mut self, now: f64) {
        let may = self.dark_confirmed() && !self.keep_awake;
        self.sleep_at = may.then_some(now + SETTLE);
    }

    /// The player is back from sleep; `dark`: only for the platform's own upkeep.
    pub fn woke(&mut self, dark: bool, now: f64) -> Option<Act> {
        if dark || self.lit {
            return None;
        }
        self.awake_press_until = now + WAKE_PRESS;
        Some(self.light(now))
    }

    /// What falls due at `now`.
    pub fn due(&mut self, now: f64) -> Option<Act> {
        if self.power_since.is_some_and(|at| now - at >= HOLD_POWER) {
            self.power_since = None;
            return Some(Act::PowerOff);
        }
        if self.back_since.is_some_and(|at| now - at >= HOLD_BACK) {
            self.back_since = None;
            return Some(Act::Leave);
        }
        if self.sleep_at.is_some_and(|at| now >= at) {
            self.sleep_at = Some(now + RETRY);
            return Some(Act::Sleep);
        }
        let idle = self.lit && self.power_since.is_none() && now - self.last_use >= IDLE;
        idle.then(|| self.darken())
    }

    /// When [`Policy::due`] is to be asked next.
    pub fn deadline(&self) -> Option<f64> {
        [
            self.power_since.map(|at| at + HOLD_POWER),
            self.back_since.map(|at| at + HOLD_BACK),
            self.sleep_at,
            self.lit.then_some(self.last_use + IDLE),
        ]
        .into_iter()
        .flatten()
        .min_by(f64::total_cmp)
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod policy_tests;
