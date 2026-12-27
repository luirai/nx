"""Headless coverage for viewport fitting, settings and public install icons."""
import io
import math
from pathlib import Path
import sys

from PIL import Image
from playwright.sync_api import expect

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools'))
from browser_session import browser_session, demo_html
from build_mobile_harness import fixture


def assert_launcher_icon(image, size):
    assert image.size == (size, size)
    image = image.convert('RGBA')
    if size == 32:
        assert image.getpixel((0, 0))[3] == 0
        return
    assert image.getchannel('A').getextrema() == (255, 255)
    for x in (0, size - 1):
        for y in (0, size - 1):
            assert image.getpixel((x, y)) == (23, 23, 23, 255)
    centre = (size - 1) / 2
    glyph = [(x, y) for y in range(size) for x in range(size)
             if image.getpixel((x, y)) != (23, 23, 23, 255)]
    assert len(glyph) > size * size * .03
    assert max(math.hypot(x - centre, y - centre) for x, y in glyph) <= size * .4


def install_assets(page):
    for selector, size in [('link[rel="apple-touch-icon"]', 180),
                           ('link[rel="icon"][sizes="192x192"]', 192),
                           ('link[rel="icon"][sizes="32x32"]', 32)]:
        icon = page.locator(selector).evaluate('link=>link.href')
        png = page.request.get(icon)
        assert png.status == 200 and png.headers['content-type'] == 'image/png'
        with Image.open(io.BytesIO(png.body())) as image:
            assert_launcher_icon(image, size)
    url = page.locator('link[rel="manifest"]').evaluate('link=>link.href')
    response = page.request.get(url)
    assert response.status == 200
    assert response.headers['content-type'].startswith('application/manifest+json')
    manifest = response.json()
    assert (manifest['name'], manifest['short_name'], manifest['display']) == ('ChatGPTnx', 'nx', 'standalone')
    assert manifest['start_url'] == manifest['scope'] == '/'
    assert len(manifest['icons']) == 4
    assert {(icon['sizes'], icon['purpose']) for icon in manifest['icons']} == {
        (size, purpose) for size in ('192x192', '512x512') for purpose in ('any', 'maskable')
    }


def check_workspace(browser, theme):
    with fixture(True) as remote:
        page = browser.new_page(viewport={'width': 390, 'height': 844}, is_mobile=True,
                                has_touch=True, color_scheme=theme, reduced_motion='reduce')
        page.set_default_timeout(6000)
        errors = []
        page.on('pageerror', lambda error: errors.append(str(error)))
        page.goto(remote.url)
        install_assets(page)
        expect(page.locator('html')).to_have_attribute('data-appearance', theme)
        flipped = 'dark' if theme == 'light' else 'light'
        page.emulate_media(color_scheme=flipped)
        expect(page.locator('html')).to_have_attribute('data-appearance', flipped)
        page.locator('#choices [data-target=fixture]').click()
        expect(page.locator('#keyboard')).to_be_enabled()
        picture = page.locator('#stage')
        original = picture.bounding_box()
        page.locator('#keyboard').tap()
        expect(page.locator('#systemText')).to_be_focused()

        for height in (460, 220):
            page.evaluate("""height=>{
              Object.defineProperty(visualViewport,'height',{configurable:true,value:height});
              visualViewport.dispatchEvent(new Event('resize'));
            }""", height)
            if height == 460:
                page.wait_for_function("""original=>document.querySelector('#stage')
                    .getBoundingClientRect().height>=original-1""", arg=original['height'])
            for selector in ('#systemText', '#commitText'):
                page.wait_for_function("""selector=>{
                  const field=document.querySelector(selector), r=field.getBoundingClientRect();
                  return r.height>0&&r.top>=0&&r.bottom<=visualViewport.height&&
                    field.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));
                }""", arg=selector)
        page.evaluate("""()=>{
          delete visualViewport.height;
          visualViewport.dispatchEvent(new Event('resize'));
        }""")
        page.locator('#systemText').press('Escape')
        expect(page.locator('#systemText')).to_be_hidden()
        page.locator('#more').click()

        def below_picture(sheet):
            expect(page.locator(sheet)).to_be_visible()
            assert page.locator(sheet).bounding_box()['y'] >= original['y'] + original['height'] - 1
            assert picture.bounding_box() == original

        for child in ('connectionSheet', 'aboutSheet', 'shortcutSheet', 'accountSheet'):
            below_picture('#overlaySheet')
            entry = page.locator(f'#overlaySheet [data-open="{child}"]')
            entry.click()
            below_picture('#' + child)
            if child == 'accountSheet':
                page.locator('#scan').click()
                below_picture('#pairSheet')
                page.locator('#pairSheet [data-back]').click()
                below_picture('#accountSheet')
            page.locator(f'#{child} [data-back]').click()
            expect(entry).to_be_focused()
        page.locator('#overlaySheet [data-back]').click()
        expect(page.locator('#overlaySheet')).to_be_hidden()
        expect(page.locator('#more')).to_be_focused()
        page.locator('#more').click()
        page.locator('#full').click()
        page.locator('#extras').click()
        settings_button = page.locator('#fullscreenSettings')
        settings_button.click()
        full_picture = picture.bounding_box()
        assert full_picture['height'] > 0

        def full_settings_sheet(sheet_id):
            sheet = page.locator('#' + sheet_id)
            expect(sheet).to_be_visible()
            assert full_picture['y'] + full_picture['height'] <= sheet.bounding_box()['y'] + 1
            assert picture.bounding_box() == full_picture
            return sheet

        settings = full_settings_sheet('overlaySheet')
        expect(settings.locator('#full')).to_have_attribute('aria-label', '退出全屏')
        expect(settings.locator('#full')).to_have_attribute('aria-pressed', 'true')
        expect(settings.locator('#control')).to_be_visible()
        expect(settings.locator('#theme')).to_be_visible()
        for child in ('shortcutSheet', 'accountSheet', 'connectionSheet', 'aboutSheet'):
            entry = settings.locator(f'[data-open="{child}"]')
            entry.click()
            subpage = full_settings_sheet(child)
            subpage.locator('[data-back]').click()
            full_settings_sheet('overlaySheet')
            expect(entry).to_be_focused()
        settings.locator('[data-back]').click()
        expect(page.locator('#actionsSheet')).to_be_visible()
        expect(settings_button).to_be_focused()
        page.locator('#actionsSheet [data-back]').click()
        expect(page.locator('#extras')).to_be_focused()
        expect(page.locator('#bar #full')).to_be_visible()
        page.locator('#extras').click()
        settings_button.click()
        settings.locator('#full').click()
        expect(page.locator('#screen:is(:fullscreen,.immersive)')).to_have_count(0)
        assert not errors, errors
        page.close()


