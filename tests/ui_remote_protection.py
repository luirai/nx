"""Synthetic control carrier, real decoder, capture and Chrome layout."""
from pathlib import Path
import sys

from ui_remote_proof import session
from ui_remote_v011 import browser_session, setup, CATALOG, CHROME


def switch(browser, modern):
    ctx, p, errors = session(browser)
    try:
        p.evaluate("""async modern=>{
          window.block={...base,type:'targetStatus',hostInstanceId:'proof',sessionRev:3,statusSeq:3,
            targetState:'protected',inputReady:false,...(modern?{protectionScope:'target',
            blockReason:'elevated_window'}:{protection:'elevated_window'})};
          await draw(1);statusAt(2,1);
        }""", modern)
        p.wait_for_function("()=>claims().length")
        p.evaluate("grant(claims()[0]);deliver(block)")
        assert p.evaluate("media.readyState===3&&keyboard.disabled&&videoCanvas.hidden")
        assert p.locator("#dynamicPill").text_content() == "管理员窗口暂不可控 · 换个窗口"
        p.locator("#pick").tap()
        p.locator("#filmstripTray .window-find").tap()
        p.locator("#windowSearch").fill("项目文档")
        p.locator("#choices [data-target=browser]").tap()
        p.wait_for_function("()=>hello.windowId==='browser'&&hello.media_epoch===2")
        p.evaluate("""async()=>{
          window.stale=()=>{
            for(const type of ['pong','targetStatus'])for(const statusSeq of [2,3,4,99])
              deliver({...block,type,statusSeq});
          };
          stale();base.windowId='browser';base.media_epoch=2;
          await draw(2);statusAt(4,2);
        }""")
        p.wait_for_function("()=>claims().length===2")
        p.evaluate("grant(claims()[1]);stale()")
        assert p.evaluate("!keyboard.disabled&&opens===2&&media.readyState===1")
        p.evaluate("""()=>{
          for(const extra of [{hostInstanceId:'old'},{sessionRev:2}])
            deliver({...block,...extra,mediaProtected:true,statusSeq:90});
        }""")
        assert p.evaluate("!keyboard.disabled")
        p.evaluate("deliver({...block,statusSeq:5,mediaProtected:true})")
        assert p.evaluate("keyboard.disabled&&media.readyState===3&&dynamicPill.textContent==='电脑已锁定'")
        p.evaluate("control.click()")
        assert p.evaluate("commands.some(m=>m.type==='leave'&&m.windowId==='browser'&&m.media_epoch===2&&m.sessionRev===3)")
        assert not errors, errors
    finally:
        ctx.close()


def reentry(browser):
    ctx, p, errors = session(browser)
    try:
        p.evaluate("""async()=>{
          window.inputs=()=>commands.filter(m=>['tap','mouse_down','move','key','wheel','hold'].includes(m.type));
          window.picture=id=>records({id,epoch:1,shape:[360,300],overlay:true}).then(feed);
          await picture(1);statusAt(2,1);
        }""")
        p.wait_for_function("()=>claims().length===1")
        p.evaluate("grant(claims()[0]);statusAt(3,null,{targetState:'focus_lost'})")
        pad = p.locator("#trackpad")
        pad.tap()
        p.wait_for_function("()=>claims().length===2")
        p.evaluate("""()=>{
          deliver({...base,type:'focus',claim_id:claims()[1].claim_id,error:'foreground_locked'});
          statusAt(4,null,{targetState:'focus_lost'});
        }""")
        assert p.evaluate("keyboard.disabled&&!inputs().length&&pointer.hasAttribute('hidden')")
        p.evaluate("control.click()")
        p.locator("#choices [data-target=editor]").tap()
        p.wait_for_function("()=>hello.media_epoch===2")
        p.evaluate("async()=>{base.media_epoch=2;await picture(2);statusAt(5,2)}")
        p.wait_for_function("()=>claims().length===3")
        p.evaluate("statusAt(6,null,{targetState:'focus_lost',claim_id:claims()[2].claim_id})")
        pad.tap()
        p.wait_for_function("()=>claims().length===4")
        p.evaluate("""()=>{
          window.fresh={...base,type:'acquired',state:'CONTROLLING',leaseId:'new',inputAck:'lease-v1',
            claim_id:claims()[3].claim_id,inputReady:true,
            cursor:{...base,leaseId:'new',protocol:'cursor-v1',seq:0,x:.2,y:.6}};
          deliver(fresh);
        }""")
        assert p.evaluate("keyboard.disabled&&!inputs().length&&pointer.hasAttribute('hidden')")
        p.evaluate("picture(3)")
        p.wait_for_function("()=>!keyboard.disabled&&!pointer.hasAttribute('hidden')")
        p.evaluate("""()=>{
          deliver({...fresh,cursor:{...fresh.cursor,x:.8}});
          for(const extra of [{leaseId:'test'},{media_epoch:1},{generation:0},{epoch:0}]){
            deliver({...base,type:'ack',leaseId:'new',seq:1,cursor:{...fresh.cursor,seq:1,x:.8,...extra}});
          }
        }""")
        pad.tap()
        assert p.evaluate("inputs().length===1&&inputs()[0].leaseId==='new'&&inputs()[0].x===.2")
        box = pad.bounding_box()
        cdp = ctx.new_cdp_session(p)
        p.evaluate("""()=>{
          window.ids=[];
          trackpad.addEventListener('gotpointercapture',e=>ids.push(e.pointerId));
        }""")
        for kind, delta in [('Start', 0), ('Move', 3)]:
            cdp.send("Input.dispatchTouchEvent", dict(type="touch"+kind, touchPoints=[
                dict(id=i, x=box['x']+box['width']*.4+i*35+delta, y=box['y']+box['height']*.5)
                for i in range(2)]))
        p.wait_for_function("()=>ids.length===2")
        p.evaluate("statusAt(7,null,{targetState:'focus_lost'})")
        assert p.evaluate("ids.every(i=>!trackpad.hasPointerCapture(i))")
        cdp.send("Input.dispatchTouchEvent", dict(type="touchEnd", touchPoints=[]))
        p.wait_for_timeout(600)
        assert p.evaluate("inputs().length===1&&pointer.hasAttribute('hidden')")
        assert not errors, errors
    finally:
        ctx.close()


