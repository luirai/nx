"""Exercise the installed Chrome with a synthetic relay and real mobile UI."""
from pathlib import Path
import sys

from ui_mobile_wire import ART, CHROME, browser_session
from ui_remote_mobile_phase4 import CATALOG, SESSION, SOCKETS
from ui_remote_mobile_startup import BUILD, HOST, ORIGIN, SAVED, fixture


def check(browser, output):
    context, page, _ = fixture(browser, mock_socket=False,
                               init=SOCKETS.replace('  const image = await', ART + '  const image = await'),
                               replies=[(200, dict(SESSION, route='relay', computerId=HOST))])
    # Substitute only the transport. Load real per-host preferences and route labels.
    page.route('**/relay.js?v=' + BUILD, lambda r: r.fulfill(content_type='text/javascript', body="""
      export * from './relay.js?fixture';
      export const channel=path=>Object.assign(new WebSocket('/'+path),{applyRouteMode:()=>true});
      export const request=path=>fetch('/v2/'+path).then(r=>r.json());
    """))
    page.route('**/v2/status', lambda r: r.fulfill(json=CATALOG['status']))
    errors = []
    page.on('pageerror', lambda error: errors.append(str(error)))
    page.set_default_timeout(5500)
    tap = page.tap

    def shot(name):
        if output:
            page.screenshot(path=output / (name + '.png'))

    def settled():
        page.wait_for_timeout(480)
        assert not errors, errors

    def menu():
        tap('#dockGrip')
        settled()
        assert page.evaluate("""()=>{
          const cell=fullApps.firstElementChild.offsetWidth;
          return fullApps.clientWidth>=cell&&fullApps.clientWidth%cell===0&&fullApps.scrollLeft%cell===0&&
            getComputedStyle(fullApps).scrollSnapType==='x mandatory'&&
            [fullApps,fullRatio,extras,floatKeys,exitFull].every(node=>{
              const r=node.getBoundingClientRect();
              return r.width&&node.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));
            });
        }""")

    try:
        page.goto(ORIGIN + SAVED)
        page.wait_for_function('()=>!!window.ctl')
        page.evaluate('deliver', dict(CATALOG, ratioV1=True, ratioRevision=0, ratioPrefs={}))
        tap('#choices [data-target=editor]')
        page.wait_for_function('()=>!!window.hello')
        page.evaluate("""async()=>{
          let id=0;
          const picture=async()=>feed(await records({id:++id,shape:[1440,1000]}));
          await picture();setInterval(picture,650);
        }""")
        page.wait_for_function("()=>commands.some(m=>m.type==='acquire')")
        page.evaluate("""()=>deliver({...commands.find(m=>m.type==='acquire'),type:'acquired',
          state:'CONTROLLING',revision:1,inputAck:'lease-v1',leaseId:'fixture',ratioResizable:true,
          geometryRev:3,visibleWidth:1440,visibleHeight:1000})""")
        page.wait_for_function('()=>!keyboard.disabled&&island.dataset.owner==="split"')
        settled()
        tap('#fullscreenEnter')
        page.wait_for_selector('#screen.immersive')
        settled()
        page.wait_for_selector('#stage[data-scenery]')
        page.evaluate("""()=>{
          window.framesDrawn=0;
          const ctx=seamScenery.getContext('2d'),clear=ctx.clearRect.bind(ctx);
          ctx.clearRect=(...args)=>{framesDrawn++;clear(...args)};
          window.padHits=0;
          pad.addEventListener('pointerdown',()=>padHits++,{passive:true});
        }""")
        page.touchscreen.tap(185, 420)
        page.wait_for_timeout(1000)
        count = page.evaluate('framesDrawn')
        print('scenery frames', count, flush=True)
        assert 8 <= count <= 23
        assert page.evaluate("""()=>padHits===1&&devicePixelRatio===2&&
          seamScenery.width===innerWidth&&seamScenery.height===innerHeight&&
          getComputedStyle(seamScenery).pointerEvents==='none'&&
          getComputedStyle(stage).backgroundColor==='rgba(0, 0, 0, 0)'&&
          !seamScenery.getContext('2d').getImageData(5,310,380,210).data.some(Boolean)""")
        shot('08-fs-margin-ambience-portrait')
        menu()
        shot('03-fs-menu-clean-portrait')
        page.evaluate('fullApps.scrollLeft=fullApps.scrollWidth')
        settled()
        assert page.evaluate("""()=>fullApps.scrollLeft>0&&
          fullApps.lastElementChild.getBoundingClientRect().right===fullApps.getBoundingClientRect().right""")
        page.evaluate("""()=>{
          window.geometry=()=>JSON.stringify([stage,pad].map(n=>n.getBoundingClientRect()));
          window.initial=geometry();
        }""")
        tap('#extras')
        settled()
        assert page.evaluate("""()=>work.inert&&geometry()===initial&&seamScenery.hidden&&
          getComputedStyle(island).opacity==='0'&&getComputedStyle(islandShape).pointerEvents==='none'&&
          getComputedStyle(document.querySelector('.sheet-backdrop')).backgroundColor==='rgba(0, 0, 0, 0.44)'&&
          sheetStack.offsetWidth===innerWidth&&sheetStack.getBoundingClientRect().bottom===innerHeight&&
          overlaySheet.offsetHeight===sheetStack.offsetHeight&&getComputedStyle(sheetStack).overflow==='clip'""")
        shot('04-fs-settings-sheet-dark')
        page.emulate_media(color_scheme='light')
        settled()
        shot('05-fs-settings-sheet-light')
        tap('#overlaySheet [data-open=connectionSheet]')
        settled()
        assert page.evaluate("""()=>{
          const opt=routeMode.firstElementChild,s=getComputedStyle(opt),line=getComputedStyle(opt,'::before');
          return geometry()===initial&&connectionSheet.offsetHeight===sheetStack.offsetHeight&&
            routeMode.clientWidth===opt.offsetWidth*4&&s.fontSize==='16px'&&opt.offsetHeight===46&&
            getComputedStyle(routeMode).borderTopWidth==='0px'&&line.width==='14px'&&line.height==='2px'&&
            routeStatus.innerText==='云中继';
        }""")
        shot('07-fs-subpage-connection-light')
        page.emulate_media(color_scheme='dark')
        settled()
        shot('06-fs-subpage-connection-dark')
        page.focus('#routeMode [aria-checked=true]')
        for value in ('wifi', 'private', 'cloud', 'auto'):
            page.keyboard.press('ArrowRight')
            assert page.evaluate("document.activeElement.dataset.value") == value
            assert page.evaluate("key=>localStorage.getItem(key)", 'nx-route:' + HOST) == value
            assert page.inner_text('#routeStatus') == ('暂走云中继' if value in ('wifi', 'private') else '云中继')
        tap('#connectionSheet [data-back]')
        settled()
        page.keyboard.press('Escape')
        settled()
        assert page.evaluate('!work.inert&&document.activeElement===dockGrip&&!seamScenery.hidden')
        # Seek both timelines and reverse within a single task, before another paint.
        page.evaluate("""()=>{
          const shade=document.querySelector('.sheet-backdrop');
          const seek=node=>{
            const a=node.getAnimations()[0];
            a.pause();a.currentTime=65;
          };
          const y=()=>sheetStack.getBoundingClientRect().top;
          const opacity=()=>Number(getComputedStyle(shade).opacity);
          extras.click();
          for(const action of [()=>shade.click(),()=>extras.click()]){
            seek(sheetStack);seek(shade);
            const before=y(),alpha=opacity();
            action();
            if(!work.inert||shade.hidden||shade.inert||geometry()!==initial||
                alpha<=0||alpha>=1||Math.abs(alpha-opacity())>.005||Math.abs(before-y())>1)
              throw Error('drawer discontinuity or early unlock');
          }
          sheetStack.getAnimations()[0].finish();shade.getAnimations()[0].finish();
          overlaySheet.querySelector('[data-open=appearanceSheet]').click();
          seek(appearanceSheet);
          const r=appearanceSheet.getBoundingClientRect();
          appearanceSheet.querySelector('[data-back]').click();
          const b=appearanceSheet.getBoundingClientRect();
          if(r.x<=0||r.x>=innerWidth||r.y!==b.y||r.y!==y()||Math.abs(r.x-b.x)>1)
            throw Error('page reversal');
        }""")
        settled()
        page.evaluate("""()=>{
          document.querySelector('.sheet-backdrop').click();
          for(const n of [sheetStack,document.querySelector('.sheet-backdrop')]){
            const a=n.getAnimations()[0];a.pause();a.currentTime=80;
          }
        }""")
        page.touchscreen.tap(190, 250)
        assert page.evaluate("work.inert&&padHits===1&&getComputedStyle(island).opacity==='0'")
        page.evaluate("document.getAnimations().filter(a=>a.playState==='paused').forEach(a=>a.finish())")
        settled()
        page.evaluate("pick.click()")
        settled()
        tap('#filmstripTray .window-find')
        settled()
        assert page.evaluate('document.activeElement===windowSearch&&island.dataset.state==="search"')
        page.evaluate("document.querySelector('.sheet-backdrop').click()")
        settled()
        menu()
        tap('#floatKeys')
        settled()
        assert page.evaluate('document.activeElement===systemText')
        page.evaluate("""()=>{
          floatKeys.click();
          const a=kbdSheet.getAnimations()[0];a.pause();a.currentTime=120;
        }""")
        assert page.evaluate("""()=>kbdSheet.inert&&kbdSheet.offsetHeight>0&&
            Number(getComputedStyle(kbdSheet).opacity)>0&&Number(getComputedStyle(kbdSheet).opacity)<1""")
        page.evaluate('kbdSheet.getAnimations()[0].finish()')
        settled()
        assert page.evaluate('kbdSheet.offsetHeight===0')
        cdp = context.new_cdp_session(page)

        def touch(kind, *xs):
            cdp.send('Input.dispatchTouchEvent', dict(type='touch' + kind, touchPoints=[
                dict(x=x, y=420, id=i+1) for i, x in enumerate(xs)]))
            page.wait_for_timeout(110)

        touch('Start', 195)
        touch('Move', 170)
        assert page.evaluate('seamScenery.hidden')
        touch('End')
        page.wait_for_selector('#stage[data-scenery]')
        touch('Start', 155, 235)
        touch('Move', 120, 270)
        assert page.evaluate("stage.hasAttribute('data-magnified')&&seamScenery.hidden")
        touch('Move', 170, 220)
        touch('End')
        page.wait_for_selector('#stage[data-scenery]')
        for choice in page.evaluate('[...ambience.children].map(n=>n.dataset.value)') + ['stars']:
            page.evaluate("v=>ambience.querySelector('[data-value='+v+']').click()", choice)
            page.wait_for_timeout(140)
            assert not errors, (choice, errors)
            assert page.evaluate('seamScenery.hidden') == (choice == 'clean')
        page.set_viewport_size(dict(width=576, height=400))
        settled()
        assert page.evaluate('seamScenery.hidden')
        page.set_viewport_size(dict(width=260, height=210))
        settled()
        menu()
        tap('#extras')
        settled()
        assert page.evaluate("""()=>sheetStack.offsetHeight<=198&&sheetStack.offsetWidth===260&&
            overlaySheet.querySelector('.sh-body').scrollHeight>overlaySheet.querySelector('.sh-body').clientHeight""")
        page.keyboard.press('Escape')
        settled()
        page.set_viewport_size(dict(width=844, height=390))
        settled()
        menu()
        tap('#floatKeys')
        settled()
        page.keyboard.press('Escape')
        point = page.evaluate("""()=>{
          const a=kbdSheet.getAnimations()[0];
          a.pause();a.currentTime=48;
          const r=kbdSheet.getBoundingClientRect();
          if(!kbdSheet.inert||Number(getComputedStyle(kbdSheet).opacity)<.8)throw Error('fold timing');
          return [r.x+r.width*.8,r.y+r.height/2];
        }""")
        counts = '()=>[padHits,commands.filter(m=>m.type==="tap").length]'
        before = page.evaluate(counts)
        page.touchscreen.tap(*point)
        page.evaluate('kbdSheet.getAnimations()[0].play()')
        settled()
        assert page.evaluate(counts) == before, (before, page.evaluate(counts))
        assert page.evaluate('kbdSheet.offsetHeight===0&&!kbdSheet.hasAttribute("data-folding")')
        page.touchscreen.tap(*point)
        settled()
        assert page.evaluate(counts) == [n+1 for n in before], (before, page.evaluate(counts))
        print('keyboard taps during/after fold 0/1', flush=True)
        for back in (False, True):
            menu()
            tap('#extras')
            settled()
            tap('#overlaySheet [data-open=appearanceSheet]')
            if back:
                settled()
                tap('#appearanceSheet [data-back]')
            page.evaluate("""()=>{
              const shade=document.querySelector('.sheet-backdrop');
              window.exitFrames=[];
              function sample(){
                const c=appearanceSheet.getBoundingClientRect(),p=overlaySheet.getBoundingClientRect();
                exitFrames.push([c.x,p.x,c.y,c.width,p.width,work.inert]);
              }
              shade.addEventListener('click',()=>{
                sample();
                requestAnimationFrame(function frame(){
                  if(shade.hidden)return;
                  sample();requestAnimationFrame(frame);
                });
              },{capture:true,once:true});
            }""")
            page.wait_for_timeout(55)
            page.touchscreen.tap(422, 24)
            settled()
            frames = page.evaluate('exitFrames')
            x, parent, top = frames[0][:3]
            assert len(frames) >= 3 and 20 < x < 824 and frames[-1][2] > top+200, frames
            assert all(abs(cx-x)<1 and abs(px-parent)<1 and cw and pw and locked
                       for cx, px, _, cw, pw, locked in frames), frames
            assert page.evaluate("""()=>!work.inert&&overlaySheet.hidden&&appearanceSheet.hidden&&
                document.querySelector('.sheet-backdrop').hidden&&
                !sheetStack.getAnimations({subtree:true}).length""")
            print('drawer exit', 'back' if back else 'push', len(frames), 'frames', x, flush=True)
        menu()
        shot('09-fs-margin-ambience-landscape')
        tap('#extras')
        settled()
        page.evaluate("document.querySelector('#screen').requestFullscreen()")
        page.wait_for_selector('#screen:fullscreen')
        settled()
        assert page.evaluate("""()=>work.inert&&getComputedStyle(island).opacity==='0'&&
            sheetStack.offsetWidth===innerWidth&&stage.offsetHeight===innerHeight&&seamScenery.hidden""")
        # All nine pages use the same frame, including the keyboard-only entry points.
        page.emulate_media(reduced_motion='reduce')
        page.evaluate("""()=>{
          const root=document.querySelector('#screen');
          for(const side of ['top','bottom','start','end'])root.style.setProperty('--safe-'+side,'32px');
          window.BarcodeDetector=undefined;
          const shell=sheetStack.getBoundingClientRect();
          if(shell.top<32||shell.bottom!==innerHeight)throw Error('unsafe shell');
          for(const page of sheetStack.querySelectorAll('.overlay-sheet')){
            if(page!==overlaySheet){
              const trigger=page===filmstripTray?pick:document.querySelector('[data-open="'+page.id+'"]');
              trigger.click();
            }
            const r=page.getBoundingClientRect(),s=getComputedStyle(page);
            if(!page.classList.contains('is-shown')||r.y!==shell.y||r.width!==innerWidth||
              r.bottom!==shell.bottom||Math.min(...[s.paddingLeft,s.paddingRight,s.paddingBottom].map(parseFloat))<32)
              throw Error('drawer mismatch '+page.id);
            if(page!==overlaySheet)document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}));
          }
          for(const side of ['top','bottom','start','end'])root.style.removeProperty('--safe-'+side);
        }""")
        settled()
        page.emulate_media(reduced_motion='no-preference')
        page.evaluate("document.exitFullscreen()")
        page.keyboard.press('Escape')
        settled()
        menu()
        tap('#exitFull')
        page.wait_for_selector('#screen:not(.immersive,:fullscreen)')
        settled()
        page.set_viewport_size(dict(width=390, height=844))
        settled()
        tap('#more')
        settled()
        tap('#overlaySheet [data-open=connectionSheet]')
        settled()
        assert page.evaluate("""()=>!document.querySelector('#screen').matches('.immersive,:fullscreen')&&
            connectionSheet.getBoundingClientRect().top>=stage.getBoundingClientRect().bottom&&
            parseFloat(getComputedStyle(connectionSheet).borderTopLeftRadius)>=64&&
            getComputedStyle(routeMode.firstElementChild,'::before').width==='14px'""")
        shot('10-nonfs-settings-route-regression')
        page.evaluate("document.querySelector('.sheet-backdrop').click()")
        settled()
        tap('#fullscreenEnter')
        page.wait_for_selector('#stage[data-scenery]')
        page.evaluate("""()=>{
          Object.defineProperty(document,'hidden',{value:true,configurable:true});
          document.dispatchEvent(new Event('visibilitychange'));
        }""")
        paused = page.evaluate('framesDrawn')
        settled()
        assert page.evaluate('seamScenery.hidden') and page.evaluate('framesDrawn') == paused
        page.evaluate("delete document.hidden;document.dispatchEvent(new Event('visibilitychange'))")
        page.wait_for_selector('#stage[data-scenery]')
    finally:
        context.close()


if __name__ == '__main__':
    folder = Path(sys.argv[1]) if len(sys.argv) > 1 else None
    if folder:
        folder.mkdir(exist_ok=True, parents=True)
    with browser_session(CHROME) as chrome:
        check(chrome, folder)
