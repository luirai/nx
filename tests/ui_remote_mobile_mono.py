"""Phone launch, hand-off to a real window, keyboard and layout smoke tests."""
import os
from io import BytesIO
from PIL import Image
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from ui_remote_mobile_phase4 import (
    CATALOG, close_keyboard, draft_review, fn_bar, grant, setup, shortcut_phrases,
    shortcuts_and_quality, stage, gestures, select_editor, local_pointer,
)


def refresh_draft(browser):
    ctx, page, errors = setup(browser, 'light', 390, 685)
    try:
        def reload():
            page.reload()
            page.wait_for_function('() => !!window.ctl')
            page.evaluate('deliver', CATALOG)
            stage(page)
            page.locator('#keyboard').tap()
        stage(page)
        page.locator('#keyboard').tap()
        draft = page.locator('#systemText')
        value = '测'*255+'🌳\n第二行\t'+('长文本\n'*95)
        draft.fill(value)
        with page.expect_file_chooser() as files:
            page.locator('#files').tap()
        files.value.set_files({'name':'本地附件.pdf','mimeType':'application/pdf','buffer':b'abc'})
        expect(page.locator('#attachments .attachment')).to_have_count(1)
        reload()
        expect(draft).to_have_value(value)
        expect(page.locator('#attachments .attachment')).to_have_count(0)
        assert page.evaluate("commands.every(c=>!['key','text'].includes(c.type))")
        page.locator('#commitText').tap()
        for i in range(3):
            msg = page.wait_for_function("i=>commands.filter(c=>c.type==='text')[i]", arg=i).json_value()
            assert msg['value'] == value[256*i:256*(i+1)]
            page.evaluate("c=>deliver({type:'ack',leaseId:c.leaseId,seq:c.seq})", msg)
            expect(draft).to_have_value(value[256*(i+1):])
        assert page.evaluate("commands.every(c=>c.type!=='key')")
        reload()
        expect(draft).to_have_value('')
        draft.fill('未发送')
        page.evaluate("deliver", {**CATALOG, "stopped": True, "windows": []})
        assert not page.evaluate("sessionStorage.getItem('nx.mobile.text.v1')")
        assert not errors, errors
        print('OK refresh with text only, packet boundaries, multiline, revoke', flush=True)
    finally:
        ctx.close()


def display_theme(browser):
    ctx, page, errors = setup(browser, 'light', 390, 685, appearance=None)
    try:
        expect(page.locator('html')).to_have_attribute('data-appearance', 'dark')
        rows = [dict(w) for w in CATALOG['windows']]
        rows[-1].update(title='主屏 · 2880 × 1920',primary=True)
        rows.append(dict(id='display-b',kind='display',title='副屏 · 2560 × 1440',label='整个桌面 · 副屏'))
        rows[0]['iconPngHd'] = page.evaluate("""()=>{const c=document.createElement('canvas');
            c.width=c.height=128;const p=c.getContext('2d');p.fillStyle='#f7f7f7';
            p.fillRect(10,40,108,48);return c.toDataURL().split(',')[1]}""")
        page.evaluate('deliver',{**CATALOG,'windows':rows})
        expect(page.locator('.app-slide .win-icon.pale canvas')).to_be_visible()
        page.locator('#homeSettings').tap()
        page.locator('[data-open=appearanceSheet]').tap()
        page.locator('#theme [data-value=light]').tap()
        page.locator('#appearanceSheet [data-back]').tap()
        expect(page.locator('html')).to_have_attribute('data-appearance', 'light')
        page.evaluate('history.back()')
        expect(page.locator('#overlaySheet')).to_be_hidden()
        windows = page.locator('.app-slide[aria-label="整个桌面，2 个屏幕"]')
        expect(windows.locator('.windows svg')).to_be_visible()
        windows.tap()
        expect(page.locator('[data-target=desktop]')).to_contain_text('2880 × 1920')
        expect(page.locator('[data-target=display-b]')).to_contain_text('副屏')
        page.locator('.app-slide[aria-label^="项目笔记"]').tap()
        stage(page)
        badge = page.locator('#activeIcon .pale')
        expect(badge).to_be_visible()
        assert badge.evaluate("el=>getComputedStyle(el).backgroundColor!=='rgba(0, 0, 0, 0)'")
        assert not errors, errors
        print('OK default dark, light icon contrast and two physical displays', flush=True)
    finally:
        ctx.close()


