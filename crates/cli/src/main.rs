//! `keydeck`: the program for the keypad, and commands to test the keypad.

mod deck;
mod mcp;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use keydeck_device::fake::FakeSurface;
use keydeck_device::mx_keypad::{Access, MxKeypad};
use keydeck_device::{Event, Picture, Surface};
use keydeck_engine::gesture::{Gesture, Gestures, Wanted};
use keydeck_engine::{Config, StartModule};
use keydeck_platform::load::CalmSwitch;
use keydeck_platform::lock::Lock;
use keydeck_platform::logi::LogiPause;
use keydeck_platform::menu::{self, Choice, Status};

const USAGE: &str = "\
keydeck run   [settings]   the real program; settings: ~/.config/keydeck/config.toml
keydeck app   [settings]   the same with an icon in the menu bar; scripts/install.sh starts this at login
keydeck pictures <folder> [settings]
                           saves a picture of each page, without a keypad
keydeck mcp   [settings]   lets an AI see and change the keys; Claude Code starts it
keydeck glow <colour>      a short glow around the iTerm window; the Claude keys use it

keydeck demo  [seconds]    colours on all keys; a push makes a key white
keydeck gestures [seconds] tap = blue, double = green, triple = orange, long = purple
keydeck speed [seconds]    measures how many pictures the keypad shows
keydeck idle  [seconds]    shows still pictures and measures the processor time
keydeck fake  <file.png>   draws the demo without a keypad

options: --exclusive   keep other programs away from the keypad
         --keep-logi   do not stop the Logi Plugin Service
         --calm        run: calm mode is always on
         --no-calm     run: calm mode is always off";

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let (options, args): (Vec<String>, Vec<String>) =
        std::env::args().skip(1).partition(|a| a.starts_with("--"));
    let command = args.first().map(String::as_str).unwrap_or("");
    if let Some(bad) = options
        .iter()
        .find(|o| !["--exclusive", "--keep-logi", "--calm", "--no-calm"].contains(&o.as_str()))
    {
        anyhow::bail!("unknown option {bad}\n\n{USAGE}");
    }
    let has = |name: &str| options.iter().any(|o| o == name);
    if command == "fake" {
        let path = args.get(1).context(USAGE)?;
        let (surface, handle) = FakeSurface::mx_keypad();
        rainbow(&surface)?;
        return handle.save_png(path);
    }
    if command == "glow" {
        let colour = args.get(1).context(USAGE)?;
        return keydeck_platform::glow::show(colour).map_err(anyhow::Error::msg);
    }
    if command == "run" || command == "app" {
        let path = settings_path(args.get(1))?;
        // None: the settings file decides.
        let calm = if has("--calm") {
            Some(true)
        } else {
            has("--no-calm").then_some(false)
        };
        let options = Options {
            access: access(has("--exclusive")),
            keep_logi: has("--keep-logi"),
            calm,
        };
        return if command == "app" {
            app(path, options)
        } else {
            let (orders, inbox) = channel();
            quit_on_signal(orders)?;
            run(&path, &options, &inbox, None)
        };
    }
    if command == "mcp" {
        return mcp::serve(&settings_path(args.get(1))?);
    }
    if command == "pictures" {
        return pictures(args.get(1).context(USAGE)?, &settings_path(args.get(2))?);
    }
    if !["demo", "gestures", "speed", "idle"].contains(&command) {
        println!("{USAGE}");
        return Ok(());
    }

    let seconds = args
        .get(1)
        .map_or(Ok(60), |s| s.parse())
        .context("seconds must be a number")?;
    let time = Duration::from_secs(seconds);
    let quit = Arc::new(AtomicBool::new(false));
    let flag = quit.clone();
    ctrlc::set_handler(move || flag.store(true, Ordering::Relaxed))?;

    let _lock = lock()?;
    // Dropped last, so that the Logi service starts after our program released the keypad.
    let _pause = if has("--keep-logi") {
        None
    } else {
        Some(LogiPause::start()?)
    };
    let mut keypad = MxKeypad::start(access(has("--exclusive")))?;
    let events = keypad.take_events().context("no events")?;
    wait_until_ready(&events)?;

    match command {
        "demo" => demo(&keypad, &events, time, &quit),
        "gestures" => gestures(&keypad, &events, time, &quit),
        "speed" => speed(&keypad, &events, time, &quit),
        _ => idle(&keypad, &events, time, &quit),
    }
}

