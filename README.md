# keydeck

Our own software for the Logitech MX Creative Keypad. It talks directly to the keypad, without
Logi Options+. (The name is a working name.)

Steps 1 and 2 are ready: the driver, a keypad without hardware for tests, and the engine with pages,
settings, gestures, animations and calm mode. There are no real modules yet, only a test module.

```sh
cargo build --release
./target/release/keydeck run config.example.toml   # without a file name: ~/.config/keydeck/config.toml
./target/release/keydeck demo 60          # colours; a push makes a key white; page buttons: dark / bright
./target/release/keydeck gestures 60      # tap = blue, double = green, triple = orange, long = purple
./target/release/keydeck speed 20         # measures the keypad
./target/release/keydeck idle 30          # processor time with still pictures
./target/release/keydeck fake out.png     # the demo without a keypad
```

While a command runs, it stops the Logi Plugin Service, and it starts the service again at the end
(also after Ctrl-C, but not after `kill -9`).

- Design: [ARCHITECTURE.md](ARCHITECTURE.md)
- The protocol of the keypad: [docs/mx-keypad-protocol.md](docs/mx-keypad-protocol.md)
- Third-party code: [THIRD_PARTY.md](THIRD_PARTY.md)
