"""Import run-winocr.ps1 output (Windows.Media.Ocr) as layout items."""
import json, os, statistics as st

def _cjk(c): return ord(c) >= 0x2E80

def _join(a, b):
    return a + ('' if (_cjk(a[-1]) and _cjk(b[0])) else ' ') + b

def win_items(json_path):
    d = json.load(open(json_path, encoding='utf-8-sig'))
    items = []
    for ln in d['lines']:
        words = ln['words'] if isinstance(ln['words'], list) else [ln['words']]   # ConvertTo-Json collapses 1-element lists
        words = [w for w in words if w['t'].strip()]
        if not words: continue
        words.sort(key=lambda w: w['x'])
        h = st.median(w['h'] for w in words)
        segs = [[words[0]]]
        for w in words[1:]:
            prev = segs[-1][-1]
            if w['x'] - (prev['x'] + prev['w']) > 1.6 * h:   # wide gap = separate item (label vs shortcut)
                segs.append([w])
            else:
                segs[-1].append(w)
        for s in segs:
            text = s[0]['t']
            for w in s[1:]: text = _join(text, w['t'])
            items.append(dict(x0=min(w['x'] for w in s), x1=max(w['x'] + w['w'] for w in s),
                              y0=min(w['y'] for w in s), y1=max(w['y'] + w['h'] for w in s), text=text, score=1.0))
    return items

def available(out_dir='winocr_out'):
    if not os.path.isdir(out_dir): return {}
    langs = {}
    for f in os.listdir(out_dir):
        if f.endswith('.json'):
            name, lang, _ = f.rsplit('.', 2)
            langs.setdefault(lang, {})[name] = os.path.join(out_dir, f)
    return langs
