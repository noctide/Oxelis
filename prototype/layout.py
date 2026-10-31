"""Faithful-layout reconstruction: OCR boxes -> monospace text grid.

Pure python (no OCR dependency). Input items: dict(x0,y0,x1,y1,text,score).
"""
import re
import statistics as st


def vlen(s):
    """Visual width in grid cells (CJK / fullwidth = 2)."""
    return sum(2 if ord(c) >= 0x2E80 else 1 for c in s)


def merge_intervals(ivs, gap):
    ivs = sorted(ivs)
    out = [list(ivs[0])]
    for a, b in ivs[1:]:
        if a - out[-1][1] < gap:
            out[-1][1] = max(out[-1][1], b)
        else:
            out.append([a, b])
    return out


def cluster_rows(items):
    """Same row = centers agree within 0.4 x text height (overlap tests merge tight 2-line items)."""
    cy = lambda i: (i["y0"] + i["y1"]) / 2
    items = sorted(items, key=cy)
    rows = []
    for it in items:
        h = it["y1"] - it["y0"]
        if rows:
            r = rows[-1]
            rc = st.median(cy(i) for i in r)
            rh = st.median(i["y1"] - i["y0"] for i in r)
            if abs(cy(it) - rc) <= 0.4 * min(rh, h):
                r.append(it)
                continue
        rows.append([it])
    return rows


def row_center(r):
    return (min(i["y0"] for i in r) + max(i["y1"] for i in r)) / 2


def split_gutter(items):
    """Detect a line-number gutter: a left strip of right-aligned, increasing integers.
    Returns (gutter_items, rest_items)."""
    nums = [i for i in items if re.fullmatch(r"\d{1,4}", i["text"].strip())]
    others = [i for i in items if i not in nums]
    if len(nums) < 3 or not others:
        return [], items
    med_x0 = st.median(i["x0"] for i in others)
    med_h = st.median(i["y1"] - i["y0"] for i in items)
    cand = [i for i in nums if i["x1"] < med_x0]
    if len(cand) < 3:
        return [], items
    # right edges aligned
    xr = st.median(i["x1"] for i in cand)
    cand = [i for i in cand if abs(i["x1"] - xr) <= 0.8 * med_h]
    cand.sort(key=lambda i: i["y0"])
    vals = [int(i["text"]) for i in cand]
    if len(cand) < 3 or any(b <= a for a, b in zip(vals, vals[1:])):
        return [], items
    gset = {id(i) for i in cand}
    return cand, [i for i in items if id(i) not in gset]


def looks_mono(its):
    ratios = [(i["x1"] - i["x0"]) / vlen(i["text"]) for i in its if vlen(i["text"]) >= 4]
    if len(ratios) < 4:
        return False
    m = st.median(ratios)
    return sum(abs(r - m) <= 0.06 * m for r in ratios) / len(ratios) >= 0.6


def _groups(its, key, tol):
    xs = sorted(its, key=key)
    if not xs:
        return []
    gs = [[xs[0]]]
    for it in xs[1:]:
        if key(it) - key(gs[-1][-1]) <= tol:
            gs[-1].append(it)
        else:
            gs.append([it])
    return gs


