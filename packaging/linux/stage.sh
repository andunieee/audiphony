#!/usr/bin/env bash
# Build the release app and lay it out as the Linux packages install it, in dist/stage.
set -euo pipefail
cd "$(dirname "$0")/../.."
cargo build --release --locked --bin audiphony

usr=dist/stage/usr
rm -rf dist/stage
install -Dm755 "${CARGO_TARGET_DIR:-target}/release/audiphony" "$usr/bin/audiphony"
install -Dm644 packaging/linux/dev.audiphony.app.desktop -t "$usr/share/applications"
for s in 16 24 32 48 64 128 256 512; do
    install -Dm644 "packaging/icons/$s.png" "$usr/share/icons/hicolor/${s}x${s}/apps/dev.audiphony.app.png"
done