def picker_background(browser):
    """A native chooser can hide the browser and reconnect the media carrier."""
    ctx, p, errors = setup(browser, 'light', 390, 685)
    try:
        stage(p)
        p.locator('#keyboard').tap()
        p.locator('#systemText').fill('文件草稿')
        with p.expect_file_chooser() as c:
            p.locator('#files').tap()
        p.evaluate("""() => {
          Object.defineProperty(document, 'hidden', {value:true,configurable:true});
          document.dispatchEvent(new Event('visibilitychange'));
        }""")
        c.value.set_files({'name':'文稿.pdf','mimeType':'application/pdf','buffer':b'abc'})
        expect(p.locator('#attachments .attachment')).to_have_count(1)
        p.evaluate("""() => {
          delete document.hidden;
          document.dispatchEvent(new Event('visibilitychange'));
        }""")
        p.wait_for_function("()=>ctl.readyState===1")
        p.evaluate('deliver', CATALOG)
        p.wait_for_function("()=>opens===2")
        p.evaluate('async()=>feed(await records({id:1,epoch:12}))')
        claim = p.wait_for_function("()=>commands.filter(m=>m.type==='acquire'&&m.epoch===12).at(-1)").json_value()
        grant(p, claim)
        expect(p.locator('#attachments .attachment')).to_be_visible()
        expect(p.locator('#systemText')).to_have_value('文件草稿')
        close_keyboard(p)
        p.locator('#keyboard').tap()
        expect(p.locator('#attachments .attachment')).to_have_text('文稿.pdf')
        expect(p.locator('#systemText')).to_have_value('文件草稿')
        assert p.evaluate("commands.every(m=>!['key','text','tap'].includes(m.type))")

        assert not errors, errors
        print('OK draft survives picker background and same-session reconnect', flush=True)
    finally:
        ctx.close()


def keyboard_paint(browser):
    """An invisible editor can retain both its focus and its click target."""
    for theme, motion in [('light', 'no-preference'), ('dark', 'no-preference'), ('dark', 'reduce')]:
        ctx, p, errors = setup(browser, theme, 390, 844, reduced_motion=motion)
        try:
            stage(p)
            p.locator('#keyboard').tap()
            field, send = p.locator('#systemText'), p.locator('#commitText')
            field.fill('检查输入')
            # Simulate a keyboard that changes only the visual viewport.
            p.evaluate("""() => {
              Object.defineProperty(visualViewport,'height',{value:415,configurable:true});
              visualViewport.dispatchEvent(new Event('resize'));
            }""")
            for shortcuts in [False, True]:
                if shortcuts:
                    p.locator('#fnKey').tap()
                p.wait_for_function("""() => document.querySelector('#kbdSheet').getAnimations({subtree:true})
                    .every(a=>a.playState!=='running')""")
                expect(field).to_be_focused()
                expect(send).to_be_enabled()
                # Check the final composited pixels. A pointer-events:none
                # overlay is invisible to DOM hit tests and accessibility APIs.
                with Image.open(BytesIO(p.screenshot(scale='css'))) as shot:
                    for item in (field, send):
                        box=item.bounding_box()
                        assert box['y']>=0 and box['y']+box['height']<=415.5, box
                        left,top=round(box['x'])+6,round(box['y'])+6
                        samples=[shot.getpixel((x,y))[0] for x in range(left,left+32)
                                 for y in range(top,top+28)]
                        assert max(samples)-min(samples)>90, (theme,shortcuts,item,box)
            field.evaluate("""el=>{el.blur(); requestAnimationFrame(()=>el.focus({preventScroll:true}))}""")
            p.wait_for_function("()=>document.activeElement.id==='systemText'")
            expect(field).to_have_value('检查输入')
            p.locator('#pad').tap()
            expect(p.locator('#kbdSheet')).to_be_hidden()
            assert p.evaluate("commands.every(m=>!['tap','text','key'].includes(m.type))")
            assert not errors,errors
        finally:
            ctx.close()
    print('OK system keyboard compositing after motion, light/dark, shortcuts, transient blur',flush=True)


