"""Exercise production mobile assets over loopback using trusted Chrome touch."""
from contextlib import contextmanager
import json
from pathlib import Path
import sys
import time

from PIL import Image, ImageDraw, ImageFont
from playwright.sync_api import expect

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools'))
from browser_session import browser_session
from build_mobile_harness import fixture
from nx.remote_stream import packet


@contextmanager
def workspace(browser, theme='light', reduced='no-preference', scale=1):
    """Serve the ordinary remote page with synthetic windows and JPEG frames."""
    with fixture(True) as host:
        normal_control = host.control
        host.targets = []
        host.frame_delay = 0

        def catalogue(ws):
            original = ws.send

            def send(raw):
                message = json.loads(raw)
                if message['type'] == 'list':
                    for row in message['windows']:
                        name = {'fixture': 'Terminal', 'chrome': 'Browser', 'orca': 'Notes'}.get(row['id'])
                        if name:
                            row.update(app=name, title=name)
                original(json.dumps(message))

            ws.send = send
            normal_control(ws)

        def frames(ws, hello):
            target = hello['windowId']
            host.targets.append(target)
            time.sleep(host.frame_delay)
            dark = target == 'fixture'
            names = {'fixture': 'Terminal', 'chrome': 'Browser', 'orca': 'Notes'}
            background = '#1b2026' if dark else '#f4f6fa'
            ink = '#f0f4f8' if dark else '#202732'
            image = Image.new('RGB', (960, 600), background)
            draw = ImageDraw.Draw(image)
            regular = ImageFont.truetype('consola.ttf', 26)
            small = ImageFont.truetype('consola.ttf', 21)
            draw.rectangle((0, 0, 960, 53), fill='#313944' if dark else '#dce4f0')
            draw.text((24, 14), names.get(target, 'Desktop'), font=regular, fill=ink)
            draw.text((851, 14), '-  □  ×', font=regular, fill=ink)
            if dark:
                for i, line in enumerate([
                    ('C:\\Projects\\ChatGPTnx> python check.py', ink),
                    ('  Looking for local resources...', '#c3ccd8'),
                    ('  [OK]  Desktop preview', '#9fdbb5'),
                    ('  [OK]  Mobile preview', '#9fdbb5'),
                    ('C:\\Projects\\ChatGPTnx> _', ink),
                ]):
                    draw.text((42, 105 + i * 64), line[0], font=regular, fill=line[1])
            else:
                draw.rounded_rectangle((45, 93, 911, 151), radius=18, fill='#e4ebf5')
                draw.text((69, 110), 'Local workspace  /  Preview', font=small, fill='#3c526b')
                draw.rounded_rectangle((45, 180, 911, 549), radius=16, fill='#ffffff', outline='#dce4f0', width=2)
                draw.text((80, 219), 'Workspace overview', font=regular, fill=ink)
                for i, line in enumerate(['Assets and source files', 'Preview is ready', 'Local connection available']):
                    draw.text((80, 297 + i * 60), line, font=small, fill='#3c526b')
            for i in range(1, 300):
                ws.send(packet(image, dict(epoch=target, frameId=i, size=image.size,
                                           overlay=True, protection=0), 960))
                assert json.loads(ws.recv(timeout=3)) == {'ack': i}
                time.sleep(.06)

        host.control, host.frames = catalogue, frames
        page = browser.new_page(viewport={'width': 390, 'height': 844}, is_mobile=True,
                                has_touch=True, color_scheme=theme, reduced_motion=reduced,
                                device_scale_factor=scale)
        errors = []
        page.on('pageerror', lambda error: errors.append(str(error)))
        page.set_default_timeout(4500)
        try:
            page.goto(host.url)
            choose(page, 'Terminal', 'fixture')
            expect(page.locator('#keyboard')).to_be_enabled()
            yield page, host
            assert not errors, errors
        finally:
            page.close()


def choose(page, name, target, *, open_picker=False):
    if open_picker:
        page.locator('#pick').tap()
    tile = page.locator(f'#choices .app-slide[aria-label^="{name}"]')
    tile.tap()
    expect(tile).to_have_attribute('aria-pressed', 'true')
    page.locator(f'#choices [data-target="{target}"]').tap()


