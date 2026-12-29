"""Exercise the mobile UI in installed Chrome with an isolated synthetic host."""
import json
import os
from pathlib import Path
import re

from playwright.sync_api import expect, sync_playwright

from ui_remote_mobile_hd import SOCKETS
from ui_remote_mobile_startup import ORIGIN, fixture


ROOT = Path(__file__).resolve().parents[1]
OUTPUT = Path(os.getenv('NX_SCREENSHOTS', ROOT / '_wip/mobile-v2-screenshots'))
STORAGE = 'chatgptnx.remote.shortcuts.v2'
QUALITY_STORAGE = 'nx-mobile-quality-preset'
LEGACY = {
    'version': 1,
    'items': [
        {'id': 'old-esc', 'kind': 'keys', 'label': 'Esc', 'keys': ['Escape']},
        {'id': 'old-text', 'kind': 'text', 'label': '继续检查', 'text': '继续检查'},
    ],
}
SESSION = {'route': 'wifi', 'csrf': 'fixture', 'draftScope': 'approval-test', 'write': True, 'hostName': '工作电脑',
           'capabilities': {'customKeys': True, 'extendedKeys': True, 'sustainedMouse': True, 'fileUpload': True, 'horizontalWheel': True}}
CURRENT = {'id': 'current', 'name': '工作账号', 'plan': 'Plus',
           'windows': [{'label': '5h', 'remaining': 78}, {'label': '周', 'remaining': 62}]}
NEXT = {'id': 'next', 'name': '研究账号', 'plan': 'Plus',
        'windows': [{'label': '5h', 'remaining': 96}, {'label': '周', 'remaining': 84}]}
CATALOG = {
    'type': 'list', 'supported': True, 'mediaSessions': True,
    'windows': [
        {'id': 'editor', 'kind': 'window', 'app': '项目笔记', 'label': '远程协作方案', 'control': True},
        {'id': 'browser', 'kind': 'window', 'app': '浏览器', 'label': '项目文档', 'control': True},
        {'id': 'terminal', 'kind': 'window', 'app': '终端', 'label': 'workspace', 'control': True},
        {'id': 'desktop', 'kind': 'display', 'label': '整个桌面 · 主屏', 'control': True},
    ],
    'status': {'revision': 1, 'accounts': [CURRENT, NEXT], 'current': CURRENT, 'nextId': NEXT['id'],
               'resume': {'enabled': False}, 'switching': {'active': False}},
}

# A deterministic text-heavy desktop image delivered through the media fixture.
WINDOW_ART = """
  if (!roi && kind === 'jpeg') {
    ctx.fillStyle = '#16171a'; ctx.fillRect(0,0,1920,1200);
    ctx.fillStyle = '#1c1e23'; ctx.fillRect(0,0,1920,92);
    ctx.fillStyle = '#111216'; ctx.fillRect(0,92,500,1108);
    ctx.fillStyle = '#272a31'; ctx.fillRect(28,229,440,70);
    ctx.font = '40px Segoe UI, sans-serif'; ctx.fillStyle = '#eef0f3';
    ctx.fillText('项目笔记',75,64); ctx.fillText('工作区',55,182);
    for (const [i,label] of ['计划','实施清单','会议记录','归档'].entries())
      ctx.fillText(label,55,277+i*77);
    ctx.font = 'bold 66px Segoe UI, sans-serif';
    ctx.fillText('远程协作方案',560,220);
    ctx.font = '40px Segoe UI, sans-serif'; ctx.fillStyle = '#abb3c0';
    for (const [i,label] of ['一、目标与范围','梳理跨设备协作场景，明确窗口控制与文件流转。',
      '二、交互要求','支持快捷键、发送文件和窗口切换。','三、验收记录',
      '验证输入、静帧和连续切换。'].entries())
      ctx.fillText(label,560,329+i*91);
    ctx.fillStyle = '#202229'; ctx.fillRect(560,1068,1300,76);
    ctx.fillStyle = '#abb3c0'; ctx.fillText('添加协作记录…', 594,1120);
  }
"""


def setup(browser, theme, width=390, height=844, migration=False, resume_enabled=False,
          reduced_motion='reduce', appearance='system', window_art=WINDOW_ART, probe=False):
    init = SOCKETS.replace("[1920, 1080]", "[1920, 1200]").replace("  const image = await", window_art + "  const image = await")
    if appearance is not None:
        init += f"if(!localStorage.getItem('nx-mobile-appearance'))localStorage.setItem('nx-mobile-appearance',{json.dumps(appearance)});"
    if migration:
        init += f"localStorage.setItem('chatgptnx.remote.shortcuts.v1',{json.dumps(json.dumps(LEGACY))});"
    context, page, _ = fixture(browser, init=init, replies=[(200, SESSION)], mock_socket=False, probe=probe)
    page.set_viewport_size({'width': width, 'height': height})
    page.emulate_media(color_scheme=theme, reduced_motion=reduced_motion)
    page.set_default_timeout(5000)
    errors = []
    page.on('pageerror', lambda err: errors.append(str(err)))
    page.goto(ORIGIN + '/')
    page.wait_for_function('() => !!window.ctl')
    resume = {'enabled': resume_enabled, 'autoRelay': True,
              'latest': {'label': '已完成', 'done': 2, 'waiting': 0, 'blocked': 0, 'failed': 0}}
    catalog = {**CATALOG, 'status': {**CATALOG['status'], 'resume': resume, 'autoNextId': NEXT['id'],
                                     'desktopControls': {'autoRelay': True},
                                     'usage': {'today': 1234, 'week': 12345, 'costs': []}}}
    page.evaluate('deliver', catalog)
    page.route('**/v2/status', lambda route: route.fulfill(
        json=catalog['status'], headers={'X-NX': '2'}))
    expect(page.locator('#routeBadge')).to_have_text('局域网')
    expect(page.locator('select')).to_have_count(0)
    return context, page, errors


def select_editor(page, overlay=False):
    page.locator('#screen.landing #choices [data-target=editor]').tap()
    page.wait_for_function('() => !!window.hello')
    page.evaluate('async overlay => feed(await records({id:1,overlay}))', overlay)
    claim = page.wait_for_function("() => commands.find(m=>m.type==='acquire')").json_value()
    assert claim['windowId'] == 'editor' and claim['automatic'] is False
    expect(page.locator('#keyboard')).to_be_disabled()
    return claim


def grant(page, claim):
    page.evaluate("""claim => deliver({
        ...claim, type:'acquired', state:'CONTROLLING',
        revision:1, leaseId:'fixture',inputAck:'lease-v1'
    })""", claim)
    expect(page.locator('#keyboard')).to_be_enabled()


def stage(page):
    grant(page, select_editor(page))


def fn_bar(page):
    if page.locator('#keyboard').get_attribute('aria-expanded') != 'true':
        page.locator('#keyboard').tap()
        expect(page.locator('#systemText')).to_be_focused()
        expect(page.locator('#quickBar')).to_be_hidden()
    expect(page.locator('#kbdSheet')).to_be_visible()
    expect(page.locator('#systemText')).to_be_visible()
    expect(page.locator('#commitText')).to_be_visible()
    if page.locator('#fnKey').get_attribute('aria-expanded') != 'true':
        page.locator('#fnKey').tap()
    expect(page.locator('#fnKey')).to_have_attribute('aria-expanded', 'true')
    expect(page.locator('#quickBar')).to_be_visible()


def fresh_editor_frame(page):
    # Long editing flows can outlive the first frame's input lease. Simulate
    # the next displayed frame, without changing the production age check.
    page.evaluate("async () => feed(await records({id: 2}))")


def close_keyboard(page):
    # The contact which dismisses the draft belongs to the phone, not the PC.
    inputs = "() => commands.filter(m=>['tap','key','text','mouse_down','mouse_up','wheel'].includes(m.type)).length"
    before = page.evaluate(inputs)
    page.locator('#trackpad').tap()
    expect(page.locator('#kbdSheet')).to_be_hidden()
    assert page.evaluate(inputs) == before
    expect(page.locator('#keyboard')).to_have_attribute('aria-expanded', 'false')
    expect(page.locator('#kbdSheet')).to_have_attribute('inert', '')
    expect(page.locator('#systemText')).not_to_be_focused()
    expect(page.locator('#fnKey')).to_have_attribute('aria-expanded', 'false')
    expect(page.locator('#quickBar')).to_be_hidden()


