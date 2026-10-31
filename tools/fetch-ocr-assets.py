#!/usr/bin/env python3
"""Fetch the PP-OCR models and the ONNX Runtime DLL that oxelis-worker.exe loads at run time.

Everything comes from PyPI wheels, so no other host is needed:
  - PP-OCRv5 mobile detector, recognizer and dictionary  <- the `onnxocr` wheel
  - onnxruntime.dll (Windows x64)                         <- the `onnxruntime` wheel

onnxruntime.dll needs the Microsoft Visual C++ 2015-2022 Redistributable (vc_redist.x64.exe) on the
target machine; most PCs already have it. Without it the DLL fails to load and the worker falls back
to Windows OCR.

Result, to be placed next to oxelis-worker.exe:
  models/ppocr/det.onnx  models/ppocr/rec.onnx  models/ppocr/dict.txt
  onnxruntime.dll  onnxruntime_providers_shared.dll

Licenses: the PaddleOCR models are Apache-2.0, ONNX Runtime is MIT.

usage: python3 tools/fetch-ocr-assets.py [output_dir]      (default: dist/assets)
"""
import hashlib
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

ORT_VERSION = "1.31.1"  # the ort crate (2.0.0-rc.15) targets ONNX Runtime 1.31
MODEL_FILES = {
    "onnxocr/models/ppocrv5/det/det.onnx": "models/ppocr/det.onnx",
    "onnxocr/models/ppocrv5/rec/rec.onnx": "models/ppocr/rec.onnx",
    "onnxocr/models/ppocrv5/ppocrv5_dict.txt": "models/ppocr/dict.txt",
}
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


def main() -> None:
    out = Path(sys.argv[1] if len(sys.argv) > 1 else "dist/assets")
    with tempfile.TemporaryDirectory() as t:
        tmp = Path(t)
        print("downloading onnxocr (PP-OCRv5 models) ...")
        models = pip_download(tmp, "onnxocr")
        for member, rel in MODEL_FILES.items():
            extract(models, member, out / rel)
        print(f"downloading onnxruntime {ORT_VERSION} (Windows x64) ...")
        ort = pip_download(
            tmp, f"onnxruntime=={ORT_VERSION}", "--only-binary=:all:", "--platform", "win_amd64",
            "--python-version", "313", "--implementation", "cp",
        )
        for member in ORT_DLLS:
            extract(ort, member, out / Path(member).name)
    print(f"done. Copy the contents of {out} next to oxelis-worker.exe.")


if __name__ == "__main__":
    main()
