"""Chrome DPR 2 remote control regression checks."""
from ui_remote_v011 import (
    CHROME, OUTPUT, browser_session, setup, stage, select_editor, shot, expect,
    landscape_hand_split, weather_collisions, deadzone_follow, drag_glide, compose,
)


def settings(browser):
    for key, name in [('shortcutSheet', '01-shortcuts-phrases'), ('appearanceSheet', '02-appearance-refined')]:
        context, page, errors = setup(browser, 'light', reduced_motion='no-preference')
        try:
            page.wait_for_timeout(460)
            page.locator('#homeSettings').tap()
            page.wait_for_timeout(390)
            page.evaluate('''() => {
              window.Notification=class {
                static permission='default';
                static async requestPermission(){return this.permission='granted'}
              };
            }''')
            page.locator('#systemNotify').tap()
            expect(page.locator('#systemNotify')).to_have_attribute('aria-checked','true')
            page.locator(f'#overlaySheet [data-open="{key}"]').tap()
            page.wait_for_timeout(500)
            shot(page, name+'.png')
            assert not errors, errors
        finally:
            context.close()


def split_interruption(browser):
    for axis in ('zoom','resize'):
        context,page,errors=setup(browser,'light')
        try:
            stage(page)
            page.wait_for_timeout(500)
            grip=page.locator('#split')
            box=grip.bounding_box()
            x,y=box['x']+box['width']/2,box['y']+box['height']/2
            page.mouse.move(x,y)
            page.mouse.down()
            dx,dy=(45,0) if axis=='zoom' else (0,-35)
            page.mouse.move(x+dx,y+dy)
            expect(page.locator('#work.split-dragging')).to_have_count(1)
            if axis=='zoom':
                assert grip.get_attribute('data-zoom') not in (None,'1.0×')
            page.evaluate("deliver({type:'hostNotification',app:'Orca',id:'pending',body:'新消息',windowId:'editor'})")
            expect(grip).to_have_attribute('data-unread','1')
            expect(page.locator('#dynamicPill')).to_be_hidden()
            page.evaluate("""island.dispatchEvent(new CustomEvent('pillannounce',
              {detail:{kind:'connection',text:'连接中',persistent:true}}))""")
            expect(page.locator('#work.split-dragging')).to_have_count(0)
            before=grip.get_attribute('data-zoom')
            page.mouse.move(x+130,y-90)
            page.mouse.up()
            for key in ['Enter','Home','ArrowUp']:
                grip.dispatch_event('keydown',{'key':key})
            assert grip.get_attribute('data-zoom')==before
            expect(grip).to_have_attribute('aria-valuenow','100')
            assert not errors,errors
        finally:
            context.close()


def controls(browser):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        page.evaluate('''claim=>deliver({...claim,type:'acquired',state:'CONTROLLING',
          revision:1,leaseId:'fixture',inputAck:'lease-v1',resizeWidth:1024,resizeHeight:640})''',select_editor(page))
        page.wait_for_timeout(480)
        arc=page.locator('#resizeArc')
        expect(arc).to_be_visible()
        expect(page.locator('#resizeArcLeft')).to_be_visible()
        path=arc.locator('path')
        expect(path).to_have_css('stroke-linecap','round')
        assert 3.2<=path.evaluate('p=>parseFloat(getComputedStyle(p).strokeWidth)')<=3.5
        assert 14<=path.evaluate('p=>p.getTotalLength()')<=16
        shot(page,'04-zoom-corner-arc.png')
        page.evaluate('async()=>feed(await records({id:2}))')
        page.wait_for_function("()=>commands.some(m=>m.type==='painted'&&m.ack===2)")
        box=arc.bounding_box()
        page.mouse.move(box['x']+25,box['y']+25)
        page.mouse.down()
        page.mouse.move(box['x']-5,box['y']-5,steps=4)
        expect(page.locator('#resizePreview')).to_be_visible()
        page.mouse.up()
        assert page.evaluate("commands.some(m=>m.type==='resize_window'&&m.width<1024)")
        page.evaluate('''() => {
          for(const app of ['Orca','微信','QQ'])
            deliver({type:'hostNotification',app,id:app,body:'收到一条新消息',windowId:'editor'});
        }''')
        page.wait_for_timeout(500)
        expect(page.locator('#split')).to_have_attribute('data-unread','2')
        expect(page.locator('.deck-page').first).to_have_text('1/3')
        shot(page,'05-notice-badge-deck.png')
        page.locator('#trackpad').tap()
        page.wait_for_timeout(480)
        expect(page.locator('#dynamicPill')).to_be_hidden()
        page.locator('#split').tap()
        expect(page.locator('#dynamicPill')).to_be_visible()
        pill=page.locator('#dynamicPill').bounding_box()
        x,y=pill['x']+pill['width']/2,pill['y']+pill['height']/2
        page.mouse.move(x,y)
        page.mouse.down()
        page.mouse.move(x-60,y,steps=4)
        page.mouse.up()
        expect(page.locator('#dynamicPill .deck-page')).to_have_text('2/3')
        page.locator('#keyboard').tap()
        page.wait_for_timeout(480)
        page.locator('#fnKey').focus()
        page.locator('#fnKey').tap()
        assert not page.evaluate('document.activeElement===systemText')
        page.locator('#fnKey').tap()
        page.wait_for_timeout(380)
        expect(page.locator('#seamEyes')).to_be_visible()
        page.evaluate("deliver({type:'hostNotification',id:'4',app:'Orca',body:'任务已完成',windowId:'editor'})")
        page.wait_for_timeout(460)
        shot(page,'06-composer-eyes-liquid.png')
        assert not errors,errors
    finally:
        context.close()