def check_quota_order(browser):
    page = browser.new_page(reduced_motion='reduce')
    page.set_default_timeout(6000)
    try:
        page.route('**/*', lambda route: route.abort())
        page.set_content(demo_html())
        page.wait_for_function('window.NX_CASE_READY===true')
        expected = page.evaluate("""async()=>{
          const data=NXDemo.state(),now=Date.now()/1000;
          data.accounts=data.accounts.slice(0,3);
          for(const [i,account] of data.accounts.entries()){
            Object.assign(account,{ok:true,fetched_at:now-5,quota_retained:i===1,
              quota_legacy:false,error_code:i===1?'network':null,
              windows:[{label:'5h',duration_mins:300,used:[5,10,60][i],
                resets_at:now+(i===0?-60:7200)}]});
          }
          const original=NXDemo.call;
          NXDemo.call=async(method,...args)=>method==='get_data'?structuredClone(data):original(method,...args);
          await NXPreview.refresh();
          return data.accounts[2].email;
        }""")
        page.locator('[data-action="quota-overview"]').click()
        page.locator('[data-action="toggle-quota-sort"]').click()
        page.get_by_role('button', name='5h', exact=True).click()
        rows = page.locator('.quota-overview-row[data-email]')
        expect(rows).to_have_count(3)
        expect(rows.first).to_have_attribute('data-email', expected)
        page.locator('[data-action="toggle-quota-sort"]').click()
        page.get_by_role('button', name='时间', exact=True).click()
        expect(rows.first).to_have_attribute('data-email', expected)
    finally:
        page.close()


if __name__ == '__main__':
    icon_dir = Path(__file__).resolve().parents[1] / 'src/ui/remote-mobile'
    for pixels in (32, 180, 192, 512):
        with Image.open(icon_dir / f'nx-icon-{pixels}.png') as png:
            assert_launcher_icon(png, pixels)
    print('PNG dimensions, solid launcher background and glyph maskable safe zone passed')
    with browser_session(sys.argv[1]) as chrome:
        for color in ('light', 'dark'):
            check_workspace(chrome, color)
            print(f'{color}: system theme switch, two IME sizes, settings navigation and install icons passed')
        check_quota_order(chrome)
        print('Fresh quota precedes expired and retained values in both sorts')
