"""Exercise production mobile assets over loopback using trusted Chrome touch."""
from contextlib import contextmanager
import json
from pathlib import Path
import sys
import time

from PIL import Image, ImageDraw, ImageFont
from playwright.sync_api import expect

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools'))
from character_probe import hold_next_switch, seek, ink, probe_route
from browser_session import browser_session
from build_mobile_harness import fixture
from build_mobile_harness import packet
from sync_mobile_assets import sync_public


@contextmanager
def workspace(browser, theme='light', reduced='no-preference', scale=2, *, enter=True, batch3=False):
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
            for i in range(1, 3000):
                ws.send(packet(image, dict(epoch=target, frameId=i, size=image.size,
                                           overlay=True, protection=0), 960))
                assert json.loads(ws.recv(timeout=3)) == {'ack': i}
                time.sleep(.06)

        host.control, host.frames = catalogue, frames
        page = browser.new_page(viewport={'width': 390, 'height': 844}, is_mobile=True,
                                has_touch=True, color_scheme=theme, reduced_motion=reduced,
                                device_scale_factor=scale)
        page.route('**/surface.js?*', probe_route)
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
                assert page.evaluate('firstHand') == (reduced!='reduce')
                expect(page.locator('#switchMotion')).to_be_hidden()
                page.locator('#bar').evaluate('bar=>Promise.allSettled(bar.getAnimations().map(a=>a.finished))')
            yield page, host
            assert not errors, errors
        finally:
            page.close()


def choose(page, name, target, *, open_picker=False):
    if open_picker:
        page.locator('#pick').tap()
    tile = page.locator(f'#choices .app-slide[aria-label^="{name}"]')
    if tile.get_attribute('aria-pressed')!='true':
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
        (scale!==1||!document.querySelector('#focusZoom'));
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


def expect_switch_clean(page):
    expect(page.locator('#switchMotion')).to_be_hidden()
    expect(page.locator('#switchStill')).to_be_hidden()
    expect(page.locator('#characterHands')).to_be_hidden()
    expect(page.locator('.switch-symbol')).to_be_empty()
    expect(page.locator('#choices .switch-source')).to_have_count(0)
    assert page.evaluate("""()=>!document.querySelector('#plane').classList.contains('switch-concealed') &&
        getComputedStyle(document.querySelector('#plane')).clipPath==='none' &&
        !document.querySelector('#filmstripTray').hasAttribute('data-switch-source')""")


def grip_style(page, theme):
    grip=page.locator('#split')
    color='rgb(242, 242, 245)' if theme=='dark' else 'rgb(22, 22, 24)'
    assert grip.evaluate("""(grip,color)=>{
      return [grip,document.querySelector('#filmstripTray .sh-handle')].every(node=>{
        if(node===grip){
          const path=getComputedStyle(node.querySelector('#seamMouth path'));
          return path.stroke===color&&path.strokeWidth==='4px'&&path.strokeLinecap==='round';
        }
        const s=getComputedStyle(node,'::before');
        return s.width==='23px'&&s.height==='5px'&&s.borderRadius==='999px'&&s.backgroundColor===color;
      });
    }""",color)
    expect_grip_opacity(page,'1')


def expect_grip_opacity(page,value):
    page.wait_for_function("value=>getComputedStyle(document.querySelector('#seamMouth')).opacity===value",arg=value)


