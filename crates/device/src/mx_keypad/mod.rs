//! The driver of the Logitech MX Creative Keypad (USB 046d:c354).
//!
//! One thread owns the device. It collects the keys that changed and sends them in one update.
//! The screen takes one update each 33 ms; the number of keys in it does not matter. Faster
//! updates are lost, so the thread waits, and sends a lost picture again. When the connection is lost, it tries again each second and
//! restores the pictures.

mod protocol;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use hidapi::{HidApi, HidDevice};
use protocol::{Features, Message};

use crate::{Button, ButtonId, Event, Picture, Screen, Stats, Surface, SurfaceInfo};

const ANSWER_TIMEOUT: Duration = Duration::from_millis(500);
/// The keypad gives up on us after `KEEP_ALIVE_MS`. We tell it earlier that we are there.
const KEEP_ALIVE_MS: u16 = 10_000;
const KEEP_ALIVE_EACH: Duration = Duration::from_secs(3);
/// The time between two updates.
const UPDATE_EACH: Duration = Duration::from_millis(34);
const RECONNECT: Duration = Duration::from_secs(1);
/// How long the thread waits for the keypad before it looks for new pictures.
const IDLE_WAIT_MS: i32 = 15;
const BUSY_WAIT_MS: i32 = 2;
/// When this many updates in a row get no answer, the connection is seen as lost.
const MAX_LOST: u32 = 4;
/// When the screen does not show an update this many times in a row, the driver gives up on it.
const MAX_REPEAT: u32 = 30;
/// When the owner drops the surface, the last pictures get this much time.
const CLOSE_TIME: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Access {
    /// Other programs can also use the keypad.
    #[default]
    Shared,
    /// Asks macOS to keep other programs away from the keypad.
    Exclusive,
}

pub fn info() -> SurfaceInfo {
    let mut buttons: Vec<Button> = (0..9u8)
        .map(|id| {
            let (row, column) = (id / 3, id % 3);
            Button {
                id,
                row,
                column,
                screen: Some(Screen {
                    width: 118,
                    height: 118,
                    x: 23 + u16::from(column) * 158,
                    y: 6 + u16::from(row) * 158,
                }),
            }
        })
        .collect();
    for (_, id) in protocol::PAGE_BUTTONS {
        buttons.push(Button {
            id,
            row: 3,
            column: id - 9,
            screen: None,
        });
    }
    SurfaceInfo {
        name: "MX Creative Keypad".into(),
        panel_width: 480,
        panel_height: 480,
        buttons,
    }
}

enum Command {
    Show(ButtonId, Picture),
    Brightness(u8),
}

pub struct MxKeypad {
    info: SurfaceInfo,
    commands: Option<Sender<Command>>,
    events: Option<Receiver<Event>>,
    stats: Arc<Mutex<Stats>>,
    thread: Option<JoinHandle<()>>,
}

impl MxKeypad {
    /// Starts the driver. It does not fail when no keypad is there: `Event::Connected` comes when it is ready.
    pub fn start(access: Access) -> anyhow::Result<Self> {
        let info = info();
        let (command_tx, command_rx) = channel();
        let (event_tx, event_rx) = channel();
        let stats = Arc::new(Mutex::new(Stats::default()));
        let mut worker = Worker {
            info: info.clone(),
            commands: command_rx,
            events: event_tx,
            stats: stats.clone(),
            wanted: BTreeMap::new(),
            queue: VecDeque::new(),
            brightness: None,
            keys: BTreeSet::new(),
            page_buttons: BTreeSet::new(),
        };
        let thread = std::thread::Builder::new()
            .name("mx-keypad".into())
            .spawn(move || worker.run(access))?;
        Ok(Self {
            info,
            commands: Some(command_tx),
            events: Some(event_rx),
            stats,
            thread: Some(thread),
        })
    }

    fn command(&self, command: Command) {
        if let Some(tx) = &self.commands {
            let _ = tx.send(command);
        }
    }
}

impl Surface for MxKeypad {
    fn info(&self) -> &SurfaceInfo {
        &self.info
    }

    fn show(&self, button: ButtonId, picture: Picture) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.info.screen(button).is_some(),
            "button {button} has no screen"
        );
        anyhow::ensure!(
            (1..=protocol::MAX_PICTURE).contains(&picture.jpeg().len()),
            "a picture of {} bytes is not possible",
            picture.jpeg().len()
        );
        self.command(Command::Show(button, picture));
        Ok(())
    }

    fn set_brightness(&self, percent: u8) {
        self.command(Command::Brightness(percent));
    }

    fn take_events(&mut self) -> Option<Receiver<Event>> {
        self.events.take()
    }

    fn stats(&self) -> Stats {
        *self.stats.lock().unwrap()
    }
}

