"""System IME in mobile Chrome with a loopback host and no desktop input."""
import os
from pathlib import Path
import shutil
import tempfile
from unittest.mock import patch

from playwright.sync_api import expect

from ui_remote_mobile_checks import browser_session, fixture
from build_assets.remote_assets import FILES

ROOT = Path(__file__).resolve().parents[1]


def open_editor(browser, remote, theme='dark'):
    page = browser.new_page(viewport={'width': 390, 'height': 844}, is_mobile=True,
                            has_touch=True, color_scheme=theme, reduced_motion='reduce')
    page.set_default_timeout(5000)
    errors = []
    page.on('pageerror', lambda error: errors.append(str(error)))
    page.add_init_script("""{
      sessionStorage.setItem('nx-keyboard','fallback');
      window.WebSocket=class extends WebSocket {
        constructor(...args){
          super(...args);
          if(String(args[0]).endsWith('/control'))window.controlSocket=this;
        }
      };
    }""")
    page.goto(remote.url)
    page.tap('#screen.landing #choices [data-target=fixture]')
    page.wait_for_selector('#keyboard:enabled')
    expect(page.locator('#systemText')).to_be_hidden()
    expect(page.locator('#openEditor')).to_be_visible()
    expect(page.locator('#fallbackKeys,#systemKeys,#keyRows,#suggestions,#candidateBar,#voiceSheet,#editorMic,#talkHold')).to_have_count(0)
    return page, errors


def snapshot(page, name):
    if folder := os.getenv('NX_SCREENSHOTS'):
        page.screenshot(path=Path(folder) / f'{name}.png')


def touch_controls(page, cdp, remote):
    pad = page.locator('#trackpad').bounding_box()
    x, y = pad['x'] + pad['width']/2, pad['y'] + pad['height']/2
    n = len(remote.messages)

    def touch(kind, *points):
        cdp.send('Input.dispatchTouchEvent', {'type': 'touch' + kind, 'touchPoints': [
            {'x': u, 'y': v, 'id': i + 1} for i, (u, v) in enumerate(points)]})

    page.touchscreen.tap(x, y)
    touch('Start', (x, y))
    touch('Move', (x + 20, y))
    touch('End')
    touch('Start', (x - 24, y), (x + 24, y))
    touch('Move', (x - 24, y - 50), (x + 24, y - 50))
    touch('Cancel')
    for _ in range(40):
        seen = {m['type'] for m in remote.messages[n:]}
        if {'tap', 'wheel', 'move'} <= seen:
            break
        page.wait_for_timeout(25)
    assert {'tap', 'wheel', 'move'} <= seen and not {'key', 'text'} & seen, seen


def hold_receipt(page):
    # Leave heartbeats and all other responses alone.
    page.evaluate("""() => {
      const ws=controlSocket, receive=ws.onmessage;
      window.releaseAck=null;
      ws.onmessage=event=>{
        const message=JSON.parse(event.data);
        if(message.type!=='ack'||!message.leaseId)return receive.call(ws,event);
        ws.onmessage=receive;
        window.releaseAck=()=>receive.call(ws,event);
      };
    }""")


