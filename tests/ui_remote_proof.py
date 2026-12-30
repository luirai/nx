"""Chrome protocol replay, synthetic carriers, live RAF and production decoder."""
import sys
from ui_remote_item211 import CATALOG, browser_session, setup


def session(browser):
    ctx, page, errors = setup(browser, "light")
    page.evaluate("deliver", dict(CATALOG, continuity="v1"))
    page.locator("#choices [data-target=editor]").tap()
    page.wait_for_function("()=>!!window.hello")
    page.evaluate("""() => {
      window.base={windowId:'editor',media_epoch:1,epoch:1,generation:1,protection:1};
      window.statusAt=(seq,id,extra={})=>deliver({...base,type:'targetStatus',hostInstanceId:'proof',
        statusSeq:seq,targetState:'ready',inputReady:!!id,presentedFrameId:id,...extra});
      window.draw=id=>records({id,epoch:1,shape:[360,300]}).then(feed);
      window.claims=()=>commands.filter(m=>m.type==='acquire');
      window.grant=m=>deliver({...base,type:'acquired',state:'CONTROLLING',leaseId:'test',
        claim_id:m.claim_id,inputAck:'lease-v1',inputReady:true,
        cursor:{...base,protocol:'cursor-v1',leaseId:'test',seq:0,x:.25,y:.7}});
      statusAt(1);
    }""")
    return ctx, page, errors


def motion(browser, rtt):
    ctx, page, errors = session(browser)
    try:
        result = page.evaluate("""async delay=>{
          const start=performance.now(),sleep=n=>new Promise(r=>setTimeout(r,n));
          let issued;
          for(let i=1;performance.now()-start<delay*2+1800;i++){
            await draw(i);
            if(i>1)setTimeout(()=>statusAt(i,i-1),delay);
            if(!issued&&claims().length){
              issued=performance.now()-start;
              setTimeout(()=>grant(claims()[0]),delay);
            }
            await sleep(70);
            if(!document.querySelector('#keyboard').disabled)break;
          }
          return [claims().length,issued,!document.querySelector('#keyboard').disabled];
        }""", rtt)
        print("motion", rtt, result)
        assert result[0] == 1 and result[2] and not errors, (result, errors)
    finally:
        ctx.close()


def claim_receipts(browser, scenario):
    ctx, page, errors = session(browser)
    try:
        page.set_default_timeout(5000)
        page.evaluate("draw(1)")
        page.evaluate("statusAt(2,1)")
        page.wait_for_function("()=>claims().length===1")
        keyboard = page.locator("#keyboard")
        pill = page.locator("#dynamicPill")
        if scenario == "late-rejection":
            page.evaluate("""()=>{
              window.denial={...base,type:'rejected',claim_id:claims()[0].claim_id,
                state:'VIEWING',error:'media_paused',masked:false};
              deliver(denial);
            }""")
            page.wait_for_function("()=>dynamicPill.textContent.includes('点此重试')")
            pill.tap()
            page.wait_for_function("()=>claims().length===2")
            assert page.evaluate("claims()[1].refresh && claims()[1].claim_id>claims()[0].claim_id")
            page.evaluate("draw(2)")
            page.wait_for_function("()=>commands.some(m=>m.type==='painted'&&m.ack===2)")
            page.evaluate("grant(claims()[1])")
            page.wait_for_function("()=>!keyboard.disabled")
            page.evaluate("""()=>{
              deliver(denial);
              statusAt(3,2,{type:'pong',state:'CONTROLLING',claim_id:claims()[1].claim_id});
            }""")
            page.wait_for_timeout(1800)
            assert keyboard.is_enabled(), "duplicate claim 1 rejection revoked claim 2"
            page.evaluate("""()=>{
              deliver({...denial,claim_id:undefined});
              for(const type of ['rejected','focus','acquired','error']){
                deliver({...denial,type,mediaProtected:true,statusSeq:90,targetState:'protected'});
              }
            }""")
            assert keyboard.is_enabled()
            page.locator("#trackpad").tap()
            page.wait_for_function("()=>commands.some(m=>m.type==='tap')")
            page.evaluate("""()=>{
              const tap=commands.find(m=>m.type==='tap');
              if(tap.leaseId!=='test')throw Error('wrong lease');
              deliver({...base,type:'ack',leaseId:tap.leaseId,seq:tap.seq});
            }""")
            assert keyboard.is_enabled()
            page.evaluate("statusAt(4,undefined,{state:'VIEWING',inputPaused:'local_input'})")
            assert keyboard.is_disabled()
        elif scenario == "ordinary-local":
            assert not page.evaluate("claims()[0].activate||claims()[0].refresh")
            page.evaluate("""deliver({...base,type:'focus',claim_id:claims()[0].claim_id,
                state:'VIEWING',error:'local_input'})""")
            reason = page.evaluate("__nxRemoteDiag.snapshot().filter(e=>e.stage==='pause').at(-1)?.reason")
            assert reason == "local_input", reason
            assert keyboard.is_disabled()
        elif scenario == "elevation":
            for seq, pending in enumerate([False, True, None, "true"], 3):
                extra = {} if pending is None else dict(elevationPending=pending)
                page.evaluate("extra=>statusAt(extra.statusSeq,undefined,extra)",
                              dict(statusSeq=seq, protection="elevated_window",
                                   targetState="protected", elevationAvailable=True, **extra))
                message = pill.text_content()
                assert message == "管理员窗口受系统保护 · 换个窗口", message
                assert keyboard.is_disabled()
        else:
            # Same serial on a retired stream must be ignored before status or protection.
            page.evaluate("""()=>{
              for(const patch of [{media_epoch:2},{epoch:2},{generation:2},{windowId:'old'},
                                  {protection:2},{claim_id:99}]){
                deliver({...base,type:'rejected',state:'VIEWING',error:'media_paused',
                  claim_id:claims()[0].claim_id,mediaProtected:true,statusSeq:90,...patch});
              }
              grant(claims()[0]);
            }""")
            assert keyboard.is_enabled(), "wrong-scope reply retired pending claim"
            page.evaluate("statusAt(3,undefined,{targetState:'protected',protection:'locked'})")
            assert keyboard.is_disabled()
        assert not errors, errors
        print("receipt", scenario, "passed")
    finally:
        ctx.close()


