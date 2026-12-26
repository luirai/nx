"""Fn shortcut swipes and keyboard activation against the synthetic mobile host."""
import os

from playwright.sync_api import expect, sync_playwright
from ui_remote_mobile_phase4 import close_keyboard, fn_bar, setup, stage


def swipe(context, page):
    touch = context.new_cdp_session(page)
    box = page.locator('#keys').get_by_role('button', name='Esc', exact=True).bounding_box()
    x, y = box['x'] + box['width'] / 2, box['y'] + box['height'] / 2
    try:
        for i in range(11):
            touch.send('Input.dispatchTouchEvent', {
                'type': 'touchMove' if i else 'touchStart',
                'touchPoints': [{'x': x - i * 15, 'y': y, 'id': 1}],
            })
        touch.send('Input.dispatchTouchEvent', {'type': 'touchEnd', 'touchPoints': []})
    finally:
        touch.detach()


def check_rail(browser, motion):
    context, page, errors = setup(browser, 'dark', width=320, height=720, reduced_motion=motion)
    try:
        stage(page)
        fn_bar(page)
        rail = page.locator('#keys')
        track = rail.locator('.quick-track')
        caps = rail.locator('button')
        expect(rail).to_have_attribute('data-after', '')
        assert rail.evaluate("el => !el.hasAttribute('data-before') && getComputedStyle(el).maskImage !== 'none'")
        swipe(context, page)
        page.wait_for_function("""() => {
            const rail = document.querySelector('#keys');
            const last = rail.querySelector('button:last-child').getBoundingClientRect();
            return Math.abs(last.right - rail.getBoundingClientRect().right) < 1
                && rail.hasAttribute('data-before') && !rail.hasAttribute('data-after');
        }""", timeout=500 if motion == 'reduce' else 3000)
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
        expect(track).to_have_css('transform', 'none')
        fn_bar(page)
        expect(rail).to_have_attribute('data-before', '')
        close_keyboard(page)
        expect(track).to_have_css('transform', 'none')
        fn_bar(page)
        page.set_viewport_size({'width': 520, 'height': 840})
        expect(rail).to_have_css('mask-image', 'none')
        expect(track).to_have_css('transform', 'none')
        expect(rail).to_have_css('touch-action', 'auto')
        page.set_viewport_size({'width': 320, 'height': 720})
        expect(rail).to_have_attribute('data-before', '')
        page.locator('#manageShortcuts').tap()
        for label in ['Enter', 'Ctrl+Z', 'Esc']:
            page.get_by_role('button', name='删除 ' + label, exact=True).tap()
        page.locator('#dismiss').tap()
        fn_bar(page)
        expect(caps).to_have_count(3)
        expect(rail).to_have_css('mask-image', 'none')
        expect(track).to_have_css('transform', 'none')
        assert not errors, errors
    finally:
        context.close()


if __name__ == '__main__':
    with sync_playwright() as engine:
        executable = os.getenv('NX_BROWSER')
        browser = engine.chromium.launch(channel=None if executable else 'chrome', executable_path=executable)
        for preference in ['reduce', 'no-preference']:
            check_rail(browser, preference)
        browser.close()
    print('Fn rail passed touch, mouse, keyboard, reduced motion, resize, collapse and removal checks')