def run(browser):
    with fixture(True) as remote:
        page, errors = open_editor(browser, remote)
        cdp = page.context.new_cdp_session(page)
        field, send = page.locator('#systemText'), page.locator('#commitText')
        quick = page.locator('#quickBar')

        def inputs():
            return [(m['type'], m.get('value')) for m in remote.messages if m['type'] in ('text', 'key')]

        def received(expected):
            for _ in range(40):
                if len(inputs()) >= len(expected):
                    break
                page.wait_for_timeout(25)
            assert inputs() == expected, inputs()

        def shortcuts(*values):
            page.evaluate("""values => {
              const keys=[...document.querySelectorAll('#keys button')];
              for(const key of values)keys.find(b=>b.textContent===key).click();
            }""", values)

        snapshot(page, 'idle')
        page.tap('#keyboard')
        expect(field).to_be_focused()
        expect(send).to_be_disabled()
        expect(quick).to_be_hidden()
        snapshot(page, 'expanded')
        cdp.send('Input.imeSetComposition', dict(text='nihao', selectionStart=5, selectionEnd=5))
        expect(field).to_have_value('nihao')
        expect(send).to_be_disabled()
        field.dispatch_event('keydown', {'key': 'Enter', 'isComposing': True})
        assert not inputs()
        snapshot(page, 'composition')
        phrase = '你好，世界 123 👩‍💻'
        cdp.send('Input.insertText', {'text': phrase})
        expect(field).to_have_value(phrase)
        expect(send).to_be_enabled()
        field.press('Enter')
        expect(field).to_have_value(phrase)
        assert not inputs()

        # Closing and reopening keeps unsubmitted text local. Fn is always collapsed.
        page.tap('#fnKey')
        expect(quick).to_be_visible()
        page.tap('#keyboard')
        expect(field).not_to_be_focused()
        expect(quick).to_be_hidden()
        page.tap('#keyboard')
        expect(field).to_be_focused()
        expect(field).to_have_value(phrase)
        expect(quick).to_be_hidden()
        assert not inputs()
        hold_receipt(page)
        send.tap()
        page.wait_for_function('() => !!window.releaseAck')
        expect(send).to_be_disabled()
        expected = [('text', phrase)]
        received(expected)
        page.evaluate('releaseAck()')
        expect(field).to_have_value('')
        expect(send).to_be_disabled()

        # Limit by Unicode code points, not UTF-16 units. A delayed receipt for
        # a submitted draft must leave subsequent local edits alone.
        limit = '字' * 255 + '🙂'
        field.fill(limit + '！')
        send.tap()
        expect(field).to_have_value(limit + '！')
        expect(page.locator('#notice')).to_contain_text('256')
        received(expected)
        field.fill(limit)
        hold_receipt(page)
        send.tap()
        page.wait_for_function('() => !!window.releaseAck')
        expected.append(('text', limit))
        received(expected)
        field.fill('下一句')
        page.evaluate('releaseAck()')
        expect(field).to_have_value('下一句')
        expect(send).to_be_enabled()
        field.clear()
        touch_controls(page, cdp, remote)

        # Only an explicit shortcut can send Enter. Delay the first acknowledgement
        # to check that the remaining shortcuts cannot overtake it.
        page.tap('#fnKey')
        expect(quick).to_be_visible()
        hold_receipt(page)
        shortcuts('Esc', 'Enter', 'Ctrl+C')
        page.wait_for_function('() => !!window.releaseAck')
        received(expected + [('key', 'Esc')])
        page.evaluate('releaseAck()')
        expected += [('key', key) for key in ('Esc', 'Enter', 'Ctrl+C')]
        received(expected)
        page.tap('#keyboard')

        # The separate clipboard action uses only the synthetic clipboard.
        page.evaluate("""() => {
          Object.defineProperty(navigator,'clipboard',{value:{readText:async()=> 'a👩‍💻b'}});
        }""")
        page.tap('#more')
        page.tap('#stagePaste')
        expected.append(('text', 'a👩‍💻b'))
        received(expected)
        for sep in ('\r', '\n', '\r\n', '\v', '\f', '\x1c', '\x1d', '\x1e', '\x85', '\u2028', '\u2029'):
            page.evaluate("""s=>{
              navigator.clipboard.readText=async()=> 'x'.repeat(201)+s+'next';
              document.querySelector('#more').click();
              document.querySelector('#stagePaste').click();
            }""", sep)
        received(expected)

        # A late result cannot flush queued keys across interruption or revocation.
        page.tap('#keyboard')
        page.tap('#fnKey')
        for event in ('blur', 'offline', 'revoked'):
            hold_receipt(page)
            shortcuts('Esc', 'Enter')
            page.wait_for_function('() => !!window.releaseAck')
            expected.append(('key', 'Esc'))
            page.evaluate("""event=>{
              if(event==='revoked')controlSocket.onmessage({data:JSON.stringify({type:'revoked'})});
              else dispatchEvent(new Event(event));
              releaseAck();
            }""", event)
            if event == 'revoked':
                expect(page.locator('#keyboard')).to_be_disabled()
                expect(field).to_be_hidden()
            else:
                page.tap('#resumeInput')
            received(expected)
        assert not errors, errors
        page.close()


