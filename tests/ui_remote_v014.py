from ui_remote_v011 import CATALOG, CHROME, browser_session, setup, stage, shot


def notice(page):
    page.evaluate('''() => island.dispatchEvent(new CustomEvent('pillannounce', {
      detail:{kind:'connection',persistent:true,text:'电脑正在操作 · 点击恢复'}
    }))''')
    page.wait_for_timeout(480)


def buffering(browser):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        page.locator('#screen.landing #choices [data-target=editor]').tap()
        page.wait_for_function('()=>!!window.hello')
        page.locator('#stage').evaluate("stage=>stage.setAttribute('data-magnified','')")
        page.wait_for_function("()=>!hint.hidden&&!seamScenery.hidden&&seamScenery.width>0")
        assert page.evaluate("""()=>{
          const s=getComputedStyle(document.querySelector('#stage')), h=getComputedStyle(hint);
          return s.backgroundColor==='rgba(0, 0, 0, 0)'&&h.display!=='none'&&
            h.visibility==='visible'&&h.opacity==='1'&&h.color==='rgb(255, 255, 255)';
        }""")
        page.evaluate("async()=>feed(await records({id:1}))")
        page.wait_for_function("()=>hint.hidden")
        page.locator('#stage').evaluate("stage=>stage.setAttribute('data-magnified','')")
        assert page.evaluate("()=>getComputedStyle(document.querySelector('#stage')).backgroundColor==='rgb(10, 10, 10)'")
        assert not errors, errors
    finally:
        context.close()


def run(browser):
    context, page, errors = setup(browser, 'light', reduced_motion='no-preference')
    try:
        page.wait_for_timeout(500)
        notice(page)
        page.evaluate('''() => {
          const node = island, x = node.style.getPropertyValue('--island-x');
          const y = node.style.getPropertyValue('--island-y');
          window.drift = 0;
          function check(){
            if(node!==document.querySelector('#island') || document.querySelectorAll('#island').length!==1 ||
              node.style.getPropertyValue('--island-x')!==x || node.style.getPropertyValue('--island-y')!==y)
              drift++;
            requestAnimationFrame(check);
          }
          check();
        }''')
        page.locator('#homeSettings').tap()
        page.wait_for_timeout(500)
        shot(page, '01-settings-island-centered.png')
        page.locator('#overlaySheet [data-open=appearanceSheet]').tap()
        page.wait_for_timeout(500)
        shot(page, '02-subpages-island-centered.png')
        for sheet in ('appearanceSheet', 'shortcutSheet', 'accountSheet'):
            if sheet != 'appearanceSheet':
                page.locator(f'#overlaySheet [data-open={sheet}]').tap()
                page.wait_for_timeout(420)
            page.locator(f'#{sheet} [data-back]').first.tap()
            page.wait_for_timeout(420)
        assert page.evaluate('drift') == 0
        assert not errors, errors
    finally:
        context.close()
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        stage(page)
        page.wait_for_timeout(550)
        notice(page)
        page.evaluate('''() => {
          const original=island, left=island.style.getPropertyValue('--island-x'),
            top=island.style.getPropertyValue('--island-y');
          window.remoteDrift=0;
          window.checking=true;
          function check(){
            if(!checking)return;
            if(original!==document.querySelector('#island')||document.querySelectorAll('#island').length!==1||
              island.style.getPropertyValue('--island-x')!==left||
              island.style.getPropertyValue('--island-y')!==top)remoteDrift++;
            requestAnimationFrame(check);
          }
          check();
        }''')
        page.locator('#seamFiles').evaluate('b=>b.click()')
        page.wait_for_selector('#filesSheet.is-shown')
        page.wait_for_timeout(400)
        page.locator('#filesSheet [data-close]').evaluate('b=>b.click()')
        page.wait_for_timeout(450)
        page.locator('#pick').tap()
        page.wait_for_timeout(550)
        edge=page.locator('#filmstripTray .sh-handle').bounding_box()
        x,y=195,edge['y']+4
        page.mouse.move(x,y)
        page.mouse.down()
        page.mouse.move(x,y+25,steps=5)
        page.mouse.move(x,y+8,steps=5)
        page.wait_for_timeout(180)
        page.mouse.up()
        page.wait_for_timeout(400)
        assert page.locator('#filmstripTray.is-shown').count()==1
        assert page.evaluate('()=>{checking=false;return remoteDrift}')==0
        page.evaluate("island.dispatchEvent(new CustomEvent('pillclear',{detail:{key:'connection'}}))")
        page.keyboard.press('Escape')
        page.wait_for_timeout(500)
        page.evaluate("async()=>feed(await records({id:2,shape:[600,1500],color:'#101116'}))")
        page.wait_for_timeout(700)
        page.evaluate('''() => {
          const box=plane.getBoundingClientRect();
          if(box.width>=innerWidth*.8)throw Error('portrait fixture was not shown');
          const ctx=seamScenery.getContext('2d'), orig=ctx.arc;
          window.contacts=[0,0];
          window.settled=0;
          ctx.arc=function(x,y,r,...args){
            // Count only settled snow cores and sliding water beads.
            const contact=this.fillStyle==='#f6fcff'||this.fillStyle==='#eaf5ff';
            if(contact)settled++;
            // Skip the rounded corner shoulders: only the straight vertical walls remain.
            if(contact&&y>box.top+20&&y<box.bottom-6){
              if(Math.abs(x-box.left)<4)contacts[0]++;
              if(Math.abs(x-box.right)<4)contacts[1]++;
            }
            return orig.call(this,x,y,r,...args);
          };
        }''')
        for mode in ('rain','snow'):
            page.evaluate('mode=>{contacts.fill(0);settled=0;document.querySelector(`#ambience [data-value=${mode}]`).click()}',mode)
            page.wait_for_function('()=>settled>0', timeout=8000)
            page.wait_for_timeout(450)
            assert page.evaluate('contacts.every(n=>n===0)'), (mode, page.evaluate('contacts'))
            shot(page, '03-top-contact-rain.png' if mode=='rain' else '03-top-contact-snow.png')
        page.evaluate('async()=>feed(await records({id:3}))')
        page.wait_for_timeout(650)
        page.locator('#keyboard').tap()
        page.wait_for_timeout(500)
        shot(page, '04-composer-copy-before.png')
        x = page.evaluate('pasteComputer.offsetLeft')
        page.locator('#fnKey').tap()
        page.wait_for_timeout(400)
        shot(page, '05-composer-shortcuts-copy-hidden.png')
        assert page.evaluate('pasteComputer.offsetLeft') == x
        assert page.evaluate('getComputedStyle(pasteComputer).opacity') == '0'
        page.locator('#fnKey').tap()
        notice(page)
        shot(page, '06-composer-eyes.png')
        gap = page.evaluate('seamEyes.getBoundingClientRect().top-dynamicPill.getBoundingClientRect().bottom')
        assert gap >= 12, gap
        assert not errors, errors
    finally:
        context.close()