def layout(page, theme):
    result = page.evaluate("""() => {
      const root = getComputedStyle(document.documentElement);
      const visible = [...document.querySelectorAll('button')].filter(el =>
        el.getClientRects().length && !el.closest('[inert]') && !el.matches('.sheet-dismiss:not(:focus-visible)'));
      const tooSmall = visible.filter(el => {
        const {width,height} = el.getBoundingClientRect();
        return width < 44 || height < 44;
      }).map(el => el.id || el.textContent);
      return {width: document.documentElement.scrollWidth, viewport: innerWidth,
        tooSmall, appearance: root.colorScheme, canvas: root.getPropertyValue('--bg-canvas').trim()};
    }""")
    assert result['width'] == result['viewport'] and not result['tooSmall'], result
    assert theme in result['appearance'].split(), result
    assert result['canvas'].lower() == {'light': '#ffffff', 'dark': '#111214'}[theme], result


def settings(page):
    page.locator('#more').tap()
    expect(page.locator('#overlaySheet')).to_be_visible()


def files(page):
    with page.expect_file_chooser() as chooser:
        page.locator('#files').tap()
    chooser.value.set_files([
        {'name': '协作记录与交付清单.pdf', 'mimeType': 'application/pdf', 'buffer': bytes(38_912)},
        {'name': '原始资料与项目讨论要点及其附录-2026-12-25.txt', 'mimeType': 'text/plain', 'buffer': bytes(136_192)},
    ])
    expect(page.locator('#attachments .attachment')).to_have_count(2)
    expect(page.locator('#fileStatus')).to_be_hidden()
    expect(page.locator('#commitText')).to_be_enabled()


def screenshot(page, name, theme):
    page.screenshot(path=OUTPUT / f'{name}-{theme}.png')


