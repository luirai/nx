"""Headless Chrome against synthetic media, control and catalogue messages."""
from ui_remote_v011 import CHROME, browser_session, CATALOG, setup


def picker(browser):
    ctx,p,errors=setup(browser,'dark')
    try:
        rows=CATALOG['windows']
        copies=[dict(rows[0],id=f'doc{i}') for i in range(18)]
        png,hd=p.evaluate("""()=>[32,128].map(n=>{
          const canvas=document.createElement('canvas');
          canvas.width=canvas.height=n;
          canvas.getContext('2d').fillRect(0,0,n,n);
          return canvas.toDataURL().split(',')[1];
        })""")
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
                    items[0].update(iconPng=png,iconPngHd=hd)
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
        updated=[dict(w) for w in bare_items]; updated[0].update(iconPng=png,iconPngHd=hd)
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


def group_artwork(browser):
    ctx,p,errors=setup(browser,'light')
    try:
        assert p.evaluate('devicePixelRatio')==2
        small,medium,hd,large=p.evaluate("""()=>[24,96,128,192].map(n=>{
          const c=document.createElement('canvas');c.width=c.height=n;
          c.getContext('2d').fillRect(0,0,n,n);
          return c.toDataURL().split(',')[1];
        })""")
        def show(*rows):
            p.evaluate('deliver',dict(CATALOG,windows=rows))
        def serve(key,data,edge):
            req=p.wait_for_function("key=>commands.find(m=>m.type==='art'&&m.artId===key)",arg=key).json_value()
            p.evaluate('deliver',dict(req,data=data,total=p.evaluate("s=>atob(s).length",data)))
            p.wait_for_selector(f'.app-slide canvas[width="{edge}"]')

        first,second=[dict(CATALOG['windows'][0],id=i,appKey='a'*32) for i in ('first','second')]
        show(dict(first,artId='leader',artRevision='v1'),second)
        serve('leader',hd,128)
        p.evaluate("window.savedArt=document.querySelector('.app-slide canvas')")
        show(second)
        assert p.evaluate("""()=>savedArt.isConnected&&savedArt.parentNode.dataset.source==='second'&&
          document.querySelector('.app-slide canvas')===savedArt""")
        # The surviving group owns the pixels, never the closed window's pull token.
        p.locator('.window-find:visible').tap()
        p.locator('#searchClose').tap()
        p.wait_for_selector('.app-slide [data-source=second] canvas[width="128"]')
        assert p.evaluate("commands.filter(m=>m.artId==='leader').length===1")

        cold=dict(first,id='cold',appKey='c'*32,iconPng=small)
        show(cold)
        p.wait_for_selector('.full-app [data-source=cold] canvas[width="24"]',state='attached')
        tile=p.locator('.app-slide [data-source=cold]')
        assert tile.evaluate("""b=>{
          window.slot=b;window.edge=b.clientWidth;window.paints=[];
          new MutationObserver(records=>records.forEach(r=>r.addedNodes.forEach(n=>
            paints.push(n.width)))).observe(b,{childList:true});
          return edge>24&&b.firstElementChild.width===24&&b.firstElementChild.clientWidth===edge;
        }""")
        # Inline thumbnails are visible until a larger version is ready.
        show(dict(cold,iconPngHd=medium))
        p.wait_for_selector('.full-app [data-source=cold] canvas[width="96"]',state='attached')
        p.wait_for_selector('.app-slide [data-source=cold] canvas[width="96"]')
        show(dict(cold,artId='later',artRevision='v2'))
        serve('later',large,192)
        assert tile.evaluate("""b=>b===slot&&b.firstElementChild.clientWidth===edge&&
          b.firstElementChild.width>=edge*devicePixelRatio&&paints.join(',')==='96,192'""")
        show(second)
        assert p.locator('.app-slide canvas').count()==0
        assert not errors,errors
    finally:
        ctx.close()