/// The thread sends the pictures that still wait, and then it stops.
impl Drop for MxKeypad {
    fn drop(&mut self) {
        self.commands = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// An update that waits for its answers.
struct Update {
    start: Instant,
    ids: Vec<ButtonId>,
    packets: u8,
    answered: u8,
    shown: usize,
}

struct Worker {
    info: SurfaceInfo,
    commands: Receiver<Command>,
    events: Sender<Event>,
    stats: Arc<Mutex<Stats>>,
    /// The newest picture of each key. It stays here, to restore it after a lost connection.
    wanted: BTreeMap<ButtonId, Picture>,
    /// The keys whose newest picture is not sent yet, each key one time.
    queue: VecDeque<ButtonId>,
    brightness: Option<u8>,
    /// The buttons that are down.
    keys: BTreeSet<ButtonId>,
    page_buttons: BTreeSet<ButtonId>,
}

/// The owner dropped the surface.
struct Closed;

impl Worker {
    fn run(&mut self, access: Access) {
        let mut reported = false;
        loop {
            match connect(access) {
                Ok((device, features)) => {
                    reported = false;
                    log::info!("keypad connected, {features:?}");
                    match self.serve(&device, features) {
                        Ok(Closed) => return,
                        Err(e) => log::warn!("keypad connection lost: {e:#}"),
                    }
                    self.disconnected();
                }
                Err(e) if !reported => {
                    log::warn!("no keypad: {e:#}");
                    reported = true;
                }
                Err(_) => {}
            }
            // Keep the newest pictures until the keypad is back.
            let until = Instant::now() + RECONNECT;
            loop {
                match self
                    .commands
                    .recv_timeout(until.saturating_duration_since(Instant::now()))
                {
                    Ok(command) => self.store(command),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    }

    /// `Disconnected` comes first: a key that was held must not look like a finished tap.
    fn disconnected(&mut self) {
        let _ = self.events.send(Event::Disconnected);
        // Nobody tells us later that these came up.
        report(&self.events, &mut self.keys, vec![]);
        report(&self.events, &mut self.page_buttons, vec![]);
    }

    fn store(&mut self, command: Command) {
        match command {
            Command::Show(id, picture) => {
                self.wanted.insert(id, picture);
                if self.queue.contains(&id) {
                    self.stats.lock().unwrap().skipped += 1;
                } else {
                    self.queue.push_back(id);
                }
            }
            Command::Brightness(percent) => self.brightness = Some(percent),
        }
    }

    fn serve(&mut self, device: &HidDevice, features: Features) -> anyhow::Result<Closed> {
        self.queue = self.wanted.keys().copied().collect();
        let mut sent_brightness = None;
        let mut in_flight: Option<Update> = None;
        let mut last_update: Option<Instant> = None;
        let mut lost = 0;
        let mut alive: Option<Instant> = None;
        let mut repeats = 0;
        let mut closing: Option<Instant> = None;
        let mut clock = Clock::new();
        let mut buffer = [0u8; 64];
        let _ = self.events.send(Event::Connected);

        loop {
            loop {
                match self.commands.try_recv() {
                    Ok(command) => self.store(command),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        closing.get_or_insert_with(Instant::now);
                        break;
                    }
                }
            }

            anyhow::ensure!(!clock.slept(), "the Mac was asleep");

            if alive.is_none_or(|t| t.elapsed() > KEEP_ALIVE_EACH) {
                write(device, &protocol::keep_alive(features, KEEP_ALIVE_MS))?;
                alive = Some(Instant::now());
            }

            if self.brightness != sent_brightness {
                if let Some(percent) = self.brightness {
                    write(device, &protocol::brightness(features, percent))?;
                }
                sent_brightness = self.brightness;
            }

            if closing.is_some_and(|t| t.elapsed() > CLOSE_TIME) {
                log::warn!("closed before all pictures were shown");
                return Ok(Closed);
            }
            if let Some(update) = in_flight.take_if(|u| u.start.elapsed() > ANSWER_TIMEOUT) {
                lost += 1;
                log::debug!("no answer to an update");
                anyhow::ensure!(lost < MAX_LOST, "the keypad does not answer");
                self.again(update.ids);
            }
            let pause =
                last_update.map_or(Duration::ZERO, |t| UPDATE_EACH.saturating_sub(t.elapsed()));
            if in_flight.is_none() && !self.queue.is_empty() && pause.is_zero() {
                let ids = self.next_update();
                let pictures: Vec<_> = ids
                    .iter()
                    .filter_map(|id| Some((self.info.screen(*id)?, self.wanted.get(id)?.jpeg())))
                    .collect();
                let start = Instant::now();
                let packets = protocol::images(features, &pictures)?;
                for packet in &packets {
                    write(device, packet)?;
                }
                last_update = Some(start);
                in_flight = Some(Update {
                    start,
                    ids,
                    packets: packets.len() as u8,
                    answered: 0,
                    shown: 0,
                });
            } else if closing.is_some() && in_flight.is_none() && self.queue.is_empty() {
                return Ok(Closed);
            }

            let wait = if in_flight.is_some() {
                BUSY_WAIT_MS
            } else if self.queue.is_empty() {
                IDLE_WAIT_MS
            } else {
                (pause.as_millis() as i32 + 1).min(IDLE_WAIT_MS)
            };
            let n = device.read_timeout(&mut buffer, wait)?;
            if n == 0 {
                continue;
            }
            log::trace!("in {:02x?}", &buffer[..n]);
            match protocol::parse(features, &buffer[..n]) {
                Message::Keys(down) => report(&self.events, &mut self.keys, down),
                Message::PageButtons(down) => report(&self.events, &mut self.page_buttons, down),
                Message::Shown { packet, pictures } => {
                    let Some(update) = in_flight.as_mut() else {
                        continue;
                    };
                    if packet != update.answered + 1 {
                        continue; // A late answer to an update before this one.
                    }
                    update.answered = packet;
                    update.shown += usize::from(pictures);
                    if packet < update.packets {
                        continue;
                    }
                    let Some(update) = in_flight.take() else {
                        continue;
                    };
                    lost = 0;
                    let count = update.ids.len() as u64;
                    if update.shown == update.ids.len() {
                        repeats = 0;
                        let mut stats = self.stats.lock().unwrap();
                        stats.updates += 1;
                        stats.shown += count;
                        stats.confirm_micros += update.start.elapsed().as_micros() as u64;
                    } else if repeats < MAX_REPEAT {
                        repeats += 1;
                        log::debug!("the screen showed {} of {count} pictures", update.shown);
                        self.again(update.ids);
                    } else {
                        repeats = 0;
                        log::warn!(
                            "the screen does not show the pictures of keys {:?}",
                            update.ids
                        );
                        self.stats.lock().unwrap().failed += count;
                    }
                }
                Message::DisplayState(state) => {
                    log::debug!("display state {state:#04x}");
                    if state == protocol::DISPLAY_ACTIVE {
                        self.show_all_again();
                    }
                }
                Message::Refused {
                    feature,
                    function,
                    code,
                } => {
                    log::warn!(
                        "the keypad refused feature {feature} function {function}: error {code}"
                    );
                    if protocol::is_image_request(features, feature, function) {
                        // Not again: the same picture gets the same answer.
                        if let Some(Update { ids, .. }) = in_flight.take() {
                            self.stats.lock().unwrap().failed += ids.len() as u64;
                        }
                    }
                }
                Message::Answer { .. } | Message::Other => {}
            }
        }
    }

    /// After power on, the keypad shows its own screen first. Pictures that came before the
    /// display became active are gone, also when the keypad confirmed them.
    fn show_all_again(&mut self) {
        self.queue = self.wanted.keys().copied().collect();
    }

    /// Takes the keys for one update from the queue: as many as fit.
    fn next_update(&mut self) -> Vec<ButtonId> {
        let mut room = protocol::MAX_PICTURE;
        let mut ids = Vec::new();
        while let Some(&id) = self.queue.front() {
            let need = self.wanted.get(&id).map_or(0, |p| protocol::room(p.jpeg()));
            if !ids.is_empty() && need > room {
                break;
            }
            room = room.saturating_sub(need);
            ids.push(id);
            self.queue.pop_front();
        }
        ids
    }

    /// Puts pictures that the screen did not show back in the queue.
    fn again(&mut self, ids: Vec<ButtonId>) {
        self.stats.lock().unwrap().repeated += ids.len() as u64;
        for id in ids.into_iter().rev() {
            if !self.queue.contains(&id) {
                self.queue.push_front(id);
            }
        }
    }
}

/// Compares the buttons that are down now with those before, and reports the changes.
fn report(events: &Sender<Event>, before: &mut BTreeSet<ButtonId>, down: Vec<ButtonId>) {
    let now: BTreeSet<ButtonId> = down.into_iter().collect();
    for &id in before.difference(&now) {
        let _ = events.send(Event::Up(id));
    }
    for &id in now.difference(before) {
        let _ = events.send(Event::Down(id));
    }
    *before = now;
}

/// Sees that the Mac slept: `Instant` stops during sleep on macOS, `SystemTime` does not.
struct Clock(Instant, SystemTime);

impl Clock {
    fn new() -> Self {
        Self(Instant::now(), SystemTime::now())
    }

    fn slept(&mut self) -> bool {
        let before = std::mem::replace(self, Self::new());
        let wall = self.1.duration_since(before.1).unwrap_or_default();
        wall > self.0.duration_since(before.0) + Duration::from_secs(5)
    }
}

fn write(device: &HidDevice, packet: &[u8]) -> anyhow::Result<()> {
    device.write(packet).context("write to the keypad")?;
    Ok(())
}

fn connect(access: Access) -> anyhow::Result<(HidDevice, Features)> {
    let api = HidApi::new()?;
    #[cfg(target_os = "macos")]
    api.set_open_exclusive(access == Access::Exclusive);
    let device = api
        .open(protocol::VENDOR_ID, protocol::PRODUCT_ID)
        .context("open the keypad")?;
    let features = Features {
        display: find_feature(&device, protocol::FEATURE_DISPLAY)?,
        buttons: find_feature(&device, protocol::FEATURE_BUTTONS)?,
        brightness: find_feature(&device, protocol::FEATURE_BRIGHTNESS)?,
        keep_alive: find_feature(&device, protocol::FEATURE_KEEP_ALIVE)?,
    };
    for (control, _) in protocol::PAGE_BUTTONS {
        write(&device, &protocol::divert(features, control))?;
    }
    Ok((device, features))
}

fn find_feature(device: &HidDevice, id: u16) -> anyhow::Result<u8> {
    write(device, &protocol::find_feature(id))?;
    let until = Instant::now() + ANSWER_TIMEOUT;
    let mut buffer = [0u8; 64];
    while Instant::now() < until {
        let n = device.read_timeout(&mut buffer, 50)?;
        if let Some(index) = protocol::found_feature(id, &buffer[..n]) {
            anyhow::ensure!(index != 0, "the keypad has no feature {id:#06x}");
            return Ok(index);
        }
    }
    anyhow::bail!("no answer for feature {id:#06x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker() -> (Worker, Receiver<Event>) {
        let (events, event_rx) = channel();
        let worker = Worker {
            info: info(),
            commands: channel().1,
            events,
            stats: Arc::default(),
            wanted: BTreeMap::new(),
            queue: VecDeque::new(),
            brightness: None,
            keys: BTreeSet::new(),
            page_buttons: BTreeSet::new(),
        };
        (worker, event_rx)
    }

    #[test]
    fn reports_only_changes_and_releases_all_at_the_end() {
        let (tx, rx) = channel();
        let mut held = BTreeSet::new();
        report(&tx, &mut held, vec![1, 2]);
        report(&tx, &mut held, vec![2, 3]);
        report(&tx, &mut held, vec![]);
        use Event::{Down, Up};
        let events: Vec<Event> = rx.try_iter().collect();
        assert_eq!(events, [Down(1), Down(2), Up(1), Down(3), Up(2), Up(3)]);
    }

    #[test]
    fn all_pictures_are_sent_again_when_the_display_becomes_active() {
        let (mut worker, _) = worker();
        for id in [2, 5] {
            worker.store(Command::Show(id, Picture::from_jpeg(vec![id])));
        }
        assert_eq!(worker.next_update(), [2, 5]);
        assert_eq!(worker.next_update(), []);
        worker.store(Command::Show(5, Picture::from_jpeg(vec![9])));
        worker.show_all_again();
        assert_eq!(worker.next_update(), [2, 5]);
        assert_eq!(worker.next_update(), []);
    }

    #[test]
    fn a_held_key_comes_up_after_the_disconnect_and_not_before() {
        let (mut worker, rx) = worker();
        worker.keys.insert(4);
        worker.page_buttons.insert(9);
        worker.disconnected();
        let events: Vec<Event> = rx.try_iter().collect();
        assert_eq!(events, [Event::Disconnected, Event::Up(4), Event::Up(9)]);
        assert!(worker.keys.is_empty() && worker.page_buttons.is_empty());
    }
}
