import copy, csv, io, subprocess, sys, time, statistics as st
from collections import Counter
import cv2
from evaluate import run_ocr
from layout import reconstruct
from winocr_import import win_items, available

IMGS = {'code':'tests/code.png','web':'tests/web.png','table':'tests/table.png',
        'chrome':'tests/real_chrome.png','params':'tests/real_params.png','json':'tests/real_json.png',
        'real_cs':'tests/real_cs.png','real_bilingual':'tests/real_bilingual.png','real_mix':'tests/real_mix.png','real_zhfix':'tests/real_zhfix.png'}
SYM = set('{}[]()<>=;:,.\'"|/\\-_+*%&!?#')

def lev(a, b):
    prev = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        cur = [i]
        for j, cb in enumerate(b, 1):
            cur.append(min(prev[j] + 1, cur[-1] + 1, prev[j - 1] + (ca != cb)))
        prev = cur
    return prev[-1]

def flat(s): return ''.join(s.split())

def tess_items(path, psm, scale=2, lang='eng+chi_sim'):
    img = cv2.imread(path)
    img = cv2.resize(img, None, fx=scale, fy=scale, interpolation=cv2.INTER_CUBIC)
    cv2.imwrite('/tmp/_t.png', img)
    out = subprocess.run(['tesseract', '/tmp/_t.png', 'stdout', '-l', lang, '--psm', str(psm), 'tsv'],
                         capture_output=True, text=True).stdout
    rows = list(csv.DictReader(io.StringIO(out), delimiter='\t', quoting=csv.QUOTE_NONE))
    words = [r for r in rows if r['level'] == '5' and r['text'].strip() and float(r['conf']) >= 0]
    lines = {}
    for w in words:
        lines.setdefault((w['block_num'], w['par_num'], w['line_num']), []).append(w)
    items = []
    for ws in lines.values():
        ws.sort(key=lambda w: int(w['left']))
        h = st.median(int(w['height']) for w in ws)
        seg = [ws[0]]
        for w in ws[1:]:
            gap = int(w['left']) - (int(seg[-1]['left']) + int(seg[-1]['width']))
            if gap > 1.6 * h:           # large gap = separate item (menu label vs shortcut)
                items.append(seg); seg = [w]
            else:
                seg.append(w)
        items.append(seg)
    out_items = []
    for seg in items:
        x0 = min(int(w['left']) for w in seg); x1 = max(int(w['left']) + int(w['width']) for w in seg)
        y0 = min(int(w['top']) for w in seg); y1 = max(int(w['top']) + int(w['height']) for w in seg)
        out_items.append(dict(x0=x0/scale, x1=x1/scale, y0=y0/scale, y1=y1/scale,
                              text=' '.join(w['text'] for w in seg), score=1.0))
    return out_items

ENGINES = {
    'PP-OCR (RapidOCR 内置)': lambda p: run_ocr(p, 1),
    'Tesseract psm6 ×2':      lambda p: tess_items(p, 6),
    'Tesseract psm11 ×2':     lambda p: tess_items(p, 11),
}

def score(name, items):
    lines, _ = reconstruct(copy.deepcopy(items)) if items else ([], {})
    got = flat('\n'.join(lines)); tr = flat(open(f'truth/{name}.txt', encoding='utf-8').read())
    cer = lev(tr, got) / len(tr)
    ts = Counter(c for c in tr if c in SYM); gs = Counter(c for c in got if c in SYM)
    sym = sum(min(gs[c], n) for c, n in ts.items()) / max(1, sum(ts.values()))
    return cer, sym, lines

if __name__ == '__main__':
    res = {}; texts = {}
    for lang, files in available().items():            # Windows.Media.Ocr results, if the user ran run-winocr.ps1
        ENGINES[f'Windows OCR ({lang})'] = (lambda l, fl: (lambda p, n=None: win_items(fl[n]) if n in fl else []))(lang, files)
    for en, fn in ENGINES.items():
        for name, p in IMGS.items():
            t = time.time(); items = fn(p, name) if en.startswith('Windows') else fn(p); dt = time.time() - t
            cer, sym, lines = score(name, items)
            res[(en, name)] = (cer, sym, dt); texts[(en, name)] = lines
    names = list(IMGS)
    print('字符错误率 CER（越低越好）')
    print(f"{'引擎':26}" + ''.join(f'{n:>8}' for n in names) + f"{'平均':>8}")
    for en in ENGINES:
        v = [res[(en, n)][0] for n in names]
        print(f'{en:26}' + ''.join(f'{x:8.1%}' for x in v) + f'{sum(v)/len(v):8.1%}')
    print('\n标点符号召回率（越高越好）')
    for en in ENGINES:
        v = [res[(en, n)][1] for n in names]
        print(f'{en:26}' + ''.join(f'{x:8.0%}' for x in v) + f'{sum(v)/len(v):8.0%}')
    print('\n耗时（秒）')
    for en in ENGINES:
        v = [res[(en, n)][2] for n in names]
        print(f'{en:26}' + ''.join(f'{x:8.1f}' for x in v))
    import pickle; pickle.dump(texts, open('compare_texts.pkl', 'wb'))