def snap_edges(its, cw, tol_factor=1.0, use_right=True):
    """Alignment detection for proportional text (menus, lists, UI):
    items sharing a left edge land on the same column; items sharing a right edge
    (right-aligned shortcuts, prices) land on the same end column.
    Sets it['_x0e'] = effective left x used for column placement."""
    tol = max(tol_factor * cw, 3.0 if tol_factor < 1 else 4.0)
    left = {}
    # A leading space in the recognized text usually means an icon sits left of the text:
    # its box starts at the icon, not at the text. Cluster on the plain items first,
    # then attach icon-prefixed items to the nearest plain left edge.
    plain = [i for i in its if not i["text"][:1].isspace()]
    lead = [i for i in its if i["text"][:1].isspace()]
    centers = []
    for g in _groups(plain, lambda i: i["x0"], tol):
        c = st.median(i["x0"] for i in g)
        centers.append((len(g), c))          # singletons are valid anchors for icon-prefixed items
        if len(g) >= 2:
            for i in g:
                left[id(i)] = (len(g), c)
    lead_tol = 4 * cw if use_right else tol  # code: a leading space is an OCR artifact, not an icon
    for i in lead:
        near = [(abs(i["x0"] - c), n, c) for n, c in centers if abs(i["x0"] - c) <= lead_tol]
        if near:
            _, n, c = min(near)
            left[id(i)] = (n, c)
    right = {}
    for g in (_groups(its, lambda i: i["x1"], tol) if use_right else []):
        if len(g) >= 3:
            c = st.median(i["x1"] for i in g)
            for i in g:
                right[id(i)] = (len(g), c)
    for i in its:
        l, r = left.get(id(i)), right.get(id(i))
        if l and (not r or l[0] >= r[0]):
            i["_x0e"] = l[1]
        elif r:
            i["_xend"] = r[1]                      # align by the END column, not by the guessed start
            i["_x0e"] = r[1] - (i["x1"] - i["x0"])


def snap_indents(cols, unit_candidates=(2, 3, 4, 8)):
    """cols: leading columns of each row. Returns a snapped copy (code-like only)."""
    nz = [c for c in cols if c > 0]
    if len(nz) < 3:
        return cols
    best, best_err = None, 1e9
    for u in unit_candidates:
        err = sum(min(c % u, u - c % u) for c in nz) / len(nz)
        # prefer larger unit when equally good
        if err < best_err - 1e-9 or (abs(err - best_err) < 1e-9 and best and u > best):
            best, best_err = u, err
    if best is None or best_err > 0.6:
        return cols
    return [round(c / best) * best if abs(c - round(c / best) * best) <= 1 else c for c in cols]