def pan_at_edge(browser):
    """Dragging towards an edge carries the cropped viewport, never the zoom level."""
    ctx, p, errors = setup(browser, 'light', 390, 844)
    try:
        stage(p)
        screen = p.locator('#pad').bounding_box()
        pad = p.locator('#trackpad').bounding_box()
        plane = p.locator('#plane')
        cdp = ctx.new_cdp_session(p)
        for kind, gap in [('Start', 34), ('Move', 102), ('End', 0)]:
            points = [{'id': i, 'x': screen['x'] + screen['width']/2 + sign*gap,
                       'y': screen['y'] + screen['height']/2} for i, sign in enumerate([-1, 1], 1)] if gap else []
            cdp.send('Input.dispatchTouchEvent', {'type': 'touch' + kind, 'touchPoints': points})
        initial = plane.bounding_box()
        assert initial['width'] > 2.9*screen['width']
        x, y = pad['x']+40, pad['y']+36
        def move(x, y):
            p.mouse.move(x, y)
        move(x, y)
        p.mouse.down()
        move(x+12, y+10)
        still = plane.bounding_box()
        assert abs(still['x']-initial['x']) < 1 and abs(still['y']-initial['y']) < 1
        move(x+168, y+132)
        first = plane.bounding_box()
        move(x+235, y+186)
        second = plane.bounding_box()
        assert second['x'] < first['x'] < initial['x'] and second['y'] < first['y'] < initial['y'], (initial, first, second)
        move(x+204, y+162)
        p.mouse.up()
        assert plane.bounding_box() == second
        p.wait_for_function("()=>commands.some(m=>m.type==='viewport'&&m.viewport.zoom>=295&&m.viewport.roi[0]>3500)")
        for n, direction in enumerate((1, -1), 2):
            p.evaluate('async id=>feed(await records({id}))', n)
            ax, ay = (x, y) if direction==1 else (x+265, y+215)
            for _ in range(4):
                move(ax, ay)
                p.mouse.down()
                p.mouse.move(ax+direction*262, ay+direction*210, steps=6)
                p.mouse.up()
            last = plane.bounding_box()
            for pos, size in [('x','width'), ('y','height')]:
                assert abs(last[size]-initial[size]) < 1
                delta = last[pos]-screen[pos]+(last[size]-screen[size] if direction==1 else 0)
                assert abs(delta)<1, (last, screen)
        assert not errors and p.evaluate("commands.every(m=>!['tap','wheel'].includes(m.type))"), errors
        print('OK edge pan, stop, reverse and clamp at original zoom', flush=True)
    finally:
        ctx.close()


