"""Headless Chrome against synthetic media, control and catalogue messages."""
from ui_remote_v011 import CHROME, browser_session, CATALOG, setup


def picker(browser):
    ctx,p,errors=setup(browser,'dark')
    try:
        rows=CATALOG['windows']
        copies=[dict(rows[0],id=f'doc{i}') for i in range(18)]
        png=p.evaluate("""()=>{
          const canvas=document.createElement('canvas');
          canvas.width=canvas.height=32;
          canvas.getContext('2d').fillRect(0,0,32,32);
          return canvas.toDataURL().split(',')[1];
        }""")
        for count in (3,4,5,4,3):
            items=[rows[0],*copies,*rows[1:count]]
            if count==5:
                items.append(dict(rows[1],app='extra',id='extra'))
            p.evaluate('deliver',dict(CATALOG,windows=items))
            p.wait_for_selector('.win-row[data-target=editor]')
            p.evaluate("""()=>{
              const list=document.querySelector('.win-index');
              list.scrollTop=110;
              window.snapshot=()=>[...document.querySelectorAll('.app-slide,.win-row,.full-app')];
              window.saved=snapshot();
              window.focusedSlide=document.querySelector('.app-slide[aria-pressed=true]');
              window.offsetTopSaved=list.scrollTop;
              window.trackStyle=document.querySelector('.app-track').style.transform;
            }""")
            for revision in range(2):
                title=f'renamed {count}/{revision}'
                items[0]=dict(items[0],title=title)
                if revision:
                    items[0]['iconPng']=png
                p.evaluate('deliver',dict(CATALOG,windows=items))
                assert p.evaluate("""([n,title])=>{
                  const nodes=snapshot();
                  return document.querySelectorAll('.app-slide').length===n &&
                    saved.length===nodes.length&&nodes.every((node,i)=>saved[i]===node)&&
                    focusedSlide.getAttribute('aria-pressed')==='true'&&
                    document.querySelector('.app-track').style.transform===trackStyle&&
                    offsetTopSaved>0&&document.querySelector('.win-index').scrollTop===offsetTopSaved&&
                    document.querySelector('.win-row[data-target=editor]').textContent===title&&
                    document.querySelector('.full-app[data-target=editor]').getAttribute('aria-label')===title;
                }""",[count,title]),(count,title,errors)
            p.wait_for_selector('.app-slide [data-source=editor].has-artwork canvas')
            p.wait_for_selector('.full-app [data-source=editor].has-artwork canvas',state='attached')
        p.locator('.app-slide:has([data-source=browser])').tap()
        p.wait_for_selector('.win-row[data-target=browser]')
        p.evaluate("window.second=document.querySelector('.app-slide[aria-pressed=true]')")
        items[-2]=dict(items[-2],title='second group')
        p.evaluate('deliver',dict(CATALOG,windows=items))
        p.wait_for_selector('.win-row[data-target=browser]:has-text("second group")')
        assert p.evaluate("second.isConnected&&second.getAttribute('aria-pressed')==='true'")
        p.locator('#windowHome .window-find').tap()
        p.fill('#windowSearch','second group')
        assert p.locator('.win-row').count()==1
        items[-2]=dict(items[-2],title='renamed')
        p.evaluate('deliver',dict(CATALOG,windows=items))
        p.wait_for_selector('.empty-windows')
        assert p.input_value('#windowSearch')=='second group'
        p.locator('#searchClose').tap()
        p.wait_for_function("()=>!document.querySelector('#windowHome').classList.contains('searching')")
        # Regression: metadata-less windows keep their slide when artwork arrives late.
        bare=dict(rows[0]); bare.pop('app',None); bare.pop('appKey',None)
        bare_items=[dict(bare,id=f'bare{i}') for i in range(18)] + [dict(rows[1],id='bare-browser'),dict(rows[2],id='bare-terminal')]
        p.evaluate('deliver',dict(CATALOG,windows=bare_items))
        p.locator('.app-slide[data-artwork-key=other]').tap()
        p.wait_for_selector('.win-row[data-target=bare0]')
        p.evaluate("""()=>{
          const list=document.querySelector('.win-index');
          list.scrollTop=110;
          window.bareSlides=[...document.querySelectorAll('.app-slide')];
          window.bareSlide=document.querySelector('.app-slide[aria-pressed=true]');
          window.bareTop=list.scrollTop;
          window.bareTrack=document.querySelector('.app-track').style.transform;
        }""")
        updated=[dict(w) for w in bare_items]; updated[0]['iconPng']=png
        p.evaluate('deliver',dict(CATALOG,windows=updated))
        p.wait_for_selector('.win-icon[data-source=bare0].has-artwork canvas')
        assert p.evaluate("""()=>{
          const slides=[...document.querySelectorAll('.app-slide')];
          return bareTop>=110&&bareSlide.isConnected&&bareSlides.length===slides.length&&
            slides.every((node,i)=>node===bareSlides[i])&&
            document.querySelector('.win-index').scrollTop>=bareTop&&
            document.querySelector('.app-track').style.transform===bareTrack&&
            document.querySelector('.win-icon[data-source=bare0]').classList.contains('has-artwork')
        }""")
        assert not errors,errors
    finally:
        ctx.close()


