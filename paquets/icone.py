"""Dessine l'icône : des couches de terrain empilées, vues de dessus.

    python3 paquets/icone.py
"""

from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

SIDE = 1024
LAYERS = [
    (0.16, (62, 104, 74)),
    (0.34, (104, 140, 86)),
    (0.52, (176, 152, 98)),
    (0.70, (206, 188, 150)),
    (0.87, (248, 246, 240)),
]

folder = Path(__file__).parent
axis = (np.arange(SIDE) + 0.5) / SIDE
x, y = np.meshgrid(axis, axis)


def hill(cx, cy, rx, ry, turn):
    c, s = np.cos(turn), np.sin(turn)
    u, v = (x - cx) * c + (y - cy) * s, (y - cy) * c - (x - cx) * s
    return np.exp(-((u / rx) ** 2 + (v / ry) ** 2))


height = np.maximum(hill(0.42, 0.44, 0.33, 0.27, 0.5), 0.78 * hill(0.70, 0.68, 0.22, 0.20, 0.0))
height += 0.03 * np.sin(x * 17 + 1) * np.cos(y * 15)
height /= height.max()

image = Image.new("RGB", (SIDE, SIDE), (38, 62, 70))
for level, color in LAYERS:
    # Bord adouci sur un pixel environ, malgré la pente variable.
    gy, gx = np.gradient(height)
    edge = np.clip((height - level) / (np.hypot(gx, gy) + 1e-6) + 0.5, 0, 1)
    mask = Image.fromarray((edge * 255).astype(np.uint8))
    shadow = Image.new("L", (SIDE, SIDE))
    shadow.paste(mask, (14, 20))
    shadow = shadow.filter(ImageFilter.GaussianBlur(16)).point(lambda v: int(v * 0.55))
    image.paste((10, 18, 20), mask=shadow)
    image.paste(color, mask=mask)

corners = Image.new("L", (SIDE * 2, SIDE * 2))
margin = 2 * 40
ImageDraw.Draw(corners).rounded_rectangle(
    (margin, margin, 2 * SIDE - margin, 2 * SIDE - margin), radius=2 * 200, fill=255
)
image.putalpha(corners.resize((SIDE, SIDE), Image.LANCZOS))

image.save(folder / "icone.icns")
image.save(folder / "icone.ico", sizes=[(n, n) for n in (16, 24, 32, 48, 64, 128, 256)])
image.resize((256, 256), Image.LANCZOS).save(folder / "icone.png", optimize=True)
