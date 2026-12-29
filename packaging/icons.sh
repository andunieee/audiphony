#!/usr/bin/env bash
# Regenerate the icons from assets/logo.svg; the outputs are committed. Needs resvg, ImageMagick 7 and Python 3.
# Android's one-color ones, ic_launcher_monochrome and ic_notification, are vectors drawn apart.
set -euo pipefail
cd "$(dirname "$0")/.."
out=packaging/icons
for s in 16 24 32 48 64 128 256 512; do resvg -w $s -h $s assets/logo.svg "$out/$s.png"; done

# The adaptive icon shows the middle 72 of its 108 dp.
foreground=android/app/src/main/res/drawable-xxxhdpi/ic_launcher_foreground.png
mkdir -p "$(dirname "$foreground")"
sed '/id="background"/d; s/viewBox="0 0 100 100"/viewBox="-25 -25 150 150"/' assets/logo.svg |
    resvg -w 432 -h 432 - "$foreground"

magick "$out"/{16,24,32,48,64,128,256}.png packaging/windows/podmaster.ico

python3 - "$out" packaging/macos/podmaster.icns <<'PY'
import struct, sys
out, dest = sys.argv[1:]
types = [("icp4", 16), ("icp5", 32), ("icp6", 64), ("ic07", 128), ("ic08", 256), ("ic09", 512),
         ("ic11", 32), ("ic12", 64), ("ic13", 256), ("ic14", 512)]
body = b""
for t, s in types:
    png = open(f"{out}/{s}.png", "rb").read()
    body += t.encode() + struct.pack(">I", 8 + len(png)) + png
open(dest, "wb").write(b"icns" + struct.pack(">I", 8 + len(body)) + body)
PY
