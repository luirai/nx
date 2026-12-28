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
        claim_id:m.claim_id,inputAck:'lease-v1',inputReady:true});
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
            pill.tap()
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
                page.wait_for_function("()=>dynamicPill.textContent.includes('请在电脑将目标切到前台')")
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


if __name__ == "__main__":
    with browser_session(sys.argv[1]) as chrome:
        for delay in [55, 50, 300, 800, 1600]:
            motion(chrome, delay)
        for case in ("static-retry", "late-ready", "late-same-paint", "bare", "late-grant", "correlated",
                     "stale", "no-paint", "no-activation-reply", "foreground-locked"):
            recovery(chrome, case)
