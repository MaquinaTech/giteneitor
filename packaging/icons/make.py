"""The icons for Windows and Linux, from the one for macOS (needs Pillow):

swift scripts/make-icon.swift target/AppIcon.iconset
python3 packaging/icons/make.py target/AppIcon.iconset
"""

import pathlib
import sys

from PIL import Image

folder = pathlib.Path(__file__).parent
icon = Image.open(pathlib.Path(sys.argv[1]) / "icon_512x512@2x.png").convert("RGBA")
# macOS leaves a wide margin around its icons; elsewhere they fill their space.
margin = 68
icon = icon.crop((margin, margin, icon.width - margin, icon.height - margin))
for size in (128, 256, 512):
    icon.resize((size, size), Image.LANCZOS).save(folder / f"giteneitor-{size}.png", optimize=True)
sizes = [16, 20, 24, 32, 40, 48, 64, 256]
images = [icon.resize((size, size), Image.LANCZOS) for size in sizes]
images[-1].save(folder / "giteneitor.ico", sizes=[(size, size) for size in sizes], append_images=images[:-1])
