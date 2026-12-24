//! All decisions of the engine, as a state machine: something happens, and it says what to do.
//!
//! It has no threads and no clock: the caller gives the time. So tests need no waiting.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use keydeck_device::{ButtonId, Event, Picture, Screen, SurfaceInfo};
use keydeck_render::{Rendered, Source};

use crate::config::{Actions, Config, Key};
use crate::gesture::{Gesture, Gestures, Wanted};
use crate::message::{FromModule, Instance, ListItem, ToModule};

/// The one clock of all animations. The keypad takes one update each 33 ms.
pub const TICK: Duration = Duration::from_millis(34);

#[derive(Debug)]
pub enum Input {
    Device(Event),
    Module(FromModule),
    /// The answer to `Output::Render`.
    Rendered {
        instance: Instance,
        version: u64,
        asked: Instant,
        rendered: Rendered,
    },
    Calm(bool),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    Show(ButtonId, Picture),
    Send {
        module: String,
        message: ToModule,
    },
    Render(Job),
    /// Only fills the cache, so there is no answer.
    Prepare(Job),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub instance: Instance,
    /// Counts up, so that an old picture never replaces a newer one.
    pub version: u64,
    /// When the module sent the picture.
    pub asked: Instant,
    pub source: Source,
    pub width: u16,
    pub height: u16,
}

/// The keys that the engine adds to a list. They belong to no module.
const BACK: Instance = Instance(u32::MAX);
const MORE: Instance = Instance(u32::MAX - 1);
const NO_MODULE: &str = "";
const BACK_PICTURE: &str = "<path d='M66 36 l-22 22 l22 22' fill='none' stroke='#9a9daa' stroke-width='7' stroke-linecap='round' stroke-linejoin='round'/>";
const MORE_PICTURE: &str = "<g fill='#e9eaee'><circle cx='36' cy='58' r='6.5'/><circle cx='58' cy='58' r='6.5'/><circle cx='80' cy='58' r='6.5'/></g>";

/// A list that a key opened over the page.
struct List {
    owner: Instance,
    items: Vec<Instance>,
    /// The part of a long list that is on the screen.
    part: usize,
}

struct Slot {
    key: Key,
    screen: Screen,
    /// The newest picture that is ready. It stays when the key is hidden, so that the key is
    /// not black when its page comes back.
    rendered: Option<Rendered>,
    /// The version of `rendered`.
    version: u64,
    /// When the first frame of an animation shows, counted from the start of the engine.
    begin: Duration,
}

impl Slot {
    /// A key that is not in the settings file.
    fn new(module: &str, item: ListItem, screen: Screen) -> Self {
        Self {
            key: Key {
                button: 0,
                module: module.into(),
                key_type: item.key_type,
                settings: item.settings,
                actions: Actions::default(),
            },
            screen,
            rendered: None,
            version: 0,
            begin: Duration::ZERO,
        }
    }
}

pub struct Core {
    slots: BTreeMap<Instance, Slot>,
    /// The instances of each page.
    pages: Vec<Vec<Instance>>,
    page: usize,
    list: Option<List>,
    next_instance: u32,
    /// The instance of each key on the screen. Empty while there is no keypad.
    visible: BTreeMap<ButtonId, Instance>,
    screens: Vec<(ButtonId, Screen)>,
    /// The buttons for the page before and the page after.
    page_buttons: [Option<ButtonId>; 2],
    /// What each key shows. The surface restores it after a lost connection.
    shown: BTreeMap<ButtonId, Picture>,
    /// The keys that are down, and who knows it.
    held: BTreeMap<ButtonId, Instance>,
    gestures: Gestures,
    connected: bool,
    /// The modules know all keys.
    announced: bool,
    calm: bool,
    versions: u64,
    /// All animations count from here, so equal animations move together.
    start: Instant,
    /// When the next animation frame is due. None when nothing moves.
    next_frame: Option<Instant>,
    black: BTreeMap<ButtonId, Picture>,
    out: Vec<Output>,
}