def visual(browser, theme):
    context, page, errors = setup(browser, theme, resume_enabled=True)
    expect(page.locator('#screen.landing #choices')).to_be_visible()
    layout(page, theme)
    screenshot(page, '00-home', theme)
    stage(page)
    layout(page, theme)
    official = (ROOT / 'src/assets/nx-mark.svg').read_text(encoding='utf-8')
    brand = page.locator('#nx-brand')
    expect(brand).to_have_attribute('viewBox', '0 0 32 32')
    assert brand.locator('path').get_attribute('d') == official.split('<path d="', 1)[1].split('"', 1)[0]
    expect(brand.locator('rect')).to_have_css('fill', 'rgba(0, 0, 0, 0)')
    ink = 'rgb(18, 19, 21)' if theme == 'light' else 'rgb(250, 250, 250)'
    expect(brand.locator('g')).to_have_css('stroke', ink)
    expect(brand.locator('g')).to_have_css('stroke-width', '2.8px')
    expect(brand.locator('g')).to_have_css('stroke-linecap', 'round')
    expect(brand).to_have_css('background-image', 'none')
    expect(brand).to_have_css('background-color', 'rgba(0, 0, 0, 0)')
    expect(page.locator('#nxCloud')).to_be_visible()
    expect(page.locator('#qualityPreset,#qualityStatus,#openQuality,#touchMode,#assistPad')).to_have_count(0)
    expect(page.locator('#trackpad button')).to_have_count(0)
    expect(page.locator('.c-top #pick #cTargetName')).to_have_text('项目笔记')
    expect(page.locator('.c-top #pick #computerName')).to_have_text(SESSION['hostName'])
    assert page.locator('#pick').evaluate('''p => {
        const app = p.querySelector('#cTargetName').getBoundingClientRect();
        const host = p.querySelector('#computerName').getBoundingClientRect();
        return p.offsetHeight>=44 && app.bottom<=host.top && Math.abs(app.left-host.left)<1;
    }''')
    expect(page.locator('#bar button:visible')).to_have_count(0)
    for selector in ('#bar #split', '.c-top #full', '.c-top #more', '#inputBar #files', '#inputBar #keyboard'):
        expect(page.locator(selector)).to_be_visible()
    expect(page.locator('#inputBar button:visible')).to_have_count(3)
    assert page.locator('#inputBar').bounding_box()['height'] >= 60
    expect(page.locator('#edgeWheel')).to_be_visible()
    expect(page.locator('#split')).to_have_attribute('aria-orientation', 'horizontal')
    expect(page.locator('#openEditor')).to_be_enabled()
    expect(page.locator('#kbdSheet')).to_be_hidden()
    expect(page.locator('#quickBar')).to_be_hidden()
    expect(page.locator('#quotaBadge')).to_be_hidden()
    expect(page.locator('.dock-btn,#hubShell')).to_have_count(0)
    assert page.evaluate('hello.viewport.preset') == 'auto'
    frame, plane = (page.locator(selector).bounding_box() for selector in ('#stage', '#plane'))
    assert abs(frame['width'] / frame['height'] - 1.6) < .01, frame
    assert abs(frame['height'] - plane['height']) < 1, (frame, plane)
    assert page.get_by_role('separator').get_attribute('aria-valuenow') == '100'
    screenshot(page, '01-remote', theme)

    fn_bar(page)
    assert page.locator('#quickBar').bounding_box()['height'] >= 40
    expect(page.locator('#keys button')).to_have_count(7)
    expect(page.locator('#keys button', has_text='Esc')).to_be_visible()
    page.locator('#fnKey').tap()
    expect(page.locator('#quickBar')).to_be_hidden()
    expect(page.locator('#fnKey')).to_have_attribute('aria-expanded', 'false')
    close_keyboard(page)
    page.locator('#more').tap()
    expect(page.locator('#actionsSheet')).to_be_visible()
    for selector in ('#stagePaste', '#control', '#historyButton', '#devicesButton', '#settingsButton'):
        expect(page.locator('#actionsSheet ' + selector)).to_be_visible()
    expect(page.locator('#zoomPill')).to_be_hidden()
    page.locator('.sheet-backdrop').tap(position={'x': 5, 'y': 5})
    expect(page.locator('#actionsSheet')).to_be_hidden()
    expect(page.locator('#more')).to_be_focused()

    split = page.get_by_role('separator')
    split.focus()
    page.keyboard.press('ArrowUp')
    assert page.locator('#stage').bounding_box()['height'] < frame['height']
    page.keyboard.press('End')
    page.locator('#full').tap()
    expect(page.locator('#full')).to_have_attribute('aria-label', '退出全屏')
    expect(page.locator('.c-top')).to_be_hidden()
    expect(page.locator('#dockGrip')).to_be_visible()
    expect(page.locator('#floatKeys')).to_be_enabled()
    expect(page.locator('#split')).to_be_hidden()
    expect(page.locator('#bar #full')).to_be_visible()
    expect(page.locator('#bar #extras')).to_be_visible()
    page.locator('#floatKeys').tap()
    expect(page.locator('#kbdSheet')).to_be_visible()
    expect(page.locator('#systemText')).to_be_focused()
    expect(page.locator('#floatKeys')).to_have_attribute('aria-expanded', 'true')
    page.locator('#fnKey').tap()
    expect(page.locator('#quickBar')).to_be_visible()
    page.locator('#floatKeys').tap()
    expect(page.locator('#floatKeys')).to_have_attribute('aria-expanded', 'false')
    expect(page.locator('#systemText')).not_to_be_focused()
    expect(page.locator('#fnKey')).to_have_attribute('aria-expanded', 'false')
    page.locator('#full').tap()
    expect(page.locator('.c-top')).to_be_visible()

    page.locator('#pick').tap()
    expect(page.locator('#mainDisplay')).to_be_enabled()
    tray, picker = (page.locator(selector).bounding_box() for selector in ('#filmstripTray', '#pick'))
    assert abs(tray['y']-picker['y']-picker['height']-8)<1 and tray['x']+tray['width']<=381, (tray,picker)
    expect(page.locator('#choices [aria-current=true]')).to_have_attribute('data-target', 'editor')
    panel = page.locator('#filmstripTray')
    expect(panel).to_have_css('background-color', 'rgb(255, 255, 255)' if theme == 'light' else 'rgb(24, 26, 31)')
    expect(panel).to_have_css('backdrop-filter', 'none')
    expect(panel).to_have_css('border-radius', '20px')
    assert page.locator('#mainDisplay').bounding_box()['height'] >= 44
    expect(page.locator('#filmstripTray .sh-head')).to_have_count(1)
    screenshot(page, '03-window-sheet', theme)
    search = page.locator('#windowSearch')
    search.fill('浏览器')
    expect(page.locator('#choices .fs-card')).to_have_count(1)
    expect(page.locator('#choices .fs-card')).to_have_attribute('data-target', 'browser')
    search.fill('missing-title')
    expect(page.locator('#choices')).to_contain_text('没有匹配的窗口')
    expect(page.locator('#filmstripTray .sh-handle')).to_be_hidden()
    page.keyboard.press('Escape')
    expect(page.locator('#filmstripTray')).to_be_hidden()
    expect(page.locator('#pick')).to_be_focused()

    for remaining in (15, 0, 16):
        low = {**CURRENT, 'windows': [CURRENT['windows'][0], {'label': '周', 'remaining': remaining}]}
        page.evaluate('deliver', {**CATALOG, 'status': {**CATALOG['status'], 'current': low, 'accounts': [low, NEXT]}})
        if remaining <= 15:
            # Playwright's text matcher also sees all the digits in the component's shadow root.
            flow = page.locator('#quotaBadge number-flow')
            expect(flow).to_have_js_property('value', remaining)
            assert flow.text_content() == f'{remaining}%'
            expect(page.locator('#quotaBadge')).to_be_visible()
        else:
            expect(page.locator('#quotaBadge')).to_be_hidden()
    page.evaluate('deliver', CATALOG)
    page.locator('#home').tap()
    expect(page.locator('#panel .q-pct')).to_have_text(['78%', '62%'])
    expect(page.locator('#panel .acct-tags')).to_contain_text('Plus')
    expect(page.locator('#link')).to_contain_text('局域网')
    screenshot(page, '04-account-sheet', theme)
    expect(page.locator('#panel .acct-title')).to_have_text(CURRENT['name'])
    expect(page.locator('#panel .relay-next')).to_contain_text(NEXT['name'])
    expect(page.locator('#panel .relay-options')).to_contain_text('自动接力')
    expect(page.locator('#panel #settingsAutoRelay')).to_have_attribute('aria-checked', 'true')
    expect(page.locator('#panel [role=switch]')).to_have_count(2)
    expect(page.locator('#panel #settingsResume')).to_have_attribute('aria-checked', 'true')
    for section, caption in (('resume', '完成 2'), ('usage', '12,345')):
        details = page.locator(f'#panel [data-section="{section}"]')
        details.locator('summary').tap()
        expect(details.locator('.relay-body')).to_be_visible()
        expect(details).to_contain_text(caption)
        details.locator('summary').tap()
    sent = []
    page.route('**/v2/accounts/switch', lambda route: (
        sent.append(route.request.post_data_json),
        route.fulfill(json={'ok': True}, headers={'X-NX': '2'})))
    page.get_by_role('button', name='切换下一棒').tap()
    expect(page.locator('.confirm-msg')).to_contain_text(NEXT['name'])
    page.locator('.btn-cfm-cancel').tap()
    expect(page.locator('.confirm-bar')).to_be_hidden()
    assert not sent
    page.get_by_role('button', name='切换下一棒').tap()
    with page.expect_response('**/v2/accounts/switch'):
        page.locator('.btn-cfm-ok').tap()
    assert len(sent) == 1 and sent[0]['id'] == 'next' and sent[0]['revision'] == 1
    page.keyboard.press('Escape')
    expect(page.locator('#notice')).to_be_hidden()

    settings(page)
    expect(page.locator('#settingsAccount,#settingsQuota,#settingsAvatar,#overlaySheet #settingsResume')).to_have_count(0)
    expect(page.locator('#overlaySheet [data-open="accountSheet"],#overlaySheet #files')).to_have_count(0)
    expect(page.locator('#overlaySheet .settings-row')).to_have_count(3)
    assert page.locator('#overlaySheet').evaluate(
        'sheet => sheet.offsetHeight < innerHeight / 2 && sheet.querySelector(".sh-body").scrollHeight <= sheet.querySelector(".sh-body").clientHeight + 1')
    expect(page.locator('#overlaySheet [role=switch],#overlaySheet [data-open="pairSheet"]')).to_have_count(0)
    theme_group = page.get_by_role('radiogroup', name='外观主题')
    expect(theme_group.get_by_role('radio', name='跟随系统', checked=True)).to_be_visible()
    expect(page.locator('#shortcutCount')).to_have_text('7 项')
    expect(page.locator('#overlaySheet .sh-head')).to_have_count(1)
    assert page.locator('#overlaySheet .settings-row').evaluate_all('(rows) => rows.every(r => r.offsetHeight >= 44)')
    assert page.locator('#overlaySheet .sh-handle').evaluate(
        "(handle) => parseFloat(getComputedStyle(handle,'::before').height) >= 4")
    if theme == 'dark':
        screenshot(page, '05-settings-sheet', theme)
    other = 'dark' if theme == 'light' else 'light'
    choice = theme_group.get_by_role('radio', name='深色' if other == 'dark' else '浅色')
    choice.tap()
    expect(choice).to_have_attribute('aria-checked', 'true')
    expect(page.locator('html')).to_have_attribute('data-appearance', other)
    assert page.evaluate("localStorage.getItem('nx-mobile-appearance')") == other
    theme_group.get_by_role('radio', name='跟随系统').tap()
    expect(page.locator('html')).to_have_attribute('data-appearance', theme)
    page.keyboard.press('Escape')
    page.locator('#home').tap()
    scan = page.get_by_role('button', name='扫码重连或配对')
    expect(scan).to_have_count(1)
    scan.tap()
    expect(page.locator('#pairSheet #pairLink')).to_be_visible()
    page.keyboard.press('Escape')
    expect(page.locator('#scan')).to_have_attribute('aria-expanded', 'false')
    expect(page.locator('#home')).to_be_focused()
    page.locator('#home').tap()
    expect(page.locator('#accountSheet')).to_be_visible()
    handle = page.locator('#accountSheet .sh-handle').bounding_box()
    x, y = handle['x'] + handle['width'] / 2, handle['y'] + handle['height'] / 2
    page.mouse.move(x, y)
    page.mouse.down()
    page.mouse.move(x, y + 58)
    page.mouse.up()
    expect(page.locator('#accountSheet')).to_be_hidden()

    if theme == 'light':
        fn_bar(page)
        page.locator('#manageShortcuts').tap()
        page.locator('#newShortcut').tap()
        page.get_by_role('button', name='Ctrl', exact=True).tap()
        page.get_by_role('button', name='Shift', exact=True).tap()
        page.locator('#combo').tap()
        page.locator('#comboKeys').get_by_role('option', name='P', exact=True).tap()
        expect(page.locator('#shortcutPreview')).to_have_text('Ctrl + Shift + P')
        screenshot(page, '06-shortcuts-sheet', theme)
        page.keyboard.press('Escape')
        files(page)
        screenshot(page, '07-file-sheet', theme)
        for _ in range(2):
            page.locator('#attachments button').first.tap()
        expect(page.locator('.file-row')).to_have_count(0)
    assert not errors, errors
    context.close()

    context, page, errors = setup(browser, theme)
    claim = select_editor(page)
    page.evaluate("m=>deliver({...m,type:'focus',error:'focus_lost'})", claim)
    expect(page.locator('#screen.landing #choices')).to_be_visible()
    expect(page.locator('.sheet-backdrop')).to_be_hidden()
    expect(page.locator('#plane canvas')).to_be_hidden()
    expect(page.locator('#keyboard')).to_be_disabled()
    expect(page.locator('#inputBar')).to_be_hidden()
    screenshot(page, '02-reselect', theme)
    assert page.evaluate("commands.filter(m=>m.type==='acquire').length") == 1
    page.locator('#choices [data-target=browser]').tap()
    page.wait_for_function("prev=>hello.media_epoch>prev", arg=claim['media_epoch'])
    page.evaluate('async () => feed(await records({id:2}))')
    second = page.wait_for_function("() => commands.filter(m=>m.type==='acquire')[1]").json_value()
    assert second['windowId'] == 'browser' and second['automatic'] is False
    # A late reply for the previous window must not restore input.
    page.evaluate("m=>deliver({...m,type:'acquired',state:'CONTROLLING',leaseId:'stale'})", claim)
    expect(page.locator('#keyboard')).to_be_disabled()
    assert page.evaluate("commands.filter(m=>m.type==='acquire').length") == 2
    grant(page, second)
    assert not errors, errors
    context.close()


