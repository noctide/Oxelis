"""Regenerate the Windows icon from the monochrome SVG (pip install resvg-py Pillow)."""
from io import BytesIO
from pathlib import Path
from xml.etree import ElementTree

from PIL import Image
from resvg_py import svg_to_bytes

brand = Path(__file__).resolve().parents[1] / "assets" / "brand"
svg = (brand / "oxelis-mark.svg").read_text(encoding="utf-8")
color = ElementTree.fromstring(svg).attrib["stroke"]


def render(size):
    png = svg_to_bytes(svg_string=svg, width=size, height=size)
    # Constant RGB even under transparent pixels keeps the embedded PNGs small.
    image = Image.new("RGBA", (size, size), color)
    image.putalpha(Image.open(BytesIO(png)).getchannel("A"))
    return image


images = [render(s) for s in (16, 20, 24, 32, 40, 48, 64, 96, 128, 256)]
images[-1].save(brand / "oxelis.ico", sizes=[im.size for im in images], append_images=images[:-1])
