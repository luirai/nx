"""Panel presentation contracts."""
from pathlib import Path
import sys
import unittest
ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/'src'));sys.path.insert(0,str(ROOT/'tools'))
from build import CONFIG,panel
from screen_catalog import CASES

class PresentationContracts(unittest.TestCase):
    def test_single_panel_dimensions_are_single_source(self):
        self.assertNotIn('menu',CONFIG['sizes'])
        self.assertEqual(CONFIG['sizes']['home'],[312,458])
        self.assertEqual(CONFIG['sizes']['workspace'],[312,458])
    def test_feedback_module_is_in_live_and_demo(self):
        for demo in (True,False):
            html=panel(demo=demo)
            self.assertEqual(html.count('window.NXFeedback ='),1)
            self.assertLess(html.index('window.NXFeedback ='),html.index('const config = window.NX_CONFIG;'))
            self.assertNotIn('id="toast"',html)
    def test_new_cases_cover_actual_pending_and_error_actions(self):
        cases={c['id']:c for c in CASES}
        for key in ('first-launch-pending','first-launch-failed','detail-date-saved','edit-save-failed','settings-saving','appearance-expanded'):
            self.assertIn(key,cases)
        self.assertEqual(cases['first-launch-pending']['steps'][0]['click'],'[data-action="launch-chatgpt"]')
    def test_expiration_placeholder_is_plain_noninteractive_text(self):
        source=(ROOT/'src/ui/app.js').read_text(encoding='utf-8')
        self.assertIn("const expiryNote=expiryDate?`${expiryDate} 到期`:''",source)
        self.assertNotIn('data-action="edit-expiry"',source)
        self.assertIn('<div class="detail-expiry-note"',source)
    def test_feedback_gallery_version_uses_product_version(self):
        for filename in ('tools/build_explorer.py','tools/build_gallery.py'):
            source=(ROOT/filename).read_text(encoding='utf-8')
            self.assertIn('APP_VERSION',source)
            self.assertNotIn('5.7.1',source)
