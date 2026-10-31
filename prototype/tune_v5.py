"""Speed/accuracy trade-off of the detection resize rule and the angle classifier (PP-OCRv5 mobile)."""
import logging, time, statistics
logging.disable(logging.CRITICAL)
from rapidocr import RapidOCR, OCRVersion
from compare import IMGS, score
X='/tmp/claude-0/-home-user-oxelis/af70f7a6-7cc4-5709-b69c-cc345b0b124d/scratchpad/wh/onnxocr_x/onnxocr/models'
base={'Det.model_path':f'{X}/ppocrv5/det/det.onnx','Rec.model_path':f'{X}/ppocrv5/rec/rec.onnx',
      'Rec.rec_keys_path':f'{X}/ppocrv5/ppocrv5_dict.txt','Det.ocr_version':OCRVersion.PPOCRV5,'Rec.ocr_version':OCRVersion.PPOCRV5,
      'Global.log_level':'error'}
variants={
 'min736 + cls (默认)':   {},
 'min736, 无 cls':        {'Global.use_cls':False},
 'max960, 无 cls':        {'Global.use_cls':False,'Det.limit_type':'max','Det.limit_side_len':960},
 'max1280, 无 cls':       {'Global.use_cls':False,'Det.limit_type':'max','Det.limit_side_len':1280},
 'min480, 无 cls':        {'Global.use_cls':False,'Det.limit_side_len':480},
 'min320, 无 cls':        {'Global.use_cls':False,'Det.limit_side_len':320},
}
def items_of(out):
    r=[]
    if out.boxes is None: return r
    for b,t,s in zip(out.boxes,out.txts,out.scores):
        xs=[p[0] for p in b]; ys=[p[1] for p in b]
        r.append(dict(x0=min(xs),y0=min(ys),x1=max(xs),y1=max(ys),text=t,score=float(s)))
    return r
print(f"{'variant':22}{'平均CER':>9}{'标点召回':>9}{'平均耗时s':>11}{'最长s':>8}")
for name,extra in variants.items():
    eng=RapidOCR(params={**base,**extra}); eng(IMGS['code'])
    cers=[];syms=[];ts=[]
    for n,p in IMGS.items():
        t=time.time(); out=eng(p); ts.append(time.time()-t)
        c,s,_=score(n,items_of(out)); cers.append(c); syms.append(s)
    print(f"{name:22}{sum(cers)/len(cers):9.1%}{sum(syms)/len(syms):9.0%}{sum(ts)/len(ts):11.2f}{max(ts):8.2f}")