def geometry(browser, width, height, output):
    ctx, p, errors = setup(browser, 'light', width, height, reduced_motion='no-preference')
    try:
        p.evaluate("""()=>{
          window.notice=text=>island.dispatchEvent(new CustomEvent('pillannounce',
            {detail:{key:'test',kind:'connection',persistent:true,text}}));
          window.check=async text=>{
            notice(text);
            const raf=()=>new Promise(requestAnimationFrame);
            await raf();await raf();
            const anim=islandShape.getAnimations().find(a=>a.effect.getTiming().duration===360);
            if(!anim)throw Error('no morph');
            const animations=island.getAnimations({subtree:true});
            for(const a of animations)a.pause();
            const button=document.querySelector('.window-find'),b=button.getBoundingClientRect();
            const panel=button.closest('#windowHome,#filmstripTray'),r=panel.getBoundingClientRect();
            const radius=parseFloat(getComputedStyle(panel).borderTopRightRadius);
            const hits=[2,b.width/2,b.width-2].every(x=>
              document.elementFromPoint(b.left+x,b.top+b.height/2)?.closest('.window-find')===button);
            const gaps=[];
            for(const t of [0,248.4,360,160]){
              anim.currentTime=t;
              for(const node of [islandShape,dynamicPill]){
                const a=node.getBoundingClientRect();
                const dy=Math.max(0,radius-Math.max(0,a.top-r.top));
                const edge=r.right-radius+Math.sqrt(radius**2-dy**2);
                if(a.right>edge+.01)throw Error('outside arc');
                gaps.push(Math.max(b.left-a.right,a.top-b.bottom,b.top-a.bottom));
              }
            }
            for(const a of animations)a.currentTime=248.4;
            return {hits,min:Math.min(...gaps),width:islandShape.getBoundingClientRect().width,
              x:b.left,label:dynamicPill.getAttribute('aria-label')===text};
          };
        }""")
        for tray in [False, True]:
            if tray:
                p.evaluate("island.dispatchEvent(new CustomEvent('pillclear',{detail:{key:'test'}}))")
                p.wait_for_timeout(350)
                p.evaluate('deliver', dict(CATALOG, ratioV1=True, ratioRevision=0, ratioPrefs={}))
                p.locator("#choices [data-target=editor]").tap()
                p.wait_for_function("()=>!!window.hello")
                p.evaluate("async()=>feed(await records({id:1,shape:[360,300]}))")
                p.wait_for_function("()=>commands.some(m=>m.type==='acquire')")
                p.evaluate("""()=>{
                  const m=commands.find(m=>m.type==='acquire');
                  deliver({...m,type:'acquired',state:'CONTROLLING',leaseId:'fixture',inputAck:'lease-v1',
                    appKey:'app',geometryRev:3,ratioResizable:true,ratioSavable:true,visibleWidth:900,
                    visibleHeight:1400,logicalWidth:900,logicalHeight:1400});
                }""")
                p.wait_for_function("()=>!keyboard.disabled")
                p.evaluate("island.dispatchEvent(new Event('ratio-menu'))")
                p.wait_for_function("()=>island.dataset.ratio==='menu'")
                p.locator("#pick").tap()
                p.wait_for_timeout(600)
                assert p.evaluate("ratioTools.hidden&&!island.closest('#splitControl')")
            for large in [False, True]:
                p.evaluate("large=>dynamicPill.style.fontSize=large?'22px':'13px'", large)
                text = "管理员窗口暂不可控 · 换个窗口" + ("（请切换普通窗口）" if large else "")
                result = p.evaluate("check", text)
                print(width, height, 'tray' if tray else 'home', large, result, flush=True)
                assert result['hits'] and result['label'] and result['min'] >= 8 and result['width'] >= 96
                if output and width == 390:
                    p.screenshot(path=output / f"390-{'tray' if tray else 'home'}-{'large' if large else 'normal'}.png")
            p.evaluate("dynamicPill.style.fontSize=''")
            p.locator(".window-find").tap()
            p.wait_for_function("()=>island.classList.contains('is-search')")
            p.locator("#searchClose").tap()
            p.wait_for_function("()=>!island.classList.contains('is-search')")
            p.wait_for_timeout(250)
            assert p.evaluate("""()=>{
              const a=islandShape.getBoundingClientRect(),b=document.querySelector('.window-find').getBoundingClientRect();
              return Math.max(b.left-a.right,a.top-b.bottom,b.top-a.bottom)>=8;
            }""")
        assert not errors, errors
    finally:
        ctx.close()


if __name__ == '__main__':
    output = Path(sys.argv[1]) if len(sys.argv) > 1 else None
    with browser_session(CHROME) as browser:
        for modern in [False, True]:
            switch(browser, modern)
            print('switch passed', modern)
        reentry(browser)
        print('reentry passed')
        for size in [(390, 844), (320, 700), (360, 800), (430, 900), (844, 390)]:
            geometry(browser, *size, output)
