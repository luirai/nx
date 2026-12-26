"""Headless localhost keyboard tests. No desktop input. Synthetic shortcut data."""
import json
import os
import time
import sys
from pathlib import Path
from ui_remote_mobile_checks import fixture,browser_session
from nx.remote_stream import packet
from PIL import Image
import test_remote_picker as picker_test


class FollowHost(picker_test.SingleWindow):
    def prime(self):
        picker_test.win.u.SetThreadDpiAwarenessContext=lambda _: -4
        self.g.wid='fixture'
        self.g.size,self.g.bounds=picker_test.SIZE,picker_test.win.geometry(picker_test.ROOT,picker_test.SIZE)

    def attach(self,remote):
        old=remote.control
        self.replies=[]
        def control(ws):
            emit=ws.send
            def reply(raw):
                if remote.messages:
                    m=remote.messages[-1]
                    if m['type'] in ('acquire','key','text','tap'):
                        with self.r.lock:
                            result=self.r.command(self.s,m)
                        self.replies.append(result)
                        print('command',m['type'],m.get('value'),result['type'],result.get('seq'),result.get('error'),flush=True)
                        raw=json.dumps(result)
                return emit(raw)
            ws.send=reply
            old(ws)
        def frames(ws,hello):
            g=self.g
            g.follow.channel=hello['followId']
            image=Image.new('RGB',picker_test.SIZE,'#27344a')
            i=0
            while True:
                i+=1
                with self.r.lock:
                    g.frames[i]=time.monotonic()
                    meta=dict(epoch=g.epoch,frameId=i,size=image.size,overlay=True,
                              protection=self.a.protection.version,**picker_test.picker.frame_fields(g,i))
                ws.send(packet(image,meta,960))
                assert json.loads(ws.recv(timeout=3))=={'ack':i}
                time.sleep(.09)
        remote.control=control
        remote.frames=frames


