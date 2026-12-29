#!/usr/bin/env bash
# Regenerate the desktop icons from assets/logo.svg; the outputs are committed. Needs resvg, ImageMagick 7 and
# Python 3. The Android ones are vectors with the same paths, in android/app/src/main/res/drawable.
set -euo pipefail
cd "$(dirname "$0")/.."
out=packaging/icons
for s in 16 24 32 48 64 128 256 512; do resvg -w $s -h $s assets/logo.svg "$out/$s.png"; done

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
