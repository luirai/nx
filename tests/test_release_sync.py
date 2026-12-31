"""Run release generation only on disposable copies, including a local HM repo."""
from contextlib import contextmanager, ExitStack
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]
PINS = ('tools/build_assets/mobile.json', 'tools/nx-relay/server.mjs')
MOBILE = 'src/ui/remote-mobile/'


def git(root, *args):
    return subprocess.check_output(['git', '-C', root, *args])


def commit(root):
    git(root, 'init', '-q')
    git(root, 'add', '.')
    git(root, '-c', 'user.name=test', '-c', 'user.email=test@example.org',
        'commit', '--no-gpg-sign', '-qm', 'fixture')


def snapshot(folder):
    return {path.relative_to(folder): hashlib.sha256(path.read_bytes()).digest()
            for path in folder.rglob('*') if path.is_file() and '.git' not in path.parts}


@contextmanager
def changed(path, data):
    old = path.read_bytes()
    if data is None:
        path.unlink()
    else:
        path.write_bytes(data)
    try:
        yield
    finally:
        path.write_bytes(old)


class ReleaseSync(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.base = Path(temp.name)
        cls.local = cls.base / 'desktop'
        cls.hm = cls.base / 'hm'
        cls.app = cls.hm / 'AppScope/app.json5'
        cls.app.parent.mkdir(parents=True)
        cls.manifest = b"""{
// "versionName": "leave alone"
app: {bundleName: 'cn.lumierex.nx', versionCode: /*code*/ 1,
      versionName: "0.0.1", nested: {versionCode: 7},},
other: {versionName: "0.0.1"},
}"""
        cls.app.write_bytes(cls.manifest)
        commit(cls.hm)
        for pattern in (*PINS, 'tools/release_sync.py', 'tools/sync_mobile_assets.py',
                        'tools/build*.py', 'tools/desktop_version.py', 'tools/screen_catalog.py',
                        'tools/templates/explorer.html', 'tools/build_assets/*.py', 'tools/build_assets/panel.json', 'src/assets/nx-mark.svg',
                        'rust/crates/nx-vault/src/settings.json', 'rust/Cargo.lock', 'rust/Cargo.toml', 'rust/crates/*/Cargo.toml',
                        'preview.cmd', 'ChatGPTnx-v*.html', 'version.json'):
            for src in ROOT.glob(pattern):
                dest = cls.local / src.relative_to(ROOT)
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, dest)
        shutil.copytree(ROOT / 'src/ui', cls.local / 'src/ui')
        cls.source = cls.local / 'version.json'
        cls.version = json.loads(cls.source.read_bytes())['version']
        cls.page = cls.local / f'ChatGPTnx-v{cls.version}.html'
        cls.lock = cls.local / 'rust/Cargo.lock'
        cls.before = cls.lock.read_bytes()
        cls.invoke('--write', '--hm', cls.hm)
        cls.untouched = cls.app.read_bytes()
        cls.invoke('--write', '--hm', cls.hm, '--write-hm')
        cls.invoke('--check', '--hm', cls.hm)
        commit(cls.local)

    @classmethod
    def invoke(cls, *args, code=0, sha=None):
        env = os.environ.copy()
        env.pop('HM_SHA', None)
        if sha:
            env['HM_SHA'] = sha
        result = subprocess.run([sys.executable, '-B', 'tools/release_sync.py', *args],
                                cwd=cls.local, env=env, capture_output=True, text=True)
        if result.returncode != code:
            raise AssertionError(f'expected {code}, got {result.returncode}: {result.stderr[:800]}')
        return result.stderr

    def check(self, code=1):
        return self.invoke('--check', '--hm', self.hm, code=code)

    def test_write_and_check_idempotent(self):
        self.assertEqual(self.untouched, self.manifest)
        code = str(json.loads(self.source.read_bytes())['harmonyVersionCode']).encode()
        self.assertEqual(self.app.read_bytes(), self.manifest.replace(b'/*code*/ 1', b'/*code*/ ' + code)
                         .replace(b'"0.0.1"', json.dumps(self.version).encode(), 1))
        self.assertIn('==="2.4.6")return "' + self.version + '"', (self.local / 'src/ui/demo.js').read_text('utf8'))
        before = snapshot(self.base)
        self.invoke('--write', '--hm', self.hm, '--write-hm')
        self.check(0)
        self.assertTrue(snapshot(self.base) == before)
        self.assertFalse(git(self.local, 'status', '--porcelain'))

    def test_only_local_lock_entries(self):
        def packages(data):
            return tomllib.loads(data.decode())['package']
        old, new = packages(self.before), packages(self.lock.read_bytes())
        self.assertTrue([p for p in old if 'source' in p] == [p for p in new if 'source' in p])
        self.assertTrue(all(p['version'] == self.version for p in new if 'source' not in p))
        # Same package name and version, but with a registry source.
        extra = b'\n[[package]]\nname = "nx-desktop"\nversion = "0.0.1"\nsource = "registry+https://example.org"\n'
        stale = re.sub(rb'(name = "nx-desktop"\r?\nversion = )"[^"]+"', rb'\1"0.0.1"',
                       self.lock.read_bytes())
        with changed(self.lock, stale + extra):
            self.assertIn('nx-desktop.version', self.check())
            self.invoke('--write')
            self.assertTrue(self.lock.read_bytes().endswith(extra))
            self.check(0)

    def test_invalid_inputs(self):
        self.invoke('--check', code=2)
        self.invoke('--check', '--hm', self.local, code=2)
        self.invoke('--check', '--hm', self.hm, '--write-hm', code=2)
        self.invoke('--check', '--hm', self.hm, code=2, sha='0' * 40)
        for field, value in [('schema', True), ('version', '01.2.3'), ('version', '1.2'),
                             ('version', '1.2.3-beta'), ('version', '1.２.3'),
                             ('harmonyVersionCode', True), ('harmonyVersionCode', 0),
                             ('harmonyVersionCode', 1.5)]:
            data = json.loads(self.source.read_bytes())
            data[field] = value
            with self.subTest(value=value), changed(self.source, json.dumps(data).encode()):
                self.check(2)
        with changed(self.source, b'{"schema":1,' + self.source.read_bytes()[1:]):
            self.check(2)
        with changed(self.app, self.app.read_bytes().replace(b'app: {', b'app: {versionCode: 1,')):
            self.check(2)

    def test_harmony_drift(self):
        for key, value in [(b'versionName', b'"0.0.0"'), (b'versionCode', b'2')]:
            data = re.sub(key + rb': [^,]+', key + b': ' + value, self.app.read_bytes(), count=1)
            with changed(self.app, data):
                self.assertIn(key.decode(), self.check())
                self.assertEqual(self.app.read_bytes(), data)

    def test_preview(self):
        other = self.local / 'ChatGPTnx-v0.1.6.html'
        other.write_bytes(b'old')
        try:
            self.check()
            self.invoke('--write', code=1)
        finally:
            other.unlink()
        self.page.rename(other)
        try:
            self.check()
        finally:
            other.rename(self.page)
        for path, marker in [(self.page, b'<title>nx-v'), (self.page, b'const sourceDigest="'),
                             (self.page, b"version:'"), (self.local / 'preview.cmd', b'ChatGPTnx-v')]:
            original = path.read_bytes()
            self.assertIn(marker, original)
            with changed(path, original.replace(marker, marker + b'0.1.6', 1)):
                self.check()
        with changed(self.page, None):
            self.check()
        with changed(self.page, b'unmanaged'):
            self.invoke('--write', code=1)

    def test_pins_and_assets(self):
        for names in [*[(p,) for p in PINS], PINS]:
            with ExitStack() as stack:
                for name in names:
                    path = self.local / name
                    data = re.sub(rb'[a-f0-9]{64}', b'0' * 64, path.read_bytes())
                    stack.enter_context(changed(path, data))
                errors = self.check()
                for name in names:
                    self.assertIn(name, errors)
        png = self.local / MOBILE / 'nx-icon-192.png'
        for value in (None, png.read_bytes() + b'x'):
            with changed(png, value):
                self.check()
        js = self.local / MOBILE / 'app.js'
        lf = js.read_bytes().replace(b'\r\n', b'\n')
        for data in (lf, lf.replace(b'\n', b'\r\n')):
            with changed(js, data):
                self.check(0)

    def test_ci_clean_tree_checks(self):
        # A2 applies these independent Git checks after release_sync.
        for root in (self.local, self.hm):
            extra = root / 'untracked.txt'
            extra.write_bytes(b'x')
            try:
                self.assertIn(b'untracked.txt', git(root, 'ls-files', '--others', '--exclude-standard'))
                git(root, 'add', extra.name)
                self.assertIn(b'untracked.txt', git(root, 'diff', '--name-only', 'HEAD', '--'))
            finally:
                git(root, 'reset', '-q', 'HEAD', '--', extra.name)
                extra.unlink()
