"""DPR 2 Chrome with real paints, gestures and independently scheduled desktop replies."""
from ui_remote_v011 import CATALOG, CHROME, browser_session, setup


def exercise(browser, case):
    ctx, p, errors = setup(browser, 'dark')
    p.set_default_timeout(4000)
    try:
        p.evaluate('deliver', dict(CATALOG, continuity='v1', authority='scene-v1'))
        p.locator('#choices [data-target=editor]').tap()
        p.wait_for_function('()=>!!window.hello')
        p.evaluate("""async sceneRev=>{
          if(devicePixelRatio!==2)throw Error('DPR');
          window.base={windowId:'editor',media_epoch:1,epoch:1,generation:1,protection:1,sceneRev};
          window.draw=id=>records({id,epoch:1,shape:[360,300]}).then(feed);
          window.statusAt=(seq,id,extra={})=>deliver({...base,type:'targetStatus',hostInstanceId:'proof',
            statusSeq:seq,targetState:'ready',inputReady:!!id,presentedFrameId:id,...extra});
          window.claims=()=>commands.filter(m=>['acquire','presented'].includes(m.type));
          window.grant=m=>deliver({...base,type:'acquired',state:'CONTROLLING',leaseId:'lease'+m.claim_id,
            cursor:{...base,protocol:'cursor-v1',leaseId:'lease'+m.claim_id,seq:0,x:.25,y:.7},
            claim_id:m.claim_id,inputAck:'lease-v1',inputReady:true,presentedFrameId:m.frameId,baseFrame:m.frameId});
          window.taps=()=>commands.filter(m=>m.type==='tap');
          window.notices=[];
          new MutationObserver(()=>notices.push(dynamicPill.textContent)).observe(dynamicPill,{subtree:true,childList:true,characterData:true});
          statusAt(1);await draw(41);
        }""",5 if case=='restart' else 1)
        p.wait_for_function("()=>claims().length===1")
        if case == 'restart':
            p.evaluate("grant(claims()[0]);statusAt(9,41)")
            p.wait_for_function("()=>!keyboard.disabled")
            p.evaluate("statusAt(1,41,{hostInstanceId:'restarted',sceneRev:0,viewOnly:true})")
            assert p.evaluate("!keyboard.disabled"), "foreign host replaced the live connection"
            return
        if case == 'gesture':
            p.evaluate('grant(claims()[0])')
            p.wait_for_function("()=>!keyboard.disabled")
            pad=p.locator('#trackpad').bounding_box()
            x,y=pad['x']+pad['width']/2,pad['y']+pad['height']/2
            touch=ctx.new_cdp_session(p)
            def finger(kind,*points):
                touch.send('Input.dispatchTouchEvent',dict(type='touch'+kind,touchPoints=[
                    dict(x=x,y=y,id=0) for x,y in points]))
            finger('Start',(x,y))
            p.wait_for_timeout(400)
            finger('Move',(x+32,y))
            p.wait_for_function("()=>commands.some(m=>m.type==='mouse_down')")
            p.evaluate("statusAt(2,undefined,{state:'VIEWING',inputPaused:'stale_frame'})")
            finger('Move',(x+60,y))
            finger('End')
            p.evaluate("draw(42)")
            p.wait_for_function("()=>claims().at(-1).frameId===42")
        elif case == 'lost':
            p.evaluate('draw(42)')
            p.wait_for_function("()=>claims().at(-1).claim_id===2",timeout=6000)
            assert p.evaluate("claims().filter(c=>c.claim_id===1).length===2")
            assert p.evaluate("commands.filter(c=>c.type==='releaseTargetInput'&&c.claim_id===1).length===1")
        elif case == 'scene':
            p.wait_for_timeout(1150)
            assert p.evaluate('claims().length>=2 && claims().every(m=>m.claim_id===1)')
            p.evaluate('async()=>{await draw(42);base.sceneRev=2;window.changedAt=performance.now();statusAt(2,42)}')
            p.wait_for_function("()=>claims().at(-1).claim_id===2",timeout=500)
            elapsed=p.evaluate("performance.now()-changedAt")
            assert elapsed<500,elapsed
            print(f'first scene replacement {elapsed:.1f}ms')
            assert p.evaluate("commands.filter(m=>m.type==='releaseTargetInput'&&m.claim_id===1).length===1")
        else:
            if case in ('intent','refresh'):
                p.evaluate("reason=>{grant(claims()[0]);statusAt(2,null,{inputPaused:reason})}",
                           'focus_lost' if case=='intent' else 'input_unavailable')
                p.wait_for_timeout(550)
                p.locator('#trackpad').tap()
                p.wait_for_function("key=>claims().at(-1)[key]===true",arg='activate' if case=='intent' else 'refresh')
            p.evaluate("""mode=>{
              window.current=claims().at(-1);
              deliver({...base,type:['rejected','scoped'].includes(mode)?'rejected':'focus',
                ...(mode==='scoped'?{}:{claim_id:current.claim_id}),
                error:mode==='busy'?'foreground_busy':'stale_frame'});
            }""",case)
            p.wait_for_timeout(240)
            assert not p.evaluate("notices.some(s=>s.includes('操控暂不可用'))"), case
            assert p.evaluate("!commands.some(m=>m.type==='releaseTargetInput'&&m.claim_id===current.claim_id) && !taps().length")
            if case=='switch':
                p.locator('#pick').tap()
                p.locator('#filmstripTray .window-find').tap()
                p.locator('#windowSearch').fill('项目文档')
                p.locator('#choices [data-target="browser"]').tap()
                request = p.wait_for_function("()=>commands.find(m=>m.type==='selectTarget')").json_value()
                p.evaluate('deliver',dict(request,type='targetSelected',epoch=12))
                p.evaluate("grant(current)")
                p.wait_for_timeout(1100)
                assert p.evaluate("keyboard.disabled && !commands.some(m=>m.type==='recoverCapture'&&m.windowId==='editor')")
                return
            if case in ('protected', 'local_input', 'elevated', 'viewOnly', 'destroyed'):
                p.evaluate("""mode=>{
                  const hard=mode==='protected'||mode==='elevated';
                  statusAt(3,null,hard?{targetState:'protected',mediaProtected:mode==='protected',
                    protection:mode==='protected'?'locked':'elevated_window'}:
                    mode==='viewOnly'?{viewOnly:true}:mode==='destroyed'?{targetState:mode}:{inputPaused:mode});
                  grant(current);
                }""",case)
                p.wait_for_timeout(1100)
                assert p.evaluate("keyboard.disabled && !commands.some(m=>m.type==='recoverCapture') && claims().length===1"),case
                return
            p.evaluate('statusAt(3,41)')
            if case=='static':
                p.wait_for_function("()=>commands.some(m=>m.type==='recoverCapture'&&m.reopen)")
                assert p.evaluate("commands.filter(m=>m.type==='recoverCapture').map(m=>m.reopen)") == [False,True]
            assert p.evaluate('claims().at(-1)===current && keyboard.disabled')
            p.evaluate("draw(42)")
            p.wait_for_function("()=>claims().at(-1).frameId===42")
        p.evaluate('grant(claims()[0])')
        assert p.evaluate("keyboard.disabled && claims().at(-1).automatic && !claims().at(-1).activate")
        p.evaluate('grant(claims().at(-1))')
        p.wait_for_function("()=>!keyboard.disabled")
        p.wait_for_timeout(550)
        p.locator('#trackpad').tap()
        p.wait_for_function("()=>taps().length")
        p.wait_for_timeout(150)
        assert p.evaluate("taps().length===1 && taps()[0].leaseId==='lease'+claims().at(-1).claim_id")
        assert not p.evaluate("notices.some(s=>s.includes('操控暂不可用'))")
        assert p.evaluate("""()=>!commands.some(m=>['key','text','wheel','mouse_down','move'].includes(m.type)
          &&m.leaseId===taps()[0].leaseId)""")
    finally:
        ctx.close()
        assert not errors, errors


if __name__=='__main__':
    with browser_session(CHROME) as browser:
        for case in ('restart','focus','intent','refresh','rejected','scoped','static','scene','busy',
                     'local_input','protected','elevated','viewOnly','destroyed','switch','gesture','lost'):
            exercise(browser,case)
            print('scene recovery passed',case,flush=True)