def edit_focus(browser):
    ctx, p, errors = setup(browser, 'dark', 390, 685, reduced_motion='no-preference')
    try:
        stage(p)
        pad = p.locator('#pad').bounding_box()
        base = p.locator('#plane').bounding_box()['width']
        def tap():
            p.touchscreen.tap(pad['x'] + pad['width'] * .62, pad['y'] + pad['height'] * .64)
            return p.evaluate("commands.filter(m=>m.type==='tap').at(-1).seq")
        def frame(n, seq, pos):
            p.evaluate("async args=>feed(await records(args))",
                       dict(id=n, editFocusSeq=seq, editFocus=pos))
        point = [1140, 690]
        seq = tap()
        frame(2, seq - 1, point)
        frame(3, seq, [1920, 690])
        assert abs(p.locator('#plane').bounding_box()['width'] - base) < 1
        frame(4, seq, point)
        p.wait_for_function("()=>commands.some(m=>m.type==='viewport'&&m.viewport.zoom===215&&m.viewport.roi)")
        plane = p.locator('#plane').bounding_box()
        for key, axis, u in [('x','width',point[0]/1920),('y','height',point[1]/1200)]:
            assert abs(plane[key]+u*plane[axis]-pad[key]-pad[axis]/2)<2, plane
        frame(5, tap(), None)
        p.wait_for_function("w=>Math.abs(document.querySelector('#plane').getBoundingClientRect().width-w)<1", arg=base)
        frame(6, tap(), point)
        p.wait_for_function("w=>document.querySelector('#plane').getBoundingClientRect().width>2.1*w", arg=base)
        p.locator('#keyboard').tap()
        close_keyboard(p)
        p.wait_for_function("w=>Math.abs(document.querySelector('#plane').getBoundingClientRect().width-w)<1", arg=base)
        assert not errors, errors
        print('OK focus zoom, invalid/stale hints, blur, keyboard and ROI', flush=True)
    finally:
        ctx.close()


def quick_input(browser):
    context, page, errors = setup(browser, 'light', 390, 685)
    try:
        stage(page)
        fn_bar(page)
        field = page.locator('#systemText')
        field.fill('手机草稿')
        for width in [320, 390]:
            page.set_viewport_size({'width': width, 'height': 344})
            page.wait_for_function("""() => {
              const keys=[...document.querySelectorAll('#arrowKeys button,#selectAll,#manageShortcuts')];
              const text=document.querySelector('#systemText').getBoundingClientRect();
              return keys.length===8 && keys.every(key => {
                const rect=key.getBoundingClientRect();
                return rect.width>=44 && rect.height>=44 && rect.left>=0 && rect.right<=innerWidth
                  && rect.top>=text.bottom && rect.bottom<=innerHeight
                  && key.contains(document.elementFromPoint(rect.x+rect.width/2,rect.y+rect.height/2));
              });
            }""")
        buttons = {
            'ArrowLeft': '向左', 'ArrowUp': '向上', 'ArrowDown': '向下', 'ArrowRight': '向右',
            'Backspace': '电脑退格，删除光标前的字符', 'Delete': '电脑向后删除，删除光标后的字符',
            'Ctrl+A': '全选电脑输入框内容',
        }
        for index, (key, label) in enumerate(buttons.items()):
            node = page.locator(f'#quickBar [data-key="{key}"]')
            expect(node).to_have_accessible_name(label)
            node.tap()
            message = page.wait_for_function("i=>commands.filter(m=>m.type==='key')[i]", arg=index).json_value()
            assert (message['value'],message['windowId'],message['leaseId']) == (key,'editor','fixture')
            page.evaluate("m=>deliver({type:'ack',seq:m.seq,leaseId:m.leaseId})", message)
            expect(field).to_be_focused()
            expect(field).to_have_value('手机草稿')
        # Custom shortcuts keep their draft guard. A hold never repeats deletion.
        page.locator('#keys button').first.tap()
        field.dispatch_event('compositionstart')
        page.locator('#arrowKeys [data-key=Delete]').tap()
        field.dispatch_event('compositionend')
        page.locator('#arrowKeys [data-key=Backspace]').click(delay=605)
        assert page.evaluate("commands.filter(m=>['text','key'].includes(m.type)).map(m=>m.value)") == list(buttons)
        expect(field).to_have_value('手机草稿')
        field.fill('')
        # A canceled horizontal swipe and a long hold must not eat the next local action.
        rail = page.locator('#keys').bounding_box()
        y = rail['y'] + rail['height']/2
        page.mouse.move(rail['x'] + rail['width'] - 20, y)
        page.mouse.down()
        page.mouse.move(rail['x'] + 30, y, steps=8)
        page.mouse.up()
        page.locator('#manageShortcuts').tap()
        expect(page.locator('#shortcutSheet')).to_be_visible()
        expect(page.locator('#addShortcut')).to_be_hidden()
        assert page.evaluate("commands.filter(m=>m.type==='key').length") == len(buttons)
        page.set_viewport_size({'width':390,'height':685})
        page.wait_for_function("() => document.getElementById('shortcutSheet').getAnimations({subtree:true}).every(a=>a.playState!=='running')")
        first, second = [page.locator('.reorder').nth(i).bounding_box() for i in range(2)]
        page.mouse.move(first['x']+14, first['y']+18)
        page.mouse.down()
        page.mouse.move(second['x']+14, second['y']+34, steps=5)
        page.mouse.up()
        expect(page.locator('.chord').first).to_have_text('Tab')
        page.keyboard.press('Escape')
        fn_bar(page)
        page.locator('#arrowKeys button').first.click(delay=605)
        page.locator('#manageShortcuts').tap()
        expect(page.locator('#shortcutSheet')).to_be_visible()
        assert page.evaluate("commands.filter(m=>m.type==='key').length") == len(buttons)
        assert not errors, errors
        print('OK desktop arrows, delete, select all, draft, swipe, long press, settings, sorting', flush=True)
    finally:
        context.close()


