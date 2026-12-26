"""Boundary checks for portrait-wide stage reservation and stable workspace layout."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import sys
import time

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'tools'))
import build_mobile_harness as harness
from browser_session import browser_session


@contextmanager
def sized_fixture(width, height):
    original = harness.Image.new
    harness.Image.new = lambda mode, size, *a, **k: original(
        mode, (width, height) if size == (800, 520) else size, *a, **k)
    try:
        with harness.fixture(True) as remote:
            yield remote
    finally:
        harness.Image.new = original


def state(page):
    return page.evaluate("""()=>{
      const box=id=>{const e=document.getElementById(id).getBoundingClientRect();
        return {x:e.x,y:e.y,w:e.width,h:e.height}};
      const work=document.querySelector('#work');
      return {stage:box('stage'),plane:box('plane'),trackpad:box('trackpad'),work:box('work'),
        tools:box('bar'),talk:box('talkBar'),keys:box('kbdSheet'),split:box('split'),
        orientation:document.querySelector('#split').getAttribute('aria-orientation'),
        ratio:Number(work.style.getPropertyValue('--frame-aspect')),
        transform:document.getElementById('plane').style.transform};
    }""")


def expected_stage(s, image_w, image_h):
    work = s['work']
    # The outer gutters are 7px on each side. Tall windows leave a minimum
    # area for the toolbar, gesture pad and hold-to-talk button.
    reserved = 166 if work['h'] <= 420 else 235
    return min((work['w']-14)*image_h/image_w, max(40, work['h']-reserved))


def near(a, b, tolerance=1.0):
    assert abs(a - b) <= tolerance, (a, b)


def complete_image(s):
    stage, plane = s['stage'], s['plane']
    assert plane['x'] >= stage['x'] - .75 and plane['y'] >= stage['y'] - .75, s
    assert plane['x'] + plane['w'] <= stage['x'] + stage['w'] + .75, s
    assert plane['y'] + plane['h'] <= stage['y'] + stage['h'] + .75, s
    assert plane['w'] > 0 and plane['h'] > 0, s


def vertical_stack(s):
    stage, bar, pad, talk = (s[k] for k in ('stage', 'tools', 'trackpad', 'talk'))
    assert s['orientation'] == 'horizontal', s
    near(stage['y'] + stage['h'], bar['y'])
    near(bar['y'] + bar['h'], pad['y'])
    near(pad['y'] + pad['h'], talk['y'])
    near(talk['y'] + talk['h'], s['work']['y'] + s['work']['h'])
    assert bar['h'] >= 40 and s['split']['w'] >= 100 and talk['h'] >= 60, s


def side_by_side(s):
    stage, bar, pad, split = (s[k] for k in ('stage', 'tools', 'trackpad', 'split'))
    assert s['orientation'] == 'vertical', s
    assert stage['x'] + stage['w'] <= min(pad['x'], bar['x']), s
    assert split['h'] > split['w'] and split['h'] >= 44, s
    assert stage['x'] + stage['w'] <= split['x'] + split['w']/2 <= pad['x'], s
    assert bar['y'] + bar['h'] <= pad['y'] + .5, s


def touch_controls(page):
    return page.evaluate("""()=>[...document.querySelectorAll('#home,#pick,#more,#files,#keyboard,#full,#trackpad,#talkHold')]
      .filter(e=>e.offsetWidth).map(e=>{const r=e.getBoundingClientRect();
        return [e.id||e.tagName,r.width,r.height]})""")


def check_input_bar(page):
    page.wait_for_selector('#kbdSheet:not([inert]) #systemText:focus')
    assert page.locator('#kbdSheet').evaluate("""sheet=>{
      const bounds=sheet.getBoundingClientRect();
      return sheet.scrollWidth<=sheet.clientWidth+1 && ['systemText','commitText','fnKey'].every(id=>{
        const r=document.getElementById(id).getBoundingClientRect();
        return r.width>=44 && r.height>=44 && r.left>=bounds.left && r.right<=bounds.right &&
          r.top>=bounds.top && r.bottom<=Math.min(bounds.bottom,innerHeight)+.5;
      });
    }""")


def open_active(browser, remote, viewport=(390, 844), theme='light'):
    page = browser.new_page(viewport=dict(width=viewport[0], height=viewport[1]),
                            has_touch=True, is_mobile=True, color_scheme=theme)
    page.set_default_timeout(6000)
    errors = []
    page.on('pageerror', lambda error: errors.append(str(error)))
    page.goto(remote.url)
    page.click('#pick')
    page.click('#choices [data-target=fixture]')
    page.wait_for_selector('#keyboard:enabled')
    page.wait_for_selector('#videoStage canvas:visible')
    page.wait_for_timeout(340)
    return page, errors


def observe_work(page):
    page.evaluate("""()=>{window.fitWrites=[];
      new MutationObserver(ms=>{for(const m of ms)fitWrites.push(m.target.id+':'+m.attributeName)})
        .observe(document.querySelector('#work'),{attributes:true});
    }""")


def pinch_and_pan(page):
    cdp = page.context.new_cdp_session(page)
    box = page.locator('#trackpad').bounding_box()
    cx, cy = box['x'] + box['width'] / 2, box['y'] + box['height'] / 2

    def touch(kind, *points):
        cdp.send('Input.dispatchTouchEvent', dict(
            type='touch' + kind,
            touchPoints=[dict(x=x, y=y, id=i + 1) for i, (x, y) in enumerate(points)]))
        page.wait_for_timeout(100)

    touch('Start', (cx - 30, cy), (cx + 30, cy))
    touch('Move', (cx - 50, cy), (cx + 50, cy))
    touch('End')
    touch('Start', (cx - 20, cy), (cx + 20, cy))
    touch('Move', (cx, cy + 18), (cx + 40, cy + 18))
    touch('End')


def wide_formula(browser, out):
    with sized_fixture(960, 540) as remote:
        page, errors = open_active(browser, remote)
        try:
            s = state(page)
            target = expected_stage(s, 960, 540)
            vertical_stack(s)
            near(s['ratio'], 960/540, .001)
            near(s['stage']['w'], 376)
            near(s['work']['h'], 844 - s['work']['y'])
            near(target, 211.5, .05)
            near(s['stage']['h'], target, .75)
            near(s['trackpad']['h'], s['work']['h'] - s['tools']['h'] - s['talk']['h'] - target, 1)
            assert s['trackpad']['h'] >= 300
            near(s['plane']['w'], s['stage']['w'], 1)
            near(s['plane']['h'], target, 1)
            complete_image(s)
            assert page.evaluate('document.documentElement.scrollWidth<=innerWidth')
            controls = touch_controls(page)
            assert all(w >= 44 and h >= 44 for _, w, h in controls), controls
            page.screenshot(path=str(out / 'wide-390x844-light.png'))

            observe_work(page)
            page.wait_for_timeout(400)
            assert page.evaluate('fitWrites') == [], page.evaluate('fitWrites')
            before = state(page)
            pinch_and_pan(page)
            after = state(page)
            for key in ('work', 'stage', 'trackpad'):
                for field in ('x', 'y', 'w', 'h'):
                    near(after[key][field], before[key][field], .5)
            assert after['transform'] != before['transform']
            assert page.evaluate('fitWrites') == [], page.evaluate('fitWrites')

            page.click('#keyboard')
            check_input_bar(page)
            page.wait_for_timeout(120)
            typing = state(page)
            assert typing['trackpad']['h'] >= 44, typing
            assert typing['stage']['h'] > 0
            near(typing['ratio'], s['ratio'], .001)
            assert typing['keys']['h'] >= 44 and typing['talk']['h'] == 0, typing
            assert typing['tools']['y'] + typing['tools']['h'] <= typing['trackpad']['y'] + .5, typing
            assert typing['trackpad']['y'] + typing['trackpad']['h'] <= typing['keys']['y'] + .5, typing
            assert page.evaluate("document.querySelector('#pad').offsetHeight") > 0
            page.evaluate('document.activeElement.blur()')
            page.click('#keyboard')
            page.wait_for_timeout(300)
            restored = state(page)
            near(restored['stage']['h'], s['stage']['h'], .75)
            near(restored['trackpad']['h'], s['trackpad']['h'], .75)
            assert page.evaluate('fitWrites') == [], page.evaluate('fitWrites')

            page.click('#full')
            page.wait_for_selector('#screen:is(:fullscreen,.immersive)')
            page.wait_for_timeout(340)
            assert not page.is_visible('#trackpad') and not page.is_visible('#split')
            assert page.is_visible('#dockGrip') and page.is_visible('#floatKeys')
            near(page.locator('#stage').bounding_box()['height'], 844)
            page.click('#floatKeys')
            check_input_bar(page)
            page.click('#floatKeys')
            page.wait_for_selector('#kbdSheet', state='hidden')
            page.click('#full')
            page.wait_for_timeout(200)
            restored = state(page)
            near(restored['stage']['h'], s['stage']['h'], .75)
            near(restored['trackpad']['h'], s['trackpad']['h'], .75)

            page.set_viewport_size(dict(width=844, height=390))
            page.wait_for_timeout(340)
            landscape = state(page)
            side_by_side(landscape)
            page.locator('#split').press('ArrowLeft')
            adjusted = state(page)
            side_by_side(adjusted)
            assert adjusted['stage']['w'] < landscape['stage']['w']
            assert adjusted['trackpad']['w'] > landscape['trackpad']['w']
            page.locator('#split').press('End')
            near(state(page)['stage']['w'], landscape['stage']['w'])
            page.set_viewport_size(dict(width=366, height=480))
            page.wait_for_timeout(340)
            short = state(page)
            vertical_stack(short)
            assert short['work']['h'] < 440
            assert short['stage']['y'] + short['stage']['h'] <= short['trackpad']['y'] + .5
            assert short['tools']['y'] + short['tools']['h'] <= short['trackpad']['y'] + .5
            assert all(w >= 44 and h >= 44 for _, w, h in touch_controls(page))
            page.set_viewport_size(dict(width=320, height=568))
            page.wait_for_timeout(340)
            small = state(page)
            target_small = expected_stage(small, 960, 540)
            vertical_stack(small)
            near(small['stage']['h'], target_small, .75)
            near(small['stage']['h'], 172.125, 1.0)
            assert small['trackpad']['h'] >= 96
            assert page.evaluate('document.documentElement.scrollWidth<=innerWidth')
            assert all(w >= 44 and h >= 44 for _, w, h in touch_controls(page))
            page.screenshot(path=str(out / 'small-320x568-light.png'))
            assert not errors, errors
        finally:
            page.close()


def aspect_bounds(browser, out):
    cases = [((1024, 768), 'fit-4x3-390x844.png'),
             ((2560, 1080), 'fit-ultrawide-390x844.png'),
             ((540, 960), 'fit-portrait-390x844.png')]
    for (width, height), filename in cases:
        with sized_fixture(width, height) as remote:
            page, errors = open_active(browser, remote)
            try:
                s = state(page)
                target = expected_stage(s, width, height)
                near(s['stage']['h'], target, .75)
                assert s['trackpad']['h'] >= 96
                near(s['stage']['w'], target*width/height, 1)
                near(s['plane']['h'], target, 1)
                near(s['plane']['w'], s['stage']['w'], 1)
                vertical_stack(s)
                complete_image(s)
                assert page.evaluate('document.documentElement.scrollWidth<=innerWidth')
                page.screenshot(path=str(out / filename))
                assert not errors, errors
            finally:
                page.close()


def size_change_only(browser, out):
    def frames(self, ws, hello):
        overlay = hello.get('pointer') == 'overlay-v1'
        index = 0
        while True:
            index += 1
            size = (960, 540) if index <= 20 else (800, 520)
            image = Image.new('RGB', size, '#17191d')
            ws.send(harness.packet(image, dict(epoch='demo', frameId=index,
                                               size=image.size, overlay=overlay), 960))
            assert json.loads(ws.recv(timeout=3)) == {'ack': index}
            time.sleep(.08)

    original = harness.Demo.frames
    harness.Demo.frames = frames
    try:
        with harness.fixture(True) as remote:
            page, errors = open_active(browser, remote)
            try:
                initial = state(page)
                near(initial['stage']['h'], expected_stage(initial, 960, 540), .75)
                observe_work(page)
                page.wait_for_timeout(400)
                assert page.evaluate('fitWrites') == [], page.evaluate('fitWrites')
                for _ in range(80):
                    if state(page)['plane']['h'] > 230:
                        break
                    page.wait_for_timeout(60)
                else:
                    raise AssertionError('size change did not apply')
                page.wait_for_timeout(120)
                changed = state(page)
                near(changed['stage']['h'], expected_stage(changed, 800, 520), .75)
                near(changed['plane']['h'], changed['stage']['h'], .75)
                assert changed['trackpad']['h'] < initial['trackpad']['h']
                complete_image(changed)
                writes = page.evaluate('fitWrites')
                assert writes == ['work:style'], writes
                page.wait_for_timeout(350)
                assert page.evaluate('fitWrites') == writes, page.evaluate('fitWrites')
                page.screenshot(path=str(out / 'after-size-change-390x844.png'))
                assert not errors, errors
            finally:
                page.close()
    finally:
        harness.Demo.frames = original


def size_change_during_gesture(browser, out):
    sizes = {'value': (960, 540)}

    def frames(self, ws, hello):
        self.frame_sizes = sizes
        overlay = hello.get('pointer') == 'overlay-v1'
        index = 0
        while True:
            index += 1
            size = sizes['value']
            image = Image.new('RGB', size, '#17191d')
            ws.send(harness.packet(image, dict(epoch='demo', frameId=index,
                                               size=image.size, overlay=overlay), 960))
            assert json.loads(ws.recv(timeout=3)) == {'ack': index}
            time.sleep(.08)

    original = harness.Demo.frames
    harness.Demo.frames = frames
    try:
        with harness.fixture(True) as remote:
            page, errors = open_active(browser, remote)
            try:
                initial = state(page)
                near(initial['stage']['h'], expected_stage(initial, 960, 540), .75)
                observe_work(page)
                cdp = page.context.new_cdp_session(page)
                box = page.locator('#trackpad').bounding_box()
                cx, cy = box['x'] + box['width'] / 2, box['y'] + box['height'] / 2

                def touch(kind, *points):
                    cdp.send('Input.dispatchTouchEvent', dict(
                        type='touch' + kind,
                        touchPoints=[dict(x=x, y=y, id=i + 1)
                                     for i, (x, y) in enumerate(points)]))

                touch('Start', (cx - 30, cy), (cx + 30, cy))
                touch('Move', (cx - 50, cy), (cx + 50, cy))
                page.wait_for_timeout(120)
                sizes['value'] = (800, 520)
                page.wait_for_timeout(400)
                during = state(page)
                near(during['stage']['h'], expected_stage(during, 800, 520), .75)
                assert during['trackpad']['h'] < initial['trackpad']['h']
                assert page.evaluate('fitWrites') == ['work:style'], page.evaluate('fitWrites')
                touch('End')
                page.wait_for_timeout(280)
                after = state(page)
                near(after['stage']['h'], during['stage']['h'], .75)
                vertical_stack(after)
                writes = page.evaluate('fitWrites')
                assert writes == ['work:style'], writes
                assert after['plane']['h'] > initial['plane']['h']
                page.screenshot(path=str(out / 'during-gesture-size-change-390x844.png'))
                assert not errors, errors
            finally:
                page.close()
    finally:
        harness.Demo.frames = original


def small_landscape(browser, out):
    for width, height, name in ((568, 320, 'landscape-568x320'),
                                (560, 320, 'landscape-560x320'),
                                (480, 320, 'landscape-480x320')):
        with sized_fixture(960, 540) as remote:
            page = browser.new_page(viewport=dict(width=width, height=height),
                                    has_touch=True, is_mobile=True, color_scheme='light')
            page.set_default_timeout(6000)
            errors = []
            page.on('pageerror', lambda error: errors.append(str(error)))
            try:
                page.goto(remote.url)
                page.click('#pick')
                page.click('#choices [data-target=fixture]')
                page.wait_for_selector('#keyboard:enabled')
                page.wait_for_timeout(340)
                s = state(page)
                if width >= 560:
                    side_by_side(s)
                    near(s['stage']['h'], s['work']['h'] - 5)
                    assert s['stage']['h'] >= 200 and s['trackpad']['w'] >= width*.32, s
                    grip = s['split']
                    x, y = grip['x'] + grip['w']/2, grip['y'] + grip['h']/2
                    page.mouse.move(x, y)
                    page.mouse.down()
                    page.mouse.move(x - 30, y)
                    page.mouse.up()
                    resized = state(page)
                    side_by_side(resized)
                    near(resized['stage']['w'], s['stage']['w'] - 30)
                    near(resized['trackpad']['w'], s['trackpad']['w'] + 30)
                    page.locator('#split').press('End')
                else:
                    vertical_stack(s)
                    assert s['stage']['h'] >= 48 and s['trackpad']['h'] >= 44, s
                complete_image(s)
                assert page.evaluate('document.documentElement.scrollWidth<=innerWidth')
                controls = touch_controls(page)
                assert all(w >= 44 and h >= 44 for _, w, h in controls), controls
                page.screenshot(path=str(out / f'{name}-light.png'))
                assert not errors, errors
            finally:
                page.close()


def portrait_keyboard_guard(browser, out):
    with sized_fixture(960, 540) as remote:
        page = browser.new_page(viewport=dict(width=568, height=700),
                                has_touch=True, is_mobile=True, color_scheme='light')
        page.set_default_timeout(6000)
        errors = []
        page.on('pageerror', lambda error: errors.append(str(error)))
        try:
            page.goto(remote.url)
            page.click('#pick')
            page.click('#choices [data-target=fixture]')
            page.wait_for_selector('#keyboard:enabled')
            page.wait_for_timeout(340)
            portrait = state(page)
            vertical_stack(portrait)
            assert portrait['stage']['y'] + portrait['stage']['h'] <= portrait['trackpad']['y'] + .5
            page.click('#keyboard')
            check_input_bar(page)
            page.fill('#systemText', '旋转时保留草稿')
            page.wait_for_timeout(100)
            page.set_viewport_size(dict(width=320, height=400))
            page.wait_for_timeout(340)
            short = state(page)
            assert short['stage']['h'] >= 72 and short['keys']['h'] >= 44, short
            assert short['tools']['y'] + short['tools']['h'] <= short['trackpad']['y'] + .5, short
            assert short['trackpad']['y'] + short['trackpad']['h'] <= short['keys']['y'] + .5, short
            assert short['keys']['y'] + short['keys']['h'] <= 400.5, short
            check_input_bar(page)
            assert page.locator('#kbdSheet').evaluate('el=>el.scrollHeight<=el.clientHeight+1')
            page.screenshot(path=str(out / 'portrait-keyboard-320x400.png'))
            page.set_viewport_size(dict(width=568, height=320))
            page.wait_for_timeout(340)
            check_input_bar(page)
            assert page.input_value('#systemText') == '旋转时保留草稿'
            assert not any(m['type'] in ('key', 'text') for m in remote.messages)
            assert page.is_visible('#trackpad')
            shrunk = state(page)
            side_by_side(shrunk)
            assert shrunk['stage']['h'] >= 200 and shrunk['trackpad']['h'] >= 28, shrunk
            assert shrunk['stage']['x'] + shrunk['stage']['w'] <= shrunk['keys']['x']
            assert shrunk['trackpad']['y'] + shrunk['trackpad']['h'] <= shrunk['keys']['y'] + .5, shrunk
            page.screenshot(path=str(out / 'portrait-keyboard-shrunk-568x320.png'))
            page.click('#keyboard')
            page.wait_for_timeout(300)
            assert not page.is_visible('#systemText:focus')
            relaxed = state(page)
            assert relaxed['trackpad']['h'] > 0, relaxed
            assert relaxed['stage']['x'] + relaxed['stage']['w'] <= relaxed['trackpad']['x'] + .5, relaxed
            page.set_viewport_size(dict(width=568, height=700))
            page.wait_for_timeout(300)
            restored = state(page)
            vertical_stack(restored)
            assert restored['stage']['y'] + restored['stage']['h'] <= restored['trackpad']['y'] + .5
            near(restored['stage']['h'], portrait['stage']['h'], 1.0)
            near(restored['trackpad']['h'], portrait['trackpad']['h'], 1.0)
            assert not errors, errors
        finally:
            page.close()


if __name__ == '__main__':
    out = Path(os.environ.get('NX_SCREENSHOTS', ROOT / '_wip/fit-design'))
    out.mkdir(parents=True, exist_ok=True)
    with browser_session(Path(sys.argv[1])) as browser:
        wide_formula(browser, out)
        print('wide 390x844 formula, gestures, typing, fullscreen and bounds passed')
        aspect_bounds(browser, out)
        print('aspect ratio bounds passed')
        size_change_only(browser, out)
        print('size-triggered update passed')
        size_change_during_gesture(browser, out)
        print('size change during gesture passed')
        small_landscape(browser, out)
        print('small landscape split passed')
        portrait_keyboard_guard(browser, out)
        print('portrait keyboard guard passed')