def artwork_refresh(browser):
    ctx,p,errors=setup(browser,'light')
    try:
        small,hd=p.evaluate("""()=>[24,128].map(edge=>{
          const c=document.createElement('canvas');c.width=c.height=edge;
          const ctx=c.getContext('2d');ctx.fillStyle='white';ctx.fillRect(3,4,edge/2,edge/2);
          return c.toDataURL().split(',')[1];
        })""")
        windows=[dict(CATALOG['windows'][0],iconPng=small,artId='editor',artRevision='v1')]
        tray=[dict(id=f'tray:{i}',name=f'app{i}') for i in range(24)]
        def publish():
            p.evaluate('deliver',dict(CATALOG,windows=windows,trayApps=tray))
        def request(key):
            return p.wait_for_function("k=>commands.find(m=>m.type==='art'&&m.artId===k)",arg=key).json_value()
        def serve(req):
            p.evaluate('deliver',dict(req,data=hd,total=p.evaluate("s=>atob(s).length",hd)))
        publish()
        req=request('editor')
        badge=p.locator('.app-slide [data-source=editor]')
        badge.locator('canvas[width="24"]').wait_for()
        serve(req)
        p.wait_for_selector('.app-slide [data-source=editor] canvas[width="128"]')
        assert badge.evaluate("""b=>getComputedStyle(b).overflow==='visible'&&
          getComputedStyle(b).filter.includes('drop-shadow')&&
          getComputedStyle(b.firstChild).filter==='none'&&getComputedStyle(b.firstChild).borderRadius==='25%'""")
        tray[0].update(artId='batch1',artRevision='same',artSource='app')
        publish()
        serve(request('batch1'))
        p.locator('.app-slide[data-artwork-key=tray]').tap()
        p.wait_for_selector('.tray-row canvas')
        p.evaluate("""()=>{
          window.listBox=document.querySelector('.win-index');
          listBox.scrollTop=271;window.savedTop=listBox.scrollTop;
          window.stable=[...document.querySelectorAll('.tray-row,.app-slide,.app-slide canvas,.tray-row canvas')];
          window.steady=()=>savedTop>0&&listBox.scrollTop===savedTop&&stable.every(e=>e.isConnected)&&
            listBox.firstElementChild.dataset.target==='tray:0'&&listBox.querySelectorAll('canvas').length===1;
        }""")
        row=tray[0]
        tray.reverse()
        row.update(artId='batch2')
        windows.append(CATALOG['windows'][1])
        publish()
        p.wait_for_timeout(120)
        assert p.evaluate("steady()&&!commands.some(m=>m.artId==='batch2')")
        windows.pop()
        row.pop('artId');row.pop('artSource');row.pop('artRevision')
        publish()
        assert p.evaluate('steady()')
        row.update(artId='batch3',artRevision='changed',artSource='app')
        publish()
        req=request('batch3')
        assert p.evaluate('steady()')
        p.evaluate('deliver',dict(req,pending=False))
        assert p.evaluate('steady()')
        row.update(artSource='other',artId='batch4')
        publish()
        assert not p.locator('.tray-row canvas').count()
        tray.clear()
        publish()
        assert not p.locator('.tray-row,.micro-tray').count()
        assert not errors,errors
    finally:
        ctx.close()


def persistent_artwork(browser):
    import base64
    import hashlib
    from ui_remote_mobile_phase4 import SESSION
    session=dict(SESSION,sourceRef='desk-A')
    ctx,p,errors=setup(browser,'light')
    try:
        p.route('**/v2/session',lambda route:route.fulfill(json=session,headers={'X-NX':'2'}))
        icons=p.evaluate("""()=>[24,128,192,256].map(edge=>{
          const c=document.createElement('canvas');c.width=c.height=edge;
          const g=c.getContext('2d');g.fillStyle='#6518ee';g.fillRect(2,3,edge-4,edge-6);
          return c.toDataURL().split(',')[1];
        })""")
        raw=[base64.b64decode(icon) for icon in icons]
        rev=[hashlib.sha256(png).hexdigest()[:24] for png in raw]
        windows=[dict(row,iconPng=icons[0],artId=row['id'],artRevision=rev[2])
                 for row in CATALOG['windows'][:3]]
        tray=dict(id='tray:one',name='tray',artSource='app',artId='first',artRevision='p'+rev[0][:23],
                  iconDataUrl='data:image/png;base64,'+icons[0])
        def refresh():
            p.reload()
            p.wait_for_function('()=>!!window.ctl')
            assert not p.locator('.app-slide canvas').count()
            p.evaluate("""catalog=>{window.start=performance.now();deliver(catalog)}""",
                       dict(CATALOG,windows=windows,trayApps=[tray]))
            batch=p.wait_for_function("()=>commands.find(m=>m.type==='artVersions')").json_value()
            p.evaluate('deliver',dict(batch,pending=False,versions={tray['artId']:rev[1]}))
        def serve(req,i):
            p.evaluate('deliver',dict(req,data=icons[i],total=len(raw[i]),contentRevision=rev[i]))
        refresh()
        first=p.wait_for_function("""()=>{const requests=commands.filter(m=>m.type==='art');
          return requests.length===3&&requests}""").json_value()
        p.locator('.app-slide [data-source=editor] canvas[width="24"]').wait_for()
        for req in reversed(first):
            serve(req,2)
        serve(p.wait_for_function("()=>commands.find(m=>m.artId==='first')").json_value(),1)
        p.wait_for_function("""async()=>{
          const db=await new Promise(r=>{const q=indexedDB.open('nx-mobile-art');q.onsuccess=()=>r(q.result)});
          const q=db.transaction('png').objectStore('png').getAll();
          const rows=await new Promise(r=>q.onsuccess=()=>r(q.result));db.close();
          return rows.length===4&&rows.every(r=>r.host==='desk-A'&&r.data instanceof Blob);
        }""")
        elapsed=[]
        for i in range(10):
            tray['artId']=f'rotated-{i}'
            refresh()
            elapsed.append(p.wait_for_function("""()=>document.querySelectorAll('.full-app canvas[width="192"]').length===3&&
              document.querySelector('.app-slide canvas[width="192"]')&&
              document.querySelector('.tray-art canvas[width="128"]')&&performance.now()-start""").json_value())
            p.wait_for_timeout(100)
            assert not p.evaluate("commands.some(m=>m.type==='art')")
        print('warm display including version responses (ms)',elapsed,'0 art requests',flush=True)
        windows[1]['artRevision']=rev[3]
        refresh()
        req=p.wait_for_function("()=>commands.find(m=>m.type==='art')").json_value()
        assert req['artId']=='browser'
        serve(req,3)
        p.wait_for_selector('.full-app canvas[width="256"]',state='attached')
        assert p.evaluate("commands.filter(m=>m.type==='art').length") == 1
        session['sourceRef']='desk-B'
        refresh()
        p.wait_for_function("()=>commands.filter(m=>m.type==='art').length===3")
        assert not p.locator('canvas[width="192"],canvas[width="256"]').count()
        assert p.evaluate("""async()=>{
          const db=await new Promise(r=>{const q=indexedDB.open('nx-mobile-art');q.onsuccess=()=>r(q.result)});
          const q=db.transaction('png').objectStore('png').count();
          const size=await new Promise(r=>q.onsuccess=()=>r(q.result));db.close();return size===0;
        }""")
        assert not errors,errors
    finally:
        ctx.close()


