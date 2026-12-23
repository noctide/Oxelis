"""Build and verify the Windows x64 package from a clean Git commit (Python 3.11+)."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
FILES = ["Oxelis.exe", "LICENSE", "THIRD_PARTY_NOTICES.md", "README.md", "README.zh-CN.md"]


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def clean_head():
    changes = git("status", "--porcelain", "--untracked-files=all")
    require(not changes, f"Review uncommitted changes before packaging:\n{changes}")
    return git("rev-parse", "HEAD")


def check_layout(metadata, tag):
    packages = [p for p in metadata["packages"] if p["id"] in metadata["workspace_members"]]
    bins = [(p["name"], t["name"]) for p in packages for t in p["targets"] if "bin" in t["kind"]]
    require(bins == [("oxelis-daemon", "Oxelis")], f"Expected only the Oxelis binary, got {bins}")
    versions = {p["name"]: p["version"] for p in packages}
    version = versions["oxelis-daemon"]
    for name in ("oxelis-settings", "oxelis-worker"):
        require(versions.get(name) == version, f"{name} missing or version mismatch")
    require(tag is None or tag == "v" + version, f"Expected v{version}, got {tag}")
    return version


def verify_zip(path, version, folder):
    with zipfile.ZipFile(path) as archive:
        require(sorted(archive.namelist()) == sorted(FILES), f"Unexpected ZIP contents: {archive.namelist()}")
        archive.extractall(folder)
    exe = folder / "Oxelis.exe"
    data = exe.read_bytes()
    pe = struct.unpack_from("<I", data, 60)[0]
    require(data[pe:pe+6] == b"PE\0\0\x64\x86", "Expected Windows x64")
    result = subprocess.check_output([exe, "--version"], cwd=folder, timeout=10, text=True)
    require(result.strip() == f"Oxelis {version}", f"Wrong executable version: {result}")
    languages = folder / "languages.txt"
    subprocess.run([exe, "--list-ocr", languages], cwd=folder, timeout=30, check=True)
    require(languages.is_file(), "Embedded worker did not produce an OCR language list")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", help="Existing vX.Y.Z tag at HEAD. Without a tag only verify the package.")
    tag = parser.parse_args().tag
    head = clean_head()
    require(sys.platform == "win32", "Run on Windows x64")
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=ROOT))
    version = check_layout(metadata, tag)
    if tag:
        require(git("rev-parse", "--verify", f"refs/tags/{tag}^{{commit}}") == head, "Tag differs from HEAD")
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as temp:
        work = Path(temp)
        source = work / "src"
        subprocess.run(["git", "archive", "--format=zip", "-o", work / "source.zip", head], cwd=ROOT, check=True)
        with zipfile.ZipFile(work / "source.zip") as archive:
            archive.extractall(source)
        flags = ["-C", "target-feature=+crt-static", f"--remap-path-prefix={Path.home()}=/user",
                 f"--remap-path-prefix={source}=/source"]
        env = dict(os.environ, CARGO_TARGET_DIR=str(work / "build"), CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags))
        for command in (["cargo", "test", "--workspace", "--release", "--locked"],
                        ["cargo", "build", "--workspace", "--release", "--locked"],
                        [sys.executable, "tools/check-core.py", "--binaries"]):
            subprocess.run(command, cwd=source, env=env, check=True)
        release = work / "build/release"
        require([p.name for p in release.glob("*.exe")] == ["Oxelis.exe"], "Unexpected release executables")
        package = work / f"Oxelis-v{version}-windows-x64.zip"
        with zipfile.ZipFile(package, "w", zipfile.ZIP_DEFLATED) as archive:
            for name in FILES:
                archive.write((release if name == "Oxelis.exe" else source) / name, name)
        verify_zip(package, version, work / "unpacked")
        require(clean_head() == head, "HEAD changed during build")
        print(f"Verified Oxelis {version} at {head}")
        if tag:
            out = target / "dist" / tag
            out.mkdir(parents=True, exist_ok=True)
            digest = hashlib.sha256(package.read_bytes()).hexdigest()
            (out / "SHA256SUMS.txt").write_bytes(f"{digest}  {package.name}\n".encode())
            package.replace(out / package.name)
            print(out)


if __name__ == "__main__":
    main()