fn settings_path(arg: Option<&String>) -> anyhow::Result<PathBuf> {
    if let Some(path) = arg {
        return Ok(path.into());
    }
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".config/keydeck/config.toml"))
}

fn load(path: &Path) -> anyhow::Result<(Config, Vec<StartModule>)> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read the settings file {}", path.display()))?;
    parse(&text).with_context(|| format!("the settings file {} has an error", path.display()))
}

fn parse(text: &str) -> anyhow::Result<(Config, Vec<StartModule>)> {
    let modules = keydeck_modules::all();
    let types: Vec<&str> = modules.iter().flat_map(|m| m.types).copied().collect();
    let keys = keydeck_device::mx_keypad::info().screens().count() as u8;
    Ok((Config::parse(text, &types, keys)?, modules))
}

/// When the settings file changed last.
fn changed(path: &Path) -> Option<SystemTime> {
    path.metadata().ok()?.modified().ok()
}

fn pictures(folder: &str, settings: &Path) -> anyhow::Result<()> {
    let (config, modules) = load(settings)?;
    let pages = config.pages.len();
    let (surface, keypad) = FakeSurface::mx_keypad();
    let next_page = 10;
    let engine = keydeck_engine::start(Box::new(surface), config, modules)?;
    std::fs::create_dir_all(folder)?;
    for page in 1..=pages {
        // The first page also loads the fonts.
        std::thread::sleep(Duration::from_secs(2));
        let path = Path::new(folder).join(format!("page-{page}.png"));
        keypad.save_png(&path)?;
        println!("{}", path.display());
        keypad.push(next_page);
    }
    engine.stop()
}

/// How often the load of the Mac is read, for calm mode.
const LOAD_EACH: Duration = Duration::from_secs(5);
/// How often the program looks if the settings file changed.
const LOOK_EACH: Duration = Duration::from_secs(1);

struct Options {
    access: Access,
    keep_logi: bool,
    /// None: the settings file decides.
    calm: Option<bool>,
}

fn access(exclusive: bool) -> Access {
    if exclusive {
        Access::Exclusive
    } else {
        Access::Shared
    }
}

fn lock() -> anyhow::Result<Lock> {
    Lock::take()?.context("another keydeck runs already; quit it first with its menu bar icon")
}

enum Order {
    LoadSettings,
    Quit,
}

fn quit_on_signal(orders: Sender<Order>) -> anyhow::Result<()> {
    Ok(ctrlc::set_handler(move || {
        let _ = orders.send(Order::Quit);
    })?)
}

/// The menu bar icon has the main thread, and the work runs in another one.
fn app(path: PathBuf, options: Options) -> anyhow::Result<()> {
    let (orders, inbox) = channel();
    quit_on_signal(orders.clone())?;
    let status = Status::default();
    let (settings, shown) = (path.clone(), status.clone());
    std::thread::spawn(move || {
        // One more thread, so that a panic also ends the program. macOS then starts it again.
        let work = std::thread::spawn(move || run(&path, &options, &inbox, Some(&shown)));
        let code = match work.join() {
            Ok(Ok(())) => 0,
            Ok(Err(e)) => {
                log::error!("{e:#}");
                1
            }
            Err(_) => 1,
        };
        std::process::exit(code);
    });
    menu::run(status, move |choice| match choice {
        Choice::OpenSettings => {
            let opened = Command::new("/usr/bin/open")
                .arg("-t")
                .arg(&settings)
                .status();
            if !opened.is_ok_and(|s| s.success()) {
                log::warn!("cannot open {}", settings.display());
            }
        }
        Choice::LoadSettings => drop(orders.send(Order::LoadSettings)),
        Choice::Quit => drop(orders.send(Order::Quit)),
    })
    .map_err(anyhow::Error::msg)
}

