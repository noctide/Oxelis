import copy, cv2
from PIL import Image, ImageDraw, ImageFont
from evaluate import run_ocr, ocr
from layout import reconstruct
from flags import find_suspects

FONT = ImageFont.truetype('/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf', 17)
LABEL = ImageFont.truetype('/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc', 15)
CJK = ImageFont.truetype('/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc', 16)
SM = ImageFont.truetype('/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc', 13)

def one(name):
    path = f'tests/{name}.png'
    img = cv2.imread(path)
    items = run_ocr(path)
    lines, meta = reconstruct(copy.deepcopy(items))
    flags = find_suspects(img, items, meta, lines)
    return Image.open(path).convert('RGB'), lines, flags

def panel(name, title):
    shot, lines, flags = one(name)
    cwid = FONT.getlength('M'); lh = 24
    fl = {}
    for f in flags: fl.setdefault(f['line'], []).append(f)
    w_txt = int(max([sum(2 if ord(c) >= 0x2E80 else 1 for c in l) for l in lines] + [20]) * cwid) + 40
    h = max(shot.height, lh * len(lines) + 20)
    W = shot.width + w_txt + 30
    im = Image.new('RGB', (W, h + 44), '#f4f5f7'); d = ImageDraw.Draw(im)
    d.text((10, 10), f'{title}  —  左：截屏    右：识别文字区（版式重建）', font=LABEL, fill='#222')
    im.paste(shot, (10, 40))
    x0 = shot.width + 30
    d.rectangle([x0 - 6, 40, W - 8, 40 + lh * len(lines) + 12], fill='#ffffff', outline='#c9ccd3')
    for i, l in enumerate(lines):
        y = 46 + i * lh
        if i in fl:
            d.rectangle([x0 - 4, y - 2, W - 10, y + lh - 3], fill='#fff1d6')
        col = 0
        for ch in l:
            wide = ord(ch) >= 0x2E80
            d.text((x0 + col * cwid, y), ch, font=CJK if wide else FONT, fill='#1d2433')
            col += 2 if wide else 1
        for f in fl.get(i, []):
            cx = x0 + (f['col'] + (0 if f['kind'] == 'blank_ink' else 1)) * cwid
            d.rectangle([cx, y + 1, cx + cwid, y + lh - 5], outline='#e08a00', width=2)
            d.text((W - 170, y + 3), '疑似缺字符' if f['kind'] == 'short' else '该行有内容未识别', font=SM, fill='#b36a00')
    return im, lines, flags

if __name__ == '__main__':
    ims = []
    for n, t in [('code', '代码'), ('web', '两栏网页'), ('table', '表格')]:
        im, lines, flags = panel(n, t); ims.append(im)
        print(f'--- {n}  flags={flags}')
        print('\n'.join(lines))
    W = max(i.width for i in ims); H = sum(i.height for i in ims)
    out = Image.new('RGB', (W, H), '#f4f5f7'); y = 0
    for i in ims: out.paste(i, (0, y)); y += i.height
    out.save('result.png'); print('saved', out.size)