def run(browser,name,follow=False):
    host=FollowHost()
    if follow:host.setUp()
    try:
        with fixture(True) as remote:
            if follow:host.attach(remote)
            if name in ('lease','reconnect'):
                control=remote.control
                def renewed(ws):
                    emit=ws.send
                    def reply(raw):
                        m=json.loads(raw)
                        if m['type']=='acquired':m['leaseId']=str(len(remote.messages))
                        return emit(json.dumps(m))
                    ws.send=reply
                    control(ws)
                remote.control=renewed
            p=browser.new_page(viewport=dict(width=844,height=390) if name in ("Ctrl+S","短语","rapid","foldedLandscape") else dict(width=390,height=844),is_mobile=True,has_touch=True)
            p.set_default_timeout(4500)
            p.on('pageerror',lambda e:print('page error',e))
            p.add_init_script("""{
              localStorage.setItem('chatgptnx.remote.shortcuts.v1',JSON.stringify({version:1,items:[
                ...['a','b','c'].map(text=>({id:text,kind:'text',label:text,text})),
                {id:'1',kind:'keys',label:'Enter',keys:['Enter']},
                {id:'2',kind:'text',label:'继续',text:'继续'},
                {id:'3',kind:'keys',label:'Ctrl+S',keys:['Control','s']},
                {id:'4',kind:'text',label:'短语',text:'短语'}
              ]}));
              window.WebSocket=class extends WebSocket {
                constructor(...a){super(...a);if(a[0].endsWith('/control'))window.ctl=this}
              };
            }""")
            p.goto(remote.url)
            p.tap('#pick')
            p.click('#choices [data-target=fixture]')
            p.wait_for_selector('#keyboard:enabled')
            def open_input():
                p.tap('#keyboard')
                p.wait_for_selector('#systemText:focus')
                assert p.get_attribute('#fnKey','aria-expanded')=='false' and p.is_hidden('#quickBar')
            def show_fn():
                if p.get_attribute('#fnKey','aria-expanded')!='true':
                    p.tap('#fnKey')
                p.wait_for_selector('#keys button')
            def tap(k):
                show_fn()
                p.locator('#keys').get_by_text(k,exact=True).tap()
            def commit(text):
                p.fill('#systemText',text)
                p.tap('#commitText')
            if name!='voice':
                open_input()
            def messages():
                return [m['value'] for m in remote.messages if m['type'] in ('text','key')]
            def snap():
                p.screenshot(path=Path(os.environ['NX_SCREENSHOTS'])/(name+'.png'))
            def lag():
                p.evaluate("""()=>{
                  const socket=ctl,original=socket.onmessage;
                  window.waiting=[];
                  socket.onmessage=e=>{
                    // The mock also acknowledges viewport changes. Hold only input receipts.
                    const reply=JSON.parse(e.data);
                    if(reply.type==='ack'&&reply.leaseId!=null)waiting.push(e);
                    else original.call(socket,e);
                  };
                  window.release=()=>{socket.onmessage=original;for(const e of waiting)original.call(socket,e)};
                  window.inject=m=>original.call(socket,{data:JSON.stringify(m)});
                  window.alerts=[];
                  new MutationObserver(()=>{if(notice.textContent)alerts.push(notice.textContent)})
                    .observe(notice,{childList:true});
                }""")
            if name in ('lateNotice','oldNotice'):
                if name=='lateNotice':lag()
                tap('继续')
                p.wait_for_timeout(180)
                assert messages()==['继续']
                if name=='lateNotice':
                    p.evaluate("dispatchEvent(new Event('blur'));notice.textContent='当前窗口已中断';release()")
                    p.wait_for_timeout(150)
                    assert p.text_content('#notice')=='当前窗口已中断'
                    p.tap('#resumeInput')
                    assert p.text_content('#notice')=='当前窗口已中断'
                else:
                    assert '未提交' in p.text_content('#notice')
                    p.tap('#pick')
                    p.tap('.fs-card[data-target=second]')
                    p.wait_for_selector('#keyboard:enabled')
                    assert '未提交' not in p.text_content('#notice')
                assert messages()==['继续']
            elif name=='held':
                show_fn()
                box=p.locator('#keys').get_by_text('Enter',exact=True).bounding_box()
                p.mouse.move(box['x']+10,box['y']+10)
                p.mouse.down()
                p.evaluate("dispatchEvent(new Event('blur'))")
                p.mouse.up()
                p.wait_for_timeout(180)
                print('held after blur',messages(),flush=True)
                assert not messages()
            elif name=='voice':
                # Only the main hold-to-talk button starts the synthetic recognizer.
                p.evaluate("""()=>{window.SpeechRecognition=class {
                  start(){window.current=this}
                  abort(){this.aborted=true}
                  stop(){this.stopped=true}
                  result(transcript){this.onresult({results:[Object.assign([{transcript}],{isFinal:true})]})}
                }}""")
                def hold():
                    bar=p.locator('#talkHold')
                    bar.wait_for()
                    rect=bar.bounding_box()
                    x,y=rect['x']+rect['width']/2,rect['y']+rect['height']/2
                    p.mouse.move(x,y)
                    p.mouse.down()
                    p.wait_for_selector('#talkBar[data-state=listening]')
                    return x,y

                hold()
                p.evaluate("window.prev=current;prev.result('失焦前');dispatchEvent(new Event('blur'))")
                p.mouse.up()
                assert p.evaluate('prev.aborted') and p.is_hidden('#kbdSheet')
                hold()
                p.evaluate("prev.result('迟到');prev.onend();current.result('待核对')")
                assert not messages()
                p.mouse.up()
                assert p.evaluate('current.stopped')
                p.evaluate('current.onend()')
                p.wait_for_selector('#systemText')
                assert p.input_value('#systemText')=='待核对' and not messages()
                p.fill('#systemText','')
                p.tap('#keyboard')
                x,y=hold()
                p.evaluate("current.result('作废')")
                p.mouse.move(x,y-70)
                p.mouse.up()
                assert p.evaluate('current.aborted') and p.is_hidden('#kbdSheet')
                hold()
                p.mouse.up()
                assert p.evaluate('current.stopped')
                p.evaluate("current.result('草稿');current.onend()")
                assert p.input_value('#systemText')=='草稿'
                p.fill('#systemText','修改后')
                p.evaluate("current.result('录音结束后');current.onend()")
                assert p.input_value('#systemText')=='修改后' and not messages()
                p.tap('#commitText')
                p.wait_for_selector('#kbdSheet',state='hidden')
                assert messages()==['修改后']
                p.tap('#more')
                p.tap('#historyButton')
                assert '修改后' in p.inner_text('#historyList')
                p.tap('#historyList button')
                assert p.input_value('#systemText')=='修改后'
                p.fill('#systemText','')
                p.tap('#keyboard')
                p.tap('#talkHold')
                p.wait_for_selector('#systemText:focus')
                p.fill('#systemText','')
                p.tap('#keyboard')
                hold()
                p.evaluate("current.onerror({error:'not-allowed'})")
                p.mouse.up()
                p.wait_for_selector('#systemText')
                assert p.input_value('#systemText')=='' and messages()==['修改后']
            elif name=='ime':
                cdp=p.context.new_cdp_session(p)
                try:
                    cdp.send('Input.imeSetComposition',dict(text='ni',selectionStart=2,selectionEnd=2))
                    assert p.input_value('#systemText')=='ni' and p.is_disabled('#commitText')
                    p.keyboard.press('Enter')
                    cdp.send('Input.insertText',dict(text='你'))
                finally:
                    cdp.detach()
                p.keyboard.press('Enter')
                assert p.input_value('#systemText')=='你' and p.is_enabled('#commitText')
                p.tap('#keyboard')
                open_input()
                assert p.input_value('#systemText')=='你'
                snap()
                tap('Enter')
                assert messages()==[]
                lag()
                p.tap('#commitText')
                p.wait_for_function('() => waiting.length === 1')
                assert messages()==['你'] and p.is_disabled('#commitText')
                assert p.input_value('#systemText')=='你'
                p.evaluate('release()')
                p.wait_for_function("() => systemText.value === ''")
                assert messages()==['你']
            else:
                lag()
                # Queue Fn phrases while the first receipt is pending. System
                # input keeps its draft until ack and blocks another submission.
                tap('a');tap('b')
                p.wait_for_function('() => waiting.length === 1')
                if follow:
                    # Same sequence but wrong target, lease or revision must not unblock the queue.
                    p.evaluate("""()=>{
                      const ack=JSON.parse(waiting[0].data);
                      inject({...ack,targetId:'other',targetRev:ack.targetRev+1});
                      inject({...ack,leaseId:'expired'});
                      inject({...ack,generation:ack.generation+1});
                    }""")
                if name=='rapid':
                    # Fn shortcuts now live inside the open keyboard.
                    p.evaluate("()=>{keyboard.click();keyboard.click();keyboard.click();keyboard.click()}")
                    p.wait_for_timeout(280)
                    assert p.is_hidden('#quickBar')
                    tap('Enter')
                elif name=='fold':
                    p.tap('#keyboard')
                    p.wait_for_timeout(300)
                elif name=='foldedLandscape':
                    tap('继续')
                elif name=='overflow':
                    p.evaluate("""()=>{for(let i=0;i<40;i++)keys.querySelector('button').click()}""")
                    tap('Enter')
                elif name=='focus':
                    p.tap('#trackpad')
                else:
                    tap(name if name in ('继续','Ctrl+S','短语') else 'Enter')
                p.wait_for_timeout(160)
                pre=messages()
                if name=='duplicate':
                    p.evaluate("inject(JSON.parse(waiting[0].data));inject(JSON.parse(waiting[0].data))")
                    p.wait_for_timeout(180)
                    assert messages()==['a','b']
                if name=='reject':
                    p.evaluate("inject({...JSON.parse(waiting[0].data),type:'rejected',error:'denied'})")
                if name=='timeout':p.wait_for_timeout(3200)
                if name in ('lease','reconnect'):
                    p.evaluate("dispatchEvent(new Event('blur'));window.oldConfirm=document.querySelector('#resumeInput');window.oldAck=waiting[0].data")
                    assert p.locator('#resumeInput').count()==1
                    if name=='reconnect':
                        p.evaluate("window.oldCtl=ctl;ctl.close()")
                        for _ in range(65):
                            if p.evaluate("ctl!==oldCtl&&ctl.readyState===1"):break
                            p.wait_for_timeout(100)
                        else:raise AssertionError('no new socket')
                        p.tap('#pick',timeout=6500)
                        p.wait_for_selector('#choices [data-target=fixture]',timeout=6500)
                        p.evaluate("oldConfirm.click();release()")
                        assert p.is_disabled('#keyboard')
                        p.click('#choices [data-target=fixture]')
                    else:
                        p.tap('#pick')
                        p.tap('.fs-card[data-target=second]')
                        p.evaluate("release()")
                    p.wait_for_selector('#keyboard:enabled')
                    p.evaluate("oldConfirm.click()")
                    assert p.locator('#resumeInput').count()==1
                    before=len(remote.messages)
                    p.tap('#resumeInput')
                    p.wait_for_timeout(120)
                    assert not [m for m in remote.messages[before:] if m['type'] in ('key','tap','text','acquire')]
                    if p.get_attribute('#keyboard','aria-expanded')=='false':open_input()
                    lag()
                    tap('c');commit('d')
                    p.wait_for_function('() => waiting.length === 1')
                    p.evaluate('inject(JSON.parse(oldAck))')
                    p.wait_for_timeout(160)
                    print(name,'after stale receipt',messages())
                    assert messages()==['a','c'] and p.input_value('#systemText')=='d'
                    p.evaluate('release()')
                    p.wait_for_timeout(240)
                    assert messages()==['a','c','d'] and p.input_value('#systemText')==''
                    print('PASS',name)
                    p.close()
                    return
                if name=='switch':
                    p.tap('#pick')
                    p.tap('.fs-card[data-target=second]')
                    p.wait_for_selector('#keyboard:enabled')
                if name=='stale':p.wait_for_timeout(1700)
                if name=='blur':p.evaluate("dispatchEvent(new Event('blur'))")
                if name=='revoke':p.evaluate("inject({type:'revoked'})")
                if name in ('reject','overflow','timeout','blur','focus'):tap('Enter')
                if name=='timeout':
                    p.tap('#keyboard')
                    p.wait_for_timeout(300)
                    assert p.locator('#resumeInput').count()==1
                    p.screenshot(path=Path(os.environ['NX_SCREENSHOTS'])/'folded-warning.png')
                    p.tap('#keyboard')
                    p.wait_for_timeout(300)
                p.evaluate('release()')
                p.wait_for_timeout(350)
                alerts=p.evaluate('alerts')
                print(name,'before',pre,'after',messages(),'notice',alerts,flush=True)
                if name=='继续':
                    assert p.is_visible('#notice')
                    overlap=p.evaluate("""()=>{
                      const a=document.querySelector('#notice').getBoundingClientRect();
                      return ['#systemBar','#quickBar','#trackpad','#bar'].filter(s=>{
                        const b=document.querySelector(s).getBoundingClientRect();
                        return Math.min(a.right,b.right)>Math.max(a.left,b.left)&&
                               Math.min(a.bottom,b.bottom)>Math.max(a.top,b.top);
                      });
                    }""")
                    assert not overlap, overlap
                if name=='foldedLandscape':
                    p.tap('#keyboard')
                    p.wait_for_selector('#kbdSheet[inert]',state='attached')
                    assert p.is_hidden('#systemText') and p.is_hidden('#quickBar') and p.is_visible('#talkHold')
                    assert p.is_visible('#notice')
                    overlap=p.evaluate("""()=>{
                      const a=document.querySelector('#notice').getBoundingClientRect();
                      return ['#trackpad','#bar','#talkHold'].filter(s=>{
                        const b=document.querySelector(s).getBoundingClientRect();
                        return Math.min(a.right,b.right)>Math.max(a.left,b.left)&&
                               Math.min(a.bottom,b.bottom)>Math.max(a.top,b.top);
                      });
                    }""")
                    assert not overlap, overlap
                    # The notice floats above the header. The keyboard action must
                    # remain reachable while the acknowledgement is visible.
                    assert p.evaluate("""()=>{
                      const a=document.querySelector('#keyboard').getBoundingClientRect();
                      return document.elementFromPoint(a.x+a.width/2,a.y+a.height/2)?.closest('#keyboard')!=null;
                    }""")
                if name in ('Enter','继续','fold','timeout','overflow','rapid'):snap()
                assert pre==['a']
                if name in ('reject','overflow','timeout','blur','revoke','focus','switch','stale'):
                    assert messages()==['a']
                    if name not in ('switch','revoke'):
                        assert not any('核对' in m for m in alerts)
                        assert '核对' in p.inner_text('#resumeInput')
                    else:
                        assert not p.locator('#notice').text_content().startswith('输入中断')
                    if name in ('reject','timeout','overflow','stale'):
                        if name=='timeout':
                            # Reopening the sheet during suspension keeps Fn
                            # folded. Both direct and shortcut input stay blocked.
                            p.tap('#fnKey')
                            assert p.is_hidden('#quickBar') and p.is_disabled('#commitText')
                        else:
                            tap('Enter')
                        assert messages()==['a']
                        before=len(remote.messages)
                        p.locator('#resumeInput').tap(timeout=900)
                        p.wait_for_timeout(200)
                        assert not [m['type'] for m in remote.messages[before:] if m['type']!='ping']
                        assert not p.locator('#resumeInput').count()
                        tap('c');tap('Enter')
                        p.wait_for_timeout(250)
                        assert messages()==['a','c','Enter'],messages()
                else:
                    tail='继续' if name=='foldedLandscape' else ('Enter' if name in ('rapid','duplicate') else name)
                    assert messages()==['a','b']+([] if name=='fold' else [tail])
                    assert ('未提交' in p.text_content('#notice'))==(name in ('继续','foldedLandscape'))
                if follow:
                    for ack in host.replies[1:]:
                        assert all(k in ack for k in ('seq','windowId','epoch','leaseId','generation','followId','targetId','targetRev'))
            print("PASS",name,flush=True)
            p.close()
    finally:
        if follow:host.doCleanups()


if __name__=='__main__':
    with browser_session(Path(os.environ['NX_BROWSER'])) as browser:
        failed=[]
        for name in sys.argv[1:] or ['Enter','继续','Ctrl+S','短语','fold','foldedLandscape','ime','voice','reject','timeout','overflow','blur','focus','revoke','switch','stale','rapid','held','duplicate','lease','reconnect','lateNotice','oldNotice']:
            try:
                run(browser,name,name in ('Enter','继续','Ctrl+S','短语','fold','foldedLandscape','reject','timeout','rapid','duplicate'))
            except Exception:
                import traceback
                traceback.print_exc()
                failed.append(name)
        assert not failed,failed
