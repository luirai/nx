from pathlib import Path
import unittest
ROOT = Path(__file__).resolve().parents[1]


class InlineSourceContracts(unittest.TestCase):
    def test_no_experimental_layout_files_in_source_tree(self):
        self.assertFalse((ROOT/'tools/proposals').exists())
        self.assertFalse((ROOT/'docs/proposals').exists())
    def test_native_resume_does_not_touch_composer(self):
        ps=(ROOT/'src/continue_in_desktop.ps1').read_text(encoding='utf-8-sig')
        self.assertNotIn('Send-ResumeMessage',ps)
        self.assertNotIn('Find-Composer',ps)
        self.assertNotIn('$unique[0]',ps)
    def test_input_mutating_fallback_still_absent(self):
        ps=(ROOT/'src/continue_in_desktop.ps1').read_text(encoding='utf-8-sig')
        for forbidden in ['.SetValue(', 'SendKeys(', 'Set-Clipboard', 'Start-Process']:
            self.assertNotIn(forbidden,ps)
    def test_controller_has_no_obsolete_editor_or_settings_subpage_views(self):
        source=(ROOT/'src/ui/app.js').read_text(encoding='utf-8').split('function renderSheet(')[1].split('const inlineWrites=')[0]
        for route in ['edit','automation','notifications','relay-accounts','resume-message','hotkeys','archives']:
            self.assertNotIn("case '"+route+"':",source)
    def test_settings_list_is_separate_from_switcher_information(self):
        settings=(ROOT/'src/ui/views/settings.js').read_text(encoding='utf-8')
        relay=settings.split('function relay(c)')[1].split('function hotkeys(c)')[0]
        self.assertNotIn('accountChoice',relay)
        self.assertNotIn('quotaSummary',relay)
        self.assertIn('quotaSummary(account)',(ROOT/'src/ui/components.js').read_text(encoding='utf-8'))

if __name__=='__main__':unittest.main()
