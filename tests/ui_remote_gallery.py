"""Chrome acceptance with an isolated peer and per-file upload receipts."""
import base64
import os
from pathlib import Path
import sys

from playwright.sync_api import expect
from character_probe import hold_next_switch, seek
from ui_remote_composer import DRAFT, notify
from ui_remote_item211 import BUILD, CATALOG, browser_session, fixture_icon, montage, setup, shoot, stage


def screen(page, folder, name, theme):
    assert page.evaluate('[innerWidth,innerHeight,devicePixelRatio]') == [390,844,2]
    if folder:
        page.screenshot(path=folder / f'{name}-{theme}.png')


def resume_states(browser):
    ctx,page,errors=setup(browser,'light')
    try:
        page.evaluate("""async build=>{
          const {render}=await import('/assets/'+build+'/control.js?v='+build);
          window.testSummary=state=>{
            render(state,false,()=>{},()=>{});
            const detail=document.querySelector('#panel details[data-section=resume]');
            detail.open=true;
            return detail.querySelector('.relay-body').textContent;
          };
        }""",BUILD)
        outcomes=[
            ('unresolved','待核实','待核实'),('skipped','已跳过','跳过'),
            ('superseded','已被新输入取代','被取代'),('delegated','已交由 Orca 接力','已委派'),
            ('done','已完成','完成'),('failed','接续失败','失败'),
            ('blocked','未发送','未发送'),('waiting','等待账号','等待'),
        ]
        def show(latest):
            return page.evaluate('testSummary',dict(CATALOG['status'],resume=dict(enabled=True,latest=latest)))
        assert '暂无接续记录' in show(None)
        for key,label,count in outcomes:
            value=show(dict(label=label,note='private',**{key:2}))
            assert label in value and count+' 2' in value and 'private' not in value,(key,value)
            assert ('已完成' in value)==(key=='done'),value
        mixed={key:n for n,(key,_,_) in enumerate(outcomes,1)}
        value=show(dict(label='正在接续',**mixed))
        for key,_,count in outcomes:
            assert count+' '+str(mixed[key]) in value,value
        assert not errors,errors
        print('Resume summary: empty, 8 individual outcomes and mixed counts passed')
    finally:
        ctx.close()


