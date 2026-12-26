"""Offline mobile voice regression using installed Chrome, real Vosk and a synthetic WAV.

Set NX_SPEECH_ROOT to the local speech asset directory and NX_TEST_WAV to a
synthesized Mandarin reading of “你好，请帮我检查一下这个文件”. No downloads,
real microphone, real session, or persistent browser profile are needed.
"""
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import re
from threading import Lock, Thread
from time import monotonic
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

from ui_remote_mobile_phase4 import setup, stage


MODEL = 'cn-022-v1'
WORKER = 'recognizer-v2.js'
PART_SIZE = 1 << 20
PART_COUNT = 42
CSP = "default-src 'none'; script-src 'wasm-unsafe-eval'; connect-src 'self'"


@contextmanager
def local_assets(root):
    # Sending a 44 MB model through Playwright's synchronous route.fulfill
    # blocks the test driver for seconds and delays the simulated finger lift.
    prefix = f'/assets/speech/{MODEL}/'
    worker, model = root / WORKER, root / 'model.tar.gz'
    size = model.stat().st_size
    assert (PART_COUNT - 1) * PART_SIZE < size <= PART_COUNT * PART_SIZE
    names = {prefix + WORKER: (worker, 0, worker.stat().st_size)}
    attempts = {}
    for index in range(PART_COUNT):
        path = prefix + f'model-part-{index}'
        offset = index * PART_SIZE
        names[path] = (model, offset, min(PART_SIZE, size - offset))
        attempts[path] = 0
    retry = prefix + f'model-part-{PART_COUNT // 2}'
    lock = Lock()

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path not in names:
                self.send_error(404)
                return
            asset, offset, length = names[self.path]
            if asset == model:
                with lock:
                    attempts[self.path] += 1
                    fail = self.path == retry and attempts[self.path] == 1
                if fail:
                    self.send_response(503)
                    self.send_header('Cache-Control', 'no-store')
                    self.send_header('Content-Length', '0')
                    self.end_headers()
                    return
            self.send_response(200)
            if asset == worker:
                self.send_header('Content-Type', 'text/javascript')
                self.send_header('Content-Security-Policy', CSP)
            else:
                self.send_header('Content-Type', 'application/octet-stream')
            self.send_header('Content-Length', str(length))
            self.end_headers()
            with asset.open('rb') as source:
                self.connection.sendfile(source, offset=offset, count=length)

        def log_message(self, *args):
            pass

    with ThreadingHTTPServer(('127.0.0.1', 0), Handler) as server:
        origin = f'http://127.0.0.1:{server.server_port}'
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            # Both the fixture page and the real worker use this one disposable origin.
            with patch('ui_remote_mobile_phase4.ORIGIN', origin), patch('ui_remote_mobile_startup.ORIGIN', origin):
                yield origin, {origin + path for path in names}
        finally:
            server.shutdown()
            thread.join()
    # Only the failed part is fetched twice. A retry must not restart the whole model.
    for path, count in attempts.items():
        assert count == (2 if path == retry else 1), (path, count)
    print(f'Model: {PART_COUNT} parts, one 503 retried successfully.')


