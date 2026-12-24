#!/bin/bash
# Makes keydeck.app and lets macOS start it at login.
#
#   scripts/install.sh           builds, installs in ~/Applications and starts it
#   scripts/install.sh build     only makes target/keydeck.app
#   scripts/install.sh remove    stops it and takes it away; your settings stay
#
# macOS connects its permissions to the signature. KEYDECK_SIGN is the name or hash of a signing
# identity; without it, the first one of your keychain is used. With no identity at all, macOS
# asks for the permissions again after each build.
set -euo pipefail
cd "$(dirname "$0")/.."

label=local.keydeck
app="$HOME/Applications/keydeck.app"
agent="$HOME/Library/LaunchAgents/$label.plist"
log="$HOME/Library/Logs/keydeck.log"
domain="gui/$(id -u)"

stop() {
  launchctl bootout "$domain/$label" 2>/dev/null || true
  # keydeck needs a moment to give the keypad back.
  for _ in $(seq 50); do
    launchctl print "$domain/$label" >/dev/null 2>&1 || return 0
    sleep 0.2
  done
  echo "keydeck does not stop" >&2
  exit 1
}

build() {
  cargo build --release -p keydeck
  local new=target/keydeck.app sign
  rm -rf "$new"
  mkdir -p "$new/Contents/MacOS"
  cp target/release/keydeck "$new/Contents/MacOS/keydeck"
  cat >"$new/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>$label</string>
  <key>CFBundleName</key><string>keydeck</string>
  <key>CFBundleExecutable</key><string>keydeck</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSUIElement</key><true/>
  <key>NSAppleEventsUsageDescription</key><string>keydeck shows what Spotify plays, and controls Spotify and iTerm.</string>
</dict></plist>
PLIST
  sign=${KEYDECK_SIGN:-$(security find-identity -v -p codesigning | awk '/"/ {print $2; exit}')}
  codesign --force --sign "${sign:--}" "$new"
  codesign --verify --strict "$new"
}

case "${1:-install}" in
  build)
    build
    ;;
  remove)
    stop
    rm -rf "$app" "$agent"
    echo "keydeck is removed. Your settings are still in ~/.config/keydeck."
    ;;
  install)
    build
    stop
    mkdir -p "$HOME/Applications" "$HOME/Library/LaunchAgents" "$HOME/Library/Logs"
    rm -rf "$app"
    cp -R target/keydeck.app "$app"
    cat >"$agent" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>$label</string>
  <key>ProgramArguments</key><array><string>$app/Contents/MacOS/keydeck</string><string>app</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardErrorPath</key><string>$log</string>
</dict></plist>
PLIST
    plutil -lint -s "$agent"
    launchctl bootstrap "$domain" "$agent"
    echo "keydeck runs, and starts at each login. Its messages: $log"
    ;;
  *)
    sed -n '2,6p' "$0"
    exit 1
    ;;
esac
