"""Chrome DPR 2. Real client, synthetic desktop catalogue and scoped input receipts."""
import base64
from io import BytesIO
import os
from pathlib import Path

from ui_remote_v011 import CHROME, OUTPUT, browser_session, setup, compose, CATALOG, expect
from ui_remote_item211 import fixture_icon
from ui_wave_a import R2, desktop
from ui_remote_4new_effects import captures

OUT = Path(os.getenv('NX_WIRE_SHOTS', OUTPUT))
KEY = '1234567890abcdef' * 2
ART = """
  const light=matchMedia('(prefers-color-scheme:light)').matches;
  ctx.fillStyle=light?'#fcfcff':'#1c1e24';ctx.fillRect(0,0,...size);
  ctx.fillStyle=light?'#157451':'#282a31';ctx.fillRect(0,0,size[0],78);
  ctx.fillStyle='#eee';ctx.font='30px Segoe UI';ctx.fillText('‹    ›       studio   /   terrain.ts',38,50);
  const lines=['import { noise, vec2 } from "./math";','','const ridge = (x: number, y: number) => {',
   '  const n = vec2(x, y);','  return Math.sin(x * .03) + noise(n);','};','',
   'export function path(w: number) {','  const points = [];','  for (let x = 0; x < w; x++) {',
   '    const h = ridge(x, 0);','    points.push([x, h]);','  }','  return points;','}'];
  ctx.font='28px Consolas';
  for(let i=0;i<24;i++){
    ctx.fillStyle='#818998';ctx.fillText(String(i+1).padStart(2),22,148+i*51);
    ctx.fillStyle=light?'#315680':['#a9c9f6','#d4bcf6','#d7d8dc'][i%3];
    ctx.fillText(lines[i%lines.length],91,148+i*51);
  }
  ctx.fillStyle=light?'#e6eaef':'#282a31';ctx.fillRect(0,size[1]-49,size[0],49);
  ctx.fillStyle='#929bac';ctx.font='24px Consolas';ctx.fillText('  main      terrain.ts                              UTF-8',22,size[1]-16);
"""


def take(page):
    assert page.evaluate('devicePixelRatio===2')
    return BytesIO(page.screenshot())


def mid(page, selector):
    b = page.locator(selector).bounding_box()
    return b['x']+b['width']/2, b['y']+b['height']/2


def account_recovery(browser):
    ctx,p,errors=setup(browser,'dark')
    try:
        p.set_default_timeout(4500)
        base=CATALOG['status']
        current,next_up=[dict(a,stale=True,collectedAt=1798042200,available=False,
                              windows=[dict(label='周',remaining=9)]) for a in base['accounts']]
        pool=[dict(next_up,id=str(i),name='old-account-'+str(i)) for i in range(120)]
        data=dict(base,current=current,accounts=[current,next_up,*pool],hostInstanceId='one')
        p.unroute('**/v2/status')
        p.route('**/v2/status',lambda route:route.fulfill(json=data,headers={'X-NX':'2'}))
        p.evaluate('deliver',dict(CATALOG,status=data))
        p.locator('#homeSettings').tap()
        p.locator('#overlaySheet [data-open="accountSheet"]').tap()
        expect(p.locator('#panel .q-stack')).to_contain_text('上次记录 9%')
        expect(p.locator('#panel .relay-next')).to_contain_text('上次记录 9%')
        assert p.evaluate("quotaBadge.hidden && !panel.querySelector('.m-fill,.q-fill')")
        expect(p.locator('#panel')).to_contain_text('old-account-119',use_inner_text=False)
        p.locator('#panel .relay-next .btn-sw').tap()
        expect(p.locator('#panel .relay-next .confirm-bar')).to_be_visible()
        data.update(hostInstanceId='two',accounts=[current,next_up,dict(next_up,id='fresh',name='new-account')])
        p.evaluate('deliver',dict(CATALOG,status=dict(data,accounts=[current,next_up],accountsDeferred=True)))
        expect(p.locator('#panel')).to_contain_text('new-account',use_inner_text=False)
        assert p.evaluate("!panel.textContent.includes('old-account')&&!panel.querySelector('.confirm-bar:not([hidden])')")
        assert not errors,errors
    finally:
        ctx.close()