def check_switch(browser):
    with workspace(browser) as (page, host):
        host.frame_delay = .28
        expect_switch_clean(page)
        grip_style(page,'light')
        hold_next_switch(page)
        choose(page, 'Browser', 'chrome', open_picker=True)
        page.wait_for_function('()=>heldSwitch')
        expect(page.locator('#switchMotion')).to_be_visible()
        assert page.evaluate('heldSwitch.action.duration')==1280
        assert seek(page,95)['icon'] is None
        expect(page.locator('#seamEyes')).to_have_css('opacity','1')
        poses=[seek(page,t) for t in (350,555,718,843,844,916)]
        assert all(p['icon'] is None for p in poses[:4])
        expect(page.locator('#seamEyes')).to_have_css('opacity','1')
        expect_grip_opacity(page,'0')
        assert len({p['hands'][0]['side'] for p in poses})==1
        attach,charge=poses[-2:]
        for p in [attach,charge]:
            h=p['hands'][0]
            assert abs(h['x']-p['icon']['x'])<.01 and abs(h['y']-p['icon']['y'])<.01
        assert abs(charge['icon']['y']-attach['icon']['y']-8)<.21 and charge['hands'][0]['pinch']==1
        pixels=ink(page,'light')
        assert abs(pixels['first']-charge['hands'][0]['clip'])<2, pixels
        browser_tile = page.locator('#choices .app-slide[aria-label^="Browser"]')
        notes_tile = page.locator('#choices .app-slide[aria-label^="Notes"]')
        original = browser_tile.locator('.win-icon')
        expect(original).to_have_css('opacity', '0')
        notes_tile.tap()
        expect(notes_tile).to_have_attribute('aria-pressed', 'true')
        expect(browser_tile).to_have_attribute('aria-pressed', 'false')
        expect(notes_tile.locator('.win-icon')).to_have_css('opacity', '1', timeout=800)
        expect(original).to_have_css('opacity', '1')
        expect(page.locator('#switchMotion')).to_be_hidden()
        expect(page.locator('.switch-symbol')).to_be_empty()
        page.keyboard.press('Escape')

        expect_switch_clean(page)
        expect_grip_opacity(page,'1')
        expect(original).to_have_css('opacity', '1')
        expect(page.locator('#keyboard')).to_be_enabled()
        expect(page.locator('#cTargetName')).to_have_text('Terminal')
        assert host.targets[-1] == 'fixture'

        hold_next_switch(page)
        choose(page, 'Notes', 'orca', open_picker=True)
        page.wait_for_function('()=>heldSwitch')
        expect(page.locator('#filmstripTray.is-shown:not([inert])')).to_be_visible()
        page.evaluate('()=>{window.previousSerial=heldSwitch.serial}')
        hold_next_switch(page)
        choose(page, 'Browser', 'chrome')
        page.wait_for_function('()=>heldSwitch')
        assert page.evaluate('heldSwitch.serial>previousSerial')
        expect(page.locator('#seamEyes')).to_have_css('opacity','1')
        page.evaluate('heldSwitch.play()')
        expect_switch_clean(page)
        expect(page.locator('#keyboard')).to_be_enabled()
        expect(page.locator('#cTargetName')).to_have_text('Browser')
        assert host.targets[-1] == 'chrome'
        print('Canvas grip, handoff, rollback, cleanup and rapid retarget passed',flush=True)
    with workspace(browser, theme='dark') as (page, host):
        grip_style(page,'dark')
        choose(page, 'Browser', 'chrome', open_picker=True)
        expect(page.locator('#switchMotion')).to_be_visible()
        page.wait_for_function('()=>rigFrame.mode==="picker"&&rigFrame.ms>560')
        ink(page,'dark')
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
        expect(page.locator('#seamScenery')).to_be_hidden()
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
              const [reveal]=plane.getAnimations();
              if(layer.hidden)return false;
              if(duringReveal ? !reveal||getComputedStyle(plane).clipPath!=='none'
                              : !plane.classList.contains('switch-concealed')||document.querySelector('#plane canvas').hidden)return false;
              reveal?.pause();
              window.interruptedSwitch={reveal};
              return true;
            }""", arg=during_reveal)
            page.emulate_media(reduced_motion='reduce')
            expect_switch_clean(page)
            expect_grip_opacity(page,'1')
            expect(page.locator('#seamEyes')).to_have_css('opacity', '1')
            assert page.locator('#seamEyes').evaluate('eyes=>eyes.getAnimations({subtree:true}).length===0')
            state = page.evaluate("""()=>{
              const {reveal}=interruptedSwitch,plane=document.querySelector('#plane');
              const style=getComputedStyle(plane);
              return {clean:characterHands.hidden&&switchMotion.hidden,reveal:reveal?.playState??null,
                activeReveals:plane.getAnimations().length,clip:style.clipPath,opacity:style.opacity};
            }""")
            assert state['clean'], state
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
        return Math.abs(gap-32)<.2&&Math.abs(eyes.left+eyes.right-stage.right-bar.left)<.3&&
          Math.abs(eyes.left+eyes.right-grip.left-grip.right)<.3&&
          Math.abs(eyes.top+eyes.height/2-grip.top-grip.height/2)<.2&&b.left-a.right>5&&
          Math.abs(parseFloat(getComputedStyle(first).width)-7.5)<.1&&
          Math.abs(a.top-b.top)<.1&&a.left-stage.right>1&&bar.left-b.right>1&&a.bottom<rect('seamMouth').top;
      }
      const dy=window.rigFrame?.mode==='sheet_drag'?rigFrame.eyes.dy:0;
      return Math.abs(dy)<=4&&a.top>stage.bottom+3&&bar.top>a.bottom+3&&gap>=24&&gap<=28&&Math.abs(eyes.top+eyes.bottom-stage.bottom-bar.top)<.3&&
        Math.abs(eyes.left+eyes.right-grip.left-grip.right)<.3&&a.top-dy-stage.bottom>6.5&&bar.top-a.bottom+dy>6.5;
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
        assert eyes.locator('span').first.evaluate("e=>getComputedStyle(e,'::after').backgroundColor")== 'rgb(255, 255, 255)'
        scene=page.locator('#seamScenery')
        expect(scene).to_be_visible()
        expect(scene).to_have_css('position','fixed')
        expect(scene).to_have_css('pointer-events','none')
        assert scene.evaluate("""node=>{
          const rect=node.getBoundingClientRect();
          return rect.x===0&&rect.y===0&&rect.width===innerWidth&&rect.height===innerHeight&&
            node.width===innerWidth*devicePixelRatio&&node.height===innerHeight*devicePixelRatio;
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
        page.wait_for_function(f'()=>({offset})()>=8')
        assert 8 <= page.evaluate(offset) <= 11.51
        page.wait_for_function(f'()=>({offset})()===0', timeout=3000)
        page.wait_for_function('()=>rigFrame.eyes.blink>.1',timeout=7000)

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

        page.locator('#refresh').evaluate("e=>e.setAttribute('aria-busy','true')")
        expect(eyes).to_have_attribute('data-expression', 'waiting')
        gaze = eyes.locator('.seam-eyes-gaze')
        expect(eyes).to_have_attribute('data-pose','reconnecting_search')
        page.wait_for_function(f'()=>({offset})()<-2', timeout=3500)
        page.wait_for_function(f'()=>({offset})()>2', timeout=3500)
        page.locator('#refresh').evaluate("e=>e.removeAttribute('aria-busy')")
        expect(eyes).to_have_attribute('data-expression', 'rest')
        expect(gaze).to_have_css('animation-name','none')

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
          document.querySelector('.seam-eyes-expression')).transform).m22>=.91""")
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

        expect(eyes).to_have_attribute('data-expression', 'sleep', timeout=96000)
        expect(eyes.locator('.seam-eyes-expression')).to_have_css('animation-name','seam-breathe')
        expect_grip_opacity(page,'1')
        page.wait_for_function("()=>getComputedStyle(document.querySelector('.seam-eyes-lids span'),'::after').opacity>.5")
        event('Start',(x,y))
        expect(eyes).to_have_attribute('data-expression','rest')
        expect_grip_opacity(page,'1')
        event('End')

        page.evaluate('window.recordRig=[]')
        choose(page,'Browser','chrome',open_picker=True)
        expect_switch_clean(page)
        frames=page.evaluate('recordRig.filter(p=>p.mode==="picker")')
        assert any(p['ms']<160 and p['eyes']['lid']<1 for p in frames)
        assert any(p['ms']>1028 and p['eyes']['smile']>.9 and p['mouth']>.9 for p in frames)
        assert frames[-1]['done'] and frames[-1]['release']
        choose(page,'Notes','orca',open_picker=True)
        expect(eyes).to_have_css('opacity', '1')
        page.keyboard.press('Escape')
        expect_switch_clean(page)
        print('eye expressions, clipped stars, easter egg, split response and switch sequence passed',flush=True)


def check_split_toggle(browser):
    with workspace(browser) as (page, host):
        grip=page.locator('#split')
        stage=page.locator('#stage')

        def center():
            box=grip.bounding_box()
            return box['x']+box['width']/2,box['y']+box['height']/2

        expect(grip).to_have_attribute('aria-valuenow','100')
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
        expect(grip).to_have_attribute('aria-valuenow','84')
        page.wait_for_function('()=>frameScaleSettled')
        assert page.locator('#work').evaluate("work=>getComputedStyle(work).getPropertyValue('--frame-scale')") == '0.84'
        assert stage.bounding_box()['height']<normal*.85

        # A real touch pair works without the browser's native dblclick gesture.
        x,y=center()
        page.touchscreen.tap(x,y)
        expect(grip).to_have_attribute('aria-valuenow','84')
        page.touchscreen.tap(x,y)
        expect(grip).to_have_attribute('aria-valuenow','100')
        page.wait_for_function("()=>getComputedStyle(document.querySelector('#work')).getPropertyValue('--frame-scale')==='1'")
        assert abs(stage.bounding_box()['height']-normal)<1
        seam_geometry(page)
        assert stage.bounding_box()['width']>.9*390

        x,y=center()
        page.mouse.move(x,y)
        page.mouse.down()
        expect_grip_opacity(page,'1')
        page.mouse.move(x,y-31,steps=4)
        seam_geometry(page)
        page.mouse.up()
        adjusted=int(grip.get_attribute('aria-valuenow'))
        assert adjusted<100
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
          const lip=grip.querySelector('#seamMouth');
          return getComputedStyle(lip).rotate==='90deg'&&getComputedStyle(lip.firstChild).stroke==='rgb(207, 207, 207)';
        }""")
        start=eyes.bounding_box()['x']
        grip.dblclick()
        expect(grip).to_have_attribute('aria-valuenow','84')
        page.wait_for_function("x=>document.querySelector('#seamEyes').getBoundingClientRect().x<x-50",arg=start)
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
        expect(eyes).to_have_attribute('data-expression','sleep',timeout=96000)
        expect_grip_opacity(page,'1')
        page.mouse.move(x+10,y+10)
        expect(eyes).to_have_attribute('data-expression','rest')
        expect_grip_opacity(page,'1')

        choose(page,'Browser','chrome',open_picker=True)
        expect(page.locator('#characterHands')).to_be_hidden()
        expect(eyes).to_have_css('opacity','1')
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
        expect(page.locator('#home.live')).to_have_count(1)
        expect(page.locator('#screen.landing')).to_have_count(1)
        expect(page.locator('#seamEyes')).to_be_visible()
        print('control reconnect restores home eyes',flush=True)


