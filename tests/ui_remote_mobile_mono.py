"""Phone launch, hand-off to a real window, keyboard and layout smoke tests."""
import os
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from ui_remote_mobile_phase4 import CATALOG, grant, setup, stage, fn_bar, shortcuts_and_quality, shortcut_phrases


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

        assert not errors, errors
        print('OK draft survives picker background and same-session reconnect', flush=True)
    finally:
        ctx.close()


def quick_input(browser):
    context, page, errors = setup(browser, 'light', 390, 685)
    try:
        stage(page)
        fn_bar(page)
        page.set_viewport_size({'width': 390, 'height': 344})
        for key in ['ArrowLeft', 'ArrowUp', 'ArrowDown', 'ArrowRight']:
            node = page.locator(f'#arrowKeys [data-key={key}]')
            node.tap()
            message = page.wait_for_function("k=>commands.find(m=>m.type==='key' && m.value===k)", arg=key).json_value()
            page.evaluate("m=>deliver({type:'ack',seq:m.seq,leaseId:m.leaseId})", message)
            expect(page.locator('#systemText')).to_be_focused()
        # A canceled horizontal swipe and a long hold must not eat the next local action.
        rail = page.locator('#keys').bounding_box()
        y = rail['y'] + rail['height']/2
        page.mouse.move(rail['x'] + 270, y)
        page.mouse.down()
        page.mouse.move(rail['x'] + 30, y, steps=8)
        page.mouse.up()
        page.locator('#manageShortcuts').tap()
        expect(page.locator('#shortcutSheet')).to_be_visible()
        expect(page.locator('#addShortcut')).to_be_hidden()
        assert page.evaluate("commands.filter(m=>m.type==='key').length") == 4
        page.set_viewport_size({'width':390,'height':685})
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
        assert page.evaluate("commands.filter(m=>m.type==='key').length") == 4
        assert not errors, errors
        print('OK arrows, swipe, long press, settings, sorting', flush=True)
    finally:
        context.close()


def check(browser, width, height, theme, reduced):
    context, page, errors = setup(browser, theme, width, height, reduced_motion=reduced)
    output = Path(os.environ.get('NX_SCREENSHOTS', '_wip/mobile-mono'))
    output.mkdir(parents=True, exist_ok=True)
    def capture(label):
        page.wait_for_timeout(510 if reduced == 'no-preference' else 90)
        assert not errors, errors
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
        page.locator('#keyboard').tap()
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


if __name__ == '__main__':
    with sync_playwright() as driver:
        browser = driver.chromium.launch(executable_path=os.environ['NX_BROWSER'])
        for size in [(390,685,'light','no-preference'), (320,568,'dark','reduce'),
                     (844,390,'light','no-preference'), (390,844,'dark','reduce')]:
            check(browser, *size)
        quick_input(browser)
        picker_background(browser)
        shortcuts_and_quality(browser)
        shortcut_phrases(browser)
        print('OK presets, migration, editing and phrases', flush=True)
        browser.close()
