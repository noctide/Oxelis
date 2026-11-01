# 版式重建原型（Python）

验证"识别结果保持截屏版式"的算法，不是最终实现（最终用 Rust）。设计背景见 `docs/design.md` 第 11 到 22 节。

| 文件 | 作用 |
|---|---|
| `layout.py` | OCR 文字块 → 等宽文本网格：分栏、行聚类、列对齐、缩进吸附、行号栏识别 |
| `flags.py` | 标记"疑似缺字符"的位置（框宽大于文字、空行里有墨迹） |
| `evaluate.py`、`compare.py` | 评测：字符错误率、标点召回率；对比 PP-OCR、Tesseract、Windows OCR |
| `hybrid.py` | 混合方案：检测到等宽代码块时用 Tesseract 重读 |
| `winocr_import.py` | 导入 `tools/winocr-test` 的 Windows OCR 输出 |
| `render.py` | 生成左右对照图（截屏与识别结果） |
| `truth/` | 6 张测试图的标准答案（人工整理） |
| `tests/` | 测试图片（`gen.js` 生成合成图） |
| `winocr_out/` | 在 Windows 上实测的系统 OCR 结果 |

## 运行

```bash
pip install -r requirements.txt
python3 compare.py
```

`compare.py` 中 Tesseract 部分需要系统安装 `tesseract` 及 `eng`、`chi_sim` 语言包。`render.py` 里的字体路径是 Linux 路径，在其他系统上需要修改。

## 局限

样本只有 6 张图，标准答案由人工整理；CER 去掉了空白，不反映空格丢失。结论说明方向，不代表精度。