def delayed_switch(browser):
    context, page, errors = setup(browser, 'light')
    try:
        page.evaluate('deliver', {**CATALOG, 'continuity': 'v1'})
        stage(page)
        page.wait_for_timeout(500)
        page.evaluate("deliver({type:'hostNotification',id:'delay',app:'Orca',body:'新消息',windowId:'browser'})")
        page.locator('#dynamicPill').tap()
        page.wait_for_function("()=>commands.some(m=>m.type==='selectTarget')")
        page.evaluate('''() => {
          const request=commands.find(m=>m.type==='selectTarget');
          window.started=performance.now();
          deliver({...request,type:'targetSelected',epoch:12,captureRecovery:true,capture_reset:0});
          deliver({...request,type:'targetStatus',epoch:12,inputPaused:'stale_frame',
            inputReady:false,statusSeq:2,targetState:'ready',generation:12,protection:12});
          window.firstRetry=0;
          new MutationObserver(()=>{
            if(!firstRetry&&dynamicPill.textContent.includes('点此重试')&&!dynamicPill.hidden)
              firstRetry=performance.now()-started;
          }).observe(island,{subtree:true,childList:true,attributes:true});
        }''')
        page.wait_for_timeout(5000)
        assert page.evaluate('!firstRetry && opens>=2')
        page.wait_for_function('()=>firstRetry>0',timeout=10500)
        assert page.evaluate('firstRetry>=11990 && commands.some(m=>m.type==="recoverCapture"&&m.reopen)'), page.evaluate('[firstRetry,commands.map(m=>m.type)]')
        page.evaluate('''() => {
          const request=commands.find(m=>m.type==='selectTarget');
          const latest=commands.findLast(m=>m.type==='recoverCapture'&&m.reopen);
          const error={type:'targetStatus',epoch:12,inputReady:false,statusSeq:3,
            targetState:'window_too_large',generation:12,protection:12};
          deliver({...request,...error});
          if(dynamicPill.textContent.includes('窗口尺寸过大'))throw Error('stale epoch');
          deliver({...latest,...error});
        }''')
        page.wait_for_function("()=>dynamicPill.textContent.includes('窗口尺寸过大') && !dynamicPill.hidden",timeout=1800)
        assert not errors, errors
    finally:
        context.close()


def desktop(browser):
    from build import panel
    page = browser.new_page(viewport=dict(width=360, height=820), device_scale_factor=2,
                            color_scheme='light', reduced_motion='reduce')
    page.set_default_timeout(4000)
    try:
        page.set_content(panel(demo=True).replace('location.search', '"?open=remote&appearance=light"'))
        page.wait_for_selector('.remote-power:enabled')
        page.wait_for_timeout(500)
        assert not page.locator('[data-feature]').count()
        shot(page, '06-desktop-remote-home.png')
        page.emulate_media(reduced_motion='no-preference')
        for action, target in [('preferences','overview'), ('overview','preferences'), ('preferences','overview')]:
            button=page.locator(f'[data-action=remote-{action}]')
            button.focus()
            page.keyboard.press('Enter')
            page.wait_for_timeout(340)
            assert page.evaluate('document.activeElement.dataset.action') == 'remote-'+target, target
        page.wait_for_selector('[data-action=remote-auto-path][aria-checked=true]')
        assert not page.locator('[data-feature=tray]').count()
        shot(page, '06-desktop-remote-settings.png')
        page.click('[data-action=remote-picker]')
        page.wait_for_selector('[data-action=remote-notice-select]:enabled')
        page.wait_for_timeout(350)
        assert page.evaluate('''() => {
          const svg=document.querySelector('[data-action=remote-picker] svg'), box=svg.getBoundingClientRect();
          const row=svg.parentElement.getBoundingClientRect();
          return getComputedStyle(svg).transform==='matrix(0, 1, -1, 0, 0, 0)' &&
            Math.abs(box.top+box.height/2-row.top-row.height/2)<=0.5;
        }''')
        shot(page, '07-desktop-remote-notify-picker.png')
        assert not page.locator('#remote-notice-app').count()
    finally:
        page.close()


if __name__ == '__main__':
    with browser_session(CHROME) as browser:
        buffering(browser)
        run(browser)
        desktop(browser)
        delayed_switch(browser)