/// Runs until the order to quit. With a status line, a wrong settings file is only a message
/// there, and does not end the program.
fn run(
    path: &Path,
    options: &Options,
    orders: &Receiver<Order>,
    status: Option<&Status>,
) -> anyhow::Result<()> {
    let say = |text: String| {
        if let Some(status) = status {
            *status.lock().unwrap() = text;
        }
    };
    let wrong = |e: &anyhow::Error| {
        log::error!("the settings: {e:#}");
        let text = format!("The settings are wrong: {e:#}").replace('\n', " ");
        say(text.chars().take(160).collect());
    };
    let mut seen = changed(path);
    // Before anything touches the keypad: a wrong file must not stop the Logi service.
    let mut loaded = loop {
        match load(path) {
            Ok(loaded) => break loaded,
            Err(e) if status.is_none() => return Err(e),
            Err(e) => wrong(&e),
        }
        loop {
            match orders.recv_timeout(LOOK_EACH) {
                Err(RecvTimeoutError::Timeout) if changed(path) == seen => {}
                Err(RecvTimeoutError::Timeout) | Ok(Order::LoadSettings) => break,
                _ => return Ok(()),
            }
        }
        seen = changed(path);
    };
    let _lock = lock()?;
    // Dropped last, so that the Logi service starts after our program released the keypad.
    let _pause = (!options.keep_logi).then(LogiPause::start).transpose()?;
    loop {
        let (config, modules) = loaded;
        let watch_load = options.calm.is_none() && config.calm_when_busy;
        let keypad = MxKeypad::start(options.access)?;
        let engine = keydeck_engine::start(Box::new(keypad), config, modules)?;
        let mut switch = CalmSwitch::default();
        engine.set_calm(options.calm.unwrap_or(false));
        if keydeck_platform::media::allowed() {
            say("keydeck runs".into());
        } else {
            log::warn!("the media keys need the Accessibility permission of macOS");
            say("The media keys need the Accessibility permission".into());
        }
        let mut load_read: Option<Instant> = None;
        let next = loop {
            let read = watch_load && load_read.is_none_or(|t| t.elapsed() >= LOAD_EACH);
            let load_now = read.then(keydeck_platform::load::per_core).flatten();
            if read {
                load_read = Some(Instant::now());
            }
            if let Some(on) = load_now.and_then(|load| switch.update(load)) {
                log::info!("calm mode {}", if on { "on" } else { "off" });
                engine.set_calm(on);
            }
            match orders.recv_timeout(LOOK_EACH) {
                Ok(Order::LoadSettings) => {}
                Err(RecvTimeoutError::Timeout) if !engine.stopped() => {
                    if changed(path) == seen {
                        continue;
                    }
                }
                _ => break None,
            }
            seen = changed(path);
            match load(path) {
                Ok(loaded) => break Some(loaded),
                // The keypad goes on with the old settings.
                Err(e) => wrong(&e),
            }
        };
        engine.stop()?;
        match next {
            Some(next) => loaded = next,
            None => break,
        }
        log::info!("the settings are loaded again");
    }
    log::info!(
        "processor time: {:.1} s, and {:.1} s for the programs it started",
        cpu_time(),
        cpu_time_of(libc::RUSAGE_CHILDREN)
    );
    Ok(())
}

fn wait_until_ready(events: &Receiver<Event>) -> anyhow::Result<()> {
    let until = Instant::now() + Duration::from_secs(10);
    while let Ok(event) = events.recv_timeout(until.saturating_duration_since(Instant::now())) {
        if event == Event::Connected {
            return Ok(());
        }
    }
    anyhow::bail!("the keypad did not answer in 10 seconds")
}

