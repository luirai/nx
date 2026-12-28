"""Two real headless tabs. Playwright focus emulation hides visibility transitions."""
from pathlib import Path
from contextlib import contextmanager
import json, subprocess, sys, tempfile, time
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"tools"))
from websockets.sync.client import connect
from build_mobile_harness import fixture

@contextmanager
def browser(exe):
    with tempfile.TemporaryDirectory() as profile:
        args = [exe, '--disable-sync', '--headless=new', '--no-first-run', '--disable-extensions',
                '--disable-background-networking', '--no-default-browser-check',
                '--remote-debugging-port=0','--user-data-dir='+profile,'about:blank']
        with subprocess.Popen(args,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,
                              creationflags=getattr(subprocess,'CREATE_NO_WINDOW',0)) as proc:
            portfile=Path(profile)/'DevToolsActivePort'
            for _ in range(100):
                if portfile.exists() or proc.poll() is not None:break
                time.sleep(.05)
            port,path=portfile.read_text().splitlines()
            with connect('ws://127.0.0.1:'+port+path,proxy=None) as sock:
                i=0
                def call(method,session=None,**params):
                    nonlocal i
                    i+=1
                    sock.send(json.dumps(dict(id=i,method=method,params=params,**({'sessionId':session} if session else {}))))
                    while True:
                        r=json.loads(sock.recv(timeout=5))
                        if r.get('id')==i:
                            assert 'error' not in r,method
                            return r['result']
                try:yield call
                finally:call('Browser.close')


def run(c,host):
    a=c('Target.createTarget',url='about:blank')['targetId']
    b=c('Target.createTarget',url='about:blank',background=True)['targetId']
    s=c('Target.attachToTarget',targetId=a,flatten=True)['sessionId']
    def js(code):
        r=c('Runtime.evaluate',s,expression=code,returnByValue=True)
        assert not r.get('exceptionDetails'),code
        return r['result'].get('value')
    def wait(code):
        for _ in range(180):
            if js(code):return
            time.sleep(.04)
        raise AssertionError(code)
    c('Page.enable',s)
    c('Emulation.setDeviceMetricsOverride',s,width=366,height=810,deviceScaleFactor=1,mobile=True)
    c('Emulation.setTouchEmulationEnabled',s,enabled=True)
    c('Page.addScriptToEvaluateOnNewDocument',s,source="""{
            window.changes=[];
            document.addEventListener('visibilitychange',e=>changes.push([document.visibilityState,e.isTrusted]));
            const timer=window.setTimeout;
            window.setTimeout=(fn,ms,...args)=>timer(fn,ms===25?900:ms,...args);
            window.WebSocket=class extends WebSocket {
                    constructor(...args){super(...args);if(args[0].endsWith('/control'))window.ctl=this}
            };
    }""")
    c('Page.navigate',s,url=host.url)
    for n,reason in enumerate(('hidden','disconnect'),1):
        wait("!!document.querySelector('#choices [data-target=fixture]')")
        js("document.querySelector('#choices [data-target=fixture]').click()")
        wait("!!document.querySelector('#keyboard:enabled')")
        time.sleep(.2)
        x,y=js("var box=document.querySelector('#trackpad').getBoundingClientRect();[box.x+80,box.y+50]")
        for kind,dx in [('touchStart',0),('touchMove',32)]:
            c('Input.dispatchTouchEvent',s,type=kind,touchPoints=[dict(x=x+dx,y=y,id=1)])
        wait("parseFloat(document.querySelector('#pointer').style.left)>50")
        # The leading pointer sample is synchronous. Only the samples after
        # this boundary would be stale input on a replacement transport.
        wait("!!document.querySelector('#keyboard:enabled')")
        js("window.oldControl=ctl;true")
        for _ in range(50):
            if sum(m['type']=='move' for m in host.messages)>=n:break
            time.sleep(.01)
        before=sum(m['type']=='move' for m in host.messages)
        assert before==n
        if reason=='hidden':
            c('Target.activateTarget',targetId=b)
            wait("document.hidden&&oldControl.readyState===3")
            c('Target.activateTarget',targetId=a)
            wait('!document.hidden')
            assert js('changes.slice(-2)')==[['hidden',True],['visible',True]]
        else:
            js("ctl.close()")
        wait("oldControl!==ctl&&oldControl.readyState===3&&ctl.readyState===1&&!!document.querySelector('#link.live')")
        c('Input.dispatchTouchEvent',s,type='touchEnd',touchPoints=[])
        time.sleep(1.1)
        assert js("""document.querySelector('#screen').classList.contains('landing') && document.querySelector('#keyboard').disabled
            && document.querySelector('#videoCanvas').hidden && !document.querySelector('#pointer:not([hidden])')""")
        kinds=[m['type'] for m in host.messages]
        assert kinds.count('acquire')==n and kinds.count('move')==before and not set(kinds)&{'tap','resume','key','text'},kinds
        print(reason,'reconnected without acquiring or sending input')


