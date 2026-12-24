//! Makes taps, double taps and long presses from the down and up events of the keys.
//!
//! It has no clock of its own: the caller gives the time. So tests need no waiting.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use keydeck_device::ButtonId;

/// A key that is down this long is a long press. It is reported while the key is still down.
pub const LONG_PRESS: Duration = Duration::from_millis(500);
/// The second push must start this soon after the first one ended.
pub const DOUBLE_TAP: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    Tap,
    DoubleTap,
    LongPress,
}

/// The gestures that have an action on a key. A key without a double tap reports a tap at once
/// on release. With a double tap, a single tap must first wait for `DOUBLE_TAP`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Wanted {
    pub double_tap: bool,
    pub long_press: bool,
}

#[derive(Debug, Clone, Copy)]
enum State {
    Down {
        since: Instant,
        second: bool,
    },
    /// The long press is reported; the release does nothing.
    Held,
    /// One tap is done; maybe a second one comes.
    Waiting {
        since: Instant,
    },
}

#[derive(Debug, Default)]
pub struct Gestures {
    keys: BTreeMap<ButtonId, (State, Wanted)>,
}

impl Gestures {
    pub fn down(&mut self, key: ButtonId, wanted: Wanted, now: Instant) -> Option<Gesture> {
        let mut late = None;
        let second = match self.keys.get(&key) {
            Some((State::Waiting { since }, _)) if now - *since <= DOUBLE_TAP => true,
            // The time was over, but `expired` was not called yet.
            Some((State::Waiting { .. }, _)) => {
                late = Some(Gesture::Tap);
                false
            }
            _ => false,
        };
        self.keys
            .insert(key, (State::Down { since: now, second }, wanted));
        late
    }

    pub fn up(&mut self, key: ButtonId, now: Instant) -> Option<Gesture> {
        let (state, wanted) = self.keys.remove(&key)?;
        let State::Down { since, second } = state else {
            return None;
        };
        if wanted.long_press && now - since >= LONG_PRESS {
            return Some(Gesture::LongPress);
        }
        if second {
            return Some(Gesture::DoubleTap);
        }
        if wanted.double_tap {
            self.keys
                .insert(key, (State::Waiting { since: now }, wanted));
            return None;
        }
        Some(Gesture::Tap)
    }

    /// When the caller must call `expired`. None when no key waits, so an idle program can sleep.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.keys.values().filter_map(deadline).min()
    }

    /// The gestures that are complete because time passed.
    pub fn expired(&mut self, now: Instant) -> Vec<(ButtonId, Gesture)> {
        let due: Vec<ButtonId> = self
            .keys
            .iter()
            .filter(|(_, key)| deadline(key).is_some_and(|d| now >= d))
            .map(|(id, _)| *id)
            .collect();
        due.into_iter()
            .filter_map(|id| {
                let (state, _) = self.keys.get_mut(&id)?;
                if matches!(state, State::Down { .. }) {
                    *state = State::Held;
                    return Some((id, Gesture::LongPress));
                }
                self.keys.remove(&id);
                Some((id, Gesture::Tap))
            })
            .collect()
    }

    /// Forgets all keys, for example when the keypad is disconnected or the page changes.
    pub fn clear(&mut self) {
        self.keys.clear();
    }
}

fn deadline((state, wanted): &(State, Wanted)) -> Option<Instant> {
    match state {
        State::Down { since, .. } if wanted.long_press => Some(*since + LONG_PRESS),
        State::Waiting { since } => Some(*since + DOUBLE_TAP),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Wanted = Wanted {
        double_tap: true,
        long_press: true,
    };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_tap_waits_only_when_a_double_tap_is_possible() {
        let (mut g, t) = (Gestures::default(), Instant::now());
        g.down(0, Wanted::default(), t);
        assert_eq!(g.up(0, t + ms(80)), Some(Gesture::Tap));

        g.down(0, ALL, t);
        assert_eq!(g.up(0, t + ms(80)), None);
        assert_eq!(g.expired(t + ms(300)), []);
        assert_eq!(g.expired(t + ms(330)), [(0, Gesture::Tap)]);
        assert_eq!(g.next_deadline(), None);
    }

    #[test]
    fn two_fast_taps_are_one_double_tap() {
        let (mut g, t) = (Gestures::default(), Instant::now());
        g.down(0, ALL, t);
        g.up(0, t + ms(80));
        assert_eq!(g.down(0, ALL, t + ms(200)), None);
        assert_eq!(g.up(0, t + ms(280)), Some(Gesture::DoubleTap));
        assert_eq!(g.next_deadline(), None);
    }

    #[test]
    fn two_slow_taps_are_two_taps() {
        let (mut g, t) = (Gestures::default(), Instant::now());
        g.down(0, ALL, t);
        g.up(0, t + ms(80));
        assert_eq!(g.down(0, ALL, t + ms(400)), Some(Gesture::Tap));
        assert_eq!(g.up(0, t + ms(480)), None);
        assert_eq!(g.expired(t + ms(730)), [(0, Gesture::Tap)]);
    }

    #[test]
    fn a_long_press_comes_one_time_while_the_key_is_down() {
        let (mut g, t) = (Gestures::default(), Instant::now());
        g.down(0, ALL, t);
        assert_eq!(g.next_deadline(), Some(t + LONG_PRESS));
        assert_eq!(g.expired(t + ms(500)), [(0, Gesture::LongPress)]);
        assert_eq!(g.expired(t + ms(900)), []);
        assert_eq!(g.up(0, t + ms(1000)), None);
        assert_eq!(g.next_deadline(), None);
    }

    #[test]
    fn keys_do_not_disturb_each_other() {
        let (mut g, t) = (Gestures::default(), Instant::now());
        g.down(0, ALL, t);
        g.down(1, ALL, t + ms(100));
        assert_eq!(g.up(1, t + ms(180)), None);
        assert_eq!(
            g.expired(t + ms(600)),
            [(0, Gesture::LongPress), (1, Gesture::Tap)]
        );
    }
}