/// Hands over each event until the time is over or the user stops the program.
fn watch(events: &Receiver<Event>, time: Duration, quit: &AtomicBool, mut each: impl FnMut(Event)) {
    let until = Instant::now() + time;
    while Instant::now() < until && !quit.load(Ordering::Relaxed) {
        match events.recv_timeout(Duration::from_millis(200)) {
            Ok(event) => {
                log::info!("{event:?}");
                each(event);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn demo(
    s: &dyn Surface,
    events: &Receiver<Event>,
    time: Duration,
    quit: &AtomicBool,
) -> anyhow::Result<()> {
    rainbow(s)?;
    let white = plain(s, [255; 3])?;
    watch(events, time, quit, |event| {
        let result = match event {
            Event::Down(id) if s.info().screen(id).is_some() => s.show(id, white.clone()),
            Event::Up(id) if s.info().screen(id).is_some() => rainbow_key(s, id),
            // The page buttons change the brightness, so that you see that they work.
            Event::Down(9) => {
                s.set_brightness(20);
                Ok(())
            }
            Event::Down(10) => {
                s.set_brightness(100);
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(e) = result {
            log::warn!("{e:#}");
        }
    });
    println!("{:?}", s.stats());
    s.set_brightness(100);
    clear(s)
}

fn gestures(
    s: &dyn Surface,
    events: &Receiver<Event>,
    time: Duration,
    quit: &AtomicBool,
) -> anyhow::Result<()> {
    let grey = plain(s, [45, 48, 56])?;
    s.info()
        .screens()
        .try_for_each(|(id, _)| s.show(id, grey.clone()))?;
    let (tap, double, triple, long) = (
        plain(s, [40, 110, 240])?,
        plain(s, [40, 200, 90])?,
        plain(s, [240, 130, 20])?,
        plain(s, [150, 70, 230])?,
    );
    let wanted = Wanted {
        taps: 3,
        long_press: true,
    };
    let mut gestures = Gestures::default();
    let mut last: std::collections::BTreeMap<u8, Instant> = Default::default();
    let until = Instant::now() + time;
    while Instant::now() < until && !quit.load(Ordering::Relaxed) {
        let tick = Instant::now() + Duration::from_millis(200);
        let next = gestures.next_deadline().map_or(tick, |d| d.min(tick));
        let event = events.recv_timeout(next.saturating_duration_since(Instant::now()));
        let now = Instant::now();
        let mut done = gestures.expired(now);
        match event {
            Ok(Event::Down(id)) => {
                let gap = last.insert(id, now).map(|t| (now - t).as_millis());
                log::info!("key {id} down, {gap:?} ms after the last change");
                done.extend(gestures.down(id, wanted, now).map(|g| (id, g)));
            }
            Ok(Event::Up(id)) => {
                let held = last.insert(id, now).map(|t| (now - t).as_millis());
                log::info!("key {id} up, down for {held:?} ms");
                done.extend(gestures.up(id, now).map(|g| (id, g)));
            }
            Ok(Event::Disconnected) => gestures.clear(),
            Ok(Event::Connected) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        for (id, gesture) in done {
            log::info!("KEY {id}: {gesture:?}");
            if s.info().screen(id).is_some() {
                let picture = match gesture {
                    Gesture::Tap => &tap,
                    Gesture::DoubleTap => &double,
                    Gesture::TripleTap => &triple,
                    Gesture::LongPress => &long,
                };
                s.show(id, picture.clone())?;
            }
        }
    }
    clear(s)
}

fn idle(
    s: &dyn Surface,
    events: &Receiver<Event>,
    time: Duration,
    quit: &AtomicBool,
) -> anyhow::Result<()> {
    rainbow(s)?;
    std::thread::sleep(Duration::from_secs(1));
    let (start, cpu) = (Instant::now(), cpu_time());
    watch(events, time, quit, |_| {});
    println!("processor: {:.2}% of one core", percent(cpu, start));
    println!("{:?}", s.stats());
    clear(s)
}

/// Moves a light over all keys as fast as the keypad confirms, with small and with large pictures.
fn speed(
    s: &dyn Surface,
    events: &Receiver<Event>,
    time: Duration,
    quit: &AtomicBool,
) -> anyhow::Result<()> {
    for (name, noise, keys, fps) in [
        ("1 key, small, no limit", 0u8, 1u8, 0u32),
        ("9 keys, small, no limit", 0, 9, 0),
        ("9 keys, large, no limit", 60, 9, 0),
        ("9 keys, small, 10 per second", 0, 9, 10),
    ] {
        // All frames are made before the measurement: this measures only the sending.
        let frames: Vec<Picture> = (0..20)
            .map(|i| moving(s, i, noise))
            .collect::<Result<_, _>>()?;
        let bytes = frames.iter().map(|f| f.jpeg().len()).sum::<usize>() / frames.len();
        let (before, start, cpu) = (s.stats(), Instant::now(), cpu_time());
        let mut round = 0u64;
        while start.elapsed() < time / 4 && !quit.load(Ordering::Relaxed) {
            for key in 0..keys {
                s.show(
                    key,
                    frames[(round as usize + usize::from(key) * 2) % 20].clone(),
                )?;
            }
            round += 1;
            if fps > 0 {
                let next = start + Duration::from_secs_f64(round as f64 / f64::from(fps));
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            } else {
                // Wait until the keypad confirmed this round.
                let target = before.shown + before.failed + round * u64::from(keys);
                let limit = Instant::now() + Duration::from_secs(3);
                while {
                    let n = s.stats();
                    n.shown + n.failed < target
                } && Instant::now() < limit
                {
                    std::thread::sleep(Duration::from_micros(500));
                }
            }
        }
        let (after, seconds) = (s.stats(), start.elapsed().as_secs_f64());
        let shown = after.shown - before.shown;
        let updates = after.updates - before.updates;
        println!(
            "{name}: {bytes} bytes, {:.1} frames/s per key, {:.1} updates/s, {:.1} ms to confirm, {} repeated, {} skipped, {} failed, processor {:.1}% of one core",
            shown as f64 / seconds / f64::from(keys),
            updates as f64 / seconds,
            (after.confirm_micros - before.confirm_micros) as f64 / 1000.0 / updates.max(1) as f64,
            after.repeated - before.repeated,
            after.skipped - before.skipped,
            after.failed - before.failed,
            percent(cpu, start),
        );
    }
    while let Ok(event) = events.try_recv() {
        log::info!("{event:?}");
    }
    clear(s)
}

const COLOURS: [[u8; 3]; 9] = [
    [230, 50, 50],
    [240, 140, 30],
    [240, 210, 40],
    [60, 190, 90],
    [40, 180, 210],
    [60, 110, 230],
    [130, 80, 220],
    [220, 80, 180],
    [150, 155, 165],
];

fn rainbow(s: &dyn Surface) -> anyhow::Result<()> {
    s.info()
        .screens()
        .try_for_each(|(id, _)| rainbow_key(s, id))
}

fn rainbow_key(s: &dyn Surface, id: u8) -> anyhow::Result<()> {
    s.show(id, plain(s, COLOURS[usize::from(id) % 9])?)
}

fn clear(s: &dyn Surface) -> anyhow::Result<()> {
    let black = plain(s, [0; 3])?;
    s.info()
        .screens()
        .try_for_each(|(id, _)| s.show(id, black.clone()))
}

fn plain(s: &dyn Surface, colour: [u8; 3]) -> anyhow::Result<Picture> {
    draw(s, |_, _| colour)
}

fn moving(s: &dyn Surface, frame: usize, noise: u8) -> anyhow::Result<Picture> {
    draw(s, |x, y| {
        let light = 255 - ((x + y + 236 - frame * 12) % 236).min(255) as u8;
        // A fixed pattern that JPEG cannot make small.
        let n = ((x * 7919 + y * 104_729 + x * y * 31) % 256) as u8 as u16 * u16::from(noise) / 255;
        [light, light / 2, 90u8.saturating_add(n as u8)].map(|c| c.saturating_add(n as u8))
    })
}

fn draw(s: &dyn Surface, pixel: impl Fn(usize, usize) -> [u8; 3]) -> anyhow::Result<Picture> {
    let (_, screen) = s.info().screens().next().context("no screens")?;
    let (w, h) = (usize::from(screen.width), usize::from(screen.height));
    let rgb: Vec<u8> = (0..w * h).flat_map(|i| pixel(i % w, i / w)).collect();
    Picture::from_rgb(screen.width, screen.height, &rgb, 90)
}

/// The processor time that this program used until now, in seconds.
fn cpu_time() -> f64 {
    cpu_time_of(libc::RUSAGE_SELF)
}

fn cpu_time_of(who: libc::c_int) -> f64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(who, &mut u) };
    let s = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    s(u.ru_utime) + s(u.ru_stime)
}

fn percent(cpu_before: f64, start: Instant) -> f64 {
    (cpu_time() - cpu_before) / start.elapsed().as_secs_f64() * 100.0
}
