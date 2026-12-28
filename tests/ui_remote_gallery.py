"""Chrome acceptance with an isolated peer and per-file upload receipts."""
import base64
from pathlib import Path
import sys

from playwright.sync_api import expect
from ui_remote_composer import DRAFT, notify
from ui_remote_item211 import CATALOG, browser_session, fixture_icon, montage, setup, shoot, stage


def screen(page, folder, name, theme):
    assert page.evaluate('[innerWidth,innerHeight,devicePixelRatio]') == [390,844,2]
    if folder:
        page.screenshot(path=folder / f'{name}-{theme}.png')


def gallery(browser, folder, theme):
    mode = 'snow' if theme == 'light' else 'rain'
    ctx, page, errors = setup(browser, theme, reduced_motion='no-preference', appearance=theme)
    try:
        page.evaluate("""mode=>{
          window.weatherPoints=[];
          const ctx=CanvasRenderingContext2D.prototype,key=mode==='snow'?'arc':'moveTo',orig=ctx[key];
          ctx[key]=function(x,y,...rest){
            if(this.canvas.id==='seamScenery'&&weatherPoints.length<40000){
              const p=new DOMPoint(x,y).matrixTransform(this.getTransform());
              weatherPoints.push([p.x*this.canvas.clientWidth/this.canvas.width,p.y*this.canvas.clientHeight/this.canvas.height]);
            }
            return orig.call(this,x,y,...rest)
          }
        }""",mode)
        page.locator('#homeSettings').tap()
        page.locator('#ambienceToggle').tap()
        page.locator(f'#ambience [data-value={mode}]').tap()
        page.locator('#overlaySheet [data-back]').tap()
        expect(page.locator('#overlaySheet')).to_be_hidden()
        current,other = CATALOG['status']['accounts']
        current = dict(current, name='日常工作',plan='Pro')
        others = [dict(other,name='科研项目'),dict(other,id='3',name='备用账号')]
        state = dict(CATALOG['status'],current=current,accounts=[current,*others],autoNextId=other['id'],
                     desktopControls=dict(autoRelay=True,notifications=True),
                     resume=dict(enabled=True,autoRelay=True,latest=dict(label='已完成',done=2,waiting=0,blocked=0,failed=0)))
        page.route('**/v2/status', lambda route: route.fulfill(json=state,headers={'X-NX':'2'}))
        def toggle(route):
            request=route.request
            assert request.method=='POST' and request.headers.get('x-nx-csrf')
            value=request.post_data_json
            assert set(value)=={'enabled'} and type(value['enabled']) is bool
            key={'auto-relay':'autoRelay','notifications':'notifications','resume':'enabled'}[request.url.split('/')[-2]]
            if key!='enabled':
                state['desktopControls'][key]=value['enabled']
            if key!='notifications':
                state['resume'][key]=value['enabled']
            route.fulfill(json=dict(ok=True,**value),headers={'X-NX':'2'})
        page.route('**/v2/*/toggle',toggle)
        catalog = dict(CATALOG,hostName='MateBook GT14',continuity='v1',status=state)
        catalog['windows']=[dict(CATALOG['windows'][0],iconPngHd=fixture_icon('orca').split(',')[1]),*CATALOG['windows'][1:]]
        page.evaluate('deliver',catalog)
        stage(page)
        page.evaluate("""()=>{
          let id=1; window.clockFeed=setInterval(async()=>feed(await records({id:++id})),450);
        }""")
        page.wait_for_timeout(600)
        page.locator('#split').press('Home')
        page.wait_for_timeout(550)
        page.evaluate('weatherPoints.length=0')
        page.wait_for_timeout(400)
        sky = page.evaluate("""()=>{
          const v=stage.getBoundingClientRect(),pts=weatherPoints.filter(([x,y])=>y>0&&y<v.bottom-10);
          return [pts.filter(([x])=>x<v.left-2).length,pts.filter(([x])=>x>v.right+2).length,
                  v.toJSON(),weatherPoints.length]
        }""")
        assert min(sky[:2])>5,sky
        print(mode,'particles left and right above video bottom',sky[:2])
        page.evaluate("document.activeElement.blur()")
        screen(page,folder,'01-normal',theme)
        page.locator('#seamKeys').tap()
        expect(page.locator('#quickBar')).to_be_visible()
        assert page.locator('#quickBar').evaluate('e=>e.scrollWidth>e.clientWidth&&e.offsetHeight<=40')
        page.wait_for_timeout(380)
        insets=page.evaluate("""()=>{
          const inset=key=>{
            const range=document.createRange();
            range.selectNodeContents(key);
            const text=range.getBoundingClientRect(), box=key.getBoundingClientRect();
            return [text.left-box.left,box.right-text.right];
          };
          const esc=document.querySelector('#keys .quick-cap');
          return [inset(selectAll),inset(esc),quickBar.getBoundingClientRect().right-esc.getBoundingClientRect().right];
        }""")
        gap=page.evaluate("""()=>{
          const center=el=>{const r=el.getBoundingClientRect();return r.top+r.height/2};
          return [center(seamKeys)-center(seamMouth),center(seamFiles)-center(seamMouth),
                  quickBar.getBoundingClientRect().top-seamKeys.getBoundingClientRect().bottom];
        }""")
        print(theme,'tool offsets and shortcut clearance',gap)
        assert all(18<=v<=22 for v in gap[:2]) and 6<=gap[2]<=12,gap
        screen(page,folder,'09-shortcuts',theme)
        page.locator('#trackpad').tap()
        expect(page.locator('#quickBar')).to_be_hidden()
        assert not page.evaluate("commands.some(m=>m.type==='tap')")
        page.locator('#more').tap()
        page.wait_for_timeout(450)
        expect(page.locator('#full,#privacyMode,#privacyCurtain')).to_have_count(0)
        screen(page,folder,'05-settings',theme)
        page.locator('#overlaySheet [data-open=accountSheet]').tap()
        page.wait_for_timeout(550)
        expect(page.locator('#panel')).to_contain_text('日常工作')
        expect(page.locator('#panel')).to_contain_text('完成 2')
        options=page.locator('#panel .relay-options')
        rows=options.get_by_role('switch')
        expect(rows).to_have_text(['自动接力','任务接续','电脑通知同步到手机'])
        expect(options.locator('.target-sub,.settings-value')).to_have_count(0)
        assert rows.evaluate_all("""a=>a.every(r=>r.offsetHeight===48)&&new Set(a.map(r=>
          r.querySelector('.settings-switch').getBoundingClientRect().right)).size===1""")
        screen(page,folder,'06-accounts',theme)
        for n in range(3):
            row=rows.nth(n)
            for after in ('false','true'):
                with page.expect_response('**/v2/status'):
                    row.tap()
                expect(row).to_have_attribute('aria-checked',after)
                expect(row).to_be_enabled()
        for sheet in ('accountSheet','overlaySheet'):
            page.locator('#'+sheet+' [data-back]').tap()
            page.wait_for_timeout(420)
        page.locator('#keyboard').tap()
        field=page.locator('#systemText')
        field.fill(DRAFT)
        page.wait_for_timeout(500)
        notify(page)
        page.wait_for_timeout(440)
        expect(field).to_be_focused()
        assert page.locator('#seamFiles').is_hidden()
        screen(page,folder,'02-composer-clean',theme)
        page.locator('#dynamicPill').dispatch_event('keydown',{'key':'Escape'})
        field.focus()
        page.wait_for_timeout(320)
        uploads,held,names=[],[],{}
        def receive(route):
            req=route.request.post_data_json
            uploads.append(req)
            key=req['id']
            if req['action']=='start':
                names[key]=req['name']
            if req['action']=='chunk' and req['offset']>=49152:
                held.append(route)
                return
            chunk=base64.urlsafe_b64decode(req.get('bytes','')+'===')
            reply=dict(ok=True,received=req.get('offset',0)+len(chunk))
            if req['action']=='finish':
                reply.update(name=names[key],reference='D:\\Inbox\\'+names[key])
            route.fulfill(json=reply,headers={'X-NX':'2'})
        page.route('**/v2/files/upload',receive)
        page.evaluate("""async png=>{
          const dt=new DataTransfer();
          const photo=Uint8Array.from(atob(png.split(',')[1]),c=>c.charCodeAt(0));
          dt.items.add(new File([photo,new Uint8Array(85000)],'设计稿.png',{type:'image/png'}));
          dt.items.add(new File([new Uint8Array(105000)],'研究报告.pdf',{type:'application/pdf'}));
          dt.items.add(new File(['table'],'数据.csv',{type:'text/csv'}));
          systemText.dispatchEvent(new ClipboardEvent('paste',{clipboardData:dt,bubbles:true,cancelable:true}));
        }""",fixture_icon('orca'))
        rings=page.locator('#attachments .cancel-upload')
        expect(rings).to_have_count(3)
        page.wait_for_function("()=>Number(attachments.querySelector('.received').style.strokeDashoffset)<90")
        page.wait_for_timeout(470)
        assert held and len(names)==1
        gaps=page.locator('#attachments .thumb > .ico').evaluate_all("""icons=>icons.map(icon=>{
          const card=icon.closest('.attachment');
          const ring=card.querySelector('.cancel-upload svg:last-child').getBoundingClientRect();
          const name=card.querySelector('.thumb span').getBoundingClientRect();
          return [ring.left-icon.getBoundingClientRect().right,name.top-ring.bottom];
        })""")
        print(theme,'document clearances and shortcut insets',gaps,insets)
        assert len(gaps)==2 and all(dx>=4 and dy>=2 for dx,dy in gaps),gaps
        assert min(insets[0])>=9 and all(abs(a-b)<1 for a,b in zip(*insets[:2])),insets
        assert insets[2]>=6,insets  # Keep Esc legible before the scroll rail fades.
        screen(page,folder,'03-composer-attach-ring',theme)
        expect(page.locator('#fileTotal,#composerStatus')).to_have_count(0)
        page.locator('#files').tap()
        page.wait_for_timeout(500)
        expect(page.locator('#transferList .cancel-upload')).to_have_count(3)
        screen(page,folder,'08-attachment-list',theme)
        page.locator('#transferList .cancel-upload').first.tap()
        expect(rings).to_have_count(2)
        page.wait_for_function("()=>Number(attachments.querySelector('.received').style.strokeDashoffset)<90")
        assert len(names)==2 and any(r['action']=='cancel' and r['id']==next(iter(names)) for r in uploads)
        page.locator('#filesSheet [data-close]').evaluate('e=>e.click()')
        page.wait_for_timeout(400)
        expect(field).to_have_value(DRAFT)
        field.focus()
        expect(rings.first).to_be_visible()
        rings.first.tap()
        expect(rings).to_have_count(0)
        payload=page.wait_for_function("()=>commands.find(m=>m.type==='text')").json_value()
        assert payload['value']=='"D:\\Inbox\\数据.csv" '
        page.evaluate('m=>deliver({...m,type:"ack"})',payload)
        for route in held:
            route.abort()
        assert [r['action'] for r in uploads].count('finish')==1
        expect(field).to_have_value(DRAFT)
        page.locator('#trackpad').tap()
        page.wait_for_timeout(500)
        page.locator('#seamFiles').tap()
        expect(page.locator('#transferList .file-entry')).to_have_count(1)
        page.locator('#filesSheet [data-close]').evaluate('e=>e.click()')
        page.wait_for_timeout(450)
        page.evaluate("""()=>deliver({type:'targetStatus',targetState:'local_input',windowId:'editor',
          media_epoch:hello.media_epoch,epoch:11,generation:11,protection:11,hostInstanceId:'desktop',
          inputReady:false,inputPaused:'local_input',statusSeq:2})""")
        expect(page.locator('#dynamicPill')).to_contain_text('电脑正在操作')
        page.wait_for_timeout(460)
        screen(page,folder,'04-pc-busy-readonly',theme)
        assert not errors,errors
    finally:
        ctx.close()