impl Core {
    pub fn new(config: Config, info: &SurfaceInfo, now: Instant) -> anyhow::Result<Self> {
        let mut slots = BTreeMap::new();
        let mut pages = Vec::new();
        for page in config.pages {
            let mut instances = Vec::new();
            for key in page.keys {
                let screen = info
                    .screen(key.button)
                    .ok_or_else(|| anyhow::anyhow!("button {} has no screen", key.button))?;
                let instance = Instance(slots.len() as u32);
                instances.push(instance);
                slots.insert(
                    instance,
                    Slot {
                        key,
                        screen,
                        rendered: None,
                        version: 0,
                        begin: Duration::ZERO,
                    },
                );
            }
            pages.push(instances);
        }
        anyhow::ensure!(!pages.is_empty(), "no pages");
        let black = info
            .screens()
            .map(|(id, s)| {
                let rgb = vec![0; usize::from(s.width) * usize::from(s.height) * 3];
                Ok((id, Picture::from_rgb(s.width, s.height, &rgb, 90)?))
            })
            .collect::<anyhow::Result<_>>()?;
        let next_instance = slots.len() as u32;
        let (_, screen) = info
            .screens()
            .next()
            .ok_or_else(|| anyhow::anyhow!("the device has no screens"))?;
        for instance in [BACK, MORE] {
            slots.insert(instance, Slot::new(NO_MODULE, ListItem::default(), screen));
        }
        let mut others = info.buttons.iter().filter(|b| b.screen.is_none());
        Ok(Self {
            slots,
            pages,
            page: 0,
            list: None,
            next_instance,
            visible: BTreeMap::new(),
            screens: info.screens().collect(),
            page_buttons: [others.next().map(|b| b.id), others.next().map(|b| b.id)],
            shown: BTreeMap::new(),
            held: BTreeMap::new(),
            gestures: Gestures::default(),
            connected: false,
            announced: false,
            calm: false,
            versions: 0,
            start: now,
            next_frame: None,
            black,
            out: Vec::new(),
        })
    }

    /// `now` is the time when the input came, not the time when the caller found it.
    pub fn handle(&mut self, input: Input, now: Instant) -> Vec<Output> {
        match input {
            Input::Device(event) => self.device(event, now),
            Input::Module(FromModule::SetPicture { instance, picture }) => {
                self.set_picture(instance, picture, now);
            }
            Input::Module(FromModule::Prepare { instance, picture }) => {
                if self.visible.values().any(|i| *i == instance) {
                    let job = self.job(instance, picture, now);
                    self.out.push(Output::Prepare(job));
                }
            }
            Input::Module(FromModule::OpenList { instance, items }) => {
                self.open_list(instance, items, now);
            }
            Input::Module(FromModule::CloseList { instance }) => {
                if self.list.as_ref().is_some_and(|l| l.owner == instance) {
                    self.change_view(now, |core| core.drop_list());
                }
            }
            Input::Rendered {
                instance,
                version,
                asked,
                rendered,
            } => {
                if let Some(slot) = self.slots.get_mut(&instance) {
                    if version > slot.version {
                        slot.version = version;
                        slot.begin = if rendered.restart {
                            // Not `now`: the module already counts while the frames are drawn.
                            on_tick(asked.saturating_duration_since(self.start))
                        } else {
                            Duration::ZERO
                        };
                        slot.rendered = Some(rendered);
                        self.paint(now);
                    }
                }
            }
            Input::Calm(calm) => {
                if calm != self.calm {
                    self.calm = calm;
                    self.paint(now);
                }
            }
        }
        std::mem::take(&mut self.out)
    }

    /// When the caller must call `tick`. None when nothing waits, so an idle program sleeps.
    pub fn next_deadline(&self) -> Option<Instant> {
        [self.gestures.next_deadline(), self.next_frame]
            .into_iter()
            .flatten()
            .min()
    }

