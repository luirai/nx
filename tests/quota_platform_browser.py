"""Check the quota overview's timer, accessibility and interrupted filters in Chrome."""
from pathlib import Path
import sys

from playwright.sync_api import expect

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools'))
from browser_session import browser_session, demo_html


def expiry(page):
    page.clock.install()
    page.set_content(demo_html())
    page.wait_for_function('window.NX_CASE_READY')
    reset = page.evaluate("""async () => {
      const start=Date.now(),call=NXDemo.call;
      const rows=[
        {platform:'antigravity',name:'Native fixture',quota:{groups:[{name:'Gemini',buckets:[
          {window:'5h',remaining_fraction:.42,reset_time:start+1500}
        ]}]}},
        {platform:'zcode',name:'ISO fixture',quota:{groups:[{buckets:[
          {window:'weekly',remaining_fraction:.55,reset_time:new Date(start+3000).toISOString()}
        ]}]}}
      ];
      window.quotaFixtureReads=0;
      NXDemo.call=async (method,...args)=>{
        const data=await call(method,...args);
        if(method!=='get_data')return data;
        window.quotaFixtureReads++;
        return {...data,agent_usage:{rows}};
      };
      await NXPreview.open(new URLSearchParams('open=quota-overview'));
      return String((start+1500)/1000);
    }""")
    reads = page.evaluate('quotaFixtureReads')
    summary = page.locator('.quota-summary')
    native = page.locator('.quota-source-row[data-platform=antigravity]')
    iso = page.locator('.quota-source-row[data-platform=zcode]')
    expect(native.locator('[data-reset]')).to_have_attribute('data-reset', reset)
    bar = summary.get_by_role('progressbar', name='Antigravity · Gemini 5h 剩余')
    expect(bar).to_have_attribute('aria-valuenow', '42')
    expect(summary.get_by_text('Antigravity · Gemini 周 剩余未提供')).to_be_attached()
    page.clock.run_for(1800)
    expect(native.locator('.quota-history')).to_have_count(1)
    expect(bar).to_have_count(0)
    expect(iso.locator('.quota-history')).to_have_count(0)
    page.clock.run_for(1800)
    expect(iso.locator('.quota-history')).to_have_count(1)
    expect(summary.locator('[data-summary-platform=zcode]')).to_have_count(0)
    assert page.evaluate('quotaFixtureReads') == reads


def motion(page, theme, material):
    page.set_content(demo_html(f'open=quota-overview&scenario=quota-platforms&appearance={theme}&material={material}'))
    page.wait_for_function('window.NX_CASE_READY')
    result = page.evaluate("""async () => {
      const apply=value=>document.querySelector(`[data-action=quota-platform][data-value=${value}]`);
      const summary=document.querySelector('.quota-summary');
      const metrics=summary.querySelector('.quota-summary-metrics'), list=summary.nextElementSibling;
      const shell=node=>['backgroundColor','boxShadow','borderRadius','padding','borderWidth']
        .map(key=>getComputedStyle(node)[key]).join('|');
      const homeShell=shell(document.querySelector('#home .current-card'));
      const sharedShell=[summary,...list.querySelectorAll('.quota-account-card')].every(node=>shell(node)===homeShell);
      const opacity=()=>[metrics,list].map(node=>Number(getComputedStyle(node).opacity));
      const height=()=>summary.getBoundingClientRect().height;
      const top=summary.getBoundingClientRect().top;
      const initial=height();
      apply('codex').click();
      const heightMotion=summary.getAnimations().find(a=>a.effect.getKeyframes().some(f=>'height'in f));
      const timing=heightMotion.effect.getTiming();
      for(const node of [summary,metrics,list])for(const a of node.getAnimations())a.currentTime=55;
      const middle=height(),before=opacity();
      const follows=Math.abs(summary.getBoundingClientRect().bottom-list.getBoundingClientRect().top)<.01;
      apply('dsh').click();
      const after=opacity();
      const pins=[top,summary.getBoundingClientRect().top];
      await Promise.all(summary.getAnimations().map(a=>a.finished));
      pins.push(summary.getBoundingClientRect().top);
      const final=height(),settled=summary.getAnimations().length===0&&!summary.style.height;
      return {initial,middle,final,before,after,pins,settled,follows,sharedShell,duration:timing.duration,easing:timing.easing};
    }""")
    assert result['initial'] > result['middle'] > result['final'], result
    assert result['duration'] == 220 and result['easing'] == 'cubic-bezier(0.22, 1, 0.36, 1)', result
    assert max(result['pins']) - min(result['pins']) < .01 and result['settled'], result
    assert result['follows'] and result['sharedShell'], result
    assert all(abs(a - b) < .025 for a, b in zip(result['before'], result['after'])), result

    problems = page.evaluate("""async () => {
      const selector=value=>`[data-action=quota-platform][data-value=${value}]`;
      const indicator=document.querySelector('.quota-platform-indicator');
      const all=document.querySelector(selector('all')), next=document.querySelector(selector('antigravity'));
      all.click();
      const midflight=Math.abs(all.getBoundingClientRect().left-indicator.getBoundingClientRect().left)>1;
      next.addEventListener('click',()=>{
        const style=document.createElement('style');
        style.textContent='.quota-platform-indicator { transition:none !important; }';
        document.head.append(style);
      },{once:true});
      const [result]=await NXPreview.inspectMotion([{click:selector('antigravity'),quotaPlatform:true}]);
      return {midflight,problems:result.problems};
    }""")
    assert problems['midflight'], problems
    assert problems['problems'] == ['筛选指示器缺少衔接动画'], problems


def main(browser_path):
    viewport = {'width': 312, 'height': 458}
    with browser_session(browser_path) as browser:
        page = browser.new_page(viewport=viewport, reduced_motion='reduce')
        expiry(page)
        page.close()
        for material in ('glass', 'solid'):
            for theme in ('light', 'dark'):
                page = browser.new_page(viewport=viewport, reduced_motion='no-preference')
                motion(page, theme, material)
                page.close()
    print('Quota platform browser: 5/5 scenarios passed')


if __name__ == '__main__':
    main(Path(sys.argv[1]))
