"""Tests for install.sh and the release archive builder, using a local file:// release."""
import hashlib
import io
import os
import pathlib
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import release_archive  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parent.parent
INSTALL = ROOT / "install.sh"
VERSION = "v9.9.9"


def host_target():
    arch = {"arm64": "aarch64", "aarch64": "aarch64", "x86_64": "x86_64", "AMD64": "x86_64"}[platform.machine()]
    return f"{arch}-apple-darwin" if platform.system() == "Darwin" else f"{arch}-unknown-linux-gnu"


STUB = """#!/bin/sh
case "$1" in
  --version) echo "kortex 9.9.9" ;;
  setup) echo "setup $*" >> "$KORTEX_TEST_LOG" ;;
esac
"""


@unittest.skipIf(os.name == "nt", "install.sh is for macOS and Linux")
class InstallerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, True)
        bins = self.tmp / "bins"
        bins.mkdir()
        for name in ("kortex", "kortex-viewer"):
            (bins / name).write_text(STUB)
            (bins / name).chmod(0o755)
        self.release = self.tmp / "release"
        self.archive, self.digest = release_archive.build(VERSION, host_target(), bins, self.release)
        self.home = self.tmp / "home"
        self.home.mkdir()
        self.log = self.tmp / "log"

    def run_install(self, *args, env=None, release=None):
        full = dict(os.environ, HOME=str(self.home), SHELL="/bin/zsh", KORTEX_BASE_URL=(release or self.release).as_uri(),
                    KORTEX_VERSION=VERSION, KORTEX_TEST_LOG=str(self.log), PATH="/usr/bin:/bin:/usr/sbin:/sbin")
        full.pop("ZDOTDIR", None)
        full.update(env or {})
        return subprocess.run(["sh", str(INSTALL), "--dir", str(self.home / "bin"), *args], capture_output=True, text=True, timeout=60, env=full)

    def test_installs_verifies_updates_path_and_runs_setup(self):
        result = self.run_install()
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        for name in ("kortex", "kortex-viewer"):
            self.assertTrue(os.access(self.home / "bin" / name, os.X_OK), name)
        zshrc = (self.home / ".zshrc").read_text()
        self.assertIn("# >>> kortex >>>", zshrc)
        self.assertIn(str(self.home / "bin"), zshrc)
        self.assertIn("setup", self.log.read_text())
        self.assertIn("Checksum verified", result.stdout)
        # Re-running upgrades in place and does not duplicate the PATH block.
        self.assertEqual(self.run_install().returncode, 0)
        self.assertEqual((self.home / ".zshrc").read_text().count("# >>> kortex >>>"), 1)

    def test_flags_skip_setup_path_and_viewer(self):
        result = self.run_install("--no-setup", "--no-modify-path", "--no-viewer")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self.log.exists())
        self.assertFalse((self.home / ".zshrc").exists())
        self.assertFalse((self.home / "bin" / "kortex-viewer").exists())

    def test_checksum_mismatch_installs_nothing(self):
        sums = self.release / (self.archive.name + ".sha256")
        sums.write_text("0" * 64 + f"  {self.archive.name}\n")
        result = self.run_install()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("SHA-256 mismatch", result.stderr)
        self.assertFalse((self.home / "bin" / "kortex").exists())

    def test_tampered_archive_installs_nothing(self):
        data = bytearray(self.archive.read_bytes())
        data[len(data) // 2] ^= 0xFF
        self.archive.write_bytes(bytes(data))
        result = self.run_install()
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.home / "bin" / "kortex").exists())

    def test_archive_with_parent_paths_is_refused(self):
        evil = self.tmp / "evil"
        evil.mkdir()
        name = f"kortex-{VERSION}-{host_target()}.tar.gz"
        with tarfile.open(evil / name, "w:gz") as tf:
            info = tarfile.TarInfo("../escape.txt")
            info.size = 1
            tf.addfile(info, io.BytesIO(b"x"))
        digest = hashlib.sha256((evil / name).read_bytes()).hexdigest()
        (evil / (name + ".sha256")).write_text(f"{digest}  {name}\n")
        result = self.run_install(release=evil)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unsafe paths", result.stderr)
        self.assertFalse((self.tmp / "escape.txt").exists())

    def test_missing_release_gives_a_clear_error(self):
        result = self.run_install(release=self.tmp / "nothing-here")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("download failed", result.stderr)

    def test_uninstall_removes_binaries_and_path_block(self):
        self.assertEqual(self.run_install().returncode, 0)
        result = self.run_install("--uninstall")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse((self.home / "bin" / "kortex").exists())
        self.assertNotIn("kortex", (self.home / ".zshrc").read_text())

    def test_archive_is_deterministic_and_carries_license_and_notices(self):
        first = self.digest
        _, second = release_archive.build(VERSION, host_target(), self.tmp / "bins", self.tmp / "again")
        self.assertEqual(first, second)
        with tarfile.open(self.archive) as tf:
            names = tf.getnames()
        root = f"kortex-{VERSION}-{host_target()}"
        for expected in ("kortex", "kortex-viewer", "LICENSE"):
            self.assertIn(f"{root}/{expected}", names)
        self.assertTrue(any(n.startswith(f"{root}/notices/") for n in names))
        self.assertIn(f"{root}/notices/all-MiniLM-L6-v2/LICENSE-Apache-2.0", names)

    def test_script_is_posix_shell_clean(self):
        if not shutil.which("shellcheck"):
            self.skipTest("shellcheck not installed")
        result = subprocess.run(["shellcheck", "-s", "sh", str(INSTALL)], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stdout)


class WindowsInstallerShapeTests(unittest.TestCase):
    """install.ps1 cannot run here; pin the safety properties it must keep."""

    def test_script_verifies_checksum_before_installing(self):
        text = (ROOT / "install.ps1").read_text()
        self.assertLess(text.index("Get-FileHash"), text.index("Expand-Archive"))
        self.assertIn("SHA-256 mismatch", text)
        self.assertIn("KORTEX_NO_SETUP", text)
        self.assertNotIn("Invoke-Expression", text.replace("irm https", ""))


if __name__ == "__main__":
    unittest.main()
