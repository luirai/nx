"""Isolated startup regression with an installed Chrome (Playwright)."""
import base64
import hashlib
import json
import os
import re
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import sync_playwright, expect

UI = Path(__file__).resolve().parents[1] / 'src/ui'
BUILD = '0123456789ab'
HOST = 'A' * 22
SAVED = f'/h/{HOST}/{"B" * 22}/'
SCAN = f'/h/{HOST}/{"C" * 22}/'
ORIGIN = 'http://localhost:18769'
KEY = 'A' * 43


def sha(content):
    return base64.b64encode(hashlib.sha256(content).digest()).decode()


def fixture(browser, *, fault=None, init='', replies=None, dpr=2, mock_socket=True, probe=False):
    context = browser.new_context(viewport={'width': 390, 'height': 844}, is_mobile=True,
                                  device_scale_factor=dpr, has_touch=True, color_scheme='dark')
    context.add_init_script(init)
    page = context.new_page()
    if mock_socket:
        page.route_web_socket(re.compile('/v2/control'), lambda socket: None)
    asset_types = {'.js': 'text/javascript', '.css': 'text/css', '.html': 'text/html',
                   '.png': 'image/png', '.webmanifest': 'application/manifest+json'}
    assets = {}
    for file in (UI / 'remote-mobile').iterdir():
        if file.suffix in asset_types:
            data = file.read_bytes()
            assets[file.name] = data if file.suffix == '.png' else data.replace(b'__NXV__', BUILD.encode())
    if probe:
        from character_probe import instrument
        assets['surface.js'] = instrument(assets['surface.js'].decode()).encode()
    assets['tokens.css'] = (UI / 'tokens.css').read_bytes()
    html = assets['index.html'].decode()
    for name in ('app.js', 'tokens.css', 'mobile.css'):
        integrity = sha(b'wrong') if fault == 'sri' and name == 'mobile.css' else sha(assets[name])
        html = html.replace(f'__SRI_{name}__', integrity).replace(f'"./{name}?', f'"/assets/{BUILD}/{name}?')
    script = re.search(r'<script id="nx-bootstrap">(.*?)</script>', html, re.S)[1].replace('\r\n', '\n')
    headers = {'Content-Security-Policy': f"default-src 'self'; script-src 'self' 'sha256-{sha(script.encode())}'; "
               "style-src 'self' 'unsafe-inline'; form-action 'self'"}
    calls = []
    replies = list(replies or [(200, {'route': 'wifi', 'csrf': 'fixture', 'write': False})])

    def serve(route):
        path = urlsplit(route.request.url).path
        if path.endswith('/v2/session'):
            calls.append(('session', path))
            status, body = replies.pop(0) if len(replies) > 1 else replies[0]
            route.fulfill(status=status, json=body, headers={'X-NX': '2'})
        elif path.endswith('/v2/pair'):
            calls.append(('pair', path))
            route.fulfill(status=403, json={'authorization': 'ended'}, headers={'X-NX': '2'})
        elif path.startswith('/assets/'):
            name = path.rsplit('/', 1)[1]
            if fault == 'conflict' and name == 'app.js':
                route.fulfill(status=409)
            elif fault == 'missing' and name == 'keyboard.js':
                route.fulfill(status=404)
            elif fault == 'timeout' and name == 'keyboard.js':
                return
            elif name in assets:
                route.fulfill(body=assets[name], content_type=asset_types[Path(name).suffix])
            else:
                route.fulfill(status=404)
        else:
            route.fulfill(body=html, headers=headers, content_type='text/html; charset=utf-8')

    context.route(ORIGIN + '/**', serve)
    return context, page, calls


