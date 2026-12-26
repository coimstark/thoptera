#!/usr/bin/env python3
"""Renders the Thoptera app icon to the formats each platform installs.

Run after editing apps/native-desktop/app-icon/thoptera.svg and commit the results, so that
packaging needs no graphics tools. Requires `pip install cairosvg pillow`.
"""
import io
import struct
from pathlib import Path

import cairosvg
from PIL import Image

ICON_DIR = Path(__file__).resolve().parent.parent / "apps/native-desktop/app-icon"
SOURCE = ICON_DIR / "thoptera.svg"
# ICNS type codes that hold PNG data, with their pixel sizes.
ICNS_TYPES = [
    (b"icp4", 16), (b"icp5", 32), (b"ic07", 128), (b"ic08", 256), (b"ic09", 512),
    (b"ic10", 1024), (b"ic11", 32), (b"ic12", 64), (b"ic13", 256), (b"ic14", 512),
]


def png(size: int) -> bytes:
    return cairosvg.svg2png(url=str(SOURCE), output_width=size, output_height=size)


def main() -> None:
    images = {size: png(size) for size in (16, 32, 48, 64, 128, 256, 512, 1024)}
    for size in (256, 512):
        (ICON_DIR / f"thoptera-{size}.png").write_bytes(images[size])
    body = b"".join(code + struct.pack(">I", len(images[size]) + 8) + images[size] for code, size in ICNS_TYPES)
    (ICON_DIR / "thoptera.icns").write_bytes(b"icns" + struct.pack(">I", len(body) + 8) + body)
    sizes = [16, 32, 48, 64, 128, 256]
    frames = [Image.open(io.BytesIO(images[size])) for size in sizes]
    frames[-1].save(
        ICON_DIR / "thoptera.ico", sizes=[(s, s) for s in sizes], append_images=frames[:-1]
    )


if __name__ == "__main__":
    main()