def sizes(browser):
    # A desktop browser has no OS keyboard. Simulate the visual viewport reported
    # when the layout viewport stays fixed and the system IME covers the bottom.
    for theme in ('light', 'dark'):
        with fixture(True) as remote:
            page, errors = open_editor(browser, remote, theme)
            field = page.locator('#systemText')

            def viewport(height):
                page.evaluate("""height=>{
                  const view=visualViewport;
                  if(height)Object.defineProperty(view,'height',{configurable:true,value:height});
                  else delete view.height;
                  view.dispatchEvent(new Event('resize'));
                }""", height)

            def visible_controls(*selectors):
                clipped = page.evaluate("""selectors=>selectors.filter(selector=>{
                  const el=document.querySelector(selector),r=el.getBoundingClientRect();
                  const top=visualViewport.offsetTop, bottom=top+visualViewport.height;
                  const hit=document.elementFromPoint(r.left+r.width/2, r.top+r.height/2);
                  return !r.width||!r.height||r.left<-.5||r.top<top-.5||r.right>innerWidth+.5||
                         r.bottom>bottom+.5||!el.contains(hit);
                })""", list(selectors))
                assert not clipped, (theme, width, height, opened, clipped)

            for width, height, opened in ((320, 568, 300), (390, 844, 460), (480, 320, 190),
                                           (568, 320, 180), (844, 390, 210)):
                page.set_viewport_size({'width': width, 'height': height})
                page.wait_for_function('h=>visualViewport.height===h', arg=height)
                name = f'ime-{theme}-{width}x{height}'
                snapshot(page, name + '-closed')
                page.tap('#keyboard')
                expect(field).to_be_focused()
                viewport(opened)
                visible_controls('#systemText', '#commitText', '#fnKey')
                page.tap('#fnKey')
                visible_controls('#systemText', '#commitText', '#fnKey', '#manageShortcuts')
                snapshot(page, name + '-open')
                viewport(None)
                page.tap('#keyboard')
                expect(field).to_be_hidden()
                expect(page.locator('#quickBar')).to_be_hidden()
                expect(page.locator('#openEditor')).to_be_visible()
                visible_controls('#keyboard', '#trackpad', '#openEditor')

                page.tap('#full')
                expect(page.locator('#floatKeys')).to_be_visible()
                page.tap('#floatKeys')
                expect(field).to_be_focused()
                viewport(opened)
                visible_controls('#systemText', '#commitText', '#fnKey', '#floatKeys', '#full')
                page.tap('#fnKey')
                visible_controls('#systemText', '#commitText', '#fnKey', '#manageShortcuts', '#floatKeys')
                viewport(None)
                page.tap('#floatKeys')
                expect(field).to_be_hidden()
                expect(page.locator('#fnKey')).to_have_attribute('aria-expanded', 'false')
                page.tap('#full')
                expect(page.locator('#keyboard')).to_be_visible()
            assert not errors, errors
            page.close()


if __name__ == '__main__':
    if folder := os.getenv('NX_SCREENSHOTS'):
        Path(folder).mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(prefix='nx-ime-') as root:
        assets = Path(root) / 'resources' / 'remote-mobile'
        assets.mkdir(parents=True)
        for name in FILES:
            source = ROOT / 'src/ui' / ('' if name == 'tokens.css' else 'remote-mobile')
            shutil.copyfile(source / name, assets / name)
        with (patch.dict(os.environ, {'NX_BUILD_ROOT': root}),
              browser_session(Path(os.environ['NX_BROWSER'])) as browser):
            run(browser)
            sizes(browser)
    print('Chrome passed system IME, explicit input, shortcut order and visual viewport checks.')
