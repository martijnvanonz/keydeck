//! The load of the Mac, for calm mode.

const ON_ABOVE: f64 = 1.0;
const OFF_BELOW: f64 = 0.6;

/// The load of the last minute for each core. None when macOS does not say it.
pub fn per_core() -> Option<f64> {
    let mut load = [0f64; 1];
    let cores = std::thread::available_parallelism().ok()?.get();
    (unsafe { libc::getloadavg(load.as_mut_ptr(), 1) } == 1).then(|| load[0] / cores as f64)
}

/// Goes on above 1.0 and off below 0.6. The gap stops fast switching.
#[derive(Debug, Default)]
pub struct CalmSwitch(bool);

impl CalmSwitch {
    /// The new state, only when it changed.
    pub fn update(&mut self, load: f64) -> Option<bool> {
        let on = if self.0 {
            load >= OFF_BELOW
        } else {
            load > ON_ABOVE
        };
        (std::mem::replace(&mut self.0, on) != on).then_some(on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calm_mode_does_not_switch_in_the_gap() {
        let mut calm = CalmSwitch::default();
        let changes = [0.9, 1.0, 1.1, 0.8, 0.6, 0.59, 0.8].map(|load| calm.update(load));
        let expected = [None, None, Some(true), None, None, Some(false), None];
        assert_eq!(changes, expected);
    }

    #[test]
    fn macos_tells_the_load() {
        assert!(per_core().is_some_and(|load| load >= 0.0));
    }
}
