"""Exercise the mobile composer using trusted Chrome touch events."""
import io
import os
from pathlib import Path
import sys

from PIL import Image
from playwright.sync_api import expect

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools'))
from browser_session import browser_session
from build_mobile_harness import fixture


def screenshot(page, name):
    if folder := os.getenv('NX_SCREENSHOTS'):
        output = Path(folder)
        output.mkdir(parents=True, exist_ok=True)
        page.screenshot(path=output / (name + '.png'))


def touch_composer(browser, theme):
    with fixture(True) as remote:
        page = browser.new_page(viewport={'width': 390, 'height': 844}, is_mobile=True,
                                has_touch=True, color_scheme=theme, reduced_motion='reduce')
        try:
            page.set_default_timeout(6000)
            def enable_fixture_files(route):
                result = route.fetch()
                data = result.json()
                if result.ok:
                    data.setdefault('capabilities', {})['fileUpload'] = True
                route.fulfill(response=result, json=data)

            page.route('**/v2/session', enable_fixture_files)
            page.goto(remote.url)
            page.locator('#choices [data-target=fixture]').tap()
            keyboard = page.locator('#keyboard')
            expect(keyboard).to_be_enabled()
            keyboard.tap()
            field = page.locator('#systemText')
            clip = page.locator('#files')
            commit = page.locator('#commitText')
            expect(field).to_be_focused()
            expect(commit).to_be_disabled()
            initial_height = field.bounding_box()['height']
            page.evaluate("""()=>{
              const field=document.querySelector('#systemText'), clip=document.querySelector('#files');
              const picker=document.querySelector('#fileInput');
              window.trace={focus:0,blur:0,picker:[],tap:[]};
              field.addEventListener('focus',()=>trace.focus++);
              field.addEventListener('blur',()=>trace.blur++);
              for(const t of ['click','change','cancel'])picker.addEventListener(t,()=>
                trace.picker.push([t,document.activeElement===field]));
              for(const t of ['pointerdown','click'])clip.addEventListener(t,()=>trace.tap.push(t));
            }""")

            def choose():
                with page.expect_file_chooser() as intercepted:
                    clip.tap()
                picker = intercepted.value
                assert picker.element.get_attribute('id') == 'fileInput'
                return picker

            def no_focus():
                page.evaluate('new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)))')
                expect(field).not_to_be_focused()
                assert page.evaluate('trace.focus') == 0
                assert page.evaluate('trace.picker.every(event=>!event[1])')

            # The field is focused before the touch. The picker sees the blur
            # before its trusted click is delivered and focus stays put.
            choose().set_files([{'name': 'draft.txt', 'mimeType': 'text/plain', 'buffer': b'fixture'}])
            expect(page.locator('#attachments .attachment')).to_have_count(1)
            assert page.evaluate('trace.tap') == ['pointerdown', 'click']
            assert page.evaluate('trace.picker.map(row=>row[0])') == ['click', 'change']
            assert page.evaluate('trace.blur') == 1
            no_focus()
            expect(commit).to_be_enabled()
            if theme == 'light':
                screenshot(page, '01-attachment-return-light')

            # Chromium interception suppresses the OS chooser. Dispatch its
            # cancel event on the intercepted input to model returning empty.
            choose().element.dispatch_event('cancel')
            expect(page.locator('#attachments .attachment')).to_have_count(1)
            assert page.evaluate('trace.picker.at(-1)[0]') == 'cancel'
            assert page.evaluate('trace.blur') == 1
            no_focus()

            # Decode previews after the controls have rendered. The open
            # draft must retain the same remove button through the update.
            data = io.BytesIO()
            Image.new('RGB', (96, 64), 'gray').save(data, 'PNG')
            page.evaluate("""()=>{
              const decode=window.createImageBitmap;
              window.createImageBitmap=(blob,...args)=>blob instanceof File ?
                new Promise((resolve,reject)=>{window.releasePreview=()=>decode(blob,...args).then(resolve,reject)}) :
                decode(blob,...args);
            }""")
            choose().set_files([{'name': 'draft.png', 'mimeType': 'image/png', 'buffer': data.getvalue()}])
            remove = page.locator('#attachments .attachment button')
            expect(remove).to_have_count(2)
            page.evaluate("""()=>{
              window.originalRemove=document.querySelector('#attachments .attachment:last-child button');
              releasePreview();
            }""")
            expect(page.locator('#attachments canvas')).to_be_visible()
            assert page.evaluate('originalRemove.isConnected')
            no_focus()
            remove.last.tap()
            remove.first.focus()
            remove.first.press('Enter')
            expect(clip).to_be_focused()
            assert clip.evaluate("el=>el.matches(':focus-visible') && getComputedStyle(el).outlineWidth==='2px'")
            expect(commit).to_be_disabled()
            assert field.bounding_box()['height'] == initial_height

            def no_clip_ring():
                assert clip.evaluate("el=>getComputedStyle(el).outlineStyle==='none'")

            page.locator('#fnKey').tap()
            expect(page.locator('#quickBar')).to_be_visible()
            no_clip_ring()
            for selector in ('#files', '#fnKey', '#commitText', '#manageShortcuts'):
                box = page.locator(selector).bounding_box()
                assert min(box['width'], box['height']) >= 40, (selector, box)
            for selector in ('#arrowKeys [data-key="ArrowLeft"]', '#arrowKeys [data-key="Backspace"]',
                             '#arrowKeys [data-key="Delete"]', '#selectAll'):
                page.locator(selector).tap()
                no_focus()
                no_clip_ring()

            choose().set_files([{'name': 'last.txt', 'mimeType': 'text/plain', 'buffer': b'fixture'}])
            expect(remove).to_have_count(1)
            remove.first.focus()
            page.keyboard.press('ArrowRight')
            expect(remove.first).to_be_focused()
            assert remove.first.evaluate("el=>el.matches(':focus-visible') && getComputedStyle(el).outlineWidth==='2px'")
            remove.first.tap()
            expect(remove).to_have_count(0)
            no_clip_ring()
            no_focus()
            if theme == 'dark':
                screenshot(page, '02-shortcuts-without-keyboard-dark')
            page.locator('#manageShortcuts').tap()
            expect(page.locator('#shortcutSheet')).to_be_visible()
            expect(page.locator('#shortcutSheet [data-back]')).to_be_visible()
            assert page.locator('#shortcutSheet .sh-body').evaluate("e=>getComputedStyle(e).overscrollBehaviorY") == 'contain'
            page.locator('#shortcutSheet [data-back]').tap()
            no_focus()

            # Dismiss the editor locally. The same tap must never reach the PC.
            for target in ('#pad', '#trackpad'):
                expect(keyboard).to_be_enabled()
                keyboard.tap()
                expect(field).to_be_focused()
                field.fill('one\ntwo\nthree\nfour')
                assert field.bounding_box()['height'] > initial_height
                field.fill('')
                expect(commit).to_be_disabled()
                assert field.bounding_box()['height'] == initial_height
                before = len(remote.messages)
                page.locator(target).tap()
                expect(field).to_be_hidden()
                assert not any(row['type'] in ('tap', 'mouse_down', 'mouse_up') for row in remote.messages[before:])
            for selector in ('#more', '#pick'):
                page.evaluate('trace.focus=0')
                page.locator(selector).tap()
                no_focus()
                page.keyboard.press('Escape')

            page.locator('#more').tap()
            page.locator('#full').tap()
            page.locator('#screen').evaluate("el=>el.style.setProperty('--safe-bottom','34px')")
            page.locator('#floatKeys').tap()
            assert page.locator('#kbdSheet').evaluate("""el=>{
              const {bottom,paddingBottom}=getComputedStyle(el);
              return bottom==='8px'&&paddingBottom==='34px'&&getComputedStyle(el).overscrollBehaviorY==='contain';
            }""")
            field.fill('fixture')
            expect(commit).to_be_enabled()
            for height in (280, 220):
                page.evaluate("""height=>{
                  Object.defineProperty(visualViewport,'height',{configurable:true,value:height});
                  visualViewport.dispatchEvent(new Event('resize'));
                }""", height)
                for target in (clip, commit):
                    box = target.bounding_box()
                    assert box['height'] >= 40 and box['y'] + box['height'] <= height - 34, (height, box)
                    assert target.evaluate("""el=>{
                      const {x,y,width,height}=el.getBoundingClientRect();
                      return el.contains(document.elementFromPoint(x+width/2,y+height/2));
                    }""")
            assert page.locator('#pad').evaluate("""el=>{
              const s=getComputedStyle(el);
              return s.userSelect==='none'&&s.touchAction==='none'&&
                s.webkitTapHighlightColor==='rgba(0, 0, 0, 0)';
            }""")
        finally:
            page.close()


if __name__ == '__main__':
    with browser_session(sys.argv[1]) as chrome:
        for theme in ('light', 'dark'):
            touch_composer(chrome, theme)
            print(f'{theme}: picker focus, attachments, shortcuts, touch dismissal and safe area passed')
