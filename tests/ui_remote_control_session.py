"""Chrome regression with real mobile assets and simulated capture/authority."""
import json
from pathlib import Path
import shutil
import sys
import tempfile
from unittest.mock import patch

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'tools'))
from browser_session import browser_session
from build_mobile_harness import fixture
from build_assets.remote_assets import FILES
from build_mobile_harness import packet


def continuity(browser, remote):
    page = browser.new_page(viewport={'width': 390, 'height': 820}, has_touch=True)
    page.set_default_timeout(8000)
    controls, frames, attachments, commands, errors = [], [], [], [], []
    background, denied, stale = set(), set(), set()
    page.on('pageerror', lambda error: errors.append(str(error)))
    rows = [dict(id=name, title=name) for name in ('first', 'second', 'third', 'closed')]

    def send(route, message):
        route.send(json.dumps(message))

    def catalogue(route, windows):
        send(route, dict(type='list', mediaSessions=True, status=remote.status(),
                         supported=True, windows=windows))

    def control(route):
        controls.append(route)

        def receive(raw):
            message = json.loads(raw)
            commands.append(message)
            if 'csrf' in message or message['type'] == 'windows':
                catalogue(route, rows)
            elif message['type'] == 'ping':
                send(route, {'type': 'pong'})
            elif message['type'] == 'acquire':
                scope = ('windowId', 'epoch', 'media_epoch', 'generation', 'protection', 'claim_id')
                receipt = {key: message[key] for key in scope}
                name = message['windowId']
                if name in stale:
                    send(route, dict(receipt, type='focus', error='stale_frame'))
                    return
                if name in denied or (name in background and message.get('automatic') is True):
                    send(route, dict(receipt, type='focus'))
                    return
                background.discard(name)
                send(route, dict(receipt, type='acquired', state='CONTROLLING',
                                 leaseId='fixture', inputAck='lease-v1', masked=False))

        route.on_message(receive)

    def media(route):
        frames.append(route)

        def receive(raw):
            message = json.loads(raw)
            if 'windowId' in message:
                attachments.append(message)

        route.on_message(receive)

    def wait_for(check):
        for _ in range(100):
            if check():
                return
            page.wait_for_timeout(40)
        raise AssertionError(f'Expected event missing, commands {[m.get("type") for m in commands]}')

    def frame(version, epoch, colour, number=1, size=(96, 64)):
        meta = dict(media_epoch=version, epoch=epoch, frameId=number, size=size,
                    protection=epoch, generation=epoch, frameBinding='protection-v1')
        frames[-1].send(packet(Image.new('RGB', size, colour), meta, 960))

    def no_input():
        assert page.locator('#keyboard').is_disabled()

    def returned_to_list():
        page.locator('#plane canvas').wait_for(state='hidden')
        wait_for(lambda: page.evaluate('!document.fullscreenElement && !history.state?.nxLayer'))
        page.locator('#screen.landing #choices').wait_for()
        page.locator('#filmstripTray').wait_for(state='hidden')
        no_input()
        assert page.locator('#inputBar').is_hidden()

    def claims():
        return [m for m in commands if m.get('type') == 'acquire']

    def pixel():
        return page.locator('#plane canvas').evaluate(
            '(canvas)=>[...canvas.getContext("2d").getImageData(5,5,1,1).data]')

    def pick(target):
        if not page.locator('#windowHome').is_visible() and page.locator('#pick').get_attribute('aria-expanded') != 'true':
            page.locator('#pick').click()
        page.locator(f'.fs-card[data-target={target}]').click()

    def attach(target, epoch, colour):
        count, requests = len(attachments), len(claims())
        pick(target)
        wait_for(lambda: len(attachments) == count + 1)
        assert len(frames) == count + 1 and attachments[-1]['windowId'] == target
        no_input()
        frame(attachments[-1]['media_epoch'], epoch, colour)
        page.locator('#keyboard:enabled').wait_for()
        assert len(claims()) == requests + 1 and claims()[-1]['automatic'] is False
        assert claims()[-1]['media_epoch'] == attachments[-1]['media_epoch']

    page.route_web_socket('**/v2/control', control)
    page.route_web_socket('**/v2/frames', media)
    page.add_init_script("""{
      const Native = WebSocket;
      window.WebSocket = class extends Native {
        constructor(url) {
          super(url);
          if(url.endsWith('/control'))window.testControl=this;
        }
      };
    }""")
    page.goto(remote.url)
    attach('first', 11, 'red')

    def selections():
        return [m for m in commands if m.get('type') == 'selectTarget']

    pick('second')
    wait_for(lambda: len(selections()) == 1)
    second = selections()[-1]
    no_input()
    original = pixel()
    send(controls[-1], dict(second, type='targetSelected', error='target_pending'))
    catalogue(controls[-1], [row for row in rows if row['id'] != 'second'])
    wait_for(lambda: len(selections()) >= 2)
    assert selections()[-1] == second
    assert pixel() == original and page.locator('#plane canvas').is_visible()
    no_input()
    catalogue(controls[-1], rows)
    send(controls[-1], dict(second, type='targetSelected', epoch=12))
    frame(second['media_epoch'], 12, 'green')
    page.locator('#keyboard:enabled').wait_for()
    current_pixel = pixel()
    assert current_pixel != original

    pick('third')
    wait_for(lambda: selections()[-1]['windowId'] == 'third')
    third = selections()[-1]
    send(controls[-1], dict(second, type='targetSelected', epoch=12))
    frame(attachments[0]['media_epoch'], 11, 'red', number=2)
    page.wait_for_timeout(120)
    no_input()
    assert pixel() == current_pixel and page.locator('#plane canvas').is_visible()
    # The replacement frame can beat its receipt on the separate carrier.
    frame(third['media_epoch'], 13, 'blue')
    page.locator('#keyboard:enabled').wait_for()
    send(controls[-1], dict(third, type='targetSelected', epoch=13))
    assert len(controls) == len(frames) == 1
    assert [m['automatic'] for m in claims()] == [False, False, False]
    assert not any(m.get('type') == 'leave' for m in commands)
    paint, claim = [m for m in commands if m.get('media_epoch') == third['media_epoch']
                    and m['type'] in ('painted', 'acquire')]
    assert paint['type'] == 'painted' and paint['ack'] == claim['frameId']

    # Move the desktop foreground without sending a focus event, then resize.
    page.locator('#more').click()
    page.locator('#full').click()
    wait_for(lambda: page.evaluate("document.fullscreenElement===document.querySelector('#screen')"))
    background.add('third')
    frame(third['media_epoch'], 14, 'blue', size=(128, 72))
    returned_to_list()
    assert 'third' in background and len(controls) == len(frames) == 1
    assert len(claims()) == 4 and claims()[-1]['automatic'] is True
    assert claims()[-1]['media_epoch'] == third['media_epoch']
    attach('third', 14, 'blue')
    assert attachments[-1]['media_epoch'] > third['media_epoch']
    assert 'third' not in background

    # The desktop has committed B, but the phone still shows A when C fails.
    pick('second')
    wait_for(lambda: selections()[-1]['windowId'] == 'second')
    b = selections()[-1]
    pick('closed')
    wait_for(lambda: selections()[-1]['windowId'] == 'closed')
    c = selections()[-1]
    late = dict(b, type='targetSelected', epoch=15)
    send(controls[-1], late)
    original = pixel()
    frame(b['media_epoch'], 15, 'green')
    page.wait_for_timeout(100)
    no_input()
    assert pixel() == original
    send(controls[-1], dict(c, type='targetSelected', error='target_gone',
                            binding=dict(windowId='second', title='second',
                                         media_epoch=b['media_epoch'], epoch=15)))
    returned_to_list()
    assert page.locator('#cTargetName').inner_text() == '选择窗口'
    send(controls[-1], late)
    page.wait_for_timeout(100)
    assert not any(m['media_epoch'] == b['media_epoch'] for m in claims())
    assert len(controls) == 1 and len(frames) == 2
    attach('third', 16, 'blue')

    catalogue(controls[-1], [])
    page.wait_for_timeout(120)
    assert page.locator('#plane canvas').is_visible()

    page.evaluate('testControl.onroutechange()')
    wait_for(lambda: len(attachments) == 4)
    no_input()
    assert len(controls) == 1 and attachments[-1]['windowId'] == 'third'
    frame(attachments[-1]['media_epoch'], 17, 'blue')
    page.locator('#keyboard:enabled').wait_for()
    assert claims()[-1]['automatic'] is True

    send(controls[-1], dict(type='pong', inputPaused='focus_lost', epoch=17,
                            media_epoch=attachments[-1]['media_epoch']))
    wait_for(lambda: len(attachments) == 5)
    no_input()
    assert not page.locator('#screen').evaluate("el=>el.classList.contains('landing')")
    assert attachments[-1]['windowId'] == 'third'
    frame(attachments[-1]['media_epoch'], 18, 'blue')
    page.locator('#keyboard:enabled').wait_for()
    assert claims()[-1]['automatic'] is True

    controls[-1].close()
    wait_for(lambda: len(attachments) == 6)
    no_input()
    assert len(controls) == 2 and attachments[-1]['windowId'] == 'third'
    frame(attachments[-1]['media_epoch'], 19, 'blue')
    page.locator('#keyboard:enabled').wait_for()
    assert claims()[-1]['automatic'] is True
    frame(attachments[-1]['media_epoch'], 20, 'blue', size=(128, 72))
    wait_for(lambda: claims()[-1]['epoch'] == 20)
    page.locator('#keyboard:enabled').wait_for()
    assert claims()[-1]['automatic'] is True

    background.add('third')
    page.evaluate('testControl.onroutechange()')
    wait_for(lambda: len(attachments) == 7)
    no_input()
    frame(attachments[-1]['media_epoch'], 21, 'blue')
    returned_to_list()
    assert claims()[-1]['automatic'] is True and 'third' in background
    attach('third', 22, 'blue')
    assert len([m for m in commands if m.get('type') in ('key', 'text', 'click')]) == 0

    send(controls[-1], dict(type='pong', targetGone=attachments[-1]['media_epoch']))
    page.locator('#screen.landing #choices').wait_for()
    no_input()
    assert page.locator('#plane canvas').is_hidden()

    # Refusal of a deliberate selection must not silently retry or retain the frame.
    denied.add('first')
    count, requests = len(attachments), len(claims())
    pick('first')
    wait_for(lambda: len(attachments) == count + 1)
    frame(attachments[-1]['media_epoch'], 23, 'red')
    returned_to_list()
    assert len(claims()) == requests + 1 and claims()[-1]['automatic'] is False
    denied.clear()
    attach('first', 24, 'red')
    # A committed window with no first paint remains selectable. Retry the
    # same target and ignore the original frame if it eventually arrives.
    n = len(selections())
    pick('second')
    wait_for(lambda: len(selections()) == n + 1)
    missing = selections()[-1]
    send(controls[-1], dict(missing, type='targetSelected', epoch=25))
    page.locator('#plane canvas').wait_for(state='hidden')
    no_input()
    pick('second')
    wait_for(lambda: len(selections()) == n + 2)
    retry = selections()[-1]
    assert retry['media_epoch'] > missing['media_epoch']
    send(controls[-1], dict(retry, type='targetSelected', epoch=26))
    frame(missing['media_epoch'], 25, 'red')
    page.wait_for_timeout(100)
    no_input()
    assert not any(m['media_epoch'] == missing['media_epoch'] for m in claims())

    # A stale proof can be replaced once without reactivating a background app.
    stale.add('second')
    requests = len(claims())
    frame(retry['media_epoch'], 26, 'green')
    wait_for(lambda: len(claims()) == requests + 1)
    page.wait_for_timeout(100)
    no_input()
    assert claims()[-1]['automatic'] is False
    stale.clear()
    frame(retry['media_epoch'], 26, 'green', number=2)
    page.locator('#keyboard:enabled').wait_for()
    assert len(claims()) == requests + 2 and claims()[-1]['automatic'] is True
    assert claims()[-1]['frameId'] == 2

    # Acknowledging a switch must not cancel the new window's paint deadline.
    pick('first')
    wait_for(lambda: len(selections()) == n + 3)
    stalled = selections()[-1]
    send(controls[-1], dict(stalled, type='targetSelected', epoch=27))
    page.locator('#plane canvas').wait_for(state='hidden')
    no_input()
    page.locator('#screen.landing #choices').wait_for(timeout=11000)
    returned_to_list()
    assert '未收到窗口画面' in page.inner_text('#notice')
    assert not any(m['media_epoch'] == stalled['media_epoch'] for m in claims())
    assert page.evaluate('testControl.readyState === WebSocket.OPEN')
    attach('first', 28, 'red')

    # A late paint can pause input without losing foreground. Reattach once,
    # never reuse an old proof or request activation on behalf of the user.
    count, requests, start = len(attachments), len(claims()), len(commands)
    old = dict(type='pong', inputPaused='stale_frame', epoch=28,
               media_epoch=attachments[-1]['media_epoch'])
    send(controls[-1], old)
    wait_for(lambda: len(attachments) == count + 1)
    no_input()
    assert len(claims()) == requests and attachments[-1]['windowId'] == 'first'
    fresh = attachments[-1]['media_epoch']
    assert fresh > old['media_epoch']
    frame(fresh, 29, 'red')
    page.locator('#keyboard:enabled').wait_for()
    assert len(claims()) == requests + 1 and claims()[-1]['automatic'] is True
    assert claims()[-1]['media_epoch'] == fresh
    send(controls[-1], old)
    page.wait_for_timeout(100)
    assert page.locator('#keyboard').is_enabled()
    send(controls[-1], dict(old, media_epoch=fresh, epoch=29))
    returned_to_list()
    page.wait_for_timeout(700)
    assert len(attachments) == count + 1 and len(claims()) == requests + 1
    assert not any(m['type'] in ('key', 'text', 'move', 'tap', 'click', 'selectTarget')
                   for m in commands[start:])
    assert not errors, errors
    page.close()


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(prefix='nx-control-session-') as folder:
        assets = Path(folder) / 'resources' / 'remote-mobile'
        assets.mkdir(parents=True)
        for name in FILES:
            shutil.copyfile(ROOT / 'src' / 'ui' / ('' if name == 'tokens.css' else 'remote-mobile') / name,
                            assets / name)
        with (patch.dict('os.environ', {'NX_BUILD_ROOT': folder}),
              fixture(True) as remote, browser_session(sys.argv[1]) as chrome):
            continuity(chrome, remote)
    print('Chrome passed interleaved switch recovery, catalog gaps, resize focus safety and route handoff.')
