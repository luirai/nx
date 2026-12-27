"""Drive the production mobile UI in Chrome with a controlled desktop peer."""
import base64
from contextlib import contextmanager
from io import BytesIO
from pathlib import Path
import sys

from PIL import Image
from playwright.sync_api import Error, expect

from ui_remote_mobile_hd import SOCKETS
from ui_remote_mobile_phase4 import CATALOG, SESSION, WINDOW_ART, fn_bar, grant, select_editor, setup, stage
from ui_remote_mobile_startup import ORIGIN, fixture

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools'))
from browser_session import browser_session


def shoot(page):
    return Image.open(BytesIO(page.screenshot(scale='css'))).convert('RGB')


def montage(images, path):
    canvas = Image.new('RGB', (390 * len(images), 844))
    for column, image in enumerate(images):
        canvas.paste(image, (390 * column, 0))
    canvas.save(path)


def assert_sheet_arch(image, top):
    y = round(top) + 5
    assert max(image.getpixel((5, y))) < 45, 'Paper escaped the left corner of the sheet'
    assert max(image.getpixel((image.width-6, y))) < 45, 'Paper escaped the right corner of the sheet'
    assert min(image.getpixel((image.width//2, y))) > 220, 'The middle of the arch should remain filled'


@contextmanager
def arrow_controls(browser):
    context, page, errors = setup(browser, 'light')
    try:
        stage(page)
        fn_bar(page)
        cdp = context.new_cdp_session(page)
        def touch(direction=None):
            points = []
            if direction:
                box = page.locator(f'#arrowKeys [data-key=Arrow{direction}]').bounding_box()
                points = [{'x': box['x'] + box['width']/2, 'y': box['y'] + box['height']/2}]
            cdp.send('Input.dispatchTouchEvent',
                     {'type': 'touchStart' if points else 'touchEnd', 'touchPoints': points})
        yield page, touch
        assert not errors, errors
    finally:
        context.close()


def check_arrow_release_with_late_ack(browser):
    with arrow_controls(browser) as (page, touch):
        touch('Up')
        touch()
        first = page.wait_for_function("() => commands.find(m=>m.type==='key'&&m.value==='ArrowUp')").json_value()
        touch('Right')
        # The repeat becomes eligible while the Up tap still owns the receipt slot.
        page.wait_for_timeout(480)
        touch()
        keys = "() => commands.filter(m=>m.type==='key').map(m=>m.value)"
        assert page.evaluate(keys) == ['ArrowUp']
        page.evaluate("m=>deliver({...m,type:'ack'})", first)
        page.wait_for_timeout(120)
        assert page.evaluate(keys) == ['ArrowUp'], 'A late ACK sent a repeat from the released press'


def check_arrow_tap_after_other_hold(browser):
    with arrow_controls(browser) as (page, touch):
        page.evaluate("""() => {
          window.addEventListener('pointerup', e => {
            if(e.target.closest('#arrowKeys [data-key="ArrowRight"]')) window.arrowReleasedAt = e.timeStamp;
          }, true);
          window.addEventListener('click', e => {
            if(e.target.closest('#arrowKeys [data-key="ArrowLeft"]')) window.arrowTapDelay = e.timeStamp - arrowReleasedAt;
          }, true);
        }""")
        touch('Right')
        first = page.wait_for_function("() => commands.find(m=>m.type==='key'&&m.value==='ArrowRight')").json_value()
        touch()
        touch('Left')
        touch()
        assert 0 <= page.evaluate('arrowTapDelay') < 350, 'The other key must be tapped within the suppression window'
        page.evaluate("m=>deliver({...m,type:'ack'})", first)
        keys = page.evaluate("commands.filter(m=>m.type==='key').map(m=>m.value)")
        assert keys == ['ArrowRight', 'ArrowLeft'], 'The second direction must send once after the held key receipt'


def exercise(browser, output=None):
    sockets = SOCKETS.replace("JSON.stringify({type:'pong'})",
                              "JSON.stringify({type:'pong',nonce:message.nonce})")
    artwork = WINDOW_ART.replace("!roi && kind === 'jpeg'", "!roi && kind === 'jpeg' && mediaEpoch !== 2")
    sockets = sockets.replace("  const image = await", artwork + "  const image = await")
    context, page, _ = fixture(browser, init=sockets, replies=[(200, SESSION)], mock_socket=False, dpr=1)
    page.set_default_timeout(5000)
    errors = []
    page.on('pageerror', lambda error: errors.append(str(error)))
    cdp = context.new_cdp_session(page)
    recording = []
    if output:
        def capture(frame):
            try:
                cdp.send('Page.screencastFrameAck', {'sessionId': frame['sessionId']})
            except Error:
                if not page.is_closed():
                    raise
            recording.append((frame['metadata']['timestamp'], base64.b64decode(frame['data'])))
        cdp.on('Page.screencastFrame', capture)
    page.goto(ORIGIN + '/')
    page.wait_for_function('() => !!window.ctl')
    listing = {**CATALOG, 'continuity': 'v1'}
    page.evaluate('deliver', listing)
    home = page.locator('#windowHome')
    expect(home.locator('.window-find')).to_be_visible()
    expect(page.locator('#homeSettings')).to_be_visible()
    if output:
        expect(page.locator('#startup')).to_be_hidden()
        page.wait_for_timeout(550)
        dark = shoot(page)
    page.emulate_media(color_scheme='light')
    expect(page.locator('html')).to_have_attribute('data-appearance', 'light')
    if output:
        page.wait_for_timeout(260)
        light = shoot(page)
        cast_options = {'format': 'jpeg', 'quality': 80, 'maxWidth': 390, 'maxHeight': 844}
        cdp.send('Page.startScreencast', cast_options)

    def back():
        page.evaluate('history.back()')

    def touch(kind, x=0, y=0):
        cdp.send('Input.dispatchTouchEvent', {
            'type': kind, 'touchPoints': [{'x': x, 'y': y}] if kind != 'touchEnd' else []})

    def swipe(x, y, dx, dy, snapshot=False):
        touch('touchStart', x, y)
        for i in range(1, 7):
            touch('touchMove', x + dx*i/6, y + dy*i/6)
        shot = shoot(page) if snapshot else None
        touch('touchEnd')
        return shot

    def command(kind, count=1):
        return page.wait_for_function(
            '([type,n])=>commands.filter(m=>m.type===type).length>=n&&commands.filter(m=>m.type===type).at(-1)',
            arg=[kind, count]).json_value()

    page.locator('#homeSettings').tap()
    settings = page.locator('#overlaySheet')
    expect(settings).to_be_visible()
    expect(page.locator('#fullSlot')).to_be_hidden()
    settings.locator('[data-open="aboutSheet"]').tap()
    expect(page.locator('#aboutSheet.is-shown')).to_be_visible()
    back()
    expect(page.locator('#overlaySheet.is-shown')).to_be_visible()
    back()
    expect(settings).to_be_hidden()
    home.locator('.window-find').tap()
    expect(page.locator('#windowSearch')).to_be_focused()
    page.locator('#windowSearch').fill('workspace')
    expect(page.locator('#choices [data-target=terminal]')).to_be_visible()
    if output:
        page.wait_for_timeout(220)
    search_shot = shoot(page) if output else None
    page.locator('.window-clear').tap()
    expect(page.locator('#windowSearch')).to_have_value('')
    page.locator('.window-cancel').tap()
    expect(home).not_to_have_class('searching')
    if output:
        page.wait_for_timeout(220)
        collapsed_shot = shoot(page)

    grant(page, select_editor(page))
    page.locator('#keyboard').tap()
    page.locator('#systemText').fill('草稿保持')
    back()
    expect(page.locator('#kbdSheet')).to_be_hidden()
    page.locator('#more').tap()
    expect(page.locator('#overlaySheet.is-shown')).to_be_visible()
    settings.evaluate('el=>Promise.allSettled(el.getAnimations().map(a=>a.finished))')
    sheet_top = settings.bounding_box()['y']
    settings.locator('[data-open="aboutSheet"]').tap()
    child = page.locator('#aboutSheet')
    expect(child).to_have_class('overlay-sheet is-shown')
    paused = page.evaluate("""() => {
      const sheets = [document.querySelector('#overlaySheet'), document.querySelector('#aboutSheet')];
      window.sheetTransitions = sheets.flatMap(sheet => sheet.getAnimations());
      for (const transition of sheetTransitions) {
        transition.pause();
        transition.currentTime = transition.effect.getTiming().duration * .35;
      }
      return sheets.map(sheet => new DOMMatrix(getComputedStyle(sheet).transform).m41);
    }""")
    assert paused[0] < 0 < paused[1]
    assert_sheet_arch(shoot(page), sheet_top)
    page.evaluate('sheetTransitions.forEach(transition => transition.play())')
    child.evaluate('el=>Promise.allSettled(el.getAnimations().map(a=>a.finished))')
    rect = child.bounding_box()
    right_shot = swipe(rect['x'] + 95, rect['y'] + 24, 170, 1, True)
    assert_sheet_arch(right_shot, rect['y'])
    expect(page.locator('#overlaySheet.is-shown')).to_be_visible()
    settings.evaluate('el=>Promise.allSettled(el.getAnimations().map(a=>a.finished))')
    rect = settings.locator('.sh-handle').bounding_box()
    down_shot = swipe(rect['x'] + rect['width']/2, rect['y'] + 4, 0, 135, True)
    expect(settings).to_be_hidden()

    status_seq = 0
    def status(state, *, kind='pong', epoch=11, media_epoch=1, **extra):
        nonlocal status_seq
        status_seq += 1
        page.evaluate('deliver', dict(type=kind, windowId='editor', media_epoch=media_epoch,
                                      epoch=epoch, generation=epoch, protection=epoch,
                                      targetState=state, hostInstanceId='desktop', statusSeq=status_seq, **extra))

    page.locator('#more').tap()
    page.locator('#viewOnly').tap()
    assert command('viewOnly')['viewOnly']
    status('input_unavailable', kind='viewOnly', viewOnly=True)
    expect(page.locator('#viewOnly')).to_have_attribute('aria-checked', 'true')
    expect(page.locator('#keyboard')).to_be_disabled()
    expect(page.locator('#plane canvas')).to_be_visible()
    view_shot = shoot(page) if output else None
    page.locator('#viewOnly').tap()
    assert not command('viewOnly', 2)['viewOnly']
    status('ready', kind='viewOnly', epoch=12, viewOnly=False)
    back()
    expect(settings).to_be_hidden()
    page.evaluate('async () => feed(await records({id:2,epoch:12}))')
    grant(page, command('acquire', 2))
    if output:
        cdp.send('Page.stopScreencast')
    page.evaluate('async () => feed(await records({id:3,epoch:12,shape:[2400,1440],overlay:true}))')
    box = page.locator('#trackpad').bounding_box()
    touch('touchStart', box['x'] + box['width']/2, box['y'] + box['height']/2)
    expect(page.locator('#cursorCue')).to_be_visible()
    touch('touchEnd')
    if page.locator('#kbdSheet').get_attribute('inert') is not None:
        page.locator('#keyboard').tap()
    expect(page.locator('#systemText')).to_have_value('草稿保持')
    page.locator('#fnKey').tap()
    arrow = page.locator('#arrowKeys [data-key=ArrowRight]')
    expect(arrow).to_be_enabled()
    page.evaluate("""() => {
      const send=ctl.send.bind(ctl);
      ctl.send=raw=>{
        send(raw);const m=JSON.parse(raw);
        if(m.type==='key')setTimeout(()=>deliver({...m,type:'ack'}),65);
      };
    }""")
    arrow.tap()
    command('key')
    rect = arrow.bounding_box()
    touch('touchStart', rect['x'] + rect['width']/2, rect['y'] + rect['height']/2)
    command('key', 4)
    touch('touchEnd')
    count = page.evaluate("commands.filter(m=>m.type==='key').length")
    page.wait_for_timeout(240)
    assert page.evaluate("commands.filter(m=>m.type==='key').length") == count

    page.evaluate('async () => feed(await records({id:4,epoch:12,shape:[2400,1440],overlay:true}))')
    page.locator('#commitText').tap()
    text = command('text')
    query = command('operationStatus')
    for key in ('operationId', 'segmentIndex', 'windowId', 'media_epoch', 'generation'):
        assert text[key] == query[key]
    page.evaluate('deliver', {'type': 'operationReceipt', 'windowId': 'editor',
                             'operationId': text['operationId'], 'segmentIndex': text['segmentIndex'],
                             'operationStatus': 'unknown'})
    expect(page.locator('#systemText')).to_have_value('草稿保持')

    page.locator('#resumeInput').tap()
    if page.locator('#kbdSheet').get_attribute('inert') is not None:
        page.locator('#keyboard').tap()
    uploads = []
    def save(route):
        request = route.request.post_data_json
        uploads.append(request['action'])
        payload = base64.urlsafe_b64decode(request.get('bytes', '') + '===')
        reply = {'ok': True, 'received': request.get('offset', 0) + len(payload)}
        if request['action'] == 'finish':
            reply.update(name='计划.txt', reference='D:\\Inbox\\计划.txt')
        route.fulfill(json=reply, headers={'X-NX': '2'})
    page.route('**/v2/files/upload', save)
    with page.expect_file_chooser() as chooser:
        page.locator('#files').tap()
    chooser.value.set_files({'name': '计划.txt', 'mimeType': 'text/plain', 'buffer': b'plan'})
    picker_resume = command('mediaResume')
    status('ready', kind='mediaResume', epoch=13, visibilitySeq=picker_resume['visibilitySeq'], mediaPaused=False)
    page.evaluate('async () => feed(await records({id:1,epoch:13}))')
    grant(page, command('acquire', 3))
    page.locator('#commitText').tap()
    path_input = command('text', 2)
    expect(page.locator('#fileStatus')).to_have_text('已存到电脑 · 手机收件箱')
    assert path_input['value'].startswith('"D:\\Inbox\\')
    page.evaluate('m=>deliver({...m,type:"rejected",error:"focus_denied"})', path_input)
    expect(page.locator('#attachments .attachment')).to_have_count(1)
    expect(page.locator('#systemText')).to_have_value('草稿保持')
    assert uploads.count('finish') == 1

    back()
    expect(page.locator('#kbdSheet')).to_be_hidden()
    page.locator('#more').tap()
    settings.locator('[data-open="connectionSheet"]').tap()
    page.evaluate("""() => {
      Object.defineProperty(document,'hidden',{configurable:true,value:true});
      document.dispatchEvent(new Event('visibilitychange'));
    }""")
    paused = command('mediaPause', 2)
    expect(page.locator('#connectionSheet.is-shown')).to_be_visible()
    page.evaluate("""() => {
      Object.defineProperty(document,'hidden',{configurable:true,value:false});
      document.dispatchEvent(new Event('visibilitychange'));
    }""")
    resumed = command('mediaResume', 2)
    assert resumed['visibilitySeq'] > paused['visibilitySeq']
    status('capture_wait', kind='mediaResume', epoch=13, visibilitySeq=resumed['visibilitySeq'], mediaPaused=False)
    expect(page.locator('#connectionSheet.is-shown')).to_be_visible()
    assert not page.locator('#systemText').evaluate('el=>document.activeElement===el')
    back()
    expect(page.locator('#overlaySheet.is-shown')).to_be_visible()
    back()
    expect(settings).to_be_hidden()
    if page.locator('#kbdSheet').get_attribute('inert') is None:
        back()
        expect(page.locator('#kbdSheet')).to_be_hidden()

    def choose(target, epoch, serial):
        page.locator('#pick').tap()
        expect(page.locator('#filmstripTray .window-find')).to_be_visible()
        if output:
            sheet = page.locator('#filmstripTray')
            sheet.evaluate('el=>Promise.allSettled(el.getAnimations().map(a=>a.finished))')
            montage([light, dark, shoot(page)], output / '01-landing-unified-light-dark.png')
        page.locator('#filmstripTray .window-find').tap()
        page.locator('#windowSearch').fill('项目文档')
        page.locator(f'#choices [data-target={target}]').tap()
        select = command('selectTarget', serial)
        page.evaluate('deliver', dict(select, type='targetSelected', epoch=epoch))
        page.evaluate("async ([mediaEpoch,epoch]) => feed(await records({id:1,mediaEpoch,epoch,color:'#273a51'}))",
                      [select['media_epoch'], epoch])
        expect(page.locator('#plane canvas')).to_be_visible()
        return select

    if output:
        cdp.send('Page.startScreencast', cast_options)
    choose('browser', 12, 1)
    expect(page.locator('#filmstripTray')).to_be_hidden()
    box = page.locator('#pick').bounding_box()
    swipe(box['x'] + max(4, box['width'] - 12), box['y'] + box['height']/2, -37, 0)
    flashed = command('selectTarget', 2)
    assert flashed['windowId'] == 'editor'
    page.evaluate('deliver', dict(flashed, type='targetSelected', epoch=13))
    page.evaluate('async mediaEpoch => feed(await records({id:1,mediaEpoch,epoch:13}))', flashed['media_epoch'])
    expect(page.locator('#plane canvas')).to_be_visible()
    if output:
        expect(page.locator('#switchMotion')).to_be_hidden()
        cdp.send('Page.stopScreencast')

    status('minimized', epoch=13, media_epoch=flashed['media_epoch'])
    expect(page.locator('#targetNoticeText')).to_have_text('窗口已最小化')
    expect(page.locator('#switchMotion')).to_be_hidden()
    page.locator('#restoreWindow').tap()
    assert command('restoreWindow')['generation'] == 13
    status('protected', epoch=13, media_epoch=flashed['media_epoch'], mediaProtected=True)
    expect(page.locator('#plane canvas')).to_be_hidden()
    assert page.evaluate("document.querySelector('#plane canvas').getContext('2d').getImageData(0,0,1,1).data[3]") == 0
    expect(page.locator('#targetNoticeText')).to_contain_text('电脑已锁定')
    page.evaluate('deliver', {'type': 'pong', 'targetState': 'capture_wait',
                             'hostInstanceId': 'desktop', 'statusSeq': status_seq+1})
    page.wait_for_function('()=>opens>=2')
    page.wait_for_function('()=>hello.media_epoch>3')
    active_epoch = page.evaluate('hello.media_epoch')
    status_seq += 1
    status('destroyed', epoch=13, media_epoch=active_epoch, targetGone=active_epoch)
    expect(page.locator('#targetNoticeText')).to_have_text('窗口已关闭')
    expect(page.locator('#otherWindow')).to_be_visible()
    back()
    expect(page.locator('#screen')).to_have_class('landing')

    page.evaluate('deliver', {'type': 'busy', 'reason': 'taken_over'})
    expect(page.locator('#controlBusy')).to_be_visible()
    count = len(page.evaluate("commands.filter(m=>m.csrf)"))
    page.wait_for_timeout(950)
    assert len(page.evaluate("commands.filter(m=>m.csrf)")) == count
    page.locator('#takeover').tap()
    page.wait_for_function("()=>commands.some(m=>m.csrf&&m.takeover===true)")
    assert not errors, errors
    if output:
        montage([search_shot, collapsed_shot, down_shot, right_shot, view_shot],
                output / '02-search-morph-and-gestures.png')
        frames = []
        start = recording[0][0]
        for index, (timestamp, image) in enumerate(recording):
            if index and timestamp-recording[index-1][0] > .27:
                start += timestamp-recording[index-1][0]-.27
            target = round((timestamp-start)*24)
            if target < len(frames):
                continue
            frame = Image.open(BytesIO(image)).convert('RGB').quantize(colors=40)
            if frames:
                frames.extend([frames[-1]] * (target-len(frames)))
            frames.append(frame)
        frames[0].save(output / '03-item211-interactions.gif', save_all=True,
                       append_images=frames[1:], duration=[50 if i%6 == 5 else 40 for i in range(len(frames))],
                       loop=0, optimize=True)
    context.close()
    print('Item 211 Chrome navigation, gestures, input and continuity passed')


if __name__ == '__main__':
    destination = Path(sys.argv[2]) if len(sys.argv) > 2 else None
    if destination:
        destination.mkdir(parents=True, exist_ok=True)
    with browser_session(sys.argv[1]) as chrome:
        check_arrow_release_with_late_ack(chrome)
        check_arrow_tap_after_other_hold(chrome)
        print('Arrow repeats stop on release and the next direction tap sends once')
        exercise(chrome, destination)
