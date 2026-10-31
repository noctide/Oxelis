"""Do lower detection thresholds recover lone '{' / '}' lines, and at what cost?"""
import logging
logging.disable(logging.CRITICAL)
from rapidocr import RapidOCR, OCRVersion
from compare import IMGS, score
X='/tmp/claude-0/-home-user-oxelis/af70f7a6-7cc4-5709-b69c-cc345b0b124d/scratchpad/wh/onnxocr_x/onnxocr/models'
base={'Det.model_path':f'{X}/ppocrv5/det/det.onnx','Rec.model_path':f'{X}/ppocrv5/rec/rec.onnx','Rec.rec_keys_path':f'{X}/ppocrv5/ppocrv5_dict.txt',
      'Det.ocr_version':OCRVersion.PPOCRV5,'Rec.ocr_version':OCRVersion.PPOCRV5,'Global.log_level':'error','Global.use_cls':False,
      'Det.limit_type':'max','Det.limit_side_len':960}
combos={'thresh .3 / box .5 (现行)':{}, 'thresh .2 / box .5':{'Det.thresh':0.2}, 'thresh .3 / box .3':{'Det.box_thresh':0.3},
        'thresh .2 / box .3':{'Det.thresh':0.2,'Det.box_thresh':0.3}, 'thresh .15 / box .25':{'Det.thresh':0.15,'Det.box_thresh':0.25}}
for name,extra in combos.items():
    eng=RapidOCR(params={**base,**extra}); cers=[]; syms=[]; boxes=0; braces={}
    for n,p in IMGS.items():
        o=eng(p); items=[]
        if o.boxes is not None:
            for b,t,s in zip(o.boxes,o.txts,o.scores):
                xs=[q[0] for q in b]; ys=[q[1] for q in b]; items.append(dict(x0=min(xs),y0=min(ys),x1=max(xs),y1=max(ys),text=t,score=float(s)))
        boxes+=len(items); c,s_,lines=score(n,items); cers.append(c); syms.append(s_)
        if n in ('real_cs','json'): braces[n]=sum(l.count('{')+l.count('}') for l in lines)
    print(f"{name:26} 平均CER {sum(cers)/len(cers):5.1%}  标点召回 {sum(syms)/len(syms):4.0%}  框数 {boxes:4}  括号个数 real_cs={braces['real_cs']} (应有4) json={braces['json']} (应有4)")
