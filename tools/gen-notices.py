#!/usr/bin/env python3
"""Writes THIRD_PARTY_NOTICES.md: everything Oxelis uses that somebody else made, under the owners' own names.

The list of Rust libraries comes from `cargo metadata`; the rest (models, programs, services) is
written below by hand. Run it again after dependencies change:  python3 tools/gen-notices.py
"""
import json
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

BY_HAND = """\
# Third-party notices

Oxelis builds on the work of others. Each work is named here as its owner names it, and the same
information is shown in the plugin manager next to every plugin that uses it. No work listed below
is renamed or presented as part of Oxelis.

## Models, programs and services used through plugins (not shipped inside Oxelis)

| Work | Made by | License | Where |
|---|---|---|---|
| PaddleOCR (PP-OCRv5 detection, PP-OCRv6 recognition models) | PaddlePaddle authors, Baidu | Apache-2.0 | https://github.com/PaddlePaddle/PaddleOCR |
| onnxocr (ONNX conversion of the PaddleOCR models; source of the model files) | jingsongliujing | Apache-2.0 | https://pypi.org/project/onnxocr/ |
| ONNX Runtime | Microsoft | MIT | https://github.com/microsoft/onnxruntime |
| MTranServer | xxnuo | Apache-2.0 | https://github.com/xxnuo/MTranServer |
| Firefox Translations models (Bergamot) | Mozilla | Refer to the model repository | https://github.com/mozilla/firefox-translations-models |
| DeepL API, MyMemory, OpenAI API format | DeepL SE, Translated, OpenAI | Web services, each under its own terms of use | see the plugins |

The models and programs above are not part of Oxelis. They are installed by the user, through
plugins, from their owners.

## Methods implemented in Oxelis code (written here, following published work)

No source code of the works below is included; Oxelis contains its own implementation of the described method.

| Method | Origin | Where in Oxelis |
|---|---|---|
| Differentiable Binarization text detection and its post-processing (threshold, dilation, score filter, unclip) | Liao et al., "Real-time Scene Text Detection with Differentiable Binarization", AAAI 2020; the post-processing parameters follow the implementation in PaddleOCR (Apache-2.0) | `ecosystem/crates/oxelis-ppocr/src/det.rs` |
| CRNN recognition with greedy CTC decoding | Shi et al., "An End-to-End Trainable Neural Network for Image-based Sequence Recognition", 2015; Graves et al., "Connectionist Temporal Classification", ICML 2006; character table layout as distributed by PaddleOCR | `ecosystem/crates/oxelis-ppocr/src/rec.rs` |
| Bilinear sampling grid and 2x2 dilation, reproduced so that results match the reference pipeline | OpenCV (`INTER_LINEAR`, `dilate`); OpenCV code is not included | `ecosystem/crates/oxelis-ppocr/src/image.rs`, `det.rs` |

## Specifications and formats implemented

| Specification | Origin |
|---|---|
| Model Context Protocol (stdio transport, tools) | https://modelcontextprotocol.io/ (Anthropic and contributors) |
| JSON-RPC 2.0 | https://www.jsonrpc.org/specification |
| Ed25519 signatures (RFC 8032), through the ed25519-compact crate; SHA-256 (FIPS 180-4), through the sha2 crate | IETF; NIST; crate authors as listed below |
| ZIP and PNG file formats, through the zip and png crates | PKWARE; W3C |
| ONNX model format and operator set | https://onnx.ai/ (The Linux Foundation) |

## Platform interfaces used

Windows GDI, Windows.Media.Ocr (WinRT), WinHTTP, the data protection API (DPAPI), the input method
interfaces and the system fonts Microsoft YaHei UI and Consolas are provided by Microsoft Windows.
Fonts are used by name from the user's system and are not distributed with Oxelis.

## Development material (not part of the released program)

| Item | Made by | License | Use |
|---|---|---|---|
| RapidOCR (rapidocr, rapidocr-onnxruntime) | RapidAI | Apache-2.0 | Reference OCR pipeline in `prototype/` |
| OpenCV (opencv-python-headless) | OpenCV team | Apache-2.0 | Image operations in `prototype/` |
| OpenCC (opencc-python-reimplemented) | BYVoid and contributors | Apache-2.0 | Converted the Simplified Chinese catalog into the Traditional Chinese language pack |
| Pillow, NumPy | Pillow contributors; NumPy developers | HPND; BSD-3-Clause | `prototype/` |
| Tesseract OCR | Tesseract contributors | Apache-2.0 | Comparison in `prototype/` |
| Playwright | Microsoft | Apache-2.0 | Generates the synthetic test images (`prototype/tests/gen.js`) |
| Windows OCR | Microsoft | part of Windows | Comparison data in `prototype/winocr_out/` |
| Recognition fixtures (`prototype/ppocr_out`, `prototype/winocr_out`) | Produced by the project from synthetic and neutral text; no third-party screenshots are included | Project | Layout regression tests |

## Compiled into Oxelis (capture core and plugin platform)

| Work | Made by | License | Where |
|---|---|---|---|
| QuickJS (through rquickjs, in the plugin platform) | Fabrice Bellard and Charlie Gordon | MIT | https://bellard.org/quickjs/ |
| The Rust standard library and compiler | The Rust Project | MIT OR Apache-2.0 | https://www.rust-lang.org/ |

### Rust libraries (generated by tools/gen-notices.py)

| Crate | Version | License | Where |
|---|---|---|---|
"""


def packages(manifest: Path) -> list:
    meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked"], cwd=manifest.parent, check=True, capture_output=True, text=True).stdout)
    members = set(meta["workspace_members"])
    return [p for p in meta["packages"] if p["id"] not in members and p.get("source")]


def main() -> None:
    rows = []
    seen = set()
    for manifest in (ROOT / "Cargo.toml", ROOT / "ecosystem" / "Cargo.toml"):
        for p in packages(manifest):
            key = (p["name"], p["version"])
            if key in seen:
                continue
            seen.add(key)
            rows.append((p["name"], p["version"], p.get("license") or "see the crate", p.get("repository") or f"https://crates.io/crates/{p['name']}"))
    rows.sort(key=lambda r: (r[0].lower(), r[1]))
    out = BY_HAND + "".join(f"| {n} | {v} | {l} | {u} |\n" for n, v, l, u in rows)
    (ROOT / "THIRD_PARTY_NOTICES.md").write_text(out, encoding="utf-8", newline="\n")
    print(f"wrote THIRD_PARTY_NOTICES.md with {len(rows)} Rust crates")


if __name__ == "__main__":
    main()
