# keydeck

Our own software for the Logitech MX Creative Keypad. It talks directly to the keypad, without
Logi Options+. (The name is a working name.)

Ready: the driver, a keypad without hardware for tests, the engine (pages, settings, gestures, animations,
calm mode), and keys for sound, music, brightness, apps, links, Claude Code
sessions, and the album picture of Spotify as a turning record.

```sh
cargo build --release
./target/release/keydeck run config.example.toml   # without a file name: ~/.config/keydeck/config.toml
./target/release/keydeck pictures out              # saves a picture of each page, without a keypad
./target/release/keydeck demo 60          # colours; a push makes a key white; page buttons: dark / bright
./target/release/keydeck gestures 60      # tap = blue, double = green, triple = orange, long = purple
./target/release/keydeck speed 20         # measures the keypad
./target/release/keydeck idle 30          # processor time with still pictures
./target/release/keydeck fake out.png     # the demo without a keypad
```

## Start at login

```sh
scripts/install.sh          # makes ~/Applications/keydeck.app, starts it now and at each login
scripts/install.sh remove   # takes it away; your settings stay
```

An icon in the menu bar opens the settings, loads them again, and quits. macOS asks for the permissions of
keydeck itself the first time: Accessibility for the media keys, and the control of Spotify. After you
allow Accessibility, quit keydeck and open it again: only a new start gets the permission. Messages are in
`~/Library/Logs/keydeck.log`. Only one keydeck can run, so quit it before you use the commands above.

While a command runs, it stops the Logi Plugin Service, and it starts the service again at the end
(also after Ctrl-C, but not after `kill -9`).

The first push of a media key makes macOS ask for the Accessibility permission. Give it to the program that
starts keydeck, for example your terminal. The brightness of external monitors needs a program such as
MonitorControl, which reacts to the brightness keys.

## The Spotify like key

A like only goes through the web interface of Spotify, which needs a registration of your own (one time):

1. Make an app on <https://developer.spotify.com/dashboard>, with the redirect URI `http://127.0.0.1:8000/callback`
   and the "Web API".
2. Put its Client ID in the settings: `type = "spotify.like"` and `settings = { client_id = "..." }`.
3. Push the key and log in, in the browser. The login stays in `~/.config/keydeck/spotify-login`, which only you
   can read. It can only read and change your library.

## Your GitHub projects

`github.pulls` shows the projects where you work now, and a push opens the pull requests. If the program `gh` has a login,
keydeck uses that. If not, push the first key: it shows a code, and your browser opens a page of GitHub where you type it.
Then you choose the accounts and projects that keydeck can read. It can never change anything there. An organisation can
ask its owner to agree first. The login stays on your Mac, in `~/.config/keydeck/github-login`.

## Claude Code sessions

The `claude.session` keys show the Claude Code sessions in iTerm2 (tested with 3.7.10): a white
light runs while Claude works, amber means that it needs you, green is done, purple means that subagents
still run. `~/.config/keydeck/projects.json` gives each project its look. Only `path` is necessary:

```json5
[
  // The order here is the order in the list of the plus key.
  {"path": "~/code/my-app", "name": "My App", "color": "#0f766e", "icon": "~/code/my-app/icon.png", "letters": "MA"},
]
```

The number of subagents comes from the hook of the ClaudeDeck plugin. Without it, a session whose
subagents still run shows as done.

- Design: [ARCHITECTURE.md](ARCHITECTURE.md)
- The protocol of the keypad: [docs/mx-keypad-protocol.md](docs/mx-keypad-protocol.md)
- Third-party code: [THIRD_PARTY.md](THIRD_PARTY.md)

## Let an AI build your deck

`keydeck mcp` lets an AI see the deck, change keys and pages, look at the result, and undo. For Claude Code:

```sh
claude mcp add --scope user keydeck -- ~/Applications/keydeck.app/Contents/MacOS/keydeck mcp
```

Then say in a new session, for example: "make a key for Calendar on page 3". The keypad shows it at once.

## Good to know

- Only for macOS, and only for the MX Creative Keypad (USB `046d:c354`).
- This is early work. Use it at your own risk.
- This project is not made, supported or approved by Logitech. Logitech, MX and Logi are names of Logitech.

## Licence

[MIT](LICENSE). The licence of third-party code is in [THIRD_PARTY.md](THIRD_PARTY.md).
