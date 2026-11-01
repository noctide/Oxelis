"""Flag positions where the recognizer probably dropped glyphs (monospace blocks only).
We do NOT try to auto-fill them: re-recognition of lone braces is unreliable (see notes)."""
import numpy as np
import statistics as st
from layout import vlen

def find_suspects(img, items, meta, lines):
    mono = [b for b in meta["bands"] if b.get("mono")]
    if not mono:
        return []
    cw = st.median(b["cw"] for b in mono)
    pitch, Y0 = meta["pitch"], meta["Y0"]
    pre = meta.get("prefix_w", 0)
    code = [i for i in items if i["x0"] >= min(b["x0"] for b in mono) - 1]
    x_min = min(i["x0"] for i in code)
    med_h = st.median(i["y1"] - i["y0"] for i in code)
    flags = []
    present = set()
    for it in code:
        ln = round(((it["y0"] + it["y1"]) / 2 - Y0) / pitch)
        present.add(ln)
        gap = (it["x1"] - it["x0"]) / cw - vlen(it["text"].strip())
        if gap >= 1.4:
            flags.append(dict(line=ln, kind="short", missing=round(gap), col=pre + round((it["x1"] - x_min) / cw)))
    lo, hi = min(present), max(max(present), meta.get('nlines', 0) - 1) + 3   # look a little past the last row
    bg = np.median(img.reshape(-1, 3), axis=0)
    for ln in range(lo, hi + 1):
        if ln in present:
            continue
        cy = Y0 + ln * pitch
        if cy + med_h / 2 > img.shape[0]:
            break
        xs0 = int(x_min - 2) if pre else max(0, int(x_min - 6 * cw))   # no gutter: lone braces sit left of the first recognized text
        band = img[max(0, int(cy - med_h / 2 - 2)):int(cy + med_h / 2 + 2), xs0:].astype(int)
        if band.size and (np.abs(band - bg).max(axis=2) > 50).any(axis=0).sum() >= 3:
            flags.append(dict(line=ln, kind="blank_ink", missing=None, col=pre))
    return flags