def check(browser, width, height, theme, reduced):
    context, page, errors = setup(browser, theme, width, height, reduced_motion=reduced)
    output = Path(os.environ.get('NX_SCREENSHOTS', '_wip/mobile-mono'))
    output.mkdir(parents=True, exist_ok=True)
    def capture(label):
        page.wait_for_timeout(510 if reduced == 'no-preference' else 90)
        assert not errors, errors
        assert page.evaluate("""()=>[...document.querySelectorAll('*')].every(el=>{
          const style=getComputedStyle(el);
          return !/auto|scroll/.test(style.overflow)||style.scrollbarWidth==='none';
        })""")
        page.screenshot(path=output / f'{label}-{width}-{height}.png', scale='css')
    try:
        capture('home')
        expect(page.locator('#choices .app-slide')).to_have_count(4)
        page.locator('#pick').tap()
        expect(page.locator('#windowSearch')).to_be_focused()
        page.locator('#windowSearch').fill('项目文档')
        expect(page.locator('.win-row[data-target=browser]')).to_have_count(1)
        page.locator('#pick').tap()
        stage(page)
        capture('pad')
        pad = page.locator('#trackpad').bounding_box()
        picture = page.locator('#plane').bounding_box()
        assert pad['height'] > 95 and pad['width'] > 198, pad
        if width > height:
            assert picture['x'] + picture['width'] <= pad['x'] + 1
        else:
            assert picture['y'] + picture['height'] <= pad['y'] + 1
        grip = page.locator('#split').bounding_box()
        x, y = grip['x']+grip['width']/2, grip['y']+grip['height']/2
        page.mouse.move(x, y)
        page.mouse.down()
        axis = 'x' if width>height else 'y'
        for delta in (-50, -24, -60):
            page.mouse.move(x+(delta if width>height else 0), y+(delta if width<=height else 0))
            moving = page.locator('#plane').bounding_box()
            edge = page.locator('#split').bounding_box()
            assert abs(edge[axis]-grip[axis]-delta) < 1
            if width>height:
                assert moving['x']+moving['width']<=edge['x']+1, (moving, edge)
            else:
                assert moving['y']+moving['height']<=edge['y']+1, (moving, edge)
        page.mouse.move(x, y)
        page.mouse.up()
        page.locator('#pick').tap()
        capture('tray')
        expect(page.locator('[aria-current=true][data-target=editor]')).to_be_visible()
        page.locator('#filmstripTray .app-slide[aria-label^="浏览器"]').tap()
        expect(page.locator('.win-row[data-target=browser]')).to_be_visible()
        page.keyboard.press('Escape')
        page.locator('#keyboard').tap()
        expect(page.locator('#systemText')).to_be_focused()
        page.locator('#systemText').fill('检查草稿')
        page.locator('#fnKey').tap()
        capture('input')
        expect(page.locator('#systemText')).to_be_focused()
        close_keyboard(page)
        page.locator('#more').tap()
        capture('settings')
        page.locator('#options').tap()
        capture('actions')
        page.locator('#devicesButton').tap()
        capture('account')
        page.keyboard.press('Escape')
        page.locator('#more').tap()
        page.locator('#full').tap()
        expect(page.locator('#bar #full')).to_be_visible()
        page.locator('#bar #full').tap()
        expect(page.locator('#trackpad')).to_be_visible()
        page.locator('#more').tap()
        page.locator('#options').tap()
        page.locator('#control').tap()
        expect(page.locator('#screen.landing #choices')).to_be_visible()
        assert not errors, errors
        print('OK', width, height, theme, reduced, flush=True)
    except Exception:
        print('page errors', errors, flush=True)
        page.screenshot(path=output / f'failure-{width}.png', scale='css')
        raise
    finally:
        context.close()