def delayed_account_status(browser,case):
    ctx,p,errors=setup(browser,'dark')
    try:
        p.set_default_timeout(3500)
        pending=[]
        p.unroute('**/v2/status')
        p.route('**/v2/status',lambda route:pending.append(route))
        base=CATALOG['status']
        def snapshot(host,rev,name):
            current,other=base['accounts']
            return dict(base,hostInstanceId=host,revision=rev,accounts=[current,dict(other,name=name)])
        def publish(data):
            # The outer media host is independent of the nested Mobile status.
            p.evaluate('deliver',dict(CATALOG,hostInstanceId='media',status=data))
        def await_get(n):
            for _ in range(100):
                if len(pending)>=n:return
                p.wait_for_timeout(20)
            raise AssertionError(('status GET',n,len(pending)))
        def finish(index,data):
            pending[index].fulfill(json=data,headers={'X-NX':'2'})
        publish(snapshot('one',1,'initial'))
        p.locator('#homeSettings').tap()
        p.locator('#overlaySheet [data-open="accountSheet"]').tap()
        await_get(1)
        new=snapshot('two' if case=='host' else 'one',2 if case=='revision' else 1,'fresh')
        if case=='request':
            p.evaluate("accountSheet.dispatchEvent(new Event('sheetopen'))")
        else:
            publish(dict(new,accountsDeferred=True,accounts=[new['current']]))
        await_get(2)
        finish(1,new)
        expect(p.locator('#panel .relay-next')).to_contain_text('fresh')
        finish(0,snapshot('one',1,'late'))
        p.wait_for_timeout(250)
        assert p.evaluate("panel.textContent.includes('fresh')&&!panel.textContent.includes('late')"),case
        assert not errors,errors
    finally:
        ctx.close()


def small_desktop(browser):
    from build import panel
    height=(728-16)*96//168
    p=browser.new_page(viewport=dict(width=312,height=height),device_scale_factor=2,reduced_motion='reduce')
    try:
        p.set_default_timeout(4500)
        p.set_content(panel(demo=True).replace('location.search',repr('?appearance=dark')))
        p.wait_for_function('window.NX_CASE_READY')
        p.evaluate("""async()=>{
            const state=NXDemo.state(), example=state.accounts[1];
            for(let i=0;i<15;i++)NXDemo.importAccount({...example,email:'pool'+i+'@example.invalid',plan:i?'plus':'team'});
            await NXPreview.refresh();
            document.body.classList.remove('demo');
        }""")
        assert p.evaluate("""()=>{
            const list=document.querySelector('.roster .account-list'),foot=document.querySelector('#home .footer');
            list.scrollTop=list.scrollHeight;
            return list.scrollTop>0 && foot.getBoundingClientRect().bottom<=innerHeight &&
                document.querySelector('#app').offsetHeight===innerHeight;
        }"""),'high DPI home bounds'
        for i in (0,1):
            p.evaluate("""async i=>{
                const email='pool'+i+'@example.invalid';
                if(i)await NXDemo.call('set_auto_relay_account',email,false);
                await NXPreview.open(new URLSearchParams({open:'detail',email}));
            }""",i)
            expect(p.locator('[data-action=pick]')).to_be_disabled()
            expect(p.locator('[data-action=switch]')).to_be_enabled()
            assert p.evaluate("""()=>{
                const body=document.querySelector('.sheet-body.detail-body');
                body.scrollTop=body.scrollHeight;
                return body.scrollTop>0 && body.getBoundingClientRect().bottom<=innerHeight
            }""")
    finally:
        p.close()


def landscape_grips(browser):
    from ui_remote_mobile_phase4 import stage
    for width,height in ((844,390),(932,430)):
        ctx,p,errors=setup(browser,'dark',width=width,height=height)
        try:
            if width==932:
                p.set_viewport_size({'width':height,'height':width})
                expect(p.locator('#screen > #homeGrip')).to_be_visible()
                p.set_viewport_size({'width':width,'height':height})
            for mode in ('home','remote','picker'):
                if mode=='remote':
                    stage(p)
                if mode=='picker':
                    p.locator('#pick').tap()
                p.wait_for_timeout(660)
                metrics=p.evaluate("""mode=>{
                    const e=s=>document.querySelector(s),r=s=>e(s).getBoundingClientRect();
                    const home=mode==='home', grip='#island #seamMouth';
                    const left=r(home?'.c-top':'#stage').right,right=r(home?'#windowHome':'#bar').left;
                    const b=r(grip), eyes=r('#seamEyes');
                    return {x:b.x+b.width/2,y:b.y+b.height/2,target:(left+right)/2,
                        height:b.height,gap:right-left,visible:getComputedStyle(e(grip)).visibility,
                        eyesBottom:eyes.bottom,dpr:devicePixelRatio};
                }""",mode)
                print('landscape',width,mode,metrics,flush=True)
                assert metrics['dpr']==2 and metrics['visible']=='visible' and metrics['height']==28
                assert abs(metrics['x']-metrics['target'])<=.5 and abs(metrics['y']-height/2)<=.5
                assert metrics['gap']>=24 and metrics['eyesBottom']<metrics['y']-14
                if mode=='remote':
                    x,y=mid(p,'#split')
                    p.mouse.move(x,y)
                    p.mouse.down()
                    samples=[]
                    for dx in range(0,101,10):
                        p.mouse.move(x-dx,y)
                        samples.append(p.evaluate("""async()=>{
                          await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)));
                          const rect=e=>e.getBoundingClientRect(),edge=rect(bar).left,grip=rect(seamMouth);
                          return [edge,edge-rect(stage).right,edge-grip.left-grip.width/2,grip.height,
                            rect(more).left-edge,rect(seamFiles).left-edge,rect(plane).width,
                            getComputedStyle(work,'::before').borderBottomLeftRadius];
                        }"""))
                    p.mouse.up()
                    for i,(edge,gap,center,grip,setting,files,video,radius) in enumerate(samples):
                        assert abs(edge-samples[0][0]+10*i)<.6 and abs(center-gap/2)<.5,samples
                        assert grip==28 and radius=='64px' and min(setting,files)>=29,samples
                        if i:
                            assert video<=samples[i-1][6]+.1 and abs(files-samples[i-1][5])<=1,samples
                    assert samples[-1][6]<samples[0][6],samples
            assert not errors,errors
        finally:
            ctx.close()