def history(browser):
    context,page,errors=setup(browser,'light')
    try:
        stage(page)
        page.locator('#keyboard').tap()
        names=iter(['项目进展与下阶段工作计划汇总报告（内部讨论修订版）2026年12月29日.pdf','会议记录.docx','数据表.xlsx'])
        def upload(route):
            reply={'ok':True,'received':3}
            if route.request.post_data_json['action']=='finish':
                name=next(names)
                reply.update(name=name,reference='D:\\fixture\\'+name)
            route.fulfill(json=reply,headers={'X-NX':'2'})
        page.route('**/v2/files/upload',upload)
        page.evaluate('''() => {
          const data=new DataTransfer();
          for(const n of ['a','b','c'])data.items.add(new File(['abc'],n+'.pdf'));
          systemText.dispatchEvent(new ClipboardEvent('paste',{clipboardData:data,bubbles:true,cancelable:true}));
        }''')
        # The ordered upload queue advances after each insertion receipt.
        for i in range(3):
            expect(page.locator('#attachments .complete')).to_have_count(i+1)
            msg=page.wait_for_function("i=>commands.filter(m=>m.type==='text')[i]",arg=i).json_value()
            page.evaluate("m=>deliver({...m,type:'ack'})",msg)
        page.locator('#files').tap()
        page.wait_for_timeout(450)
        expect(page.locator('#transferList .file-entry')).to_have_count(3)
        expect(page.locator('#transferList')).to_have_css('border-top-width','1px')
        expect(page.locator('#transferList .file-entry').first).to_have_css('border-top-width','0px')
        page.wait_for_timeout(2600)
        shot(page,'08-attachments-history.png')
        assert page.locator('#transferList .file-entry > span').last.evaluate(
            """n=>{
              const range=document.createRange();range.selectNodeContents(n);
              const lines=[...range.getClientRects()].filter(r=>r.width>0);
              return n.textContent==='项目进展与下阶段工作计划汇总报告（内部讨论修订版）2026年12月29日.pdf'
                &&!n.textContent.includes('…')&&n.textContent.endsWith('.pdf')
                &&getComputedStyle(n).webkitLineClamp==='2'
                &&lines.length>=2&&lines[0].width>=n.clientWidth*.9;
            }""")
        assert page.locator('#transferList .thumb:visible').evaluate_all(
            "a=>a.length===3&&a.every(e=>e.clientWidth===40&&e.clientHeight===40"
            "&&getComputedStyle(e).borderRadius==='10px')")
        page.locator('#transferList button[aria-label^="删除"]').first.tap()
        expect(page.locator('#transferList .file-entry')).to_have_count(2)
        assert not errors,errors
    finally:
        context.close()


def touches(browser):
    context,page,errors=setup(browser,'dark')
    try:
        stage(page)
        page.wait_for_timeout(300)
        page.evaluate('''() => {
          for(const text of ['正在切换账号','文件已上传','电脑正在操作','复制到手机']){
            island.dispatchEvent(new CustomEvent('pillannounce',{detail:{text}}));
            if(dynamicPill.hidden||dynamicPill.textContent!==text)throw Error(text);
          }
          island.dispatchEvent(new CustomEvent('pillclear',{detail:{key:'status'}}));
        }''')
        assert page.locator('#screen [role=status]').count()==1
        assert not page.locator('#screen :is(.toast,.banner,#scanMessage,#fileStatus,#shortcutStatus):visible').count()
        pad=page.locator('#trackpad').bounding_box()
        x,y=pad['x']+pad['width']/2,pad['y']+pad['height']/2
        cdp=context.new_cdp_session(page)
        def touch(kind,*points):
            cdp.send('Input.dispatchTouchEvent',{'type':'touch'+kind,'touchPoints':[
                {'id':i+1,'x':a,'y':b} for i,(a,b) in enumerate(points)]})
        touch('Start',(x-30,y),(x+30,y))
        touch('End')
        page.wait_for_timeout(80)
        assert page.evaluate("commands.some(m=>m.type==='tap'&&m.value==='right')")
        def count(kind):
            return page.evaluate('type=>commands.filter(m=>m.type===type).length',kind)
        touch('Start',(x,y))
        touch('Move',(pad['x']+pad['width']-5,y))
        page.wait_for_timeout(75)
        before=count('move')
        page.wait_for_timeout(150)
        assert count('move')>before
        touch('End')
        page.wait_for_timeout(80)
        before=count('move')
        page.wait_for_timeout(80)
        assert count('move')==before
        rail=page.locator('#edgeWheel').bounding_box()
        rx=rail['x']+rail['width']-21
        touch('Start',(rx,y))
        # B1 extended sustained scrolling to the outer edge of the whole pad.
        bottom=page.evaluate("Math.min(innerHeight,work.getBoundingClientRect().bottom)")
        touch('Move',(rx,bottom-4))
        page.wait_for_timeout(160)
        before=count('wheel')
        page.wait_for_timeout(240)
        assert count('wheel')>before
        touch('End')
        cdp.detach()
        assert not errors,errors
    finally:
        context.close()


if __name__=='__main__':
    with browser_session(CHROME) as browser:
        split_interruption(browser)
        touches(browser)
        settings(browser)
        controls(browser)
        history(browser)
        landscape_hand_split(browser)
        (OUTPUT/'_landscape-hand.png').replace(OUTPUT/'03-landscape-split-hand-stars.png')
        weather_collisions(browser)
        compose([OUTPUT/'_weather-snow.png',OUTPUT/'_weather-rain.png'],OUTPUT/'07-weather-accum-drip.png')
        deadzone_follow(browser)
        drag_glide(browser)
