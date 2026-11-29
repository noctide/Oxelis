#!/usr/bin/env python3
"""Fetch the PP-OCR models and the ONNX Runtime DLL that oxelis-worker.exe loads at run time.

Everything comes from PyPI wheels, so no other host is needed:
  - PP-OCRv5 mobile detector                              <- the `onnxocr` wheel
  - PP-OCRv6 small recognizer and its dictionary          <- the same wheel (the dictionary is read from
                                                             the recognizer's inference.yml)
  - onnxruntime.dll (Windows x64)                         <- the `onnxruntime` wheel

onnxruntime.dll needs the Microsoft Visual C++ 2015-2022 Redistributable (vc_redist.x64.exe) on the
target machine; most PCs already have it. Without it the DLL fails to load and the worker falls back
to Windows OCR.

Result: the folder of the OCR model-pack plugin `paddleocr` (docs/design.md 30.12), to be copied to
ecosystem/plugins/official/paddleocr/ (the official plugin source) or to
%APPDATA%\\Oxelis\\plugins\\paddleocr\\ (installed):
  manifest.json  det.onnx  rec.onnx  dict.txt  onnxruntime.dll  onnxruntime_providers_shared.dll

Licenses: the PaddleOCR models are Apache-2.0, ONNX Runtime is MIT.

usage: python3 tools/fetch-ocr-assets.py [output_dir]      (default: dist/paddleocr)
"""
import hashlib
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

ORT_VERSION = "1.31.1"  # the ort crate (2.0.0-rc.15) targets ONNX Runtime 1.31
MODEL_FILES = {
    "onnxocr/models/ppocrv5/det/det.onnx": "det.onnx",
    "onnxocr/models/ppocrv6/small/rec/rec.onnx": "rec.onnx",
}
REC_YAML = "onnxocr/models/ppocrv6/small/rec/inference.yml"
ORT_DLLS = ["onnxruntime/capi/onnxruntime.dll", "onnxruntime/capi/onnxruntime_providers_shared.dll"]


def pip_download(tmp: Path, *args: str) -> Path:
    before = set(tmp.glob("*.whl"))
    subprocess.run([sys.executable, "-m", "pip", "download", "--no-deps", "-d", str(tmp), *args], check=True)
    new = set(tmp.glob("*.whl")) - before
    if len(new) != 1:
        sys.exit(f"expected exactly one new wheel for {args}, got {new}")
    return new.pop()


def extract(wheel: Path, member: str, dest: Path) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(wheel) as z, open(dest, "wb") as out:
        out.write(z.read(member))
    digest = hashlib.sha256(dest.read_bytes()).hexdigest()
    print(f"  {dest}  {dest.stat().st_size / 1e6:6.1f} MB  sha256 {digest[:16]}...")


def yaml_scalar(text: str) -> str:
    if text.startswith("'") and text.endswith("'") and len(text) >= 2:
        return text[1:-1].replace("''", "'")
    if text.startswith('"') and text.endswith('"') and len(text) >= 2:
        import json

        return json.loads(text)
    return text


def character_dict(yml: str) -> list[str]:
    """The `PostProcess.character_dict` list of a PaddleOCR inference.yml (no YAML library needed)."""
    lines = yml.split("\n")
    start = next(i for i, l in enumerate(lines) if l.strip() == "character_dict:")
    chars = []
    for line in lines[start + 1 :]:
        stripped = line.lstrip(" ")
        if not stripped.startswith("- "):
            break
        chars.append(yaml_scalar(stripped[2:].rstrip("\r")))
    return chars


def write_dict(wheel: Path, dest: Path) -> None:
    with zipfile.ZipFile(wheel) as z:
        chars = character_dict(z.read(REC_YAML).decode("utf-8"))
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text("\n".join(chars) + "\n", encoding="utf-8")
    print(f"  {dest}  {len(chars)} characters")


def main() -> None:
    out = Path(sys.argv[1] if len(sys.argv) > 1 else "dist/paddleocr")
    with tempfile.TemporaryDirectory() as t:
        tmp = Path(t)
        print("downloading onnxocr (PP-OCR models) ...")
        models = pip_download(tmp, "onnxocr")
        for member, rel in MODEL_FILES.items():
            extract(models, member, out / rel)
        write_dict(models, out / "dict.txt")
        print(f"downloading onnxruntime {ORT_VERSION} (Windows x64) ...")
        ort = pip_download(
            tmp, f"onnxruntime=={ORT_VERSION}", "--only-binary=:all:", "--platform", "win_amd64",
            "--python-version", "313", "--implementation", "cp",
        )
        for member in ORT_DLLS:
            extract(ort, member, out / Path(member).name)
    manifest = Path(__file__).resolve().parent.parent / "ecosystem/plugins/official/paddleocr/manifest.json"
    out.mkdir(parents=True, exist_ok=True)
    (out / "manifest.json").write_bytes(manifest.read_bytes())
    print(f"done. Copy the folder {out} to ecosystem/plugins/official/paddleocr/ (plugin source) or to %APPDATA%\\Oxelis\\plugins\\paddleocr\\ (installed).")


if __name__ == "__main__":
    main()
