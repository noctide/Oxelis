"""Compare PP-OCR generations (v3 / v5 / v6) on the labelled screenshots.
Models come from PyPI wheels (rapidocr-onnxruntime 1.2.3, rapidocr 3.10.0, onnxocr 4.0.0)."""
import copy, os, sys, time, logging, pickle
logging.disable(logging.CRITICAL)
from compare import IMGS, score
from evaluate import run_ocr          # PP-OCRv3 via rapidocr_onnxruntime

X = os.environ.get('ONNXOCR_DIR', '/tmp/claude-0/-home-user-oxelis/af70f7a6-7cc4-5709-b69c-cc345b0b124d/scratchpad/wh/onnxocr_x/onnxocr/models')

def rapid(params):
    from rapidocr import RapidOCR, OCRVersion
    ver = {'PP-OCRv5': OCRVersion.PPOCRV5, 'PP-OCRv6': OCRVersion.PPOCRV6}
    params = {k: (ver[v] if k.endswith('ocr_version') else v) for k, v in params.items()}
    eng = RapidOCR(params={**params, 'Global.log_level': 'error'})
    def run(path):
        out = eng(path)
        items = []
        if out.boxes is None: return items
        for box, txt, sc in zip(out.boxes, out.txts, out.scores):
            xs = [p[0] for p in box]; ys = [p[1] for p in box]
            items.append(dict(x0=min(xs), y0=min(ys), x1=max(xs), y1=max(ys), text=txt, score=float(sc)))
        return items
    return run

ENGINES = {
    'v3 mobile (旧，之前测的)': lambda p: run_ocr(p, 1),
    'v5 mobile':   rapid({'Det.model_path': f'{X}/ppocrv5/det/det.onnx', 'Rec.model_path': f'{X}/ppocrv5/rec/rec.onnx',
                          'Rec.rec_keys_path': f'{X}/ppocrv5/ppocrv5_dict.txt', 'Det.ocr_version': 'PP-OCRv5', 'Rec.ocr_version': 'PP-OCRv5'}),
    'v6 tiny':     rapid({'Det.model_path': f'{X}/ppocrv6/tiny/det/det.onnx', 'Rec.model_path': f'{X}/ppocrv6/tiny/rec/rec.onnx',
                          'Rec.rec_keys_path': f'{X}/ppocrv6/ppocrv6_tiny_dict.txt', 'Det.ocr_version': 'PP-OCRv6', 'Rec.ocr_version': 'PP-OCRv6'}),
    'v6 small':    rapid({}),     # bundled default
}

if __name__ == '__main__':
    names = list(IMGS)
    res, texts = {}, {}
    for en, fn in ENGINES.items():
        try:
            fn(IMGS['code'])      # warm-up / fail fast
        except Exception as e:
            print(f'!! {en}: {type(e).__name__}: {e}'); continue
        for n, p in IMGS.items():
            t = time.time(); items = fn(p); dt = time.time() - t
            cer, sym, lines = score(n, items)
            res[(en, n)] = (cer, sym, dt); texts[(en, n)] = lines
    engines = [e for e in ENGINES if (e, names[0]) in res]
    def table(title, idx, fmt):
        print(f'\n{title}'); print(f"{'':24}" + ''.join(f'{n[:9]:>10}' for n in names) + f"{'平均':>9}")
        for e in engines:
            v = [res[(e, n)][idx] for n in names]
            print(f'{e:24}' + ''.join(fmt(x).rjust(10) for x in v) + fmt(sum(v) / len(v)).rjust(9))
    table('字符错误率 CER（越低越好）', 0, lambda x: f'{x:.1%}')
    table('标点符号召回率（越高越好）', 1, lambda x: f'{x:.0%}')
    table('耗时（秒，本容器 CPU）', 2, lambda x: f'{x:.2f}')
    pickle.dump(texts, open('compare_models_texts.pkl', 'wb'))
