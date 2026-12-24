//! A keypad without hardware. It gets the same JPEG bytes as the real one, and it can write
//! the full panel to a PNG file. Tests push its keys with `FakeHandle`.

use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use image::{Rgb, RgbImage};

use crate::{ButtonId, Event, Picture, Stats, Surface, SurfaceInfo};

struct State {
    panel: RgbImage,
    brightness: u8,
    stats: Stats,
}

pub struct FakeSurface {
    info: SurfaceInfo,
    state: Arc<Mutex<State>>,
    events: Option<Receiver<Event>>,
}

/// Controls a `FakeSurface` from a test, also after the engine owns the surface.
#[derive(Clone)]
pub struct FakeHandle {
    state: Arc<Mutex<State>>,
    events: Sender<Event>,
}

impl FakeSurface {
    /// A fake with the layout of the MX Creative Keypad.
    pub fn mx_keypad() -> (Self, FakeHandle) {
        Self::new(crate::mx_keypad::info())
    }

    pub fn new(info: SurfaceInfo) -> (Self, FakeHandle) {
        let panel = RgbImage::from_pixel(
            info.panel_width.into(),
            info.panel_height.into(),
            Rgb([0, 0, 0]),
        );
        let state = Arc::new(Mutex::new(State {
            panel,
            brightness: 100,
            stats: Stats::default(),
        }));
        let (tx, rx) = channel();
        let _ = tx.send(Event::Connected);
        let handle = FakeHandle {
            state: state.clone(),
            events: tx,
        };
        (
            Self {
                info,
                state,
                events: Some(rx),
            },
            handle,
        )
    }
}

impl Surface for FakeSurface {
    fn info(&self) -> &SurfaceInfo {
        &self.info
    }

    fn show(&self, button: ButtonId, picture: Picture) -> anyhow::Result<()> {
        let screen = self
            .info
            .screen(button)
            .ok_or_else(|| anyhow::anyhow!("button {button} has no screen"))?;
        let decoded = image::load_from_memory(picture.jpeg())?.to_rgb8();
        anyhow::ensure!(
            decoded.dimensions() == (screen.width.into(), screen.height.into()),
            "the picture is {:?}, but the key is {}x{}",
            decoded.dimensions(),
            screen.width,
            screen.height
        );
        let mut state = self.state.lock().unwrap();
        image::imageops::replace(&mut state.panel, &decoded, screen.x.into(), screen.y.into());
        state.stats.shown += 1;
        Ok(())
    }

    fn set_brightness(&self, percent: u8) {
        self.state.lock().unwrap().brightness = percent.clamp(1, 100);
    }

    fn take_events(&mut self) -> Option<Receiver<Event>> {
        self.events.take()
    }

    fn stats(&self) -> Stats {
        self.state.lock().unwrap().stats
    }
}

impl FakeHandle {
    pub fn send(&self, event: Event) {
        let _ = self.events.send(event);
    }

    pub fn push(&self, button: ButtonId) {
        self.send(Event::Down(button));
        self.send(Event::Up(button));
    }

    pub fn brightness(&self) -> u8 {
        self.state.lock().unwrap().brightness
    }

    pub fn save_png(&self, path: impl AsRef<Path>) -> anyhow::Result<()> {
        self.state.lock().unwrap().panel.save(path)?;
        Ok(())
    }

    /// The colour in the middle of the panel area at (x, y).
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        self.state.lock().unwrap().panel.get_pixel(x, y).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_a_picture_at_the_place_of_its_key() {
        let (surface, handle) = FakeSurface::mx_keypad();
        let red = [255u8, 0, 0].repeat(118 * 118);
        surface
            .show(4, Picture::from_rgb(118, 118, &red, 95).unwrap())
            .unwrap();
        let screen = surface.info().screen(4).unwrap();
        let [r, g, _] = handle.pixel(u32::from(screen.x) + 59, u32::from(screen.y) + 59);
        assert!(r > 240 && g < 15);
        assert_eq!(handle.pixel(60, 60), [0, 0, 0]);
    }

    #[test]
    fn refuses_a_wrong_size_and_a_button_without_screen() {
        let (surface, _) = FakeSurface::mx_keypad();
        let small = Picture::from_rgb(8, 8, &[0; 192], 95).unwrap();
        assert!(surface.show(0, small.clone()).is_err());
        assert!(surface.show(9, small).is_err());
    }
}
