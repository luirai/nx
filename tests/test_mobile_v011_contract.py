"""Static contracts for the nx phone remote release."""
import json
from pathlib import Path
import re
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
VERSION = json.loads((ROOT / 'version.json').read_bytes())['version']
PREVIEW = f'ChatGPTnx-v{VERSION}.html'
sys.path.insert(0, str(ROOT / 'tools' / 'build_assets'))
sys.path.insert(0, str(ROOT / 'tools'))


def read(path):
    return (ROOT / path).read_text(encoding='utf-8').replace('\r\n', '\n')


class MobileV011Contracts(unittest.TestCase):
    def test_release_identity_is_synchronized_everywhere(self):
        from version import APP_VERSION
        from desktop_version import DESKTOP_VERSION
        self.assertEqual(APP_VERSION, VERSION)
        self.assertEqual(DESKTOP_VERSION, VERSION)
        cargo = read('rust/crates/nx-desktop/Cargo.toml')
        self.assertIn(f'version = "{VERSION}"', cargo)
        workspace = read('rust/Cargo.toml')
        self.assertIn(f'version = "{VERSION}"', workspace)
        build = read('rust/crates/nx-desktop/build.rs')
        self.assertIn('Ok("1") => ("2.4.6".to_owned(), 1, 246)', build)
        self.assertIn('(env::var("CARGO_PKG_VERSION").unwrap(), 2, 10)', build)
        self.assertIn(f'<span id="mobileVersion">v{VERSION}</span>', read('src/ui/remote-mobile/index.html'))
        self.assertIn(f'return "{VERSION}"', read('src/ui/demo.js'))
        self.assertIn(f'## v{VERSION}', read('CHANGELOG.md'))
        self.assertEqual(list(ROOT.glob('ChatGPTnx-v*.html')), [ROOT / PREVIEW])
        self.assertIn(PREVIEW, read('preview.cmd'))
        contract = read('rust/crates/nx-desktop/tests/bridge_contract.rs')
        self.assertIn('(env!("CARGO_PKG_VERSION"), 2, 10)', contract)

    def test_mobile_asset_pins_match_manifest_and_node_relay(self):
        import sync_mobile_assets as sync
        from remote_assets import FILES, SOURCE_SHA256, source_digest
        files = sync.source_files()
        self.assertEqual(set(files), set(FILES))
        digest = source_digest(files)
        self.assertEqual(digest, SOURCE_SHA256)
        sync.verify_pins(digest.encode('ascii'))
        self.assertIn("source.digest('hex') === '" + digest + "'",
                      read('tools/nx-relay/server.mjs'))

    def test_offline_explorer_matches_current_version_and_digest(self):
        from build import ui_source_digest
        html = read(PREVIEW)
        self.assertIn('const sourceDigest="' + ui_source_digest() + '"', html)
        self.assertIn(VERSION, html)
        self.assertIn('请刷新后重新扫码', html)

    def test_scan_pairing_defaults_to_camera_and_keeps_one_minimal_sheet(self):
        html = read('src/ui/remote-mobile/index.html')
        sheet = html.split('id="pairSheet"', 1)[1].split('</section>', 1)[0]
        self.assertNotIn('id="pairCamera"', sheet)
        camera = html.split('id="pairCamera"', 1)[1].split('<div class="workspace">', 1)[0]
        self.assertIn('id="scanPreview"', camera)
        self.assertIn('id="startScan"', camera)
        self.assertIn('开启相机', camera)
        self.assertIn('id="pairLink"', sheet)
        self.assertIn('class="btn-brand" id="pairSubmit"', sheet)
        self.assertNotIn('扫描电脑端「远程连接」中的二维码', sheet)
        self.assertNotIn('btn-soft', sheet)
        self.assertNotRegex(sheet, r'配对码|pin-code|pair-code|6\s*位')
        surface = read('src/ui/remote-mobile/surface.js')
        self.assertIn("sheet.addEventListener('sheetopen'", surface)
        self.assertIn('state(\'scanning\')', surface)
        self.assertIn('state(\'fallback\')', surface)
        self.assertIn('!window.isSecureContext||!navigator.mediaDevices?.getUserMedia', surface)
        self.assertLess(surface.index('await navigator.mediaDevices.getUserMedia'), surface.index('const Native=window.BarcodeDetector'))
        self.assertIn('jsQR(frame.data,frame.width,frame.height)', surface)
        self.assertIn('NotAllowedError', surface)
        self.assertIn('id="scanMessage" role="status"', camera)
        css = read('src/ui/remote-mobile/mobile.css')
        self.assertIn('#scanFallback', css)
        self.assertIn('#pairCamera[data-state="scanning"] #scanFallback', css)
        self.assertIn('.scan-frame::after', css)

    def test_weather_collisions_restore_visible_dual_surface_feedback(self):
        surface = read('src/ui/remote-mobile/surface.js')
        for token in ("for (const path of geom.exteriors) ctx.clip(path, 'evenodd')", 'sweepRoundedRect(', 'worldSDF(',
                      'drawContinuousRim(', 'drawRimGlint(', 'FAR_SHARE = 0.60',
                      'eyes:{active:true,x,y,rx:10,ry:3.5}', 'radii:wide?[r,0,0,r]:[r,r,0,0]'):
            self.assertIn(token, surface)

    def test_all_lower_surfaces_share_one_arc_slot_and_search_capsule(self):
        css = read('src/ui/remote-mobile/mobile.css')
        html = read('src/ui/remote-mobile/index.html')
        for token in ('--arc-top: 16px', '--arc-size: 44px', '--arc-icon: 21px',
                      '--arc-stroke: 2', '--arc-inline: clamp(30px, 8.5%, 36px)'):
            self.assertIn(token, css)
        for selector in ('#bar #seamFiles', '#bar #seamKeys', '.window-find',
                         '> .icon-button[data-back]', '#bar #fullscreenEnter',
                         '#splitControl'):
            self.assertIn(selector, css)
        self.assertIn('id="fullscreenEnter"', html)
        self.assertIn('min-aspect-ratio: 23/20', css)
        island = html.split('id="island"', 1)[1]
        self.assertIn('id="searchCapsule"', island)
        self.assertIn('id="windowSearch"', island)
        self.assertEqual(html.count('id="windowSearch"'), 1)
        self.assertIn('#island.is-search #searchCapsule', css)
        self.assertLess(island.index('id="islandShape"'), island.index('id="searchCapsule"'))
        self.assertNotIn('#island.is-search #islandShape,', css)
        self.assertIn('island.classList.toggle(\'is-search\',open)', read('src/ui/remote-mobile/surface.js'))
        self.assertIn("island.addEventListener('searchchange',position)", read('src/ui/remote-mobile/surface.js'))

    def test_normal_shortcut_rail_slides_left_and_composer_slides_right(self):
        css = read('src/ui/remote-mobile/mobile.css')
        window = read('src/ui/remote-mobile/window.js')
        self.assertIn('#bar #quickBar {', css)
        self.assertIn("inset: calc(var(--arc-top) - 5px) calc(var(--arc-inline) + var(--arc-size) + 4px) auto var(--arc-inline);", css)
        self.assertIn('#bar[data-rail] #seamFiles', css)
        rail = '#screen:has(#bar[data-rail]) #island'
        self.assertIn(rail + ' {\n  opacity: 0 !important;\n  pointer-events: none !important;', css)
        self.assertIn(rail + ' * {pointer-events:none!important}', css)
        self.assertEqual(read('src/ui/remote-mobile/index.html').count('id="island"'), 1)
        self.assertIn("$('#bar').toggleAttribute('data-rail',barRail)", window)
        self.assertIn("clipPath:'inset(0 0 0 100%)',transform:'translateX(18px)'", window)
        self.assertIn("clipPath:'inset(0 100% 0 0)'", window)

    def test_landscape_composer_notice_peels_left_with_rim(self):
        css = read('src/ui/remote-mobile/mobile.css')
        surface = read('src/ui/remote-mobile/surface.js')
        self.assertIn('#island[data-peel-left] {', css)
        self.assertIn('translate: -50% 0;', css)
        self.assertIn('inset 0 0 0 1px color-mix(in srgb, var(--bar-label) 26%, transparent)', css)
        self.assertIn('const wide=landing?landscape.matches:isHorizontalSplit(work);', surface)
        self.assertIn("island.toggleAttribute('data-peel-left',writing&&wide);", surface)
        self.assertIn('const stage=box(stageNode),x=mid(stage);', surface)

    def test_landscape_hand_and_touch_split_and_fullscreen_controls_exist(self):
        css = read('src/ui/remote-mobile/mobile.css')
        surface = read('src/ui/remote-mobile/surface.js')
        viewport = read('src/ui/remote-mobile/viewport.js')
        hand = read('src/ui/remote-mobile/hand-rig.js')
        self.assertIn('(c.wide&&mode!==\'picker\')', hand)
        self.assertIn('landscape:!!wide', hand)
        self.assertIn('Math.hypot(transform.a,transform.b)', hand)
        self.assertNotIn("ctx.transform(0,-1,1,0", surface)
        self.assertIn("app:local(app),frame:local(frame)", surface)
        self.assertIn('#splitControl {\n    left: calc((var(--side-gap) + 44px) / -2);', css)
        self.assertIn("$('#fullscreenEnter').onclick", viewport)

    def test_zoomed_follow_deadzone_and_damping(self):
        viewport = read('src/ui/remote-mobile/viewport.js')
        self.assertIn('const safeX=box.width*.225,safeY=box.height*.225;', viewport)
        self.assertIn('const excessX=posX-Math.max(-safeX,Math.min(safeX,posX));', viewport)
        self.assertIn('const leadX=excessX&&Math.sign(vx)===Math.sign(excessX)', viewport)
        self.assertIn('function followStep(now)', viewport)
        self.assertIn('const k=1-Math.exp(-dt/52);', viewport)
        self.assertIn('function smoothFollow(goalX,goalY,now)', viewport)
        self.assertIn('stopFollow();', viewport)

    def test_mobile_hover_is_desktop_only_and_press_is_soft(self):
        css = read('src/ui/remote-mobile/mobile.css')
        source = css[css.index('/* ===== nx v0.1.1'):]
        stack = []
        index = 0
        while index < len(source):
            opening = source.find('{', index)
            closing = source.find('}', index)
            if opening < 0 and closing < 0:
                break
            if opening >= 0 and (closing < 0 or opening < closing):
                prelude = re.sub(r'/\*.*?\*/', '', source[index:opening], flags=re.S).strip()
                stack.append(prelude if prelude.startswith('@media') else None)
                if ':hover' in prelude:
                    self.assertTrue(any(v and '(hover: hover)' in v for v in stack), prelude)
                index = opening + 1
            else:
                if stack:
                    stack.pop()
                index = closing + 1
        self.assertIn('button:enabled:active { background: transparent; color: inherit; opacity: .58; }', css)
        self.assertNotIn('#sheetStack:has([data-dragging]) .overlay-sheet', css)

    def test_account_relay_names_and_tray_filter_are_projected_in_rust(self):
        mobile = read('rust/crates/nx-desktop/src/mobile_http.rs')
        self.assertIn('fn masked_email_name(email: &str) -> String', mobile)
        self.assertIn('fn display_name(account: &Json, allow_alias: bool) -> String', mobile)
        self.assertIn('snapshot_with(mobile, &desktop.snapshot(), now, write)', mobile)
        self.assertNotIn('format!("{} 号", index + 1)', mobile)
        self.assertNotIn('format!("{} 号"', mobile)
        self.assertIn('.take(12)', mobile)
        continuity = read('rust/crates/nx-desktop/src/remote_continuity.rs')
        self.assertIn('fn system_tray_noise(name: &str) -> bool', continuity)
        self.assertIn('fn interactive_tray_names(names: Vec<String>) -> Vec<String>', continuity)
        self.assertIn('interactive_tray_names(backend.tray_names())', continuity)
        surface = read('src/ui/remote-mobile/surface.js')
        self.assertIn("microTray(badge,app.items)", surface)
        self.assertNotIn("el('tray-heading'", surface)
        self.assertIn("rows.filter(w=>w.kind!=='tray'", surface)


if __name__ == '__main__':
    unittest.main()
