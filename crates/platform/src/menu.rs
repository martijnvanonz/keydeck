//! The icon in the menu bar. It needs the main thread, and keeps it until the program ends.

use std::sync::{Arc, Mutex};

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSImage, NSMenu, NSMenuDelegate, NSMenuItem,
    NSStatusBar, NSVariableStatusItemLength,
};
use objc2_foundation::{ns_string, NSActivityOptions, NSProcessInfo, NSString};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    OpenSettings,
    LoadSettings,
    Quit,
}

/// The first line of the menu. It is read each time the menu opens.
pub type Status = Arc<Mutex<String>>;

struct Ivars {
    status: Status,
    line: Retained<NSMenuItem>,
    choose: Box<dyn Fn(Choice)>,
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and `Target` does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct Target;

    impl Target {
        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: Option<&NSObject>) {
            (self.ivars().choose)(Choice::OpenSettings);
        }

        #[unsafe(method(loadSettings:))]
        fn load_settings(&self, _sender: Option<&NSObject>) {
            (self.ivars().choose)(Choice::LoadSettings);
        }

        #[unsafe(method(quitKeydeck:))]
        fn quit(&self, _sender: Option<&NSObject>) {
            (self.ivars().choose)(Choice::Quit);
        }
    }

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSMenuDelegate for Target {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, _menu: &NSMenu) {
            let status = self.ivars().status.lock().unwrap();
            self.ivars().line.setTitle(&NSString::from_str(&status));
        }
    }
);

/// Shows the icon. This does not return: another thread must end the program.
pub fn run(status: Status, choose: impl Fn(Choice) + 'static) -> Result<(), &'static str> {
    let main = MainThreadMarker::new().ok_or("the menu must run on the main thread")?;
    // Without this, macOS slows down a program that has no window.
    let _active = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
        ns_string!("The keypad must react at once"),
    );
    let app = NSApplication::sharedApplication(main);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let item = |title: &NSString, action| unsafe {
        // SAFETY: each action is a method of `Target`.
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(main),
            title,
            action,
            ns_string!(""),
        )
    };
    let line = item(ns_string!("keydeck"), None);
    line.setEnabled(false);
    let target = Target::alloc(main).set_ivars(Ivars {
        status,
        line: line.clone(),
        choose: Box::new(choose),
    });
    // SAFETY: `init` of NSObject has this signature.
    let target: Retained<Target> = unsafe { msg_send![super(target), init] };

    let menu = NSMenu::initWithTitle(NSMenu::alloc(main), ns_string!("keydeck"));
    menu.setAutoenablesItems(false);
    menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));
    menu.addItem(&line);
    menu.addItem(&NSMenuItem::separatorItem(main));
    for (title, action) in [
        (ns_string!("Open the settings"), sel!(openSettings:)),
        (ns_string!("Load the settings again"), sel!(loadSettings:)),
        (ns_string!("Quit keydeck"), sel!(quitKeydeck:)),
    ] {
        let item = item(title, Some(action));
        // SAFETY: the target lives until the program ends.
        unsafe { item.setTarget(Some(&target)) };
        menu.addItem(&item);
    }

    let icon = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = icon.button(main) {
        let name = ns_string!("square.grid.3x3.fill");
        match NSImage::imageWithSystemSymbolName_accessibilityDescription(
            name,
            Some(ns_string!("keydeck")),
        ) {
            Some(image) => button.setImage(Some(&image)),
            None => button.setTitle(ns_string!("keydeck")),
        }
    }
    icon.setMenu(Some(&menu));
    app.run();
    Ok(())
}
