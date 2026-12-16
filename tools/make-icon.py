"""Regenerate the Windows icon from the transparent mark (pip install resvg-py Pillow)."""
from io import BytesIO
from pathlib import Path

from PIL import Image
from resvg_py import svg_to_bytes

brand = Path(__file__).resolve().parents[1] / "assets" / "brand"
svg = (brand / "oxelis-mark.svg").read_text(encoding="utf-8")
sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
images = [
    Image.open(BytesIO(svg_to_bytes(svg_string=svg, width=s * 4, height=s * 4)))
    .resize((s, s), Image.Resampling.LANCZOS)
    for s in sizes
]
images[-1].save(brand / "oxelis.ico", sizes=[im.size for im in images], append_images=images[:-1])
