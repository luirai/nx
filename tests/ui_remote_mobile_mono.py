"""Phone launch, hand-off to a real window, keyboard and layout smoke tests."""
import os
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from ui_remote_mobile_phase4 import setup, stage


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
        browser.close()
