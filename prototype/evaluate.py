import cv2, json, difflib, sys, time
from rapidocr_onnxruntime import RapidOCR
import copy
from layout import reconstruct

ocr = RapidOCR()

def run_ocr(path, scale=1, box_thresh=0.5, text_score=0.5, unclip=1.6):
    img = cv2.imread(path)
    if scale != 1:
        img = cv2.resize(img, None, fx=scale, fy=scale, interpolation=cv2.INTER_CUBIC)
    res, _ = ocr(img, box_thresh=box_thresh, text_score=text_score, unclip_ratio=unclip)
    items = []
    for box, text, score in (res or []):
        xs = [p[0] / scale for p in box]; ys = [p[1] / scale for p in box]
        items.append(dict(x0=min(xs), y0=min(ys), x1=max(xs), y1=max(ys), text=text, score=float(score)))
    return items

truth = open('tests/code.truth.txt').read().split('\n')

def code_metrics(lines, meta):
    # take the band with most items (the code band), slice off gutter columns
    off = meta.get('prefix_w', 0)
    got = [l[off:] if len(l) > off else '' for l in lines]
    while got and not got[0].strip(): got.pop(0)
    while got and not got[-1].strip(): got.pop()
    # align by index
    n = len(truth)
    exact = indent_ok = present = 0
    for i, t in enumerate(truth):
        g = got[i] if i < len(got) else ''
        if g.strip(): present += 1
        if g == t: exact += 1
        if g.strip() and (len(g) - len(g.lstrip())) == (len(t) - len(t.lstrip())): indent_ok += 1
    sim = difflib.SequenceMatcher(None, '\n'.join(truth), '\n'.join(got)).ratio()
    return dict(lines_out=len(got), lines_truth=n, present=present, exact=exact, indent_ok=indent_ok, char_sim=round(sim, 3)), got

if __name__ == '__main__':
    variants = [(1, .5, .5), (2, .5, .5), (2, .3, .3), (3, .3, .3), (3, .2, .2)]
    print('CODE  (scale, box_thresh, text_score) -> metrics')
    best = None
    for v in variants:
        t = time.time()
        items = run_ocr('tests/code.png', *v)
        lines, meta = reconstruct(items)
        m, got = code_metrics(lines, meta)
        print(v, m, f'{time.time()-t:.1f}s')
        if best is None or m['char_sim'] > best[0]['char_sim']: best = (m, v, got)
    print('\nbest variant', best[1])
    print('--- reconstructed vs truth ---')
    for i in range(max(len(truth), len(best[2]))):
        t = truth[i] if i < len(truth) else ''
        g = best[2][i] if i < len(best[2]) else ''
        print(f'{"OK " if t==g else "!! "}|{g}')
        if t != g: print(f'   |{t}   <- truth')

