#!/bin/sh
# Construit « HDMI Capture.app » (à ne refaire que si hdmicap.swift change :
# chaque nouveau binaire redemande l'autorisation Caméra).
set -e
cd "$(dirname "$0")"
APP="../build/HDMI Capture.app"
mkdir -p "$APP/Contents/MacOS"
swiftc -O hdmicap.swift -o "$APP/Contents/MacOS/hdmicap"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>local.hdmidown.capture</string>
  <key>CFBundleName</key><string>HDMI Capture</string>
  <key>CFBundleExecutable</key><string>hdmicap</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSUIElement</key><true/>
  <key>NSCameraUsageDescription</key><string>Lire l'image HDMI de la carte d'acquisition pour en extraire des données.</string>
</dict></plist>
PLIST
codesign --force --sign - "$APP"
echo "construit : $APP"
