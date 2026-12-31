"""Headless Chrome regression checks for the live panel with an in-memory bridge."""
import argparse
import sys
import unittest
from pathlib import Path

from playwright.sync_api import expect

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'tools'))
from browser_session import browser_session
from build import panel

BRIDGE = """
let seen = false;
const resume = {id:'fixture',phase:'done',total:4,done:2,unresolved:1,superseded:1};
const items = [
  ['核对周报数据','done','Started','原线程已启动新回合'],
  ['整理日报结果','done','Finished','新回合已完成'],
  ['导出用量明细','unresolved','Reconciling','结果待核实'],
  ['更新对照表','superseded','Superseded','对话已继续']
].map(([title,state,continuation_state,note],i)=>({
  title,state,continuation_state,note,updated_at:Date.now()/1000-i*60,
  open_target:'00000000-0000-4000-8000-00000000000'+i
}));
const remote = {
  enabled:true,reason:'ready',desktop:'connected',pairingReady:true,deviceManagementReady:true,
  preferred_mode:'relay',routes:{wifi:'ready',relay:'ready',tailscale:'unavailable'},
  pair:{mode:'relay',expiresAt:Date.now()/1000+120,url:'https://example.invalid/',qr:NX_DEMO_IMAGES['remote:relay']},
  pending:[{id:'DEMO12Ab3XQ9',ua:'鸿蒙手机',mode:'relay'}],
  devices:[{id:'phone',name:'Mate 80 Pro',browser:'华为浏览器',mode:'wifi',write:false,live:true},
           {id:'pad',name:'iPad Air',browser:'Safari',mode:'relay',write:true,live:false}],
  continuitySettings:{notifications:true,notificationApps:['ChatGPT','Orca'],
    tray:true,trayApps:['Orca']}
};
window.pywebview = {api:{
  get_data:async()=>({...await NXDemo.call('get_data',true),resume:seen?null:resume}),
  quit:async()=>{window.quitRequested=true;return {ok:true};},
  mark_resume_seen:async()=>{seen=true;},
  get_resume_details:async()=>[{...resume,updated_at:Date.now()/1000,items}],
  copy_text:async text=>{window.lastCopy=text;return {ok:true};},
  redeem_relay_invite:async(url,code)=>{window.redeemed=[url,code];return structuredClone(remote);},
  remote_connection:async(action,data)=>{
    if(action!=='status')window.lastRemote={action,data};
    if(action==='discover-tray')return {apps:['Orca','微信','Microsoft Teams','X','X'.repeat(32),'X'.repeat(96)]};
    if(action==='configure-continuity'){
      if(window.failSave)return {...remote,error:'无法保存远控设置'};
      if(window.delaySave)await new Promise(resolve=>window.releaseSave=resolve);
      remote.continuitySettings=data;
    }
    return structuredClone(remote);
  },
  codex_capability:async()=>({state:'available'}),
  resize_panel:async()=>true, set_panel_focus_guard:async()=>true
}};
window.nxShown();
"""


