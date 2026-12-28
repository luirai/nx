"""Fn shortcut swipes and keyboard activation against the synthetic mobile host."""
import os

from playwright.sync_api import expect, sync_playwright
from ui_remote_mobile_phase4 import close_keyboard, fn_bar, setup, stage


def swipe(context, page):
    key = page.locator('#quickBar [data-key=Backspace]')
    # The inline rail has a layout box before its reveal clip admits touches.
    key.evaluate("el=>el.scrollIntoView({inline:'center',block:'nearest'})")
    key.tap(trial=True)
    box = key.bounding_box()
    x, y = box['x'] + box['width'] / 2, box['y'] + box['height'] / 2
    assert key.evaluate('(el,[x,y])=>el.contains(document.elementFromPoint(x,y))', [x, y])
    before = page.locator('#quickBar').evaluate('el=>el.scrollLeft')
    touch = context.new_cdp_session(page)
    try:
        for i in range(11):
            touch.send('Input.dispatchTouchEvent', {
                'type': 'touchMove' if i else 'touchStart',
                'touchPoints': [{'x': x - i * 15, 'y': y, 'id': 1}],
            })
        touch.send('Input.dispatchTouchEvent', {'type': 'touchEnd', 'touchPoints': []})
    finally:
        touch.detach()
    page.wait_for_function('start=>quickBar.scrollLeft>start+40', arg=before)


def check_rail(browser, motion, width, height):
    context, page, errors = setup(browser, 'dark', width=width, height=height, reduced_motion=motion)
    try:
        stage(page)
        fn_bar(page)
        rail = page.locator('#quickBar')
        caps = rail.locator('#keys button')
        expect(rail).to_have_css('touch-action', 'pan-x')
        assert rail.evaluate('el=>el.scrollWidth>el.clientWidth')
        swipe(context, page)
        page.wait_for_timeout(420)
        assert page.evaluate("commands.every(m => !['key','text'].includes(m.type))")
        # A touch drag need not produce a click. Its suppression must never eat Enter.
        page.evaluate('async () => feed(await records({id:2}))')
        caps.last.focus()
        page.keyboard.press('Enter')
        first = page.wait_for_function("() => commands.find(m => m.type === 'key')").json_value()
        assert first['value'] == 'Enter'
        page.evaluate("m => deliver({type:'ack', seq:m.seq, leaseId:m.leaseId})", first)
        caps.last.tap()
        page.wait_for_function("() => commands.filter(m => m.type === 'key').length >= 2")
        keys = page.evaluate("commands.filter(m => ['text','key'].includes(m.type))")
        assert [m['value'] for m in keys] == ['Enter', 'Enter']
        page.evaluate("m => deliver({type:'ack', seq:m.seq, leaseId:m.leaseId})", keys[-1])

        # Stay inside one key and below the keyboard's general swipe threshold.
        # Chrome still generates a click, so the rail itself has to block it.
        box = caps.last.bounding_box()
        x, y = box['x'] + box['width'] / 2, box['y'] + box['height'] / 2
        page.mouse.move(x, y)
        page.mouse.down()
        page.mouse.move(x + 10, y, steps=3)
        page.mouse.up()
        assert page.evaluate("commands.filter(m => ['text','key'].includes(m.type)).length") == 2

        page.locator('#fnKey').tap()
        expect(rail).to_be_hidden()
        page.wait_for_timeout(350)
        if page.locator('#keyboard').get_attribute('aria-expanded')=='true':
            close_keyboard(page)
        page.evaluate('async()=>feed(await records({id:3}))')
        page.locator('#seamKeys').tap()
        expect(rail).to_be_visible()
        for width in (520,320):
            page.set_viewport_size({'width': width, 'height': 720})
            expect(rail).to_have_css('overflow-x', 'auto')
            assert rail.evaluate('el=>el.scrollWidth>el.clientWidth')
        page.locator('#manageShortcuts').tap()
        for label in ['Enter', 'Ctrl+Z', 'Esc']:
            page.get_by_role('button', name='更多 ' + label, exact=True).tap()
            page.get_by_role('button', name='删除 ' + label, exact=True).tap()
        page.locator('#shortcutSheet [data-back]').tap()
        expect(caps).to_have_count(4)
        expect(rail).to_have_css('touch-action', 'pan-x')
        assert not errors, errors
    finally:
        context.close()


if __name__ == '__main__':
    with sync_playwright() as engine:
        executable = os.getenv('NX_BROWSER')
        browser = engine.chromium.launch(channel=None if executable else 'chrome', executable_path=executable)
        for preference in ['reduce', 'no-preference']:
            for width, height in [(320, 720), (390, 844)]:
                check_rail(browser, preference, width, height)
                print(width, height, preference, 'passed')
        browser.close()
    print('Fn rail passed touch, mouse, keyboard, reduced motion, resize, collapse and removal checks')