def narrow(browser):
    context, page, errors = setup(browser, 'light', width=320, height=568)
    layout(page, 'light')
    stage(page)
    layout(page, 'light')
    screenshot(page, '08-narrow-320', 'light')
    for path in (('#pick',), ('#home',), ('#more',), ('#files',), ('#more','#devicesButton'),
                 ('#more','#historyButton'), ('#home','#scan'), ('#more','#settingsButton')):
        for selector in path:
            page.locator(selector).tap()
        layout(page, 'light')
        page.keyboard.press('Escape')
    settings(page)
    page.locator('[data-open=appearanceSheet]').tap()
    assert page.locator('#theme').evaluate('''el => {
      const track = el.getBoundingClientRect(), row = el.parentElement;
      const last = el.lastElementChild.firstElementChild.getBoundingClientRect();
      return last.right <= track.right &&
        track.right <= row.getBoundingClientRect().right - parseFloat(getComputedStyle(row).paddingRight);
    }''')
    page.locator('#appearanceSheet [data-back]').tap()
    page.locator('#shortcuts').tap()
    expect(page.locator('#shortcutSheet')).to_be_visible()
    layout(page, 'light')
    page.locator('#newShortcut').tap()
    picker = page.locator('#combo')
    for group, option, value in (('功能键', 'Home', 'Home'), ('字母数字', '7', '7'),
                                 ('方向键', '向左', 'ArrowLeft'), ('F1–F12', 'F6', 'F6')):
        picker.tap()
        options = page.get_by_role('listbox', name='主键')
        expect(options.get_by_role('option', selected=True)).to_have_count(1)
        layout(page, 'light')
        expect(page.locator('select')).to_have_count(0)
        options.get_by_role('group', name=group).get_by_role('option', name=option, exact=True).tap()
        expect(picker).to_have_attribute('aria-expanded', 'false')
        expect(page.locator('#shortcutPreview')).to_have_text(value)
    assert not errors, errors
    context.close()


def local_pointer(browser):
    """A frozen video stream and missing input acknowledgements cannot delay local feedback."""
    context, page, errors = setup(browser, 'light')
    claim = select_editor(page, overlay=True)
    assert page.evaluate('() => [hello.pointer,hello.cursor]') == ['overlay-v1', 'cursor-v1']
    page.evaluate("""claim => {
      const sample=(seq,x)=>({...claim,leaseId:'fixture',seq,x,y:.3,protocol:'cursor-v1'});
      deliver({...claim,type:'acquired',state:'CONTROLLING',revision:1,
               leaseId:'fixture',inputAck:'lease-v1',cursor:sample(0,.25)});
      const pad=document.querySelector('#trackpad'),arrow=document.querySelector('#pointer');
      window.trace=[parseFloat(arrow.style.left)];
      pad.addEventListener('pointermove',()=>trace.push(parseFloat(arrow.style.left)));
      window.staleReply=()=>{
        const last=commands.filter(m=>m.type==='move').at(-1);
        if(!last||last.seq<=1)throw Error('expected multiple moves');
        deliver({...last,type:'ack',seq:last.seq-1,cursor:sample(last.seq-1,.95)});
        return parseFloat(arrow.style.left);
      };
    }""", claim)
    expect(page.locator('#pointer')).to_be_visible()
    pad = page.locator('#trackpad').bounding_box()
    x, y = pad['x'] + pad['width'] / 2, pad['y'] + pad['height'] / 2
    cdp = context.new_cdp_session(page)

    def touch(kind, dx=0):
        cdp.send('Input.dispatchTouchEvent', {'type': 'touch' + kind, 'touchPoints': [
            {'x': x + dx, 'y': y, 'id': 1}] if kind != 'End' else []})

    touch('Start')
    for n in range(8):
        touch('Move', 10 + 6 * n)
    touch('End')
    trace = page.evaluate('() => trace')
    assert 25 < trace[0] < 26 and len(trace) >= 3, trace
    assert all(a < b for a, b in zip(trace, trace[1:])), trace
    assert page.evaluate('staleReply()') == trace[-1]
    page.evaluate('async () => feed(await records({id:2,overlay:false}))')
    expect(page.locator('#pointer')).to_be_hidden()
    assert not errors, errors
    context.close()


def gestures(browser):
    context, page, errors = setup(browser, 'light')
    stage(page)
    pad = page.locator('#trackpad').bounding_box()
    x, y = pad['x'] + pad['width'] / 2, pad['y'] + pad['height'] / 3
    cdp = context.new_cdp_session(page)

    def touch(kind, *points):
        cdp.send('Input.dispatchTouchEvent', {'type': 'touch' + kind, 'touchPoints': [
            {'x': u, 'y': v, 'id': i} for i, (u, v) in enumerate(points)]})

    page.touchscreen.tap(x, y)
    touch('Start', (x, y))
    touch('Move', (x + 28, y + 8))
    touch('End')
    points = ((x - 25, y), (x + 25, y))
    touch('Start', *points)
    touch('End')
    page.wait_for_function("() => commands.some(m=>m.type==='tap'&&m.value==='right')")
    touch('Start', (x, y))
    expect(page.locator('#secondaryHint')).to_have_class('show')
    touch('Move', (x+6, y+1))
    touch('End')
    page.wait_for_function("() => commands.filter(m=>m.type==='tap'&&m.value==='right').length===2")
    assert page.evaluate("commands.filter(m=>m.type==='tap'&&m.value==='left').length") == 1
    for dx, dy, axis in ((0, 52, 'vertical'), (52, 0, 'horizontal')):
        touch('Start', *points)
        touch('Move', *((u + dx, v + dy) for u, v in points))
        touch('End')
        page.wait_for_function(
            "axis=>commands.some(m=>m.type==='wheel'&&(m.axis||'vertical')===axis)", arg=axis)
    assert page.evaluate("""() => commands.some(m=>m.type==='tap'&&m.value==='left') &&
      commands.some(m=>m.type==='move')""")
    stage_box = page.locator('#stage').bounding_box()
    split = page.locator('#split').bounding_box()
    dx, dy = split['x'] + split['width'] / 2, split['y'] + split['height'] / 2
    page.mouse.move(dx, dy)
    page.mouse.down()
    bar = page.locator('#bar')
    start_y = bar.bounding_box()['y']
    for offset in (-55, -31, -64, -55):
        page.mouse.move(dx, dy+offset)
        assert abs(bar.bounding_box()['y']-start_y-offset) < 1
        assert abs(page.locator('#trackpad').bounding_box()['y']-pad['y']-offset) < 1
        assert bar.evaluate("e => parseFloat(getComputedStyle(e,'::before').height)>e.nextElementSibling.offsetHeight")
    page.mouse.up()
    assert page.locator('#stage').bounding_box()['height'] < stage_box['height'] - 25
    assert page.locator('#trackpad').bounding_box()['height'] > pad['height'] + 25
    assert not errors, errors
    context.close()


