#!/usr/bin/env bash
# Build dist/Podmaster.app and dist/podmaster-<version>.dmg. Needs macOS with the Xcode command line tools.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(packaging/version.sh)
cargo build --release --locked --bin podmaster

dir=$(mktemp -d)
app=$dir/Podmaster.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" dist
cp "${CARGO_TARGET_DIR:-target}/release/podmaster" "$app/Contents/MacOS/podmaster"
cp packaging/macos/podmaster.icns "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Podmaster</string>
    <key>CFBundleDisplayName</key><string>Podmaster</string>
    <key>CFBundleIdentifier</key><string>dev.podmaster.app</string>
    <key>CFBundleExecutable</key><string>podmaster</string>
    <key>CFBundleIconFile</key><string>podmaster.icns</string>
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
rm -rf dist/Podmaster.app
cp -a "$app" dist/
ln -s /Applications "$dir/Applications"
hdiutil create -volname Podmaster -srcfolder "$dir" -ov -format UDZO "dist/podmaster-$version.dmg"
