#!/usr/bin/env python3
"""Renders the vector sources of the brand to the formats that systems and web pages need.

Run it after a change in app-icon/*.svg or brand/*.svg and commit the results, so that
packaging needs no graphics tools. Requires macOS for `iconutil`, `pip install pillow`, and Node,
which fetches resvg.
"""
import io
import shutil
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
ICONS, BRAND = ROOT / "app-icon", ROOT / "brand"
RESVG = ["npx", "--yes", "@resvg/resvg-js-cli@2.6.2-beta.1"]


def render(source: Path, width: int, view_box: str = "") -> Image.Image:
    text = source.read_text()
    if view_box:
        text = text.replace('viewBox="0 0 1024 1024"', f'viewBox="{view_box}"')
        assert view_box in text, source
    with tempfile.TemporaryDirectory() as folder:
        svg, png = Path(folder, "in.svg"), Path(folder, "out.png")
        svg.write_text(text)
        subprocess.run([*RESVG, "--fit-width", str(width), str(svg), str(png)], check=True, stdout=subprocess.DEVNULL)
        return Image.open(io.BytesIO(png.read_bytes())).convert("RGBA")


def icon(size: int, margin: bool) -> Image.Image:
    """macOS expects a margin around the tile; elsewhere it would only make the icon smaller.
    Up to 48 pixels the mark is larger and its thin lines are stronger."""
    source = ICONS / ("thoptera-small.svg" if size <= 48 else "thoptera.svg")
    return render(source, size, "0 0 1024 1024" if margin and size > 32 else "88 88 848 848")


def mac_icon(images: dict[int, Image.Image]) -> None:
    with tempfile.TemporaryDirectory(suffix=".iconset") as folder:
        for size in (16, 32, 128, 256, 512):
            images[size].save(Path(folder, f"icon_{size}x{size}.png"), optimize=True)
            images[size * 2].save(Path(folder, f"icon_{size}x{size}@2x.png"), optimize=True)
        subprocess.run(["iconutil", "-c", "icns", folder, "-o", str(ICONS / "thoptera.icns")], check=True)


def main() -> None:
    mac_sizes, sizes = (16, 32, 64, 128, 256, 512, 1024), (16, 24, 32, 48, 64, 128, 256, 512)
    logos = sorted(BRAND.glob("*.svg"))
    with ThreadPoolExecutor(4) as pool:
        mac = pool.map(lambda size: icon(size, True), mac_sizes)
        other = pool.map(lambda size: icon(size, False), sizes)
        pictures = pool.map(lambda path: render(path, 1600 if "logo" in path.name else 1024), logos)
        mac_icon(dict(zip(mac_sizes, mac)))
        images = dict(zip(sizes, other))
        for size, image in images.items():
            image.save(ICONS / f"thoptera-{size}.png", optimize=True)
        for path, picture in zip(logos, pictures):
            picture.save(path.with_suffix(".png"), optimize=True)
    # Windows asks for no picture above 256 pixels.
    frames = [images[size] for size in sizes[:-1]]
    # GitHub Pages publishes only the folder docs.
    shutil.copy(ICONS / "thoptera-small.svg", ROOT / "docs/favicon.svg")
    images[32].save(ROOT / "docs/favicon.ico", sizes=[(16, 16), (32, 32)], append_images=[images[16]])
    for name in ("thoptera-logo.svg", "thoptera-logo-dark.svg"):
        shutil.copy(BRAND / name, ROOT / "docs/images" / name)
    frames[-1].save(ICONS / "thoptera.ico", sizes=[(size, size) for size in sizes[:-1]], append_images=frames)


if __name__ == "__main__":
    main()
