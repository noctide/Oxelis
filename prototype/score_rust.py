"""Score the output of the Rust example (ocr_png) with the same layout + metrics as the Python models."""
import json, sys, os, logging
logging.disable(logging.CRITICAL)
from compare import IMGS, score

jsonl = sys.argv[1]
by_path = {v: k for k, v in IMGS.items()}
res = {}
for line in open(jsonl, encoding='utf-8'):
    d = json.loads(line)
    name = by_path[d['image']]
    items = [dict(x0=i['x0'], y0=i['y0'], x1=i['x1'], y1=i['y1'], text=i['text'].replace('\u25a2', ''), score=i['score']) for i in d['items']]
    cer, sym, lines = score(name, items)
    res[name] = (cer, sym, lines)
if len(sys.argv) > 2 and sys.argv[2] == '--text':
    for n in sys.argv[3:]:
        print(f'===== {n}'); print('\n'.join(res[n][2]))
    sys.exit()
names = list(IMGS)
print(f"{'':20}" + ''.join(f'{n[:9]:>10}' for n in names) + f"{'平均':>9}")
for label, idx, fmt in [('Rust CER', 0, lambda x: f'{x:.1%}'), ('Rust 标点召回', 1, lambda x: f'{x:.0%}')]:
    v = [res[n][idx] for n in names]
    print(f'{label:20}' + ''.join(fmt(x).rjust(10) for x in v) + fmt(sum(v) / len(v)).rjust(9))