def shortcuts_and_quality(browser):
    context, page, errors = setup(browser, 'light', migration=True)
    stage(page)
    assert page.evaluate('(key)=>JSON.parse(localStorage.getItem(key)).items.map(x=>x.value)', STORAGE) == ['Esc', '继续检查']
    settings(page)
    expect(page.locator('#shortcutCount')).to_have_text('2 项')
    expect(page.locator('#openQuality,#qualitySheet,#assistPad,#touchMode')).to_have_count(0)
    page.locator('#overlaySheet [data-open=connectionSheet]').tap()
    expect(page.locator('#connectionSheet')).to_be_visible()
    page.get_by_role('button', name='返回设置').tap()
    assert page.evaluate('hello.viewport.preset') == 'auto'
    page.locator('[data-open=appearanceSheet]').tap()
    system = page.locator('#theme [data-value="system"]')
    system.focus()
    page.keyboard.press('ArrowLeft')
    expect(page.get_by_role('radio', name='深色', checked=True)).to_be_focused()
    expect(system).to_have_attribute('tabindex', '-1')
    page.locator('#appearanceSheet [data-back]').tap()
    page.keyboard.press('Escape')
    fn_bar(page)
    page.locator('#manageShortcuts').tap()
    page.locator('#newShortcut').tap()
    for name in ('Ctrl', 'Shift'):
        page.get_by_role('button', name=name, exact=True).tap()
    picker = page.locator('#combo')
    options = page.get_by_role('listbox', name='主键')
    picker.press('Enter')
    expect(picker).to_have_attribute('aria-expanded', 'true')
    expect(options.get_by_role('option', name='Enter', selected=True)).to_be_focused()
    page.keyboard.press('ArrowDown')
    expect(options.get_by_role('option', name='Tab')).to_be_focused()
    page.keyboard.press('Escape')
    expect(picker).to_be_focused()
    expect(page.locator('#shortcutSheet')).to_be_visible()
    expect(page.locator('#shortcutPreview')).to_have_text('Ctrl + Shift + Enter')
    picker.press('ArrowDown')
    page.keyboard.press('End')
    expect(options.get_by_role('option', name='F12')).to_be_focused()
    page.keyboard.press('Space')
    expect(picker).to_be_focused()
    expect(page.locator('#shortcutPreview')).to_have_text('Ctrl + Shift + F12')
    picker.tap()
    expect(options.get_by_role('option', name='F12', selected=True)).to_be_focused()
    page.keyboard.press('Tab')
    expect(page.locator('#shortcutName')).to_be_focused()
    expect(options).to_be_hidden()
    picker.tap()
    options.get_by_role('option', name='P', exact=True).tap()
    page.locator('#saveShortcut').tap()
    page.get_by_role('button', name='更多 Ctrl+Shift+P', exact=True).tap()
    page.get_by_role('button', name='编辑 Ctrl+Shift+P').tap()
    page.locator('#shortcutName').fill('命令面板')
    page.locator('#saveShortcut').tap()
    page.get_by_role('button', name='更多 命令面板', exact=True).tap()
    page.get_by_role('button', name='上移 命令面板').tap()
    expect(page.locator('.key-title').first).to_have_text('命令面板')
    page.get_by_role('button', name='更多 命令面板', exact=True).tap()
    fresh_editor_frame(page)
    page.get_by_role('button', name='测试 命令面板').tap()
    page.wait_for_function("() => commands.some(m=>m.type==='key'&&m.value==='Ctrl+Shift+P')")
    page.get_by_role('button', name='更多 Esc', exact=True).tap()
    page.get_by_role('button', name='删除 Esc', exact=True).tap()
    expect(page.locator('.chord')).to_have_count(1)
    page.evaluate("key=>localStorage.setItem(key,'hd')", QUALITY_STORAGE)
    page.reload()
    page.wait_for_function('() => !!window.ctl')
    expect(page.locator('html')).to_have_attribute('data-appearance', 'dark')
    expect(page.locator('select')).to_have_count(0)
    page.evaluate('deliver', CATALOG)
    stage(page)
    assert page.evaluate('hello.viewport.preset') == 'auto'
    page.get_by_role('separator').press('ArrowUp')
    page.wait_for_function("() => commands.some(m=>m.type==='viewport'&&m.viewport.preset==='auto')")
    assert page.evaluate("commands.filter(m=>m.type==='viewport').every(m=>m.viewport.preset==='auto')")
    fn_bar(page)
    expect(page.locator('#keys button').first).to_have_text('命令面板')
    page.locator('#manageShortcuts').tap()
    page.once('dialog', lambda dialog: dialog.accept())
    page.locator('#restore').tap()
    expect(page.locator('.chord').first).to_have_text('Esc')

    page.evaluate("key=>localStorage.setItem(key,'corrupted')", QUALITY_STORAGE)
    page.reload()
    page.wait_for_function('() => !!window.ctl')
    page.evaluate('deliver', CATALOG)
    stage(page)
    assert page.evaluate('hello.viewport.preset') == 'auto'
    expect(page.locator('#qualityLabel,#qualitySheet,#openQuality')).to_have_count(0)
    assert not errors, errors
    context.close()


def shortcut_phrases(browser):
    context, page, errors = setup(browser, 'light')
    stage(page)
    fn_bar(page)
    page.locator('#manageShortcuts').tap()
    keys = page.get_by_role('button', name='组合键', exact=True)
    phrases = page.get_by_role('button', name='快捷短语', exact=True)
    content = page.get_by_role('textbox', name='短语内容')
    name = page.get_by_role('textbox', name='名称', exact=True)
    preview = page.locator('#shortcutPreview')
    expect(keys).to_have_attribute('aria-pressed', 'true')
    expect(content).to_be_hidden()
    phrases.tap()
    page.locator('#newShortcut').tap()
    expect(phrases).to_have_attribute('aria-pressed', 'true')
    expect(page.locator('#shortcutModifiers')).to_be_hidden()
    expect(page.locator('#combo')).to_be_hidden()
    page.locator('#saveShortcut').tap()
    expect(page.locator('#shortcutStatus')).to_have_text('请输入有效的单行短语')
    original = '请检查本轮改动。'
    content.fill(original)
    expect(preview).to_have_text(original)
    keys.tap()
    expect(preview).to_have_text('Enter')
    phrases.tap()
    expect(preview).to_have_text(original)
    page.locator('#saveShortcut').tap()
    expect(page.locator('.chord').last).to_have_text(original)
    expect(page.get_by_role('button', name='更多 ' + original)).to_be_visible()

    page.reload()
    page.wait_for_function('() => !!window.ctl')
    page.evaluate('deliver', CATALOG)
    stage(page)
    fn_bar(page)
    expect(page.locator('#keys button').last).to_have_text(original)
    page.locator('#manageShortcuts').tap()
    phrases.tap()
    page.get_by_role('button', name='更多 ' + original).tap()
    page.get_by_role('button', name='编辑 ' + original).tap()
    expect(phrases).to_have_attribute('aria-pressed', 'true')
    expect(content).to_have_value(original)
    revised = '请复核最终截图。'
    label = '复核截图'
    content.fill(revised)
    name.fill(label)
    expect(preview).to_have_text(revised)
    page.locator('#saveShortcut').tap()
    expect(page.locator('.key-title').last).to_have_text(label)
    page.keyboard.press('Escape')
    fn_bar(page)
    fresh_editor_frame(page)
    page.locator('#keys').get_by_role('button', name=label, exact=True).focus()
    page.keyboard.press('Enter')
    message = page.wait_for_function("() => commands.find(m => m.type === 'text')").json_value()
    assert (message['value'], message['leaseId'], message['windowId']) == (revised, 'fixture', 'editor')
    assert page.evaluate("commands.filter(m => m.type === 'text').length") == 1
    page.evaluate("m => deliver({type:'ack', seq:m.seq, leaseId:m.leaseId})", message)
    page.locator('#manageShortcuts').tap()
    page.get_by_role('button', name='更多 ' + label).tap()
    page.get_by_role('button', name='删除 ' + label).tap()
    expect(page.locator('.chord')).to_have_count(0)
    assert page.evaluate('(key)=>JSON.parse(localStorage.getItem(key)).items.every(x=>x.kind==="keys")', STORAGE)
    assert not errors, errors
    context.close()


def icon_resolutions(browser):
    context, page, errors = setup(browser, 'light')
    # An app may have several windows, but the catalogue carries one large PNG.
    # Verify full-resolution decoding, catalogue updates and old-client fallback.
    small, tray, medium, large, oversized = page.evaluate("""() => [24,32,64,128,512].map(edge => {
      const canvas=document.createElement('canvas');
      canvas.width=canvas.height=edge;
      const ctx=canvas.getContext('2d');
      ctx.fillStyle='#238456';
      ctx.fillRect(0,0,edge,edge);
      return canvas.toDataURL().split(',')[1];
    })""")
    windows = [dict(row) for row in CATALOG['windows']]
    windows[0]['iconPng'] = small
    windows[1].update(app=windows[0]['app'], iconPng=small, iconPngHd=large)
    catalog = {**CATALOG, 'windows': windows}
    page.evaluate('deliver', catalog)
    expect(page.locator('.app-slide[aria-pressed=true] canvas')).to_have_attribute('width', '128')
    page.evaluate('deliver', dict(catalog, trayApps=[
        dict(id='tray:test', name='Tray test', artId='tray32', artRevision='r')]))
    req = page.wait_for_function("()=>commands.find(m=>m.type==='art'&&m.artId==='tray32')").json_value()
    assert req['revision'] == 'r' and req['offset'] == 0
    page.evaluate('deliver', dict(req, total=page.evaluate("p=>atob(p).length", tray), data=tray))
    canvas = page.locator('.tray-art[data-source="tray:test"] canvas[width="32"]').first
    assert canvas.evaluate("c=>Array.from(c.getContext('2d').getImageData(16,16,1,1).data)") == [35, 132, 86, 255]
    page.evaluate('deliver', catalog)
    stage(page)
    active = page.locator('#activeIcon canvas')
    expect(active).to_have_attribute('width', '128')
    for value, edge in [(medium, 64), (oversized, 24), (large, 128), (large[:40], 24), (None, 24)]:
        # A smaller replacement only supersedes a cached icon on a new revision.
        windows[1]['artRevision'] = str(len(value or ''))
        windows[1]['iconPngHd'] = value
        page.evaluate('deliver', catalog)
        expect(active).to_have_attribute('width', str(edge))
    assert not errors, errors
    context.close()


