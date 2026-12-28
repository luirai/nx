"""Loopback-only compatibility matrix. Run legacy page rows with its matching source and NX_BUILD_ROOT."""
import json
import os
import sys
from pathlib import Path
from ui_remote_mobile_checks import fixture, browser_session


def check(browser, case, width=390, height=844):
    with fixture(True) as host:
        control=host.control
        mode=[case.split('-')[-1]]
        def simulate(ws):
            emit=ws.send
            def reply(raw):
                m=json.loads(raw)
                if m['type']=='acquired':
                    m.pop('inputAck',None)
                    if mode[0] not in ('old','unadvertised'):
                        m['inputAck']='lease-v1' if mode[0]!='unknown' else 'other'
                if m['type']=='ack' and mode[0] in ('old','missing'):
                    m.pop('leaseId',None)
                return emit(json.dumps(m))
            ws.send=reply
            control(ws)
        host.control=simulate
        p=browser.new_page(viewport=dict(width=width,height=height),is_mobile=True,has_touch=True,
                           color_scheme='dark' if width>height else 'light')
        p.set_default_timeout(4000)
        p.add_init_script('''window.WebSocket=class extends WebSocket {
            constructor(...a){super(...a);if(a[0].endsWith('/control'))window.ctl=this}
        }''')
        legacy=case.startswith('legacy-')
        p.goto(host.url)
        if not legacy:
            p.wait_for_selector('#windowHome #choices')
        p.tap('#choices [data-target=fixture]')
        p.wait_for_selector('#pick:visible')
        p.wait_for_timeout(420)
        start=0
        def wire():
            return [(m['type'],m.get('value')) for m in host.messages[start:] if m['type'] in ('tap','key','text')]
        def snap(label):
            p.screenshot(path=Path(os.environ['NX_SCREENSHOTS'])/f'{label}-{width}x{height}.png')
        def type_ab():
            p.tap('#keyboard')
            p.wait_for_selector('#systemText:focus')
            p.fill('#systemText','a')
            p.tap('#commitText')
            if mode[0] not in ('missing','old'):
                p.wait_for_function("()=>document.querySelector('#systemText').value===''")
            p.fill('#systemText','b')
            if mode[0] in ('missing','old'):
                assert p.is_disabled('#commitText')
                p.eval_on_selector('#commitText','button=>button.click()')
            else:
                p.tap('#commitText')
        if not legacy and mode[0] in ('old','unknown','unadvertised'):
            if p.is_enabled('#keyboard'):
                type_ab()
            p.evaluate("document.querySelectorAll('#keys button').forEach(b=>b.click())")
            p.wait_for_timeout(200)
            snap('update')
            print(case,width,'blocked wire',wire(),flush=True)
            assert wire()==[]
            assert p.is_disabled('#keyboard') and p.is_disabled('#floatKeys')
            assert p.is_disabled('#openEditor') and p.is_hidden('#systemText')
            assert '更新' in p.inner_text('#dynamicPill') and not p.is_visible('#notice')
            assert p.eval_on_selector('#dynamicPill','b=>b.scrollWidth<=b.clientWidth')
            p.tap('#trackpad')
            p.wait_for_timeout(240)
            assert wire()==[('tap','left')],wire()
            start=len(host.messages)
            mode[0]='new'
            p.tap('#pick')
            p.tap('#choices .app-slide[aria-label*="个屏幕"]')
            p.tap('#choices [data-target=second]')
            p.wait_for_selector('#keyboard:enabled')
            assert not p.is_visible('#dynamicPill:has-text("直输停用")') and wire()==[]
            type_ab()
            p.wait_for_timeout(300)
            assert wire()==[('text','a'),('text','b')]
        else:
            type_ab()
            if mode[0] in ('missing','old'):
                pad=p.locator('#trackpad').bounding_box()
                p.wait_for_timeout(3250)
                snap('legacy-timeout' if legacy else 'interrupt')
                print(case,width,'no lease ACK',wire(),flush=True)
                assert wire()==[('text','a')]
                if not legacy:
                    assert not p.is_visible('#notice')
                    assert p.locator('#trackpad').bounding_box()==pad
                    overlap=p.eval_on_selector('#resumeInput',"""b=>{
                      const r=b.getBoundingClientRect(), pad=document.querySelector('#trackpad').getBoundingClientRect();
                      if(b.scrollWidth>b.clientWidth || r.left<0 || r.right>innerWidth ||
                         r.top<0 || r.bottom>innerHeight || (r.bottom>pad.top && r.right>pad.left))
                        return {button:r.toJSON(),pad:pad.toJSON()};
                    }""")
                    assert not overlap,overlap
                    p.fill('#systemText','c')
                    assert p.is_disabled('#commitText')
                    p.eval_on_selector('#commitText','button=>button.click()')
                    p.tap('#resumeInput')
                    p.wait_for_timeout(200)
                    assert wire()==[('text','a')]
            else:
                p.wait_for_timeout(300)
                print(case,width,'wire',wire(),flush=True)
                assert wire()==[('text','a'),('text','b')]
                if not legacy:
                    mode[0]='old'
                    if case=='reconnect-new':
                        p.evaluate("window.oldCtl=ctl;ctl.close()")
                        for _ in range(65):
                            if p.evaluate('ctl!==oldCtl&&ctl.readyState===1'):break
                            p.wait_for_timeout(100)
                        else:raise AssertionError('no new control socket')
                        if not p.is_visible('#dynamicPill:has-text("直输停用")'):
                            if not p.is_visible('#choices'):
                                p.tap('#pick')
                            p.tap('#choices [data-target=fixture]')
                    else:
                        p.tap('#pick')
                        p.tap('#choices .app-slide[aria-label*="个屏幕"]')
                        p.tap('#choices [data-target=second]')
                    p.wait_for_selector('#dynamicPill:visible:has-text("直输停用")')
                    assert p.is_disabled('#keyboard') and len(wire())==2
        p.close()
        print('PASS',case,width,height,flush=True)


if __name__=='__main__':
    with browser_session(Path(os.environ['NX_BROWSER'])) as browser:
        for case in sys.argv[1:] or ['current-new','current-unknown','current-unadvertised','reconnect-new','current-old','current-missing']:
            for w,h in ([(320,568),(480,320),(390,844),(568,320)] if case in ('current-old','current-missing') else [(390,844)]):
                check(browser,case,w,h)
