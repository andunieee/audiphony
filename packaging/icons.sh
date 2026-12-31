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
foreground() { sed '/id="background"/d; s/viewBox="0 0 100 100"/viewBox="-25 -25 150 150"/' | resvg -w 432 -h 432 - "$1"; }
foreground <assets/logo.svg "$foreground"

# The same in the other colors of the app: hue, saturation and lightness.
res=android/app/src/main/res
mkdir -p assets/logos
while read -r name turn; do
    logo=$(python3 packaging/recolor.py $turn)
    resvg -w 128 -h 128 - "assets/logos/$name.png" <<<"$logo"
    foreground <<<"$logo" "${foreground%.png}_$name.png"
    read -r start end < <(grep 'id="back"' <<<"$logo" | grep -o '#[0-9A-F]*' | grep -E '.{7}' | xargs)
    sed "s/#FFB057/$start/; s/#DE4A1E/$end/" "$res/drawable/ic_launcher_background.xml" \
        >"$res/drawable/ic_launcher_background_$name.xml"
    sed -E "s/ic_launcher_(back|fore)ground/&_$name/" "$res/mipmap-anydpi-v26/ic_launcher.xml" \
        >"$res/mipmap-anydpi-v26/ic_launcher_$name.xml"
done <<'COLORS'
pink 335 .85 1
purple 262 .8 1.02
blue 215 .85 .97
teal 182 .8 .85
green 140 .62 .85
COLORS

magick "$out"/{16,24,32,48,64,128,256}.png packaging/windows/audiphony.ico

python3 - "$out" packaging/macos/audiphony.icns <<'PY'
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