def landing(browser):
    context, page, errors = setup(browser, 'light')
    # Real PNG decoded on the client. Missing and damaged icons must not
    # prevent the other windows from being selected.
    icon = page.evaluate("""() => {
      const image=document.createElement('canvas');
      image.width=image.height=24;
      const brush=image.getContext('2d');
      brush.fillStyle='#238456';
      brush.fillRect(0,0,24,24);
      return image.toDataURL().split(',')[1];
    }""")
    windows = [dict(row) for row in CATALOG['windows']]
    windows[0]['iconPng'] = icon
    windows[1]['iconPng'] = icon[:40]
    page.evaluate('deliver', {**CATALOG, 'windows': windows})

    def check_icon(selector):
        picture = page.locator(selector)
        expect(picture).to_be_visible()
        assert picture.evaluate("""c => Array.from(c.getContext('2d')
          .getImageData(c.width/2,c.height/2,1,1).data)""") == [35,132,86,255]

    choices = page.locator('#screen.landing #choices')
    expect(choices).to_be_visible()
    expect(page.locator('.sheet-backdrop')).to_be_hidden()
    expect(page.locator('#trackpad')).to_be_hidden()
    expect(page.locator('#mainDisplay')).to_be_visible()
    assert page.locator('#mainDisplay span').evaluate('e => e.clientWidth >= e.scrollWidth && e.clientWidth > e.clientHeight')
    expect(page.locator('#refresh')).to_be_visible()
    expect(choices.locator('[data-target]')).to_have_count(3)
    check_icon('#choices [data-target=editor] .win-icon canvas')
    for target in ('browser','terminal'):
        expect(choices.locator(f'[data-target={target}] .win-icon.fallback')).to_be_visible()
    page.locator('#pick').tap()
    search = page.locator('#windowSearch')
    expect(search).to_be_focused()
    search.fill('浏览器')
    expect(choices.locator('[data-target]')).to_have_count(1)
    expect(choices.locator('[data-target]')).to_have_attribute('data-target', 'browser')
    page.keyboard.press('Escape')
    expect(search).to_have_value('')
    expect(choices.locator('[data-target]')).to_have_count(3)
    expect(page.locator('.sheet-backdrop')).to_be_hidden()
    assert page.evaluate("commands.every(m=>m.type!=='acquire')")
    stage(page)
    check_icon('#activeIcon canvas')
    page.locator('#more').tap()
    page.locator('#control').tap()
    expect(choices).to_be_visible()
    expect(page.locator('.sheet-backdrop')).to_be_hidden()
    expect(page.locator('#inputBar')).to_be_hidden()
    expect(page.locator('#keyboard')).to_be_disabled()
    assert page.evaluate("commands.filter(m=>m.type==='acquire').length===1")
    assert not errors, errors
    context.close()


def draft_review(browser):
    context, page, errors = setup(browser, 'light')
    try:
        stage(page)
        editor, draft = page.locator('#keyboard'), page.locator('#systemText')
        editor.tap()
        expect(draft).to_be_focused()
        expect(page.locator('#kbdSheet #keyboard, [aria-label="收起草稿"]')).to_have_count(0)
        fn = page.locator('#fnKey')
        expect(fn.locator('svg')).to_be_visible()
        expect(fn).to_have_accessible_name(re.compile('快捷'))
        expect(fn).not_to_have_text(re.compile('Fn', re.I))

        # Exercise an actual overflow, not just an empty, single-line field.
        text = '待核对的会议资料' * 25
        draft.fill(text)
        assert draft.evaluate("""field => {
          const style = getComputedStyle(field);
          const webkit = getComputedStyle(field, '::-webkit-scrollbar');
          return field.scrollHeight > field.clientHeight &&
            (style.scrollbarWidth === 'none' || webkit.display === 'none' ||
             webkit.width === '0px' || ['clip','hidden'].includes(style.overflowY));
        }""")
        fresh_editor_frame(page)
        close_keyboard(page)
        editor.tap()
        expect(draft).to_be_focused()
        expect(draft).to_have_value(text)
        draft.fill('检查文档')
        fn.tap()
        expect(page.locator('#quickBar')).to_be_visible()
        expect(draft).to_be_focused()
        fn.tap()
        expect(draft).to_be_focused()
        page.locator('#trackpad').click()
        expect(page.locator('#kbdSheet')).to_be_hidden()
        editor.tap()
        expect(draft).to_have_value('检查文档')
        draft.fill('')
        close_keyboard(page)
        editor.tap()
        expect(draft).to_have_value('')
        expect(page.locator('#commitText')).to_be_disabled()
        draft.fill('检查文档和附件')
        draft.press('Enter')
        assert page.evaluate("commands.every(m=>!['key','text','tap','mouse_down'].includes(m.type))")
        if page.locator('#kbdSheet').is_hidden():
            editor.tap()
        expect(draft).to_have_value('检查文档和附件\n')
        page.evaluate("async () => feed(await records({id: 3}))")
        page.locator('#commitText').tap()
        sent = page.wait_for_function("() => commands.find(m=>m.type==='text')").json_value()
        assert (sent['windowId'], sent['leaseId'], sent['value']) == ('editor', 'fixture', '检查文档和附件\n')
        expect(page.locator('#kbdSheet')).to_be_visible()
        expect(page.locator('#commitText')).to_be_disabled()
        page.evaluate("m => deliver({type:'ack',seq:m.seq,leaseId:m.leaseId})", sent)
        expect(draft).to_have_value('')
        close_keyboard(page)
        editor.tap()
        expect(draft).to_have_value('')
        assert page.evaluate("commands.filter(m=>['key','text','tap'].includes(m.type)).length") == 1
        assert not errors, errors
        print('OK input icon, hidden scrollbars, outside dismissal, draft retention and send', flush=True)
    finally:
        context.close()