def pairing_entry(browser, ready, camera):
    # Route every request to the local fixture. Simulate the camera API only.
    init = """
        window.BarcodeDetector=class {
          async detect(video){
            if(video.readyState<2)return [];
            return [{rawValue:location.origin+'/#pair='+'A'.repeat(43)}];
          }
        };
        navigator.mediaDevices.getUserMedia=async()=>{
          const canvas=document.createElement('canvas');
          const stream=canvas.captureStream(10);
          window.track=stream.getVideoTracks()[0];
          canvas.getContext('2d').fillRect(0,0,10,10);
          return stream;
        };
    """ if camera else ''
    context,page,calls=fixture(browser,init=init,mock_socket=False,replies=[
        (200, {'route':'wifi','csrf':'fixture','write':False}), (403, {'authorization':'ended'})])
    try:
        page.route_web_socket(re.compile('/v2/control'),lambda socket:socket.send(ready))
        page.goto(ORIGIN+'/')
        if camera:
            with page.expect_response('**/v2/pair',timeout=5000):
                page.locator('#homePair').tap()
        else:
            page.locator('#homePair').tap()
            expect(page.locator('#pairLink')).to_be_visible()
            with page.expect_response('**/v2/pair',timeout=5000):
                page.locator('#pairLink').fill(ORIGIN+'/#pair='+KEY)
                page.locator('#scanForm button').tap()
        if camera:
            assert page.evaluate("track.readyState==='ended'")
        assert [name for name,_ in calls]==['session','session','pair']
    finally:
        context.close()