def rejected_resize(browser, case):
    """A denied resize must neither save its preview nor lock the next lease."""
    ctx,p,errors=setup(browser,'light' if case.startswith('legacy') else 'dark',window_art=ART)
    try:
        editor=dict(CATALOG['windows'][0],appKey=KEY,ratioSavable=True,ratioResizable=True,
                    geometryRev=3,visibleWidth=900,visibleHeight=1400,logicalWidth=900,logicalHeight=1400,
                    resizeWidth=900,resizeHeight=1400,resizedByRemote=False)
        catalog=dict(CATALOG,continuity='v1',ratioV1=True,ratioRevision=0,ratioPrefs={},windows=[editor])
        p.evaluate('deliver',catalog)
        p.locator('#choices [data-target=editor]').tap()
        p.wait_for_function('()=>!!window.hello')
        def grant(frame,lease):
            p.evaluate("async id=>feed(await records({id,shape:[900,1400]}))",frame)
            claim=p.wait_for_function("id=>commands.find(m=>m.type==='acquire'&&m.frameId===id)",
                                      arg=frame).json_value()
            p.evaluate('deliver',dict(editor,**{**claim,'type':'acquired','state':'CONTROLLING',
                'inputAck':'lease-v1','leaseId':lease,'revision':frame,'ratioRevision':0,'ratioPrefs':{}}))
            for arc in ('#resizeArc', '#resizeArcLeft'):
                expect(p.locator(arc)).to_be_visible()
        def drag(side):
            p.wait_for_selector(side)
            x,y=mid(p,side)
            p.mouse.move(x,y);p.mouse.down();p.mouse.move(x-28,y-28,steps=5)
            other='#resizeArcLeft' if side=='#resizeArc' else '#resizeArc'
            expect(p.locator(side)).to_have_css('opacity','1')
            expect(p.locator(other)).to_have_css('pointer-events','none')
            p.mouse.up()
        grant(41,'initial')
        for mode in ('magnified','immersive'):
            p.evaluate("m=>m==='magnified'?stage.dataset.magnified='':document.querySelector('#screen').classList.add(m)",mode)
            for side in ('#resizeArc','#resizeArcLeft'):
                expect(p.locator(side)).to_be_hidden()
            p.evaluate("()=>{delete stage.dataset.magnified;document.querySelector('#screen').classList.remove('immersive')}")
        p.wait_for_timeout(400)
        drag('#resizeArc')
        p.locator('#ratioTools [data-action=save]').tap()
        p.mouse.click(15,40)
        p.evaluate("""async mode=>{
          const {windowId,epoch,media_epoch,generation,protection,leaseId,seq,frameId}=
            commands.findLast(m=>m.type==='resize_window');
          if(frameId!==41)throw Error('wrong resize frame');
          const scope={windowId,epoch,media_epoch,generation,protection};
          const identity={...scope,leaseId,action:'resize_window'};
          const bare={type:'rejected',seq};
          const revoked=mode.endsWith('revoked');
          if(!revoked)await feed(await records({id:42,shape:[900,1400]}));
          if(mode==='lost')return;
          window.deniedResize=revoked?
            {...bare,...(mode==='legacy-revoked'?scope:identity),error:'lease_revoked'}:
            mode==='legacy-stale'?{...bare,epoch,media_epoch,generation,protection,error:'stale_frame'}:
            mode==='seq-only'?bare:
            mode==='not-ok'?{...identity,seq,type:'ack',ok:false}:
            mode==='error'?{type:'error',seq,error:'window_busy'}:{...bare,...identity,error:'stale_frame'};
          deliver(deniedResize);
          if(revoked)deliver({...scope,type:'released',leaseId,left:false});
        }""",case)
        renewed=case.endswith('revoked')
        if renewed:
            grant(43,'fresh')
        else:
            if case=='lost':
                p.wait_for_timeout(6250)
            p.evaluate("async()=>feed(await records({id:43,shape:[900,1400]}))")
            p.wait_for_function("()=>commands.some(m=>m.type==='painted'&&m.ack===43)")
        p.evaluate('deliver',catalog)
        p.evaluate('()=>{if(window.deniedResize)deliver(deniedResize)}')
        assert not p.evaluate("commands.some(m=>m.type==='save_app_ratio')")
        p.locator('#split').tap()
        p.wait_for_function("()=>island.dataset.ratio==='menu'",timeout=1800)
        expect(p.locator('#ratioTools [data-action=save][aria-label=取消收藏]')).to_have_count(0)
        p.mouse.click(15,40);p.wait_for_timeout(350)
        drag('#resizeArcLeft')
        assert p.evaluate("""owner=>{
          const requests=commands.filter(m=>m.type==='resize_window');
          return requests.length===2 && requests[1].frameId===43 && requests[1].leaseId===owner
            && !commands.some(m=>m.type==='save_app_ratio');
        }""",'fresh' if renewed else 'initial'),case
        assert not errors,errors
    finally:
        ctx.close()