def vendor_components(browser):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    stage(page)

    def quota(value):
        low = {**CURRENT, 'windows': [{'label': '5h', 'remaining': value}]}
        return {**CATALOG, 'status': {**CATALOG['status'], 'current': low, 'accounts': [low, NEXT]}}

    def visible_percent(selector, value):
        flow = page.locator(selector + ' number-flow')
        expect(flow).to_be_visible()
        expect(flow).to_have_js_property('value', value)
        # Read the painted digits rather than NumberFlow's light DOM fallback.
        painted = flow.evaluate("""el => {
          const box=el.getBoundingClientRect();
          return [...el.shadowRoot.querySelectorAll('.digit__num:not([inert]),.symbol__value:not([inert])')]
            .filter(node=>{
              const r=node.getBoundingClientRect();
              return r.width && r.height && r.bottom>box.top && r.top<box.bottom &&
                node.checkVisibility({opacityProperty:true,visibilityProperty:true});
            }).map(node=>node.textContent).join('');
        }""")
        assert painted == f'{value}%', (selector, painted)

    page.evaluate('deliver', quota(15))
    visible_percent('#quotaBadge', 15)
    # Sample the same rolling glyph at two positions without relying on frame timing.
    travel = page.evaluate("""status=>{
      const flow=document.querySelector('#quotaBadge number-flow');
      deliver(status);
      const digit=flow.shadowRoot.querySelector('.digit.is-spinning');
      const roll=digit.getAnimations()[0], glyph=digit.querySelector('.digit__num:not([inert])');
      roll.pause();
      const y=progress=>{
        roll.currentTime=roll.effect.getTiming().duration*progress;
        return glyph.getBoundingClientRect().top;
      };
      const distance=Math.abs(y(.1)-y(.6));
      for(const animation of flow.shadowRoot.getAnimations())animation.finish();
      return distance;
    }""", quota(12))
    assert travel > 2, travel
    visible_percent('#quotaBadge', 12)
    page.emulate_media(reduced_motion='reduce')
    page.wait_for_function("""()=>matchMedia('(prefers-reduced-motion: reduce)').matches &&
      !document.querySelector('#quotaBadge number-flow').shadowRoot.getAnimations().length""")
    assert page.evaluate("""status=>{
      deliver(status);
      return document.querySelector('#quotaBadge number-flow').shadowRoot.getAnimations().length;
    }""", quota(9)) == 0
    visible_percent('#quotaBadge', 9)

    # Hold the second 24 KiB chunk until the first one's acknowledgement is visible.
    chunk, pending, actions = 24 * 1024, [], []

    def upload(route):
        data = route.request.post_data_json
        actions.append(data['action'])
        if data.get('offset') == chunk:
            pending.append(route)
            return
        route.fulfill(json={'ok': True, 'received': chunk, 'name': 'note.txt', 'location': 'fixture', 'reference': r'D:\fixture\note.txt'},
                      headers={'X-NX': '2'})

    page.route('**/v2/files/upload', upload)
    with page.expect_file_chooser() as chooser:
        page.locator('#files').tap()
    chooser.value.set_files(
        {'name': 'note.txt', 'mimeType': 'text/plain', 'buffer': bytes(2 * chunk)})
    with page.expect_request(lambda r: r.url.endswith('/v2/files/upload') and r.post_data_json.get('offset') == chunk):
        page.locator('#commitText').tap()
    expect(page.locator('#fileStatus')).to_contain_text('50%')
    expect(page.locator('#fileTotal')).to_have_js_property('position', .5)
    assert len(pending) == 1 and actions == ['start', 'chunk', 'chunk'], actions
    pending.pop().fulfill(json={'ok': True, 'received': 2 * chunk}, headers={'X-NX': '2'})
    sent = page.wait_for_function("() => commands.find(m=>m.type==='text' && m.value.includes('note.txt'))").json_value()
    assert actions == ['start', 'chunk', 'chunk', 'finish'], actions
    page.evaluate("m => deliver({type:'ack', seq:m.seq, leaseId:m.leaseId})", sent)
    expect(page.locator('#attachments')).to_be_hidden()
    expect(page.locator('#fileTotal')).to_be_hidden()
    close_keyboard(page)

    extras, sheet = page.locator('#more'), page.locator('#actionsSheet')

    def anchored(above=False):
        expect(sheet).to_be_visible()
        page.wait_for_function("""above=>{
          const trigger=document.querySelector('[aria-controls="actionsSheet"][aria-expanded="true"]').getBoundingClientRect();
          const box=document.querySelector('#actionsSheet').getBoundingClientRect();
          const gap=above?trigger.top-box.bottom:box.top-trigger.bottom;
          return box.left>=9 && box.top>=9 && box.right<=innerWidth-9 && box.bottom<=innerHeight-9 &&
            Math.abs(gap-8)<1 && box.left<trigger.right && box.right>trigger.left;
        }""", arg=above)

    def dismiss():
        page.keyboard.press('Escape')
        expect(sheet).to_be_hidden()
        expect(extras).to_be_focused()
        expect(extras).to_have_attribute('aria-expanded', 'false')

    extras.tap()
    anchored()
    page.set_viewport_size({'width': 844, 'height': 390})
    # The top menu docks to the bottom on a short screen. Fullscreen follows the floating grip.
    page.wait_for_function('''() => {
      const box=document.querySelector('#actionsSheet').getBoundingClientRect();
      return box.top>=7 && Math.abs(box.bottom-innerHeight)<1 &&
        Math.abs(box.left+box.right-innerWidth)<1 && box.width<=460;
    }''')
    dismiss()
    page.locator('#full').tap()
    expect(page.locator('#dockGrip')).to_be_visible()
    extras = page.locator('#extras')
    # Wait for fullscreen animations and the layout observer that resets the dock.
    page.wait_for_function("() => !document.querySelector('#bar').getAnimations().length")
    page.evaluate('() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))')
    for x, y in [(843, 1), (1, 389), (843, 389)]:
        grip = page.locator('#dockGrip').bounding_box()
        page.mouse.move(grip['x'] + grip['width']/2, grip['y'] + grip['height']/2)
        page.mouse.down()
        page.mouse.move(x, y, steps=4)
        page.mouse.up()
        bar = page.locator('#bar').bounding_box()
        assert abs(bar['x'] - (0 if x == 1 else 844 - bar['width'])) < 1, bar
        assert abs(bar['y'] - (0 if y == 1 else 390 - bar['height'])) < 1, bar
        extras.tap()
        anchored(above=y > 1)
        dismiss()
    assert not errors, errors
    context.close()



