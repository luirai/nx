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
  ['更新对照表','superseded','Superseded','原接续已受理，随后被新输入取代']
].map(([title,state,continuation_state,note],i)=>({
  title,state,continuation_state,note,updated_at:Date.now()/1000-i*60,
  open_target:'00000000-0000-4000-8000-00000000000'+i
}));
const remote = {
  enabled:true,reason:'ready',desktop:'connected',pairingReady:true,deviceManagementReady:true,
  preferred_mode:'relay',routes:{wifi:'ready',relay:'ready',tailscale:'unavailable'},
  pair:{mode:'relay',expiresAt:Date.now()/1000+120,url:'https://example.invalid/',qr:NX_DEMO_IMAGES['remote:relay']},
  pending:[{id:'DEMO12Ab3XQ9',ua:'鸿蒙手机',mode:'relay'}],
  devices:[{id:'phone',name:'Mate 80 Pro',mode:'wifi',write:false,live:true},
           {id:'pad',name:'iPad Air',mode:'relay',write:true,live:false}],
  continuitySettings:{notifications:true,notificationApps:['ChatGPT','Orca'],
    tray:true,trayApps:['Orca'],elevated:false}
};
window.pywebview = {api:{
  get_data:async()=>({...await NXDemo.call('get_data',true),resume:seen?null:resume}),
  mark_resume_seen:async()=>{seen=true;},
  get_resume_details:async()=>[{...resume,updated_at:Date.now()/1000,items}],
  remote_connection:async(action,data)=>{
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
                                 ['已启动', '已完成', '待核实', '已取代'])
                expect(rows.nth(2).locator('.resume-inline-reason')).to_have_count(0)
                reason = rows.last.locator('.resume-inline-reason')
                expect(reason).to_have_text('受理后被新输入取代')
                expect(reason).to_have_attribute('title', '原接续已受理，随后被新输入取代')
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
            self.capture(p, f'{n:02}-remote-{theme}.png', 730)
            with self.subTest(theme=theme, issue='P1-3'):
                self.assertTrue(p.locator('.remote-decisions button').evaluate_all("""buttons=>{
                  const [a,b]=buttons.map(e=>e.getBoundingClientRect());
                  return buttons.length===2 && a.top===b.top &&
                    buttons.every(e=>e.scrollWidth<=e.clientWidth) &&
                    buttons[0].textContent==='拒绝' && buttons[1].textContent==='允许配对';
                }"""))
                expect(p.locator('.remote-device').first).to_contain_text('只读账本')
                expect(p.locator('.remote-device').last).to_contain_text('可远控')
                expect(p.locator('.remote-time-left svg')).to_have_attribute('viewBox', '0 0 18 18')
                self.assertEqual(p.locator('.remote-qr-card').bounding_box()['height'], 176)
                devices = p.locator('.remote-device-list')
                before = devices.bounding_box()
                p.evaluate('remote.pending=[]')
                expect(p.locator('.remote-confirmation')).not_to_be_visible()
                self.assertEqual(devices.bounding_box(), before)
            p.locator('[data-action=remote-preferences]').click()
            expect(p.locator('[data-feature=tray]')).to_have_attribute('aria-checked','true')
            with self.subTest(theme=theme, issue='P1-9'):
                self.assertTrue(p.locator('[data-action=remote-feature-toggle]').evaluate_all("""nodes=>
                    nodes.length===3 && nodes.every(e=>e.matches('.switch[role=switch][aria-checked]')) &&
                    new Set(nodes.map(e=>e.getBoundingClientRect().right)).size===1"""))
            with self.subTest(theme=theme, issue='P1-6'):
                toggle = p.locator('[data-feature=elevated]')
                expect(toggle).to_have_attribute('aria-checked', 'false')
                toggle.click()
                expect(toggle).to_have_attribute('aria-checked', 'true')
                self.assertTrue(p.evaluate('remote.continuitySettings.elevationConfirmed'))
                toggle.click()
                expect(toggle).to_have_attribute('aria-checked', 'false')
                self.assertFalse(p.evaluate('remote.continuitySettings.elevationConfirmed'))
                p.locator('[data-action=remote-overview]').click()
                power = p.locator('.sheet-head [data-action=remote-toggle]')
                power.click()
                expect(p.locator('.panel-confirm [value=cancel]')).to_be_focused()
                p.keyboard.press('Escape')
                expect(power).to_be_focused()
                expect(p.locator('.panel-confirm')).not_to_be_visible()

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
                    self.assertEqual(text.inner_text(), '待核实 1 · 已接续 2 · 已取代 1')
                    p.evaluate("""Object.assign(resume,{id:'many',done:29,failed:4,blocked:3,
                        skipped:5,delegated:2,total:45});nxShown()""")
                    expect(text).to_have_text('待核实 1 · 接续失败 4 · 另 40 项')
                    self.assertTrue(text.evaluate('e=>e.scrollWidth<=e.clientWidth'))
                    bar = p.locator('.resume-notice')
                    self.assertIn('已接续 29', bar.get_attribute('title'))
                    self.assertEqual(bar.get_attribute('title'), bar.get_attribute('aria-label'))
                    p.evaluate("""Object.assign(resume,{id:'digits',done:0,failed:99,blocked:0,
                        skipped:0,delegated:99,unresolved:0,superseded:99,total:297});nxShown()""")
                    expect(bar).to_have_attribute('title', '接续失败 99 · 已交 Orca 99 · 已被新输入取代 99')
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
    args = parser.parse_args()
    PanelChecks.output = args.output
    PanelChecks.html = panel()
    with browser_session(args.browser) as browser:
        PanelChecks.browser = browser
        unittest.main(argv=[sys.argv[0]], verbosity=2)
