"""DPR 2 Chrome checks and reference captures for nx v0.1.1 phone remote."""
from io import BytesIO
import json
import math
import os
from pathlib import Path
import re
import sys
import time

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / 'tests'), str(ROOT / 'tools'), str(ROOT / 'src')]

from PIL import Image
from playwright.sync_api import expect, sync_playwright

from browser_session import browser_session
from character_probe import hold_next_switch, seek
from ui_remote_item208 import workspace
from ui_remote_mobile_phase4 import (
    CATALOG, CURRENT, NEXT, WINDOW_ART, grant, select_editor, setup, stage,
)

OUTPUT = Path(os.getenv('NX_SCREENSHOTS', ROOT / '_wip/mobile-v011-screenshots'))
CHROME = os.getenv('NX_BROWSER') or r'C:\Program Files\Google\Chrome\Application\chrome.exe'


def compose(paths, target, vertical=False, gap=18):
    images = [Image.open(path).convert('RGB') for path in paths]
    if vertical:
        width = max(image.width for image in images)
        height = sum(image.height for image in images) + gap * (len(images) - 1)
        canvas = Image.new('RGB', (width, height), (10, 10, 10))
        y = 0
        for image in images:
            canvas.paste(image, ((width - image.width) // 2, y))
            y += image.height + gap
    else:
        width = sum(image.width for image in images) + gap * (len(images) - 1)
        height = max(image.height for image in images)
        canvas = Image.new('RGB', (width, height), (10, 10, 10))
        x = 0
        for image in images:
            canvas.paste(image, (x, (height - image.height) // 2))
            x += image.width + gap
    canvas.save(target)


def shot(page, name):
    OUTPUT.mkdir(parents=True, exist_ok=True)
    path = OUTPUT / name
    page.screenshot(path=str(path))
    assert Image.open(path).size == (page.viewport_size['width'] * 2,
                                     page.viewport_size['height'] * 2)
    return path


def refresh_input(page):
    page.evaluate('''async () => {
      window.__testFrameId = (window.__testFrameId || 40) + 1;
      await feed(await records({id: window.__testFrameId, overlay: true}));
    }''')
    page.wait_for_timeout(160)


def close_sheets(page):
    for _ in range(4):
        if page.locator('.overlay-sheet.is-shown').count() == 0:
            page.wait_for_timeout(160)
            return
        page.keyboard.press('Escape')
        page.wait_for_timeout(360)


def scan_flow(browser):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        page.wait_for_timeout(450)
        page.evaluate('''() => {
          navigator.mediaDevices.getUserMedia = async () => { throw Error('denied') };
        }''')
        page.locator('#homePair').tap()
        page.wait_for_timeout(450)
        fallback = page.evaluate('''() => {
          const r = s => document.querySelector(s).getBoundingClientRect();
          return {state: pairCamera.dataset.state, camera: r('#pairCamera').toJSON(),
            video: r('#scanPreview').toJSON(), form: r('#scanForm').toJSON(),
            start: r('#startScan').toJSON(), label: startScan.textContent.trim(),
            paragraphs: pairSheet.querySelectorAll('p:not(.sr-only)').length,
            radius: getComputedStyle(startScan).borderRadius,
            button: pairSubmit.className, buttonBg: getComputedStyle(pairSubmit).backgroundColor};
        }''')
        assert fallback['state'] == 'fallback', fallback
        assert fallback['label'] == '开启相机', fallback
        assert fallback['paragraphs'] == 0, fallback
        assert fallback['button'] == 'btn-brand', fallback
        assert fallback['camera']['height'] > 300, fallback
        paper = page.locator('#windowHome').bounding_box()
        assert fallback['camera']['bottom'] >= paper['y'] + 60, fallback
        assert fallback['form']['top'] > paper['y'], fallback
        assert page.evaluate('''() => {
          const y=windowHome.getBoundingClientRect().top+8;
          return windowHome.contains(document.elementFromPoint(innerWidth/2,y)) &&
            pairCamera.contains(document.elementFromPoint(4,y));
        }''')
        expect(page.locator('#startScan')).to_be_visible()
        expect(page.locator('#scanPreview')).to_have_css('opacity', '0')
        shot_fallback = shot(page, '_scan-fallback.png')

        close_sheets(page)
        page.evaluate('''() => {
          window.BarcodeDetector = class { async detect() { return [] } };
          navigator.mediaDevices.getUserMedia = async () => {
            const canvas = document.createElement('canvas');
            canvas.width = 360; canvas.height = 480;
            const ink = canvas.getContext('2d');
            ink.fillStyle = '#14161b'; ink.fillRect(0, 0, 360, 480);
            ink.fillStyle = '#252932'; ink.fillRect(64, 104, 232, 232);
            ink.fillStyle = '#eef2f8';
            for (let y = 0; y < 8; y++) for (let x = 0; x < 8; x++)
              if ((x * y + x + y) % 3 === 0) ink.fillRect(80 + x * 24, 120 + y * 24, 18, 18);
            window.scanTrack = canvas.captureStream(12).getVideoTracks()[0];
            return canvas.captureStream(12);
          };
        }''')
        page.locator('#homePair').tap()
        page.wait_for_function("() => pairCamera.dataset.state === 'scanning'")
        page.wait_for_timeout(500)
        live = page.evaluate('''() => {
          const r = s => document.querySelector(s).getBoundingClientRect();
          return {state: pairCamera.dataset.state, videoReady: scanPreview.readyState,
            video: r('#scanPreview').toJSON(), camera: r('#pairCamera').toJSON(),
            fallback: getComputedStyle(scanFallback).visibility,
            corners: scanPreview ? pairCamera.querySelectorAll('.scan-frame i').length : 0};
        }''')
        assert live['state'] == 'scanning' and live['videoReady'] >= 2, live
        assert live['fallback'] == 'hidden', live
        assert live['corners'] == 4 and live['video']['height'] > 300, live
        shot_live = shot(page, '_scan-live.png')
        compose([shot_live, shot_fallback], OUTPUT / '01-scan-camera-sheet.png')
        assert not errors, errors
    finally:
        context.close()


def appearance_and_account(browser):
    context, page, errors = setup(browser, 'light', reduced_motion='no-preference')
    try:
        page.wait_for_timeout(450)
        page.locator('#homeSettings').tap()
        page.wait_for_timeout(360)
        page.locator('#overlaySheet [data-open="appearanceSheet"]').tap()
        page.wait_for_timeout(420)
        expect(page.locator('#ambience [data-value=stars]')).to_have_attribute('aria-checked','true')
        page.locator('#ambience [data-value=nebula]').tap()
        page.wait_for_timeout(380)
        expect(page.locator('#ambienceName')).to_have_text('星云')
        assert page.evaluate('''() => {
          const c=seamScenery, rgba=c.getContext('2d').getImageData(0,0,c.width,c.height/3).data;
          let haze=0;
          for(let i=0;i<rgba.length;i+=4)if(rgba[i+2]>rgba[i]&&rgba[i+3]>5)haze++;
          return haze>2000;
        }''')
        shot(page, '02-appearance-redesign.png')
        layout = page.evaluate('''() => {
          const box = n => n.getBoundingClientRect();
          const theme = [...document.querySelectorAll('#theme [role=radio]')];
          const modes = [...document.querySelectorAll('#ambience [role=radio]')];
          const art = modes.map(m => box(m));
          const centered = theme.every(t => {
            const r=box(t), label=box(t.querySelector('span'));
            return Math.abs(r.left+r.right-label.left-label.right)<1 &&
              Math.abs(r.top+r.bottom-label.top-label.bottom)<1;
          });
          const body = document.querySelector('#appearanceSheet .sh-body');
          return {
            theme: theme.map(t => box(t).toJSON()),
            modes: modes.map(m => ({box: box(m).toJSON(), value: m.dataset.value,
              checked: m.getAttribute('aria-checked'), bg: getComputedStyle(m).backgroundImage})),
            art, centered, scroll: [body.clientHeight, body.scrollHeight],
            sheet: box(appearanceSheet).toJSON(),
            back: box(appearanceSheet.querySelector('[data-back]')).toJSON(),
          };
        }''')
        assert layout['centered'], layout
        theme = layout['theme']
        assert len(theme) == 3 and len({round(t['y']) for t in theme}) == 1, layout
        assert len({round(t['width']) for t in theme}) == 1, theme
        assert theme[0]['height'] <= 46, theme
        art = layout['art']
        assert len(art) == 12
        assert [m['value'] for m in layout['modes']] == [
            'clean', 'stars', 'snow', 'rain', 'fireflies', 'aurora', 'petals', 'nebula',
            'biolum', 'fluff', 'clouds', 'ripples']
        assert all(abs(a['x'] - b['x']) < .5 for a,b in zip(art[:4],art[4:]))
        assert len({round(b['y']) for b in art[:4]}) == 1, art
        for start in (4, 8):
            row = art[start:start+4]
            assert len({round(b['y']) for b in row}) == 1 and row[0]['y'] > art[start-4]['y'], art
        assert all(b['width'] > 60 and b['height'] >= 44 for b in art), art
        assert all(m['bg'] == 'none' for m in layout['modes']), layout['modes']
        assert layout['scroll'][1] <= layout['scroll'][0] + 1, layout['scroll']
        assert layout['back']['height'] == 44 and layout['back']['width'] == 44, layout
        assert layout['modes'][7]['checked'] == 'true'
        page.locator('#theme [data-value="dark"]').tap()
        expect(page.locator('html')).to_have_attribute('data-appearance', 'dark')
        page.locator('#theme [data-value="system"]').tap()
        expect(page.locator('html')).to_have_attribute('data-appearance', 'light')
        page.locator('#ambience [data-value="rain"]').tap()
        expect(page.locator('#ambience [data-value="rain"]')).to_have_attribute('aria-checked', 'true')
        expect(page.locator('#ambienceName')).to_have_text('微雨')
        page.locator('#ambience [data-value="stars"]').tap()
        close_sheets(page)

        accounts = [
            {**CURRENT, 'name': 'burners.put...'},
            {**NEXT, 'name': 'amazlulu'},
        ]
        status = {**CATALOG['status'], 'accounts': accounts, 'current': accounts[0]}
        page.unroute('**/v2/status')
        page.route('**/v2/status', lambda route: route.fulfill(
            json=status, headers={'X-NX': '2'}))
        page.evaluate('m => deliver(m)', {**CATALOG, 'status': status})
        page.wait_for_timeout(180)
        page.locator('#homeSettings').tap()
        page.wait_for_timeout(320)
        page.locator('#overlaySheet [data-open="accountSheet"]').tap()
        page.wait_for_timeout(480)
        expect(page.locator('#panel .acct-title')).to_have_text('burners.put...')
        expect(page.locator('#panel .relay-next')).to_contain_text('amazlulu')
        text = page.locator('#panel').inner_text()
        assert 'burners.put...' in text and 'amazlulu' in text, text
        assert not re.search(r'\b\d+\s*号\b', text), text
        assert not re.search(r'[0-9a-f]{16}', text), text
        shot(page, '03-account-relay.png')
        geometry = page.evaluate('''() => {
          const panel = document.querySelector('#panel');
          const box = s => document.querySelector(s).getBoundingClientRect();
          return {border: getComputedStyle(panel.querySelector('.account-group')).borderLeftWidth,
            title: box('#panel .acct-title').toJSON(),
            back: box('#accountSheet [data-back]').toJSON(),
            refresh: box('#accountRefresh').toJSON(),
            heroBottom: box('#panel article.card').bottom,
            body: box('#accountSheet .sh-body').toJSON()};
        }''')
        assert geometry['border'] == '0px', geometry
        assert geometry['title']['height'] >= 24, geometry
        assert abs(geometry['back']['y'] - geometry['refresh']['y']) < .5, geometry

        # Touch presses stay soft and release immediately on mobile pointers.
        close_sheets(page)
        page.wait_for_timeout(280)
        page.locator('#homeSettings').tap()
        page.wait_for_timeout(350)
        row = page.locator('#overlaySheet .settings-row').first
        box = row.bounding_box()
        page.mouse.move(box['x'] + box['width'] / 2, box['y'] + box['height'] / 2)
        page.mouse.down()
        page.wait_for_timeout(130)
        active = row.evaluate("e => [getComputedStyle(e).backgroundColor, getComputedStyle(e).opacity]")
        assert active[0] in ('rgba(0, 0, 0, 0)', 'transparent'), active
        assert float(active[1]) < .8, active
        page.mouse.move(2, 2)
        page.mouse.up()
        page.wait_for_timeout(160)
        rest = row.evaluate("e => [getComputedStyle(e).backgroundColor, getComputedStyle(e).opacity]")
        assert rest[0] in ('rgba(0, 0, 0, 0)', 'transparent') and float(rest[1]) > .95, rest
        assert not errors, errors
    finally:
        context.close()


def arc_slot_alignment(browser):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        stage(page)
        page.wait_for_timeout(500)

        def boxes():
            return page.evaluate('''() => {
              const r = s => { const n = document.querySelector(s); if (!n) return null;
                const b = n.getBoundingClientRect(), i = n.querySelector('.ico');
                const ic = i ? i.getBoundingClientRect() : null;
                return {x: b.x, y: b.y, w: b.width, h: b.height, cx: b.x + b.width/2,
                  cy: b.y + b.height/2, icon: ic ? [ic.width, ic.height] : null,
                  stroke: i ? getComputedStyle(i).strokeWidth : null}; };
              return {files: r('#seamFiles'), keys: r('#seamKeys'), find: r('.window-find'),
                full: r('#fullscreenEnter'), theme: r('#theme [role=radio]'), bar: r('#bar')};
            }''')

        top = boxes()
        assert 30 <= top['files']['x'] <= 36, top
        assert abs(top['full']['cy'] - top['keys']['cy']) < .5, top
        for key in ('files', 'keys', 'full'):
            assert top[key]['w'] == 44 and top[key]['h'] == 44, top
            assert top[key]['icon'] == [21, 21] and top[key]['stroke'] == '2px', top
        page.locator('#fullscreenEnter').tap()
        expect(page.locator('#screen.immersive')).to_have_count(1)
        page.locator('#dockGrip').tap()
        for control in ('#fullApps','#exitFull','#floatKeys'):
            expect(page.locator(control)).to_be_visible()
        page.locator('#exitFull').tap()
        page.wait_for_timeout(480)
        expect(page.locator('#screen.immersive')).to_have_count(0)
        assert abs(top['files']['cy'] - top['keys']['cy']) < .5, top
        assert abs((page.viewport_size['width'] - top['files']['cx']) - top['keys']['cx']) < 1, top
        page.locator('#pick').tap()
        page.wait_for_timeout(520)
        picker = boxes()
        assert picker['find']['w'] == 44 and picker['find']['h'] == 44, picker
        assert picker['find']['icon'] == [21, 21] and picker['find']['stroke'] == '2px', picker
        assert abs(picker['find']['cy'] - top['keys']['cy']) < .5, (picker, top)
        assert abs(picker['find']['cx'] - top['keys']['cx']) < .5, (picker, top)
        page.locator('#filmstripTray .window-find').tap()
        page.wait_for_timeout(420)
        capsule = page.evaluate('''() => {
          const r = document.querySelector('#searchCapsule').getBoundingClientRect();
          const b = document.querySelector('#searchCapsule input').getBoundingClientRect();
          return {box: r.toJSON(), input: b.toJSON(),
            bg: getComputedStyle(document.querySelector('#searchCapsule')).backgroundColor,
            color: getComputedStyle(document.querySelector('#searchCapsule')).color,
            focused: document.activeElement === document.querySelector('#windowSearch')};
        }''')
        assert capsule['focused'], capsule
        assert capsule['box']['height'] == 44 and capsule['box']['width'] > 240, capsule
        assert abs(capsule['box']['y'] - top['files']['y']) < 1, (capsule, top)
        assert capsule['bg'] != capsule['color'], capsule
        close_sheets(page)
        page.wait_for_timeout(260)
        context.close()

        # Portrait landing subpages: home search, settings, appearance, account, pairing.
        context, page, errors = setup(browser, 'light', reduced_motion='no-preference')
        try:
            page.wait_for_timeout(420)
            home = boxes()
            assert home['find']['w'] == 44 and home['find']['icon'] == [21, 21], home
            slots = [home['find']]
            page.locator('#homeSettings').tap()
            page.wait_for_timeout(650)
            slots.append(page.evaluate("() => { const b = document.querySelector('#overlaySheet [data-back]').getBoundingClientRect(); return {cy: b.y+b.height/2, x: b.x, w: b.width, h: b.height}; }"))
            page.locator('#overlaySheet [data-open="appearanceSheet"]').tap()
            page.wait_for_timeout(650)
            slots.append(page.evaluate("() => { const b = document.querySelector('#appearanceSheet [data-back]').getBoundingClientRect(); return {cy: b.y+b.height/2, x: b.x, w: b.width, h: b.height}; }"))
            close_sheets(page)
            page.locator('#homeSettings').tap()
            page.wait_for_timeout(650)
            page.locator('#overlaySheet [data-open="accountSheet"]').tap()
            page.wait_for_timeout(650)
            account_slots = page.evaluate('''() => {
              const b = s => { const n = document.querySelector(s).getBoundingClientRect();
                return {cy: n.y+n.height/2, cx: n.x+n.width/2, w: n.width, h: n.height}; };
              return {back: b('#accountSheet [data-back]'), refresh: b('#accountRefresh')};
            }''')
            slots.extend([account_slots['back'], account_slots['refresh']])
            close_sheets(page)
            page.locator('#homePair').tap()
            page.wait_for_timeout(650)
            slots.append(page.evaluate("() => { const b = document.querySelector('#pairSheet [data-back]').getBoundingClientRect(); return {cy: b.y+b.height/2, x: b.x, w: b.width, h: b.height}; }"))
            pair = slots.pop()
            assert abs(pair['cy'] - page.locator('#pairSheet').bounding_box()['y'] - 38) < 1, pair
            assert abs(pair['x'] - slots[1]['x']) < 1 and pair['w'] == pair['h'] == 44, pair
            assert len({round(s['cy']) for s in slots}) == 1, slots
            assert all(s['w'] == 44 and s['h'] == 44 for s in slots), slots
            assert abs(account_slots['refresh']['cx'] - home['find']['cx']) < 1, (account_slots, home)
            assert abs(account_slots['back']['cx'] - (home['find']['cx'] * 0 + (page.viewport_size['width'] - home['find']['cx']))) < 1, (account_slots, home)
            assert not errors, errors
        finally:
            context.close()

        # Landscape split: symmetric top slots and one fullscreen action.
        context, page, errors = setup(browser, 'dark', width=844, height=390, reduced_motion='no-preference')
        try:
            stage(page)
            page.wait_for_timeout(500)
            land = boxes()
            for key in ('files', 'keys', 'full'):
                assert land[key]['w'] == 44 and land[key]['h'] == 44, land
                assert land[key]['icon'] == [21, 21] and land[key]['stroke'] == '2px', land
            assert abs(land['files']['cy'] - land['keys']['cy']) < .5, land
            assert land['files']['cx'] < 600 and land['keys']['cx'] > 720, land
            assert land['files']['cx'] < land['full']['cx'] < land['keys']['cx'], land
            assert abs(land['keys']['x'] - (land['full']['x'] + land['full']['w']) - 6) < 1, land
            bar = land['bar']
            assert abs((land['files']['x'] - bar['x']) -
                       (bar['x'] + bar['w'] - land['keys']['x'] - land['keys']['w'])) < 1, land
            page.locator('#pick').tap()
            page.wait_for_timeout(500)
            picker = boxes()
            assert abs(picker['find']['cy'] - land['keys']['cy']) < .5, (picker, land)
            assert abs(picker['find']['cx'] - land['keys']['cx']) < 1.5, (picker, land)
            covered = page.evaluate('''() => {
              const r = fullscreenEnter.getBoundingClientRect();
              const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
              return !hit || hit.closest('#fullscreenEnter') === null;
            }''')
            assert covered
            assert not errors, errors
        finally:
            context.close()
    finally:
        if not context.is_closed():
            context.close()


def picker_search_notice(browser):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        stage(page)
        page.wait_for_timeout(500)
        page.locator('#pick').tap()
        page.wait_for_timeout(520)
        assert page.locator('.window-search-panel').count() == 0
        assert page.locator('#windowSearch').is_hidden()
        expect(page.locator('#filmstripTray .window-find')).to_be_visible()
        assert page.evaluate("commands.some(m=>m.type==='windows')")
        page.evaluate('deliver', CATALOG)
        before = page.evaluate("commands.filter(m=>m.type==='windows').length")
        shot_normal = shot(page, '_picker-normal.png')
        page.locator('#filmstripTray .window-find').tap()
        page.wait_for_timeout(460)
        state = page.evaluate('''() => {
          const box = s => document.querySelector(s).getBoundingClientRect().toJSON();
          const cap = document.querySelector('#searchCapsule');
          return {capsule: box('#searchCapsule'), input: box('#windowSearch'),
            focused: document.activeElement === document.querySelector('#windowSearch'),
            findOpacity: getComputedStyle(document.querySelector('#filmstripTray .window-find')).opacity,
            island: island.className, aria: searchCapsule.getAttribute('aria-hidden')};
        }''')
        assert page.evaluate("commands.filter(m=>m.type==='windows').length") > before
        assert state['focused'], state
        assert state['capsule']['height'] == 44 and state['capsule']['width'] > 250, state
        assert state['findOpacity'] == '0', state
        assert 'is-search' in state['island'] and state['aria'] == 'false', state
        shot_search = shot(page, '_picker-search.png')
        compose([shot_normal, shot_search], OUTPUT / '04-picker-top-search.png')
        page.evaluate("deliver({type:'hostNotification',id:'n-search',app:'Orca',body:'任务已完成',windowId:'editor'})")
        page.wait_for_timeout(320)
        conflict = page.evaluate('''() => {
          const pill = document.querySelector('#dynamicPill');
          return {pill: getComputedStyle(pill).opacity, visibility: getComputedStyle(pill).visibility,
            capsule: getComputedStyle(document.querySelector('#searchCapsule')).opacity,
            inputFocused: document.activeElement === document.querySelector('#windowSearch')};
        }''')
        assert conflict['pill'] == '0' and conflict['visibility'] == 'hidden', conflict
        assert conflict['capsule'] == '1' and conflict['inputFocused'], conflict
        page.locator('#windowSearch').fill('浏览器')
        page.wait_for_timeout(220)
        expect(page.locator('#choices .win-row')).to_have_count(1)
        assert 'browser' in page.locator('#choices .win-row').get_attribute('data-target')
        page.locator('#searchClose').tap()
        page.wait_for_timeout(460)
        restored = page.evaluate('''() => {
          const pill = document.querySelector('#dynamicPill');
          const box = pill.getBoundingClientRect();
          return {hidden: pill.hidden, opacity: getComputedStyle(pill).opacity,
            visibility: getComputedStyle(pill).visibility, text: pill.textContent,
            capsule: getComputedStyle(document.querySelector('#searchCapsule')).opacity,
            find: getComputedStyle(document.querySelector('#filmstripTray .window-find')).opacity,
            island: island.className, box: box.toJSON(),
            tray: filmstripTray.getBoundingClientRect().toJSON()};
        }''')
        assert not restored['hidden'] and restored['opacity'] == '1', restored
        assert restored['capsule'] == '0' and restored['find'] == '1', restored
        assert 'Orca' in restored['text'] or '任务已完成' in restored['text'], restored
        assert restored['box']['top'] >= restored['tray']['top'], restored
        # Empty submit collapses back to the arc icon as well.
        page.locator('#filmstripTray .window-find').tap()
        page.wait_for_timeout(360)
        page.locator('#windowSearch').fill('')
        page.locator('#filmstripTray .window-find').press('Enter')
        page.wait_for_timeout(360)
        expect(page.locator('#searchCapsule')).to_have_css('opacity', '0')
        assert not errors, errors
    finally:
        context.close()


def shortcut_rail(browser):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        stage(page)
        page.wait_for_timeout(480)
        assert page.evaluate('''() => {
          const path=seamMouth.querySelector('path'), stroke=parseFloat(getComputedStyle(path).strokeWidth);
          const grip=getComputedStyle(pick,'::after');
          return path.getBBox().width+stroke===23 && stroke===5 &&
            grip.width==='23px' && grip.height==='5px';
        }''')
        shot_closed = shot(page, '_rail-closed.png')
        page.wait_for_timeout(60)
        frames = page.evaluate('''() => {
          seamKeys.click();
          return document.querySelector('#quickBar').getAnimations().map(a => ({
            elapsed: a.currentTime, duration: a.effect.getTiming().duration,
            frames: a.effect.getKeyframes().map(f => [f.clipPath, f.transform])
          }));
        }''')
        assert frames, frames
        first = frames[0]['frames'][0]
        assert first[0] in ('inset(0px 0px 0px 100%)', 'inset(0 0 0 100%)'), frames
        assert 'translateX(18px)' in str(first[1]), frames
        page.wait_for_timeout(420)
        rail = page.evaluate('''() => {
          const r = n => n.getBoundingClientRect();
          const bar = r(quickBar), keys = r(seamKeys), files = r(seamFiles);
          return {rail: bar.toJSON(), keys: keys.toJSON(), files: files.toJSON(),
            visible: !quickBar.hidden && !quickBar.inert,
            filesOpacity: getComputedStyle(seamFiles).opacity,
            mouthOpacity: getComputedStyle(seamMouth).opacity,
            islandOpacity: getComputedStyle(island).opacity,
            seamExpanded: seamKeys.getAttribute('aria-expanded'),
            keysCount: quickBar.querySelectorAll('#keys button').length,
            touchAction: getComputedStyle(quickBar).touchAction};
        }''')
        assert rail['visible'], rail
        assert rail['rail']['height'] <= 44 and rail['rail']['top'] >= 290, rail
        assert abs(rail['rail']['y'] - rail['keys']['y']) < 1, rail
        assert 0 <= rail['keys']['x'] - (rail['rail']['x'] + rail['rail']['width']) <= 8, rail
        assert rail['rail']['width'] > 190, rail
        assert abs(rail['rail']['x'] - (rail['files']['x']-(44-rail['files']['width'])/2)) < .5, rail
        assert rail['filesOpacity'] == '0' and rail['mouthOpacity'] == '0', rail
        assert rail['seamExpanded'] == 'true', rail
        assert rail['keysCount'] >= 7 and rail['touchAction'] == 'pan-x', rail
        shot_open = shot(page, '_rail-open.png')
        compose([shot_closed, shot_open], OUTPUT / '05-shortcut-normal-expand.png')
        refresh_input(page)
        page.locator('#quickBar [data-key="ArrowLeft"]').tap()
        key = page.wait_for_function(
            "() => commands.find(m => m.type === 'key' && m.value === 'ArrowLeft')").json_value()
        page.evaluate("m => deliver({type:'ack', seq:m.seq, leaseId:m.leaseId})", key)
        close = page.evaluate('''() => {
          seamKeys.click();
          const a = document.querySelector('#quickBar').getAnimations()[0];
          return a ? {direction: a.effect.getTiming().direction,
            first: a.effect.getKeyframes()[0].clipPath} : null;
        }''')
        assert close and close['direction'] == 'reverse' and '100%' in close['first'], close
        page.wait_for_timeout(340)
        expect(page.locator('#quickBar')).to_be_hidden()
        expect(page.locator('#seamKeys')).to_have_attribute('aria-expanded', 'false')
        expect(page.locator('#seamFiles')).to_have_css('opacity', '1')

        # Composer's own bottom-left command key keeps its rightward reveal.
        page.locator('#keyboard').tap()
        page.wait_for_timeout(380)
        refresh_input(page)
        editor_frames = page.evaluate('''() => {
          fnKey.click();
          return document.querySelector('#quickBar').getAnimations().map(a =>
            a.effect.getKeyframes().map(f => f.clipPath));
        }''')
        assert editor_frames and editor_frames[0][0] in ('inset(0px 100% 0px 0px)', 'inset(0 100% 0 0)'), editor_frames
        page.wait_for_timeout(400)
        expect(page.locator('#quickBar')).to_be_visible()
        expect(page.locator('#fnKey')).to_have_attribute('aria-expanded', 'true')
        composer = page.evaluate('''() => {
          const r = n => n.getBoundingClientRect();
          const bar = r(quickBar), key = r(fnKey);
          return {rail: bar.toJSON(), key: key.toJSON(), parent: quickBar.parentElement.id,
            insideKbd: !!quickBar.closest('#kbdSheet'),
            leftGap: bar.left - key.right, height: bar.height};
        }''')
        assert composer['insideKbd'], composer
        assert composer['height'] <= 40 and 0 <= composer['leftGap'] <= 12, composer
        assert not errors, errors
    finally:
        context.close()


def tray_index(browser):
    context, page, errors = setup(browser, 'light', reduced_motion='no-preference')
    try:
        stage(page)
        page.wait_for_timeout(520)
        tray = [
            {'id': 'tray:wx', 'name': '微信', 'label': '微信', 'kind': 'tray'},
            {'id': 'tray:qq', 'name': 'QQ', 'label': 'QQ', 'kind': 'tray'},
        ]
        page.evaluate('m => deliver(m)', {**CATALOG, 'trayApps': tray})
        page.wait_for_timeout(360)
        page.locator('#pick').tap()
        page.wait_for_timeout(650)
        assert page.locator('.app-slide').count() == 4
        labels = page.locator('.app-slide').evaluate_all("a => a.map(x => x.getAttribute('aria-label'))")
        assert not any('微信' in label or 'QQ' in label for label in labels), labels
        assert page.locator('#choices .tray-group').count() == 1
        expect(page.locator('#choices .tray-heading')).to_have_text('托盘应用')
        assert page.locator('#choices .tray-row').count() == 2
        assert page.locator('#choices .win-row').evaluate_all(
            "rows => rows.slice(-2).every(r => r.classList.contains('tray-row'))")
        assert page.locator('#fullApps .full-app[data-target^="tray:"]').count() == len(tray)
        page.locator('#filmstripTray .window-find').tap()
        page.wait_for_timeout(420)
        page.locator('#windowSearch').fill('微信')
        page.wait_for_timeout(240)
        expect(page.locator('#choices .win-row')).to_have_count(1)
        assert page.locator('#choices .win-row').get_attribute('data-target') == 'tray:wx'
        page.locator('#choices .win-row').tap()
        page.wait_for_timeout(220)
        wakes = page.evaluate("commands.filter(m => m.type === 'wakeTrayApp')")
        assert wakes and wakes[-1]['id'] == 'tray:wx', wakes
        assert not errors, errors
    finally:
        context.close()


def sheet_drag_corners(browser):
    context, page, errors = setup(browser, 'light', reduced_motion='no-preference')
    try:
        stage(page)
        page.wait_for_timeout(550)
        page.locator('#more').tap()
        page.wait_for_timeout(380)
        sheet = page.locator('#overlaySheet')
        box = sheet.bounding_box()
        x, y = box['x'] + box['width'] / 2, box['y'] + 34
        page.mouse.move(x, y)
        page.mouse.down()
        frames = []
        for dy in (14, 32, 58):
            page.mouse.move(x, y + dy)
            page.wait_for_timeout(40)
            state = page.evaluate('''() => {
              const s = document.querySelector('#overlaySheet'), st = document.querySelector('#sheetStack');
              const b = s.getBoundingClientRect();
              return {top: b.top, left: b.left, radius: getComputedStyle(s).borderRadius,
                stackClip: getComputedStyle(st).clipPath, clipVar: st.style.getPropertyValue('--sheet-clip'),
                dragging: s.hasAttribute('data-dragging')};
            }''')
            assert state['dragging'], state
            assert state['radius'].startswith('74'), state
            assert state['stackClip'] == 'none' and not state['clipVar'], state
            image = Image.open(BytesIO(page.screenshot())).convert('RGB')
            # Outside the big top-left arc must show the dark stage, never a square white corner.
            if state['top'] < 330:
                pixel = image.getpixel((4, round((state['top'] + 2) * 2)))
                assert max(pixel) < 90, (dy, state, pixel)
                right = image.getpixel((image.width - 5, round((state['top'] + 2) * 2)))
                assert max(right) < 90, (dy, state, right)
            frames.append(state)
        page.mouse.move(x, y + 360)
        page.wait_for_timeout(50)
        page.mouse.up()
        for delay in (0, 50, 100):
            if delay:
                page.wait_for_timeout(delay)
            state = page.evaluate('''() => {
              const s = document.querySelector('#overlaySheet'), st = document.querySelector('#sheetStack');
              return {hidden: s.hidden, radius: getComputedStyle(s).borderRadius,
                stackClip: getComputedStyle(st).clipPath, clipVar: st.style.getPropertyValue('--sheet-clip')};
            }''')
            assert state['radius'].startswith('74'), state
            assert state['stackClip'] == 'none' and not state['clipVar'], state
        page.wait_for_timeout(600)
        expect(page.locator('#overlaySheet')).to_be_hidden()
        assert not errors, errors
        context.close()
        # Landing sheets share the same rounded stack.
        context, page, errors = setup(browser, 'light', reduced_motion='no-preference')
        page.wait_for_timeout(450)
        page.locator('#homeSettings').tap()
        page.wait_for_timeout(650)
        box = page.locator('#overlaySheet').bounding_box()
        x, y = box['x'] + box['width'] / 2, box['y'] + 32
        page.mouse.move(x, y)
        page.mouse.down()
        page.mouse.move(x, y + 36)
        page.wait_for_timeout(50)
        landing = page.evaluate('''() => {
          const s = document.querySelector('#overlaySheet'), st = document.querySelector('#sheetStack');
          const home = document.querySelector('#windowHome'), style = getComputedStyle(home);
          const box = home.getBoundingClientRect();
          return {radius: style.borderTopLeftRadius, overflow: style.overflow,
            top: box.top, clip: getComputedStyle(st).clipPath,
            stack: st.style.getPropertyValue('--sheet-clip'),
            sheetTop: s.getBoundingClientRect().top};
        }''')
        assert landing['radius'].startswith('74') and landing['overflow'] == 'hidden', landing
        assert landing['clip'] == 'none' and not landing['stack'], landing
        image = Image.open(BytesIO(page.screenshot())).convert('RGB')
        corner = image.getpixel((4, round((landing['top'] + 2) * 2)))
        assert max(corner) < 90, (landing, corner)
        page.mouse.up()
        page.wait_for_timeout(500)
        assert not errors, errors
    finally:
        context.close()


def landscape_hand_split(browser):
    with workspace(browser, 'dark', scale=2) as (page, host):
        page.set_viewport_size({'width': 844, 'height': 390})
        page.wait_for_timeout(650)
        assert page.evaluate('devicePixelRatio') == 2
        width = lambda: page.locator('#stage').bounding_box()['width']
        initial = width()
        page.evaluate('''() => {
          window.__frames = [];
          const sample = () => {
            if (work.classList.contains('split-dragging')) {
              const a = stage.getBoundingClientRect(), b = plane.getBoundingClientRect();
              __frames.push([a.width, b.width, b.height]);
            }
            requestAnimationFrame(sample);
          };
          requestAnimationFrame(sample);
        }''')
        split = page.locator('#split').bounding_box()
        assert split['width'] >= 44, split
        sx, sy = split['x'] + split['width'] / 2, split['y'] + split['height'] / 2
        cdp = page.context.new_cdp_session(page)
        try:
            cdp.send('Input.dispatchTouchEvent', {'type': 'touchStart',
                'touchPoints': [{'x': sx, 'y': sy, 'id': 1}]})
            for step in range(1, 13):
                cdp.send('Input.dispatchTouchEvent', {'type': 'touchMove',
                    'touchPoints': [{'x': sx - step * 7, 'y': sy, 'id': 1}]})
                page.wait_for_timeout(16)
            cdp.send('Input.dispatchTouchEvent', {'type': 'touchEnd', 'touchPoints': []})
        finally:
            cdp.detach()
        page.wait_for_timeout(420)
        moved = width()
        assert abs((initial - moved) - 84) < 2, (initial, moved)
        samples = page.evaluate('__frames')
        assert len({round(s[0], 1) for s in samples}) >= 8, samples
        assert all(abs(s[0] - s[1]) < 1 and abs(s[1] - 1.6 * s[2]) < 1.5 for s in samples), samples
        top_shot = shot(page, '_landscape-split.png')

        page.locator('#fullscreenEnter').tap()
        page.wait_for_timeout(650)
        expect(page.locator('#screen:is(:fullscreen,.immersive)')).to_have_count(1)
        expect(page.locator('#dockGrip')).to_be_visible()
        assert width() >= 842
        page.locator('#dockGrip').tap()
        page.wait_for_timeout(320)
        expect(page.locator('#fullApps')).to_be_visible()
        expect(page.locator('#exitFull')).to_be_visible()
        expect(page.locator('#floatKeys')).to_be_visible()
        page.locator('#exitFull').tap()
        page.wait_for_timeout(650)
        assert page.locator('#screen').evaluate("s => !s.matches(':fullscreen,.immersive')")
        assert abs(width() - moved) < 1, (width(), moved)

        page.evaluate('window.recordRig = []')
        page.locator('#pick').tap()
        page.wait_for_timeout(600)
        page.locator('.app-slide[aria-label^="Browser"]').tap()
        page.wait_for_timeout(360)
        hold_next_switch(page)
        page.locator('#choices [data-target=chrome]').tap()
        page.wait_for_function('() => window.heldSwitch', timeout=4000)
        action = page.evaluate('heldSwitch.action')
        assert action['mode'] == 'picker' and action['o']['wide'] is True, action
        pose = seek(page, 650)
        assert pose['hands'] and pose['hands'][0]['landscape'] is True, pose
        hand = pose['hands'][0]
        assert hand['side'] == 'right' and hand['clip'] < 30, pose
        assert hand['y'] > hand['clip'] and hand['x'] > action['o']['frame']['width'], pose
        assert abs(hand['x'] - hand['rootX']) < hand['y'] - hand['clip'], pose
        page.wait_for_timeout(240)
        ink = page.evaluate('''() => {
          const c = characterHands, ctx = c.getContext('2d');
          const data = ctx.getImageData(0, 0, c.width, c.height).data;
          let n = 0;
          for (let i = 3; i < data.length; i += 4) if (data[i] > 128) n++;
          const eyes = getComputedStyle(seamEyes);
          return {pixels: n, eyesVisible: eyes.visibility === 'visible' && eyes.opacity === '1',
            gaze: seamEyes.querySelector('.seam-eyes-gaze').style.transform};
        }''')
        assert ink['pixels'] > 1200, ink
        assert ink['eyesVisible'] and ink['gaze'] and '0px, 0px' not in ink['gaze'], ink
        bottom_shot = shot(page, '_landscape-hand.png')
        compose([top_shot, bottom_shot], OUTPUT / '06-landscape-phone-split.png', vertical=True)
        page.evaluate('heldSwitch.play()')
        page.wait_for_timeout(1900)
        expect(page.locator('#cTargetName')).to_have_text('Browser')
        assert page.evaluate(
            "recordRig.some(p => p.mode === 'picker' && p.hands.length === 1 && p.hands[0].landscape)")


def landscape_composer_notice(browser):
    context, page, errors = setup(browser, 'dark', width=844, height=390,
                                  reduced_motion='no-preference')
    try:
        page.evaluate('deliver', {**CATALOG, 'continuity': 'v1'})
        stage(page)
        page.wait_for_timeout(650)
        # The landscape picker search capsule also stays mutually exclusive.
        page.locator('#pick').tap()
        page.wait_for_timeout(480)
        page.locator('#filmstripTray .window-find').tap()
        page.wait_for_timeout(420)
        page.evaluate("deliver({type:'hostNotification',id:'ls-1',app:'Orca',body:'任务已完成',windowId:'editor'})")
        page.wait_for_timeout(300)
        assert page.evaluate('''() => {
          const pill = document.querySelector('#dynamicPill');
          const cap = document.querySelector('#searchCapsule').getBoundingClientRect();
          const b = pill.getBoundingClientRect();
          const visible = getComputedStyle(pill).visibility === 'visible' && getComputedStyle(pill).opacity !== '0';
          const overlap = !(b.right <= cap.left || b.left >= cap.right || b.bottom <= cap.top || b.top >= cap.bottom);
          return !visible || !overlap;
        }''')
        close_sheets(page)
        page.wait_for_timeout(320)
        page.locator('#keyboard').tap()
        page.wait_for_timeout(420)
        page.evaluate("deliver({type:'hostNotification',id:'ls-2',app:'Orca',body:'任务已完成',windowId:'editor'})")
        page.wait_for_function('()=>islandShape.getAnimations().length>0')
        motion=page.evaluate('''() => {
          const flight=islandShape.getAnimations()[0];
          flight.pause();
          const samples=[0,50,180,360].map(ms=>{
            flight.currentTime=ms;
            const b=islandShape.getBoundingClientRect(),s=stage.getBoundingClientRect();
            return [b.width,(b.left+b.right-s.left-s.right)/2];
          });
          flight.finish();
          return samples;
        }''')
        assert all(abs(delta)<.5 for _,delta in motion),motion
        assert motion[0][0]==23 and motion[-1][0]>motion[0][0],motion
        page.wait_for_timeout(480)
        host = page.evaluate('''() => {
          const r = s => document.querySelector(s).getBoundingClientRect();
          const pill = r('#dynamicPill'), sheet = r('#kbdSheet'), stage = r('#stage');
          return {pill: pill.toJSON(), sheet: sheet.toJSON(), stage: stage.toJSON(),
            peel: island.hasAttribute('data-peel'), left: island.hasAttribute('data-peel-left'),
            text: dynamicPill.textContent,
            overlap: !(pill.right <= sheet.left || pill.left >= sheet.right ||
              pill.bottom <= sheet.top || pill.top >= sheet.bottom)};
        }''')
        assert host['peel'] and host['left'], host
        assert abs(host['pill']['left'] + host['pill']['right'] - host['stage']['left'] - host['stage']['right']) < 1, host
        assert not host['overlap'], host
        assert 0 <= host['pill']['y'] <= 20, host
        assert 'Orca' in host['text'], host
        host_shot = shot(page, '_landscape-host-notice.png')

        page.evaluate('''() => deliver({type:'targetStatus', targetState:'local_input', windowId:'editor',
          media_epoch: hello.media_epoch, epoch: 11, generation: 11, protection: 11,
          hostInstanceId: 'desktop', inputReady: false, inputPaused: 'local_input', statusSeq: 2})''')
        page.wait_for_timeout(480)
        local = page.evaluate('''() => {
          const r = s => document.querySelector(s).getBoundingClientRect();
          const pill = r('#dynamicPill'), sheet = r('#kbdSheet'), stage = r('#stage');
          const style = getComputedStyle(islandShape);
          return {pill: pill.toJSON(), text: dynamicPill.textContent,
            left: island.hasAttribute('data-peel-left'),
            overlap: !(pill.right <= sheet.left || pill.left >= sheet.right ||
              pill.bottom <= sheet.top || pill.top >= sheet.bottom),
            rim: style.boxShadow, offset: (pill.left + pill.right - stage.left - stage.right)/2};
        }''')
        assert local['left'] and '电脑正在操作' in local['text'], local
        assert not local['overlap'], local
        assert abs(local['offset']) < .5, local
        assert 'inset' in local['rim'], local
        local_shot = shot(page, '_landscape-local-notice.png')
        compose([host_shot, local_shot], OUTPUT / '07-landscape-composer-notice.png', vertical=True)
        assert not errors, errors
    finally:
        context.close()


def weather_collisions(browser):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        stage(page)
        page.wait_for_timeout(600)
        shots = {}
        stats = {}
        for mode in ('rain', 'snow'):
            page.evaluate(f"document.querySelector('#ambience [data-value={mode}]').click()")
            page.wait_for_timeout(1400)
            stats[mode] = page.evaluate('''() => {
              const c = seamScenery, ctx = c.getContext('2d');
              const data = ctx.getImageData(0, 0, c.width, c.height).data;
              const dpr = devicePixelRatio || 1;
              const count = (x0, y0, x1, y1) => {
                let n = 0, peak = 0;
                for (let y = Math.round(y0 * dpr); y < Math.round(y1 * dpr); y++)
                  for (let x = Math.round(x0 * dpr); x < Math.round(x1 * dpr); x++) {
                    const i = (y * c.width + x) * 4, a = data[i + 3];
                    const lum = (data[i] + data[i + 1] + data[i + 2]) / 3;
                    if (a > 24 && lum > 110) { n++; peak = Math.max(peak, a * lum / 255); }
                  }
                return {n, peak: Math.round(peak)};
              };
              return {roof: count(80, 274, 310, 292), centre: count(168, 275, 222, 290),
                video: count(20, 15, 370, 27)};
            }''')
            shots[mode] = shot(page, f'_weather-{mode}.png')
        assert stats['rain']['roof']['n'] > 100 and stats['rain']['centre']['n'] > 25, stats
        assert stats['rain']['video']['n'] > 60, stats
        assert stats['snow']['roof']['n'] > 25 and stats['snow']['centre']['n'] > 8, stats
        assert stats['snow']['video']['n'] > 25, stats
        crops = []
        for mode in ('rain', 'snow'):
            image = Image.open(shots[mode]).convert('RGB')
            crop = image.crop((0, 8 * 2, 780, 302 * 2))
            crops.append(crop.resize((1560, crop.height * 2), Image.LANCZOS))
        canvas = Image.new('RGB', (1560, sum(c.height for c in crops) + 18), (10, 10, 10))
        y = 0
        for crop in crops:
            canvas.paste(crop, (0, y))
            y += crop.height + 18
        canvas.save(OUTPUT / '08-weather-collision.png')
        print('weather collision pixels', stats)
        assert not errors, errors
    finally:
        context.close()


def deadzone_follow(browser):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference',
                                  window_art=WINDOW_ART)
    try:
        grant(page, select_editor(page, overlay=True))
        page.wait_for_timeout(800)
        page.evaluate('''() => {
          window.__frameId = 1;
          clearInterval(window.__feedTimer);
          window.__feedTimer = setInterval(async () => {
            try { feed(await records({id: ++window.__frameId, overlay: true})); } catch {}
          }, 420);
        }''')
        cdp = context.new_cdp_session(page)
        split = page.locator('#split').bounding_box()
        sx, sy = split['x'] + split['width'] / 2, split['y'] + split['height'] / 2
        try:
            cdp.send('Input.dispatchTouchEvent', {'type': 'touchStart',
                'touchPoints': [{'x': sx, 'y': sy, 'id': 1}]})
            for step in range(1, 11):
                cdp.send('Input.dispatchTouchEvent', {'type': 'touchMove',
                    'touchPoints': [{'x': sx + step * 14, 'y': sy + step * .5, 'id': 1}]})
                page.wait_for_timeout(16)
            cdp.send('Input.dispatchTouchEvent', {'type': 'touchEnd', 'touchPoints': []})
        finally:
            cdp.detach()
        page.wait_for_timeout(500)
        base = page.locator('#plane').bounding_box()
        assert base['width'] > 2.4 * 376, base
        pad = page.locator('#trackpad').bounding_box()
        cx, cy = pad['x'] + pad['width'] / 2, pad['y'] + pad['height'] / 2
        page.mouse.move(cx, cy)
        page.mouse.down()
        for step in range(1, 9):
            page.mouse.move(cx + step * 2, cy + step)
            page.wait_for_timeout(16)
        page.wait_for_timeout(180)
        still = page.locator('#plane').bounding_box()
        assert abs(still['x'] - base['x']) < .5 and abs(still['y'] - base['y']) < .5, (base, still)
        assert page.evaluate("commands.filter(m => m.type === 'move').length") >= 4
        for step in range(1, 31):
            page.mouse.move(cx + 16 + step * 5, cy + 8 + step * 2)
            page.wait_for_timeout(16)
        # The cursor moved well past the 45% safe frame, not only at the screen edge.
        cursor = page.evaluate('''() => {
          const p = pointer, b = p.getBoundingClientRect(), s = stage.getBoundingClientRect();
          return [(b.left + b.right) / 2 - (s.left + s.right) / 2,
            (b.top + b.bottom) / 2 - (s.top + s.bottom) / 2,
            b.left, b.right, s.width, s.height];
        }''')
        assert cursor[2] > 0 and cursor[3] < cursor[4] + 400, cursor
        coords = []
        for _ in range(9):
            coords.append(page.locator('#plane').bounding_box())
            page.wait_for_timeout(40)
        samples = [box['x'] for box in coords]
        moved = coords[-1]
        shift = max(abs(moved['x'] - still['x']), abs(moved['y'] - still['y']))
        assert shift > 12, (still, moved)
        assert len({round(v, 2) for v in samples}) >= 3, samples
        assert abs(samples[-1] - samples[-2]) < .5, samples
        page.mouse.up()
        page.evaluate('clearInterval(window.__feedTimer)')
        assert not errors, errors
        print('deadzone shift and damping', round(shift, 1), [round(v, 1) for v in samples])
    finally:
        context.close()


def drag_glide(browser):
    context, page, errors = setup(browser, 'dark')
    try:
        stage(page)
        box = page.locator('#trackpad').bounding_box()
        cx, cy = box['x'] + box['width']/2, box['y'] + box['height']/2
        page.mouse.move(box['x'] + box['width'] - 45, cy)
        page.mouse.down()
        page.wait_for_timeout(500)
        page.mouse.move(box['x'] + box['width'] - 4, cy, steps=12)
        down = page.wait_for_function("()=>commands.find(m=>m.type==='mouse_down')").json_value()
        assert down['button'] == 'left'
        page.evaluate("m=>deliver({...m,type:'ack'})", down)
        page.wait_for_timeout(180)
        moves = page.evaluate("()=>commands.filter(m=>m.type==='move'&&m.gestureId)")
        assert len(moves) >= 3 and moves[-1]['x'] > moves[0]['x'], moves
        expect(page.locator('#edgeWheel')).to_have_css('visibility', 'hidden')
        page.mouse.move(cx, cy)
        expect(page.locator('#trackpad[data-glide]')).to_have_count(0)
        page.wait_for_timeout(80)
        count = page.evaluate("commands.filter(m=>m.type==='move').length")
        page.wait_for_timeout(120)
        assert page.evaluate("commands.filter(m=>m.type==='move').length") == count
        page.mouse.up()
        assert page.evaluate("commands.filter(m=>m.type==='mouse_up').length") == 1
        assert not errors, errors
    finally:
        context.close()


def attachment_receipts(browser):
    context, page, errors = setup(browser, 'dark')
    try:
        stage(page)
        page.locator('#keyboard').tap()
        names = iter(['one.png', 'two.png', 'two.png'])
        def upload(route):
            data = route.request.post_data_json
            reply = {'ok': True, 'received': 3}
            if data['action'] == 'finish':
                name = next(names)
                reply.update(name=name, reference='D:\\fixture\\' + name)
            route.fulfill(json=reply, headers={'X-NX': '2'})
        page.route('**/v2/files/upload', upload)
        page.evaluate("""() => {
          const data=new DataTransfer();
          for (const n of ['one','two','copy']) data.items.add(new File(['png'],n+'.png',{type:'image/png'}));
          systemText.dispatchEvent(new ClipboardEvent('paste',{clipboardData:data,bubbles:true,cancelable:true}));
        }""")
        rows = page.locator('#attachments .complete')
        expect(rows).to_have_count(3)
        def acknowledge(i, value):
            sent = page.wait_for_function("i=>commands.filter(m=>m.type==='text')[i]", arg=i).json_value()
            assert sent['value'] == value, sent
            page.evaluate("m=>deliver({...m,type:'ack'})", sent)
        acknowledge(0, '"D:\\fixture\\one.png" ')
        acknowledge(1, '"D:\\fixture\\two.png" ')
        page.wait_for_timeout(830)
        expect(rows).to_have_count(3)
        assert page.evaluate("commands.filter(m=>m.type==='text').length") == 2
        rows.last.locator('.remove-receipt').tap()
        expect(rows).to_have_count(2)
        refresh_input(page)
        page.locator('#systemText').fill('图片')
        page.locator('#commitText').tap()
        acknowledge(2, '图片')
        expect(rows).to_have_count(0)
        assert not errors, errors
    finally:
        context.close()


def window_corner_floor(browser):
    for width, height in [(320, 720), (390, 844), (844, 390)]:
        context, page, errors = setup(browser, 'dark', width=width, height=height)
        try:
            radius = page.locator('#windowHome').evaluate(
                'el => parseFloat(getComputedStyle(el).borderTopLeftRadius)')
            print(f'{width}x{height} window radius {radius}px', flush=True)
            assert radius >= 64 and (width != 390 or radius == 74), radius
            assert not errors, errors
        finally:
            context.close()


def run(browser):
    window_corner_floor(browser)
    drag_glide(browser)
    print('drag edge glide and release passed', flush=True)
    attachment_receipts(browser)
    print('attachment lifetime and path deduplication passed', flush=True)
    scan_flow(browser)
    print('scan pairing live/fallback passed', flush=True)
    appearance_and_account(browser)
    print('appearance and account relay passed', flush=True)
    arc_slot_alignment(browser)
    print('arc slots portrait/landscape passed', flush=True)
    picker_search_notice(browser)
    print('picker search and notice exclusion passed', flush=True)
    shortcut_rail(browser)
    print('normal and composer shortcut rail passed', flush=True)
    tray_index(browser)
    print('tray app grouping and wake passed', flush=True)
    sheet_drag_corners(browser)
    print('sheet drag rounded corners passed', flush=True)
    landscape_hand_split(browser)
    print('landscape split drag, fullscreen and hand passed', flush=True)
    landscape_composer_notice(browser)
    print('landscape composer notice peel passed', flush=True)
    weather_collisions(browser)
    print('weather collision pixels passed', flush=True)
    deadzone_follow(browser)
    print('zoomed deadzone follow passed', flush=True)


if __name__ == '__main__':
    executable = sys.argv[1] if len(sys.argv) > 1 else CHROME
    if len(sys.argv) > 2:
        OUTPUT = Path(sys.argv[2])
    OUTPUT.mkdir(parents=True, exist_ok=True)
    with browser_session(executable) as browser:
        run(browser)
    print('nx v0.1.1 DPR 2 phone checks and captures passed')