def connection_and_dock(browser,theme):
    context,p,errors=setup(browser,theme,window_art=ART)
    try:
        p.locator('#homeSettings').tap()
        p.locator('#overlaySheet [data-open=connectionSheet]').tap()
        expect(p.locator('.route-heading #routeStatus')).to_have_text('局域网')
        assert p.evaluate("""()=>{
            const row=link.parentElement, rect=n=>n.getBoundingClientRect();
            const status=rect(routeStatus), button=rect(reconnectStage);
            // This direct peer hides the relay-only selector. Measure its production layout.
            const hidden=routeOptions.hidden;
            routeOptions.hidden=false;
            const cells=[...routeMode.querySelectorAll('[role=radio]')];
            const flat=n=>getComputedStyle(n).borderWidth==='0px'&&getComputedStyle(n).boxShadow==='none';
            const four=cells.length===4&&flat(routeMode)&&cells.every((n,i)=>flat(n)&&
              Math.abs(rect(n).width-rect(routeMode).width/4)<1&&rect(n).top===rect(cells[0]).top&&
              Math.abs(rect(n).left-rect(routeMode).left-i*rect(n).width)<1);
            routeOptions.hidden=hidden;
            return four&&getComputedStyle(row).borderBottomWidth==='0px'&&
              link.nextElementSibling===reconnectStage&&button.width===44&&button.height===44&&
              Math.abs(button.left-status.right)<1&&Math.abs(button.y+22-status.y-status.height/2)<1&&
              !routeOptions.contains(routeStatus);
        }""")
        p.locator('#connectionSheet .sh-head button').first.tap()
        p.locator('#overlaySheet .sh-head button').first.tap()
        p.evaluate('deliver',dict(CATALOG,ratioV1=True,ratioRevision=0,ratioPrefs={}))
        p.locator('#choices [data-target=editor]').tap()
        p.wait_for_function('()=>!!window.hello')
        p.evaluate('async()=>feed(await records({id:1,shape:[900,1400]}))')
        p.wait_for_function("()=>commands.some(m=>m.type==='acquire')")
        p.evaluate("""()=>{
            const claim=commands.find(m=>m.type==='acquire');
            deliver({...claim,type:'acquired',state:'CONTROLLING',revision:1,inputAck:'lease-v1',
              leaseId:'fixture',ratioResizable:true,geometryRev:3,visibleWidth:900,visibleHeight:1400});
            jumpBack.hidden=false;
        }""")
        expect(p.locator('#jumpBack')).to_have_css('background-color','rgba(0, 0, 0, 0)')
        assert p.evaluate("""()=>getComputedStyle(jumpBack).borderWidth==='0px' &&
            getComputedStyle(jumpBack,'::before').content==='none' &&
            getComputedStyle(jumpBack,'::after').width==='1px'""")
        p.locator('#fullscreenEnter').tap()
        p.locator('#dockGrip').tap()
        p.wait_for_selector('#island[data-state=menu]:not([data-morphing])')
        glass="e=>[getComputedStyle(e).backgroundColor,getComputedStyle(e).backdropFilter]"
        menu=p.locator('#islandShape').evaluate(glass)
        p.locator('#fullRatio').tap()
        p.wait_for_selector('#island[data-ratio=menu]')
        assert menu==p.locator('#islandShape').evaluate(glass) and 'blur(' in menu[1]
        expect(p.locator('#ratioTools')).to_have_css('color','rgb(255, 255, 255)')
        p.locator('#ratioTools [data-action=apply]').last.tap()
        expect(p.locator('#ratioTools')).to_be_hidden()
        assert not errors,errors
    finally:
        context.close()