def main():
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(
            channel='chrome' if not os.environ.get('NX_BROWSER') else None,
            executable_path=os.environ.get('NX_BROWSER'),
        )
        context, page, calls = fixture(browser, mock_socket=False, init='''
            Intl.Segmenter=undefined;
            window.IntersectionObserver=window.ResizeObserver=window.VideoDecoder=window.EncodedVideoChunk=undefined;
        ''')
        controls = []
        page.route_web_socket(re.compile('/v2/control'), lambda socket: controls.append(socket))
        page.goto(ORIGIN + '/#pair=fixture')
        expect(page.locator('#bootState')).to_have_text('正在连接电脑')
        expect(page.locator('#screen')).to_be_hidden()
        expect(page.locator('#bootRetry')).to_be_hidden()
        ready = json.dumps({'type': 'list', 'windows': [], 'supported': True,
                            'status': {'switching': {'active': False}, 'resume': {'enabled': False}, 'accounts': []}})
        expect(page.locator('#startup')).to_have_attribute('data-state', 'slow', timeout=5500)
        assert len(controls) == 1
        controls[0].send(ready)
        expect(page.locator('#screen')).to_be_visible()
        expect(page.locator('#startup')).to_be_hidden()
        assert page.url == ORIGIN + '/'
        assert calls == [('session', '/v2/session')]
        context.close()

        # Channel loss can race a restart. Only the authenticated session
        # response decides whether a new QR code is required.
        valid = (200, {'route': 'wifi', 'csrf': 'fixture', 'write': False})
        context, page, calls = fixture(browser, mock_socket=False, replies=[
            valid, (503, {}), valid, (403, {'authorization': 'ended'})])
        controls = []
        page.route_web_socket(re.compile('/v2/control'), lambda socket: controls.append(socket))
        page.goto(ORIGIN + '/')
        for i in range(2):
            for _ in range(120):
                if len(controls) > i:
                    break
                page.wait_for_timeout(30)
            assert len(controls) == i + 1, calls
            controls[i].send(ready)
            expect(page.locator('#startup')).to_be_hidden()
            controls[i].send(json.dumps({'type': 'revoked'}))
        expect(page.locator('#startup[data-state=ended]')).to_be_visible()
        assert len(calls) == 4
        context.close()

        for camera in (False,True):
            pairing_entry(browser,ready,camera)

        for fault in ('conflict', 'missing', 'sri'):
            context, page, calls = fixture(browser, fault=fault)
            page.goto(ORIGIN + '/')
            expect(page.locator('#bootState')).to_have_text('页面加载失败')
            expect(page.locator('#bootRetry')).to_be_enabled()
            expect(page.locator('#screen')).to_be_hidden()
            assert not calls
            with page.expect_navigation():
                page.locator('#bootRetry').click()
            expect(page.locator('#bootState')).to_have_text('页面加载失败')
            context.close()

        for status in (403, 503):
            context, page, calls = fixture(browser, replies=[(status, {})], init=f"""
                window.VideoDecoder=window.EncodedVideoChunk=undefined;
                localStorage.setItem('nx-key:'+location.origin+'{SAVED}','{KEY}');
                localStorage.setItem('nx-last-slot','{SAVED}');
            """)
            page.goto(ORIGIN + SCAN + '#pair=fixture&k=' + KEY)
            expect(page.locator('#bootState')).to_have_text('等待电脑上线' if status == 503 else '暂时连不上电脑')
            assert page.url == ORIGIN + SCAN + '#pair=fixture&k=' + KEY
            assert page.evaluate("(path)=>localStorage.getItem('nx-key:'+location.origin+path)", SAVED) == KEY
            assert calls and all(call == ('session', SAVED + 'v2/session') for call in calls)
            context.close()

        context, page, calls = fixture(browser, replies=[
            (503, {}), (200, {'route': 'wifi', 'csrf': 'fixture', 'write': False})
        ], mock_socket=False)
        controls = []
        page.route_web_socket(re.compile('/v2/control'), lambda socket: controls.append(socket))
        page.goto(ORIGIN + '/')
        expect(page.locator('#bootState')).to_have_text('等待电脑上线')
        expect(page.locator('#bootCode')).to_be_hidden()
        # Allow the 70 ms lifecycle debounce to elapse. The first pageshow
        # must not open another session ahead of the explicit retry.
        page.wait_for_timeout(140)
        assert len(calls) == 1 and not controls
        page.locator('#bootRetry').tap()
        expect(page.locator('#bootRetry')).to_be_disabled()
        expect(page.locator('#screen')).to_be_hidden()
        for _ in range(40):
            if controls:
                break
            page.wait_for_timeout(25)
        assert len(controls) == 1
        controls[0].send(ready)
        expect(page.locator('#startup')).to_be_hidden()
        expect(page.locator('#screen')).to_be_visible()
        assert len(calls) == 2
        context.close()

        context, page, calls = fixture(browser, replies=[(403, {'authorization': 'ended'})])
        page.goto(ORIGIN + '/#pair=fixture')
        expect(page.locator('#bootState')).to_have_text('请重新扫码')
        expect(page.locator('#bootRetry')).to_be_hidden()
        assert calls == [('session', '/v2/session'), ('pair', '/v2/pair')]
        context.close()

        context, page, calls = fixture(browser, init='window.AbortController=undefined')
        page.goto(ORIGIN + '/')
        expect(page.locator('#bootState')).to_have_text('浏览器不支持远控')
        expect(page.locator('#bootRetry')).to_be_hidden()
        assert not calls
        context.close()

        context, page, calls = fixture(browser, replies=[(403, {'authorization':'ended'})])
        page.route('**/v2/pair',lambda route: route.fulfill(
            status=202,headers={'X-NX':'2'},json={'id':'123456','proof':'fixture'}))
        page.goto(ORIGIN + '/#pair=fixture')
        expect(page.locator('#startup[data-state=pairing]')).to_be_visible()
        expect(page.locator('#bootState')).to_have_text('请在电脑端点击允许配对')
        expect(page.locator('#bootPair,.pair-code')).to_have_count(0)
        assert '123' not in page.inner_text('#startup')
        context.close()

        context, page, calls = fixture(browser, fault='timeout')
        page.goto(ORIGIN + '/', wait_until='commit')
        expect(page.locator('#bootCode')).to_have_text(BUILD + ' / assets / timeout', timeout=6000)
        expect(page.locator('#bootRetry')).to_be_enabled()
        assert not calls
        context.close()
        browser.close()
    print('Chrome startup and pairing regressions passed')


if __name__ == '__main__':
    main()
