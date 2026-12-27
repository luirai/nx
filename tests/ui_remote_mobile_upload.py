"""Chrome file transfers against a loopback desktop with an optional relay."""
from hashlib import sha256
import os
from pathlib import Path
import re
import sys
import unittest
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import expect

import ui_remote_mobile_rescan as network
from ui_remote_mobile_hd import SOCKETS
from ui_remote_mobile_phase4 import CATALOG, ROOT, WINDOW_ART, grant, layout, stage


OUTPUT = Path(os.environ.get('NX_SCREENSHOTS', ROOT / '_wip/phase4-upload-screenshots'))
PAYLOAD = bytes(range(256)) * 300


def screenshot(page, name, theme):
    page.screenshot(path=OUTPUT / f'{name}-{theme}.png')


class Upload(network.Rescan):
    def start_page(self, theme, relay=False, web_locks=True):
        self.env['COMPUTERNAME'] = '工作电脑'
        if relay:
            origin, host, _, pin = self.relay()
            base = f'{origin}/h/{host}/{network.encode(bytes([31]) * 16)}/'
        else:
            pin = None
        initial = self.browser(pin)
        page = initial.context.browser.new_page(viewport={'width': 390, 'height': 844},
                                                device_scale_factor=2, is_mobile=True, has_touch=True)
        initial.close()
        page.add_init_script("localStorage.setItem('nx-mobile-appearance','system')")
        page.emulate_media(color_scheme=theme, reduced_motion='reduce')
        page.set_default_timeout(10000)
        if not web_locks:
            page.add_init_script("Object.defineProperty(navigator, 'locks', {value: undefined})")
        page.add_init_script(SOCKETS.replace("  const image = await", WINDOW_ART + "  const image = await"))
        if relay:
            # Only the frame and control carriers are simulated. Pairing,
            # encrypted HTTP, the relay process and desktop writes are real.
            def media_fixture(route):
                version = parse_qs(urlsplit(route.request.url).query)['v'][0]
                source = (network.ROOT / 'src/ui/remote-mobile/relay.js').read_text(encoding='utf-8')
                source = source.replace('__NXV__', version)
                source = source.replace('export function channel(path) {', 'function realChannel(path) {')
                source += "\nexport const channel = path => new WebSocket(location.origin + '/v2/' + path);"
                route.fulfill(content_type='text/javascript', body=source)
            page.route(re.compile(r'/assets/[^/]+/relay\.js\?'), media_fixture)
            event = self.host('browser_restart_host')
            ticket = event('ticket')
            event('ready')
            fragment = '#pair=' + ticket + '&k=' + network.encode(bytes([42]) * 32)
        else:
            event = self.host('browser_direct_host')
            base = event('origin') + '/'
            fragment = '#pair=' + event('ticket')
        page.goto(base + fragment)
        page.wait_for_function('() => !!window.ctl')
        page.evaluate('deliver', CATALOG)
        stage(page)
        self.refresh_frames(page, 1)
        page.locator('#keyboard').tap()
        self.uploads = []
        self.acknowledged = 0

        def watch(request):
            if urlsplit(request.url).path.endswith('/v2/files/upload'):
                self.uploads.append(request.method)

        page.on('request', watch)
        return page

    def refresh_frames(self, page, first_id):
        # A real desktop keeps painting during long transfers. Keep each feed
        # bound to its granted window and socket, even across async JPEG draws.
        page.evaluate("""id => {
          const socket = media, {windowId, media_epoch} = hello;
          const current = () => socket === media && socket.readyState === 1 &&
            hello.windowId === windowId && hello.media_epoch === media_epoch;
          let busy = false;
          const tick = setInterval(async () => {
            if (!current()) { clearInterval(tick); return; }
            if (busy) return;
            busy = true;
            try {
              const chunks = await records({id: ++id, mediaEpoch: media_epoch});
              for (const data of chunks) {
                if (!current()) break;
                await socket.onmessage({data});
              }
            } finally { busy = false; }
          }, 450);
        }""", first_id)

    def choose(self, page, name='协作记录.bin', data=PAYLOAD):
        # The native chooser must open in the paperclip's trusted tap.
        rows = page.locator('#attachments .attachment')
        before = rows.count()
        uploads = len(self.uploads)
        with page.expect_file_chooser() as dialog:
            page.locator('#files').tap()
        picker = dialog.value
        self.assertEqual(picker.element.get_attribute('id'), 'fileInput')
        self.assertTrue(picker.is_multiple())
        picker.set_files([{'name': name, 'mimeType': 'application/octet-stream', 'buffer': data}])
        expect(page.locator('.sheet-backdrop')).to_be_hidden()
        expect(rows).to_have_count(before + 1)
        expect(rows.last).to_contain_text(name)
        expect(page.locator('#commitText')).to_be_visible()
        expect(page.locator('#commitText')).to_be_enabled()
        expect(page.locator('#fileTotal')).to_be_hidden()
        self.assertEqual(len(self.uploads), uploads)
        self.no_pending_input(page)

    def no_pending_input(self, page):
        self.assertEqual(page.evaluate("commands.filter(m=>m.type==='text').length"), self.acknowledged)
        self.assertFalse(page.evaluate("commands.some(m=>m.type==='key')"))

    def confirm_input(self, page, names, text=''):
        # Simulate only the control-channel receipts. The upload, desktop
        # collision handling and choice of local paths come from the real host.
        for index in range(len(names) + bool(text)):
            sent = page.wait_for_function(
                "n=>commands.filter(m=>m.type==='text')[n]", arg=self.acknowledged).json_value()
            self.assertEqual((sent['windowId'], sent['leaseId']), ('editor', 'fixture'))
            if index < len(names):
                name = names[index]
                self.assertRegex(sent['value'], r'^"[^"]+" $')
                self.assertEqual(Path(sent['value'][1:-2]), self.root / '手机收件箱' / name)
                expect(page.locator('#attachments .attachment')).to_have_count(len(names) - index)
            else:
                self.assertEqual(sent['value'], text)
            self.acknowledged += 1
            self.no_pending_input(page)
            page.evaluate("m=>deliver({type:'ack',seq:m.seq,leaseId:m.leaseId})", sent)
        expect(page.locator('#attachments .attachment')).to_have_count(0)
        expect(page.locator('#systemText')).to_have_value('')
        self.no_pending_input(page)

    def check_cancelled(self, page, name):
        expect(page.locator('#fileStatus')).to_contain_text('已取消')
        expect(page.locator('#fileTotal')).to_be_hidden()
        expect(page.locator('#cancelFiles')).to_be_hidden()
        expect(page.locator('#attachments .attachment')).to_have_text([name])
        expect(page.locator('#commitText')).to_be_enabled()
        self.no_pending_input(page)
        inbox = self.root / '手机收件箱'
        self.assertFalse((inbox / name).exists())
        self.assertFalse(list(inbox.glob('.nx-upload-*.part')))

    def verify_bytes(self, name, data):
        path = self.root / '手机收件箱' / name
        self.assertEqual(sha256(path.read_bytes()).digest(), sha256(data).digest())
        self.assertFalse(list(path.parent.glob('.nx-upload-*.part')))

    def direct(self, theme):
        page = self.start_page(theme)
        self.choose(page)
        text = '请核对记录'
        page.locator('#systemText').fill(text)
        layout(page, theme)
        screenshot(page, '04-file-draft', theme)
        self.assertFalse(self.uploads)
        inbox = self.root / '手机收件箱'
        self.assertFalse((inbox / '协作记录.bin').exists())
        held = []
        hold = True
        starts = []

        def delay_next_chunk(route):
            data = route.request.post_data_json
            if data['action'] == 'start':
                starts.append(data)
            if hold and data['action'] == 'chunk' and data['offset'] > 0:
                held.append(route)
            else:
                route.continue_()

        page.route('**/v2/files/upload', delay_next_chunk)
        send = page.locator('#commitText')
        send.tap()
        progress = page.locator('progress#fileTotal')
        expect(progress).to_be_visible()
        page.wait_for_function('() => document.querySelector("#fileTotal").value > 0')
        self.assertLess(progress.evaluate('p => p.value'), len(PAYLOAD))
        expect(send).to_be_disabled()
        expect(send).to_have_attribute('aria-busy', 'true')
        target = send.bounding_box()
        for _ in range(2):
            page.touchscreen.tap(target['x'] + target['width'] / 2, target['y'] + target['height'] / 2)
        expect(page.locator('#cancelFiles')).to_be_visible()
        expect(page.locator('#systemText')).to_have_value(text)
        self.no_pending_input(page)
        layout(page, theme)
        screenshot(page, '04-file-progress', theme)
        hold = False
        for route in held:
            route.continue_()
        self.confirm_input(page, ['协作记录.bin'], text)
        self.assertEqual(len(starts), 1)
        expect(progress).to_be_hidden()
        expect(send).to_have_attribute('aria-busy', 'false')
        self.verify_bytes('协作记录.bin', PAYLOAD)

        # A later file can fail after the desktop has already renamed the
        # first. Removing the failed file and retrying must reuse that path.
        self.choose(page, data=b'different data')
        self.choose(page, 'NUL.txt', b'invalid')
        page.locator('#systemText').fill(text)
        send.tap()
        expect(page.locator('#fileStatus')).to_contain_text('不支持的字符')
        expect(send).to_be_enabled()
        expect(page.locator('#attachments .attachment')).to_have_count(2)
        expect(page.locator('#systemText')).to_have_value(text)
        self.no_pending_input(page)
        self.verify_bytes('协作记录 (1).bin', b'different data')
        page.locator('#attachments .attachment').last.locator('button').tap()
        self.choose(page, '补充.txt', b'more')
        send.tap()
        self.confirm_input(page, ['协作记录 (1).bin', '补充.txt'], text)
        self.verify_bytes('协作记录.bin', PAYLOAD)
        self.verify_bytes('补充.txt', b'more')
        self.assertFalse((inbox / '协作记录 (2).bin').exists())

        held.clear()
        hold = True
        self.choose(page, '取消.bin')
        send.tap()
        page.wait_for_function('() => document.querySelector("#fileTotal").value > 0')
        page.locator('#cancelFiles').tap()
        self.check_cancelled(page, '取消.bin')
        for route in held:
            route.abort()
        hold = False
        page.locator('#attachments .attachment button').tap()
        expect(send).to_be_disabled()

        uploads = len(self.uploads)
        with page.expect_file_chooser() as oversized:
            page.locator('#files').tap()
        oversized.value.element.evaluate("""input => {
            const transfer = new DataTransfer();
            transfer.items.add(new File([new Uint8Array(25 * 1024 * 1024 + 1)], '太大.bin'));
            input.files = transfer.files;
            input.dispatchEvent(new Event('change'));
        }""")
        expect(page.locator('#fileStatus')).to_contain_text('25 MiB')
        expect(page.locator('#attachments .attachment')).to_have_count(0)
        expect(send).to_be_disabled()
        self.assertEqual(len(self.uploads), uploads)

    def test_upload_recovers_lost_chunk_and_finish_responses(self):
        page = self.start_page('dark')
        name = '断线恢复.bin'
        inbox = self.root / '手机收件箱'
        inbox.mkdir(exist_ok=True)
        (inbox / name).write_bytes(b'original')
        self.choose(page, name)
        page.locator('#systemText').fill('只输入一次')
        calls = []
        dropped = []
        chunk = 24 * 1024

        def lose_ack(route):
            data = route.request.post_data_json
            calls.append((data['id'], data['action'], data.get('offset')))
            if data['action'] == 'finish' or data['action'] == 'chunk' and data['offset'] == chunk:
                # Commit to the real desktop first. Only the HTTP reply is lost.
                response = route.fetch()
                self.assertTrue(response.json()['ok'])
                dropped.append(data['action'])
                route.abort('failed')
            else:
                route.continue_()

        page.route('**/v2/files/upload', lose_ack)
        page.locator('#commitText').tap()
        self.confirm_input(page, ['断线恢复 (1).bin'], '只输入一次')
        self.assertEqual(dropped, ['chunk', 'finish'])
        self.assertEqual(len({request_id for request_id, _, _ in calls}), 1)
        self.assertEqual([(action, offset) for _, action, offset in calls], [
            ('start', None), ('chunk', 0), ('chunk', chunk), ('progress', None),
            ('chunk', 2 * chunk), ('chunk', 3 * chunk), ('finish', None), ('progress', None),
        ])
        self.verify_bytes(name, b'original')
        self.verify_bytes('断线恢复 (1).bin', PAYLOAD)
        self.assertFalse((inbox / '断线恢复 (2).bin').exists())

    def test_paused_upload_waits_for_explicit_submit_or_remove(self):
        page = self.start_page('light')
        calls = []
        held = []

        def pause_mid_file(route):
            data = route.request.post_data_json
            calls.append(data)
            if data['action'] == 'chunk' and data['offset'] == 24 * 1024:
                self.assertTrue(route.fetch().json()['ok'])
                held.append(route)
                page.evaluate("window.dispatchEvent(new Event('blur'))")
            else:
                route.continue_()

        page.route('**/v2/files/upload', pause_mid_file)
        for remove in (False, True):
            calls.clear()
            name = '移除.bin' if remove else '继续.bin'
            self.choose(page, name)
            page.locator('#systemText').fill('草稿')
            page.locator('#commitText').tap()
            expect(page.locator('#fileStatus')).to_contain_text('已暂停')
            held.pop().abort()
            page.evaluate("""async () => {
              window.dispatchEvent(new Event('focus'));
              await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
            }""")
            # A genuine focus loss can also dismiss the system keyboard.
            if page.locator('#kbdSheet').evaluate('sheet => sheet.inert'):
                page.locator('#keyboard').tap()
            expect(page.locator('#commitText')).to_be_enabled()
            expect(page.locator('#systemText')).to_have_value('草稿')
            expect(page.locator('#attachments .attachment')).to_have_text([name])
            self.no_pending_input(page)
            self.assertEqual([c['action'] for c in calls], ['start', 'chunk', 'chunk'])
            if remove:
                with page.expect_response('**/v2/files/upload'):
                    page.locator('#attachments .attachment button').tap()
                self.assertEqual(calls[-1]['action'], 'cancel')
                inbox = self.root / '手机收件箱'
                self.assertFalse((inbox / name).exists())
                self.assertFalse(list(inbox.glob('.nx-upload-*.part')))
                self.no_pending_input(page)
            else:
                page.locator('#commitText').tap()
                self.confirm_input(page, [name], '草稿')
                self.assertEqual(calls[3]['action'], 'progress')
                self.assertEqual(calls[4]['offset'], 48 * 1024)
                self.verify_bytes(name, PAYLOAD)
            self.assertEqual(len({call['id'] for call in calls}), 1)

    def test_invalid_reference_keeps_draft(self):
        page = self.start_page('light')
        self.choose(page, '路径校验.bin', b'check reference')
        page.locator('#systemText').fill('留在手机上')

        def wrong_reference(route):
            if route.request.post_data_json['action'] != 'finish':
                route.continue_()
                return
            response = route.fetch()
            result = response.json()
            result['reference'] = str(self.root / '手机收件箱' / '另一个文件.bin')
            route.fulfill(response=response, json=result)

        page.route('**/v2/files/upload', wrong_reference)
        page.locator('#commitText').tap()
        expect(page.locator('#fileStatus')).to_contain_text('附件路径')
        expect(page.locator('#commitText')).to_be_enabled()
        expect(page.locator('#attachments .attachment')).to_have_text(['路径校验.bin'])
        expect(page.locator('#systemText')).to_have_value('留在手机上')
        self.no_pending_input(page)
        self.verify_bytes('路径校验.bin', b'check reference')

    def test_attachment_stays_with_its_window(self):
        page = self.start_page('light')
        self.choose(page)
        page.locator('#systemText').fill('仅属于项目笔记')

        def switch(app, target, sequence):
            page.locator('#trackpad').tap()
            page.locator('#pick').tap()
            page.locator(f'.app-slide[aria-label^="{app}"]').tap()
            page.locator(f'.win-row[data-target="{target}"]').tap()
            # The fixture does not fire the two WebSocket close events itself.
            page.evaluate("""() => {
              const previous = media;
              deliver({type:'released',left:true});
              previous.onclose?.();
            }""")
            page.wait_for_function('id=>hello.windowId===id', arg=target)
            page.evaluate('async id => feed(await records({id}))', sequence)
            msg = page.wait_for_function(
                "n=>commands.filter(m=>m.type==='acquire')[n-1]", arg=sequence).json_value()
            self.assertEqual(msg['windowId'], target)
            grant(page, msg)
            self.refresh_frames(page, sequence)
            page.locator('#keyboard').tap()

        switch('浏览器', 'browser', 2)
        expect(page.locator('#attachments .attachment')).to_have_count(0)
        expect(page.locator('#systemText')).to_have_value('')
        switch('项目笔记', 'editor', 3)
        expect(page.locator('#attachments .attachment')).to_have_text(['协作记录.bin'])
        expect(page.locator('#systemText')).to_have_value('仅属于项目笔记')
        self.assertFalse(self.uploads)
        page.locator('#commitText').tap()
        self.confirm_input(page, ['协作记录.bin'], '仅属于项目笔记')
        self.verify_bytes('协作记录.bin', PAYLOAD)

    def test_upload_direct_light(self):
        self.direct('light')

    def test_upload_direct_dark(self):
        self.direct('dark')

    def test_upload_through_relay(self):
        page = self.start_page('light', relay=True)
        self.choose(page, '中继校验.bin')
        page.locator('#systemText').fill('请核查')
        self.assertFalse(self.uploads)
        page.locator('#commitText').tap()
        expect(page.locator('#fileTotal')).to_be_visible()
        self.confirm_input(page, ['中继校验.bin'], '请核查')
        self.verify_bytes('中继校验.bin', PAYLOAD)

    def test_lost_encrypted_responses(self):
        page = self.start_page('dark', relay=True)
        name = 'relay-resume.bin'
        self.choose(page, name)
        # Encrypted HTTPS to the isolated relay. The two dropped responses
        # follow the second accepted chunk and the actual final rename.
        pieces = (len(PAYLOAD) + 24575) // 24576
        page.evaluate("""pieces=>{
          const original=window.fetch;
          window.uploadReplies=[];
          window.fetch=async(...args)=>{
            const response=await original(...args);
            if(response.url.endsWith('/v2/files/upload')){
              const n=uploadReplies.push(response.status);
              if(n===3||n===pieces+3){
                await response.arrayBuffer();
                throw new TypeError('lost response');
              }
            }
            return response;
          };
        }""", pieces)
        page.locator('#commitText').tap()
        self.confirm_input(page, [name])
        self.assertEqual(page.evaluate("uploadReplies"), [200] * (pieces + 4))
        self.verify_bytes(name, PAYLOAD)
        self.assertEqual(len(list((self.root / '手机收件箱').glob('relay-resume*'))), 1)

    def concurrent_relay_upload(self, web_locks):
        page = self.start_page('light', relay=True, web_locks=web_locks)
        name = '中继并发.bin'
        self.choose(page, name)
        held = []
        responses = []

        def hold_challenge(route):
            if not held:
                held.append(route)
            else:
                route.continue_()

        def record(response):
            path = urlsplit(response.url).path.split('/v2/')[-1]
            if path in ('files/upload', 'resume/toggle', 'status'):
                responses.append((path, response.status))

        page.route('**/v2/session', hold_challenge)
        page.on('response', record)
        with page.expect_request('**/v2/session'):
            page.locator('#commitText').tap()
        # Opening another sheet closes the draft and intentionally pauses
        # its transfer. Exercise the same two handlers without navigating away,
        # keeping status and toggle requests on the real encrypted relay.
        page.locator('#accountSheet').evaluate("sheet=>sheet.dispatchEvent(new Event('sheetopen'))")
        toggle = page.locator('#panel #settingsResume')
        expect(toggle).to_have_attribute('role', 'switch')
        expect(page.locator('#panel .relay-options')).to_contain_text('自动接力')
        expect(toggle).to_have_attribute('aria-checked', 'false')
        toggle.evaluate('button=>button.click()')
        expect(toggle).to_be_disabled()

        with page.expect_response('**/v2/resume/toggle') as resumed:
            held[0].continue_()
        self.assertEqual(resumed.value.status, 200)
        expect(toggle).to_have_attribute('aria-checked', 'true')
        self.confirm_input(page, [name])
        self.assertEqual({code for path, code in responses if path == 'files/upload'}, {200})
        self.assertLess(responses.index(('status', 200)), responses.index(('files/upload', 200)))
        self.verify_bytes(name, PAYLOAD)

    def test_relay_upload_serializes_with_resume_toggle(self):
        self.concurrent_relay_upload(web_locks=True)

    def test_relay_upload_serializes_without_web_locks(self):
        self.concurrent_relay_upload(web_locks=False)

    def test_relay_upload_abort_releases_challenge(self):
        page = self.start_page('light', relay=True)
        name = '中继取消.bin'
        self.choose(page, name)
        challenges = 0
        held = []

        def hold_after_first_chunk(route):
            nonlocal challenges
            challenges += 1
            if challenges == 3:
                held.append(route)
                page.evaluate('window.testChallengeHeld = true')
            else:
                route.continue_()

        page.route('**/v2/session', hold_after_first_chunk)
        page.locator('#commitText').tap()
        page.wait_for_function('() => window.testChallengeHeld === true')
        inbox = self.root / '手机收件箱'
        partial, = inbox.glob('.nx-upload-*.part')
        self.assertGreater(partial.stat().st_size, 0)
        page.locator('#cancelFiles').tap()
        self.check_cancelled(page, name)
        held[0].abort()

        page.locator('#attachments .attachment button').tap()
        self.choose(page, '中继重试.bin', b'retry after cancellation')
        page.locator('#commitText').tap()
        self.confirm_input(page, ['中继重试.bin'])
        self.verify_bytes('中继重试.bin', b'retry after cancellation')


if __name__ == '__main__':
    OUTPUT.mkdir(parents=True, exist_ok=True)
    unittest.main(argv=sys.argv if len(sys.argv) > 1 else [
        __file__, '-v', 'Upload.test_upload_direct_light', 'Upload.test_attachment_stays_with_its_window',
        'Upload.test_upload_direct_dark', 'Upload.test_invalid_reference_keeps_draft',
        'Upload.test_upload_recovers_lost_chunk_and_finish_responses',
        'Upload.test_paused_upload_waits_for_explicit_submit_or_remove',
        'Upload.test_upload_through_relay',
        'Upload.test_lost_encrypted_responses',
        'Upload.test_relay_upload_serializes_with_resume_toggle',
        'Upload.test_relay_upload_serializes_without_web_locks',
        'Upload.test_relay_upload_abort_releases_challenge',
    ])
