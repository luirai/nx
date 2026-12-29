"""Isolated release sets with ephemeral in-memory signing keys."""
import argparse
from contextlib import redirect_stderr, redirect_stdout
import hashlib
from io import StringIO
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import check_release_set as gate
import nx_release_sign as sign


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class ReleaseSetTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        # Model a formal volume rooted inside the disposable sandbox. Keep all
        # path checks below that boundary, including resolved link targets.
        temporary = gate.temporary
        self.enterContext(patch.object(gate, "temporary", lambda p: temporary(p.relative_to(self.root))))
        self.assets = self.root / "assets"
        self.assets.mkdir()
        self.index = self.root / "release-set.json"
        self.previous = self.root / "previous.json"
        self.pointer = self.root / "current"
        self.trust = self.root / "trust.json"
        self.key = sign.Ed25519PrivateKey.generate()
        self.trust.write_bytes(sign.dump({"release": {"test": sign.encode(self.key.public_key().public_bytes_raw())}}))
        self.previous.write_bytes(sign.dump(dict(schema=1, version="0.1.7", harmonyVersionCode=407, manifest_seq=10)))
        self.sign_index(self.previous)
        self.pointer.write_text(sha(self.previous), encoding="ascii")
        self.exe = self.assets / "nx.exe"
        image = bytearray(1024)
        image[:2] = b"MZ"
        image[60] = 128
        image[128:134] = b"PE\0\0\x64\x86"
        marker = "nx.desktop.windows/0.1.8/2/3\0".encode("utf-16le")
        image[256:256+len(marker)] = marker
        self.exe.write_bytes(image)
        self.manifest(11)
        self.hap = self.assets / "mobile.hap"
        self.hap.write_bytes(b"raw\r\n")
        self.common = ["--assets", self.assets, "--index", self.index, "--previous-index", self.previous,
                       "--trust", self.trust]
        self.build = ["--build-index", "--version", "0.1.8", "--harmony-version-code", "408",
                      "--nx-main-sha", "a"*40, "--hm-main-sha", "b"*40, "--web-source-pin", "c"*64,
                      "--contract-sha256", "d"*64]
        self.advance = ["--verify", "--advance-pointer", self.pointer, "--nx-repo", self.root / "nx",
                        "--hm-repo", self.root / "hm"]

    def signature(self, data):
        return dict(kid="test", sig=sign.encode(self.key.sign(data)))

    def sign_index(self, path):
        Path(str(path) + ".sig").write_bytes(sign.dump(self.signature(gate.DOMAIN + path.read_bytes())))

    def manifest(self, seq):
        args = argparse.Namespace(command="update", days=1, repo=1, seq=seq, exe=self.exe,
                                  tag="v0.1.8", notes="", target=None)
        data = sign.dump(sign.payload(args))
        raw = sign.dump(dict(payload=sign.encode(data), signatures=[self.signature(sign.DOMAIN + data)]))
        (self.assets / gate.MANIFEST).write_bytes(raw)
        (self.assets / "latest.json").write_bytes(raw)

    def cli(self, *args, error=None):
        stderr = StringIO()
        before = self.pointer.read_bytes()
        with redirect_stderr(stderr), redirect_stdout(StringIO()):
            status = gate.main(list(map(str, [*self.common, *args])))
        if error is None:
            self.assertEqual(status, 0, stderr.getvalue())
        else:
            self.assertNotEqual(status, 0)
            self.assertIn(error, stderr.getvalue())
            self.assertEqual(before, self.pointer.read_bytes())

    def ready(self):
        self.cli(*self.build)
        self.sign_index(self.index)

    def repositories(self):
        for repo, flag in zip(self.advance[4::2], ("--nx-main-sha", "--hm-main-sha")):
            def git(*args):
                return subprocess.check_output(["git", "-C", str(repo), *args]).decode().strip()

            repo.mkdir()
            git("init", "-q", "-b", "main", "--template=")
            git("-c", "core.hooksPath=.git/hooks", "-c", "user.name=fixture",
                "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false",
                "commit", "--allow-empty", "-qm", repo.name)
            git("update-ref", "refs/remotes/origin/main", "HEAD")
            self.build[self.build.index(flag) + 1] = git("rev-parse", "HEAD")

    def test_dirty_tree_and_main_mismatch(self):
        self.repositories()
        self.ready()
        (self.root / "nx" / "untracked").touch()
        self.cli(*self.advance, error="dirty tree")
        self.cli(*self.advance, "--nx-repo", self.root / "hm", "--hm-repo", self.root / "nx",
                 error="HEAD SHA mismatch")

    def test_build_verify_read_only_and_atomic_advance(self):
        self.repositories()
        self.ready()
        doc = sign.load(self.index.read_bytes())
        self.assertEqual(doc["assets"]["mobile.hap"], dict(size=5, sha256=sha(self.hap)))
        self.assertEqual(doc["previousIndexSha256"], sha(self.previous))
        self.assertEqual(doc["previousVersion"], "0.1.7")
        self.assertEqual(doc["manifest_seq"], 11)
        with patch.object(gate.os, "replace", wraps=gate.os.replace) as replace:
            self.cli("--verify")
            replace.assert_not_called()
            self.assertEqual(self.pointer.read_text(), sha(self.previous))
            self.cli(*self.advance)
            replace.assert_called_once_with(self.pointer.with_name("current.lock"), self.pointer)
        self.assertEqual(self.pointer.read_text().strip(), sha(self.index))
        self.cli(*self.advance, error="pointer does not match")
        self.assertFalse(self.pointer.with_name("current.lock").exists())

    def test_temporary_paths(self):
        for flag in ("--assets", "--index", "--previous-index"):
            for name in ("_WiP", "Temp", "tmp"):
                with self.subTest(flag=flag, name=name):
                    self.cli(*self.build, flag, self.root / name / "x", error="_wip or temporary path")

    def test_build_rejects_incomplete_directory(self):
        for name in ("mobile.hap", "latest.json", "nx-update-v2.json", "nx.exe"):
            with self.subTest(name=name):
                path = self.assets / name
                raw = path.read_bytes()
                path.unlink()
                self.cli(*self.build, error=f"missing asset: {name}")
                self.assertFalse(self.index.exists())
                path.write_bytes(raw)

    def test_signed_incomplete_inventory_cannot_advance(self):
        self.ready()
        doc = sign.load(self.index.read_bytes())
        del doc["assets"]["mobile.hap"]
        self.index.write_bytes(sign.dump(doc))
        self.sign_index(self.index)
        self.cli(*self.advance, error="missing asset: mobile.hap")
        self.hap.unlink()
        self.cli("--verify", error="missing asset: mobile.hap")
        self.cli(*self.advance, error="missing asset: mobile.hap")

    def test_temporary_trust_cannot_advance(self):
        trust = self.root / "_wip" / "trust.json"
        trust.parent.mkdir()
        trust.write_bytes(self.trust.read_bytes())
        self.cli(*self.build, "--trust", trust, error="_wip or temporary path")
        self.ready()
        self.cli(*self.advance, "--trust", trust, error="_wip or temporary path")

    def test_temporary_repositories_cannot_advance(self):
        self.ready()
        with patch.object(gate, "verify_main") as verify_main:
            for flag in ("--nx-repo", "--hm-repo"):
                for parent in ("_wip", "Temp"):
                    with self.subTest(flag=flag, parent=parent):
                        repo = self.root / parent / flag
                        repo.mkdir(parents=True)
                        self.cli(*self.advance, flag, repo, error="_wip or temporary path")
            verify_main.assert_not_called()

    def test_partial_upload_cannot_advance(self):
        self.ready()
        self.hap.unlink()
        self.cli(*self.advance, error="missing asset: mobile.hap")

    def test_size_and_raw_hash(self):
        self.ready()
        self.hap.write_bytes(b"raw\n")
        self.cli("--verify", error="mobile.hap: size mismatch")
        self.hap.write_bytes(b"raw\n\n")
        self.cli("--verify", error="mobile.hap: sha256 mismatch")

    def test_unregistered_asset(self):
        self.ready()
        (self.assets / "extra").touch()
        self.cli("--verify", error="unregistered assets")

    def test_manifest_replay_and_rollback(self):
        for seq in (10, 9):
            self.manifest(seq)
            self.cli(*self.build, error="manifest_seq replay or rollback")
            self.assertFalse(self.index.exists())

    def test_code_must_increase(self):
        for code in ("407", "406"):
            self.cli(*self.build, "--harmony-version-code", code, error="harmonyVersionCode must increase")

    def test_verify_rechecks_signed_counters(self):
        self.ready()
        doc = sign.load(self.index.read_bytes())
        for field, value in (("manifest_seq", 10), ("harmonyVersionCode", 407)):
            self.index.write_bytes(sign.dump({**doc, field: value}))
            self.sign_index(self.index)
            self.cli(*self.advance, error=field)

    def test_asset_removed_during_git_checks(self):
        self.ready()
        with patch.object(gate, "verify_main", side_effect=lambda *_: self.hap.unlink(missing_ok=True)):
            self.cli(*self.advance, error="missing asset: mobile.hap")

    def test_previous_digest_uses_exact_bytes(self):
        self.ready()
        self.previous.write_bytes(self.previous.read_bytes() + b"\n")
        self.sign_index(self.previous)
        self.cli(*self.advance, error="previousIndexSha256 mismatch")

    def test_index_signature(self):
        self.ready()
        self.index.write_bytes(self.index.read_bytes() + b" ")
        self.cli("--verify", error="invalid index signature")

    def test_executable_binding(self):
        self.exe.write_bytes(self.exe.read_bytes() + b"x")
        self.cli(*self.build, error="invalid signature, validity period or executable")

    def test_failed_replace_preserves_pointer(self):
        self.ready()
        with patch.object(gate, "verify_main"), patch.object(gate.os, "replace", side_effect=OSError("disk full")):
            self.cli(*self.advance, error="disk full")
        self.assertFalse(self.pointer.with_name("current.lock").exists())


if __name__ == "__main__":
    unittest.main()
