//! Presses the media keys of a keyboard, and reads if the sound is off.
//!
//! macOS and other programs (Spotify, MonitorControl) react to these keys as to a real keyboard.

use std::ffi::c_void;

use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_core_graphics::{
    CGEvent, CGEventTapLocation, CGPreflightPostEventAccess, CGRequestPostEventAccess,
};
use objc2_foundation::NSPoint;

/// The numbers are the `NX_KEYTYPE` values of macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKey {
    VolumeUp = 0,
    VolumeDown = 1,
    BrightnessUp = 2,
    BrightnessDown = 3,
    Mute = 7,
    PlayPause = 16,
    Next = 17,
    Previous = 18,
}

/// True when macOS lets this program press keys.
pub fn allowed() -> bool {
    CGPreflightPostEventAccess()
}

/// Pushes and releases the key. Without the permission of macOS it asks the user for it, and fails.
pub fn press(key: MediaKey) -> Result<(), &'static str> {
    if !allowed() {
        CGRequestPostEventAccess();
        return Err(
            "macOS does not allow it yet: System Settings, Privacy & Security, Accessibility",
        );
    }
    for (flags, state) in [(0xa00, 0xa), (0xb00, 0xb)] {
        let event = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::SystemDefined,
            NSPoint::new(0.0, 0.0),
            NSEventModifierFlags(flags),
            0.0,
            0,
            None,
            8, // NX_SUBTYPE_AUX_CONTROL_BUTTONS
            (key as isize) << 16 | state << 8,
            -1,
        )
        .and_then(|e| e.CGEvent())
        .ok_or("macOS did not make the key event")?;
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }
    log::info!("pressed {key:?}");
    Ok(())
}

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectGetPropertyData(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
}

/// True when the sound output is muted. None when the output does not say it, as many monitors.
pub fn muted() -> Option<bool> {
    const SYSTEM: u32 = 1;
    let device = read(SYSTEM, b"dOut", b"glob")?;
    Some(read(device, b"mute", b"outp")? != 0)
}

fn read(object: u32, selector: &[u8; 4], scope: &[u8; 4]) -> Option<u32> {
    let address = Address {
        selector: u32::from_be_bytes(*selector),
        scope: u32::from_be_bytes(*scope),
        element: 0,
    };
    let mut value = 0u32;
    let mut size = 4u32;
    // The property is one u32, and `size` says that there is room for exactly that.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            (&raw mut value).cast(),
        )
    };
    (status == 0).then_some(value)
}
