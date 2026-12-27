"""Run Item 210 against the built desktop panel in installed headless Chrome."""
import argparse
from pathlib import Path
import sys

from playwright.sync_api import expect

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools'))
from browser_session import browser_session
from build import panel

FIXTURE = """async theme => {
  const original = NXDemo.call;
  window.usageCalls = [];
  window.quotaFixture = {enabled:true, includeArchive:true};
  window.usageOperation = null;
  let finish;
  window.finishUsage = () => { window.usageOperation = null; finish({ok:true}); };
  const reset = Date.now()/1000 + 3600;
  const quota = (used, duration_mins) => ({used, duration_mins, label:duration_mins===300?'5h':'\u5468', resets_at:reset});
  NXDemo.call = async (method, ...args) => {
    usageCalls.push([method,...args]);
    if(method==='refresh_usage_scope'){
      window.usageOperation={id:'item210-refresh',kind:'usage',completed:1,total:3};
      return new Promise(resolve => { finish=resolve; });
    }
    const value = await original(method,...args);
    if(method!=='get_data')return value;
    if(!quotaFixture.enabled)return {...value,operation:window.usageOperation,background_refreshing:true};
    const plans = [
      ['Pro_Lite',[quota(90,10080)]],
      ['plus',[quota(80,300),quota(40,10080)]],
      ['pro',[quota(20,300),quota(20,10080)]],
      ['pro',[quota(100,300),quota(100,10080)]],
    ];
    return {...value,operation:window.usageOperation,background_refreshing:true,
      provider_accounts:[],agent_usage:{available:{},rows:[]},
      accounts:value.accounts.slice(0,quotaFixture.includeArchive?4:3).map((a,i)=>({...a,plan:plans[i][0],windows:plans[i][1],
        archived:i===3,ok:true,error_code:null,quota_pending:i===0,quota_retained:false,
        quota_legacy:false,fetched_at:Math.floor(Date.now()/1000)}))};
  };
  await NXPreview.appearance(theme);
  await NXPreview.refresh();
}"""

GEOMETRY = """selector => {
  const app=document.querySelector('#app'), rect=app.getBoundingClientRect();
  const active=document.querySelector('#sheet');
  const nodes=[...active.querySelectorAll(selector)];
  return [app.scrollWidth-app.clientWidth,...nodes.flatMap(node=>{
    const b=node.getBoundingClientRect();
    return [Math.max(0,rect.left-b.left),Math.max(0,b.right-rect.right)];
  })];
}"""