def gallery_photos():
    # Test runners may supply two local JPEGs for the full-bleed photo previews.
    paths=os.environ.get('NX_GALLERY_PHOTOS','').split(os.pathsep)
    if len(paths)==2:
        return ['data:image/jpeg;base64,'+base64.b64encode(Path(path).read_bytes()).decode() for path in paths]
    return [fixture_icon('orca'),fixture_icon('flclash')]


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
        page.locator('[data-open=appearanceSheet]').tap()
        page.locator(f'#ambience [data-value={mode}]').tap()
        page.locator('#appearanceSheet [data-back]').tap()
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
        assert page.locator('#keys .quick-cap').first.evaluate("""key=>{
          const s=getComputedStyle(key,'::before'),ratio=parseFloat(s.borderRadius)/parseFloat(s.height);
          return ratio>=.28&&ratio<=.32;
        }""")
        screen(page,folder,'09-shortcuts',theme)
        page.locator('#trackpad').tap()
        expect(page.locator('#quickBar')).to_be_hidden()
        assert not page.evaluate("commands.some(m=>m.type==='tap')")
        page.locator('#more').tap()
        page.wait_for_timeout(450)
        expect(page.locator('#full,#privacyMode,#privacyCurtain')).to_have_count(0)
        expect(page.locator('#accountBadge')).to_have_text('日常工作')
        expect(page.locator('#routeBadge')).to_have_text('局域网')
        expect(page.locator('#overlaySheet .settings-list > .settings-row')).to_have_count(5)
        screen(page,folder,'05-settings',theme)

        def check_options(selector,labels):
            options=page.locator(selector)
            rows=options.get_by_role('switch')
            expect(rows).to_have_text(labels)
            expect(options.locator('.target-sub,.settings-value')).to_have_count(0)
            assert rows.evaluate_all("""a=>a.every(r=>r.offsetHeight===48)&&new Set(a.map(r=>
              r.querySelector('.settings-switch').getBoundingClientRect().right)).size===1""")
            for n in range(len(labels)):
                row=rows.nth(n)
                for after in ('false','true'):
                    with page.expect_response('**/v2/status'):
                        row.tap()
                    expect(row).to_have_attribute('aria-checked',after)
                    expect(row).to_be_enabled()

        page.locator('#overlaySheet [data-open=accountSheet]').tap()
        page.wait_for_timeout(550)
        expect(page.locator('#accountTitle')).to_have_text('账号接力')
        expect(page.locator('#panel')).to_contain_text('日常工作')
        expect(page.locator('#accountSheet [data-close],#panel .btn-refresh')).to_have_count(0)
        with page.expect_response('**/v2/status'):
            page.locator('#accountRefresh').tap()
        expect(page.locator('#accountRefresh')).to_be_enabled()
        groups=page.locator('#panel > .account-group')
        expect(groups).to_have_count(2)
        assert groups.evaluate_all('nodes=>nodes.every(e=>getComputedStyle(e).borderLeftWidth==="0px")')
        assert page.locator('#panel summary').evaluate_all('nodes=>nodes.every(e=>+getComputedStyle(e).fontWeight<=500)')
        assert page.locator('#panel').evaluate("""panel=>[...panel.querySelectorAll(
          '.acct-title,.relay-next,[data-section=accounts],#settingsAutoRelay,#settingsResume,[data-section=resume]'
        )].map(e=>e.id||e.dataset.section||e.className)""")==[
            'acct-title','pool-item relay-next','accounts','settingsAutoRelay','settingsResume','resume']
        expect(page.locator('#panel .account-group > details > summary')).to_have_text(['更多账号（1）','接续记录'])
        expect(page.locator('#panel details[open],#accountSheet #scan,#accountSheet #permission')).to_have_count(0)
        screen(page,folder,'06-accounts',theme)
        more=page.locator('#panel [data-section=accounts]')
        more.locator('summary').tap()
        more.locator('.btn-sw').tap()
        expect(more.locator('.confirm-bar')).to_contain_text('备用账号')
        more.locator('.btn-cfm-cancel').tap()
        more.locator('summary').tap()
        page.locator('#panel [data-section=resume] summary').tap()
        expect(page.locator('#panel [data-section=resume] .relay-body')).to_be_visible()
        expect(page.locator('#panel [data-section=resume]')).to_contain_text('完成 2')
        check_options('#panel .relay-options',['自动接力','任务接续'])
        page.locator('#accountSheet [data-back]').tap()
        page.wait_for_timeout(420)
        page.evaluate("""()=>{
          const id='L'.repeat(22),path='/h/'+id+'/'+'B'.repeat(22)+'/';
          localStorage.setItem('nx-desktop:'+id,path);
          localStorage.setItem('nx-key:'+location.origin+path,'M'.repeat(43));
          localStorage.setItem('nx-computer-name:'+id,'Lab Workstation');
          localStorage.setItem('nx-desktop:'+'Q'.repeat(22),'//invalid.example/');
          localStorage.setItem('nx-desktop:'+'R'.repeat(22),path);
          localStorage.setItem('nx-desktop:'+'S'.repeat(22),path.replace(id,'S'.repeat(22)));
        }""")
        page.locator('#overlaySheet [data-open=connectionSheet]').tap()
        page.wait_for_timeout(550)
        expect(page.locator('#connectionTitle')).to_have_text('电脑与连接')
        expect(page.locator('#connectionSheet #hubTitle')).to_have_text('MateBook GT14')
        expect(page.locator('#connectionSheet #permission')).to_be_visible()
        expect(page.locator('#connectionSheet #link')).to_have_text('局域网')
        expect(page.locator('#connectionSheet #scan')).to_be_visible()
        expect(page.locator('#currentComputer[aria-current=true] #permission')).to_have_text('可控制')
        expect(page.locator('#otherComputers .paired-row')).to_have_count(1)
        expect(page.locator('#otherComputers strong')).to_have_text('Lab Workstation')
        assert page.locator('#connectionSheet :is(.connection-line,.settings-row) > .ico:first-child').evaluate_all(
            """icons=>icons.length===5&&new Set(icons.map(i=>i.getBoundingClientRect().left)).size===1""")
        screen(page,folder,'10-device-connection',theme)
        page.once('dialog',lambda dialog:dialog.dismiss())
        page.locator('#otherComputers .icon-button').tap()
        expect(page.locator('#otherComputers .paired-row')).to_have_count(1)
        check_options('#connectionControls',['电脑通知同步到手机'])
        for sheet in ('connectionSheet','overlaySheet'):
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
            key=req['id']
            uploads.append((key,req['action']))
            if req['action']=='start':
                names[key]=req['name']
            if req['action']=='chunk' and req['offset']>=49152 and names[key]=='数据.csv':
                held.append(route)
                return
            if req['action']=='finish' and names[key]=='湖畔.jpg':
                held.append(route)
                return
            chunk=base64.urlsafe_b64decode(req.get('bytes','')+'===')
            reply=dict(ok=True,received=req.get('offset',0)+len(chunk))
            if req['action']=='finish':
                reply.update(name=names[key],reference='D:\\Inbox\\'+names[key])
            route.fulfill(json=reply,headers={'X-NX':'2'})
        page.route('**/v2/files/upload',receive)
        page.evaluate("""photos=>{
          const dt=new DataTransfer();
          function photo(data,name){
            const bytes=Uint8Array.from(atob(data.split(',')[1]),c=>c.charCodeAt(0));
            return new File([bytes],name,{type:data.slice(5,data.indexOf(';'))});
          }
          dt.items.add(photo(photos[0],'山谷.jpg'));
          dt.items.add(new File([new Uint8Array(12000)],'报告.pdf',{type:'application/pdf'}));
          dt.items.add(new File([new Uint8Array(105000)],'数据.csv',{type:'text/csv'}));
          dt.items.add(photo(photos[1],'湖畔.jpg'));
          systemText.dispatchEvent(new ClipboardEvent('paste',{clipboardData:dt,bubbles:true,cancelable:true}));
        }""",gallery_photos())
        for i,name in enumerate(['山谷.jpg','报告.pdf']):
            payload=page.wait_for_function("i=>commands.filter(m=>m.type==='text')[i]",arg=i).json_value()
            assert payload['value']=='"D:\\Inbox\\'+name+'" '
            page.evaluate('m=>deliver({...m,type:"ack"})',payload)
        rings=page.locator('#attachments .cancel-upload:not(:disabled)')
        expect(page.locator('#attachments .complete .remove-receipt')).to_have_count(2)
        expect(rings).to_have_count(2)
        page.wait_for_function("()=>Number(attachments.querySelector('.attachment:not(.complete) .received').style.strokeDashoffset)<90")
        page.wait_for_timeout(200)
        assert held and len(names)==3
        metrics=page.locator('#attachments .attachment').evaluate_all("""cards=>cards.map(card=>{
          const thumb=card.querySelector('.thumb'),r=thumb.getBoundingClientRect();
          const center=el=>{
            const a=el.getBoundingClientRect();
            return Math.hypot(a.left+a.width/2-r.left-r.width/2,a.top+a.height/2-r.top-r.height/2);
          };
          const ring=card.querySelector('.cancel-upload svg:last-child'),remove=card.querySelector('.remove-receipt .ico');
          const icon=thumb.querySelector('.ico'),name=thumb.querySelector('span'),photo=thumb.querySelector('canvas');
          const rect=remove?.getBoundingClientRect(),label=name.getBoundingClientRect();
          return {size:[r.width,r.height,parseFloat(getComputedStyle(thumb).borderRadius)],
            photo:photo&&getComputedStyle(photo).objectFit==='cover'&&center(photo)<.1&&
              photo.clientHeight===56&&photo.clientWidth===56&&photo.width===photo.height,
            ready:!!remove&&!ring&&rect.top>=r.top&&rect.right<=r.right&&rect.left>=r.right-18&&
              (!icon||icon.getBoundingClientRect().right<=rect.left),
            ring:ring&&Math.max(center(ring),center(card.querySelector('.cancel-upload .ico'))),
            legible:!icon||name.scrollWidth<=name.clientWidth&&label.bottom<=r.bottom&&
              label.top>=(ring||icon).getBoundingClientRect().bottom};
        })""")
        print(theme,'attachment geometry and shortcut insets',metrics,insets)
        assert len(metrics)==4 and all(m['size']==[56,56,14] and m['legible'] for m in metrics)
        assert metrics[0]['photo'] and metrics[3]['photo']
        assert all(m['ready'] for m in metrics[:2]) and all(m['ring']<=.5 for m in metrics[2:])
        assert min(insets[0])>=9 and all(abs(a-b)<1 for a,b in zip(*insets[:2])),insets
        assert insets[2]>=6,insets
        screen(page,folder,'03-composer-attach-ring',theme)
        expect(page.locator('#fileTotal,#composerStatus')).to_have_count(0)
        page.locator('#files').tap()
        page.wait_for_timeout(500)
        expect(page.locator('#transferList .cancel-upload')).to_have_count(2)
        assert page.locator('#transferList .thumb').evaluate_all("""a=>a.length===4&&a.every(e=>
          e.clientWidth===40&&e.clientHeight===40&&getComputedStyle(e).borderRadius==='10px'&&
          (e.firstChild.tagName!=='CANVAS'||getComputedStyle(e.firstChild).objectFit==='cover'))""")
        assert page.evaluate("""async build=>{
          const {fileIcon}=await import('/assets/'+build+'/icons.js?v='+build);
          const names=['pdf','csv','md','pptx','ZIP','js','bin'];
          const types=names.map(ext=>fileIcon('x.'+ext));
          const tones=types.map(icon=>{
            const e=document.createElement('div');e.className='thumb';e.dataset.kind=icon.dataset.kind;
            e.append(icon);document.body.append(e);
            const color=getComputedStyle(icon).color;
            e.remove();return color;
          });
          return new Set(types.map(e=>e.innerHTML)).size===7 && new Set(tones).size===7 &&
            fileIcon('x.XLSX').dataset.kind==='table' && fileIcon('x.doc').dataset.kind==='document' &&
            fileIcon('x.7z').dataset.kind==='archive' && ['#attachments','#transferList'].every(sel=>
              [...document.querySelectorAll(sel+' .thumb > .ico')].every((e,i)=>
                e.innerHTML===types[sel==='#attachments'?i+1:i].innerHTML&&getComputedStyle(e).color===tones[sel==='#attachments'?i+1:i]));
        }""",BUILD)
        screen(page,folder,'08-attachment-list',theme)
        page.locator('#transferList .cancel-upload').first.tap()
        expect(rings).to_have_count(1)
        page.wait_for_function("()=>Number(attachments.querySelector('.received').style.strokeDashoffset)===0")
        page.wait_for_timeout(200)
        assert len(held)==2 and len(names)==4 and (list(names)[2],'cancel') in uploads
        page.locator('#filesSheet [data-close]').evaluate('e=>e.click()')
        page.wait_for_timeout(400)
        expect(field).to_have_value(DRAFT)
        field.focus()
        rings.first.tap()
        expect(rings).to_have_count(0)
        held[0].abort()
        held[1].fulfill(json=dict(ok=True,name='湖畔.jpg',reference=r'D:\Inbox\湖畔.jpg'),headers={'X-NX':'2'})
        expect(page.locator('#attachments .attachment')).to_have_count(0)
        expect(page.locator('#transferList .file-entry')).to_have_count(2)
        expect(field).to_have_value(DRAFT)
        assert page.evaluate("commands.filter(m=>m.type==='text').length")==2
        page.locator('#trackpad').tap()
        page.wait_for_timeout(500)
        page.locator('#seamFiles').tap()
        expect(page.locator('#transferList .file-entry')).to_have_count(2)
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
    ctx,page,errors=setup(browser,'dark',reduced_motion='no-preference',probe=True)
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
            if(this===island){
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
            expect(page.locator('#characterHands')).to_be_hidden()
            images.append(shoot(page).crop((0,0,780,950)))
        for t in (0,40,100,210,319):
            capture(t)
        page.evaluate('framesToSample.splice(0).forEach(a=>a.finish())')
        hold_next_switch(page)
        page.locator('#dynamicPill').tap()
        page.wait_for_function('()=>heldSwitch')
        assert page.evaluate('framesToSample.length')==1
        for t in (0,68,142,220,334):
            pose=seek(page,t)
            assert pose['mode']=='notify_tap_composer' and not pose['hands']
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
        resume_states(browser)
        for theme in ('light','dark'):
            gallery(browser,folder,theme)
        peel(browser,folder)
