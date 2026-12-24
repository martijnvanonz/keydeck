//! Makes taps (one, two or three) and long presses from the down and up events of the keys.
//!
//! It has no clock of its own: the caller gives the time. So tests need no waiting.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use keydeck_device::ButtonId;
use serde::{Deserialize, Serialize};

/// A key that is down this long is a long press. It is reported while the key is still down.
pub const LONG_PRESS: Duration = Duration::from_millis(500);
/// The next push of a double or triple tap must start this soon after the one before ended.
pub const TAP_GAP: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gesture {
    Tap,
    DoubleTap,
    TripleTap,
    LongPress,
}

impl Gesture {
    fn taps(count: u8) -> Self {
        match count {
            0 | 1 => Self::Tap,
            2 => Self::DoubleTap,
            _ => Self::TripleTap,
        }
    }
}

/// The gestures that have an action on a key. The highest number of taps is reported at once on
/// release. A lower number must first wait for `TAP_GAP`, because one more tap can come.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Wanted {
    /// The highest number of taps with an action: 1 to 3. 0 is the same as 1.
    pub taps: u8,
    pub long_press: bool,
}

#[derive(Debug, Clone, Copy)]
enum State {
    Down {
        since: Instant,
        /// Includes this push.
        count: u8,
    },
    /// The long press is reported; the release does nothing.
    Held,
    /// `count` taps are done; maybe one more comes.
    Waiting { since: Instant, count: u8 },
}

#[derive(Debug, Default)]
pub struct Gestures {
    keys: BTreeMap<ButtonId, (State, Wanted)>,
}

impl Gestures {
    pub fn down(&mut self, key: ButtonId, wanted: Wanted, now: Instant) -> Option<Gesture> {
        let mut late = None;
        let count = match self.keys.get(&key) {
            Some((State::Waiting { since, count }, _)) if now - *since <= TAP_GAP => count + 1,
            // The time was over, but `expired` was not called yet.
            Some((State::Waiting { count, .. }, _)) => {
                late = Some(Gesture::taps(*count));
                1
            }
            _ => 1,
        };
        self.keys
            .insert(key, (State::Down { since: now, count }, wanted));
        late
    }

    pub fn up(&mut self, key: ButtonId, now: Instant) -> Option<Gesture> {
        let (state, wanted) = self.keys.remove(&key)?;
        let State::Down { since, count } = state else {
            return None;
        };
        if wanted.long_press && now - since >= LONG_PRESS {
            return Some(Gesture::LongPress);
        }
        if count < wanted.taps {
            self.keys
                .insert(key, (State::Waiting { since: now, count }, wanted));
            return None;
        }
        Some(Gesture::taps(count))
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
                if let State::Waiting { count, .. } = *state {
                    self.keys.remove(&id);
                    return Some((id, Gesture::taps(count)));
                }
                *state = State::Held;
                Some((id, Gesture::LongPress))
            })
            .collect()
    }

    /// The taps that only waited for one more tap. Use it when no more taps can come.
    pub fn finish_taps(&mut self) -> Vec<(ButtonId, Gesture)> {
        let mut done = Vec::new();
        self.keys.retain(|id, (state, _)| {
            if let State::Waiting { count, .. } = state {
                done.push((*id, Gesture::taps(*count)));
                return false;
            }
            true
        });
        done
    }

    /// Forgets all keys, for example when the keypad is disconnected or the page changes.
    pub fn clear(&mut self) {
        self.keys.clear();
    }
}

fn deadline((state, wanted): &(State, Wanted)) -> Option<Instant> {
    match state {
        State::Down { since, .. } if wanted.long_press => Some(*since + LONG_PRESS),
        State::Waiting { since, .. } => Some(*since + TAP_GAP),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Wanted = Wanted {
        taps: 2,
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
    fn a_triple_tap_makes_a_double_tap_wait() {
        let wanted = Wanted { taps: 3, ..ALL };
        let (mut g, t) = (Gestures::default(), Instant::now());
        g.down(0, wanted, t);
        assert_eq!(g.up(0, t + ms(80)), None);
        g.down(0, wanted, t + ms(200));
        assert_eq!(g.up(0, t + ms(280)), None);
        assert_eq!(g.expired(t + ms(530)), [(0, Gesture::DoubleTap)]);

        for n in 0..3 {
            g.down(0, wanted, t + ms(1000 + n * 200));
            let done = g.up(0, t + ms(1080 + n * 200));
            assert_eq!(done, (n == 2).then_some(Gesture::TripleTap));
        }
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