def touch(page):
    cdp = page.context.new_cdp_session(page)

    def send(kind, *points):
        cdp.send('Input.dispatchTouchEvent', {'type': 'touch' + kind,
                 'touchPoints': [dict(x=x, y=y, id=i) for i, (x, y) in enumerate(points, 1)]})

    return send


def zoom_state(page):
    return page.evaluate("""()=>{
      const picture=document.querySelector('#plane'),path=document.querySelector('#pointer path');
      const tip=new DOMPoint(2,2).matrixTransform(path.getScreenCTM());
      const box=document.querySelector('#stage').getBoundingClientRect();
      return {scale:new DOMMatrix(getComputedStyle(picture).transform).a,
        tip:[tip.x,tip.y],frame:[box.left,box.top,box.right,box.bottom]};
    }""")


def wait_for_zoom(page, scale):
    page.wait_for_function("""scale=>{
      const plane=document.querySelector('#plane');
      return new DOMMatrix(getComputedStyle(plane).transform).a===scale;
    }""", arg=scale)


def focus(page, reduced=False):
    pad = page.locator('#trackpad')
    bounds = pad.bounding_box()
    x, y = bounds['x'] + 81, bounds['y'] + 124
    layout = pad.bounding_box()
    event = touch(page)
    event('Start', (x, y))
    event('Move', (x+29, y-12))
    before = zoom_state(page)
    if not reduced:
        page.wait_for_function("""()=>{
          const z=new DOMMatrix(getComputedStyle(document.querySelector('#plane')).transform).a;
          return z>1.08&&z<1.78;
        }""")
    expect(page.locator('#focusZoom')).to_be_visible()
    wait_for_zoom(page, 1.8)
    after = zoom_state(page)
    assert abs(after['tip'][0]-before['tip'][0]) < 1.5, (before, after)
    assert abs(after['tip'][1]-before['tip'][1]) < 1.5, (before, after)
    assert before['frame'] == after['frame'] and pad.bounding_box() == layout
    assert page.locator('#aim').count() == 0
    return event, x, y


def check_focus(browser):
    for reduced in ('no-preference', 'reduce'):
        with workspace(browser, reduced=reduced) as (page, host):
            event, x, y = focus(page, reduced == 'reduce')
            event('Move', (x+155, y+8))
            wait_for_zoom(page, 1)
            expect(page.locator('#focusZoom')).to_be_hidden()
            event('Move', (x+29, y-12))
            event('End')
            event, x, y = focus(page, reduced == 'reduce')
            event('End')
            wait_for_zoom(page, 1)
            expect(page.locator('#focusZoom')).to_be_hidden()

            def packets(kind):
                return [m for m in host.messages if m['type'] == kind]

            page.touchscreen.tap(x, y)
            page.touchscreen.tap(x, y)
            event('Start', (x, y))
            page.wait_for_timeout(475)
            event('End')
            page.wait_for_timeout(60)
            assert [m['value'] for m in packets('tap')] == ['left', 'left', 'right']
            pad = page.locator('#trackpad').bounding_box()
            right = pad['x'] + pad['width'] - 17
            event('Start', (right, y))
            event('Move', (right, y+42))
            event('End')
            page.wait_for_timeout(115)
            assert packets('wheel') and zoom_state(page)['scale'] == 1
            event('Start', (x, y), (x+55, y))
            event('Move', (x-20, y), (x+80, y))
            event('Move', (x-42, y), (x+104, y))
            event('End')
            assert zoom_state(page)['scale'] > 1.15
            expect(page.locator('#focusZoom')).to_be_hidden()
            print(f'{reduced}: precision anchor, return, click, right click, edge wheel and pinch passed', flush=True)


