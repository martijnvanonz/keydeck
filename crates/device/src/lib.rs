//! The device layer: one `Surface` interface, and the devices behind it.
//!
//! The layers above only know `Surface`. They never see USB or HID++.

pub mod fake;
pub mod mx_keypad;
mod picture;

pub use picture::Picture;

use std::sync::mpsc::Receiver;

/// A button on the device, counted from 0. On the MX Keypad 0 to 8 are the LCD keys,
/// 9 and 10 are the two page buttons.
pub type ButtonId = u8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    /// The size of the picture in pixels.
    pub width: u16,
    pub height: u16,
    /// The position of the key on the panel behind the keys.
    pub x: u16,
    pub y: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Button {
    pub id: ButtonId,
    pub row: u8,
    pub column: u8,
    /// None for a button without a screen.
    pub screen: Option<Screen>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceInfo {
    pub name: String,
    pub panel_width: u16,
    pub panel_height: u16,
    pub buttons: Vec<Button>,
}

impl SurfaceInfo {
    pub fn screen(&self, id: ButtonId) -> Option<Screen> {
        self.buttons.iter().find(|b| b.id == id)?.screen
    }

    pub fn screens(&self) -> impl Iterator<Item = (ButtonId, Screen)> + '_ {
        self.buttons.iter().filter_map(|b| Some((b.id, b.screen?)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The device is ready. It comes again after a lost connection. The surface has then
    /// already restored the pictures and the brightness.
    Connected,
    /// The connection is lost. `Up` for each key that was down comes after it.
    Disconnected,
    Down(ButtonId),
    Up(ButtonId),
}

/// Counters, to measure the device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Pictures that the device confirmed.
    pub shown: u64,
    /// Pictures that a newer picture for the same key replaced before they were sent.
    pub skipped: u64,
    /// Pictures that were lost and sent again.
    pub repeated: u64,
    /// Pictures that the device refused.
    pub failed: u64,
    /// Screen updates. One update can show many pictures.
    pub updates: u64,
    /// The total time between the send of an update and its confirmation.
    pub confirm_micros: u64,
}

/// A device with keys. All calls return at once: the surface sends in the background.
pub trait Surface: Send {
    fn info(&self) -> &SurfaceInfo;

    /// Shows a picture on a key. Only the newest picture of each key waits: a newer one replaces it.
    fn show(&self, button: ButtonId, picture: Picture) -> anyhow::Result<()>;

    /// Sets the brightness of the screens, 1 to 100.
    fn set_brightness(&self, percent: u8);

    /// The event stream. It can be taken one time.
    fn take_events(&mut self) -> Option<Receiver<Event>>;

    fn stats(&self) -> Stats;
}