    pub fn tick(&mut self, now: Instant) -> Vec<Output> {
        for (button, gesture) in self.gestures.expired(now) {
            self.gesture(button, gesture);
        }
        if self.next_frame.is_some_and(|t| now >= t) {
            self.paint(now);
        }
        std::mem::take(&mut self.out)
    }

    /// The last pictures, for the end of the program.
    pub fn all_black(&self) -> Vec<Output> {
        let show = |(id, picture): (&ButtonId, &Picture)| Output::Show(*id, picture.clone());
        self.black.iter().map(show).collect()
    }

    fn device(&mut self, event: Event, now: Instant) {
        match event {
            Event::Connected => {
                self.connected = true;
                if !std::mem::replace(&mut self.announced, true) {
                    self.announce();
                }
                self.appear(now);
            }
            Event::Disconnected => {
                self.connected = false;
                self.disappear();
            }
            Event::Down(button) if self.page_buttons.contains(&Some(button)) => {
                let count = self.pages.len();
                let step = if self.page_buttons[0] == Some(button) {
                    count - 1
                } else {
                    1
                };
                if self.connected && (count > 1 || self.list.is_some()) {
                    self.change_view(now, |core| {
                        core.drop_list();
                        core.page = (core.page + step) % count;
                    });
                }
            }
            Event::Down(button) => {
                let Some(&instance) = self.visible.get(&button) else {
                    return;
                };
                if instance == BACK {
                    return self.change_view(now, |core| core.drop_list());
                }
                if instance == MORE {
                    return self.change_view(now, |core| {
                        let parts = core.list_parts();
                        if let Some(list) = &mut core.list {
                            list.part = (list.part + 1) % parts;
                        }
                    });
                }
                let wanted = self
                    .slots
                    .get(&instance)
                    .map_or(Wanted::default(), |s| s.key.actions.wanted());
                let late = self.gestures.down(button, wanted, now);
                if let Some(gesture) = late {
                    self.gesture(button, gesture);
                }
                self.held.insert(button, instance);
                self.send(instance, ToModule::Down { instance });
            }
            Event::Up(button) => {
                // A key that was down when its page went away already got its `Up`.
                if let Some(instance) = self.held.remove(&button) {
                    self.send(instance, ToModule::Up { instance });
                    if let Some(gesture) = self.gestures.up(button, now) {
                        self.gesture(button, gesture);
                    }
                }
            }
        }
    }

    fn announce(&mut self) {
        for instance in self.pages.concat() {
            let key = &self.slots[&instance].key;
            let message = ToModule::Exists {
                instance,
                key_type: key.key_type.clone(),
                settings: key.settings.clone(),
            };
            self.send(instance, message);
        }
    }