def switch_samples(page):
    return page.evaluate("""async()=>{
      const layer=document.querySelector('#switchMotion'),hand=layer.querySelector('.switch-hand');
      const slit=layer.querySelector('.switch-seam'),shadow=layer.querySelector('.switch-shadow');
      const shadowInk=shadow.querySelector('.switch-shadow-ink'),shadowHand=shadow.querySelector('.switch-shadow-hand');
      const icon=layer.querySelector('.switch-symbol'),stage=document.querySelector('#stage');
      const tray=document.querySelector('#filmstripTray'),source=tray.querySelector('.app-slide[aria-pressed="true"] .win-icon');
      const sourceAnimation=tray.getAnimations().find(a=>a.effect.getKeyframes()[0]['--switch-source-opacity']!==undefined);
      const cue=layer.getAnimations()[0],animations=[...layer.getAnimations({subtree:true}),sourceAnimation];
      const times=animations.map(a=>a.currentTime),samples={};
      const seam=tray.getBoundingClientRect().top,f=stage.getBoundingClientRect();
      const matrix=el=>new DOMMatrix(getComputedStyle(el).transform);
      // Sample exact moments on the active timeline, then restore playback.
      try {
        for(const animation of animations)animation.pause();
        for(const t of [0,.08,.14,.27,.34,.47,.54,.61,.67,.72,.75,.775,.9,.97]){
          for(const animation of animations){
            if(animation!==cue)animation.currentTime=t*animation.effect.getTiming().duration;
          }
          // Let the production wrist tracker consume the sampled compositor pose.
          await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));
          const h=matrix(hand),a=matrix(icon),box=icon.getBoundingClientRect();
          const slitBox=slit.getBoundingClientRect(),p=matrix(slit);
          samples[t]={handX:h.m41,handY:h.m42,iconX:a.m41,iconY:a.m42,
            iconTop:box.top,iconHeight:box.height,scaleY:Math.hypot(a.c,a.d),handScaleY:Math.hypot(h.c,h.d),
            opacity:Number(getComputedStyle(icon).opacity),originalOpacity:Number(getComputedStyle(source).opacity),
            handOpacity:Number(getComputedStyle(hand).opacity),seam,frameBottom:f.bottom,
            slitX:p.m41,slitWidth:slitBox.width,slitY:slitBox.top+slitBox.height/2,
            slitOpacity:Number(getComputedStyle(slit).opacity),shadowOpacity:Number(getComputedStyle(shadowInk).opacity),
            matchedShadow:getComputedStyle(hand).transform===getComputedStyle(shadowHand).transform};
        }
      } finally {
        animations.forEach((animation,i)=>{animation.currentTime=times[i];animation.play()});
      }
      return samples;
    }""")


def expect_switch_clean(page):
    expect(page.locator('#switchMotion')).to_be_hidden()
    expect(page.locator('.switch-seam')).to_have_attribute('hidden', '')
    expect(page.locator('.switch-shadow')).to_have_attribute('hidden', '')
    expect(page.locator('.switch-symbol')).to_be_empty()
    expect(page.locator('#choices .switch-source')).to_have_count(0)
    assert page.evaluate("""()=>{
      const layer=document.querySelector('#switchMotion'),plane=document.querySelector('#plane');
      return !layer.getAnimations({subtree:true}).length &&
        !layer.style.getPropertyValue('--wrist-seam') &&
        !layer.querySelector(':is(.switch-seam,.switch-shadow,.switch-shadow-hand)[style]') &&
        !plane.classList.contains('switch-concealed') && getComputedStyle(plane).clipPath==='none';
    }""")


def expect_hand_artwork(page, theme):
    path = page.locator('#switchHandArt path')
    expect(path).to_have_css('fill', 'rgb(0, 0, 0)')
    expect(path).to_have_css('stroke', 'rgb(213, 213, 213)' if theme == 'dark' else 'none')
    assert path.evaluate('(path)=>{const b=path.getBBox(); return b.width>118&&b.height>200}')
    expect(page.locator('.switch-shadow-hand')).to_have_css('filter', 'blur(2.6px)')
    expect(page.locator('.switch-shadow')).to_have_css('opacity', '0.67' if theme == 'dark' else '0.24')
    assert page.locator('.switch-shadow').evaluate("shadow=>getComputedStyle(shadow).clipPath.startsWith('inset(')")