def exercise(browser,theme):
    context,p,errors=setup(browser,theme,reduced_motion='no-preference',window_art=ART)
    p.set_default_timeout(6000)
    try:
        icons=[fixture_icon(k) for k in ('orca','flclash','chatgpt')]
        mark=BytesIO()
        from PIL import Image
        Image.open(Path(__file__).parents[1]/'src/assets/nx.ico').save(mark,format='PNG')
        icons.append('data:image/png;base64,'+base64.b64encode(mark.getvalue()).decode())
        tray=[dict(id='tray:'+app,kind='tray',label=app,iconDataUrl=url)
              for app,url in zip(['Orca','FlClash','ChatGPT','nx'],icons)]
        windows=[dict(CATALOG['windows'][0],app='Studio',appKey=KEY,title='terrain.ts',label='terrain.ts'),
                 dict(CATALOG['windows'][0],id='scene',app='Studio',appKey=KEY,label='scene.ts'),
                 CATALOG['windows'][-1]]
        catalog=dict(CATALOG,ratioV1=True,ratioRevision=0,ratioPrefs={},windows=windows)
        p.evaluate('deliver',catalog)
        for count in (0,1,2,3,4):
            p.evaluate('deliver',dict(catalog,trayApps=tray[:count]+[dict(id='dupe',label='Studio')]))
            expect(p.locator('#choices .micro-tray .tray-art')).to_have_count(count)
        p.wait_for_timeout(610)
        if theme=='dark':
            p.evaluate("""()=>{
                window.ghosts=[];window.homeFrames=0;
                function inspect(){
                    homeFrames++;
                    if(getComputedStyle(bootArt).display!=='none'||getComputedStyle(hint).display!=='none'||
                       [...document.querySelectorAll('#bootDots circle,#hint circle')].some(
                         dot=>getComputedStyle(dot).animationName!=='none'))ghosts.push('active buffering layer');
                    for(const node of document.querySelectorAll('#bootArt,#bootDots,#hint svg')){
                        if(node.getClientRects().length)ghosts.push(node.outerHTML.slice(0,40));
                    }
                    window.auditFrame=requestAnimationFrame(inspect);
                }
                inspect()
            }""")
            home=[take(p)]
            top=p.locator('#nx-brand').bounding_box()
            name=p.locator('#deviceName').bounding_box()
            eyes=p.locator('#seamEyes').bounding_box()
            x,y=mid(p,'#homeGrip')
            p.mouse.move(x,y);p.mouse.down();p.mouse.move(x,y+160,steps=10)
            assert top==p.locator('#nx-brand').bounding_box() and name==p.locator('#deviceName').bounding_box()
            assert p.locator('#seamEyes').bounding_box()['width']>eyes['width']*1.1
            home.append(take(p));p.mouse.up();p.wait_for_timeout(500)
            assert p.evaluate("cancelAnimationFrame(auditFrame);homeFrames>5&&!ghosts.length"),'buffering artwork on landing'
            compose(home,OUT/'04-home-pulldown-eyes.png')
        p.locator('#choices [data-target=editor]').tap()
        p.wait_for_function('()=>!!window.hello')
        p.evaluate("""async()=>{
            window.feedFrame=async id=>feed(await records({id,shape:[900,1400]}));
            await feedFrame(1);
        }""")
        p.wait_for_function("()=>commands.some(m=>m.type==='acquire')")
        p.evaluate("""key=>{
          const claim=commands.find(m=>m.type==='acquire');
          window.data={...claim,appKey:key,ratioResizable:true,ratioSavable:true,
            geometryRev:3,visibleWidth:900,visibleHeight:1400,logicalWidth:900,logicalHeight:1400,
            resizeWidth:900,resizeHeight:1400,leaseId:'fixture',ratioRevision:0,ratioPrefs:{},resizedByRemote:false};
          window.reply=(kind,extra={})=>{
            const request=commands.findLast(m=>m.type===kind);
            if(!request)throw Error('missing '+kind);
            Object.assign(data,extra);
            deliver({...data,...request,...extra,type:'ack',action:kind});
          };
          deliver({...data,type:'acquired',state:'CONTROLLING',revision:1,inputAck:'lease-v1'});
          let id=1;
          window.pictures=setInterval(()=>feedFrame(++id),550);
        }""",KEY)
        p.wait_for_timeout(750)
        assert p.evaluate("""()=>{
            const pick=document.querySelector('#inputBar #pick');
            return getComputedStyle(pick,'::after').content==='none' &&
                pick.getBoundingClientRect().bottom<=innerHeight && devicePixelRatio===2
        }"""),'bottom navigation grip'
        if theme=='dark':
            p.screenshot(path=OUT/'08-mobile-bottom-no-grip.png')
        def scale_to(scale):
            x,y=mid(p,'#split')
            height=p.locator('#stage').bounding_box()['height']
            p.mouse.move(x,y);p.mouse.down();p.mouse.move(x,y+height*(scale-1),steps=10);p.mouse.up()
            p.wait_for_timeout(500)
        if theme=='dark':
            scale_to(.59)
            p.locator('#pick').tap();p.wait_for_timeout(690)
            assert not p.locator('#choices .pin-app,#choices .tray-row,#choices .tray-group').count()
            expect(p.locator('#choices .micro-tray canvas')).to_have_count(4)
            picker=[take(p)]
            p.locator('#choices [data-artwork-key=tray]').first.tap()
            expect(p.locator('#choices .tray-row')).to_have_count(4)
            p.wait_for_timeout(610)
            assert p.locator('#choices .tray-row .win-icon').evaluate_all("""els=>els.every(e=>
              e.classList.contains('has-artwork')&&getComputedStyle(e).backgroundColor==='rgba(0, 0, 0, 0)')""")
            picker.append(take(p));compose(picker,OUT/'03-picker-t1-tray-wheel.png')
            p.keyboard.press('Escape');p.wait_for_timeout(560);scale_to(1/.59)
        p.wait_for_function("()=>!resizeArc.hidden && !island.dataset.kind")
        p.locator("#split").tap()
        p.wait_for_selector("#resizeArc")
        assert p.evaluate("""()=>{
          const b=plane.getBoundingClientRect();
          return b.left>=11&&innerWidth-b.right>=11&&[resizeArcLeft,resizeArc].every((e,i)=>{
            const s=e.querySelector('path'),l=s.getTotalLength(),a=s.getPointAtLength(0),z=s.getPointAtLength(l);
            const r=e.getBoundingClientRect();
            return Math.abs(a.x-z.y)<.001&&Math.abs(a.y-z.x)<.001&&
              Math.abs(Math.hypot(a.x-22,a.y-22)-16)<.001&&
              Math.abs(r.x+22-(i?b.right-12:b.left+12))<.55&&Math.abs(r.y+22-b.bottom+12)<.55&&
              getComputedStyle(e).transform===(i?'none':'matrix(-1, 0, 0, 1, 0, 0)');
          })
        }""")
        def menu():
            p.evaluate("""()=>split.addEventListener('pointerup',()=>{
              window.menuInstant=false;
              queueMicrotask(()=>requestAnimationFrame(()=>window.menuInstant=island.dataset.ratio==='menu'));
            },{once:true,capture:true})""")
            p.locator('#split').tap()
            p.wait_for_function("()=>island.dataset.ratio==='menu'")
            p.wait_for_timeout(310)
            assert p.evaluate("menuInstant")
            assert p.evaluate(r"""()=>[...ratioTools.querySelectorAll('[data-action=apply]')].every(
              b=>/^\d+(\.\d+)?:\d+(\.\d+)?$/.test(b.textContent))&&ratioTools.scrollWidth<=island.clientWidth+1""")
        assert not p.locator('#ratioTools [data-action=restore]').count()
        dual=[take(p)]
        for side in ('#resizeArcLeft','#resizeArc'):
            if not p.is_visible(side):menu()
            x,y=mid(p,side);p.mouse.move(x,y);p.mouse.down()
            p.mouse.move(x,y- (98 if side.endswith('Left') else 71),steps=7)
            p.wait_for_timeout(320)
            assert p.evaluate("!resizePreview.hidden&&!resizePreview.textContent&&island.dataset.ratio==='drag'")
            dual.append(take(p))
            p.mouse.up()
            p.evaluate("()=>reply('resize_window',{geometryRev:4,resizedByRemote:true})")
            p.wait_for_function("()=>island.dataset.ratio==='quick'")
            if side.endswith('Left'):
                p.wait_for_timeout(2650)
                assert p.evaluate("island.dataset.ratio==='quick'")
                p.wait_for_timeout(630)
                assert p.evaluate("!island.dataset.ratio")
        if theme=='dark':compose(dual,OUT/'01-dual-outer-45deg-dark.png')
        p.wait_for_timeout(340);ratio=[take(p)]
        p.locator('#ratioTools [data-action=save]').tap()
        assert p.evaluate("""()=>{const s=commands.findLast(m=>m.type==='save_app_ratio');
          return s.w===900&&s.h===1400&&s.logicalWidth===900&&s.logicalHeight===1400}""")
        p.evaluate("key=>reply('save_app_ratio',{ratioRevision:1,ratioPrefs:{[key]:{w:9,h:14,logicalWidth:900,logicalHeight:1400}}})",KEY)
        p.wait_for_timeout(190);expect(p.locator('#ratioTools [data-action=save]')).to_have_text('★')
        ratio.append(take(p));p.wait_for_timeout(830)
        scale_to(.75)
        menu()
        restore=p.locator('#ratioTools [data-action=restore] svg')
        assert restore.locator('.sync-action').get_attribute('d')==R2
        assert restore.evaluate("e=>getComputedStyle(e).transform==='matrix(-1, 0, 0, 1, 0, 0)' && getComputedStyle(e).strokeWidth==='1.55px'")
        expect(p.locator('#ratioTools [data-action=apply]')).to_have_count(3)
        ratio.append(take(p))
        assert p.evaluate("""()=>ratioTools.lastElementChild.dataset.action==='save'&&
            [...ratioTools.children].every(e=>e.offsetWidth>=44&&e.offsetHeight>=44)&&
            new Set([...ratioTools.querySelectorAll('[data-action=apply]')].map(e=>e.offsetWidth)).size===1""")
        p.locator('#ratioTools [data-favorite][aria-pressed=true]').tap()
        assert p.evaluate("""()=>commands.some(m=>m.type==='apply_ratio')&&
                              !commands.some(m=>m.type==='delete_app_ratio')""")
        p.evaluate("()=>reply('apply_ratio',{geometryRev:4})")
        p.wait_for_timeout(430)
        menu()
        p.locator('#ratioTools [data-action=save][aria-label=取消收藏]').tap()
        p.evaluate("()=>reply('delete_app_ratio',{ratioRevision:2,ratioPrefs:{}})")
        expect(p.locator('#ratioTools [data-action=save][aria-label=取消收藏]')).to_have_count(0)
        p.locator('#ratioTools [data-action=apply]').last.tap()
        p.evaluate("()=>reply('apply_ratio',{geometryRev:5})")
        p.wait_for_timeout(430);menu()
        p.locator('#ratioTools [data-action=restore]').tap()
        p.evaluate("()=>reply('restore_window',{geometryRev:6,resizedByRemote:false})")
        p.wait_for_timeout(430);menu()
        assert not p.locator('#ratioTools [data-action=restore]').count()
        # Model both the current peer and a rolling-upgrade host that only
        # reports revocation on the first write, without echoing the lease.
        p.mouse.click(16,40);p.wait_for_timeout(260)
        p.evaluate("async()=>{clearInterval(pictures);await feedFrame(41)}")
        p.wait_for_function("()=>commands.some(m=>m.type==='painted'&&m.ack===41)")
        menu()
        x,y=mid(p,'#resizeArc')
        p.mouse.move(x,y);p.mouse.down();p.mouse.move(x-28,y-28,steps=5);p.mouse.up()
        p.locator('#ratioTools [data-action=save]').tap()
        p.mouse.click(15,40)
        flagged = theme == 'dark'
        p.evaluate("""([flagged,catalog])=>{
          const resize=commands.findLast(m=>m.type==='resize_window');
          if(resize.frameId!==41)throw Error('expected frame 41');
          const {windowId,epoch,media_epoch,generation,protection,leaseId,seq}=resize;
          const scope={windowId,epoch,media_epoch,generation,protection};
          const record={geometryRev:7,logicalWidth:810,logicalHeight:1260,visibleWidth:1215,visibleHeight:1890};
          Object.assign(data,record);
          window.writes=[];window.denials=[];
          const send=ctl.send.bind(ctl);
          ctl.send=raw=>{
            send(raw);
            const m=JSON.parse(raw);
            if(m.type==='windows'&&m.ratioV1&&writes.length){
              window.reread={...catalog,ratioRevision:3,ratioPrefs:structuredClone(savedPrefs)};
              queueMicrotask(()=>deliver(reread));
            }
            if(m.type!=='save_app_ratio')return;
            if(m.leaseId!== 'renewed'||m.frameId!==43){
              const denied={...scope,type:'rejected',error:'lease_revoked',seq:m.seq};
              denials.push(denied);queueMicrotask(()=>deliver(denied));return;
            }
            if(m.appKey!==data.appKey||m.windowId!==windowId||m.ratioRevision!==2||m.seq!==1||
               m.w!==1215||m.h!==1890||m.logicalWidth!==810||m.logicalHeight!==1260)
              throw Error('wrong preference transaction');
            writes.push(m);
            const {logicalWidth,logicalHeight,w,h}=m;
            const gcd=(a,b)=>b?gcd(b,a%b):a, divisor=gcd(w,h);
            window.savedPrefs={[m.appKey]:{w:w/divisor,h:h/divisor,logicalWidth,logicalHeight}};
            const receipt={...scope,leaseId:m.leaseId,seq:m.seq,type:'ack',action:m.type,ratioRevision:3};
            queueMicrotask(()=>{deliver(receipt);deliver(receipt)});
          };
          window.resized={...scope,...record,type:'ack',action:'resize_window',seq,leaseId,
            appKey:data.appKey,ratioSavable:true,ratioResizable:true,ratioPrefs:{},ratioRevision:2,
            ...(flagged?{leaseRevoked:true}:{})};
          deliver(resized);deliver(resized);
        }""",[flagged,catalog])
        assert p.evaluate("denials.length")==int(not flagged), 'save sent on a retired lease'
        assert not p.evaluate('!!island.dataset.ratio || writes.length')
        if flagged:
            # A long capture restart must not expire an unsent transaction.
            p.wait_for_timeout(6100)
        p.evaluate("()=>feedFrame(43)")
        p.wait_for_function("()=>commands.some(m=>m.type==='acquire'&&m.frameId===43)")
        p.evaluate("""()=>{
          const claim=commands.findLast(m=>m.type==='acquire');
          deliver({...data,...claim,type:'acquired',revision:3,leaseId:'renewed',state:'CONTROLLING',inputAck:'lease-v1'});
        }""")
        p.wait_for_function('()=>writes.length===1')
        p.evaluate("()=>{deliver(resized);if(denials.length)deliver(denials[0])}")
        p.locator('#pick').tap()
        p.wait_for_function("()=>!!window.reread")
        assert p.evaluate('reread.ratioPrefs')=={KEY:dict(w=9,h=14,logicalWidth=810,logicalHeight=1260)}
        assert p.evaluate('writes.length')==1
        p.keyboard.press('Escape');p.wait_for_timeout(520)
        menu()
        expect(p.locator('#ratioTools [data-action=save][aria-label=取消收藏]')).to_have_count(1)
        p.mouse.click(16,40);p.wait_for_timeout(280)
        p.locator('#more').tap()
        p.locator('#control').tap()
        p.wait_for_function("()=>commands.filter(m=>m.type==='end_remote').length===1")
        assert not errors,errors
        row=BytesIO();row.name='row.png';compose(ratio,row)
        return row
    except Exception:
        print('errors',errors,p.evaluate("({island:island.outerHTML.slice(0,450),cmd:commands.slice(-4).map(m=>m.type),screen:document.querySelector('#screen').className})"))
        p.screenshot(path=str(OUTPUT/'failed.png'))
        raise
    finally:
        context.close()


if __name__=='__main__':
    OUT.mkdir(parents=True,exist_ok=True)
    OUTPUT.mkdir(parents=True,exist_ok=True)
    with browser_session(CHROME) as browser:
        for case in ('legacy-revoked','revoked','legacy-stale','stale','seq-only','not-ok','error','lost'):
            rejected_resize(browser,case)
            print('resize recovery passed',case,flush=True)
        for race in ('host','revision','request'):
            delayed_account_status(browser,race)
            print('account ordering passed',race,flush=True)
        small_desktop(browser)
        account_recovery(browser)
        landscape_grips(browser)
        for theme in ('dark','light'):
            connection_and_dock(browser,theme)
        compose([exercise(browser,t) for t in ('dark','light')],OUT/'02-island-ratio-fusion-dark-light.png',vertical=True)
        desktop(browser)
        compose([OUTPUT/f'0{i}-desktop-home-{t}.png' for i,t in enumerate(('light','dark'),1)],OUT/'05-desktop-panel-v015.png')
        captures(browser)
        compose([OUTPUT/'01-appearance-3x4-light-dark.png',OUTPUT/'02-4new-remote-and-reveal.png'],OUT/'06-appearance-12-effects.png',vertical=True)