def check_media_reconnect(browser, wide=False):
    with workspace(browser) as (page, host):
        if wide:
            page.set_viewport_size({'width':844,'height':390})
            seam_geometry(page,wide=True)
        eyes = page.locator('#seamEyes')
        expect(eyes).to_have_attribute('data-expression', 'rest')
        page.evaluate('window.recordRig=[]')
        host.frame_delay = 1.4
        with page.expect_websocket(lambda ws: '/v2/frames' in ws.url):
            host.frame_socket.close()
        page.wait_for_function("""()=>!document.querySelector('#screen').classList.contains('landing')&&
          document.querySelector('#plane canvas').hidden""", timeout=1200)
        expect(eyes).to_have_attribute('data-expression', 'reconnecting', timeout=1000)
        expect(eyes).to_have_css('opacity', '1', timeout=1000)
        page.wait_for_function('()=>rigFrame.mode==="reconnecting"&&rigFrame.eyes.lid===.78')
        expect(page.locator('#plane canvas')).to_be_hidden(timeout=500)
        expect(page.locator('#plane canvas')).to_be_visible()
        expect(eyes).to_have_attribute('data-expression', 'rest')
        page.wait_for_function('()=>recordRig.some(p=>p.mode==="recovered"&&p.eyes.smile>.8)',timeout=1500)
        assert page.evaluate('new Set(recordRig.filter(p=>p.mode==="recovered").map(p=>p.serial)).size')==1
        expect(page.locator('#keyboard')).to_be_enabled()
        assert host.targets == ['fixture', 'fixture']
        print(f'{"landscape" if wide else "portrait"} media reconnect waits until the fresh frame and smiles once',flush=True)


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
