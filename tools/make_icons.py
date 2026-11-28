#!/usr/bin/env python3
"""Render the package icons (run once; the PNGs are committed)."""
import os
import sys
from PIL import Image, ImageDraw

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
S = 1024  # master size


def master():
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    # rounded tile with a vertical gradient
    tile = Image.new("RGBA", (S, S))
    td = ImageDraw.Draw(tile)
    for y in range(S):
        t = y / S
        c = (int(18 + 10 * t), int(110 - 40 * t), int(200 - 60 * t), 255)
        td.line([(0, y), (S, y)], fill=c)
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle([40, 40, S - 40, S - 40], radius=200, fill=255)
    img.paste(tile, (0, 0), mask)
    w = (255, 255, 255, 255)
    # NAS: three stacked drive bays
    x0, x1 = 250, 774
    for i, y in enumerate((560, 670, 780)):
        d.rounded_rectangle([x0, y, x1, y + 80], radius=22, fill=w)
        d.ellipse([x1 - 75, y + 25, x1 - 45, y + 55], fill=(30, 160, 90, 255))
        d.rectangle([x0 + 50, y + 33, x0 + 260, y + 47], fill=(170, 190, 210, 255))
    # upload arrow
    d.polygon([(512, 150), (700, 340), (590, 340), (590, 500), (434, 500), (434, 340), (324, 340)], fill=w)
    return img


def main():
    m = master()
    out = os.path.join(ROOT, "package")
    os.makedirs(os.path.join(out, "ui", "images"), exist_ok=True)
    for size in (16, 24, 32, 48, 64, 72, 90, 128, 256):
        m.resize((size, size), Image.LANCZOS).save(os.path.join(out, "ui", "images", f"icon_{size}.png"))
    m.resize((64, 64), Image.LANCZOS).save(os.path.join(out, "PACKAGE_ICON.PNG"))
    m.resize((256, 256), Image.LANCZOS).save(os.path.join(out, "PACKAGE_ICON_256.PNG"))
    print("icons written")


if __name__ == "__main__":
    sys.exit(main())
