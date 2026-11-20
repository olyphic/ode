"""Tests for archive validation and preserving an existing installation."""

import importlib.util
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("setup_opentui", Path(__file__).with_name("setup-opentui.py"))
setup = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(setup)


class SetupTests(unittest.TestCase):
    def test_detects_supported_hosts_and_musl(self):
        cases = [("Darwin", "arm64", "", "darwin-arm64"),
                 ("Windows", "AMD64", "", "windows-x64"),
                 ("Linux", "x86_64", "musl", "linux-x64-musl")]
        for system, machine, libc, expected in cases:
            with self.subTest(system=system), patch.object(setup.platform, "system", return_value=system), \
                    patch.object(setup.platform, "machine", return_value=machine), \
                    patch.object(setup.platform, "libc_ver", return_value=(libc, "")):
                self.assertEqual(setup.detect_target(), expected)

    def test_rejects_traversal_and_symlinks(self):
        for name in ("../outside", "/outside", "dir\\outside", "C:/outside", "link"):
            with self.subTest(name=name), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                archive = root / "archive.zip"
                with zipfile.ZipFile(archive, "w") as output:
                    item = zipfile.ZipInfo(name)
                    if name == "link":
                        item.external_attr = 0o120777 << 16
                    output.writestr(item, "payload")
                with self.assertRaises(ValueError):
                    setup.extract_archive(archive, root / "native")
                self.assertFalse((root.parent / "outside").exists())

    def test_invalid_download_preserves_existing_install(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            destination = root / "native"
            destination.mkdir()
            (destination / "keep").write_text("old installation")
            archive = root / "bad.zip"
            archive.write_bytes(b"not the release")
            with self.assertRaisesRegex(ValueError, "SHA256 mismatch"):
                setup.install(archive, destination, "darwin-arm64")
            self.assertEqual((destination / "keep").read_text(), "old installation")

    def test_valid_install_reuses_and_detects_damage(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            archive = root / "release.zip"
            with zipfile.ZipFile(archive, "w") as output:
                output.writestr("opentui.h", "test header")
                output.writestr("libopentui.a", "test archive")
                output.writestr("LICENSE", "test license")
            with patch.dict(setup.SHA256, {"darwin-arm64": setup.sha256(archive)}):
                # Use the same hash routine on the fixture bytes, not a real native release.
                header = root / "header"
                header.write_text("test header")
                with patch.object(setup, "HEADER_FNV1A64", setup.header_hash(header)):
                    destination = root / "native"
                    setup.install(archive, destination, "darwin-arm64")
                    self.assertTrue(setup.installed(destination, "darwin-arm64"))
                    self.assertFalse(setup.installed(destination, "darwin-x64"))
                    self.assertTrue((destination / "LICENSE").is_file())
                    (destination / "libopentui.a").write_text("damaged")
                    self.assertFalse(setup.installed(destination, "darwin-arm64"))


if __name__ == "__main__":
    unittest.main()
