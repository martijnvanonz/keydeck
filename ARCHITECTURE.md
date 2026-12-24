# Architecture

```
 modules    claude, media, launcher, now-playing, ...   what a key shows, what a push does
 engine     pages, layout, settings, frame timer, calm mode
 render     SVG / image / animation -> JPEG, made one time
 device     Surface: MX Keypad | fake keypad
 platform   macOS only: Logi pause, media keys, apps, system load
```

A layer knows only the layers below it. `platform` is used by modules and by the main program,
never by `device`, `render` or `engine`. Example: the main program reads the system load, and
tells the engine "calm on" or "calm off" with a message.

| Crate | State |
|---|---|
| `crates/device` | ready (step 1), tested on the keypad |
| `crates/platform` | Logi pause, system load, media keys, open apps and links, iTerm sessions, the glow, Spotify |
| `crates/render` | ready (step 2) |
| `crates/engine` | ready (step 2), tested with the fake keypad |
| `crates/modules` | `claude`, `github`, `launcher`, `media`, `spotify` and `test`; more come later |
| `crates/cli` | `keydeck run`, the AI connection (`keydeck mcp`), and the test commands |

## Rules

1. **Modules and the engine only exchange messages.** No callbacks and no shared memory. All
   messages are plain data that can become JSON, so that a module can later be a separate program
   in any language, on a local socket.
2. **A module knows an instance, not a key.** One module can be on many keys. The engine decides
   which key an instance is on.
3. **A hidden key costs nothing.** After `Disappeared` a module stops its work for that instance.
4. **Send only what changed.** The engine compares pictures. The surface keeps only the newest
   picture of each key.
5. **The main thread belongs to the user interface** (menu bar, simulator window): macOS needs that.
   The engine, the device and the modules have their own threads.
6. **Tests need no keypad.** `FakeSurface` gets the same JPEG bytes and can save the panel as PNG.

## Messages between engine and module

Engine to module:

| Message | Data |
|---|---|
| `Exists` | instance, key type, settings; one time for each key, so that a hidden page can get ready |
| `Appeared` | instance, key type, settings, key size |
| `Disappeared` | instance |
| `Down`, `Up` | instance |
| `Gesture` | instance, `Tap`, `DoubleTap`, `TripleTap` or `LongPress`, and the action from the settings file |

Module to engine:

| Message | Data |
|---|---|
| `SetPicture` | instance, and one of: SVG, image, or frames with a time for each frame. Frames can have a separate still picture for calm mode; without it, calm mode shows the first frame |
| `OpenList` | instance, and items with a key type and settings. The list covers the full screen. The engine adds "back" and "more". Each item becomes an instance of the same module until the list closes |
| `CloseList` | the instance that opened the list |

A key has up to four actions: tap, double tap, triple tap and long press. The settings say which ones
a key has. The highest number of taps acts at once on release. A lower number first waits 250 ms.

## How the engine works

- `core.rs` decides everything. It is a state machine without threads or a clock, so the tests need no waiting.
- `run.rs` has the threads: device events, drawing, one for each module, and the engine. All mail comes
  in one channel, with the time when it happened. So a busy engine does not change a gesture.
- Drawing has its own thread. A version number stops an old picture from replacing a newer one.
- `keydeck app` gives the main thread to the menu bar icon. The work runs in a second thread, and that one ends the
  program, so that the keypad is always given back. A fault gives exit code 1, and then macOS starts it again.
- When a page goes away, or the keypad: each held key gets `Up` (no gesture), then `Disappeared`.
- The engine keeps the last picture of a hidden key, and shows it at once when its page comes back.
- All animations count from one start time and change on ticks of 34 ms. An animation with `restart` counts from
  the moment that its module sent it, so the module always knows which frame is on the key. With `Prepare`, a
  module lets the engine draw pictures before it needs them. With no animation on the screen there are no ticks.
- "Back", "more" and the page buttons act when they go down. Their release on the new page does nothing.
  A page button also closes a list.

## Limits of the keypad that the design must respect

- The screen takes **one update each 33 ms** (about 29 per second). One update can hold all 9 keys.
  So the engine has one clock for all animations, and the driver puts all changed keys in one update.
- An update has room for about 61 KB. Nine keys fit when each JPEG is smaller than about 6.8 KB
  (quality 80 to 90 for normal pictures). Larger pictures need more updates and lower the frame rate.