def check_switch(browser):
    with workspace(browser) as (page, host):
        host.frame_delay = .28
        expect_switch_clean(page)
        choose(page, 'Browser', 'chrome', open_picker=True)
        expect(page.locator('#switchMotion')).to_be_visible()
        expect_hand_artwork(page, 'light')
        motion = switch_samples(page)
        assert motion['0.14']['handX'] - motion['0.27']['handX'] > 68, motion
        assert motion['0.47']['handX'] - motion['0.27']['handX'] > 145, motion
        assert motion['0.27']['handX'] == motion['0.34']['handX'], motion
        assert motion['0.47']['handX'] == motion['0.54']['handX'], motion
        attach, charge, fast, crossing = (motion[t] for t in ('0.61', '0.67', '0.72', '0.775'))
        for t in ('0.61', '0.67', '0.72', '0.75', '0.775'):
            pose = motion[t]
            assert abs(pose['handX']-pose['iconX']) < 1 and abs(pose['handY']-pose['iconY']) < 1, motion
            assert pose['opacity'] > .9 and pose['handOpacity'] > .9, motion
        assert charge['originalOpacity'] < .1 and crossing['originalOpacity'] < .1, motion
        assert 13 <= charge['iconY']-attach['iconY'] <= 15 and .91 < charge['scaleY'] < .93, motion
        assert .94 < charge['handScaleY'] < .96 and 1.04 < crossing['handScaleY'] < 1.06, motion
        assert charge['iconY']-fast['iconY'] > 56, motion  # More than 56 CSS px in the first 40 ms of the throw.
        assert crossing['iconTop'] < crossing['seam'] and crossing['handY'] < crossing['frameBottom'], motion
        assert motion['0.9']['handOpacity'] < .1 and motion['0.9']['iconY'] < crossing['iconY'], motion
        start, opening, left, right, peak, end = (
            motion[t] for t in ('0','0.08','0.27','0.47','0.75','0.97'))
        assert start['slitWidth'] == start['slitOpacity'] == start['shadowOpacity'] == 0, motion
        assert 0 < opening['slitWidth'] < left['slitWidth'], motion
        assert peak['slitWidth'] > left['slitWidth']*1.2 and peak['slitOpacity'] > left['slitOpacity'], motion
        assert right['slitX'] - left['slitX'] > 145 and abs(peak['slitY']-peak['seam']) < 1, motion
        assert all(abs(stop['slitX']-stop['handX']) < 2 for stop in (left,right)), motion
        assert charge['shadowOpacity'] > .9 and all(pose['matchedShadow'] for pose in motion.values()), motion
        assert fast['shadowOpacity'] == end['shadowOpacity'] == end['slitWidth'] == end['slitOpacity'] == 0, motion

        page.evaluate("""()=>{
          const layer=document.querySelector('#switchMotion'),tray=document.querySelector('#filmstripTray');
          const hand=layer.querySelector('.switch-hand').getAnimations()[0];
          const source=tray.getAnimations().find(a=>a.effect.getKeyframes()[0]['--switch-source-opacity']!==undefined);
          window.heldThrow=[...layer.getAnimations({subtree:true}),source];
          for(const animation of heldThrow){
            animation.pause();
            animation.currentTime=hand.effect.getTiming().duration*.67;
          }
        }""")
        browser_tile = page.locator('#choices .app-slide[aria-label^="Browser"]')
        notes_tile = page.locator('#choices .app-slide[aria-label^="Notes"]')
        original = browser_tile.locator('.win-icon')
        expect(original).to_have_css('opacity', '0')
        notes_tile.tap()
        expect(notes_tile).to_have_attribute('aria-pressed', 'true')
        expect(browser_tile).to_have_attribute('aria-pressed', 'false')
        expect(notes_tile.locator('.win-icon')).to_have_css('opacity', '1', timeout=800)
        expect(original).to_have_css('opacity', '0')
        expect(page.locator('.switch-symbol')).to_have_text('B')
        page.evaluate('()=>heldThrow.forEach(animation=>animation.play())')

        expect_switch_clean(page)
        expect(original).to_have_css('opacity', '1')
        expect(page.locator('#keyboard')).to_be_enabled()
        expect(page.locator('#cTargetName')).to_have_text('Browser')
        assert host.targets[-1] == 'chrome'

        choose(page, 'Notes', 'orca', open_picker=True)
        page.evaluate("""window.previousArtwork=document.querySelector('#switchMotion').getAnimations({subtree:true})""")
        choose(page, 'Terminal', 'fixture')
        assert page.evaluate("""previousArtwork.length>=6 &&
          previousArtwork.every(animation=>animation.playState==='idle') &&
          document.querySelector('.switch-hand').getAnimations().length===1 &&
          document.querySelector('.switch-shadow-hand').getAnimations().length===1""")
        expect_switch_clean(page)
        expect(page.locator('#keyboard')).to_be_enabled()
        expect(page.locator('#cTargetName')).to_have_text('Terminal')
        assert host.targets[-1] == 'fixture'
        print('hand, wrist tracking, peak glow, paper shadow, complete cleanup and rapid retarget passed', flush=True)
    with workspace(browser, theme='dark') as (page, host):
        choose(page, 'Browser', 'chrome', open_picker=True)
        expect(page.locator('#switchMotion')).to_be_visible()
        expect_hand_artwork(page, 'dark')
        expect(page.locator('.switch-seam-halo')).to_have_css('opacity', '0.58')
        expect_switch_clean(page)
    with workspace(browser, theme='dark', reduced='reduce') as (page, host):
        host.frame_delay = .18
        page.evaluate("""()=>{
          const plane=document.querySelector('#plane'),animate=plane.animate.bind(plane);
          window.pictureAnimations=[];
          plane.animate=(frames,options)=>{
            pictureAnimations.push({frames,duration:options.duration});
            return animate(frames,options);
          };
        }""")
        choose(page, 'Browser', 'chrome', open_picker=True)
        expect_switch_clean(page)
        expect(page.locator('#filmstripTray')).to_be_hidden()
        page.wait_for_function("()=>pictureAnimations.length===1")
        assert page.evaluate('()=>pictureAnimations') == [dict(duration=120, frames=[dict(opacity=0), dict(opacity=1)])]
        expect(page.locator('#keyboard')).to_be_enabled()
        assert host.targets[-1] == 'chrome'
        print('reduced motion uses only the matching window picture fade', flush=True)


