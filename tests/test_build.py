"""Resource composition stays offline and shares native panel geometry."""
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'src'))
sys.path.insert(0, str(ROOT / 'tools'))
from build import CONFIG, panel, ui_source_digest, windows_version, APP_VERSION
from nx.desktop import DEFAULT_CONFIG


class BuildTests(unittest.TestCase):
    def test_source_digest_normalizes_webmanifest_newlines(self):
        with tempfile.TemporaryDirectory() as folder, patch('build.ROOT', Path(folder)):
            manifest = Path(folder) / 'src/ui/remote-mobile/manifest.webmanifest'
            manifest.parent.mkdir(parents=True)
            source = b'{\n  "name": "ChatGPTnx"\n}\n'
            manifest.write_bytes(source)
            digest = ui_source_digest()
            manifest.write_bytes(source.replace(b'\n', b'\r\n'))
            self.assertEqual(ui_source_digest(), digest)
            manifest.write_bytes(source.replace(b'ChatGPTnx', b'Fixture'))
            self.assertNotEqual(ui_source_digest(), digest)

    def test_native_and_html_share_geometry(self):
        self.assertEqual(CONFIG, DEFAULT_CONFIG)

    def test_windows_file_version_matches_application(self):
        resource = windows_version()
        self.assertIn(f"StringStruct('FileVersion', '{APP_VERSION}')", resource)
        self.assertIn(f"StringStruct('ProductVersion', '{APP_VERSION}')", resource)
        self.assertIn(f'filevers={tuple(map(int, APP_VERSION.split("."))) + (0,)}', resource)

    def test_production_has_no_demo_data_or_external_resources(self):
        html = panel()
        self.assertNotIn('@example.com', html)
        self.assertNotIn('function seed(', html)
        self.assertNotIn('<script src=', html)
        self.assertNotIn('<link ', html)
        self.assertIn('class="live"', html)

    def test_modules_are_loaded_once_before_app_initialization(self):
        for demo in (False, True):
            with self.subTest(demo=demo):
                html = panel(demo=demo)
                for marker in ('window.NXMotion =', 'window.NXUsageMotion =', 'window.NXLocalMotion=', 'window.NXFeedback =', 'window.NXMath =', 'window.NXComponents =', 'window.NXRuntime =',
                               'window.NXViews.accounts =', 'window.NXViews.resume =',
                               'window.NXViews.usage =', 'window.NXViews.settings ='):
                    self.assertEqual(html.count(marker), 1)
                    self.assertLess(html.index(marker), html.index('const config = window.NX_CONFIG;'))
                self.assertEqual(html.count('function seed('), int(demo))
