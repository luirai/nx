"""Only synthetic text, clipboard, windows and localhost transport."""
import json
import os
import sys
from pathlib import Path
from ui_remote_mobile_checks import fixture,browser_session


def run(browser,case):
    if case=='server':
        from ui_remote_order import FollowHost
        from unittest.mock import patch
        from nx import remote_stream as stream
        import time
        h=FollowHost()
        h.setUp()
        try:
            g=h.g
            g.follow=None
            g.frames[1]=time.monotonic()
            with patch.object(stream.Grant,'check_identity',lambda g:None),patch.object(stream.inputs,'acquire',side_effect=PermissionError):
                result=h.r.command(h.s,dict(type='acquire',epoch=g.epoch,windowId=g.wid,frameId=1,protection=h.a.protection.version))
            print('focus response fields',sorted(result))
            assert result==dict(type='focus',windowId=g.wid,epoch=g.epoch,generation=h.a.generation)
        finally:h.doCleanups()
        return
    if case=='oldFollow':
        from ui_remote_order import FollowHost
        h=FollowHost()
        h.setUp()
        try:
            with fixture(True) as remote:
                h.attach(remote)
                old=remote.control
                def legacy(ws):
                    emit=ws.send
                    def strip(raw):
                        m=json.loads(raw)
                        m.pop('inputAck',None)
                        return emit(json.dumps(m))
                    ws.send=strip
                    old(ws)
                remote.control=legacy
                p=browser.new_page(viewport=dict(width=390,height=844),has_touch=True,is_mobile=True)
                try:
                    p.goto(remote.url)
                    p.tap('#screen.landing #choices [data-target=fixture]')
                    p.wait_for_selector('#dynamicPill:visible:has-text("直输停用")',timeout=4000)
                    assert p.is_disabled('#keyboard') and p.is_disabled('#floatKeys')
                    assert p.is_disabled('#openEditor') and p.is_hidden('#systemText')
                    p.evaluate("document.querySelectorAll('#keys button').forEach(b=>b.click())")
                    p.tap('#trackpad')
                    assert not any(m['type']=='tap' for m in remote.messages)
                    pad=p.locator('#trackpad').bounding_box()
                    x,y=pad['x']+pad['width']/2,pad['y']+pad['height']/2
                    p.mouse.move(x,y)
                    p.mouse.down()
                    p.mouse.move(x+30,y,steps=3)
                    p.mouse.up()
                    p.tap('#trackpad')
                    p.wait_for_timeout(260)
                    assert [m['type'] for m in remote.messages if m['type'] in ('key','text','tap')]==['tap']
                    assert h.replies[-1]['type']=='ack'
                finally:p.close()
        finally:h.doCleanups()
        return
    with fixture(True) as host:
        if case in ('timeout','protected'):
            from unittest.mock import patch as mock_patch
            import build_mobile_harness as harness
            original=harness.packet
            def packet(image,meta,width):
                return original(image,dict(meta,frameBinding='protection-v1',generation=1,confirm=case=='protected'),width)
            binding=mock_patch.object(harness,'packet',packet)
            binding.start()
        control=host.control
        def simulated(ws):
            emit=ws.send
            def reply(raw):
                m=json.loads(raw)
                if case=='timeout' and m['type'] in ('acquired','released'):return
                if case=='lost' and m['type']=='acquired':
                    m.update(windowId='fixture',epoch='demo',generation=1,protection=0,state='CONTROLLING')
                if m['type']=='acquired' and case in ('current','legacy','pending'):
                    if case=='pending':return
                    m={'type':'focus'}
                    if case=='current':m.update(windowId='fixture',epoch='demo',generation=1)
                return emit(json.dumps(m))
            ws.send=reply
            control(ws)
        host.control=simulated
        p=browser.new_page(viewport=dict(width=390,height=844),has_touch=True,is_mobile=True)
        p.set_default_timeout(4000)
        p.add_init_script("""{
          window.reads=0;
          Object.defineProperty(navigator,'clipboard',{value:{readText:async()=>{
            reads++;return window.waitPaste?new Promise(resolve=>window.deliver=resolve):'粘贴测试'
          }}});
          window.WebSocket=class extends WebSocket {
            constructor(...a){super(...a);if(a[0].endsWith('/control'))window.ctl=this}
          };
          window.inject=m=>ctl.onmessage({data:JSON.stringify(m)});
        }""")
        def wire():
            return [m['value'] for m in host.messages if m['type'] in ('text','key')]
        def paste():
            p.tap('#more:visible, #extras:visible')
            p.tap('#stagePaste')
        def back_to_windows(claims=1):
            p.wait_for_selector('#screen.landing #choices:visible')
            p.wait_for_selector('#choices [data-target=fixture]:visible')
            assert p.is_hidden('#plane canvas') and p.is_disabled('#keyboard') and p.is_disabled('#openEditor')
            assert not p.locator('#retryFocus,#releaseControl,#viewBar,#stageStatus').count()
            assert len([m for m in host.messages if m['type']=='acquire'])==claims
            assert not wire()
        try:
            p.goto(host.url)
            p.tap('#screen.landing #choices [data-target=fixture]')
            if case=='protected':
                back_to_windows(claims=0)
                assert '操控已中断' in p.inner_text('#notice')
                return
            if case=='timeout':
                back_to_windows()
                assert '未收到操控确认' in p.inner_text('#notice')
                return
            if case in ('current','legacy','pending'):
                p.wait_for_timeout(450)
                assert any(m['type']=='acquire' for m in host.messages)
                if case=='pending':
                    p.evaluate("inject({type:'focus',windowId:'fixture',epoch:'retired',generation:1})")
                    assert p.is_visible('#plane canvas') and p.is_hidden('#choices')
                    p.evaluate("inject({type:'focus',windowId:'fixture',epoch:'demo',generation:1})")
                back_to_windows()
                assert '未能激活窗口' in p.inner_text('#notice')
                return
            p.wait_for_selector('#keyboard:enabled')
            if case=='lost':
                lost=dict(type='rejected',error='focus_lost',windowId='fixture',epoch='demo',
                          generation=1,protection=0,state='VIEWING',confirm=True)
                p.evaluate('m=>inject(m)',dict(lost,leaseId='old'))
                assert p.is_enabled('#keyboard')
                p.evaluate('m=>inject(m)',dict(lost,leaseId='demo'))
                back_to_windows()
                assert '失去焦点' in p.inner_text('#notice')
                p.tap('#choices [data-target=fixture]')
                p.wait_for_selector('#keyboard:enabled')
                p.wait_for_selector('#choices',state='hidden')
                assert p.is_visible('#plane canvas') and p.is_hidden('#choices')
                return
            if case in ('late','bare'):
                p.tap('#pick')
                p.tap('.fs-card[data-target=second]')
                p.wait_for_selector('#keyboard:enabled')
                p.evaluate("inject({type:'focus'})" if case=='bare' else "inject({type:'focus',windowId:'fixture',epoch:'demo'})")
                print(case,'new target still active',p.is_visible('#pick'))
                assert p.is_visible('#pick') and p.is_enabled('#keyboard')
                return
            p.tap('#keyboard')
            p.wait_for_selector('#systemText:focus')
            assert p.is_disabled('#commitText') and p.is_hidden('#quickBar')
            if case=='async':
                p.tap('#keyboard')
                p.tap('#full')
                p.tap('#floatKeys')
                p.wait_for_selector('#systemText:focus')
                assert p.get_attribute('#floatKeys','aria-expanded')=='true'
                p.evaluate('window.waitPaste=true')
                paste()
                p.wait_for_function("() => typeof window.deliver === 'function'")
                p.evaluate("dispatchEvent(new Event('blur'));deliver('迟到')")
                p.wait_for_timeout(150)
                assert not wire() and p.evaluate('reads')==1
                return
            p.evaluate("""()=>{
              const old=ctl.onmessage;
              ctl.onmessage=e=>{
                const m=JSON.parse(e.data);
                if(m.type==='ack'&&m.seq===1)window.late=()=>old.call(ctl,e);
                else old.call(ctl,e)
              }
            }""")
            p.keyboard.insert_text('a')
            p.keyboard.press('Enter')
            assert not wire() and p.is_enabled('#commitText')
            # Open the rail before the interruption. During recovery even
            # opening it is blocked, but an already visible key must stay inert.
            p.tap('#fnKey')
            p.wait_for_selector('#quickBar')
            p.tap('#commitText')
            p.wait_for_function("() => typeof window.late === 'function'")
            assert wire()==['a'] and p.is_disabled('#commitText')
            if case=='stalled':
                p.evaluate("inject({type:'rejected',seq:1,leaseId:'demo',error:'denied'})")
            else:
                p.evaluate("dispatchEvent(new Event('blur'))")
            p.wait_for_selector('#resumeInput')
            assert p.is_disabled('#openEditor')
            p.evaluate("late()")
            assert p.input_value('#systemText')=='a' and p.is_disabled('#commitText')
            if p.is_editable('#systemText'):
                p.fill('#systemText','故障期间')
                p.keyboard.press('Backspace')
                p.keyboard.press('Enter')
                assert p.is_disabled('#commitText')
                p.fill('#systemText','')
            p.locator('#keys').get_by_text('Enter',exact=True).tap()
            paste()
            p.wait_for_selector('#openEditor')
            assert p.is_disabled('#openEditor')
            # The collapsed draft cannot submit or bypass the interruption guard.
            p.locator('#openEditor').evaluate('e=>e.click()')
            assert p.is_hidden('#systemText') and p.is_visible('#resumeInput')
            assert wire()==['a'] and p.evaluate('reads')==0
            p.tap('#trackpad')
            p.wait_for_timeout(230)
            assert any(m['type']=='tap' for m in host.messages)
            assert p.is_visible('#resumeInput')
            p.tap('#resumeInput')
            p.wait_for_timeout(120)
            assert wire()==['a']
            paste()
            p.wait_for_timeout(180)
            assert wire()==['a','粘贴测试'] and p.evaluate('reads')==1
        finally:
            p.close()
            if case in ('timeout','protected'):binding.stop()


if __name__=='__main__':
    with browser_session(Path(os.environ['NX_BROWSER'])) as browser:
        failed=[]
        for case in sys.argv[1:] or ('timeout','protected','lost','uncertain','stalled','async','late','bare','pending','current','legacy','server','oldFollow'):
            try:
                run(browser,case)
                print(case,'PASS')
            except Exception:
                import traceback
                traceback.print_exc()
                failed.append(case)
        assert not failed,failed
