"""Draws the Oxelis mark (assets/brand/oxelis-mark.svg: two cut-corner planes and the empty centre,
no tile, original colours) into assets/brand/oxelis.ico, in the sizes Windows asks for.
Needs Pillow. The polygons are the ones of the SVG; the centre is transparent here (the SVG's ink
centre is the desktop showing through)."""
from PIL import Image, ImageDraw
import os

GREY, BLUE = (0x5F, 0x6B, 0x77, 255), (0x60, 0x78, 0xFE, 255)
BACK = [(83, 51), (175, 51), (175, 143), (143, 175), (51, 175), (51, 83)]
FRONT = [(113, 81), (205, 81), (205, 173), (173, 205), (81, 205), (113, 113)]
CENTRE = [(113, 81), (175, 81), (175, 143), (143, 175), (81, 175), (81, 113)]
# the mark fills 51..205 of 256: crop to it with a little room so that small sizes use their pixels
LO, HI = 40, 216


def render(size):
    big = size * 8
    k = big / (HI - LO)
    pts = lambda poly: [((x - LO) * k, (y - LO) * k) for x, y in poly]
    back = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    ImageDraw.Draw(back).polygon(pts(BACK), fill=GREY)
    front = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    ImageDraw.Draw(front).polygon(pts(FRONT), fill=BLUE)
    # where the planes overlap the centre is empty: take the centre out of both
    hole = Image.new("L", (big, big), 0)
    ImageDraw.Draw(hole).polygon(pts(CENTRE), fill=255)
    out = Image.alpha_composite(back, front)
    px, hp = out.load(), hole.load()
    for y in range(big):
        for x in range(big):
            if hp[x, y]:
                px[x, y] = (0, 0, 0, 0)
    return out.resize((size, size), Image.LANCZOS)


root = os.path.join(os.path.dirname(__file__), "..", "assets", "brand")
sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
imgs = [render(s) for s in sizes]
imgs[-1].save(os.path.join(root, "oxelis.ico"), format="ICO", sizes=[(s, s) for s in sizes], append_images=imgs[:-1])
imgs[-1].save(os.path.join(root, "oxelis-256.png"))
print("written", os.path.join(root, "oxelis.ico"))