def exercise(browser, origin, assets):
    context, page, errors = setup(browser, 'light', width=366, height=642)
    fetched, blocked = set(), []

    def serve(route):
        req = route.request
        if req.method != 'GET' or req.url not in assets or req.post_data_buffer:
            blocked.append((req.method, req.resource_type))
            return route.abort()
        fetched.add(req.url)
        route.continue_()

    try:
        stage(page)
        # Check both transports. Browser-worker requests can belong directly to the context.
        page.route('**/*', serve)
        context.route('**/*', serve)
        page.on('websocket', lambda _: blocked.append(('WS', 'network')))
        page.evaluate("""() => {
          window.SpeechRecognition = window.webkitSpeechRecognition = undefined;
          window.tracks = [];
          const getMedia = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
          navigator.mediaDevices.getUserMedia = async constraints => {
            const stream = await getMedia(constraints);
            tracks.push(...stream.getAudioTracks());
            return stream;
          };
          window.outbound = [];
          for (const socket of [ctl,media]) {
            const send = socket.send.bind(socket);
            socket.send = data => {
              outbound.push(typeof data === 'string' ? JSON.parse(data).type : 'binary');
              send(data);
            };
          }
        }""")
        touch = context.new_cdp_session(page)

        def microphone(state):
            touch.send('Browser.setPermission', {
                'origin': origin, 'permission': {'name': 'microphone'}, 'setting': state,
                'browserContextId': touch.send('Target.getTargetInfo')['targetInfo']['browserContextId'],
            })

        microphone('granted')
        bar, hold = page.locator('#talkBar'), page.locator('#talkHold')
        draft, review = page.locator('#systemText'), page.locator('#kbdSheet')

        def contact(kind, point=None):
            touch.send('Input.dispatchTouchEvent', {
                'type': 'touch' + kind, 'touchPoints': [point] if point else [],
            })

        def press():
            expect(hold).to_be_enabled()
            box = hold.bounding_box()
            point = {'x': box['x'] + box['width'] / 2, 'y': box['y'] + box['height'] / 2, 'id': 1}
            contact('Start', point)
            return point

        def listening():
            expect(bar).to_have_attribute('data-state', 'listening')
            assert page.evaluate("tracks.at(-1)?.readyState === 'live'")
            expect(review).to_be_hidden()

        def released():
            page.wait_for_function("tracks.every(t => t.readyState === 'ended')")
            assert not blocked, blocked
            assert page.evaluate("commands.every(c => !['text','key'].includes(c.type))")
            assert set(page.evaluate('outbound')) <= {'viewport', 'ping', 'framePing'}
            assert not errors, errors

        def close_draft():
            draft.fill('')
            page.locator('#keyboard').tap()
            expect(review).to_be_hidden()

        def recognize(duration, complete=False):
            started = monotonic()
            press()
            page.wait_for_timeout(duration)
            listening()
            expect(page.locator('#voiceSheet')).to_be_visible()
            if complete:
                # The warmed worker should report partial text before release.
                assert page.locator('#spoken').text_content().strip()
            contact('End')
            held = monotonic() - started
            assert held < duration / 1000 + 1, held
            expect(review).to_be_visible(timeout=20_000)
            text = re.sub(r'[\W_]+', '', draft.input_value())
            phrase = '你好请帮我检查一下这个文件'
            if complete:
                assert text == phrase
            else:
                assert len(text) >= 5 and phrase.startswith(text)
            assert fetched == assets
            expect(page.locator('#commitText')).to_be_enabled()
            released()
            print(f'Vosk: {len(text)} characters, {held:.2f}s hold, {monotonic() - started:.2f}s total')
            close_draft()

        recognize(3000)

        # A slide out of the button must abort, even when recognition is in progress.
        point = press()
        listening()
        page.wait_for_timeout(500)
        contact('Move', {**point, 'y': point['y'] - 68})
        expect(bar).to_have_attribute('data-state', 'cancel')
        contact('End')
        expect(bar).to_have_attribute('data-state', 'idle')
        expect(review).to_be_hidden()
        released()

        # Simulate an OS interruption while the browser owns the pointer.
        press()
        listening()
        contact('Cancel')
        expect(bar).to_have_attribute('data-state', 'idle')
        expect(review).to_be_hidden()
        released()

        # Input device loss must also release the stream and leave an empty draft.
        press()
        listening()
        page.evaluate("tracks.at(-1).dispatchEvent(new Event('ended'))")
        expect(bar).to_have_attribute('data-state', 'ended')
        contact('End')
        expect(page.locator('#notice')).to_have_text('麦克风不可用')
        expect(draft).to_have_value('')
        expect(page.locator('#commitText')).to_be_disabled()
        released()
        close_draft()

        # After cancellation the warm decoder must not mix in any previous samples.
        recognize(5000, complete=True)

        # A tap inside the shared composer enters hands-free mode. Cancel keeps
        # typed text, while finishing appends speech without submitting either.
        page.locator('#keyboard').tap()
        draft.fill('之前的文字')
        page.locator('#editorMic').tap()
        expect(bar).to_have_attribute('data-state', 'listening')
        expect(page.locator('#voiceInstruction')).to_have_text('轻点麦克风结束')
        page.locator('#voiceAbort').tap()
        released()
        expect(draft).to_have_value('之前的文字')
        page.locator('#editorMic').tap()
        expect(bar).to_have_attribute('data-state', 'listening')
        expect(page.locator('#spoken')).to_have_text(re.compile('.{4,}'), timeout=10_000)
        expect(page.locator('#voiceStatus')).to_be_hidden()
        page.locator('#voiceFinish').tap()
        expect(bar).to_have_attribute('data-state', 'idle')
        assert draft.input_value().startswith('之前的文字 你好')
        released()
        close_draft()

        # Denial is a browser permission change, not a mocked transcript or engine.
        microphone('denied')
        press()
        expect(bar).to_have_attribute('data-state', 'ended')
        contact('End')
        expect(page.locator('#notice')).to_have_text('浏览器未能访问麦克风，请检查网站和系统权限')
        expect(draft).to_have_value('')
        expect(page.locator('#commitText')).to_be_disabled()
        assert page.evaluate('tracks.length') == 7
        released()
        print('Slide cancellation, interruption, device loss and denial: OK. No input commands or audio uploads.')
    finally:
        context.close()


def main():
    root = Path(os.environ['NX_SPEECH_ROOT']).resolve()
    if root.name != MODEL:
        root /= MODEL
    wav = Path(os.environ['NX_TEST_WAV']).resolve(strict=True)
    for name in (WORKER, 'model.tar.gz'):
        if not (root / name).is_file():
            raise FileNotFoundError(name)
    with sync_playwright() as pw:
        # Chrome's fake UI would always grant access, even during the denial test.
        exe = os.getenv('NX_BROWSER')
        browser = pw.chromium.launch(channel=None if exe else 'chrome', executable_path=exe, args=[
            '--use-fake-device-for-media-stream',
            f'--use-file-for-fake-audio-capture={wav}%noloop', '--disable-background-networking',
            '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1', '--no-proxy-server',
        ])
        try:
            with local_assets(root) as (origin, assets):
                exercise(browser, origin, assets)
        finally:
            browser.close()


if __name__ == '__main__':
    main()