def control_sheets(browser):
    """Changing control pages must leave every pixel of the live window visible."""
    for width, height in [(360, 640), (844, 390), (640, 320)]:
        ctx, p, errors = setup(browser, 'dark', width, height)
        try:
            status = dict(CATALOG['status'])
            status['accounts'] = status['accounts'] + [
                dict(status['accounts'][1], id=f'id-{i}', name=f'账号 {i}') for i in range(11)]
            p.route('**/v2/status', lambda route: route.fulfill(json=status, headers={'X-NX': '2'}))
            # The device page is also accessible before a remote target exists.
            p.locator('#home').tap()
            expect(p.locator('#accountSheet')).to_be_visible()
            p.keyboard.press('Escape')
            stage(p)
            frame = p.locator('#stage')
            original = frame.screenshot(scale='css')
            bounds = frame.bounding_box()

            def opened(trigger, name):
                p.locator(trigger).tap()
                sheet = p.locator('#' + name)
                expect(sheet).to_be_visible()
                box = sheet.bounding_box()
                assert frame.bounding_box() == bounds
                assert frame.screenshot(scale='css') == original, name
                axis, extent = ('x', 'width') if width > height else ('y', 'height')
                assert box[axis] >= bounds[axis] + bounds[extent], (name, box, bounds)
                assert box['x'] + box['width'] <= width + .5 and box['y'] + box['height'] <= height + .5
                if name != 'filmstripTray':
                    assert sheet.locator('.sh-body').evaluate(
                        'el=>el.clientHeight>=44 && el.scrollWidth<=el.clientWidth+1'), name

            def scroll_end(name):
                assert p.locator('#' + name + ' .sh-body').evaluate("""el=>{
                  el.scrollTop=el.scrollHeight;
                  const row=el.lastElementChild.getBoundingClientRect();
                  const box=el.getBoundingClientRect();
                  return el.scrollTop>0 && row.bottom<=box.bottom+1 && row.bottom>box.top;
                }"""), name

            opened('#pick', 'filmstripTray')
            p.keyboard.press('Escape')
            opened('#more', 'overlaySheet')
            opened('[data-open=connectionSheet]', 'connectionSheet')
            opened('#connectionSheet [data-back]', 'overlaySheet')
            opened('#shortcuts', 'shortcutSheet')
            scroll_end('shortcutSheet')
            if width < height:
                p.locator('#newShortcut').tap()
                p.locator('#shortcutName').fill('快捷项')
                # Opening the IME moves the viewport after the field has focus.
                p.evaluate("""()=>{
                  Object.defineProperties(visualViewport,{
                    height:{value:346,configurable:true},offsetTop:{value:107,configurable:true}
                  });
                  visualViewport.dispatchEvent(new Event('resize'));
                }""")
                p.wait_for_function("""()=>{
                  const sheet=document.querySelector('#shortcutSheet');
                  const area=sheet.querySelector('.sh-body').getBoundingClientRect();
                  const input=document.querySelector('#shortcutName').getBoundingClientRect();
                  return area.bottom<=453 && input.top>=area.top-1 && input.bottom<=area.bottom+1 &&
                    sheet.getBoundingClientRect().top>=document.querySelector('#stage').getBoundingClientRect().bottom;
                }""")
                p.evaluate("""()=>{
                  delete visualViewport.height; delete visualViewport.offsetTop;
                  visualViewport.dispatchEvent(new Event('resize'));
                }""")
            p.keyboard.press('Escape')
            opened('#more', 'overlaySheet')
            opened('#options', 'actionsSheet')
            opened('#devicesButton', 'accountSheet')
            p.locator('#panel [data-section=accounts] summary').tap()
            expect(p.locator('.pool-list .pool-item')).to_have_count(11)
            scroll_end('accountSheet')
            opened('#scan', 'pairSheet')
            # Tapping outside consumes this contact instead of clicking the PC.
            p.touchscreen.tap(round(bounds['x'] + 12), round(bounds['y'] + 12))
            expect(p.locator('#pairSheet')).to_be_hidden()
            assert p.evaluate("commands.every(m=>!['tap','mouse_down','mouse_up'].includes(m.type))")
            assert not errors, errors
        finally:
            ctx.close()
    print('OK live picture undimmed, nested control sheets and scroll limits', flush=True)


