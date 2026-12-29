"""Offline desktop dock lifecycle and overlapping surfaces in Chrome."""
import argparse
import json
import sys
from pathlib import Path

from playwright.sync_api import expect

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools'))
from browser_session import browser_session
from build import panel


def check(browser, theme, output):
    page = browser.new_page(viewport={'width': 500, 'height': 600}, device_scale_factor=2)
    page.set_default_timeout(6000)
    errors = []
    page.on('pageerror', lambda error: errors.append(str(error)))
    query = f'?scenario=many&appearance={theme}&material=glass&backdrop='
    query += 'midnight' if theme == 'dark' else 'dawn'
    page.set_content(panel(demo=True).replace('window.NX_CONFIG=',
        f'window.NX_PREVIEW_QUERY={json.dumps(query)};'
        'window.chrome.webview=new EventTarget();window.NX_CONFIG=', 1))
    page.wait_for_function('window.NX_CASE_READY')
    page.evaluate("""()=>{
      const call=NXDemo.call;
      window.receipt=null;
      NXDemo.call=async(method,...args)=>{
        const result=await call(method,...args);
        return method==='get_data'?{...result,resume:receipt}:result;
      };
      window.terminal=async id=>{
        window.receipt={id,phase:'done',done:0,failed:0,blocked:0,waiting:0,total:1,delegated:1};
        await NXPreview.refresh();
      };
      window.resultNotice=(id,text)=>chrome.webview.dispatchEvent(new MessageEvent('message',
        {data:{event:'switch_notice',text,active:false,tone:'success',result:true,operation_id:id}}));
      window.nativeOutcome=(id,text,persistent=false)=>chrome.webview.dispatchEvent(new MessageEvent('message',
        {data:{event:'switch_notice',text,active:false,tone:'warning',result:false,
          operation_id:id,resume_outcome:true,persistent}}));
    }""")
    dock = page.locator('.status-dock')
    text = dock.locator('.status-text')

    def capture(name, selector):
        node = page.locator(selector)
        expect(node).to_be_visible()
        page.wait_for_timeout(400)
        assert node.evaluate("""n=>{
          const css=getComputedStyle(n), box=n.getBoundingClientRect(),
            app=document.querySelector('#app').getBoundingClientRect();
          return css.backgroundColor.endsWith(', 0.97)')&&css.backdropFilter.includes('blur(20px)')
            &&css.boxShadow!=='none'&&css.borderTopWidth==='1px'
            &&box.left>=app.left&&box.top>=app.top&&box.bottom<=app.bottom&&box.right<=app.right
            &&n.scrollWidth<=n.clientWidth+1&&n.scrollHeight<=n.clientHeight+1;
        }""")
        page.locator('#app').screenshot(path=output / f'{name}-{theme}.png')

    page.evaluate("terminal('first')")
    expect(text).to_have_text('已交由 Orca 调度接力')
    assert dock.evaluate("""dock=>{
      if(getComputedStyle(dock).willChange.includes('opacity'))return false;
      const box=dock.getBoundingClientRect();
      return [...document.querySelectorAll('.account-list .row')].some(n=>{
        const r=n.getBoundingClientRect();return r.y<box.bottom&&r.bottom>box.y;
      });
    }""")
    capture('toast', '.status-notification')
    dock.evaluate("""dock=>{
      window.fadeSeen=false;
      new MutationObserver(()=>{
        if(dock.inert && dock.getAnimations().some(a=>{
          const frames=a.effect.getKeyframes();
          return Number(frames[0]?.opacity)>0 && Number(frames.at(-1)?.opacity)===0;
        }))window.fadeSeen=true;
      }).observe(dock,{attributes:true,attributeFilter:['inert']});
    }""")
    page.wait_for_timeout(2200)
    page.evaluate('NXPreview.refresh()')
    page.evaluate("nativeOutcome('first','任务已跳过')")
    expect(text).to_have_text('已交由 Orca 调度接力')
    expect(dock).to_be_visible()
    expect(dock).to_be_hidden(timeout=1800)
    assert page.evaluate('!NXMotion.enabled() || window.fadeSeen')
    page.evaluate('NXPreview.refresh()')
    expect(dock).to_be_hidden()
    # A new outcome for the same operation must still appear.
    page.evaluate("receipt={...receipt,delegated:0,done:1};NXPreview.refresh()")
    expect(text).to_have_text('任务接续完成 1/1')
    dock.locator('.status-dismiss').click()
    expect(dock).to_be_hidden(timeout=700)
    page.mouse.move(1, 1)
    page.evaluate("nxHidden();resultNotice('hidden','账号已切换')")
    page.wait_for_timeout(4500)
    page.evaluate('nxShown()')
    expect(text).to_have_text('账号已切换')
    page.wait_for_timeout(3500)
    expect(dock).to_be_visible()
    expect(dock).to_be_hidden(timeout=1000)
    page.evaluate("nativeOutcome('review-event','任务接续待核实',true)")
    page.wait_for_timeout(4500)
    expect(text).to_have_text('任务接续待核实')
    page.evaluate("nativeOutcome('review-event','任务已被新输入取代')")
    expect(text).to_have_text('任务已被新输入取代')
    expect(dock).to_be_hidden(timeout=4500)
    page.evaluate("receipt={...receipt,id:'review',done:0,unresolved:1};NXPreview.refresh()")
    expect(text).to_have_text('任务接续待核实')
    page.wait_for_timeout(4500)
    expect(dock).to_be_visible()
    page.evaluate("receipt={...receipt,unresolved:0,superseded:1};NXPreview.refresh()")
    expect(text).to_have_text('任务已被新输入取代')
    expect(dock).to_be_hidden(timeout=4500)
    page.evaluate("terminal('hover')")
    page.wait_for_timeout(1500)
    text.hover()
    page.wait_for_timeout(4500)
    expect(dock).to_be_visible()
    page.mouse.move(1, 1)
    expect(dock).to_be_hidden(timeout=3000)
    page.evaluate("resultNotice('manual','任务已接续')")
    dock.locator('.status-dismiss').click()
    expect(dock).to_be_hidden(timeout=700)
    page.locator('[data-action=quota-overview]').click()
    page.locator('.quota-sort-trigger').click()
    capture('menu', '#quota-sort-options')
    page.evaluate("NXPreview.open(new URLSearchParams('open=connection-private'))")
    page.get_by_role('radio', name='手动扫码直连', exact=False).check()
    page.keyboard.press('Escape')
    capture('dialog', '.panel-confirm')
    # Reuse the native dialog and its real prompt on a dense account list.
    page.evaluate('nxShown()')
    page.locator('[data-action=quota-overview]').click()
    page.locator('.quota-overview-row').first.wait_for()
    page.wait_for_timeout(400)
    page.evaluate("document.querySelector('.panel-confirm').showModal()")
    assert page.locator('.panel-confirm').evaluate("""n=>{
      const box=n.getBoundingClientRect();
      return [...document.querySelectorAll('.quota-overview-row')].some(row=>{
        const r=row.getBoundingClientRect();return r.y<box.bottom&&r.bottom>box.y;
      });
    }""")
    capture('dialog-list', '.panel-confirm')
    page.evaluate("""async()=>{
      document.querySelector('.panel-confirm').close();
      receipt=null;
      NXDemo.scenario('update-available');
      nxShown();
      await NXPreview.refresh();
    }""")
    expect(dock.locator('[data-action=open-update]')).to_be_visible()
    expect(dock).to_be_hidden(timeout=4500)
    page.evaluate('NXPreview.refresh()')
    expect(dock).to_be_hidden()
    assert not errors, errors
    page.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--browser', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    with browser_session(args.browser) as browser:
        for theme in ('light', 'dark'):
            check(browser, theme, args.output)
            print(theme, 'passed')
