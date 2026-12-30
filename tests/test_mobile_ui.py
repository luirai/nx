"""Phone remote layout contracts, reviewed asset pin and offline page sync."""
from pathlib import Path
import re
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'tools' / 'build_assets'))
sys.path.insert(0, str(ROOT / 'tools'))


class MobileAssetTests(unittest.TestCase):
    def test_release_versions_pins_and_offline_preview(self):
        import sync_mobile_assets as sync
        sync.verify_pins(sync.source_digest(sync.source_files()).encode('ascii'))
        sync.verify_release()

    def test_build_rejects_stale_delivery_or_relay(self):
        from build import check_mobile_assets
        from remote_assets import SOURCE_SHA256
        root = Path(__file__).resolve().parents[1]
        import sync_mobile_assets as sync
        mobile = Path(self.enterContext(tempfile.TemporaryDirectory())) / 'remote-mobile'
        sync.sync_public(mobile)
        relay = root/'tools/nx-relay/server.mjs'
        check_mobile_assets(mobile,relay)
        stale = mobile.parent/'server.mjs'
        stale.write_bytes(relay.read_bytes().replace(SOURCE_SHA256.encode(),b'0'*64))
        with self.assertRaises(RuntimeError):
            check_mobile_assets(mobile,stale)
        (mobile/'viewport.js').write_bytes(b'older content')
        with self.assertRaises(RuntimeError):
            check_mobile_assets(mobile,relay)

    def pin_fixture(self):
        import sync_mobile_assets as sync

        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        pins = tuple((root / path.name, prefix, suffix) for path, prefix, suffix in sync.PINS)
        paths = [path for path, _, _ in pins]
        original = (
            b"SOURCE_SHA256 = '" + b'a' * 64 + b"'",
            b"source.digest('hex') === '" + b'a' * 64 + b"'",
        )
        for path, content in zip(paths, original):
            path.write_bytes(content)
        self.enterContext(patch.multiple(sync, ROOT=root, PINS=pins))
        return sync, root, paths, original

    def test_sync_rejects_malformed_node_pin_before_writing(self):
        sync, _, paths, original = self.pin_fixture()
        paths[-1].write_bytes(b'invalid')
        original = original[:-1] + (b'invalid',)
        with self.assertRaisesRegex(RuntimeError, 'server[.]mjs'):
            sync.write_pins(b'b' * 64)
        self.assertEqual(tuple(path.read_bytes() for path in paths), original)

    def test_sync_recovers_from_partial_staged_write(self):
        sync, root, paths, original = self.pin_fixture()
        write_bytes = Path.write_bytes

        def partial_write(path, data):
            if path.name.startswith('.remote_assets.py.'):
                write_bytes(path, data[:10])
                raise OSError('injected partial write')
            return write_bytes(path, data)

        with patch.object(Path, 'write_bytes', partial_write):
            with self.assertRaisesRegex(OSError, 'injected partial write'):
                sync.write_pins(b'b' * 64)
        self.assertEqual(tuple(path.read_bytes() for path in paths), original)
        self.assertCountEqual(root.iterdir(), paths)
        self.assertEqual(sync.write_pins(b'b' * 64), [path.name for path in paths])
        sync.verify_pins(b'b' * 64)
        self.assertCountEqual(root.iterdir(), paths)

    def test_sync_rolls_back_when_final_replace_fails(self):
        sync, root, paths, original = self.pin_fixture()
        replace = sync.os.replace

        def fail_final_replace(source, destination):
            if destination == paths[-1]:
                raise OSError('injected replace failure')
            return replace(source, destination)

        with patch.object(sync.os, 'replace', fail_final_replace):
            with self.assertRaisesRegex(OSError, 'injected replace failure'):
                sync.write_pins(b'b' * 64)
        self.assertEqual(tuple(path.read_bytes() for path in paths), original)
        self.assertCountEqual(root.iterdir(), paths)
        sync.write_pins(b'b' * 64)
        sync.verify_pins(b'b' * 64)

    def test_source_pin_matches_desktop_relay_and_offline_explorer(self):
        from remote_assets import FILES, SOURCE_SHA256, source_digest
        from build import ui_source_digest
        from desktop_version import DESKTOP_VERSION
        ui = ROOT / 'src/ui'
        files = {name: (ui / ('' if name == 'tokens.css' else 'remote-mobile') / name).read_bytes()
                 for name in FILES}
        files = {name: data if name.endswith('.png') else data.replace(b'\r\n', b'\n')
                 for name, data in files.items()}
        self.assertEqual(source_digest(files), SOURCE_SHA256)
        self.assertEqual(source_digest({name: data if name.endswith('.png') else data.replace(b'\n', b'\r\n')
                                        for name, data in files.items()}), SOURCE_SHA256)
        relay = (ROOT / 'tools/nx-relay/server.mjs').read_text(encoding='utf-8')
        self.assertIn("source.digest('hex') === '" + SOURCE_SHA256 + "'", relay)
        offline = (ROOT / f'ChatGPTnx-v{DESKTOP_VERSION}.html').read_text(encoding='utf-8')
        self.assertTrue(
            'const sourceDigest="' + ui_source_digest() + '"' in offline,
            'Regenerate the offline explorer with python -B -X utf8 tools/build_explorer.py',
        )

    def test_mobile_page_keeps_remote_workspace_contract(self):
        html = (ROOT / 'src/ui/remote-mobile/index.html').read_text(encoding='utf-8')
        self.assertNotRegex(html, r'(?i)<select\b')
        for control in ('refresh', 'control', 'home', 'work', 'stage', 'pad', 'pointer', 'hint',
                        'trackpad', 'kbdSheet', 'overlaySheet', 'filmstripTray', 'accountSheet',
                        'windowHome', 'activeIcon', 'deviceIntro', 'openEditor', 'draftPreview', 'inputBar', 'link', 'bar', 'pick', 'scan', 'split',
                        'shortcuts', 'keyboard', 'floatKeys', 'seamFiles', 'seamKeys', 'choices', 'dynamicPill', 'panel',
                        'windowSearch', 'addShortcut', 'fileInput', 'arrowKeys', 'attachments', 'systemText', 'commitText',
                        'fnKey', 'quickBar'):
            self.assertEqual(html.count(f'id="{control}"'), 1, control)
        self.assertIn('id="characterHands"', html)
        self.assertNotIn('switch-wrist', html)
        self.assertIn("from './hand-rig.js?v=__NXV__'", (Path(__file__).resolve().parents[1] / 'src/ui/remote-mobile/surface.js').read_text('utf-8'))
        for token in ('__NXV__', '__SRI_tokens.css__', '__SRI_mobile.css__', '__SRI_app.js__'):
            self.assertIn(token, html)
        order = ['home', 'pick', 'work', 'stage', 'bar', 'trackpad', 'edgeWheel', 'inputBar', 'keyboard', 'quickBar', 'filmstripTray']
        positions = [html.index(f'id="{name}"') for name in order]
        self.assertEqual(positions, sorted(positions))
        for removed in ('fileSheet', 'chooseFiles', 'sendFiles', 'qualityPreset', 'qualitySheet', 'touchMode', 'assistPad', 'anchorDrag', 'anchorScroll'):
            self.assertNotIn(f'id="{removed}"', html)
        self.assertNotRegex(html, r'按住说话|talkHold|voiceSheet|editorMic|voiceTranscript')
        for file in (ROOT / 'src/ui/remote-mobile').glob('*.js'):
            self.assertNotRegex(file.read_text(encoding='utf-8'), r'audio\s*:\s*true|SpeechRecognition|MediaRecorder|/assets/speech/', file.name)
        self.assertEqual(html.count('<textarea'), 1)
        for removed in ('talkReview', 'talkDraft', 'talkSend', 'talkDiscard'):
            self.assertNotIn(f'id="{removed}"', html)
        canvases = re.findall(r'<canvas\b[^>]*>', html)
        self.assertEqual(len(canvases), 6)
        self.assertCountEqual(re.findall(r'\bid="([^"]+)"', ''.join(canvases)),
                              ['videoCanvas', 'zoomWave', 'edgeWheelLeft', 'edgeWheel', 'seamScenery', 'characterHands'])
        self.assertIn('<div id="videoStage"><canvas id="videoCanvas" hidden>', html)
        self.assertIn('<canvas id="edgeWheelLeft" class="edge-wheel" data-side="left" aria-hidden="true">', html)
        self.assertIn('<canvas class="edge-wheel" id="edgeWheel" data-side="right" aria-hidden="true">', html)
        self.assertIn('<canvas id="seamScenery" aria-hidden="true" hidden>', html)
        self.assertNotIn('id="aim"', html)
        self.assertNotIn('id="focusZoom"', html)
        self.assertNotIn('voiceWave', html)
        self.assertNotIn('id="nxCloud" aria-hidden="true"', html)
        settings = html.split('id="overlaySheet"', 1)[1].split('id="connectionSheet"', 1)[0]
        self.assertNotIn('data-open="filmstripTray"', settings)
        for removed in ('live-actions', 'zoomPill', '刷新画面', 'reconnectStage', 'actionsSheet'):
            self.assertNotIn(removed, settings)
        self.assertEqual(settings.count('role="switch"'), 1)
        self.assertIn('id="systemNotify"', settings)
        self.assertNotIn('privacyMode', html)
        self.assertNotIn('privacyCurtain', html)
        self.assertIn('id="reconnectStage"', html.split('id="connectionSheet"', 1)[1].split('id="aboutSheet"', 1)[0])
        for action in ('accountSheet', 'connectionSheet', 'shortcutSheet', 'aboutSheet'):
            self.assertIn(f'data-open="{action}"', settings)
        self.assertEqual(html.count('<video'), 2)
        for removed in ('retryFocus', 'viewBar', 'releaseControl', 'motionToggle', '仅观看', '激活并接管'):
            self.assertNotIn(removed, html)
        for removed in ('draftInput', 'btn-draft-fill', 'btn-draft-send', 'wheelStrip',
                        'pillDrag', 'pillScroll', 'hubShell', 'consoleShell', 'dock-btn', 'stageTarget'):
            self.assertNotIn(removed, html)

    def test_keyboard_uses_only_the_system_input_method(self):
        source = ROOT / 'src/ui/remote-mobile'
        html = (source / 'index.html').read_text(encoding='utf-8')
        self.assertRegex(html, r'<(?:input|textarea)\b[^>]*\bid="systemText"')
        self.assertRegex(html, r'<button\b[^>]*\bid="commitText"')
        for removed in ('voice', 'fallbackKeys', 'systemKeys', 'keyRows', 'suggestions', 'candidateBar'):
            self.assertNotIn(f'id="{removed}"', html)
        keyboard = (source / 'keyboard.js').read_text(encoding='utf-8')
        for removed in ('nx-keyboard', 'build_pinyin', 'const readings', '拼音'):
            self.assertNotIn(removed, keyboard)

    def test_mobile_reuses_the_exact_desktop_brand(self):
        html = (ROOT / 'src/ui/remote-mobile/index.html').read_text(encoding='utf-8')
        official = (ROOT / 'src/assets/nx-mark.svg').read_text(encoding='utf-8').strip()
        mobile = re.search(r'<svg id="nx-brand".*?</svg>', html, re.S).group()
        self.assertEqual(mobile.replace(' id="nx-brand"', ''), official)
        self.assertNotIn('id="nxCloud"', html)

    def test_connected_ui_has_no_manual_control_resume(self):
        source = ROOT / 'src/ui/remote-mobile'
        for name in ('index.html', 'window.js', 'control.js', 'mobile.css'):
            contents = (source / name).read_text(encoding='utf-8')
            for removed in ('恢复控制', '恢复操控', 'id="authority"', '#authority'):
                self.assertNotIn(removed, contents)

    def test_mobile_styles_cover_themes_safe_areas_feedback_and_fullscreen(self):
        css = (ROOT / 'src/ui/remote-mobile/mobile.css').read_text(encoding='utf-8')
        for token in ('env(safe-area-inset-top)', 'env(safe-area-inset-right)',
                      'env(safe-area-inset-bottom)', 'env(safe-area-inset-left)'):
            self.assertIn(token, css)
        for token in ('button:enabled:active', 'prefers-reduced-motion',
                      '#screen:is(:fullscreen,.immersive)', '--tap: 44px',
                      '--radius-sheet: 28px', '#windowHome', '.edge-wheel', '.sheet-dismiss:not(:focus-visible)',
                      '--bg-canvas', '--surface-card', '--border-subtle',
                      '#trackpad.drag-on', '#openEditor', '--split-horizontal', 'data-appearance="dark"'):
            self.assertIn(token, css)
        self.assertNotIn('url(data:', css)  # CSP default-src 'self'


if __name__ == '__main__':
    unittest.main()