def peel(browser,folder):
    ctx,page,errors=setup(browser,'dark',reduced_motion='no-preference')
    try:
        page.evaluate('deliver',dict(CATALOG,continuity='v1'))
        stage(page)
        page.locator('#keyboard').tap()
        page.locator('#systemText').fill(DRAFT)
        page.wait_for_timeout(460)
        page.evaluate("""()=>{
          window.framesToSample=[];
          const animate=Element.prototype.animate;
          Element.prototype.animate=function(...args){
            const a=animate.apply(this,args);
            if(this===island||this.classList.contains('switch-symbol')){
              a.pause();framesToSample.push(a);
            }
            return a;
          };
        }""")
        notify(page)
        images=[]
        def capture(t):
            page.evaluate('t=>framesToSample.forEach(a=>a.currentTime=t)',t)
            expect(page.locator('#systemText')).to_be_focused()
            expect(page.locator('.switch-hand')).to_be_hidden()
            images.append(shoot(page).crop((0,0,780,950)))
        for t in (0,40,100,210,319):
            capture(t)
        page.evaluate('framesToSample.splice(0).forEach(a=>a.finish())')
        page.locator('#dynamicPill').tap()
        assert page.evaluate('framesToSample.length')==2
        for t in (0,68,142,220,334):
            capture(t)
        if folder:
            montage(images,folder/'07-composer-pill-peel-frames.png',5)
        assert not errors,errors
    finally:
        ctx.close()


if __name__=='__main__':
    folder=Path(sys.argv[2]) if len(sys.argv)>2 else None
    if folder:
        folder.mkdir(parents=True,exist_ok=True)
    with browser_session(sys.argv[1]) as browser:
        for theme in ('light','dark'):
            gallery(browser,folder,theme)
        peel(browser,folder)
