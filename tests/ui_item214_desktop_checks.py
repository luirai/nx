"""Targeted desktop regressions in Chrome with synthetic native responses."""
import argparse
import sys
import unittest
from pathlib import Path

from playwright.sync_api import expect

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
from browser_session import browser_session
from build import panel


class DesktopChecks(unittest.TestCase):
    def check_in_both_themes(self, check):
        for theme in ("light", "dark"):
            with self.subTest(theme=theme):
                with self.browser.new_context(
                    viewport={"width": 312, "height": 458},
                    color_scheme=theme,
                    reduced_motion="reduce",
                ) as context:
                    page = context.new_page()
                    errors = []
                    page.on("pageerror", lambda error: errors.append(str(error)))
                    page.set_default_timeout(3500)
                    page.set_content(self.html.replace(
                        "window.NX_CONFIG=", f'window.NX_PREVIEW_QUERY="?appearance={theme}";window.NX_CONFIG=', 1
                    ))
                    page.wait_for_function("window.NX_CASE_READY")
                    expect(page.locator("html")).to_have_attribute("data-appearance", theme)
                    self.assertEqual(page.locator("#app").evaluate(
                        "app => [app.clientWidth, app.clientHeight]"), [312, 458])
                    check(page)
                    self.assertEqual(errors, [])

    def test_poll_errors_preserve_panel_until_host_destroyed(self):
        def check(page):
            page.evaluate('''() => {
                const call=NXDemo.call;
                window.failRead=async code=>{
                    NXDemo.call=(m,...args)=>m!=='get_data'?call(m,...args):
                        code==='bad'?{}:code?Promise.reject(new Error(code)):call(m,...args);
                    await NXPreview.refresh();
                };
            }''')
            for code in ('bridge_timeout', 'bridge_busy', 'bad', 'quota_timeout'):
                page.evaluate('code=>failRead(code)', code)
                self.assertNotIn('本地连接中断', page.locator('body').inner_text())
            page.evaluate("failRead('bridge_destroyed')")
            expect(page.locator('body')).to_contain_text('本地连接中断')
            page.evaluate("failRead('')")
            expect(page.locator('body')).not_to_contain_text('本地连接中断')
        self.check_in_both_themes(check)

    def test_invalid_credential_reselection_clears_preview(self):
        def check(page):
            page.evaluate("""() => {
                const call = NXDemo.call;
                const responses = [
                    {ok:true, accounts:[{email:'synthetic@example.com', source:'记录 1'}], issues:[]},
                    {ok:true, cancelled:true},
                    {ok:false, error:'JSON 格式无效'},
                ];
                NXDemo.call = (name, ...args) => name === 'credential_import_choose'
                    ? Promise.resolve(responses.shift())
                    : call(name, ...args);
            }""")
            page.evaluate("NXPreview.open(new URLSearchParams('open=data-import'))")
            page.locator('[data-action="import-credential-open"]').click()
            chooser = page.locator('[data-action="import-credential-choose"]')
            commit = page.locator('[data-action="import-credential-save"]')
            account = page.get_by_text("synthetic@example.com", exact=True)
            expect(account).to_be_visible()
            expect(commit).to_be_enabled()
            chooser.click()
            expect(account).to_be_visible()
            expect(commit).to_be_enabled()
            chooser.click()
            expect(page.get_by_role("alert")).to_be_visible()
            expect(account).to_have_count(0)
            expect(page.locator('[data-action="import-credential-save"]:enabled')).to_have_count(0)
            expect(page.get_by_role("alert")).to_have_text("JSON 格式无效")
        self.check_in_both_themes(check)

    def test_new_diagnostics_failure_clears_previous_success(self):
        def check(page):
            page.evaluate("""() => {
                const call = NXDemo.call;
                const responses = [
                    {ok:true, cancelled:true},
                    {ok:true, path:'D:/synthetic-report.json'},
                    {ok:false, error:'save_failed'},
                ];
                NXDemo.call = (name, ...args) => name === 'export_diagnostics'
                    ? Promise.resolve(responses.shift())
                    : call(name, ...args);
            }""")
            page.evaluate("NXPreview.open(new URLSearchParams('open=data-transfer'))")
            export = page.locator('[data-action="diagnostics-export"]')
            success = page.get_by_text("已导出到 D:/synthetic-report.json", exact=True)
            export.click()
            expect(export).to_be_enabled()
            expect(success).to_have_count(0)
            export.click()
            expect(success).to_be_visible()
            export.click()
            expect(page.locator("#announcer")).to_have_text("体检报告导出失败")
            expect(success).to_have_count(0)
        self.check_in_both_themes(check)

    def test_diagnostics_cancel_clears_previous_success(self):
        def check(page):
            page.evaluate("""() => {
                const call = NXDemo.call;
                const responses = [
                    {ok:true, path:'D:/synthetic-report.json'},
                    {ok:true, cancelled:true},
                ];
                NXDemo.call = (name, ...args) => name === 'export_diagnostics'
                    ? Promise.resolve(responses.shift())
                    : call(name, ...args);
            }""")
            page.evaluate("NXPreview.open(new URLSearchParams('open=data-transfer'))")
            export = page.locator('[data-action="diagnostics-export"]')
            success = page.get_by_text("已导出到 D:/synthetic-report.json", exact=True)
            export.click()
            expect(success).to_be_visible()
            export.click()
            expect(export).to_be_enabled()
            expect(success).to_have_count(0)
        self.check_in_both_themes(check)

    def test_quota_badges_survive_long_aliases(self):
        def check(page):
            page.evaluate("""() => {
                const call = NXDemo.call;
                NXDemo.call = async (method, ...args) => {
                    const value = await call(method, ...args);
                    if (method !== 'get_data') return value;
                    return {...value, accounts:value.accounts.slice(0, 3).map((account, index) => ({
                        ...account, plan:['pro', 'pro_lite', 'plus'][index],
                        alias:'一段很长的账号备注用来测试窄面板省略文本'.repeat(3),
                    }))};
                };
            }""")
            page.evaluate("NXPreview.open(new URLSearchParams('open=quota-overview'))")
            badges = page.locator(".quota-overview-row .badge")
            self.assertCountEqual(badges.all_text_contents(), ["Pro", "Pro Lite", "Plus"])
            results = badges.evaluate_all("""badges => badges.map(badge => {
                const row = badge.closest('.quota-overview-row');
                const label = row.querySelector('strong');
                const range = document.createRange();
                range.selectNodeContents(badge);
                return [badge.textContent,
                    getComputedStyle(badge).flexShrink === '0',
                    range.getBoundingClientRect().width <= badge.clientWidth,
                    label.scrollWidth > label.clientWidth,
                    badge.getBoundingClientRect().right <= row.getBoundingClientRect().right];
            })""")
            self.assertTrue(all(all(badge[1:]) for badge in results), results)
        self.check_in_both_themes(check)

    def test_superseded_history_badge_keeps_side_padding(self):
        def check(page):
            page.evaluate("""() => {
                const call = NXDemo.call;
                NXDemo.call = (method, ...args) => method === 'get_resume_details'
                    ? Promise.resolve([{
                        id:'synthetic-session', updated_at:Date.now()/1000, items:[{
                            title:'示例任务', state:'superseded',
                            status_label:'已被新输入取代', note:'已被新输入取代',
                        }],
                    }])
                    : call(method, ...args);
            }""")
            page.evaluate("NXPreview.open(new URLSearchParams('open=settings&expand=resume-history'))")
            row = page.locator('[data-disclosure="resume-history"] .resume-inline-row')
            badge = row.locator(".resume-inline-result")
            expect(badge).to_have_text("已取代")
            expect(row.locator(".resume-inline-reason")).to_have_text("已被新输入取代")
            self.assertTrue(badge.evaluate("""badge => {
                const range = document.createRange();
                range.selectNodeContents(badge);
                const text = range.getBoundingClientRect(), cell = badge.getBoundingClientRect();
                const row = badge.closest('.resume-inline-row').getBoundingClientRect();
                return text.left - cell.left >= 3 && cell.right - text.right >= 3
                    && row.right - cell.right >= 10;
            }"""))
        self.check_in_both_themes(check)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", required=True, type=Path)
    arguments = parser.parse_args()
    DesktopChecks.html = panel(demo=True)
    with browser_session(arguments.browser) as browser:
        DesktopChecks.browser = browser
        result = unittest.TextTestRunner(verbosity=2).run(
            unittest.defaultTestLoader.loadTestsFromTestCase(DesktopChecks)
        )
    raise SystemExit(not result.wasSuccessful())
