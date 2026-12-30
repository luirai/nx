"""Single-panel migration and automatic-resume results, using synthetic data only."""
from pathlib import Path
import sys,unittest
ROOT=Path(__file__).resolve().parents[1];sys.path.insert(0,str(ROOT/'src'));sys.path.insert(0,str(ROOT/'tools'))
from build import panel
from screen_catalog import CASES

class SinglePresentationTests(unittest.TestCase):
 def test_no_compact_or_manual_routes_or_buttons_in_product(self):
  html=panel()
  for marker in ('compact-panel','compact-home','compact-confirm','tray-accounts','full-panel','resume-manual','copy-resume-message','panel_mode'):
   with self.subTest(marker=marker):self.assertNotIn(marker,html)
 def test_catalog_only_single_panel_states(self):
  for c in CASES:
   self.assertNotIn('compact',c['query']);self.assertNotIn('compact',c['expected']);self.assertNotIn('手动接续',c['label'])
class NativeSourceBoundariesTests(unittest.TestCase):
 def test_native_helper_has_no_editor_write_or_clipboard_path(self):
  s=(ROOT/'src/continue_in_desktop.ps1').read_text(encoding='utf-8-sig')
  for forbidden in ('.SetValue(', 'Set-Clipboard', 'Start-Process', 'SendKeys', 'codex://'):
   self.assertNotIn(forbidden,s)
  self.assertNotIn('Assert-EmptyComposer $composer',s);self.assertNotIn('Assert-CollapsedCaret $composer',s)
  self.assertNotIn('KEYBDINPUT',s);self.assertNotIn('Send-ResumeMessage',s)
 def test_automatic_navigation_waits_for_idle_but_explicit_open_is_separate(self):
  s=(ROOT/'src/continue_in_desktop.ps1').read_text(encoding='utf-8-sig')
  start=s.index("# Select the unique sidebar entry")
  self.assertNotIn("-not $NavigateOnly -and -not [NXResumeWindow]::Idle()",s[start:])
 def test_unused_input_lock_is_removed(self):
  s=(ROOT/'src/continue_in_desktop.ps1').read_text(encoding='utf-8-sig')
  self.assertNotIn('class NXInputGuard',s)
  self.assertNotIn('Process.GetCurrentProcess().Kill()',s)
if __name__=='__main__':unittest.main()