def jitter(exe):
    from ui_remote_item211 import browser_session, setup, CATALOG, stage
    with browser_session(exe) as chrome:
        ctx, page, errors = setup(chrome, 'light')
        try:
            page.evaluate('deliver', dict(CATALOG, continuity='v1'))
            stage(page)
            page.evaluate("""()=>{
              window.first=ctl;window.probes=[];
              const send=ctl.send.bind(ctl);
              ctl.send=raw=>{
                const m=JSON.parse(raw);
                if(m.type==='ping'){if(m.nonce)probes.push(m);return}
                send(raw);
              };
              window.wake=age=>{
                const now=Date.now.bind(Date);
                dispatchEvent(new Event('pagehide'));
                if(!videoCanvas.hidden||!keyboard.disabled)throw Error('background picture or input');
                Date.now=()=>now()+age;
                dispatchEvent(new Event('pageshow'));
                for(let i=0;i<4;i++)dispatchEvent(new Event('focus'));
              };
              wake(120000);
            }""")
            page.wait_for_timeout(1450)
            assert page.evaluate('first===ctl&&ctl.readyState===1&&probes.length===2')
            page.evaluate("deliver({type:'pong',nonce:probes[0].nonce})")
            page.wait_for_timeout(1650)
            assert page.evaluate('first===ctl&&ctl.readyState===1')
            for age in [200,5000,30000,120000]:
                page.evaluate('age=>{wake(age);deliver({type:"ack"})}',age)
                page.wait_for_timeout(30)
            assert page.evaluate("first===ctl&&probes.length===6")
            page.evaluate("""()=>{
              const real=Date.now;
              Date.now=()=>real()+4000;
              navigator.connection.dispatchEvent(new Event('change'));
              dispatchEvent(new Event('focus'));
            }""")
            page.wait_for_function('()=>ctl!==first',timeout=4600)
            assert page.evaluate("probes.length===8&&commands.filter(m=>m.csrf).length===2")
            page.evaluate("()=>{window.second=ctl;ctl.onclose({code:4009});dispatchEvent(new Event('online'))}")
            page.wait_for_timeout(1100)
            assert page.evaluate("ctl===second&&dynamicPill.textContent.includes('点击接管')&&dynamicPill.tabIndex===0")
            page.locator('#dynamicPill').press('Enter')
            page.wait_for_function('()=>commands.some(m=>m.takeover)')
            page.evaluate("()=>{window.last=ctl;deliver({type:'revoked'});dispatchEvent(new Event('focus'))}")
            page.wait_for_timeout(1100)
            assert page.evaluate("ctl===last&&ctl.readyState===3&&commands.filter(m=>m.takeover).length===1")
            assert not errors, errors
            print('Late first nonce, authenticated traffic, 3s silence, 4009, trusted takeover and revocation passed')
        finally:
            ctx.close()


if __name__=='__main__':
    jitter(sys.argv[1])
    with fixture(True) as host, browser(sys.argv[1]) as call:
        run(call,host)