def motions(browser):
    context, page, errors = setup(browser, 'light', reduced_motion='no-preference')
    stage(page)
    expect(page.locator('#quickBar')).to_be_hidden()
    # Keep control fresh while the real transitions settle between gestures.
    page.evaluate("""() => {
      let id=1, busy=false;
      window.motionFrames=setInterval(async ()=>{
        if(busy)return;
        busy=true;
        try{await feed(await records({id:++id}))}finally{busy=false}
      },500);
      const cloud=document.querySelector('#nxCloud').getContext('2d');
      const clear=cloud.clearRect.bind(cloud);
      window.cloudDraws=0;
      cloud.clearRect=(...args)=>{cloudDraws++;clear(...args)};
    }""")
    page.wait_for_function('() => cloudDraws > 0')
    pad = page.locator('#trackpad').bounding_box()
    x, y = pad['x']+pad['width']/2, pad['y']+pad['height']/2
    page.mouse.move(x, y)
    page.mouse.down()
    before_move = page.evaluate('cloudDraws')
    page.mouse.move(x + 30, y, steps=6)
    # The silk responds to touch while the pointer is moving, then eases back on release.
    page.wait_for_function('n => cloudDraws > n', arg=before_move)
    before_release = page.evaluate('cloudDraws')
    page.mouse.up()
    page.wait_for_function('n => cloudDraws > n', arg=before_release)
    tokens = page.evaluate("""() => {
      const css=getComputedStyle(document.documentElement);
      return ['ease-spring','ease-standard','dur-press','dur-ui','dur-sheet','dur-ripple']
        .map(name=>css.getPropertyValue('--'+name).trim());
    }""")
    assert tokens == ['cubic-bezier(0.22, 1, 0.36, 1)', 'cubic-bezier(0.2, 0, 0, 1)',
                      '120ms', '220ms', '300ms', '180ms'], tokens
    more = page.locator('#more')
    hitbox = more.bounding_box()
    page.mouse.move(hitbox['x']+hitbox['width']/2, hitbox['y']+hitbox['height']/2)
    page.mouse.down()
    page.wait_for_function("""() => new DOMMatrixReadOnly(
      getComputedStyle(document.querySelector('#more .ico')).transform).a===.92""")
    assert more.bounding_box() == hitbox
    page.mouse.move(1, 1)
    page.mouse.up()
    page.wait_for_function("""() => getComputedStyle(document.querySelector('#more .ico')).transform==='none'""")

    page.evaluate("""() => {
      window.feedback=[];
      const animate=Element.prototype.animate;
      Element.prototype.animate=function(frames,options){
        feedback.push([this.id||this.className,options.duration,
          [...new Set(frames.flatMap(Object.keys))].sort()]);
        return animate.call(this,frames,options);
      };
    }""")
    fn_bar(page)
    quick = page.locator('#keys button').first
    quick.tap()
    key = page.wait_for_function("() => commands.find(m=>m.type==='key')").json_value()
    page.evaluate("m=>deliver({type:'ack',seq:m.seq,leaseId:m.leaseId})", key)
    close_keyboard(page)
    for trigger, target in (('pick','filmstripTray'), ('home','accountSheet'),
                            ('settingsButton','overlaySheet'), ('historyButton','historySheet'),
                            ('more','overlaySheet'),):
        nested = trigger in ('settingsButton', 'historyButton')
        if nested:
            page.locator('#more').tap()
            page.wait_for_function('''() => !document.querySelector('#actionsSheet').getAnimations().length &&
              !document.querySelector('.sheet-backdrop').getAnimations().length''')
        opening = page.evaluate("""([trigger,target])=>{
          document.getElementById(trigger).click();
          const sheet=document.getElementById(target),mask=document.querySelector('.sheet-backdrop');
          const transitions=el=>el.getAnimations().map(a=>[a.transitionProperty,a.effect.getTiming().duration]).sort();
          return [sheet.hidden,sheet.inert,mask.hidden,transitions(sheet),transitions(mask)];
        }""", [trigger, target])
        duration = 220 if target in ('actionsSheet','filmstripTray') else 300
        # Switching between sheets keeps the backdrop mounted without replaying its fade.
        mask = [] if nested else [['opacity', 220]]
        assert opening == [False, False, False, [['opacity', duration], ['transform', duration]],
                           mask], (target, opening)
        sheet = page.locator('#'+target)
        page.wait_for_function("id => !document.getElementById(id).getAnimations().length", arg=target)
        assert sheet.evaluate('e => e.contains(document.activeElement)')
        expect(sheet.locator('[data-close] svg')).to_have_count(0)
        if target == 'actionsSheet':
            page.keyboard.press('Tab')
            closer = sheet.locator('[data-close]')
            expect(closer).to_be_focused()
            assert closer.evaluate('button => button.offsetWidth >= 44 && button.offsetHeight >= 44')
        page.keyboard.press('Escape')
        assert sheet.evaluate('e => e.inert || e.hidden')
        expect(sheet).to_be_hidden()
        expect(page.locator('.sheet-backdrop')).to_be_hidden()
        expect(page.locator('#more' if nested else '#'+trigger)).to_be_focused()

    settings(page)
    page.locator('#overlaySheet [data-open=connectionSheet]').tap()
    page.locator('#connectionSheet [data-back]').tap()
    page.wait_for_function("() => !document.querySelector('#overlaySheet').getAnimations().length")
    pending = page.evaluate("""() => {
      const sheet=document.querySelector('#overlaySheet');
      document.querySelector('.sheet-backdrop').click();
      const closing=[sheet.hidden,sheet.inert,sheet.getAnimations().length];
      document.querySelector('#more').click();
      document.querySelector('#settingsButton').click();
      return [closing,sheet.hidden,sheet.inert];
    }""")
    assert pending == [[False, True, 2], False, False], pending
    sheet = page.locator('#overlaySheet')
    page.wait_for_function("() => !document.querySelector('#overlaySheet').getAnimations().length")
    expect(sheet).to_be_visible()
    page.get_by_role('radio', name='深色').tap()
    expect(page.locator('html')).to_have_attribute('data-appearance', 'dark')
    page.get_by_role('radio', name='跟随系统').tap()
    page.keyboard.press('Escape')
    expect(sheet).to_be_hidden()

    page.locator('#home').tap()
    sheet = page.locator('#accountSheet')
    handle = sheet.locator('.sh-handle')
    page.wait_for_function("() => !document.querySelector('#accountSheet').getAnimations().length")
    box = handle.bounding_box()
    x, y = box['x'] + box['width'] / 2, box['y'] + 10
    cdp = context.new_cdp_session(page)

    def touch(kind, x=None, y=None):
        points = [] if x is None else [dict(x=x, y=y, id=1)]
        cdp.send('Input.dispatchTouchEvent', dict(type='touch'+kind, touchPoints=points))

    for delta in (22, 64):
        touch('Start', x, y)
        touch('Move', x, y + delta)
        assert sheet.evaluate("""e => [e.hasAttribute('data-dragging'),
          new DOMMatrixReadOnly(getComputedStyle(e).transform).m42,e.getAnimations().length]""") == [True, delta, 0]
        touch('End')
        if delta < 42:
            page.wait_for_function("""() => {
              const e=document.querySelector('#accountSheet');
              return !e.hidden&&!e.inert&&new DOMMatrixReadOnly(getComputedStyle(e).transform).m42===0;
            }""")
        else:
            expect(sheet).to_be_hidden()

    # Exercise the mouse path after the CDP touch drag, alongside the
    # touchscreen Fn sequence at the beginning of this test.
    page.locator('#keyboard').click()
    expect(page.locator('#kbdSheet')).to_be_visible()
    if page.locator('#fnKey').get_attribute('aria-expanded') != 'true':
        page.locator('#fnKey').click()
    expect(page.locator('#quickBar')).to_be_visible()
    quick.click()
    page.wait_for_function("() => commands.filter(m=>m.type==='key').length===2")
    page.evaluate("""() => {
      const key=commands.filter(m=>m.type==='key').at(-1);
      deliver({type:'ack',seq:key.seq,leaseId:key.leaseId});
    }""")
    page.locator('#trackpad').click()
    expect(page.locator('#keyboard')).to_have_attribute('aria-expanded', 'false')
    expect(page.locator('#kbdSheet')).to_be_hidden()
    pad = page.locator('#trackpad').bounding_box()
    page.touchscreen.tap(pad['x']+pad['width']/2, pad['y']+pad['height']/3)
    feedback = page.evaluate("""() => [commands.some(m=>m.type==='key'),commands.some(m=>m.type==='tap'),
      feedback.filter(([id])=>id.includes('quick-cap')||id==='padRipple')]""")
    assert feedback == [
        True, True, [['quick-cap', 120, ['opacity']], ['quick-cap', 120, ['opacity']],
                     ['padRipple', 180, ['opacity','transform']]]
    ], feedback

    split = page.locator('#split').bounding_box()
    x, y = split['x']+split['width']/2, split['y']+split['height']/2
    frame = page.locator('#stage')
    before = frame.evaluate('e => e.offsetHeight')
    page.mouse.move(x, y)
    reports = page.evaluate("commands.filter(m=>m.type==='viewport').length")
    page.mouse.down()
    page.mouse.move(x, y-44)
    assert frame.evaluate('e => [e.offsetHeight,Math.round(e.getBoundingClientRect().height)]') == [before, before-44]
    expect(page.locator('#work')).to_have_class(re.compile(r'\bsplit-dragging\b'))
    frame_id = page.evaluate("commands.filter(m=>m.type==='painted').at(-1)?.ack")
    page.wait_for_function("ack=>commands.filter(m=>m.type==='painted').at(-1)?.ack!==ack", arg=frame_id)
    assert page.evaluate("commands.filter(m=>m.type==='viewport').length") == reports
    page.mouse.up()
    assert abs(frame.evaluate('e => e.offsetHeight')-(before-44)) <= 1
    assert not page.locator('.split-dragging').count()
    page.wait_for_function("n=>commands.filter(m=>m.type==='viewport').length===n+1", arg=reports)
    page.locator('#full').tap()
    expect(page.locator('#full')).to_have_attribute('aria-label', '退出全屏')
    page.locator('#full').tap()
    expect(page.locator('#full')).to_have_attribute('aria-label', '全屏')
    assert page.evaluate("""() => feedback.some(([id,ms,props]) =>
        id==='bar'&&ms===220&&String(props)==='opacity')""")

    page.emulate_media(reduced_motion='reduce')
    result = page.evaluate("""() => {
      feedback.length=0;
      document.querySelector('#more').click();
      document.querySelector('#settingsButton').click();
      const sheet=document.querySelector('#overlaySheet'), mask=document.querySelector('.sheet-backdrop');
      const opening=[sheet.hidden,sheet.getAnimations().length,mask.getAnimations().length];
      document.querySelector('#theme [data-value="dark"]').click();
      document.querySelector('.sheet-backdrop').click();
      return [opening,sheet.hidden,mask.hidden,feedback.length,
        getComputedStyle(document.querySelector('#more')).transitionProperty];
    }""")
    assert result == [[False, 0, 0], True, True, 0, 'none'], result
    assert not errors, errors
    context.close()


def main():
    OUTPUT.mkdir(parents=True, exist_ok=True)
    with sync_playwright() as engine:
        executable = os.getenv('NX_BROWSER')
        browser = engine.chromium.launch(channel=None if executable else 'chrome', executable_path=executable)
        motions(browser)
        for theme in ('light', 'dark'):
            visual(browser, theme)
        narrow(browser)
        local_pointer(browser)
        gestures(browser)
        shortcuts_and_quality(browser)
        shortcut_phrases(browser)
        icon_resolutions(browser)
        landing(browser)
        draft_review(browser)
        vendor_components(browser)
        browser.close()
    print('Chrome mobile workspace: home, icons, inline search, drafts, layouts, sheets, control states, gestures, shortcuts, files, re-selection and motion contracts passed')


if __name__ == '__main__':
    main()