def check_reduced_motion_mid_switch(browser):
    for during_reveal in (True, False):
        with workspace(browser) as (page, host):
            host.frame_delay = .18
            choose(page, 'Browser', 'chrome', open_picker=True)
            page.wait_for_function("""duringReveal=>{
              const plane=document.querySelector('#plane');
              const layer=document.querySelector('#switchMotion');
              const [hand]=layer.querySelector('.switch-hand').getAnimations();
              const [reveal]=plane.getAnimations();
              if(!hand)return false;
              if(duringReveal ? !reveal||getComputedStyle(plane).clipPath==='none'
                              : !plane.classList.contains('switch-concealed'))return false;

              // Hold the current frame so elapsed time cannot end either animation.
              const artwork=layer.getAnimations({subtree:true});
              for(const animation of artwork)animation.pause();
              reveal?.pause();
              window.interruptedSwitch={artwork,reveal};
              return true;
            }""", arg=during_reveal)
            page.emulate_media(reduced_motion='reduce')
            expect_switch_clean(page)
            state = page.evaluate("""()=>{
              const {artwork,reveal}=interruptedSwitch,plane=document.querySelector('#plane');
              const style=getComputedStyle(plane);
              return {artwork:artwork.map(animation=>animation.playState),reveal:reveal?.playState??null,
                activeReveals:plane.getAnimations().length,clip:style.clipPath,opacity:style.opacity};
            }""")
            assert len(state['artwork']) >= 5 and set(state['artwork']) == {'idle'}, state
            assert state['reveal'] == ('idle' if during_reveal else None), state
            assert state['activeReveals'] == 0 and state['clip'] == 'none' and state['opacity'] == '1', state
            expect(page.locator('#keyboard')).to_be_enabled()
    print('enabling reduced motion mid-switch cancels the hand and reveals the full picture immediately', flush=True)


if __name__ == '__main__':
    with browser_session(sys.argv[1]) as chrome:
        check_focus(chrome)
        check_switch(chrome)
        check_reduced_motion_mid_switch(chrome)