    fn appear(&mut self, now: Instant) {
        // The device can say `Connected` two times.
        self.disappear();
        for (button, instance) in self.layout() {
            self.visible.insert(button, instance);
            let slot = &self.slots[&instance];
            if slot.key.module == NO_MODULE {
                if slot.rendered.is_none() {
                    let content = if instance == BACK {
                        BACK_PICTURE
                    } else {
                        MORE_PICTURE
                    };
                    self.render(instance, Source::svg(format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 116 116'><rect width='116' height='116' fill='#08080a'/><rect x='7' y='7' width='102' height='102' rx='15' fill='#17181e'/>{content}</svg>")), now);
                }
                continue;
            }
            let message = ToModule::Appeared {
                instance,
                key_type: slot.key.key_type.clone(),
                settings: slot.key.settings.clone(),
                width: slot.screen.width,
                height: slot.screen.height,
            };
            self.send(instance, message);
        }
        self.paint(now);
    }

    /// The keys that belong on the screen now: the list, or else the page.
    fn layout(&self) -> Vec<(ButtonId, Instance)> {
        let Some(list) = &self.list else {
            let button = |i: &Instance| (self.slots[i].key.button, *i);
            return self.pages[self.page].iter().map(button).collect();
        };
        let buttons: Vec<ButtonId> = self.screens.iter().map(|(id, _)| *id).collect();
        let part = list.items.chunks(self.list_room()).nth(list.part);
        let items = part.unwrap_or_default().iter().copied();
        let mut keys: Vec<_> = buttons.iter().copied().zip(items).collect();
        let mut last = buttons.iter().rev().copied();
        keys.extend(last.next().map(|b| (b, BACK)));
        if self.list_parts() > 1 {
            keys.extend(last.next().map(|b| (b, MORE)));
        }
        keys
    }

    /// How many items fit on the screen next to "back", and "more" when it is necessary.
    fn list_room(&self) -> usize {
        let items = self.list.as_ref().map_or(0, |l| l.items.len());
        let room = self.screens.len().saturating_sub(1);
        if items > room {
            room.saturating_sub(1)
        } else {
            room
        }
        .max(1)
    }

    fn list_parts(&self) -> usize {
        let items = self.list.as_ref().map_or(0, |l| l.items.len());
        items.div_ceil(self.list_room()).max(1)
    }

    fn open_list(&mut self, owner: Instance, items: Vec<ListItem>, now: Instant) {
        // The page of the key can be gone when the message comes.
        if self.list.is_some() || !self.visible.values().any(|i| *i == owner) {
            return;
        }
        let slot = &self.slots[&owner];
        let (module, screen) = (slot.key.module.clone(), slot.screen);
        let mut instances = Vec::new();
        for item in items {
            let instance = Instance(self.next_instance);
            self.next_instance += 1;
            self.slots
                .insert(instance, Slot::new(&module, item, screen));
            instances.push(instance);
        }
        self.change_view(now, |core| {
            core.list = Some(List {
                owner,
                items: instances,
                part: 0,
            });
        });
    }

    fn drop_list(&mut self) {
        for instance in self.list.take().into_iter().flat_map(|l| l.items) {
            self.slots.remove(&instance);
        }
    }

    /// Takes the keys away, makes the change, and shows the keys that belong on the screen then.
    fn change_view(&mut self, now: Instant, change: impl FnOnce(&mut Self)) {
        // A tap that still waited for one more tap is a real tap.
        for (button, gesture) in self.gestures.finish_taps() {
            self.gesture(button, gesture);
        }
        self.disappear();
        change(self);
        if self.connected {
            self.appear(now);
        }
    }

    fn disappear(&mut self) {
        self.gestures.clear();
        self.next_frame = None;
        for instance in std::mem::take(&mut self.held).into_values() {
            self.send(instance, ToModule::Up { instance });
        }
        for instance in std::mem::take(&mut self.visible).into_values() {
            self.send(instance, ToModule::Disappeared { instance });
        }
    }

    fn set_picture(&mut self, instance: Instance, source: Source, now: Instant) {
        // A hidden key keeps its picture for later. The key of a closed list is really gone.
        if !self.slots.contains_key(&instance) {
            return;
        }
        self.render(instance, source, now);
    }

    fn render(&mut self, instance: Instance, source: Source, now: Instant) {
        let job = self.job(instance, source, now);
        self.out.push(Output::Render(job));
    }

    fn job(&mut self, instance: Instance, source: Source, now: Instant) -> Job {
        self.versions += 1;
        let screen = self.slots[&instance].screen;
        Job {
            instance,
            version: self.versions,
            asked: now,
            source,
            width: screen.width,
            height: screen.height,
        }
    }

    fn gesture(&mut self, button: ButtonId, gesture: Gesture) {
        let Some(&instance) = self.visible.get(&button) else {
            return;
        };
        let action = self.slots[&instance].key.actions.get(gesture).cloned();
        self.send(
            instance,
            ToModule::Gesture {
                instance,
                gesture,
                action,
            },
        );
    }

    fn send(&mut self, instance: Instance, message: ToModule) {
        let slot = self.slots.get(&instance);
        if let Some(slot) = slot.filter(|s| s.key.module != NO_MODULE) {
            self.out.push(Output::Send {
                module: slot.key.module.clone(),
                message,
            });
        }
    }

    /// Shows the keys that changed, and finds the time of the next frame.
    fn paint(&mut self, now: Instant) {
        self.next_frame = None;
        if !self.connected {
            return;
        }
        let time = now.saturating_duration_since(self.start);
        let mut next: Option<Duration> = None;
        for (button, _) in &self.screens {
            let slot = self.visible.get(button).map(|i| &self.slots[i]);
            let rendered = slot.and_then(|s| s.rendered.as_ref());
            let begin = slot.map_or(Duration::ZERO, |s| s.begin);
            let picture = match rendered {
                None => &self.black[button],
                Some(r) if self.calm => r.calm.as_ref().unwrap_or(&r.frames[0].0),
                Some(r) if r.frames.len() == 1 => &r.frames[0].0,
                Some(r) => {
                    let (picture, change) = frame_at(&r.frames, time.saturating_sub(begin));
                    let change = change + begin;
                    next = Some(next.map_or(change, |n| n.min(change)));
                    picture
                }
            };
            if self.shown.get(button) != Some(picture) {
                self.shown.insert(*button, picture.clone());
                self.out.push(Output::Show(*button, picture.clone()));
            }
        }
        self.next_frame = next.map(|change| self.start + on_tick(change.max(time)));
    }
}

/// The frame at this time, and the time when it ends.
fn frame_at(frames: &[(Picture, Duration)], time: Duration) -> (&Picture, Duration) {
    let total: Duration = frames.iter().map(|f| f.1).sum();
    let into = Duration::from_nanos((time.as_nanos() % total.as_nanos().max(1)) as u64);
    let mut end = Duration::ZERO;
    for (picture, length) in frames {
        end += *length;
        if into < end {
            return (picture, time + (end - into));
        }
    }
    (&frames[0].0, time + TICK)
}

/// The first tick at or after this time. All keys change on a tick, so they share one update.
fn on_tick(time: Duration) -> Duration {
    let ticks = time.as_nanos().div_ceil(TICK.as_nanos());
    TICK * ticks as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use keydeck_device::mx_keypad;

    const CONFIG: &str = r#"
        [[pages]]
        [[pages.keys]]
        key = 1
        type = "test.a"
        [[pages.keys]]
        key = 2
        type = "test.b"
        tap = "one"
        double_tap = "two"
        [[pages]]
        [[pages.keys]]
        key = 1
        type = "test.c"
    "#;
    const A: Instance = Instance(0);
    const B: Instance = Instance(1);
    const C: Instance = Instance(2);
    const PREVIOUS: ButtonId = 9;
    const NEXT: ButtonId = 10;

    struct Test {
        core: Core,
        start: Instant,
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn picture(n: u8) -> Picture {
        Picture::from_jpeg(vec![n])
    }

    fn still(n: u8) -> Rendered {
        Rendered {
            frames: vec![(picture(n), Duration::ZERO)],
            calm: None,
            restart: false,
        }
    }

    impl Test {
        fn new() -> Self {
            let config = Config::parse(CONFIG, &["test.a", "test.b", "test.c"], 9).unwrap();
            let start = Instant::now();
            let core = Core::new(config, &mx_keypad::info(), start).unwrap();
            Self { core, start }
        }

        fn connected() -> Self {
            let mut t = Self::new();
            t.device(0, Event::Connected);
            t
        }

        fn input(&mut self, at: u64, input: Input) -> Vec<Output> {
            self.core.handle(input, self.start + ms(at))
        }

        fn device(&mut self, at: u64, event: Event) -> Vec<Output> {
            self.input(at, Input::Device(event))
        }

        fn rendered(&mut self, at: u64, i: Instance, version: u64, r: Rendered) -> Vec<Output> {
            let input = Input::Rendered {
                instance: i,
                version,
                asked: self.start + ms(at),
                rendered: r,
            };
            self.input(at, input)
        }

        fn set_picture(&mut self, instance: Instance) -> Vec<Output> {
            let picture = Source::svg("<svg/>");
            self.input(
                1,
                Input::Module(FromModule::SetPicture { instance, picture }),
            )
        }
    }

    fn sent(outputs: &[Output]) -> Vec<ToModule> {
        let message = |o: &Output| match o {
            Output::Send { message, .. } => Some(message.clone()),
            _ => None,
        };
        outputs.iter().filter_map(message).collect()
    }

    fn shown(outputs: &[Output]) -> Vec<(ButtonId, Picture)> {
        let show = |o: &Output| match o {
            Output::Show(id, picture) => Some((*id, picture.clone())),
            _ => None,
        };
        outputs.iter().filter_map(show).collect()
    }

    fn appeared(outputs: &[Output]) -> Vec<Instance> {
        let instance = |m: ToModule| match m {
            ToModule::Appeared { instance, .. } => Some(instance),
            _ => None,
        };
        sent(outputs).into_iter().filter_map(instance).collect()
    }

    fn gesture(instance: Instance, gesture: Gesture, action: Option<&str>) -> ToModule {
        ToModule::Gesture {
            instance,
            gesture,
            action: action.map(Into::into),
        }
    }

    #[test]
    fn the_first_page_appears_when_the_keypad_is_there() {
        let mut t = Test::new();
        assert_eq!(t.core.next_deadline(), None);
        let out = t.device(0, Event::Connected);
        assert_eq!(appeared(&out), [A, B]);
        assert_eq!(shown(&out).len(), 9, "all keys start black");
    }

    #[test]
    fn the_page_buttons_go_around() {
        let mut t = Test::connected();
        let out = t.device(1, Event::Down(NEXT));
        let gone = |instance| ToModule::Disappeared { instance };
        assert_eq!(sent(&out)[..2], [gone(A), gone(B)]);
        assert_eq!(appeared(&out), [C]);
        assert_eq!(appeared(&t.device(2, Event::Down(NEXT))), [A, B]);
        assert_eq!(appeared(&t.device(3, Event::Down(PREVIOUS))), [C]);
    }

    #[test]
    fn a_page_change_clears_the_keys_and_a_known_picture_comes_back_at_once() {
        let mut t = Test::connected();
        t.rendered(1, A, 1, still(1));
        t.rendered(1, B, 2, still(2));
        let black = t.core.black[&0].clone();
        let out = t.device(2, Event::Down(NEXT));
        assert_eq!(shown(&out), [(0, black.clone()), (1, black)]);
        let out = t.device(3, Event::Down(PREVIOUS));
        assert_eq!(shown(&out), [(0, picture(1)), (1, picture(2))]);
    }

    #[test]
    fn a_hidden_key_gets_ready_but_never_paints() {
        let mut t = Test::connected();
        assert!(matches!(t.set_picture(C)[..], [Output::Render(_)]));
        assert_eq!(t.rendered(2, C, 1, still(3)), []);
        // The page is complete at once when it opens.
        assert!(shown(&t.device(3, Event::Down(NEXT))).contains(&(0, picture(3))));
        assert_eq!(t.set_picture(Instance(99)), []);
    }

    #[test]
    fn only_a_newer_and_different_picture_is_sent() {
        let mut t = Test::connected();
        assert_eq!(shown(&t.rendered(1, A, 5, still(1))), [(0, picture(1))]);
        assert_eq!(t.rendered(2, A, 4, still(2)), []);
        assert_eq!(t.rendered(3, A, 6, still(1)), []);
    }

    #[test]
    fn gestures_carry_the_action_of_the_settings() {
        let mut t = Test::connected();
        t.device(0, Event::Down(1));
        assert_eq!(
            sent(&t.device(80, Event::Up(1))),
            [ToModule::Up { instance: B }]
        );
        assert_eq!(t.core.next_deadline(), Some(t.start + ms(330)));
        let out = t.core.tick(t.start + ms(330));
        assert_eq!(sent(&out), [gesture(B, Gesture::Tap, Some("one"))]);

        t.device(1000, Event::Down(0));
        let out = t.device(1080, Event::Up(0));
        let expected = [ToModule::Up { instance: A }, gesture(A, Gesture::Tap, None)];
        assert_eq!(sent(&out), expected);
    }

    #[test]
    fn a_held_key_is_released_without_a_tap_when_its_page_or_the_keypad_goes() {
        for event in [Event::Down(NEXT), Event::Disconnected] {
            let mut t = Test::connected();
            t.device(1, Event::Down(0));
            let out = t.device(2, event);
            assert_eq!(sent(&out)[0], ToModule::Up { instance: A });
            assert_eq!(t.device(3, Event::Up(0)), []);
            assert_eq!(t.core.next_deadline(), None);
        }
    }

    #[test]
    fn a_tap_just_before_the_page_button_is_not_lost() {
        let mut t = Test::connected();
        t.device(0, Event::Down(1));
        t.device(80, Event::Up(1));
        t.device(90, Event::Down(0));
        let out = sent(&t.device(150, Event::Down(NEXT)));
        assert_eq!(out[0], gesture(B, Gesture::Tap, Some("one")));
        let gestures = |m: &&ToModule| matches!(m, ToModule::Gesture { .. });
        assert_eq!(
            out.iter().filter(gestures).count(),
            1,
            "the held key is no tap"
        );
    }

    fn open(t: &mut Test, count: usize) -> Vec<Output> {
        let items = vec![ListItem::default(); count];
        t.input(
            1,
            Input::Module(FromModule::OpenList { instance: A, items }),
        )
    }

    fn items(outputs: &[Output]) -> Vec<u32> {
        appeared(outputs).into_iter().map(|i| i.0).collect()
    }

    #[test]
    fn a_short_list_has_a_back_key() {
        let mut t = Test::connected();
        let out = open(&mut t, 8);
        assert_eq!(sent(&out)[0], ToModule::Disappeared { instance: A });
        assert_eq!(items(&out), (3..11).collect::<Vec<_>>());
        assert_eq!(t.core.visible[&8], BACK);
        let out = t.device(2, Event::Down(8));
        assert_eq!(appeared(&out), [A, B]);
        assert_eq!(t.device(3, Event::Up(8)), [], "the release does nothing");
        assert_eq!(t.core.slots.len(), 5, "the items are forgotten");
    }

    #[test]
    fn a_long_list_goes_around_with_the_more_key() {
        let mut t = Test::connected();
        assert_eq!(items(&open(&mut t, 9)), (3..10).collect::<Vec<_>>());
        assert_eq!(t.core.visible[&7], MORE);
        assert_eq!(items(&t.device(2, Event::Down(7))), [10, 11]);
        assert_eq!(items(&t.device(3, Event::Down(7))).len(), 7);
    }

    #[test]
    fn a_list_closes_from_its_module_or_with_a_page_button() {
        let mut t = Test::connected();
        open(&mut t, 2);
        let wrong = Input::Module(FromModule::CloseList { instance: B });
        assert_eq!(t.input(2, wrong), []);
        let close = Input::Module(FromModule::CloseList { instance: A });
        assert_eq!(appeared(&t.input(3, close)), [A, B]);

        open(&mut t, 2);
        assert_eq!(appeared(&t.device(4, Event::Down(NEXT))), [C]);
        assert_eq!(open(&mut t, 2), [], "a hidden key opens nothing");
    }

    #[test]
    fn a_list_survives_a_lost_connection() {
        let mut t = Test::connected();
        open(&mut t, 2);
        t.device(2, Event::Disconnected);
        assert_eq!(items(&t.device(3, Event::Connected)), [3, 4]);
    }

    fn animation(calm: Option<Picture>) -> Rendered {
        Rendered {
            frames: vec![(picture(1), ms(100)), (picture(2), ms(100))],
            calm,
            restart: false,
        }
    }

    #[test]
    fn an_animation_moves_on_the_ticks_of_one_clock() {
        let mut t = Test::connected();
        assert_eq!(
            shown(&t.rendered(0, A, 1, animation(None))),
            [(0, picture(1))]
        );
        // Another key joins later, and still changes at the same moment.
        t.rendered(50, B, 2, animation(None));
        let next = t.core.next_deadline().unwrap();
        assert_eq!(next, t.start + TICK * 3);
        let out = t.core.tick(next);
        assert_eq!(shown(&out), [(0, picture(2)), (1, picture(2))]);
        let next = t.core.next_deadline().unwrap();
        assert_eq!(next, t.start + TICK * 6);
        assert_eq!(
            shown(&t.core.tick(next)),
            [(0, picture(1)), (1, picture(1))]
        );
    }

    #[test]
    fn fast_frames_never_go_over_the_speed_of_the_keypad() {
        let mut t = Test::connected();
        let frames = (0..50).map(|n| (picture(n), ms(1))).collect();
        t.rendered(
            0,
            A,
            1,
            Rendered {
                frames,
                calm: None,
                restart: false,
            },
        );
        let mut before = t.start;
        for _ in 0..20 {
            let next = t.core.next_deadline().unwrap();
            assert!(next - before >= TICK);
            t.core.tick(next);
            before = next;
        }
    }

    #[test]
    fn an_animation_can_begin_at_its_first_frame() {
        let mut t = Test::connected();
        let r = Rendered {
            restart: true,
            ..animation(None)
        };
        // The shared clock would show the second frame here.
        assert_eq!(shown(&t.rendered(120, A, 1, r)), [(0, picture(1))]);
        // It begins on tick 4 and the frame is 100 ms, so the next one is on tick 7.
        assert_eq!(t.core.next_deadline(), Some(t.start + TICK * 7));
        assert_eq!(shown(&t.core.tick(t.start + TICK * 7)), [(0, picture(2))]);
    }

    #[test]
    fn a_slow_drawing_does_not_delay_an_animation() {
        let mut t = Test::connected();
        let input = Input::Rendered {
            instance: A,
            version: 1,
            asked: t.start + ms(30),
            rendered: Rendered {
                restart: true,
                ..animation(None)
            },
        };
        // It began on tick 1, so the first frame of 100 ms is over when the drawing is ready.
        assert_eq!(shown(&t.input(150, input)), [(0, picture(2))]);
    }

    #[test]
    fn the_clock_stops_when_nothing_moves() {
        let mut t = Test::connected();
        t.rendered(0, A, 1, animation(None));
        assert!(t.core.next_deadline().is_some());
        t.device(1, Event::Down(NEXT));
        assert_eq!(t.core.next_deadline(), None);
        t.device(2, Event::Down(NEXT));
        assert!(t.core.next_deadline().is_some());
        t.device(3, Event::Disconnected);
        assert_eq!(t.core.next_deadline(), None);
    }

    #[test]
    fn calm_mode_shows_the_calm_picture_or_else_the_first_frame() {
        let mut t = Test::connected();
        t.rendered(0, A, 1, animation(Some(picture(9))));
        t.rendered(0, B, 2, animation(None));
        t.core.tick(t.start + TICK * 3);
        let out = t.input(110, Input::Calm(true));
        assert_eq!(shown(&out), [(0, picture(9)), (1, picture(1))]);
        assert_eq!(t.core.next_deadline(), None);
        t.input(120, Input::Calm(false));
        assert!(t.core.next_deadline().is_some());
    }

    #[test]
    fn a_reconnect_sends_no_picture_again() {
        let mut t = Test::connected();
        t.rendered(1, A, 1, still(1));
        t.device(2, Event::Disconnected);
        let out = t.device(3, Event::Connected);
        assert_eq!(appeared(&out), [A, B]);
        assert_eq!(shown(&out), []);
    }
}