def background_selection(browser):
    ctx, page, errors = session(browser)
    try:
        page.evaluate("async()=>{statusAt(2,null,{targetState:'focus_lost'});await draw(1)}")
        page.wait_for_function("()=>claims().length===1")
        assert page.evaluate("claims()[0].automatic===false")
        page.evaluate("deliver({...base,type:'focus',error:'activate_failed',claim_id:claims()[0].claim_id})")
        page.wait_for_function("()=>dynamicPill.textContent.includes('未能激活窗口')")
        page.locator('#dynamicPill').tap()
        page.wait_for_function("()=>claims().length===2 && claims()[1].activate")
        assert not errors, errors
    finally:
        ctx.close()


def recovery(browser, scenario):
    ctx, page, errors = session(browser)
    try:
        page.set_default_timeout(6500)
        page.evaluate("draw(1)")
        page.wait_for_function("()=>commands.some(m=>m.type==='painted'&&m.ack===1)")
        keyboard = page.locator("#keyboard")
        pill = page.locator("#dynamicPill")
        pad = page.locator("#trackpad")

        def wait_claim(n=1):
            page.wait_for_function("n=>claims().length===n", arg=n)

        def wait_reason(reason):
            page.wait_for_function("r=>__nxRemoteDiag.snapshot().some(e=>e.reason===r)", arg=reason)

        def release():
            page.wait_for_function("()=>commands.some(m=>m.type==='releaseTargetInput')")
            assert page.evaluate("commands.find(m=>m.type==='releaseTargetInput').claim_id===claims()[0].claim_id")
            assert keyboard.is_disabled()

        if scenario in ("late-ready","late-same-paint"):
            wait_reason("proof_wait")
            if scenario == "late-ready":
                page.evaluate("draw(2)")
                page.evaluate("statusAt(2,2)")
            else:
                page.evaluate("statusAt(2,1)")
            wait_claim()
            page.evaluate("grant(claims()[0])")
            assert keyboard.is_enabled()
        elif scenario in ("stale", "no-paint"):
            wait_reason("proof_wait")
            pad.tap()
            wait_claim()
            assert page.evaluate("claims()[0].refresh===true")
            if scenario == "no-paint":
                page.evaluate("grant(claims()[0])")
                wait_reason("paint_wait")
                release()
            else:
                page.evaluate("deliver({...base,type:'focus',claim_id:claims()[0].claim_id,error:'stale_frame'})")
                wait_reason("stale_frame")
                assert keyboard.is_disabled()
        elif scenario in ("no-activation-reply", "foreground-locked"):
            page.evaluate("statusAt(2,1)")
            wait_claim()
            page.evaluate("grant(claims()[0]);statusAt(3,undefined,{targetState:'focus_lost'})")
            pad.tap()
            wait_claim(2)
            assert page.evaluate("claims()[1].activate===true")
            if scenario == "foreground-locked":
                page.evaluate("deliver({...base,type:'focus',error:'foreground_locked',claim_id:claims()[1].claim_id})")
                page.wait_for_function("()=>dynamicPill.textContent.includes('未能激活窗口 · 点此重试')")
                page.locator('#dynamicPill').tap()
                wait_claim(3)
                assert page.evaluate("claims()[2].activate===true && !claims()[2].automatic")
            else:
                wait_reason("reply_wait")
                assert page.evaluate("commands.some(m=>m.type==='releaseTargetInput'&&m.claim_id===claims()[1].claim_id)")
            assert keyboard.is_disabled()
        else:
            page.evaluate("statusAt(2,1)")
            wait_claim()
            if scenario == "static-retry":
                page.evaluate("grant(claims()[0])")
                assert keyboard.is_enabled()
                keyboard.tap()
                page.locator("#systemText").fill("private-test-draft")
                page.wait_for_timeout(2200)
                assert page.locator("#commitText").is_enabled()
                assert page.locator("#systemText").input_value() == "private-test-draft"
                page.evaluate("statusAt(3,undefined,{inputPaused:'stale_frame'})")
                wait_reason("proof_wait")
                page.locator("#systemText").press("a")
                wait_claim(2)
                page.evaluate("draw(2)")
                page.evaluate("grant(claims()[1])")
                page.wait_for_function("()=>!keyboard.disabled")
                page.wait_for_timeout(1700)
                assert keyboard.is_enabled()
            else:
                if scenario == "bare":
                    page.evaluate("deliver({type:'rejected'})")
                    wait_reason("rejected")
                elif scenario == "correlated":
                    page.evaluate("deliver({...base,type:'rejected',claim_id:999,error:'protected'})")
                    assert not page.evaluate("commands.some(m=>m.type==='releaseTargetInput')")
                    page.evaluate("deliver({...base,type:'rejected',claim_id:claims()[0].claim_id,error:'disconnected'})")
                    wait_reason("send_failed")
                else:
                    wait_reason("reply_wait")
                release()
                page.evaluate("grant(claims()[0])")
                assert keyboard.is_disabled()
        assert not page.evaluate("commands.some(m=>['tap','text','key','mouse_down'].includes(m.type))")
        assert page.evaluate("""()=>{
          const events=__nxRemoteDiag.snapshot();
          return events.length>0&&events.length<=512&&Object.isFrozen(events)&&events.every(Object.isFrozen)
            &&!/(private-test-draft|leaseId|editor|csrf)/.test(JSON.stringify(events));
        }""")
        assert not errors, errors
        print("recovery", scenario, "passed")
    except Exception:
        print(page.evaluate("__nxRemoteDiag.snapshot().slice(-5)"), errors)
        raise
    finally:
        ctx.close()


