#!/bin/bash
# Builds and installs Keymeleon for macOS (menu bar agent, starts at login).
#   ./install.sh            install or update
#   ./install.sh uninstall  remove
set -euo pipefail
cd "$(dirname "$0")"

APP="$HOME/Applications/Keymeleon.app"
LABEL="com.djohansson.keymeleon"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
DOMAIN="gui/$(id -u)"

launchctl bootout "$DOMAIN" "$PLIST" 2>/dev/null || true
pkill -x Keymeleon 2>/dev/null || true

if [[ "${1:-}" == "uninstall" ]]; then
    rm -rf "$APP" "$PLIST"
    echo "Keymeleon removed. (Learned keyboards stay in: defaults read $LABEL)"
    exit 0
fi

if ! xcrun --find swiftc >/dev/null 2>&1; then
    echo "The Swift compiler is missing. A window will now offer to install Apple's Command Line Tools;"
    echo "accept it, then run this script again."
    xcode-select --install || true
    exit 1
fi

echo "Building..."
mkdir -p build
xcrun swiftc -O -swift-version 5 -o build/Keymeleon main.swift \
    -framework Cocoa -framework Carbon -framework IOKit

echo "Installing to $APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp build/Keymeleon "$APP/Contents/MacOS/Keymeleon"
cp ../icons/mac/MenuBarIcon.png ../icons/mac/MenuBarIcon@2x.png "$APP/Contents/Resources/"
cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
    <key>CFBundleIdentifier</key><string>$LABEL</string>
    <key>CFBundleName</key><string>Keymeleon</string>
    <key>CFBundleExecutable</key><string>Keymeleon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>LSUIElement</key><true/>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
</dict></plist>
EOF
codesign --force --sign - "$APP" >/dev/null 2>&1 || true

# One input source for the whole system, instead of one per document/app window.
defaults write com.apple.HIToolbox AppleGlobalTextInputProperties -dict-add TextInputGlobalPropertyPerContextInput -bool false

# Start at login; restart if it crashes, but stay quit if you choose "Quit" in its menu.
mkdir -p "$(dirname "$PLIST")"
cat > "$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
    <key>Label</key><string>$LABEL</string>
    <key>ProgramArguments</key><array><string>$APP/Contents/MacOS/Keymeleon</string></array>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
    <key>ProcessType</key><string>Interactive</string>
</dict></plist>
EOF
launchctl bootstrap "$DOMAIN" "$PLIST"

echo
echo "Done. Keymeleon is in the menu bar."
echo "One step macOS insists on doing itself: allow Keymeleon under"
echo "System Settings > Privacy & Security > Input Monitoring (it will ask, and that pane opens now)."
open "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent" || true
