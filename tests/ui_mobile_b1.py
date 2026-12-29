"""Chrome DPR 2 regression against the synthetic control and media channels."""
from ui_remote_v011 import CATALOG, CHROME, browser_session, setup, shot
from ui_remote_mobile_phase4 import SESSION


def exercise(browser, left):
    SESSION['capabilities'].update(fineWheel=True, cumulativeWheel=True)
    from ui_remote_mobile_phase4 import WINDOW_ART
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference',
                                  window_art=WINDOW_ART.replace("kind === 'jpeg'", "kind !== 'repeat'"))
    page.set_default_timeout(13000)
    try:
        page.evaluate("deliver", dict(CATALOG, continuity='v1', authority='scene-v1'))
        page.locator('#choices [data-target=editor]').tap()
        page.wait_for_function('()=>!!window.hello')
        page.evaluate("""async () => {
          window.base={windowId:'editor',epoch:1,protection:1,generation:1,media_epoch:1,sceneRev:1};
          window.statusAt=(seq,id)=>deliver({...base,type:'targetStatus',hostInstanceId:'fixture',
             statusSeq:seq,targetState:'ready',inputReady:!!id,presentedFrameId:id});
          statusAt(1);
          await feed(await records({id:41,epoch:1,shape:[1200,800]}));
        }""")
        page.wait_for_function("()=>commands.some(x=>x.type==='painted'&&x.ack===41)")
        page.evaluate("""async late=>{
          await feed(await records({id:42,epoch:1,kind:'png',shape:[1200,800],color:'#16171a',rev:hello.viewport.revision}));
          if (late) statusAt(2); else statusAt(2,42);
        }""",left)
        page.wait_for_function("()=>commands.some(x=>x.type==='presented')")
        if left:
            page.wait_for_timeout(4050)  # later than both old draw and reply deadlines
            assert page.evaluate('''() => {
                const claims=commands.filter(m=>m.type==='presented');
                return claims.length>=2 && claims.every(m=>m.claim_id===claims[0].claim_id);
            }''')
        page.evaluate("""()=>{
          window.grantResize=m=>deliver({...base,type:'acquired',state:'CONTROLLING',leaseId:'test',claim_id:m.claim_id,
              inputAck:'lease-v1',inputReady:true,presentedFrameId:m.frameId,baseFrame:41,resizeWidth:1200,resizeHeight:800,
              maxWidth:1920,maxHeight:1040});
          grantResize(commands.find(x=>x.type==='presented'));
          window.resizeCommands=()=>commands.filter(x=>x.type==='resize_window');
        }""")
        page.wait_for_function("()=>!keyboard.disabled && !resizeArc.hidden && !resizeArcLeft.hidden")
        page.wait_for_timeout(550)
        if not left:
            shot(page,'01-dual.png')
            page.evaluate('media.onclose({code:1006})')
            page.wait_for_function('()=>opens===2')
            assert page.evaluate('keyboard.disabled && !videoCanvas.hidden && pixel()[3]===255')
            assert page.evaluate("commands.some(m=>m.type==='releaseTargetInput')")
            shot(page,'02-static.png')
            page.evaluate("async()=>feed(await records({id:43,epoch:1,shape:[1200,800]}))")
            page.wait_for_function("()=>commands.some(m=>m.type==='presented'&&m.frameId===43)")
            page.evaluate("grantResize(commands.find(m=>m.type==='presented'&&m.frameId===43))")
            page.wait_for_selector('#keyboard:enabled')
        if left:
            cdp=context.new_cdp_session(page)
            def touch(kind,*points):
                cdp.send('Input.dispatchTouchEvent',dict(type='touch'+kind,touchPoints=[
                    dict(x=x,y=y,id=i) for i,(x,y) in enumerate(points)]))
            # Chrome can retarget touches below #pick to the nearby button.
            assert page.locator('#pick').bounding_box()['y'] < 839
            assert page.evaluate('pick.getBoundingClientRect().bottom < 839')
            start=page.evaluate('commands.length')
            touch('Start',(154,839))
            for y in [828,817,805]:
                touch('Move',(154,y))
            touch('End')
            page.wait_for_timeout(160)
            movement=page.evaluate("i=>commands.slice(i).map(m=>m.type)",start)
            start=page.evaluate('commands.length')
            touch('Start',(154,839))
            touch('End')
            page.wait_for_timeout(250)
            tap=page.evaluate("i=>commands.slice(i).map(m=>m.type)",start)
            assert 'move' in movement and 'windows' not in movement and tap.count('tap')==1 and 'windows' not in tap,(movement,tap)
            probe=page.evaluate("""() => {
              const top=bar.getBoundingClientRect().top, bottom=work.getBoundingClientRect().bottom;
              return [[3,top+6],[387,top+6],[4,bottom-10],[386,bottom-10]];
            }""")
            for x,y in probe:
                before=page.evaluate("commands.filter(m=>m.type==='tap').length")
                touch('Start',(x,y))
                touch('End')
                page.wait_for_timeout(150)
                assert page.evaluate("commands.filter(m=>m.type==='tap').length")==before+1,(x,y,page.evaluate("([x,y])=>document.elementFromPoint(x,y).id",[x,y]))
            touch('Start',(110,510),(210,510))
            touch('End')
            page.wait_for_function("()=>commands.some(m=>m.type==='tap'&&m.value==='right')")
            touch('Start',(190,510))
            page.wait_for_timeout(350)
            touch('Move',(212,515))
            page.wait_for_function("()=>commands.some(m=>m.type==='mouse_down')")
            touch('End')
            page.wait_for_function("()=>commands.some(m=>m.type==='mouse_up')")
            for direction in (1,-1):
                before=page.evaluate("commands.length")
                x=34 if direction==1 else 355
                touch('Start',(x,640))
                for y in (650,682,710,755,811,841) if direction==1 else (612,553,406,340,302):
                    touch('Move',(x,y))
                page.wait_for_timeout(380)
                touch('End')
                page.wait_for_timeout(80)
                packets=page.evaluate("start=>commands.slice(start).filter(m=>m.type==='wheel'||m.type==='move')",before)
                assert len(packets)>2 and all(m['type']=='wheel' and m['wheelDelta']*direction>0 and m['signedTotal']*direction>0 for m in packets),packets
        def menu():
            page.locator('#split').tap()
            page.wait_for_selector('#resizeArc')
        menu()
        arc=page.locator('#resizeArcLeft' if left else '#resizeArc').bounding_box()
        sign=-1 if left else 1
        x,y=arc['x']+19,arc['y']+19
        def drag(goal):
            if not page.is_visible("#resizeArc"):menu()
            page.mouse.move(x,y)
            page.mouse.down()
            page.mouse.move(goal,y,steps=6)
        span=page.locator('#stage').bounding_box()['width']
        drag(x-sign*span/4)
        page.mouse.up()
        page.wait_for_function('()=>resizeCommands().length===1')
        assert abs(page.evaluate('resizeCommands()[0].width')-900)<=1
        assert page.evaluate('resizeCommands()[0].frameId===41')
        page.evaluate("""()=>deliver({...base,type:'ack',seq:resizeCommands()[0].seq,leaseId:'test',
            resizeWidth:900,resizeHeight:800})""")
        drag(3 if left else 387)
        page.wait_for_function("()=>Number(resizePreview.dataset.width)>1200")
        shot(page,'03-left.png' if left else '04-right.png')
        page.mouse.up()
        assert page.evaluate('resizeCommands().length===2&&resizeCommands()[1].width>1200')
        drag(3 if left else 387)
        page.evaluate("window.dispatchEvent(new Event('blur'))")
        page.mouse.up()
        assert page.evaluate('resizeCommands().length===2')
        if left:
            # A subsequent real hit must still reach the picker.
            before=page.evaluate("commands.length")
            page.locator('#pick').tap()
            page.wait_for_function("i=>commands.slice(i).some(m=>m.type==='windows')",arg=before)
        assert not errors,errors
    except Exception:
        print('errors',errors, page.evaluate("commands.slice(-6)"))
        raise
    finally:
        context.close()


if __name__=='__main__':
    with browser_session(CHROME) as browser:
        for left in (False,True):
            exercise(browser,left)
