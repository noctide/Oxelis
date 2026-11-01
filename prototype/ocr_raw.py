import json,sys,time
from rapidocr_onnxruntime import RapidOCR
ocr=RapidOCR()
out={}
for k in ['code','web','table']:
    t=time.time()
    res,_=ocr(f'tests/{k}.png')
    dt=time.time()-t
    items=[]
    for box,text,score in (res or []):
        xs=[p[0] for p in box]; ys=[p[1] for p in box]
        items.append(dict(x0=min(xs),y0=min(ys),x1=max(xs),y1=max(ys),text=text,score=float(score)))
    out[k]=items
    print(f'== {k}: {len(items)} boxes, {dt:.2f}s')
    for it in items: print(f"  x{it['x0']:.0f}-{it['x1']:.0f} y{it['y0']:.0f}-{it['y1']:.0f}  {it['text']!r}")
json.dump(out,open('ocr_raw.json','w'),ensure_ascii=False)