class PanelChecks(unittest.TestCase):
    def start(self, theme, width=312):
        ctx = self.browser.new_context(viewport={'width': width, 'height': 458},
                                       device_scale_factor=2, locale='zh-CN',
                                       color_scheme=theme, reduced_motion='reduce')
        self.addCleanup(ctx.close)
        p = ctx.new_page()
        p.set_default_timeout(2500)
        errors = []
        p.on('pageerror', lambda e: errors.append(str(e)))
        self.addCleanup(self.assertEqual, errors, [])
        p.set_content(self.html)
        p.evaluate(f'window.NX_PREVIEW_QUERY="?appearance={theme}&material=solid"')
        for name in ('demo-qr-images.js', 'demo-authenticator.js', 'demo.js'):
            p.add_script_tag(path=ROOT / 'src/ui' / name)
        p.add_script_tag(content=BRIDGE)
        expect(p.locator('html')).to_have_attribute('data-appearance', theme)
        expect(p.locator('#home .resume-notice')).to_be_visible()
        return p

    def capture(self, p, name, height=458):
        if self.output:
            p.set_viewport_size({'width': 312, 'height': height})
            p.wait_for_timeout(350)
            p.screenshot(path=self.output / name, animations='disabled')
            p.set_viewport_size({'width': 312, 'height': 458})

    def test_home(self):
        for n, theme in enumerate(('light', 'dark'), 1):
            p = self.start(theme)
            self.capture(p, f'{n:02}-main-{theme}.png')
            phone = p.locator('#home [data-action=remote]')
            expect(phone).not_to_be_focused()
            p.keyboard.press('Tab')
            expect(phone).to_be_focused()
            with self.subTest(theme=theme, issue='P1-1'):
                rows = p.locator('.roster .row')
                rows.nth(-2).focus()
                p.keyboard.press('Tab')
                expect(rows.last).to_be_focused()
                self.assertLessEqual(rows.last.bounding_box()['y'] + rows.last.bounding_box()['height'],
                                     p.locator('.resume-notice').bounding_box()['y'])
                self.assertTrue(p.evaluate("""async()=>{
                  const list=document.querySelector('.roster .account-list');
                  list.scrollTop=list.scrollHeight;
                  await new Promise(requestAnimationFrame);
                  const row=list.querySelector('.row:last-child').getBoundingClientRect();
                  return document.elementFromPoint(row.x+row.width/2,row.y+row.height/2)
                    .closest('[data-action]')?.dataset.action==='detail' &&
                    row.bottom<=document.querySelector('.resume-notice').getBoundingClientRect().top;
                }"""))
                box = rows.last.bounding_box()
                p.mouse.click(box['x'] + box['width']/2, box['y'] + box['height']/2)
                expect(p.locator('#sheet')).to_have_attribute('data-page', 'detail')
                p.keyboard.press('Escape')
            p.locator('.resume-notice').click()
            rows = p.locator('.resume-inline-row')
            expect(rows).to_have_count(4)
            self.capture(p, f'{n+2:02}-resume-detail-{theme}.png')
            with self.subTest(theme=theme, issue='P1-8'):
                self.assertEqual(rows.locator('.resume-inline-result').all_inner_texts(),
                                 ['已完成', '已完成', '待查看', '已跳过'])
                expect(rows.nth(2).locator('.resume-inline-reason')).to_have_text('结果未知')
                reason = rows.last.locator('.resume-inline-reason')
                expect(reason).to_have_text('对话已继续')
                expect(reason).to_have_attribute('title', '对话已继续')
                self.assertTrue(reason.evaluate('e=>e.scrollWidth<=e.clientWidth'))
            p.keyboard.press('Escape')
            p.evaluate("""seen=false;nxShown();items.push({title:'重试样本',state:'blocked',note:'接续条件未满足',
                retry_action:'retry',revision:'example',thread_id:'example'})""")
            p.locator('#home .resume-notice').click()
            retry = p.locator('.resume-inline-retry')
            with self.subTest(theme=theme, issue='P1-2'):
                expect(retry).to_be_visible()
                self.assertTrue(retry.evaluate("""e=>e.scrollWidth<=e.clientWidth &&
                    e.closest('.resume-inline-row').offsetHeight===42 && e.textContent==='重试' &&
                    e.getAttribute('aria-label').includes('重试样本')"""))

    def test_remote(self):
        for n, theme in enumerate(('light', 'dark'), 5):
            p = self.start(theme)
            anchors = p.locator('.roster .account-list, #home .footer')
            rects = 'els=>els.map(e=>[e.offsetTop,e.offsetHeight])'
            before = anchors.evaluate_all(rects)
            p.locator('.status-dismiss').click()
            expect(p.locator('.status-dock')).not_to_be_visible()
            self.assertEqual(anchors.evaluate_all(rects), before)
            p.locator('#home [data-action=remote]').click()
            expect(p.locator('.remote-confirmation')).to_be_visible()
            self.assertTrue(p.locator('.remote-qr-overlay').evaluate('''overlay=>{
                const card=getComputedStyle(overlay.parentElement), layer=getComputedStyle(overlay);
                return card.borderRadius===layer.borderRadius && card.cornerShape===layer.cornerShape;
            }'''))
            self.capture(p, f'{n:02}-remote-{theme}.png', 730)
            with self.subTest(theme=theme, issue='P1-3'):
                self.assertTrue(p.locator('.remote-decisions button').evaluate_all("""buttons=>{
                  const [a,b]=buttons.map(e=>e.getBoundingClientRect());
                  return buttons.length===2 && a.top===b.top &&
                    buttons.every(e=>e.scrollWidth<=e.clientWidth) &&
                    buttons[0].textContent==='拒绝' && buttons[1].textContent==='允许';
                }"""))
                expect(p.locator('.remote-device')).to_have_count(1)
                expect(p.locator('.remote-device').last).to_contain_text('Safari · 云中继')
                expect(p.locator('.remote-time-left svg')).to_have_attribute('viewBox', '0 0 18 18')
                self.assertEqual(p.locator('.remote-qr-card').bounding_box()['height'], 176)
                devices = p.locator('.remote-device-list')
                before = devices.bounding_box()
                p.evaluate('remote.pending=[]')
                expect(p.locator('.remote-confirmation')).not_to_be_visible()
                self.assertEqual(devices.bounding_box(), before)
            p.locator('[data-action=remote-preferences]').click()
            expect(p.locator('[data-feature=tray]')).to_have_count(0)
            with self.subTest(theme=theme, issue='P1-9'):
                self.assertTrue(p.locator('.toggle-line .switch').evaluate_all("""nodes=>
                    nodes.length===2 && nodes.every(e=>e.matches('.switch[role=switch][aria-checked]')) &&
                    new Set(nodes.map(e=>e.getBoundingClientRect().right)).size===1"""))
            with self.subTest(theme=theme, issue='P1-6'):
                expect(p.locator('[data-feature=elevated]')).to_have_count(0)
                p.locator('[data-action=remote-overview]').click()
                power = p.locator('.sheet-head [data-action=remote-toggle]')
                power.click()
                expect(p.locator('.inline-confirm [data-action=remote-cancel]')).to_be_focused()
                p.keyboard.press('Escape')
                expect(power).to_be_focused()
                expect(p.locator('.inline-confirm')).not_to_be_visible()

    def check_copy(self, button, label):
        expect(button).to_have_attribute('title', label)
        expect(button).to_have_attribute('aria-label', label)
        expect(button).to_have_text('')
        self.assertTrue(button.evaluate("""b=>{
            const svg=b.querySelector(':scope > svg');
            return b.matches('.tool.control--small.control--icon') && b.offsetWidth===32 && b.offsetHeight===32
                && svg.getBoundingClientRect().width===19 && svg.outerHTML===NXComponents.icon('copy');
        }"""))
        button.click()
        expect(button).to_have_attribute('data-feedback-tone', 'success')
        overlay=button.locator('.control-feedback')
        expect(overlay).to_be_visible()
        self.assertTrue(overlay.evaluate("e=>e.innerHTML===NXComponents.icon('check')"))

    def test_relay_error_registration(self):
        p = self.start('dark')
        p.evaluate("""()=>{
            remote.pending=[]; remote.pair=null; remote.routes.relay='relay_offline';
            remote.relay_url='https://relay.example.com'; remote.registration='{"fixture":"registration"}';
        }""")
        p.locator('.status-dismiss').click()
        p.locator('#home [data-action=remote]').click()
        button=p.locator('[data-action=remote-registration]')
        self.check_copy(button,'复制电脑登记信息')
        self.assertEqual(p.evaluate('lastCopy'),'{"fixture":"registration"}')
        expect(button.locator('.control-feedback')).to_have_count(0)
        expect(button).to_have_attribute('aria-label','复制电脑登记信息')
        p.evaluate("window.pywebview.api.copy_text=async()=>({ok:false})")
        button.click()
        expect(button).to_have_attribute('data-feedback-tone','error')
        self.assertTrue(button.locator('.control-feedback').evaluate("e=>e.innerHTML===NXComponents.icon('info')"))

    def test_tab_devices_and_cloud(self):
        for offset, theme in enumerate(('dark','light')):
            p = self.start(theme)
            p.set_viewport_size({'width': 352, 'height': 546})
            p.set_default_timeout(5000)
            p.evaluate("""()=>{
                remote.pending=[];
                remote.pair.url='https://example.invalid/#pair=demo&k=demo';
                remote.relay_url='https://relay.example.com';
                remote.default_relay=remote.using_default=true;
                remote.registration='{"fixture":"registration"}';
                Object.assign(remote.devices[0],{name:'90pro',mode:'relay',bound_routes:['cloud','lan'],
                  active_grant:'first',active_route:'lan',active_transport:'webrtc',grants:[
                    {id:'first',browser:'华为浏览器',route:'cloud',write:true},
                    {id:'second',browser:'Chrome',route:'lan',write:false,ledger:true}]});
                Object.assign(remote.devices[1],{name:'iPhone',bound_routes:['cloud']});
            }""")
            def click(action):
                p.locator('[data-action="'+action+'"]').first.click()

            def shot(index, name):
                if not getattr(self, 'redesign', None):
                    return
                p.mouse.move(0, 0)
                p.wait_for_timeout(350)
                assert p.locator('.sheet-body').evaluate('n=>n.scrollWidth<=n.clientWidth')
                p.screenshot(path=self.redesign / f'{index+offset:02}-{name}-{theme}.png')

            p.locator('.status-dismiss').click()
            click('remote')
            expect(p.locator('.remote-identity strong').first).to_have_text('90pro')
            expect(p.locator('.remote-identity small').first).to_have_text('华为浏览器 · 局域网直连')
            expect(p.locator('.remote-identity small').last).to_have_text('Safari · 云中继')
            expect(p.locator('.remote-live')).to_have_count(1)
            expect(p.locator('.remote-device-actions button')).to_have_count(4)
            expect(p.locator('.device-details')).to_have_count(0)
            self.assertTrue(p.locator('.remote-identity small').evaluate_all(
                'nodes=>nodes.every(n=>n.offsetHeight<=Math.ceil(parseFloat(getComputedStyle(n).lineHeight)))'))
            shot(1,'remote-devices')
            p.locator('[data-action=remote-revoke]').last.click()
            expect(p.locator('.remote-device .inline-confirm')).to_have_text('取消确认移除')
            expect(p.locator('dialog[open]')).to_have_count(0)
            click('remote-cancel')
            expect(p.locator('[data-action=remote-manage],.device-details')).to_have_count(0)
            def switch(mode, names):
                p.locator(f'[data-action=remote-mode][data-value={mode}]').click()
                expect(p.locator('.remote-identity strong')).to_have_text(names)
                expect(p.locator('#remote-devices-title span')).to_have_text(f'{len(names)} 台')
            switch('wifi', ['90pro'])
            self.assertEqual(p.evaluate('lastRemote.data'), {'mode':'wifi'})
            expect(p.locator('.remote-identity small')).to_have_text('Chrome · 局域网')
            expect(p.locator('.remote-live')).to_have_count(0)
            click('remote-revoke')
            switch('tailscale', [])
            expect(p.locator('.remote-empty')).to_be_visible()
            switch('wifi', ['90pro'])
            expect(p.locator('[data-action=remote-confirm]')).to_have_count(0)
            click('remote-revoke')
            click('remote-confirm')
            self.assertEqual(p.evaluate('lastRemote'), {'action':'revoke','data':{'deviceId':'phone','mode':'wifi'}})
            p.evaluate("remote.pending=[{id:'request',mode:'wifi',ua:'Android',browser:'Chrome'}]")
            expect(p.locator('.remote-confirmation button')).to_have_text(['拒绝','允许'])
            expect(p.locator('.remote-confirmation select,.remote-targets,[data-target]')).to_have_count(0)
            expect(p.locator('#remote-permissions')).to_be_visible()
            click('remote-allow')
            self.assertEqual(p.evaluate('lastRemote.data'), {'id':'request'})
            p.evaluate('remote.pending=[]')
            switch('relay', ['90pro','iPhone'])
            click('remote-preferences')
            expect(p.locator('.connection-lane')).to_have_count(3)
            p.locator('.status-notification').wait_for(state='hidden',timeout=6500)
            shot(3,'remote-settings')
            click('connection-relay')
            expect(p.locator('[data-connection=url]')).to_have_value('https://relay.example.com')
            p.locator('[data-value=disclosure]').click()
            p.set_viewport_size({'width':352,'height':770})
            shot(5,'cloud-relay')
            expect(p.locator('.connection-page button.tool.control--icon')).to_have_count(5)
            expect(p.get_by_role('button',name='复制',exact=True)).to_have_count(0)
            self.check_copy(p.locator('[data-value=copy]'),'复制电脑登记信息')
            self.assertEqual(p.evaluate('lastCopy'),'{"fixture":"registration"}')
            self.check_copy(p.locator('[data-value=prompt]'),'复制 AI 部署提示词')
            prompt=p.evaluate('lastCopy')
            self.assertTrue(prompt.startswith('请在我授权的 Linux'))
            self.assertTrue(prompt.endswith('最后提醒我在桌面扫码批准。'))
            self.assertNotIn('#pair=',prompt)
            for keyword in ('{"fixture":"registration"}','/v2/invite/redeem','X-NX-Client-IP',
                            'SIGHUP','invite.mjs','/healthz','tools/nx-relay/install.sh'):
                self.assertIn(keyword,prompt)
            expect(p.locator('.relay-command')).to_have_count(3)
            labels=('复制安装命令','复制重载命令','复制健康检查命令')
            for block,label in zip(p.locator('.relay-command').all(),labels):
                self.assertTrue(block.locator('code').evaluate("""e=>{
                    const s=getComputedStyle(e);
                    return s.whiteSpace==='nowrap' && s.textOverflow==='ellipsis' && s.overflow==='hidden'
                      && e.parentElement.scrollWidth<=e.parentElement.clientWidth;
                }"""))
                self.check_copy(block.locator('button'),label)
                self.assertEqual(p.evaluate('lastCopy'),block.locator('code').inner_text())
                self.assertIn(p.evaluate('lastCopy'),prompt)
            expect(p.locator('.relay-heading [data-value=reset]')).to_have_text('清除')
            height=p.locator('.relay-main').bounding_box()['height']
            p.locator('[data-value=reset]').click()
            expect(p.locator('.relay-heading .inline-confirm')).to_contain_text('确认清除')
            self.assertEqual(height,p.locator('.relay-main').bounding_box()['height'])
            p.locator('[data-value=cancel]').click()
            p.fill('[data-connection=url]','https://other.example.com')
            p.fill('#connection-code','EXAMPLE')
            p.locator('[data-value=redeem]').click()
            expect(p.locator('.inline-confirm')).to_contain_text('确认替换')
            self.assertFalse(p.evaluate('!!window.redeemed'))
            click('back')
            expect(p.locator('.connection-lanes')).to_be_visible()
            expect(p.locator('dialog')).to_have_count(0)
            click('connection-relay')
            p.fill('[data-connection=url]','https://other.example.com')
            p.fill('#connection-code','EXAMPLE')
            p.locator('[data-value=redeem]').click()
            p.locator('[data-value=confirm]').click()
            expect(p.locator('.connection-lanes')).to_be_visible()
            self.assertEqual(p.evaluate('window.redeemed'),['https://other.example.com','EXAMPLE'])
            p.set_viewport_size({'width':352,'height':546})
            click('remote-overview')
            click('remote-rename')
            p.fill('#remote-name','90pro')
            click('remote-save')
            expect(p.locator('.status-notification')).to_be_visible()
            self.assertEqual(p.locator('.status-notification').evaluate('n=>getComputedStyle(n).borderRadius'),'16px')
            shot(7,'toast-radius')
            p.evaluate("remote.sharing={id:'first',name:'phone',window:'Orca',control:true}")
            expect(p.locator('.remote-device[data-sharing]')).to_contain_text('华为浏览器 · 局域网直连')
            expect(p.locator('.remote-sharing-text')).to_contain_text('正在操控 Orca')
            expect(p.locator('.remote-device')).to_have_count(2)
            self.assertTrue(p.evaluate("typeof window.nxOpenExit==='undefined'"))

    def test_notification_app_scroll(self):
        from io import BytesIO
        from PIL import Image

        photos = []
        for theme in ('light', 'dark'):
            p = self.start(theme)
            p.evaluate("""remote.continuitySettings.notificationApps=[
                'ChatGPT','Orca','微信','Microsoft Teams','Outlook','OneDrive','Slack','飞书','钉钉']""")
            p.locator('.status-dismiss').click()
            p.locator('#home [data-action=remote]').click()
            p.locator('[data-action=remote-preferences]').click()
            picker = p.locator('[data-action=remote-picker]')
            picker.click()
            expect(picker).to_have_attribute('aria-expanded', 'true')
            choices = p.locator('.remote-app-choices')
            rows = choices.locator('.collection-row')
            expect(rows.nth(8)).to_be_attached()
            card = p.locator('.remote-app-picker')
            card.evaluate("e=>e.scrollIntoView({block:'center'})")
            self.assertEqual(p.evaluate('devicePixelRatio'), 2)
            height = rows.first.bounding_box()['height']
            self.assertEqual(height, 42)
            self.assertEqual(choices.bounding_box()['height'], height * 5)
            self.assertTrue(choices.evaluate("""e=>e.scrollHeight>e.clientHeight &&
                getComputedStyle(e).overflowY==='auto' && e.scrollWidth===e.clientWidth"""))
            self.assertTrue(picker.evaluate("""e=>{
                const b=e.getBoundingClientRect(), s=getComputedStyle(e);
                return b.width===e.parentElement.clientWidth && s.borderBottomLeftRadius==='0px'
                    && s.borderBottomRightRadius==='0px' && [b.left+1,b.right-1].every(x=>
                        document.elementFromPoint(x,b.bottom-2)?.closest('button')===e);
            }"""))
            picker.hover()
            p.wait_for_timeout(300)
            image = Image.open(BytesIO(picker.screenshot())).convert('RGB')
            for x in (2, image.width-3):
                self.assertEqual(image.getpixel((x,image.height-5)), image.getpixel((x,image.height//2)))
            p.mouse.move(2, 2)
            p.wait_for_timeout(300)
            photos.append(Image.open(BytesIO(p.screenshot())).convert('RGB'))
            outer = choices.evaluate("e=>e.closest('.sheet-body').scrollTop")
            choices.hover()
            p.mouse.wheel(0, height*2)
            p.wait_for_function("document.querySelector('.remote-app-choices').scrollTop>0")
            choices.evaluate("e=>e.scrollTo({top:e.scrollHeight,behavior:'smooth'})")
            p.wait_for_function("""()=>{const e=document.querySelector('.remote-app-choices');
                return e.scrollTop+e.clientHeight===e.scrollHeight}""")
            self.assertEqual(choices.evaluate("e=>e.closest('.sheet-body').scrollTop"), outer)
            self.assertTrue(rows.last.evaluate("""e=>{const b=e.getBoundingClientRect();
                return e.contains(document.elementFromPoint(b.x+30,b.y+b.height/2))}"""))
            p.close()
        if self.output:
            self.output.mkdir(parents=True,exist_ok=True)
            w,h = photos[0].size
            pair = Image.new('RGB',(2*w+18,h),(14,14,14))
            for i,photo in enumerate(photos):
                pair.paste(photo,(i*(w+18),0))
            pair.save(self.output / '07-desktop-remote-notify-5rows.png')

    def test_widths(self):
        for theme in ('light', 'dark'):
            for width in (312, 300, 327, 460):
                p = self.start(theme, width)
                with self.subTest(width=width, theme=theme, issue='P1-7'):
                    text = p.locator('.resume-notice .status-text')
                    self.assertTrue(text.evaluate('e=>e.scrollWidth<=e.clientWidth'))
                    self.assertEqual(text.inner_text(), '已接续 2 · 结果未知 1 · 已跳过 1')
                    p.evaluate("""Object.assign(resume,{id:'many',done:29,failed:4,blocked:3,
                        skipped:5,delegated:2,total:45});nxShown()""")
                    expect(text).to_have_text('已接续 29 · 未接续 7 · 另 9 项')
                    self.assertTrue(text.evaluate('e=>e.scrollWidth<=e.clientWidth'))
                    bar = p.locator('.resume-notice')
                    self.assertIn('已接续 29', bar.get_attribute('title'))
                    self.assertEqual(bar.get_attribute('title'), bar.get_attribute('aria-label'))
                    p.evaluate("""Object.assign(resume,{id:'digits',done:0,failed:99,blocked:0,
                        skipped:0,delegated:99,unresolved:0,superseded:99,total:297});nxShown()""")
                    expect(bar).to_have_attribute('title', '未接续 99 · 交由 Orca 99 · 已跳过 99')
                    self.assertTrue(text.evaluate('e=>e.scrollWidth<=e.clientWidth'))
                p.locator('.status-dismiss').click()
                p.locator('#home [data-action=remote]').click()
                p.locator('[data-action=remote-preferences]').click()
                picker = p.locator('[data-action=remote-picker]')
                picker.click()
                expect(picker).to_have_attribute('aria-expanded', 'true')
                for size in (1, 32, 96):
                    name = 'X' * size
                    choice = p.locator(f'[data-action=remote-notice-select][data-email="{name}"]')
                    expect(choice).to_be_visible()
                    with self.subTest(theme=theme, width=width, size=size, issue='P1-4'):
                        self.assertTrue(choice.evaluate("""e=>{
                          const card=e.closest('.remote-app-picker').getBoundingClientRect();
                          const body=e.closest('.sheet-body');
                          const row=e.closest('.relay-account-row');
                          return body.scrollWidth<=body.clientWidth && e.getBoundingClientRect().right<=card.right &&
                            row.querySelector('.relay-account-name').textContent===e.dataset.email;
                        }"""))
                    with self.subTest(theme=theme, width=width, size=size, issue='P1-5'):
                        choice.click()
                        expect(choice).to_have_attribute('aria-checked', 'true')
                        self.assertIn(name, p.evaluate('remote.continuitySettings.notificationApps'))
                with self.subTest(theme=theme, width=width, issue='save'):
                    p.evaluate('window.failSave=true')
                    choice.click()
                    expect(choice).to_be_enabled()
                    expect(choice).to_have_attribute('aria-checked', 'true')
                    p.evaluate('window.failSave=false;window.delaySave=true')
                    choice.click()
                    expect(choice).to_be_disabled()
                    p.evaluate('releaseSave()')
                    expect(choice).to_have_attribute('aria-checked', 'false')
                    self.assertNotIn(name, p.evaluate('remote.continuitySettings.notificationApps'))
                p.close()

    def test_settings_and_login(self):
        for n, theme in enumerate(('light', 'dark'), 7):
            p = self.start(theme)
            p.locator('.status-dismiss').click()
            p.locator('#home [data-action=settings]').click()
            expect(p.locator('[data-disclosure=notifications]')).to_contain_text('本机提醒')
            self.capture(p, f'{n:02}-settings-{theme}.png', 850)
            p.keyboard.press('Escape')
            p.evaluate("seen=false;resume.id='another';nxShown()")
            expect(p.locator('.resume-notice')).to_be_visible()
            p.locator('#home [data-action=add]').click()
            p.locator('.login-browser-trigger').click()
            self.capture(p, f'{n+2:02}-login-{theme}.png')
            p.locator('[data-action=login-browser-select][data-value="1"]').click()
            self.assertEqual(p.locator('.login-browser-start').inner_text(), '默认浏览器登录')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--browser', required=True, type=Path)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--redesign', type=Path)
    args = parser.parse_args()
    PanelChecks.redesign = args.redesign
    if args.redesign:
        args.redesign.mkdir(parents=True, exist_ok=True)
    PanelChecks.output = args.output
    PanelChecks.html = panel()
    with browser_session(args.browser) as browser:
        PanelChecks.browser = browser
        unittest.main(argv=[sys.argv[0]], verbosity=2)