def late_picture(browser):
    ctx, page, errors = setup(browser, 'light')
    try:
        page.locator('#choices [data-target=editor]').tap()
        page.wait_for_function('()=>!!window.hello')
        page.evaluate("""()=>{
          window.first=ctl;window.historyPills=[];
          new MutationObserver(()=>historyPills.push(dynamicPill.textContent)).observe(dynamicPill,
            {childList:true,subtree:true,characterData:true});
          media.onclose({code:4009,side:'frames'});
        }""")
        page.wait_for_function('()=>opens===2')
        assert page.evaluate("""()=>!hint.hidden&&!stage.textContent.trim()&&
          !document.querySelector('#stateCard,#controlBusy,#inputUpdate')&&
          !commands.some(m=>m.type==='acquire')""")
        page.wait_for_function("()=>dynamicPill.textContent.includes('画面未更新')",timeout=14000)
        assert page.evaluate('dynamicPill.tabIndex===0&&keyboard.disabled&&hello.windowId==="editor"&&opens===4')
        page.wait_for_timeout(500)
        page.evaluate('async()=>feed(await records({id:1}))')
        claim=page.wait_for_function("()=>commands.find(m=>m.type==='acquire')").json_value()
        assert claim['windowId']=='editor' and claim['media_epoch']==4
        assert page.evaluate("""()=>ctl===first&&hint.hidden&&keyboard.disabled&&
          !historyPills.some(t=>/重连电脑|连接已恢复|另一页面/.test(t))&&
          !commands.some(m=>['tap','key','text','leave'].includes(m.type))""")
        page.evaluate("""claim=>deliver({...claim,type:'acquired',state:'CONTROLLING',
          revision:1,leaseId:'fixture'})""",claim)
        page.wait_for_function("()=>dynamicPill.textContent.includes('直输停用')&&keyboard.disabled")
        page.evaluate("deliver({type:'pong',targetGone:hello.media_epoch})")
        page.wait_for_function("()=>document.querySelector('#screen.landing')&&videoCanvas.hidden")
        assert not errors, errors
        print('4009 frames only, 12s first paint, update pill, target gone and zero replay passed')
    finally:
        ctx.close()


if __name__ == "__main__":
    with browser_session(sys.argv[1]) as chrome:
        background_selection(chrome)
        late_picture(chrome)
        for case in ("late-rejection", "ordinary-local", "elevation", "pending-scope"):
            claim_receipts(chrome, case)
        for delay in [55, 50, 300, 800, 1600]:
            motion(chrome, delay)
        for case in ("static-retry", "late-ready", "late-same-paint", "bare", "late-grant", "correlated",
                     "stale", "no-paint", "no-activation-reply", "foreground-locked"):
            recovery(chrome, case)
