"""Hybrid OCR: PP-OCR for layout/UI, Tesseract re-reads monospace (code) regions."""
import copy, cv2
from evaluate import run_ocr
from layout import reconstruct, split_gutter
from compare import tess_items, score, IMGS

def tess_crop(img, psm=6, scale=2):
    import compare
    cv2.imwrite('/tmp/_crop.png', img)
    return compare.tess_items('/tmp/_crop.png', psm, scale)

def hybrid(path):
    img = cv2.imread(path)
    items = run_ocr(path, 1)
    lines, meta = reconstruct(copy.deepcopy(items))
    if not any(b.get('mono') for b in meta['bands']):
        return items, False
    gut, rest = split_gutter([dict(i) for i in items])
    # Guard: only when monospace text dominates the image and has no CJK
    # (a code-styled column inside a UI table must not trigger the code path)
    n_mono = sum(b['n'] for b in meta['bands'] if b.get('mono'))
    has_cjk = any(ord(c) >= 0x2E80 for i in rest for c in i['text'])
    if n_mono / max(1, len(rest)) < 0.6 or has_cjk:
        return items, False
    gut_right = max((g['x1'] for g in gut), default=-1)
    x_off = int(gut_right + 3) if gut else 0
    pitch = meta['pitch']
    y0 = max(0, int(min(i['y0'] for i in rest) - 2 * pitch)); y1 = min(img.shape[0], int(max(i['y1'] for i in rest) + 2 * pitch))
    crop = img[y0:y1, x_off:]
    new = tess_crop(crop)
    for n in new:
        n['x0'] += x_off; n['x1'] += x_off; n['y0'] += y0; n['y1'] += y0
    keep = [i for i in items if any(i['x0'] == g['x0'] and i['y0'] == g['y0'] for g in gut)]
    return keep + new, True

if __name__ == '__main__':
    import pickle
    texts = pickle.load(open('compare_texts.pkl', 'rb'))
    print(f"{'图':8}{'PP-OCR':>9}{'混合':>9}   标点召回 PP-OCR → 混合")
    for name, p in IMGS.items():
        base = texts[('PP-OCR (RapidOCR 内置)', name)]
        items, used = hybrid(p)
        cer, sym, lines = score(name, items)
        from compare import flat, lev
        b_cer, b_sym, _ = score(name, run_ocr(p, 1))
        print(f"{name:8}{b_cer:9.1%}{cer:9.1%}   {b_sym:.0%} → {sym:.0%}   {'(代码块已用 Tesseract 重读)' if used else '(未触发)'}")
        if name in ('code', 'json'):
            print('\n'.join('    |' + l for l in lines))