def notification_settings(browser):
    ctx,p,errors=setup(browser,'light')
    try:
        p.add_init_script("Object.defineProperty(window,'Notification',{value:undefined})")
        p.reload()
        p.wait_for_function('()=>!!window.ctl')
        status=dict(CATALOG['status'],desktopControls=dict(notifications=True,autoRelay=True))
        p.evaluate('deliver',dict(CATALOG,status=status))
        assert p.locator('#systemNotify').is_hidden()
        assert p.locator('#settingsResume,#settingsAutoRelay').count()==2
        assert not p.locator('[data-section=resume]').count()
        p.route('**/v2/status',lambda r:r.fulfill(json=status,headers={'X-NX':'2'}))
        p.route('**/v2/notifications/toggle',lambda r:r.fulfill(json={'ok':False,'error':'busy'},headers={'X-NX':'2'}))
        p.locator('#homeSettings').tap()
        p.locator('#overlaySheet [data-open=connectionSheet]').tap()
        p.locator('#settingsNotifications').tap()
        p.wait_for_function('()=>!syncHint.hidden&&syncHint.innerText&&!settingsNotifications.disabled')
        assert p.locator('#settingsNotifications').get_attribute('aria-checked')=='true'
        def toggle(route):
            status['desktopControls']['notifications']=route.request.post_data_json['enabled']
            status['revision']+=1
            route.fulfill(json={'ok':True},headers={'X-NX':'2'})
        p.route('**/v2/notifications/toggle',toggle)
        for enabled in ['false','true']:
            p.locator('#settingsNotifications').tap()
            p.wait_for_function("v=>settingsNotifications.getAttribute('aria-checked')===v&&!settingsNotifications.disabled",arg=enabled)
            assert p.locator('#syncHint').is_hidden()
        assert not errors,errors
    finally:
        ctx.close()
    ctx,p,errors=setup(browser,'light')
    try:
        p.locator('#homeSettings').tap()
        p.evaluate("()=>island.dispatchEvent(new CustomEvent('pillannounce',{detail:{kind:'connection',key:'control',text:'电脑连接中断',persistent:true}}))")
        p.wait_for_function("()=>dynamicPill.textContent.includes('电脑连接中断')")
        p.evaluate("""()=>{window.Notification=class {
          static permission='default';
          static async requestPermission(){return this.permission='denied'}
        }}""")
        p.locator('#systemNotify').tap()
        p.wait_for_function("()=>document.querySelector('#dynamicPill')?.textContent.includes('未允许通知')",timeout=1000)
        assert not p.locator('#notifyHint').count()
        assert p.locator('#systemNotify').is_visible()
        assert p.locator('#systemNotify').get_attribute('aria-checked')=='false'
        p.evaluate("Notification.requestPermission=async()=>Notification.permission='granted'")
        p.locator('#systemNotify').tap()
        p.wait_for_function("()=>systemNotify.getAttribute('aria-checked')==='true'")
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
                if v==1 and u!=.5:
                    # The two lower corners now belong to the visible resize handles.
                    expected='resizeArc' if u else 'resizeArcLeft'
                    assert p.evaluate("([x,y])=>document.elementFromPoint(x,y).id",[x,y])==expected
                    before=packets()
                    p.touchscreen.tap(x,y)
                    assert packets()==before
                    x+=-30 if u else 30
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
        for check in (picker,group_artwork,artwork_refresh,persistent_artwork,notification_settings,gestures):
            check(browser)
            print('PASS',check.__name__)