def gestures(browser):
    ctx,p,errors=setup(browser,'light')
    try:
        p.locator('#choices [data-target=editor]').tap()
        p.wait_for_function('()=>!!window.hello')
        p.evaluate("async()=>feed(await records({id:1,shape:[1920,1200],overlay:true}))")
        claim=p.wait_for_function("()=>commands.find(m=>m.type==='acquire')").json_value()
        p.evaluate("""claim=>deliver({...claim,type:'acquired',state:'CONTROLLING',
          revision:1,leaseId:'fixture',inputAck:'lease-v1',resizeWidth:1920,resizeHeight:1200})""",
                   claim)
        p.wait_for_selector('#keyboard:enabled')
        p.wait_for_timeout(500)
        p.evaluate("""()=>{window.events=[];for(const t of ['pointerdown','pointerup','pointercancel'])document.addEventListener(t,e=>events.push([t,e.target.id,e.clientX,e.clientY]),true)}""")
        def packets():
            return p.evaluate("commands.filter(m=>['move','tap','wheel','resize_window'].includes(m.type)).map(m=>m.type)")
        def tap(x,y):
            before=len(packets())
            p.touchscreen.tap(x,y)
            assert packets()[before:]==['tap'],(x,y,packets(),p.evaluate('events'))
        def edges():
            box=p.locator('#plane').bounding_box()
            for u,v in ((0,0),(1,0),(0,1),(1,1),(.5,0),(.5,1),(0,.5),(1,.5)):
                x=box['x']+7+(box['width']-14)*u
                y=box['y']+7+(box['height']-14)*v
                assert p.evaluate("([x,y])=>document.elementFromPoint(x,y)===pad",[x,y]),(x,y)
                tap(x,y)
        edges()
        # Exercise the old viewport exclusion strip with a full-bleed image.
        for dx,x in ((-19,7),(19,383)):
            style=p.add_style_tag(content=f'#stage{{translate:{dx}px 0!important}}')
            assert p.evaluate('x=>document.elementFromPoint(x,130)===pad',x)
            tap(x,130)
            style.evaluate('e=>e.remove()')
        p.evaluate("""()=>{
          let id=1;
          window.refresh=setInterval(async()=>feed(await records({id:++id,shape:[1920,1200],overlay:true})),350);
        }""")
        cdp=ctx.new_cdp_session(p)
        def touch(kind,x=0,y=0):
            cdp.send('Input.dispatchTouchEvent',dict(type='touch'+kind,touchPoints=[] if kind in ('End','Cancel') else [dict(x=x,y=y)]))
        for x in (35,355):
            tap(x,600)
            for kind in ('cancel','move','wheel'):
                before=len(packets())
                touch('Start',x,600)
                if kind=='cancel':
                    touch('Cancel')
                else:
                    for d in (15,35,70):
                        touch('Move',x if kind=='wheel' else x+(d if x<100 else -d),600+d if kind=='wheel' else 600)
                    p.wait_for_timeout(150)
                    touch('End')
                p.wait_for_timeout(120)
                sent=packets()[before:]
                assert (not sent if kind=='cancel' else set(sent)=={kind}),(kind,sent,p.evaluate("events.slice(-3)"))
        # Two synchronous moves force an unsent endpoint in the coalescing queue.
        for event in ('pointercancel','lostpointercapture'):
            tap(150,130)
            before=len(packets())
            p.mouse.move(130,540)
            p.mouse.down()
            assert p.evaluate("""event=>{
              const send=(type,x)=>trackpad.dispatchEvent(new PointerEvent(type,{
                pointerId:1,pointerType:'mouse',isPrimary:true,clientX:x,clientY:540,bubbles:true}));
              send('pointermove',165);send('pointermove',185);
              const predicted=pointer.style.left;
              send(event,185);
              return pointer.hasAttribute('hidden')&&pointer.style.left===predicted;
            }""",event),event
            p.mouse.up()
            p.wait_for_timeout(60)
            assert packets()[before:]==['move']
            p.touchscreen.tap(35,600)
            assert packets()[before:]==['move']
        tap(155,130)
        p.evaluate("""async()=>{
          clearInterval(refresh);
          await feed(await records({id:100,shape:[1920,1200],overlay:true,sceneDepth:1}));
        }""")
        p.wait_for_function("()=>pointer.hasAttribute('hidden')")
        before=len(packets())
        p.touchscreen.tap(35,600)
        assert len(packets())==before
        p.locator('#split').tap()
        p.wait_for_selector('#resizeArc')
        b=p.locator('#resizeArc').bounding_box()
        before=len(packets())
        p.mouse.move(b['x']+22,b['y']+22)
        p.mouse.down()
        p.mouse.move(b['x']-20,b['y']-20,steps=5)
        p.mouse.up()
        assert packets()[before:]==['resize_window']
        assert not errors, errors

    finally:
        ctx.close()


if __name__=='__main__':
    with browser_session(CHROME) as browser:
        for check in (picker,gestures):
            check(browser)
            print('PASS',check.__name__)