def reconstruct(items, snap=True):
    """Returns (lines, meta). meta has band info and per-line row refs."""
    items = [i for i in items if i["text"].strip()]
    if not items:
        return [], {}
    gutter, items = split_gutter(items)
    if not items:
        return [], {}
    hs = [i["y1"] - i["y0"] for i in items]
    med_h = st.median(hs)

    # --- bands (x-cut): independent column groups (gutter / sidebar / table column)
    bands = merge_intervals([(i["x0"], i["x1"]) for i in items], 2.5 * med_h)
    def band_of(it):
        for bi, (a, b) in enumerate(bands):
            if a - 1 <= it["x0"] <= b + 1:
                return bi
        return 0
    cws_all = [(i["x1"] - i["x0"]) / vlen(i["text"]) for i in items if vlen(i["text"]) >= 3]
    cw_global = st.median(cws_all) if cws_all else med_h * 0.55
    band_info = []
    for bi, (a, b) in enumerate(bands):
        its = [i for i in items if band_of(i) == bi]
        c = [(i["x1"] - i["x0"]) / vlen(i["text"]) for i in its if vlen(i["text"]) >= 3]
        cw = st.median(c) if c else cw_global
        band_info.append(dict(x0=a, x1=b, cw=cw, n=len(its)))
    for bi in range(len(bands)):
        its = [i for i in items if band_of(i) == bi]
        if snap:
            if looks_mono(its):
                snap_edges(its, band_info[bi]["cw"], 0.45, False)   # code: same indent must land on same column
            else:
                snap_edges(its, band_info[bi]["cw"])
    for bi, info in enumerate(band_info):   # reference = leftmost *aligned* edge, not the jittery raw one
        info["x0"] = min(i.get("_x0e", i["x0"]) for i in items if band_of(i) == bi)
    X0 = min(info["x0"] for info in band_info)
    for bi in band_info:
        bi["off"] = round((bi["x0"] - X0) / cw_global)

    # --- rows per band, then onto a shared line grid
    band_rows = []
    pitches = []
    for bi in range(len(bands)):
        rows = cluster_rows([i for i in items if band_of(i) == bi])
        band_rows.append(rows)
        cs = [row_center(r) for r in rows]
        d = [b - a for a, b in zip(cs, cs[1:])]
        if d:
            small = [x for x in d if x < 2.2 * st.median(d)]
            pitches.append(st.median(small))
    pitch = min(pitches) if pitches else med_h * 1.4
    pitch = max(pitch, 1.15 * med_h)   # tiny pitches come from jittery small text, not real lines
    Y0 = min(row_center(r) for rows in band_rows for r in rows) - 0  # first row center
    # (first row defines line 0)
    lines_map = {}  # lineno -> list of (band, row)
    for bi, rows in enumerate(band_rows):
        last = -1
        for r in rows:
            ln = round((row_center(r) - Y0) / pitch)
            if ln <= last:
                ln = last + 1
            last = ln
            lines_map.setdefault(ln, []).append((bi, r))

    # --- indent snapping per band (code-like bands only)
    if snap:
        for bi, rows in enumerate(band_rows):
            info = band_info[bi]
            ratios = [(i["x1"] - i["x0"]) / vlen(i["text"]) for r in rows for i in r if vlen(i["text"]) >= 4]
            # robust: most items share the same per-char width (items that lost glyphs are outliers)
            if len(ratios) >= 4:
                m = st.median(ratios)
                mono_like = sum(abs(r - m) <= 0.06 * m for r in ratios) / len(ratios) >= 0.6
            else:
                mono_like = False
            info["mono"] = mono_like
            if mono_like:
                firsts = [round((min(i.get("_x0e", i["x0"]) for i in r) - info["x0"]) / info["cw"]) for r in rows]
                snapped = snap_indents(firsts)
                for r, c0, c1 in zip(rows, firsts, snapped):
                    for i in r:
                        i["_shift"] = (c1 - c0) * info["cw"]

    # --- gutter: place numbers on the shared grid, infer missed ones from the sequence
    gnum = {}
    for g in gutter:
        ln = round(((g["y0"] + g["y1"]) / 2 - Y0) / pitch)
        gnum[ln] = int(g["text"])
    prefix_w = 0
    gutter_inferred = 0
    nlines = max(max(lines_map), max(gnum) if gnum else 0) + 1   # gutter may reveal rows OCR missed
    if gnum:
        offs = [n - ln for ln, n in gnum.items()]
        off = st.median(offs)
        for ln in range(nlines):
            if ln not in gnum and ln + off >= 1:
                gnum[ln] = int(ln + off)
                gutter_inferred += 1
        prefix_w = len(str(max(gnum.values()))) + 2

    # --- render
    out = []
    for ln in range(nlines):
        cur = ""
        for bi, r in sorted(lines_map.get(ln, []), key=lambda t: t[0]):
            info = band_info[bi]
            for it in sorted(r, key=lambda i: i.get("_x0e", i["x0"])):
                if "_xend" in it:
                    col = info["off"] + round((it["_xend"] - info["x0"]) / info["cw"]) - vlen(it["text"].strip())
                else:
                    col = info["off"] + round((it.get("_x0e", it["x0"]) + it.get("_shift", 0) - info["x0"]) / info["cw"])
                if col <= len(cur):
                    col = len(cur) + (1 if cur.strip() else 0)
                cur += " " * (col - len(cur)) + it["text"].strip()
        pre = (str(gnum[ln]).rjust(prefix_w - 2) + "  ") if ln in gnum else " " * prefix_w
        out.append((pre + cur).rstrip() if prefix_w else cur.rstrip())
    # UI / prose (no gutter, no monospace band): collapse runs of blank lines to one.
    # Code keeps exact blank lines: they map to real source lines / gutter numbers.
    if not prefix_w and not any(b.get("mono") for b in band_info):
        compact = []
        for l in out:
            if not l.strip() and compact and not compact[-1].strip():
                continue
            compact.append(l)
        while compact and not compact[0].strip():
            compact.pop(0)
        out = compact
    meta = dict(nlines=nlines, prefix_w=prefix_w, gutter_inferred=gutter_inferred, bands=band_info, pitch=pitch, cw=cw_global, Y0=Y0, lines_map={k: [bi for bi, _ in v] for k, v in lines_map.items()})
    return out, meta
