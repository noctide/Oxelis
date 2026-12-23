"""Regression checks for the Windows package contract, runnable on any OS."""
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import package


class PackageTests(unittest.TestCase):
    def setUp(self):
        names = ["oxelis-daemon", "oxelis-settings", "oxelis-worker"]
        self.meta = {"workspace_members": names, "packages": [
            {"id": name, "name": name, "version": "1.2.3-preview.1",
             "targets": [{"name": "Oxelis", "kind": ["bin"]}] if i == 0 else []}
            for i, name in enumerate(names)
        ]}

    def test_versions(self):
        self.assertEqual(package.check_layout(self.meta, "v1.2.3-preview.1"), "1.2.3-preview.1")
        with self.assertRaises(SystemExit):
            package.check_layout(self.meta, "v1.2.3")
        self.meta["packages"][1]["version"] = "1.2.2"
        with self.assertRaises(SystemExit):
            package.check_layout(self.meta, None)

    def test_old_architecture(self):
        for p in self.meta["packages"]:
            p["targets"] = [{"name": p["name"], "kind": ["bin"]}]
        with self.assertRaises(SystemExit):
            package.check_layout(self.meta, None)

    def test_uncommitted_work(self):
        for change in [" M Cargo.toml", "M  Cargo.toml", "?? crates/worker/src/lib.rs"]:
            with patch.object(package, "git", return_value=change), self.assertRaises(SystemExit):
                package.clean_head()

    def test_extra_files_rejected_before_extraction(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            for extra in ["oxelis-daemon.exe", "oxelis-worker.exe", "oxelis-settings.exe", "bin/Other.EXE"]:
                with self.subTest(extra=extra):
                    path = folder / "test.zip"
                    with zipfile.ZipFile(path, "w") as archive:
                        for name in package.FILES + [extra]:
                            archive.writestr(name, b"")
                    with self.assertRaises(SystemExit):
                        package.verify_zip(path, "1.2.3", folder / "out")
                    self.assertFalse((folder / "out").exists())


if __name__ == "__main__":
    unittest.main()