def pointer_hit_test(browser):
    """The cursor hot spot and acknowledgement must agree on the point."""
    ctx, p, errors = setup(browser, 'dark', 390, 844)
    try:
        grant(p, select_editor(p, overlay=True))
        pad = p.locator('#trackpad').bounding_box()
        x, y = pad['x'] + 65, pad['y'] + 132
        p.mouse.move(x, y)
        p.mouse.down()
        p.mouse.move(x+265, y-120)
        p.mouse.up()
        expect(p.locator('#focusZoom')).to_be_hidden()
        pointer = p.locator('#pointer').bounding_box()
        assert pointer['width'] <= 14 and pointer['height'] <= 17
        p.touchscreen.tap(x, y)
        tap = p.evaluate("commands.filter(m=>m.type==='tap').at(-1)")
        assert tap['x'] > .94 and tap['y'] < .09, tap
        assert p.locator('#tapMark').is_hidden()
        hit = p.evaluate("""tap=>{
          deliver({...tap,type:'ack'});
          const tip=document.querySelector('#pointer path'), pad=document.querySelector('#tapMark');
          const point=new DOMPoint(2,2).matrixTransform(tip.getScreenCTM());
          const rect=pad.getBoundingClientRect();
          return [!pad.hidden, Math.hypot(point.x-rect.x-rect.width/2,point.y-rect.y-rect.height/2)];
        }""", tap)
        assert hit[0] and hit[1] < 1, hit
        expect(p.locator('#tapMark')).to_be_hidden()
        p.touchscreen.tap(x,y)
        p.evaluate("""()=>deliver({...commands.filter(c=>c.type==='tap').at(-1),
                      type:'rejected',error:'display_panel_blocked'})""")
        expect(p.locator('#notice')).to_have_text('此操作需在电脑上完成')
        screen = p.locator('#pad').bounding_box()
        assert p.locator('#notice').bounding_box()['y'] > screen['y'] + screen['height']
        assert p.locator('#tapMark').is_hidden() and p.locator('#focusZoom').is_hidden()
        assert not errors, errors
        print('OK cursor hotspot, accepted tap and protected panel', flush=True)
    finally:
        ctx.close()


if __name__ == '__main__':
    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=os.environ['NX_BROWSER'])
        local_pointer(browser)
        pointer_hit_test(browser)
        control_sheets(browser)
        keyboard_paint(browser)
        display_theme(browser)
        refresh_draft(browser)
        gestures(browser)
        for size in [(390,685,'light','no-preference'), (320,568,'dark','reduce'),
                     (844,390,'light','no-preference'), (390,844,'dark','reduce')]:
            check(browser, *size)
        pan_at_edge(browser)
        edit_focus(browser)
        draft_review(browser)
        quick_input(browser)
        picker_background(browser)
        shortcuts_and_quality(browser)
        shortcut_phrases(browser)
        print('OK presets, migration, editing and phrases', flush=True)
        browser.close()
