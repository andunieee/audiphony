#!/usr/bin/env bash
# Build dist/Audiphony.app and dist/audiphony-<version>.dmg. Needs macOS with the Xcode command line tools.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(packaging/version.sh)
cargo build --release --locked --bin audiphony

dir=$(mktemp -d)
app=$dir/Audiphony.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" dist
cp "${CARGO_TARGET_DIR:-target}/release/audiphony" "$app/Contents/MacOS/audiphony"
cp packaging/macos/audiphony.icns "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Audiphony</string>
    <key>CFBundleDisplayName</key><string>Audiphony</string>
    <key>CFBundleIdentifier</key><string>dev.audiphony.app</string>
    <key>CFBundleExecutable</key><string>audiphony</string>
    <key>CFBundleIconFile</key><string>audiphony.icns</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.entertainment</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSAppTransportSecurity</key><dict><key>NSAllowsArbitraryLoads</key><true/></dict>
</dict>
</plist>
PLIST
codesign --force --sign - "$app"
rm -rf dist/Audiphony.app
cp -a "$app" dist/
ln -s /Applications "$dir/Applications"
hdiutil create -volname Audiphony -srcfolder "$dir" -ov -format UDZO "dist/audiphony-$version.dmg"
