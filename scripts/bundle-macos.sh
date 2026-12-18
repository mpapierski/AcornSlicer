#!/bin/sh
# Wraps the built binary in a minimal .app so macOS treats it as a regular app
# (Dock icon, window focus, accessibility/screenshot permissions).
set -eu
PROFILE="${1:-debug}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$ROOT/target/$PROFILE/Experimental Slicer.app"
mkdir -p "$APP/Contents/MacOS"
ln -sf "../../../slicer" "$APP/Contents/MacOS/slicer"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Experimental Slicer</string>
  <key>CFBundleIdentifier</key><string>dev.experimental-slicer.app</string>
  <key>CFBundleExecutable</key><string>slicer</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>0.1.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
echo "$APP"