def check(browser, theme, output):
    page = browser.new_page(viewport={'width':312,'height':458}, color_scheme=theme,
                            reduced_motion='reduce', device_scale_factor=1)
    errors=[]
    page.on('pageerror', lambda error: errors.append(str(error)))
    try:
        page.set_content(panel(demo=True))
        page.evaluate('NXPreviewReady')
        page.evaluate(FIXTURE, theme)
        page.locator('#home [data-action=quota-overview]').click()
        summary = page.locator('[data-summary-platform=codex]')
        expect(summary.locator('[data-summary-window="5h"] [role=progressbar]')).to_have_attribute('aria-valuenow','74.5')
        expect(summary.locator('[data-summary-window=weekly] [role=progressbar]')).to_have_attribute('aria-valuenow','56.9')
        expect(page.locator('.quota-summary-estimate')).to_have_count(1)
        page.evaluate('async()=>{quotaFixture.includeArchive=false;await NXPreview.refresh()}')
        page.locator('[data-action=toggle-quota-sort]').click()
        page.locator('[data-action=quota-scope][data-value=five]').click()
        rows=page.locator('.quota-overview-row')
        expect(rows).to_have_count(3)
        expect(rows.nth(0).locator('.badge')).to_have_text('Pro')
        expect(rows.nth(1).locator('.badge')).to_have_text('Plus')
        expect(rows.nth(2).locator('.badge')).to_have_text('Pro Lite')
        assert max(page.evaluate(GEOMETRY,'.quota-summary, .quota-summary *, .quota-overview-window')) <= .5
        expect(page.locator('.status-dock')).to_be_hidden()
        page.screenshot(path=output / ('01-quota-weighted-light.png' if theme=='light' else '02-quota-weighted-dark.png'))

        page.evaluate('async()=>{quotaFixture.enabled=false;NXPreview.home();await NXPreview.refresh()}')
        page.locator('#home [data-action=usage-all]').click()
        expect(page.locator('.usage-trend .trend')).to_be_visible(timeout=1500)
        expect(page.locator('.usage-chart-empty')).to_have_count(0)
        expect(page.locator('.status-dock')).to_be_hidden()
        assert max(page.evaluate(GEOMETRY,'.usage-trend, .usage-platform-line, .usage-filter, [data-action=usage-refresh]')) <= .5
        page.screenshot(path=output / ('03-usage-cached-light.png' if theme=='light' else '04-usage-cached-dark.png'))
        for days in ('7','180','all','30'):
            period=page.locator(f'[data-action=usage-period][data-value="{days}"]')
            period.click()
            page.wait_for_function('(days)=>usageCalls.some(([method,period])=>method==="read_usage_all"&&String(period)===days)',arg=days)
            expect(page.locator('.usage-chart-empty')).to_have_count(0)
            expect(page.locator('.status-dock')).to_be_hidden()

        counts = 'usageCalls.filter(([method])=>["get_usage_all","get_usage","refresh_usage_scope"].includes(method)).length'
        assert page.evaluate(counts)==0
        assert page.evaluate('usageCalls.filter(([method,,warm])=>method==="read_usage_all"&&warm).length')==1
        refresh=page.locator('[data-action=usage-refresh]').first
        refresh.click()
        expect(refresh.locator('.spinner')).to_be_visible()
        page.evaluate('NXPreview.refresh()')
        expect(refresh).to_have_attribute('aria-label','\u6b63\u5728\u5237\u65b0\u7528\u91cf 1/3')
        expect(page.locator('.status-dock')).to_be_hidden()
        assert page.evaluate(counts)==1
        page.evaluate('finishUsage()')
        expect(refresh.locator('.spinner')).to_have_count(0)
        expect(refresh).to_be_enabled()
        assert not errors,errors
    finally:
        page.close()


def check_refresh_errors(browser):
    page = browser.new_page(viewport={'width':312,'height':458}, reduced_motion='reduce')
    try:
        page.set_content(panel(demo=True))
        page.evaluate('NXPreviewReady')
        page.evaluate("""() => {
            const original = NXDemo.call;
            let lastResult = null;
            window.usageFailure = 'submission';
            NXDemo.call = async (method, ...args) => {
                if (method === 'refresh_usage_scope') {
                    if (usageFailure === 'submission') return {ok:false,error_code:'fixture'};
                    const id = 'usage-' + usageFailure;
                    lastResult = {id,kind:'usage',ok:usageFailure === 'partial',failed:1};
                    return {ok:true,operation_id:id};
                }
                const data = await original(method, ...args);
                return method === 'get_data' && lastResult ? {...data,last_result:lastResult} : data;
            };
        }""")
        page.locator('#home [data-action=usage-all]').click()
        refresh = page.locator('[data-action=usage-refresh]').first
        for failure, label in (
            ('submission', '用量刷新失败'),
            ('partial', '部分用量刷新失败'),
            ('completed', '用量刷新失败'),
        ):
            page.evaluate('value => { window.usageFailure = value; }', failure)
            refresh.click()
            expect(refresh).to_have_attribute('aria-label', label)
            assert '?' not in refresh.get_attribute('aria-label')
    finally:
        page.close()


if __name__=='__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('chrome',type=Path)
    parser.add_argument('output',type=Path)
    parser.add_argument('--refresh-errors-only',action='store_true')
    args=parser.parse_args()
    with browser_session(args.chrome) as browser:
        check_refresh_errors(browser)
        print('Item 210 Chrome usage refresh error labels passed')
        if not args.refresh_errors_only:
            args.output.mkdir(parents=True,exist_ok=True)
            for theme in ('light','dark'):
                check(browser,theme,args.output)
            print('Item 210 Chrome passed in both themes at 312x458')
