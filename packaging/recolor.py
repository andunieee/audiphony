"""Prints assets/logo.svg with its colors turned to another hue: recolor.py HUE SATURATION LIGHTNESS."""
import colorsys, re, sys

hue, saturation, lightness = map(float, sys.argv[1:])
ORANGE = 20


def turn(match):
    r, g, b = (int(match[1][i : i + 2], 16) / 255 for i in (0, 2, 4))
    h, l, s = colorsys.rgb_to_hls(r, g, b)
    h = (h + (hue - ORANGE) / 360) % 1
    l = l if l > 0.9 else l * lightness
    rgb = colorsys.hls_to_rgb(h, l, min(1, s * saturation))
    return "#" + "".join(f"{round(c * 255):02X}" for c in rgb)


print(re.sub(r"#([0-9A-F]{6})", turn, open("assets/logo.svg").read()))
