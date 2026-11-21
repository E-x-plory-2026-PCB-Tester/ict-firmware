//! Trigger button debouncing: one event per press, re-armed only after a debounced release.

/// Time-based debouncer for the raw (active-high after inversion) button level.
#[derive(Clone, Copy, Debug)]
pub struct Debouncer {
    stable: bool,
    candidate: bool,
    since_us: u64,
    debounce_us: u32,
}

impl Debouncer {
    /// A debouncer whose stable state starts at `pressed`, so a button held at boot (or a
    /// stuck one) never fires until it has been released.
    pub const fn new(pressed: bool, now_us: u64, debounce_us: u32) -> Self {
        Self {
            stable: pressed,
            candidate: pressed,
            since_us: now_us,
            debounce_us,
        }
    }

    /// Feeds a raw sample. Returns `true` exactly once per press: when the level has read
    /// pressed continuously for the debounce time after a debounced release.
    pub fn update(&mut self, raw_pressed: bool, now_us: u64) -> bool {
        if raw_pressed != self.candidate {
            self.candidate = raw_pressed;
            self.since_us = now_us;
        }
        if self.candidate == self.stable
            || now_us.saturating_sub(self.since_us) < u64::from(self.debounce_us)
        {
            return false;
        }
        self.stable = self.candidate;
        self.stable
    }

    /// Debounced state: `true` while considered pressed.
    pub const fn is_pressed(&self) -> bool {
        self.stable
    }

    /// Called after busy periods (a command or scan): a press that happened meanwhile is
    /// swallowed and the button must be released before it can fire again.
    pub fn suppress_if_pressed(&mut self, raw_pressed: bool, now_us: u64) {
        if raw_pressed {
            self.stable = true;
            self.candidate = true;
            self.since_us = now_us;
        }
    }
}
