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
from sync_mobile_assets import sync_public


@contextmanager
def workspace(browser, theme='light', reduced='no-preference', scale=1, *, enter=True, batch3=False):
    """Serve the ordinary remote page with synthetic windows and JPEG frames."""
    with fixture(True) as host:
        host.paths.resources = host.paths.data / 'resources'
        sync_public(host.paths.resources / 'remote-mobile')
        normal_control = host.control
        host.targets = []
        host.frame_delay = 0

        def catalogue(ws):
            host.control_socket = ws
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
            host.frame_socket = ws
            host.targets.append(target)
            time.sleep(host.frame_delay)
            dark = target == 'fixture'
            names = {'fixture': 'Terminal', 'chrome': 'Browser', 'orca': 'Notes'}
            background = '#1b2026' if dark else '#f4f6fa'
            ink = '#f0f4f8' if dark else '#202732'
            width, height = (800, 700) if batch3 and target == 'orca' else (960, 600)
            image = Image.new('RGB', (width, height), background)
            draw = ImageDraw.Draw(image)
            regular = ImageFont.truetype('consola.ttf', 26)
            small = ImageFont.truetype('consola.ttf', 21)
            draw.rectangle((0, 0, width, 53), fill='#313944' if dark else '#dce4f0')
            draw.text((24, 14), names.get(target, 'Desktop'), font=regular, fill=ink)
            draw.text((width-109, 14), '-  □  ×', font=regular, fill=ink)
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
                draw.rounded_rectangle((45, 93, width-49, 151), radius=18, fill='#e4ebf5')
                draw.text((69, 110), 'Local workspace  /  Preview', font=small, fill='#3c526b')
                draw.rounded_rectangle((45, 180, width-49, height-51), radius=16, fill='#ffffff', outline='#dce4f0', width=2)
                draw.text((80, 219), 'Workspace overview', font=regular, fill=ink)
                for i, line in enumerate(['Assets and source files', 'Preview is ready', 'Local connection available']):
                    draw.text((80, 297 + i * 60), line, font=small, fill='#3c526b')
            for i in range(1, 1000):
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
            if batch3:
                def fine_wheel(route):
                    response = route.fetch()
                    body = response.json()
                    if response.ok:
                        body.setdefault('capabilities', {})['fineWheel'] = True
                    route.fulfill(response=response, json=body)
                page.route('**/v2/session', fine_wheel)
            response = page.goto(host.url, wait_until='domcontentloaded')
            assert response and response.ok, f'Mobile document HTTP status: {response.status if response else "missing"}'
            page.locator('#switchMotion').wait_for(state='attached')
            page.evaluate("""()=>{
              const layer=document.querySelector('#switchMotion');
              window.firstHand=false;
              new MutationObserver(()=>window.firstHand ||= !layer.hidden).observe(layer,{attributeFilter:['hidden']});
            }""")
            if enter:
                choose(page, 'Terminal', 'fixture')
                expect(page.locator('#keyboard')).to_be_enabled()
                assert not page.evaluate('firstHand'), 'The landing selection played a hand animation'
                page.locator('#bar').evaluate('bar=>Promise.allSettled(bar.getAnimations().map(a=>a.finished))')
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
      return new DOMMatrix(getComputedStyle(plane).transform).a===scale&&
        (scale!==1||document.querySelector('#focusZoom').hidden);
    }""", arg=scale)


def focus(page, reduced=False):
    pad = page.locator('#trackpad')
    bounds = pad.bounding_box()
    x, y = bounds['x'] + 81, bounds['y'] + bounds['height']*.53
    layout = pad.bounding_box()
    stage_frame = zoom_state(page)['frame']
    event = touch(page)
    page.evaluate("""()=>{
      const path=document.querySelector('#pointer path');
      const tip=new DOMPoint(2,2).matrixTransform(path.getScreenCTM());
      window.precisionAnchor=[tip.x,tip.y];
    }""")
    event('Start', (x, y), (x+58, y))
    if not reduced:
        page.wait_for_function("""()=>{
          const z=new DOMMatrix(getComputedStyle(document.querySelector('#plane')).transform).a;
          return z>1.08&&z<1.78;
        }""")
    expect(page.locator('#focusZoom')).to_be_visible()
    wait_for_zoom(page, 2)
    after = zoom_state(page)
    anchor = page.evaluate('precisionAnchor')
    assert all(abs(current-original)<1.5 for current,original in zip(after['tip'],anchor)), (anchor, after)
    assert after['frame'] == stage_frame and pad.bounding_box() == layout
    assert page.locator('#aim').count() == 0
    return event, x, y


def check_focus(browser):
    for reduced in ('no-preference', 'reduce'):
        with workspace(browser, reduced=reduced) as (page, host):
            event, x, y = focus(page, reduced == 'reduce')
            expect(page.locator('#seamEyes')).to_have_attribute('data-expression', 'rest' if reduced=='reduce' else 'focus')
            if reduced!='reduce':
                page.wait_for_function("""()=>new DOMMatrix(getComputedStyle(
                  document.querySelector('.seam-eyes-expression')).transform).m22>1.1""")
                assert page.evaluate("""()=>{
                  const eye=document.querySelector('.seam-eyes-lids span').getBoundingClientRect();
                  const stage=document.querySelector('#stage').getBoundingClientRect();
                  const bar=document.querySelector('#bar').getBoundingClientRect();
                  return eye.top-stage.bottom>4&&bar.top-eye.bottom>4;
                }""")
            event('End')
            wait_for_zoom(page, 1)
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


def hold_next_switch(page):
    # Capture the new artwork before its release cue can dismiss the picker.
    page.evaluate("""()=>{
      const layer=document.querySelector('#switchMotion'),tray=document.querySelector('#filmstripTray');
      window.heldSwitch=null;
      const observer=new MutationObserver(()=>{
        if(layer.hidden)return;
        observer.disconnect();
        const artwork=layer.getAnimations({subtree:true});
        const source=tray.getAnimations().find(a=>a.effect.getKeyframes()[0]['--switch-source-opacity']!==undefined);
        const animations=[...artwork,source];
        for(const animation of animations){animation.pause();animation.currentTime=0}
        window.heldSwitch={artwork,animations};
      });
      observer.observe(layer,{attributeFilter:['hidden']});
    }""")


def switch_samples(page):
    return page.evaluate("""async()=>{
      const layer=document.querySelector('#switchMotion'),hand=layer.querySelector('.switch-hand');
      const wrist=hand.querySelector('path');
      const slit=layer.querySelector('.switch-seam'),shadow=layer.querySelector('.switch-shadow');
      const shadowInk=shadow.querySelector('.switch-shadow-ink'),shadowHand=shadow.querySelector('.switch-shadow-hand');
      const icon=layer.querySelector('.switch-symbol'),stage=document.querySelector('#stage');
      const tray=document.querySelector('#filmstripTray'),source=tray.querySelector('.app-slide[aria-pressed="true"] .win-icon');
      const cue=layer.getAnimations()[0],{animations}=heldSwitch;
      const times=animations.map(a=>a.currentTime),samples={};
      const seam=tray.getBoundingClientRect().top,f=stage.getBoundingClientRect();
      const matrix=el=>new DOMMatrix(getComputedStyle(el).transform);
      const pivot=el=>{
        const css=getComputedStyle(el),[x,y]=css.transformOrigin.split(' ').map(parseFloat);
        return [parseFloat(css.left)+x,parseFloat(css.top)+y];
      };
      // Sample exact moments without running the cue that dismisses the picker.
      try {
        for(const t of [0,.08,.14,.205,.27,.34,.395,.47,.54,.61,.67,.72,.75,.775,.9,.97]){
          for(const animation of animations){
            const {delay,duration}=animation.effect.getTiming();
            if(animation!==cue)animation.currentTime=delay+t*duration;
          }
          // Let the production wrist tracker consume the sampled compositor pose.
          await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));
          const h=matrix(hand),a=matrix(icon),box=icon.getBoundingClientRect();
          const [originX,originY]=pivot(hand),[iconOriginX,iconOriginY]=pivot(icon);
          const slitBox=slit.getBoundingClientRect();
          const wristAtSeam=wrist.isPointInFill(new DOMPoint(slitBox.left+slitBox.width/2,seam)
            .matrixTransform(wrist.getScreenCTM().inverse()));
          samples[t]={handX:originX+h.m41,handY:originY+h.m42,
            tilt:Math.atan2(h.b,h.a)*180/Math.PI,iconX:iconOriginX+a.m41,iconY:iconOriginY+a.m42,
            iconTop:box.top,iconHeight:box.height,scaleY:Math.hypot(a.c,a.d),handScaleY:Math.hypot(h.c,h.d),
            opacity:Number(getComputedStyle(icon).opacity),originalOpacity:Number(getComputedStyle(source).opacity),
            handOpacity:Number(getComputedStyle(hand).opacity),seam,frameBottom:f.bottom,
            slitX:slitBox.left+slitBox.width/2,slitWidth:slitBox.width,slitY:slitBox.top+slitBox.height/2,
            slitOpacity:Number(getComputedStyle(slit).opacity),shadowOpacity:Number(getComputedStyle(shadowInk).opacity),
            wristAtSeam,
            matchedShadow:getComputedStyle(hand).transform===getComputedStyle(shadowHand).transform};
        }
      } finally {
        animations.forEach((animation,i)=>{animation.currentTime=times[i]});
      }
      return samples;
    }""")


def expect_switch_clean(page):
    expect(page.locator('#switchMotion')).to_be_hidden()
    expect(page.locator('#switchStill')).to_be_hidden()
    expect(page.locator('.switch-seam')).to_have_attribute('hidden', '')
    expect(page.locator('.switch-shadow')).to_have_attribute('hidden', '')
    expect(page.locator('.switch-symbol')).to_be_empty()
    expect(page.locator('#choices .switch-source')).to_have_count(0)
    expect(page.locator('#split.switch-retreat')).to_have_count(0)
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
    assert path.evaluate("""()=>{
      const hand=document.querySelector('.switch-hand'),slit=document.querySelector('.switch-seam');
      const width=parseFloat(getComputedStyle(hand).width);
      const original=Math.min(106,Math.max(72,parseFloat(document.querySelector('.switch-symbol').style.width)*1.6));
      const halo=slit.querySelector('.switch-seam-halo');
      const slitWidth=parseFloat(slit.style.width);
      const haloWidthRatio=halo.rx.baseVal.value*slitWidth/(39*78);
      return Math.abs(width/original-.77)<.01&&Math.abs(slitWidth/width-.85)<.01&&
        haloWidthRatio>.48&&haloWidthRatio<.62&&Math.abs(halo.ry.baseVal.value/7-.54)<.01&&
        slit.getAttribute('preserveAspectRatio')==='none';
    }""")
    expect(page.locator('.switch-seam-halo')).to_have_css('opacity', '0.32' if theme == 'dark' else '0.22')
    expect(page.locator('.switch-shadow-hand')).to_have_css('filter', 'blur(2.6px)')
    expect(page.locator('.switch-shadow')).to_have_css('opacity', '0.67' if theme == 'dark' else '0.24')
    assert page.locator('.switch-shadow').evaluate("shadow=>getComputedStyle(shadow).clipPath.startsWith('inset(')")


def grip_style(page, theme):
    grip=page.locator('#split')
    color='rgb(207, 207, 207)' if theme=='dark' else 'rgb(26, 26, 26)'
    assert grip.evaluate("""(grip,color)=>{
      return [grip,document.querySelector('#filmstripTray .sh-handle')].every(node=>{
        const s=getComputedStyle(node,'::before');
        return s.width==='28px'&&s.height==='4px'&&s.borderRadius==='999px'&&s.backgroundColor===color;
      });
    }""",color)
    expect_grip_opacity(page,'1')


def expect_grip_opacity(page,value):
    page.wait_for_function("value=>getComputedStyle(document.querySelector('#split'),'::before').opacity===value",arg=value)


def check_switch(browser):
    with workspace(browser) as (page, host):
        host.frame_delay = .28
        expect_switch_clean(page)
        grip_style(page,'light')
        hold_next_switch(page)
        choose(page, 'Browser', 'chrome', open_picker=True)
        page.wait_for_function('()=>heldSwitch')
        expect(page.locator('#switchMotion')).to_be_visible()
        assert 1320 <= page.locator('.switch-hand').evaluate('h=>h.getAnimations()[0].effect.getTiming().duration') <= 1400
        expect_hand_artwork(page, 'light')
        expect_grip_opacity(page,'0')
        page.wait_for_function("""()=>getComputedStyle(document.querySelector('#filmstripTray .sh-handle'),
          '::before').opacity==='0'""")
        motion = switch_samples(page)
        assert motion['0.27']['tilt'] * motion['0.47']['tilt'] < 0, motion
        assert abs(motion['0.47']['tilt']-motion['0.27']['tilt']) > 8, motion
        assert abs(motion['0.27']['handX']-motion['0.34']['handX']) < 1, motion
        assert abs(motion['0.47']['handX']-motion['0.54']['handX']) < 1, motion
        attach, charge, fast, crossing = (motion[t] for t in ('0.61', '0.67', '0.72', '0.775'))
        assert abs(attach['iconX']-motion['0']['iconX']) < 1, motion
        for t in ('0.61', '0.67', '0.72', '0.75', '0.775'):
            pose = motion[t]
            assert abs(pose['handX']-pose['iconX']) < 1 and abs(pose['handY']-pose['iconY']) < 1, motion
            assert pose['opacity'] > .9 and pose['handOpacity'] > .9, motion
        assert charge['originalOpacity'] < .1 and crossing['originalOpacity'] < .1, motion
        assert 13 <= charge['iconY']-attach['iconY'] <= 15 and .91 < charge['scaleY'] < .93, motion
        assert .94 < charge['handScaleY'] < .96 and 1.04 < crossing['handScaleY'] < 1.06, motion
        assert charge['iconY']-fast['iconY'] > 56, motion  # First 54 ms of the throw.
        assert crossing['iconTop'] < crossing['seam'] and crossing['handY'] < crossing['frameBottom'], motion
        assert motion['0.9']['handOpacity'] < .1 and motion['0.9']['iconY'] < crossing['iconY'], motion
        start, opening, left, right, peak, end = (
            motion[t] for t in ('0','0.08','0.27','0.47','0.75','0.97'))
        assert start['slitWidth'] == start['slitOpacity'] == start['shadowOpacity'] == 0, motion
        assert 0 < opening['slitWidth'] < left['slitWidth'], motion
        assert peak['slitWidth'] > left['slitWidth']*1.2 and peak['slitOpacity'] > left['slitOpacity'], motion
        slit_x = [pose['slitX'] for pose in motion.values()]
        assert max(slit_x)-min(slit_x) <= 6 and abs(peak['slitY']-peak['seam']) < 1, motion
        assert all(pose['wristAtSeam'] for pose in (left,right,attach,charge,motion['0.205'],motion['0.395'])), motion
        assert charge['shadowOpacity'] > .9 and all(pose['matchedShadow'] for pose in motion.values()), motion
        assert fast['shadowOpacity'] == end['shadowOpacity'] == end['slitWidth'] == end['slitOpacity'] == 0, motion

        page.evaluate("""()=>{
          const hand=document.querySelector('.switch-hand').getAnimations()[0];
          const elapsed=hand.effect.getTiming().duration*.67;
          for(const animation of heldSwitch.animations){
            animation.currentTime=animation.effect.getTiming().delay+elapsed;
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
        page.evaluate('()=>heldSwitch.animations.forEach(animation=>animation.play())')

        expect_switch_clean(page)
        expect_grip_opacity(page,'1')
        expect(original).to_have_css('opacity', '1')
        expect(page.locator('#keyboard')).to_be_enabled()
        expect(page.locator('#cTargetName')).to_have_text('Browser')
        assert host.targets[-1] == 'chrome'

        hold_next_switch(page)
        choose(page, 'Notes', 'orca', open_picker=True)
        page.wait_for_function('()=>heldSwitch')
        expect(page.locator('#filmstripTray.is-shown:not([inert])')).to_be_visible()
        page.evaluate('()=>{window.previousArtwork=heldSwitch.artwork}')
        hold_next_switch(page)
        choose(page, 'Terminal', 'fixture')
        page.wait_for_function('()=>heldSwitch')
        assert page.evaluate("""previousArtwork.length>=6 &&
          previousArtwork.every(animation=>animation.playState==='idle') &&
          document.querySelector('.switch-hand').getAnimations().length===1 &&
          document.querySelector('.switch-shadow-hand').getAnimations().length===1""")
        expect(page.locator('#seamEyes')).to_have_css('opacity', '1')
        page.evaluate('()=>heldSwitch.animations.forEach(animation=>animation.play())')
        expect_switch_clean(page)
        expect(page.locator('#seamEyes')).to_have_css('opacity', '1')
        expect(page.locator('#keyboard')).to_be_enabled()
        expect(page.locator('#cTargetName')).to_have_text('Terminal')
        assert host.targets[-1] == 'fixture'
        print('hand, wrist tracking, peak glow, paper shadow, complete cleanup and rapid retarget passed', flush=True)
    with workspace(browser, theme='dark') as (page, host):
        grip_style(page,'dark')
        choose(page, 'Browser', 'chrome', open_picker=True)
        expect(page.locator('#switchMotion')).to_be_visible()
        expect_hand_artwork(page, 'dark')
        expect_grip_opacity(page,'0')
        expect_switch_clean(page)
        expect_grip_opacity(page,'1')
    with workspace(browser, theme='dark', reduced='reduce') as (page, host):
        host.frame_delay = .38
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
        expect(page.locator('#seamEyes')).to_have_css('opacity', '1')
        expect(page.locator('#filmstripTray')).to_be_hidden()
        assert page.evaluate('()=>pictureAnimations') == []
        expect(page.locator('#keyboard')).to_be_enabled()
        expect(page.locator('#seamEyes')).to_have_css('opacity', '1')
        assert page.locator('#seamEyes').evaluate('eyes=>eyes.getAnimations({subtree:true}).length===0')
        expect(page.locator('.seam-stars')).to_have_css('display','none')
        assert host.targets[-1] == 'chrome'
        print('reduced motion presents the next ready picture immediately', flush=True)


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
                              : !plane.classList.contains('switch-concealed')||document.querySelector('#plane canvas').hidden)return false;

              // Hold the current frame so elapsed time cannot end either animation.
              const artwork=layer.getAnimations({subtree:true});
              for(const animation of artwork)animation.pause();
              reveal?.pause();
              window.interruptedSwitch={artwork,reveal};
              return true;
            }""", arg=during_reveal)
            page.emulate_media(reduced_motion='reduce')
            expect_switch_clean(page)
            expect_grip_opacity(page,'1')
            expect(page.locator('#seamEyes')).to_have_css('opacity', '1')
            assert page.locator('#seamEyes').evaluate('eyes=>eyes.getAnimations({subtree:true}).length===0')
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


def expect_decorations_hidden(page):
    for ornament in ('#seamScenery', '#seamEyes'):
        node = page.locator(ornament)
        expect(node).to_be_hidden()
        assert node.evaluate('node=>node.getAnimations({subtree:true}).length===0')


def seam_geometry(page, wide=False):
    page.wait_for_function("""wide=>{
      const rect=id=>document.getElementById(id).getBoundingClientRect();
      const stage=rect('stage'),bar=rect('bar'),eyes=rect('seamEyes'),grip=rect('split');
      const [first,second]=document.querySelectorAll('#seamEyes span');
      const a=first.getBoundingClientRect(),b=second.getBoundingClientRect();
      const gap=wide?bar.left-stage.right:bar.top-stage.bottom;
      if(wide){
        return Math.abs(gap-24)<.2&&Math.abs(eyes.left+eyes.right-stage.right-bar.left)<.3&&
          Math.abs(eyes.left+eyes.right-grip.left-grip.right)<.3&&
          Math.abs(eyes.top+eyes.height/2-grip.top+7)<.2&&b.left-a.right>5&&
          Math.abs(parseFloat(getComputedStyle(first).width)-4.8)<.1&&
          Math.abs(a.top-b.top)<.1&&a.left-stage.right>3&&bar.left-b.right>3&&a.bottom<grip.top;
      }
      return gap>=24&&gap<=28&&Math.abs(eyes.top+eyes.bottom-stage.bottom-bar.top)<.3&&
        Math.abs(eyes.left+eyes.right-grip.left-grip.right)<.3&&a.top-stage.bottom>6.5&&bar.top-a.bottom>6.5;
    }""", arg=wide)


def tap_seam_eyes(page):
    eyes=page.locator('#seamEyes')
    box=eyes.bounding_box()
    eyes.evaluate("""eyes=>{
      window.seamEyeTapped=false;
      const observer=new MutationObserver(()=>{
        if(!eyes.classList.contains('is-shy'))return;
        window.seamEyeTapped=true;
        observer.disconnect();
      });
      observer.observe(eyes,{attributeFilter:['class']});
    }""")
    page.touchscreen.tap(box['x']+box['width']/2,box['y']+box['height']/2)
    page.wait_for_function('()=>seamEyeTapped')


def check_seam_eyes(browser):
    with workspace(browser) as (page, host):
        eyes=page.locator('#seamEyes')
        expect(eyes).to_have_css('opacity', '1')
        expect(eyes).to_have_attribute('aria-hidden', 'true')
        expect(eyes).to_have_css('pointer-events', 'none')
        seam_geometry(page)
        assert eyes.evaluate("""eyes=>{
          const stage=document.querySelector('.stage').getBoundingClientRect();
          const bar=document.querySelector('#bar').getBoundingClientRect();
          const grip=document.querySelector('#split').getBoundingClientRect();
          const [a,b]=[...eyes.querySelectorAll('span')].map(eye=>eye.getBoundingClientRect());
          const gap=bar.top-stage.bottom;
          return a.top>=stage.bottom && a.bottom<=bar.top &&
            Math.abs((a.top+a.bottom)-(stage.bottom+bar.top))<.5 &&
            Math.abs(a.left+b.right-grip.left-grip.right)<.5 &&
            a.height>=9 && a.height<=gap*.58 && a.width>=6.5 && a.width<=7.5 &&
            b.left-a.right>=9 && b.left-a.right<=10 &&
            getComputedStyle(document.querySelector('#screen')).backgroundColor==='rgb(10, 10, 10)';
        }""")
        expect(eyes.locator('span').first).to_have_css('background-color', 'rgb(242, 242, 242)')
        assert page.evaluate("""()=>{
          const scene=document.querySelector('#seamScenery'),clip=scene.querySelector('clipPath path');
          const stars=[...scene.querySelectorAll('circle')],gap=+getComputedStyle(document.querySelector('#bar'))
            .getPropertyValue('--eyes-gap').slice(0,-2);
          const center=scene.viewBox.baseVal.width/2;
          const radius=scene.viewBox.baseVal.height-gap;
          return stars.length===6&&stars.every(star=>{
            const {x,y}=new DOMPoint(star.cx.baseVal.value,star.cy.baseVal.value);
            return y>gap&&(x<radius||x>center*2-radius)&&clip.isPointInFill(new DOMPoint(x,y));
          }) &&
            clip.isPointInFill(new DOMPoint(center,gap/2)) &&
            !clip.isPointInFill(new DOMPoint(center,-.1))&&!clip.isPointInFill(new DOMPoint(center,gap+.1));
        }""")
        pad=page.locator('#trackpad').bounding_box()
        event=touch(page)
        x,y=pad['x']+pad['width']*.70,pad['y']+pad['height']*.38
        event('Start',(x,y))
        event('Move',(x+30,y+8))
        event('End')
        offset="""()=>{
          const eye=document.querySelector('.seam-eyes-gaze');
          return new DOMMatrix(getComputedStyle(eye).transform).m41;
        }"""
        page.wait_for_function(f'()=>({offset})()>2')
        assert 2 < page.evaluate(offset) <= 4.51
        page.wait_for_function(f'()=>({offset})()===0', timeout=3000)
        page.wait_for_function("""()=>document.querySelector('.seam-eyes-lids').getAnimations()
          .some(a=>a.effect.getTiming().duration===160)""",timeout=7000)

        event('Start',(x,y))
        expect(page.locator('#secondaryHint.show')).to_have_count(1)
        expect(eyes).to_have_attribute('data-expression', 'squint')
        page.wait_for_function("""()=>new DOMMatrix(getComputedStyle(
          document.querySelector('.seam-eyes-expression')).transform).m22<.65""")
        event('Move',(x+16,y+9))
        expect(page.locator('#trackpad.drag-on')).to_have_count(1)
        expect(page.locator('#secondaryHint.show')).to_have_count(0)
        expect(eyes).to_have_attribute('data-expression', 'squint')
        event('End')
        expect(eyes).to_have_attribute('data-expression', 'rest')

        page.locator('#stateCard').evaluate('card=>card.hidden=false')
        expect(eyes).to_have_attribute('data-expression', 'waiting')
        gaze = eyes.locator('.seam-eyes-gaze')
        expect(gaze).to_have_css('animation-name', 'seam-search')
        page.wait_for_function(f'()=>({offset})()<-2', timeout=3500)
        page.wait_for_function(f'()=>({offset})()>2', timeout=3500)
        page.locator('#stateCard').evaluate('card=>card.hidden=true')
        expect(eyes).to_have_attribute('data-expression', 'rest')
        page.wait_for_function("""()=>document.querySelector('.seam-eyes-lids').getAnimations()
          .some(a=>a.effect.getTiming().duration===336)""",timeout=1500)

        bounds=eyes.bounding_box()
        event('Start',(bounds['x']+bounds['width']/2,bounds['y']+bounds['height']/2))
        event('End')
        page.wait_for_function("()=>document.querySelector('#seamEyes').classList.contains('is-shy')")
        expect(eyes).to_have_css('opacity', '0')
        expect(eyes).to_have_css('opacity', '1')

        grip=page.locator('#split').bounding_box()
        gx,gy=grip['x']+grip['width']/2,grip['y']+grip['height']/2
        page.mouse.move(gx,gy)
        page.mouse.down()
        page.mouse.move(gx,gy-45,steps=4)
        expect(eyes).to_have_attribute('data-expression', 'squeeze')
        page.wait_for_function("""()=>new DOMMatrix(getComputedStyle(
          document.querySelector('.seam-eyes-expression')).transform).m22<.88""")
        page.mouse.up()
        assert int(page.locator('#split').get_attribute('aria-valuenow'))<100
        page.locator('#split').press('End')
        expect(eyes).to_have_css('opacity', '1')

        page.locator('#screen').evaluate('screen=>screen.requestFullscreen()')
        expect_decorations_hidden(page)
        page.evaluate('()=>document.exitFullscreen()')
        expect(eyes).to_have_css('opacity', '1')
        page.locator('#screen').evaluate("screen=>screen.classList.add('immersive')")
        expect_decorations_hidden(page)
        page.locator('#screen').evaluate("screen=>screen.classList.remove('immersive')")
        expect(eyes).to_have_css('opacity', '1')
        page.set_viewport_size({'width':390,'height':920})
        stage=page.locator('#stage')
        stage.evaluate("stage=>stage.style.setProperty('--frame-aspect','.40')")
        seam_geometry(page)
        assert stage.bounding_box()['width']<280
        stage.evaluate("stage=>stage.style.removeProperty('--frame-aspect')")
        page.set_viewport_size({'width':390,'height':480})
        expect(eyes).to_have_css('opacity', '0')
        assert page.evaluate("""()=>document.querySelector('#bar').getBoundingClientRect().top-
          document.querySelector('.stage').getBoundingClientRect().bottom<14""")
        expect_decorations_hidden(page)
        page.set_viewport_size({'width':390,'height':844})
        expect(eyes).to_have_css('opacity', '1')
        expect(page.locator('#seamScenery')).to_be_visible()

        expect(eyes).to_have_attribute('data-expression', 'sleep', timeout=27500)
        expect(eyes.locator('.seam-eyes-expression')).to_have_css('animation-name','seam-breathe')
        expect_grip_opacity(page,'1')
        page.wait_for_function("()=>getComputedStyle(document.querySelector('.seam-eyes-lids span'),'::after').opacity>.5")
        event('Start',(x,y))
        expect(eyes).to_have_attribute('data-expression','rest')
        expect_grip_opacity(page,'1')
        event('End')

        # Watch production frames without seeking the retreat or the hand animation.
        page.evaluate("""()=>{
          const layer=document.querySelector('#switchMotion'),eyes=document.querySelector('#seamEyes');
          window.eyeSwitch={frames:[],end:null,restored:null};
          function sample(now){
            const hand=layer.querySelector('.switch-hand'),slit=layer.querySelector('.switch-seam');
            const [sweep]=hand.getAnimations();
            if(sweep){
              eyeSwitch.frames.push({t:sweep.currentTime,delay:sweep.effect.getTiming().delay,
                gaze:new DOMMatrix(getComputedStyle(eyes.querySelector('.seam-eyes-gaze')).transform).m41,
                side:Math.sign(hand.getBoundingClientRect().x-eyes.getBoundingClientRect().x),
                eye:Number(getComputedStyle(eyes).opacity),hand:Number(getComputedStyle(hand).opacity),
                slit:Number(getComputedStyle(slit).opacity)});
            }else if(eyeSwitch.frames.length){
              eyeSwitch.end??=now;
              if(!eyes.classList.contains('is-glancing')){eyeSwitch.restored=now;return}
            }
            requestAnimationFrame(sample);
          }
          requestAnimationFrame(sample);
        }""")
        choose(page,'Browser','chrome',open_picker=True)
        page.wait_for_function('()=>eyeSwitch.restored!==null')
        state=page.evaluate('eyeSwitch')
        assert 0 <= state['restored']-state['end'] < 100, state
        frames=state['frames']
        assert any(frame['delay'] >= 150 and frame['eye'] > .94 and frame['gaze']*frame['side'] > 1 for frame in frames), frames[:12]
        active=[sample for sample in frames if sample['hand']>.03 or sample['slit']>.03]
        assert active and all(sample['eye']>.94 for sample in active), active[:10]
        page.wait_for_function("""()=>document.querySelector('.seam-eyes-lids').getAnimations()
          .some(a=>a.effect.getTiming().duration===160)""",timeout=1100)

        choose(page,'Notes','orca',open_picker=True)
        expect(eyes).to_have_css('opacity', '1')
        page.locator('#pick').tap()
        expect_switch_clean(page)
        expect(eyes).to_have_css('opacity', '1')
        print('eye expressions, clipped stars and rim, easter egg, split response and switch sequence passed',flush=True)


def check_split_toggle(browser):
    with workspace(browser) as (page, host):
        grip=page.locator('#split')
        stage=page.locator('#stage')

        def center():
            box=grip.bounding_box()
            return box['x']+box['width']/2,box['y']+box['height']/2

        expect(grip).to_have_attribute('aria-valuenow','84')
        normal=stage.bounding_box()['height']
        page.locator('#work').evaluate("""work=>{
          window.frameScaleSettled=false;
          function settled(event){
            if(event.target!==work||event.propertyName!=='--frame-scale')return;
            window.frameScaleSettled=true;
            work.removeEventListener('transitionend',settled);
          }
          work.addEventListener('transitionend',settled);
        }""")
        page.mouse.dblclick(*center())
        expect(grip).to_have_attribute('aria-valuenow','100')
        page.wait_for_function('()=>frameScaleSettled')
        assert page.locator('#work').evaluate("work=>getComputedStyle(work).getPropertyValue('--frame-scale')") == '1'
        assert stage.bounding_box()['height']>normal*1.17

        # A real touch pair works without the browser's native dblclick gesture.
        x,y=center()
        page.touchscreen.tap(x,y)
        expect(grip).to_have_attribute('aria-valuenow','100')
        page.touchscreen.tap(x,y)
        expect(grip).to_have_attribute('aria-valuenow','84')
        page.wait_for_function("()=>getComputedStyle(document.querySelector('#work')).getPropertyValue('--frame-scale')==='0.84'")
        assert abs(stage.bounding_box()['height']-normal)<1
        seam_geometry(page)
        assert stage.bounding_box()['width']<.9*390

        x,y=center()
        page.mouse.move(x,y)
        page.mouse.down()
        expect_grip_opacity(page,'1')
        page.mouse.move(x,y-31,steps=4)
        seam_geometry(page)
        page.mouse.up()
        adjusted=int(grip.get_attribute('aria-valuenow'))
        assert adjusted<84
        page.mouse.click(*center())
        expect(grip).to_have_attribute('aria-valuenow',str(adjusted))
        expect(page.locator('#seamEyes.is-shy')).to_have_count(0)

        x,y=center()
        event=touch(page)
        event('Start',(x,y))
        event('Move',(x,y+22))
        event('End')
        assert int(grip.get_attribute('aria-valuenow'))>adjusted

        tap_seam_eyes(page)
        expect(page.locator('#seamEyes')).to_have_css('opacity','1')
        print('mouse double-click, touch double-tap, independent split drags and eye tap passed',flush=True)


def check_landscape_eyes(browser):
    with workspace(browser, theme='dark') as (page, host):
        page.set_viewport_size({'width':844,'height':390})
        eyes=page.locator('#seamEyes')
        grip=page.locator('#split')
        expect(grip).to_have_attribute('aria-orientation','vertical')
        expect(eyes).to_have_css('opacity','1')
        expect_grip_opacity(page,'1')
        seam_geometry(page,wide=True)
        page.wait_for_function("""()=>{
          const grip=document.querySelector('#split');
          const style=getComputedStyle(grip,'::before');
          return style.width==='4px'&&style.height==='28px'&&style.backgroundColor==='rgb(207, 207, 207)';
        }""")
        start=eyes.bounding_box()['x']
        grip.dblclick()
        expect(grip).to_have_attribute('aria-valuenow','100')
        page.wait_for_function("x=>document.querySelector('#seamEyes').getBoundingClientRect().x>x+50",arg=start)
        seam_geometry(page,wide=True)
        box=grip.bounding_box()
        x,y=box['x']+box['width']/2,box['y']+box['height']/2
        page.mouse.move(x,y)
        page.mouse.down()
        page.mouse.move(x-57,y,steps=5)
        expect(eyes).to_have_attribute('data-expression','squeeze')
        seam_geometry(page,wide=True)
        page.mouse.up()
        seam_geometry(page,wide=True)
        assert int(grip.get_attribute('aria-valuenow'))<100

        pad=page.locator('#trackpad').bounding_box()
        x,y=pad['x']+pad['width']*.82,pad['y']+pad['height']*.55
        page.mouse.move(x,y)
        page.wait_for_function("""()=>new DOMMatrix(getComputedStyle(
          document.querySelector('.seam-eyes-gaze')).transform).m41>1""")
        event,x,y=focus(page)
        expect(eyes).to_have_attribute('data-expression','focus')
        event('End')
        wait_for_zoom(page,1)
        event('Start',(x,y))
        expect(eyes).to_have_attribute('data-expression','squint')
        event('End')

        tap_seam_eyes(page)
        expect(eyes).to_have_attribute('data-expression','sleep',timeout=28000)
        expect_grip_opacity(page,'1')
        page.mouse.move(x+10,y+10)
        expect(eyes).to_have_attribute('data-expression','rest')
        expect_grip_opacity(page,'1')

        choose(page,'Browser','chrome',open_picker=True)
        expect(page.locator('#switchMotion')).to_be_visible()
        expect(eyes).to_have_css('opacity','1')
        expect_grip_opacity(page,'0')
        expect_switch_clean(page)
        expect(eyes).to_have_css('opacity','1')
        expect_grip_opacity(page,'1')
        seam_geometry(page,wide=True)

        page.locator('#work').evaluate("work=>work.style.setProperty('--side-gap','17px')")
        expect_decorations_hidden(page)
        page.locator('#work').evaluate("work=>work.style.removeProperty('--side-gap')")
        expect(eyes).to_have_css('opacity','1')
        seam_geometry(page,wide=True)
        print('landscape seam geometry, drag, gaze, focus, sleep, switch and narrow-gap guard passed',flush=True)


def check_disconnection_landing(browser):
    with workspace(browser) as (page, host):
        host.control_socket.close()
        expect(page.locator('#screen.landing')).to_have_count(1)
        expect_decorations_hidden(page)
        expect(page.locator('#home.live')).to_have_count(1)
        expect(page.locator('#screen.landing')).to_have_count(1)
        expect(page.locator('#seamEyes')).to_be_hidden()
        print('actual control reconnect respects the landing visibility guard',flush=True)


def check_media_reconnect(browser, wide=False):
    with workspace(browser) as (page, host):
        if wide:
            page.set_viewport_size({'width':844,'height':390})
            seam_geometry(page,wide=True)
        eyes = page.locator('#seamEyes')
        expect(eyes).to_have_attribute('data-expression', 'rest')
        page.evaluate("""()=>{
          const lids=document.querySelector('.seam-eyes-lids');
          window.reconnectBlink=false;
          function sample(){
            if(lids.getAnimations().some(a=>a.effect.getTiming().duration===336)){
              window.reconnectBlink=true;
            }else requestAnimationFrame(sample);
          }
          requestAnimationFrame(sample);
        }""")
        host.frame_delay = 1.4
        with page.expect_websocket(lambda ws: '/v2/frames' in ws.url):
            host.frame_socket.close()
        page.wait_for_function("""()=>!document.querySelector('#screen').classList.contains('landing')&&
          document.querySelector('#plane canvas').hidden""", timeout=1200)
        expect(eyes).to_have_attribute('data-expression', 'reconnecting', timeout=1000)
        expect(eyes).to_have_css('opacity', '1', timeout=1000)
        expect(eyes.locator('.seam-eyes-gaze')).to_have_css('animation-name', 'seam-search', timeout=1000)
        expect(page.locator('#plane canvas')).to_be_hidden(timeout=500)
        expect(page.locator('#plane canvas')).to_be_visible()
        expect(eyes).to_have_attribute('data-expression', 'rest')
        page.wait_for_function('()=>reconnectBlink',timeout=1500)
        expect(page.locator('#keyboard')).to_be_enabled()
        assert host.targets == ['fixture', 'fixture']
        print(f'{"landscape" if wide else "portrait"} media reconnect searches until the fresh frame and then blinks twice',flush=True)


if __name__ == '__main__':
    with browser_session(sys.argv[1]) as chrome:
        check_focus(chrome)
        check_switch(chrome)
        check_reduced_motion_mid_switch(chrome)
        check_split_toggle(chrome)
        check_seam_eyes(chrome)
        check_landscape_eyes(chrome)
        check_media_reconnect(chrome)
        check_media_reconnect(chrome,wide=True)
        check_disconnection_landing(chrome)
