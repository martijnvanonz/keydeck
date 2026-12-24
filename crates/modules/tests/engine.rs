//! The full program without a keypad: settings file, engine, module, drawing and fake keypad.

use std::time::{Duration, Instant};

use keydeck_device::fake::{FakeHandle, FakeSurface};
use keydeck_device::Surface;
use keydeck_engine::{Config, Running};

fn start() -> (Running, FakeHandle) {
    let modules = keydeck_modules::all();
    let types: Vec<&str> = modules.iter().flat_map(|m| m.types).copied().collect();
    let text = include_str!("test.toml");
    let config = Config::parse(text, &types, 9).unwrap();
    let (surface, handle) = FakeSurface::mx_keypad();
    assert_eq!(surface.info().screens().count(), 9);
    let engine = keydeck_engine::start(Box::new(surface), config, modules).unwrap();
    (engine, handle)
}

/// A point on the tile of a key, away from its text.
fn colour(handle: &FakeHandle, key: u32) -> [u8; 3] {
    let (row, column) = ((key - 1) / 3, (key - 1) % 3);
    handle.pixel(23 + column * 158 + 25, 6 + row * 158 + 25)
}

fn wait(what: &str, mut ready: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(Instant::now() < until, "waited too long for: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 12)
}

const BLUE: [u8; 3] = [0x3c, 0x6e, 0xe6];
const RED: [u8; 3] = [0xb9, 0x54, 0x3f];
const PURPLE: [u8; 3] = [0x82, 0x50, 0xdc];
const BLACK: [u8; 3] = [0; 3];

#[test]
fn the_test_settings_work_from_key_push_to_picture() {
    let (engine, keypad) = start();
    let save = |name: &str| {
        let path = format!("{}/{name}.png", env!("CARGO_TARGET_TMPDIR"));
        keypad.save_png(path).unwrap();
    };
    wait("page 1", || {
        near(colour(&keypad, 1), BLUE) && near(colour(&keypad, 5), RED)
    });
    keypad.push(0);
    keypad.push(1);
    keypad.push(1);
    std::thread::sleep(Duration::from_millis(500));
    save("page-1");

    engine.set_calm(true);
    std::thread::sleep(Duration::from_millis(200));
    save("calm");

    keypad.push(10);
    wait("page 2", || {
        near(colour(&keypad, 9), PURPLE) && near(colour(&keypad, 1), BLACK)
    });
    save("page-2");

    engine.stop().unwrap();
    assert!(near(colour(&keypad, 9), BLACK));
}

#[test]
fn the_example_settings_are_correct() {
    let modules = keydeck_modules::all();
    let types: Vec<&str> = modules.iter().flat_map(|m| m.types).copied().collect();
    let text = include_str!("../../../config.example.toml");
    assert_eq!(Config::parse(text, &types, 9).unwrap().pages.len(), 3);
}

/// With the real iTerm and the real projects file. It opens no window. Look at the pictures in
/// `target/tmp`: `cargo test -p keydeck-modules -- --ignored`
#[test]
#[ignore = "needs iTerm and a projects file"]
fn the_project_list_opens_and_closes() {
    let text = "[[pages]]\n[[pages.keys]]\nkey = 1\ntype = \"claude.session\"\n[[pages.keys]]\nkey = 9\ntype = \"claude.new\"";
    let (surface, keypad) = FakeSurface::mx_keypad();
    let config = Config::parse(text, &["claude.session", "claude.new"], 9).unwrap();
    let engine = keydeck_engine::start(Box::new(surface), config, keydeck_modules::all()).unwrap();
    let step = |name: &str, button: Option<u8>| {
        if let Some(button) = button {
            keypad.push(button);
        }
        std::thread::sleep(Duration::from_millis(1500));
        let path = format!("{}/{name}.png", env!("CARGO_TARGET_TMPDIR"));
        keypad.save_png(path).unwrap();
    };
    step("claude-1-page", None);
    step("claude-2-list", Some(8));
    step("claude-3-more", Some(7));
    step("claude-4-back", Some(8));
    engine.stop().unwrap();
}
