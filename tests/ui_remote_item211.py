"""Drive the production mobile UI in Chrome with a controlled desktop peer."""
import base64
from contextlib import contextmanager
from io import BytesIO
import math
from pathlib import Path
import sys

from PIL import Image
from playwright.sync_api import Error, expect

from ui_remote_item208 import choose, hold_next_switch, touch as touch_points, wait_for_zoom, workspace
from ui_remote_mobile_hd import SOCKETS
from ui_remote_mobile_phase4 import CATALOG, SESSION, WINDOW_ART, fn_bar, grant, select_editor, setup, stage
from ui_remote_mobile_startup import BUILD, ORIGIN, fixture

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'tools'))
from browser_session import browser_session


# ChatGPT app icon from OpenAI Help Center article 20001723.
# FlClash app icon extracted from the installed FlClash executable.
# Orca app icon from the installed Orca resources.
def fixture_icon(app):
    data = (Path(__file__).with_name('fixtures') / f'item211-{app}.png').read_bytes()
    return 'data:image/png;base64,' + base64.b64encode(data).decode()


def assert_app_icon(badge, radius='25%'):
    artwork = badge.locator('canvas')
    expect(artwork).to_be_visible()
    expect(badge).to_have_css('background-color', 'rgba(0, 0, 0, 0)')
    expect(badge).to_have_css('border-radius', radius)
    expect(badge).to_have_css('overflow', 'hidden')
    expect(badge).to_have_css('border-width', '0px')
    expect(badge).to_have_css('box-shadow', 'none')
    expect(artwork).to_have_css('background-color', 'rgba(0, 0, 0, 0)')
    expect(artwork).to_have_css('object-fit', 'cover')
    assert badge.evaluate("""el=>{
      const image=el.querySelector('canvas');
      return el.clientWidth===image.clientWidth&&el.clientHeight===image.clientHeight;
    }""")


def assert_eye_clearance(frames):
    live = [frame for frame in frames if frame['opacity'] > .02]
    assert any(frame['phase'] < .3 for frame in live)
    assert any(frame['phase'] > .72 for frame in live)
    slit = [frame['slitX'] for frame in live]
    assert max(slit) - min(slit) < .01, (min(slit),max(slit))
    for frame in live:
        hand, eyes = frame['hand'], frame['eyeBox']
        assert frame['eyeOpacity'] > .94 and eyes['width'] > 0, frame
        center = (eyes['left']+eyes['right'])/2
        assert abs(frame['slitX']-center) >= eyes['width']/2 + 14, frame
        # During an aspect-ratio change the eye band itself can cross the fixed
        # slit. Measure the two visible pupils even then, including their gaze.
        ink = frame['pupils']
        assert (frame['seam'] >= ink['bottom'] or hand['bottom'] <= ink['top'] or
                max(hand['left']-ink['right'], ink['left']-hand['right']) >= 14), frame
    assert any(abs(frame['gaze']) > 1 for frame in live)


def assert_swing(frames, notice=False):
    assert_eye_clearance(frames)
    center = frames[0]['eyeBox']['left'] + frames[0]['eyeBox']['width']/2
    side = -1
    for frame in frames:
        assert 580 <= frame['duration'] <= 620 and frame['delay'] == 0
        assert abs(frame['slitX']-center-side*52) < .1 and frame['slitX'] > 100, frame
        assert frame['thumb']*side < 0 and 0 < frame['hand']['left'] < frame['hand']['right'] < frame['width'], frame
        assert frame['seam'] >= frame['eyeBox']['bottom']-.1
    if notice:
        assert max(abs(f['icon'][0]-frames[0]['icon'][0]) for f in frames[:16]) < 1
        assert 0 < frames[0]['icon'][1]-frames[15]['icon'][1] < 4
        assert frames[15]['gaze']*side > 1
    slit = [frame['slitY'] for frame in frames]
    assert max(slit) - min(slit) < .01
    # A shortening radius must still describe an arc around the same slit.
    arc = [f for f in frames if .36 <= f['phase'] <= .7]
    radii = [math.hypot(*f['tip']) for f in arc]
    assert radii[0] > 30 and .2 < radii[-1]/radii[0] < .45, radii
    a,b = arc[0]['tip'],arc[-1]['tip']
    assert (a[0]-b[0])*side > 24 and a[1]-b[1] > 5, (a,b)
    sag = max(abs((x-a[0])*(b[1]-a[1])-(y-a[1])*(b[0]-a[0]))/math.dist(a,b) for x,y in (f['tip'] for f in arc))
    assert sag > 3.4, sag
    start, grip, pinch, lift, peak = (frames[i] for i in (0,15,18,20,35))
    assert (grip['icon'][0]-center)*side > 35 and grip['icon'][1] < start['icon'][1], grip
    assert abs(grip['angle']-side*2)<1 and .94<pinch['scale']<.96 and 1.01<lift['scale']<1.03
    assert pinch['span'] < grip['span']-3 and peak['span'] > pinch['span']+3
    assert grip['lookY']>1 and peak['lookY']<-1 and abs(frames[-1]['lookY'])<.1
    landing = frames[42]
    assert math.dist(landing['icon'],landing['target']) < 2, landing
    release, flick = frames[31], frames[33]
    assert 14 <= release['tilt']*side <= 18 and 17.9 <= flick['tilt']*side <= 18.1
    assert release['span'] > frames[0]['span']+8 and release['span'] > pinch['span']+20
    assert release['span'] > flick['span'] > peak['span']
    assert frames[39]['feather'] >= 9
    # A flat, narrow lip precedes the smile and returns to a full-size grip.
    assert 18 <= frames[29]['lip'] <= 20 and frames[29]['bend'] < .1
    assert 18 <= peak['lip'] <= 20 and peak['bend'] > 2 and peak['smile'] != start['smile']
    assert frames[-1]['lip'] == 28 and frames[-1]['bend'] == 0


def assert_notice_handoff(page, icon):
    # Right-hand icons fly to the dock's short arm without moving its pivot.
    center, shoulder = page.evaluate("""()=>{
      const mid=el=>{const r=el.getBoundingClientRect();return r.x+r.width/2};
      return [mid(seamEyes),mid(document.querySelector('.switch-seam'))];
    }""")
    assert abs(shoulder-(center-52)) < .1, (center, shoulder)
    frames = sample_held_hand(page, dock=True)
    assert_eye_clearance(frames)
    assert all(abs(f['slitX']-(center-52)) < .1 and f['thumb'] > 0 for f in frames)
    start, catch = frames[0], frames[18]
    source = [icon['x']+icon['width']/2, icon['y']+icon['height']/2]
    assert math.dist(start['icon'], source) < .1 and source[0] > center
    assert all(a['icon'][0] > b['icon'][0] for a,b in zip(frames[:18],frames[1:19]))
    assert min(f['icon'][1] for f in frames[:18]) < min(start['icon'][1],catch['icon'][1])-2
    assert all(f['opacity']==0 for f in frames[:11]) and catch['opacity']==1
    assert max(math.hypot(*f['tip']) for f in frames) < 51
    assert max(math.dist(f['tip'],f['anchor']) for f in frames[18:35]) < .1
    assert catch['icon'][0] < shoulder and abs(frames[36]['tilt']+18) < .1
    assert math.dist(frames[45]['icon'],frames[45]['target']) < 2
    print(f"Notification icon x={source[0]:.2f}, fixed shoulder x={shoulder:.2f}, center={center:.2f}")


def assert_arm_continuity(page, dock=False):
    # Seek the rendered transform every 1/60 s. Compare overlapping frame
    # pairs so a jump between two 30 fps captures cannot escape detection.
    samples, joins = page.locator('.switch-hand').evaluate("""hand=>{
      const [sweep,...extra]=hand.getAnimations();
      if(extra.length)throw Error('Competing arm transforms');
      const saved=sweep.currentTime,{duration}=sweep.effect.getTiming();
      const pose=ms=>{
        sweep.currentTime=ms;
        const css=getComputedStyle(hand),m=new DOMMatrix(css.transform);
        return {ms,angle:Math.atan2(m.b,m.a)*180/Math.PI,
          reach:Math.hypot(m.m41,m.m42),scale:Math.hypot(m.a,m.b),opacity:+css.opacity};
      };
      try{
        const samples=Array.from({length:37},(_,i)=>pose(duration*i/36));
        const joins=sweep.effect.getKeyframes().slice(1,-1).map(k=>{
          const ms=k.computedOffset*duration;
          return [pose(ms-.25),pose(ms),pose(ms+.25)];
        });
        return [samples,joins];
      }finally{sweep.currentTime=saved}
    }""")
    # Compare one-sided velocities at every keyframe, including scale and fade.
    for a,b,c in joins:
        for attr,tol in [('angle',.01), ('reach',.01), ('scale',.001), ('opacity',.001)]:
            assert abs((b[attr]-a[attr])-(c[attr]-b[attr]))/.25 < tol, (attr,a,b,c)
    assert 16 <= samples[1]['ms'] <= 20
    assert samples[0]['reach'] == samples[-1]['reach'] == 0
    assert samples[0]['opacity'] == samples[-1]['opacity'] == 0
    assert all(.939 < s['scale'] < 1.03 for s in samples)
    assert all(abs(a['angle']-b['angle']) <= 9 for a,b in zip(samples,samples[1:]))
    delta = max(abs(a['angle']-b['angle']) for a,b in zip(samples,samples[2:]))
    assert delta <= 16, (delta,samples)
    peak = max(range(len(samples)), key=lambda i:samples[i]['reach'])
    lag = 36 if dock else 0
    assert 180+lag <= samples[peak]['ms'] <= 230+lag
    tail = samples[peak:]
    rebound = max(b['reach']-a['reach'] for i,a in enumerate(tail) for b in tail[i:])
    assert rebound == 0, (rebound,tail)
    assert all(a['reach']-b['reach'] > .1 for a,b in zip(tail,tail[1:]) if a['reach'] > .2)
    assert .28 < samples[27 if dock else 25]['reach']/tail[0]['reach'] < .43
    released = [s for s in tail if s['ms'] >= 372+lag]
    hidden = next(s for s in released if s['reach'] < .1 and s['opacity'] < .01)
    assert 115 <= hidden['ms']-372-lag <= 135, hidden
    assert .939 <= min(s['scale'] for s in released) <= .941
    assert all(s['opacity'] < .35 for s in released if s['ms'] >= 466+lag)
    assert all(s['angle']*tail[0]['angle'] < 0 for s in released), released
    for i in range(len(samples)-2):
        triple = samples[i:i+3]
        assert not all(abs(s['angle']) < 2 and s['opacity'] > .1 for s in triple), triple
    print(f"Arm 60 Hz, {tail[0]['angle']:+.2f}° at grip, max Δ33ms {delta:.6f}°, "
          f"re-extension {rebound:.4f}px, hidden at {hidden['ms']:.1f}ms")


def sample_held_hand(page, dock=False):
    assert_arm_continuity(page, dock)
    return page.evaluate("""async() => {
      const hand=document.querySelector('.switch-hand'),eyes=document.querySelector('#seamEyes');
      const slit=document.querySelector('.switch-seam');
      const art=document.querySelector('#switchHandArt path'),icon=document.querySelector('.switch-symbol');
      const seam=parseFloat(getComputedStyle(document.querySelector('.switch-wrist')).clipPath.match(/[0-9.]+/)[0]);
      const stage=document.querySelector('#stage').getBoundingClientRect();
      const mouth=document.querySelector('#seamMouth path');
      const [sweep]=hand.getAnimations(), {duration}=sweep.effect.getTiming();
      const cue=document.querySelector('#switchMotion').getAnimations()[0];
      const {animations}=heldSwitch, times=animations.map(a=>a.currentTime), frames=[];
      for(let step=0;step<=50;step++){
        const phase=step/50;
        for(const animation of animations){
          if(animation!==cue)animation.currentTime=animation.effect.getTiming().delay+phase*duration;
        }
        await new Promise(resolve=>requestAnimationFrame(resolve));
        const h=hand.getBoundingClientRect(), eyeBox=eyes.getBoundingClientRect();
        const m=new DOMMatrix(getComputedStyle(hand).transform),slitBox=slit.getBoundingClientRect();
        const symbol=new DOMMatrix(getComputedStyle(icon).transform);
        frames.push({phase,anchor:[symbol.m41,symbol.m42],iconScale:Math.hypot(symbol.a,symbol.b),hand:h.toJSON(),eyeBox:eyeBox.toJSON(),slitX:slitBox.x+slitBox.width/2,
          tilt:Math.atan2(m.b,m.a)*180/Math.PI,pupils:eyes.querySelector('.seam-eyes-lids').getBoundingClientRect().toJSON(),
          duration,delay:sweep.effect.getTiming().delay,width:innerWidth,
          seam,thumb:new DOMPoint(5,61).matrixTransform(art.getScreenCTM()).x-
            new DOMPoint(50,61).matrixTransform(art.getScreenCTM()).x,
          span:art.getBBox().width,tip:[m.m41,m.m42],scale:Math.hypot(m.a,m.b),
          slitY:slitBox.top+slitBox.height/2,
          target:[stage.x+stage.width/2,stage.y+stage.height/2],
          icon:[icon.getBoundingClientRect().x+icon.getBoundingClientRect().width/2,
                icon.getBoundingClientRect().y+icon.getBoundingClientRect().height/2],
          angle:Math.atan2(new DOMMatrix(getComputedStyle(icon).transform).b,
            new DOMMatrix(getComputedStyle(icon).transform).a)*180/Math.PI,
          lookY:new DOMMatrix(getComputedStyle(eyes.querySelector('.seam-eyes-gaze')).transform).m42,
          smile:getComputedStyle(mouth).d,lip:mouth.getBBox().width+4,bend:mouth.getBBox().height,
          feather:parseFloat(getComputedStyle(hand.parentElement).getPropertyValue('--wrist-fade')),
          eyeOpacity:Number(getComputedStyle(eyes).opacity),opacity:Number(getComputedStyle(hand).opacity),
          gaze:new DOMMatrix(getComputedStyle(eyes.querySelector('.seam-eyes-gaze')).transform).m41});
      }
      animations.forEach((animation,i)=>{animation.currentTime=times[i]});
      return frames;
    }""")


def shoot(page):
    return Image.open(BytesIO(page.screenshot())).convert('RGB')


def montage(images, path, columns=None):
    width, height = images[0].size
    columns = columns or len(images)
    canvas = Image.new('RGB', (width * columns, height * math.ceil(len(images) / columns)))
    for index, image in enumerate(images):
        assert image.size == (width, height)
        row, column = divmod(index, columns)
        canvas.paste(image, (width * column, height * row))
    canvas.save(path)


def assert_sheet_arch(image, top):
    scale = image.width / 390
    x, y = round(5 * scale), round((top + 5) * scale)
    assert max(image.getpixel((x, y))) < 45, 'Paper escaped the left corner of the sheet'
    assert max(image.getpixel((image.width-x-1, y))) < 45, 'Paper escaped the right corner of the sheet'
    assert min(image.getpixel((image.width//2, y))) > 220, 'The middle of the arch should remain filled'


def settle(locator):
    locator.evaluate('el => Promise.allSettled(el.getAnimations({subtree:true}).filter(a=>'
                     'Number.isFinite(a.effect.getComputedTiming().endTime)).map(a=>a.finished))')


def assert_header_icon(sheet, selector, edge='right'):
    icon = sheet.locator(selector).evaluate("""button=>{
      const sheet=button.closest('section').getBoundingClientRect();
      const row=button.closest('.sh-head,.window-search-dock').getBoundingClientRect();
      const control=button.getBoundingClientRect(),svg=button.querySelector('.ico'),box=svg.getBoundingClientRect();
      return {cx:box.x+box.width/2,cy:box.y+box.height/2,relativeY:box.y+box.height/2-sheet.y,
        start:control.left-sheet.left,end:sheet.right-control.right,row:[row.y-sheet.y,row.height],
        button:[control.width,control.height],icon:[box.width,box.height],stroke:parseFloat(getComputedStyle(svg).strokeWidth),
        centered:Math.abs(control.x+control.width/2-box.x-box.width/2)<.1&&
          Math.abs(control.y+control.height/2-box.y-box.height/2)<.1};
    }""")
    assert icon['row'] == [42, 42] and icon['button'] == [42, 42], icon
    assert icon['icon'] == [19, 19] and icon['stroke'] == 2 and icon['centered'], icon
    if edge:
        assert icon['start' if edge == 'left' else 'end'] == 24, icon
    return icon


def assert_icon_alignment(reference, other, same_sheet_top=True):
    coordinates = ('cx', 'relativeY', 'cy') if same_sheet_top else ('cx', 'relativeY')
    assert all(abs(reference[key] - other[key]) <= 1 for key in coordinates), (reference, other)


def assert_search_arch(sheet, expanded, baseline):
    dock = sheet.locator('.window-search-dock')
    settle(sheet)
    measurements = dock.evaluate("""(dock, expanded) => {
      const sheet=dock.closest('section'),paper=sheet.getBoundingClientRect();
      const radius=parseFloat(getComputedStyle(sheet).borderTopLeftRadius);
      const list=sheet.querySelector('.win-index').getBoundingClientRect();
      const find=dock.querySelector('.window-find'),icon=find.querySelector('.ico');
      const field=dock.querySelector('.window-search-panel'),input=field.querySelector('input');
      const controls=expanded?[field,input,find,icon]:[find,icon];
      const areas=controls.map(node=>{
        const r=node.getBoundingClientRect();
        const corners=[[r.left,r.top],[r.right,r.top],[r.left,r.bottom],[r.right,r.bottom]];
        const safe=corners.every(([x,y])=>{
          const edge=Math.min(x-paper.left,paper.right-x)-8,depth=y-paper.top-8;
          return edge>=0&&depth>=0&&Math.hypot(Math.max(0,radius-edge),Math.max(0,radius-depth))<radius;
        });
        return {safe,hit:sheet.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))};
      });
      const r=controls[0].getBoundingClientRect(),header=dock.getBoundingClientRect();
      const style=getComputedStyle(field),i=icon.getBoundingClientRect(),f=find.getBoundingClientRect();
      const arrow=list.width&&sheet.querySelector('.win-row > .ico:last-child').getBoundingClientRect();
      const inputStyle=getComputedStyle(input),text=input.getBoundingClientRect();
      const capsule=field.getBoundingClientRect(),drawing=icon.getBBox(),unit=i.width/icon.viewBox.baseVal.width;
      const stroke=parseFloat(getComputedStyle(icon).strokeWidth)/2;
      return {areas, inset:[header.left-paper.left,paper.right-header.right],
        baseline:header.top-paper.top, controlRight:paper.right-r.right,
        findGutter:paper.right-f.right, arrowOffset:i.x+i.width/2-arrow.x-arrow.width/2,
        aligns:Math.abs(header.left-list.left)<.5&&Math.abs(header.right-list.right)<.5,
        fills:Math.abs(r.left-list.left)<.5&&Math.abs(r.right-list.right)<.5,
        textStart:text.left-header.left+parseFloat(inputStyle.paddingLeft),
        textEnd:f.left-text.right+parseFloat(inputStyle.paddingRight),
        capsule:[capsule.height,style.borderRadius],
        svgInsets:[i.top-capsule.top,capsule.bottom-i.bottom,capsule.right-i.right],
        inkInsets:[i.top+(drawing.y-stroke)*unit-capsule.top,
          capsule.bottom-i.top-(drawing.y+drawing.height+stroke)*unit,
          capsule.right-i.left-(drawing.x+drawing.width+stroke)*unit],
        border:[style.borderLeftWidth,style.borderLeftColor],
        elements:[...dock.querySelectorAll('button,input,svg')].map(node=>node.tagName.toLowerCase())};
    }""", expanded)
    assert all(area['safe'] and area['hit'] for area in measurements['areas']), measurements
    assert measurements['inset'] == [24, 24] and measurements['findGutter'] == 24, measurements
    assert abs(measurements['baseline'] - baseline) < 1, measurements
    assert measurements['controlRight'] == 24 and measurements['aligns'], measurements
    assert abs(measurements['arrowOffset']) < .5, measurements
    assert measurements['elements'] == ['input', 'button', 'svg'], measurements
    if expanded:
        assert measurements['fills'] and 16 <= measurements['textStart'] <= 18, measurements
        assert measurements['textEnd'] >= 8, measurements
        assert measurements['capsule'] == [42, '21px'], measurements
        assert measurements['svgInsets'] == [11.5, 11.5, 11.5], measurements
        insets = measurements['inkInsets']
        assert min(insets) >= 10 and max(insets) - min(insets) <= 2, measurements
        assert measurements['border'][0] == '1px'
        assert measurements['border'][1] in ('rgba(16, 16, 16, 0.26)', 'rgba(255, 255, 255, 0.28)')
    return assert_header_icon(sheet, '.window-find')


def record_search_motion(dock):
    dock.evaluate("""dock=>{
      const panel=dock.querySelector('.window-search-panel'),icon=dock.querySelector('.window-find .ico');
      const trace=window.searchTrace={frames:[],done:false};
      let frame;
      function sample(){
        const d=dock.getBoundingClientRect(),p=panel.getBoundingClientRect(),i=icon.getBoundingClientRect();
        trace.frames.push({width:p.width,dockWidth:d.width,right:p.right-d.right,x:i.x-d.x,y:i.y-d.y});
      }
      function loop(){sample();frame=requestAnimationFrame(loop)}
      function end(e){
        if(e.propertyName!=='width')return;
        cancelAnimationFrame(frame);sample();trace.done=true;
        panel.removeEventListener('transitionend',end);
      }
      panel.addEventListener('transitionend',end);
      loop();
    }""")


def assert_search_motion(page, opening):
    frames = page.wait_for_function('()=>window.searchTrace.done&&window.searchTrace.frames').json_value()
    full = frames[0]['dockWidth']
    widths = [frame['width'] for frame in frames]
    assert (widths[0], widths[-1]) == ((42, full) if opening else (full, 42)), widths
    assert any(43 < width < full-1 for width in widths), widths
    assert widths == sorted(widths, reverse=not opening), widths
    assert all(abs(frame['right']) < .1 and abs(frame['x']-frames[0]['x']) < .1
               and abs(frame['y']-frames[0]['y']) < .1 for frame in frames), frames


def assert_search_closed(page, sheet):
    expect(sheet.locator('.window-find')).to_have_attribute('aria-expanded', 'false')
    expect(page.locator('#windowSearch')).to_have_value('')


BAR_STYLE = """(node, pseudo) => {
  if(node.id==='split'){
    const lip=node.querySelector('#seamMouth'),path=lip.querySelector('path'),r=lip.getBoundingClientRect();
    return [r.width,r.height*4/14,'999px',getComputedStyle(path).stroke,getComputedStyle(lip).opacity];
  }
  const s=getComputedStyle(node,pseudo);
  return [parseFloat(s.width),parseFloat(s.height),s.borderRadius,s.backgroundColor,s.opacity];
}"""


def bar_style(page, selector, pseudo='::before'):
    return page.locator(selector).evaluate(BAR_STYLE, pseudo)


def wait_bar(page, selector, width, height, *, minimum=False):
    return page.wait_for_function("""([selector, width, height, minimum])=>{
      if(selector==='#split'){
        const r=document.querySelector('#split #seamMouth').getBoundingClientRect();
        return !seamMouth.getAnimations().length&&Math.abs(r.width-width)<.05&&Math.abs(r.height*4/14-height)<.05;
      }
      const s=getComputedStyle(document.querySelector(selector),'::before');
      const w=parseFloat(s.width),h=parseFloat(s.height);
      return minimum?w>=width&&h>=height:Math.abs(w-width)<.01&&Math.abs(h-height)<.01;
    }""", arg=[selector, width, height, minimum])


def check_bar_morph(page, take_shots):
    split = page.locator('#split')
    pill = page.locator('#dynamicPill')
    lids = page.locator('.seam-eyes-lids')
    expect(page.locator('#plane canvas')).to_be_visible()
    settle(page.locator('#bar'))
    wait_bar(page, '#split', 28, 4)
    assert page.locator('#split #seamMouth path').evaluate("""path=>{
      const ink=path.getBBox(),stroke=parseFloat(getComputedStyle(path).strokeWidth);
      return ink.width+stroke===28&&ink.height+stroke===4&&getComputedStyle(path).strokeLinecap==='round';
    }""")
    base = bar_style(page, '#inputBar #pick', '::after')
    assert base[:3] == [28, 4, '999px'] and bar_style(page, '#split') == base
    photos = [shoot(page)] if take_shots else []
    touch = touch_points(page)
    box = split.bounding_box()
    x, y = box['x'] + box['width']/2, box['y'] + box['height']/2
    touch('Start', (x, y))
    wait_bar(page, '#split', 38, 5.5)
    for travel in (18, 36, 54, 74):
        touch('Move', (x, y-travel))
    wait_bar(page, '#split', 56, 7)
    if take_shots:
        photos.append(shoot(page))
    touch('Move', (x, y))
    touch('End')
    wait_bar(page, '#split', 28, 4)
    assert bar_style(page, '#split') == base

    # Capture both animations in the seam reaction, before a busy driver
    # can miss the whole pulse between dblclick and the next evaluation.
    for value in ('84', '100'):
        split.evaluate("""split=>{
          split.reaction=null;
          document.querySelector('#bar').addEventListener('seamreact',()=>{
            const pulse=split.getAnimations().some(a=>{
              const values=a.effect.getKeyframes().map(frame=>Number(frame['--bar-pulse']));
              return Math.min(...values)<1&&Math.max(...values)>1;
            });
            const lids=document.querySelector('.seam-eyes-lids');
            split.reaction={pulse,blink:lids.getAnimations().some(a=>a.effect.getTiming().duration===336)};
          },{once:true});
        }""")
        split.dblclick()
        expect(split).to_have_attribute('aria-valuenow', value)
        assert split.evaluate('split=>split.reaction')=={'pulse':True,'blink':True}
        settle(page.locator('#work'))

    page.evaluate("""async build=>{
      const {announcePill}=await import(`/assets/${build}/surface.js?v=${build}`);
      window.showTestPill=(text,icon,action=false)=>announcePill({text,icon,
        onActivate:action?()=>window.pillActivations=(window.pillActivations||0)+1:undefined});
    }""", BUILD)
    assert page.evaluate("showTestPill('文件已发送','file')")
    shape = page.locator('#islandShape')
    page.wait_for_function("""()=>document.querySelector('#islandShape').getAnimations().some(a=>{
      const {progress}=a.effect.getComputedTiming();
      return progress>0&&progress<1;
    })""")
    settle(shape)
    assert 96 <= pill.bounding_box()['width'] < 160
    assert pill.bounding_box()['height'] == 30
    expect(pill).to_have_text('文件已发送')
    expect(pill.locator('.ico')).to_be_visible()
    if take_shots:
        photos.append(shoot(page))

    expect(pill).to_be_hidden()
    settle(shape)
    wait_bar(page, '#split', 28, 4)

    assert page.evaluate("showTestPill('项目文档有新通知','window', true)")
    expect(page.locator('#seamEyes')).to_have_class('is-visible')
    assert lids.evaluate('lids=>lids.getAnimations().some(a=>a.effect.getTiming().duration===160)')
    settle(page.locator('#island'))
    if take_shots:
        photos.append(shoot(page))
    box = pill.bounding_box()
    x, y = box['x'] + box['width']/2, box['y'] + box['height']/2
    touch('Start', (x, y))
    touch('Move', (x, y-32))
    touch('End')
    expect(pill).to_be_hidden()
    assert page.evaluate('window.pillActivations||0') == 0
    assert page.evaluate("showTestPill('项目文档有新通知','window',true)")
    pill.tap()
    assert page.evaluate('window.pillActivations') == 1
    expect(pill).to_be_hidden()
    wait_bar(page, '#split', 28, 4)
    assert bar_style(page, '#split') == base
    print('Bar rest 28x4, press 38x5.5, drag 56x7, adaptive pill; expiry, swipe and tap verified')
    return photos


@contextmanager
def arrow_controls(browser):
    context, page, errors = setup(browser, 'light')
    try:
        stage(page)
        fn_bar(page)
        cdp = context.new_cdp_session(page)
        def touch(direction=None):
            points = []
            if direction:
                box = page.locator(f'#arrowKeys [data-key=Arrow{direction}]').bounding_box()
                points = [{'x': box['x'] + box['width']/2, 'y': box['y'] + box['height']/2}]
            cdp.send('Input.dispatchTouchEvent',
                     {'type': 'touchStart' if points else 'touchEnd', 'touchPoints': points})
        yield page, touch
        assert not errors, errors
    finally:
        context.close()


def check_arrow_release_with_late_ack(browser):
    with arrow_controls(browser) as (page, touch):
        touch('Up')
        touch()
        first = page.wait_for_function("() => commands.find(m=>m.type==='key'&&m.value==='ArrowUp')").json_value()
        touch('Right')
        # The repeat becomes eligible while the Up tap still owns the receipt slot.
        page.wait_for_timeout(480)
        touch()
        keys = "() => commands.filter(m=>m.type==='key').map(m=>m.value)"
        assert page.evaluate(keys) == ['ArrowUp']
        page.evaluate("m=>deliver({...m,type:'ack'})", first)
        page.wait_for_timeout(120)
        assert page.evaluate(keys) == ['ArrowUp'], 'A late ACK sent a repeat from the released press'


def check_arrow_tap_after_other_hold(browser):
    with arrow_controls(browser) as (page, touch):
        page.evaluate("""() => {
          window.addEventListener('pointerup', e => {
            if(e.target.closest('#arrowKeys [data-key="ArrowRight"]')) window.arrowReleasedAt = e.timeStamp;
          }, true);
          window.addEventListener('click', e => {
            if(e.target.closest('#arrowKeys [data-key="ArrowLeft"]')) window.arrowTapDelay = e.timeStamp - arrowReleasedAt;
          }, true);
        }""")
        touch('Right')
        first = page.wait_for_function("() => commands.find(m=>m.type==='key'&&m.value==='ArrowRight')").json_value()
        touch()
        touch('Left')
        touch()
        assert 0 <= page.evaluate('arrowTapDelay') < 350, 'The other key must be tapped within the suppression window'
        page.evaluate("m=>deliver({...m,type:'ack'})", first)
        keys = page.evaluate("commands.filter(m=>m.type==='key').map(m=>m.value)")
        assert keys == ['ArrowRight', 'ArrowLeft'], 'The second direction must send once after the held key receipt'


def check_settings(settings, remote):
    expect(settings).to_be_visible()
    expect(settings.locator('.sh-body > *')).to_have_count(1)
    expect(settings.locator('.live-actions, .card, [data-open="actionsSheet"], #zoomPill, #reconnectStage')).to_have_count(0)
    expect(settings.get_by_text('刷新画面')).to_have_count(0)
    rows = settings.locator('.settings-list > .settings-row:visible')
    labels = ['外观', '快捷键与短语', '电脑与账号接力', '连接', '关于']
    if remote:
        labels[1:1] = ['隐私遮罩']
    assert rows.evaluate_all('rows=>rows.map(row=>row.querySelector(\':scope > span\').textContent)') == labels
    assert rows.evaluate_all('rows=>new Set(rows.slice(1).map(row=>row.offsetHeight)).size') == 1
    assert rows.first.evaluate('e=>e.offsetHeight>=e.nextElementSibling.offsetHeight')
    assert rows.evaluate_all("rows=>rows.every(row=>row.querySelector('.ico').getBoundingClientRect().width===18)")
    expect(settings.locator('#full')).to_have_count(0)
    for css, label in (('#control', '退出远控'),):
        button = settings.locator('.sh-head ' + css)
        expect(button).to_have_text('')
        expect(button).to_have_attribute('aria-label', label)
        expect(button).to_have_attribute('title', label)
        if remote:
            expect(button).to_be_visible()
            assert button.bounding_box()['width'] >= 40 and button.bounding_box()['height'] >= 40
        else:
            expect(button).to_be_hidden()
    expect(settings.locator('[role="switch"]:visible')).to_have_count(1 if remote else 0)
    expect(settings.locator('#viewOnly')).to_have_count(0)


def check_private_media(browser):
    context, page, errors = setup(browser, 'light')
    try:
        stage(page)
        page.locator('#more').tap()
        privacy = page.locator('#privacyMode')
        canvas = page.locator('#plane canvas')
        shutter = page.locator('#privacyCurtain')
        epoch = page.evaluate('hello.media_epoch')
        privacy.tap()
        assert page.evaluate('epoch=>commands.some(c=>c.type==="leave"&&c.media_epoch===epoch)', epoch)
        expect(privacy).to_have_attribute('aria-checked', 'true')
        expect(shutter).to_be_visible()
        expect(canvas).to_be_hidden()
        expect(page.locator('#keyboard')).to_be_disabled()
        privacy.tap()
        expect(privacy).to_have_attribute('aria-checked', 'false')
        expect(shutter).to_be_hidden()
        page.wait_for_function('epoch=>hello.media_epoch>epoch', arg=epoch)
        await_frame = 'async () => feed(await records({id:1,epoch:12}))'
        page.evaluate(await_frame)
        expect(canvas).to_be_visible()
        assert not errors, errors
    finally:
        context.close()


def pending_switch(page):
    stage(page)
    previous = page.locator('#cTargetName').inner_text()
    page.locator('#pick').tap()
    page.locator('#filmstripTray .window-find').tap()
    page.locator('#windowSearch').fill('项目文档')
    page.locator('#choices [data-target="browser"]').tap()
    expect(page.locator('#switchMotion')).to_be_visible()
    expect(page.locator('#filmstripTray .window-find')).to_have_attribute('aria-expanded', 'true')
    request = page.wait_for_function("()=>commands.find(m=>m.type==='selectTarget')").json_value()
    return previous, request


def check_minimized_restore(browser):
    for entry in ('landing', 'search', 'notification', 'picker'):
        context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
        try:
            page.evaluate('deliver', {**CATALOG, 'continuity': 'v1'})
            pill = page.locator('#dynamicPill')
            page.evaluate("""()=>{
              window.centralPrompts=[];
              new MutationObserver(()=>{
                const card=document.querySelector('#stateCard');
                if(!card.hidden||document.querySelector('#stage :is([role=dialog],button:not([hidden],.hidden))'))
                  centralPrompts.push(card.textContent);
              }).observe(document.querySelector('#work'),{subtree:true,childList:true,attributes:true});
            }""")
            if entry == 'landing':
                page.locator('#choices [data-target=editor]').tap()
                page.wait_for_function('()=>!!window.hello')
                request = page.evaluate('()=>hello')
            elif entry == 'search':
                _, request = pending_switch(page)
            else:
                stage(page)
                if entry == 'notification':
                    page.evaluate('deliver', {'type':'hostNotification','id':'wake','app':'浏览器',
                                              'body':'已完成','windowId':'browser'})
                    pill.tap()
                else:
                    page.locator('#pick').tap()
                    page.locator('#choices .app-slide[aria-label^="浏览器"]').tap()
                    page.locator('#choices [data-target=browser]').tap()
                request = page.wait_for_function("()=>commands.find(m=>m.type==='selectTarget')").json_value()
            media = request['media_epoch']
            epoch = 11 if entry == 'landing' else 12
            status = dict(windowId=request['windowId'], media_epoch=media, generation=epoch, epoch=epoch,
                          type='targetStatus', targetState='minimized', hostInstanceId='fixture', statusSeq=1)
            if entry == 'search':
                page.evaluate('deliver', dict(status, type='targetSelected', request_id=request['request_id'], inputReady=False))
            elif entry != 'landing':
                if entry == 'picker':
                    page.evaluate('deliver', status)
                    assert not page.evaluate("commands.some(m=>m.type==='restoreWindow')")
                page.evaluate('deliver', dict(request, type='targetSelected', epoch=epoch))
            if entry in ('picker', 'search'):
                assert page.evaluate("commands.filter(m=>m.type==='restoreWindow').length") == 1
            page.evaluate('deliver', status)
            page.evaluate('deliver', dict(status, type='pong', statusSeq=2))
            page.evaluate('deliver', dict(status, type='restoreWindow', restoreState='minimized', statusSeq=2))

            def restores():
                return page.evaluate("()=>commands.filter(m=>m.type==='restoreWindow')")

            assert restores() == [dict(type='restoreWindow', windowId=request['windowId'],
                                       media_epoch=media, generation=epoch)], entry
            expect(pill).to_be_hidden()
            expect(page.locator('#stateCard')).to_be_hidden()
            if entry == 'notification':
                page.evaluate('deliver', dict(status, type='restoreWindow', error='failed', statusSeq=3))
                expect(pill).to_have_text('恢复窗口失败 · 点此重试')
                page.evaluate('deliver', dict(status, statusSeq=4))
                assert len(restores()) == 1
                pill.tap()
                assert len(restores()) == 2
            page.evaluate('deliver', dict(status, statusSeq=5, targetState='ready', inputReady=True))
            page.evaluate('async args=>feed(await records(args))', dict(id=1, mediaEpoch=media, epoch=epoch))
            claim = page.wait_for_function("media=>commands.find(m=>m.type==='acquire'&&m.media_epoch===media)",
                                           arg=media).json_value()
            if claim.get('refresh'):
                # The long picker animation can outlive the first proof.
                assert entry in ('search', 'picker') and claim['automatic'] and not claim.get('activate')
                page.evaluate('async args=>feed(await records(args))', dict(id=2, mediaEpoch=media, epoch=epoch))
            else:
                assert not claim['automatic'], entry
            grant(page, claim)
            expect(pill).to_be_hidden()
            count = len(restores())
            page.evaluate('deliver', dict(status, statusSeq=6))
            expect(pill).to_have_text('窗口已最小化 · 点此恢复')
            assert len(restores()) == count
            pill.tap()
            assert len(restores()) == count+1
            page.evaluate('deliver', dict(status, statusSeq=7, targetState='ready'))
            expect(pill).to_be_hidden()
            assert not page.evaluate('centralPrompts'), entry
            assert not errors, errors
        finally:
            context.close()


def check_landscape_sheets(browser, output=None):
    photos = []
    for theme in ('light', 'dark'):
        context, page, errors = setup(browser, theme, width=844, height=390, reduced_motion='no-preference')
        try:
            stage(page)
            settle(page.locator('#work'))
            stack = page.locator('#sheetStack')
            settings = page.locator('#overlaySheet')
            cdp = page.context.new_cdp_session(page)
            cdp.send('Animation.enable')
            cdp.send('Animation.setPlaybackRate', {'playbackRate': 0})

            def check_boundary(sheet):
                bounds = stack.evaluate("""s=>{
                  const b=s.getBoundingClientRect(),style=getComputedStyle(s);
                  const x=document.querySelector('#bar').getBoundingClientRect().left;
                  const r=getComputedStyle(document.querySelector('#work'),'::before');
                  return [b.left-x,b.top,b.bottom,b.right,style.overflow,
                    style.borderTopLeftRadius,style.borderBottomLeftRadius,r.borderTopLeftRadius,r.borderBottomLeftRadius];
                }""")
                assert bounds==[0,0,390,844,'hidden','62px','62px','62px','62px'], bounds
                # Hit-test both cutouts, including pixels within the moving
                # child's square trailing edge, against the fixed circular mask.
                assert sheet.evaluate("""el=>{
                  const b=el.parentElement.getBoundingClientRect(),r=62;
                  for(let x=2;x<r;x+=3)for(let y=2;y<r;y+=3){
                    if(Math.hypot(r-x,r-y)<r+1)continue;
                    for(const py of [b.top+y,b.bottom-y]){
                      if(el.parentElement.contains(document.elementFromPoint(b.left+x,py)))return false;
                    }
                  }
                  return true;
                }""")

            def slide(sheet, save=False):
                page.wait_for_function("""id=>document.getElementById(id).getAnimations()
                  .some(a=>a.effect.getKeyframes().some(k=>k.transform))""", arg=sheet.get_attribute('id'))
                poses = sheet.evaluate("""el=>{
                  const animations=el.getAnimations(), box=el.parentElement.getBoundingClientRect();
                  for(const a of animations)a.pause();
                  const poses=[0,.08,.18,.32,.55,.9,1].map(t=>{
                    for(const a of animations)a.currentTime=a.effect.getTiming().duration*t;
                    const b=el.getBoundingClientRect();
                    return [b.x-box.x,b.top-box.top,b.width-box.width,b.height-box.height];
                  });
                  for(const a of animations)a.currentTime=a.effect.getTiming().duration*.26;
                  return poses;
                }""")
                axis = 1 if sheet is settings else 0
                extent = stack.bounding_box()['height' if axis else 'width']
                assert all(abs(p[1-axis])+abs(p[2])+abs(p[3])<.1 for p in poses), poses
                assert poses[0][axis]>=extent-1 and poses[-1][axis]<.01, poses
                assert all(a[axis]>=b[axis] for a,b in zip(poses, poses[1:])), poses
                check_boundary(sheet)
                assert .1*extent < poses[3][axis] < .9*extent
                if save and output:
                    photos.append(shoot(page))
                page.evaluate("""()=>document.querySelector('#sheetStack').getAnimations({subtree:true})
                  .forEach(a=>a.finish())""")
                check_boundary(sheet)
                assert sheet.bounding_box()==stack.bounding_box()
                if save and output:
                    photos.append(shoot(page))

            page.locator('#more').tap()
            slide(settings, save=True)
            check_settings(settings, remote=True)
            assert settings.locator('.sh-head').bounding_box()['y']==16
            assert settings.locator('.sh-body').evaluate('e=>e.scrollHeight===e.clientHeight')
            for row in settings.locator('.settings-row:visible').all():
                box = row.bounding_box()
                height = 58 if row.evaluate("e=>e.classList.contains('settings-choice-row')") else 48
                assert box['height']==height and box['y']+box['height']<=390-16, box
            page.locator('#shortcuts').tap()
            slide(page.locator('#shortcutSheet'))
            cdp.send('Animation.setPlaybackRate', {'playbackRate': 1})
            cdp.detach()
            page.keyboard.press('Escape')
            expect(page.locator('#shortcutSheet')).to_be_hidden()
            settle(settings)
            event = touch_points(page)
            event('Start', (600,36))
            event('Move', (600,92))
            event('Move', (600,190))
            page.wait_for_function("()=>document.querySelector('#overlaySheet').getBoundingClientRect().y>60")
            check_boundary(settings)
            event('End')
            expect(settings).to_be_hidden()
            assert not errors, errors
        finally:
            context.close()
    if output:
        montage(photos, output/'06-landscape-settings-clip.png', columns=2)
    print('Landscape sheet stack clips both 62px arcs during vertical entry, nesting and dismissal. Six rows fit.')


def check_dock_catch(browser, output=None):
    # Give the two simulated windows distinct contents even at identical sizes.
    art = WINDOW_ART.replace("'远程协作方案'", "epoch===14?'项目文档':'远程协作方案'").replace(
        "'#272a31'", "epoch===14?'#384357':'#272a31'").replace(
        "'一、目标与范围'", "epoch===14?'一、目录与版本':'一、目标与范围'")
    context, page, errors = setup(browser, 'light', reduced_motion='no-preference', window_art=art)
    try:
        windows = [{**row, 'app': app, 'label': title, 'iconPngHd': fixture_icon(app.lower()).split(',')[1]}
                   for row, app, title in zip(CATALOG['windows'], ('ChatGPT', 'Orca'), ('远程协作方案', '项目文档'))]
        page.evaluate('deliver', {**CATALOG, 'windows': windows})
        _, request = pending_switch(page)
        touch = touch_points(page)

        def present(request, epoch):
            page.evaluate('deliver', dict(request, type='targetSelected', epoch=epoch))
            page.evaluate('async ([mediaEpoch,epoch])=>feed(await records({id:1,mediaEpoch,epoch}))',
                          [request['media_epoch'], epoch])
            expect(page.locator('#plane canvas')).to_be_visible()

        def flick(destination):
            before = page.evaluate("commands.filter(m=>m.type==='selectTarget').length")
            box = page.locator('#pick').bounding_box()
            x, y = box['x']+box['width']-10, box['y']+box['height']/2
            touch('Start', (x,y))
            touch('Move', (x-40,y))
            touch('End')
            sent = page.evaluate("commands.filter(m=>m.type==='selectTarget')")
            assert len(sent)==before+1 and sent[-1]['windowId']==destination, sent
            icon = page.locator('.switch-symbol .win-icon')
            expect(icon).to_have_attribute('data-source', destination)
            assert_app_icon(icon)
            return sent[-1]

        present(request, 12)
        expect(page.locator('#switchMotion')).to_be_hidden()
        expect(page.locator('#switchStill')).to_be_hidden()
        assert_app_icon(page.locator('#activeIcon .win-icon'))
        dock = page.locator('#activeIcon').bounding_box()
        hold_next_switch(page)
        first = flick('editor')
        page.wait_for_function('()=>heldSwitch')
        frames = sample_held_hand(page, dock=True)
        assert_eye_clearance(frames)
        start, contact, pinch, release, flicked, landed = (frames[i] for i in (0,18,21,34,36,45))
        assert math.dist(start['icon'], [dock['x']+dock['width']/2, dock['y']+dock['height']/2]) < .1
        assert all(a['icon'][1]>b['icon'][1] for a,b in zip(frames[:18],frames[1:19]))
        assert .84 < start['iconScale'] < .86 and 1.03 < contact['iconScale'] < 1.05
        assert start['icon'][1]-contact['icon'][1]>350
        x0,y0 = start['icon']
        x1,y1 = contact['icon']
        sag = max(abs((x-x0)*(y1-y0)-(y-y0)*(x1-x0)) / math.dist(start['icon'],contact['icon'])
                  for x,y in (f['icon'] for f in frames[:18]))
        assert 22 < sag < 26, sag
        assert max(math.hypot(*f['tip']) for f in frames) < 51
        errors_px = [math.dist(f['tip'], f['anchor']) for f in frames[18:35]]
        assert max(errors_px)<.1, errors_px
        assert all(f['opacity']==0 for f in frames[:11]) and contact['opacity']==1
        assert pinch['span'] < contact['span'] and release['span'] > pinch['span']+20
        assert abs(flicked['tilt']+18)<.1 and frames[45]['opacity']==0
        assert frames[5]['lookY']>2 and frames[41]['lookY']<-1 and abs(frames[-1]['lookY'])<.1
        assert 18<=frames[37]['lip']<=20 and frames[37]['bend']>2 and frames[-1]['lip']==28
        assert math.dist(landed['icon'], landed['target'])<2
        # Replace the pending selection before even its first reply, and
        # prove that a late receipt cannot take the new artwork or target.
        page.evaluate('()=>heldSwitch.animations.forEach(a=>a.currentTime=225)')
        second = flick('browser')
        page.evaluate('deliver', dict(first, type='targetSelected', epoch=13))
        expect(page.locator('#cTargetName')).to_have_text('项目文档')
        expect(page.locator('.switch-symbol .win-icon')).to_have_attribute('data-source', 'browser')
        assert page.evaluate('heldSwitch.artwork.every(a=>a.playState==="idle")')
        present(second, 14)
        expect(page.locator('#switchMotion')).to_be_hidden()
        page.wait_for_timeout(480)
        seam_error=page.evaluate('''()=>{
          const mid=e=>{const r=e.getBoundingClientRect();return r.y+r.height/2};
          return Math.max(Math.abs(mid(split)-mid(seamMouth)),Math.abs(mid(bar)-mid(seamMouth)),
            Math.abs(parseFloat(document.querySelector('#screen').style.getPropertyValue('--pad-top'))-
              bar.getBoundingClientRect().top+document.querySelector('#screen').getBoundingClientRect().top));
        }''')
        assert seam_error <= 1,seam_error
        expect(page.locator('#switchStill')).to_be_hidden()
        if output:
            # Seek the actual animations so screenshot latency never drops a frame.
            cdp = page.context.new_cdp_session(page)
            cdp.send('Animation.enable')
            cdp.send('Animation.setPlaybackRate', {'playbackRate': 0})
            pictures, delays = [], []
            try:
                pictures.append(shoot(page).quantize(colors=256))
                delays.append(350)
                present(flick('editor'), 15)
                for i in range(22):
                    page.evaluate("""async ms=>{
                      for(const a of document.getAnimations()){
                        const end=a.effect.getComputedTiming().endTime;
                        if(!Number.isFinite(end))continue;
                        const t=a.effect.target.id==='plane'?ms-456:ms;
                        if(t>=end)a.finish();
                        else a.currentTime=Math.max(0,t);
                      }
                      await new Promise(requestAnimationFrame);
                    }""", i*1000/30)
                    pictures.append(shoot(page).quantize(colors=256))
                    delays.append((30,40,30)[i%3])
                delays[-1] = 460
                expect(page.locator('#switchMotion')).to_be_hidden()
                pictures[0].save(output/'05-dock-quick-switch-catch.gif', save_all=True,
                                 append_images=pictures[1:], duration=delays, loop=0)
            finally:
                cdp.send('Animation.setPlaybackRate', {'playbackRate': 1})
                cdp.detach()
        assert not errors, errors
        print(f'Dock: {start["icon"][1]:.1f} to {contact["icon"][1]:.1f}px, '
              f'max grasp error {max(errors_px):.5f}px, pending retarget passed')
    finally:
        context.close()


def check_picker_swing(browser):
    context, page, errors = setup(browser, 'light', reduced_motion='no-preference')
    try:
        hold_next_switch(page)
        _, request = pending_switch(page)
        assert request['windowId'] == 'browser'
        page.wait_for_function('()=>heldSwitch')
        assert page.evaluate('heldSwitch.artwork.every(a=>a.currentTime===0)')
        assert page.locator('#switchMotion').get_attribute('data-origin') == 'picker'
        assert page.locator('.switch-hand').evaluate("""hand=>{
          const animation=hand.getAnimations()[0], frames=animation.effect.getKeyframes();
          return animation.effect.getTiming().duration===1360 &&
            [.14,.34,.54,.61,.775].every(t=>frames.some(f=>f.offset===t)) &&
            getComputedStyle(hand.parentNode).maskImage==='none';
        }""")
        assert page.locator('#switchMotion').evaluate("el=>getComputedStyle(el).pointerEvents==='none'")
        page.evaluate('()=>heldSwitch.animations.forEach(a=>a.currentTime=195)')
        page.locator('#windowSearch').tap()
        expect(page.locator('#switchMotion')).to_be_hidden()
        expect(page.locator('#windowSearch')).to_be_focused()
        assert not errors, errors
    finally:
        context.close()


def check_protected_switch(browser):
    for status in ({'type': 'pong', 'mediaProtected': True},
                   {'type': 'targetSelected', 'targetState': 'protected', 'statusSeq': 1, 'mediaProtected': True}):
        context, page, errors = setup(browser, 'light', reduced_motion='no-preference')
        try:
            _, switch = pending_switch(page)
            if status['type']=='targetSelected':
                # Deliver the receipt at the handoff, before the short reveal removes the old frame.
                page.evaluate("""async message=>{
                  const tray=document.querySelector('#filmstripTray');
                  const observer=new MutationObserver(()=>{
                    if(tray.classList.contains('is-shown'))return;
                    observer.disconnect();
                    window.protectedHandoff=!document.querySelector('#switchStill').hidden;
                    deliver(message);
                  });
                  observer.observe(tray,{attributeFilter:['class']});
                  await feed(await records({id:1,mediaEpoch:message.media_epoch,epoch:message.epoch}));
                }""", {**switch, 'epoch': 12, **status})
                page.wait_for_function('()=>window.protectedHandoff!==undefined')
                assert page.evaluate('window.protectedHandoff'), 'No frozen frame at handoff'
            else:
                expect(page.locator('#filmstripTray')).to_be_hidden()
                expect(page.locator('#switchStill')).to_be_visible()
                page.evaluate('deliver', status)
            expect(page.locator('#switchStill')).to_be_hidden(timeout=800)
            assert page.locator('#switchStill').evaluate('c=>c.width===0&&c.height===0')
            expect(page.locator('#plane canvas')).to_be_hidden()
            expect(page.locator('#dynamicPill')).to_contain_text('电脑已锁定')
            expect(page.locator('#keyboard')).to_be_disabled()
            assert not errors, errors
        finally:
            context.close()


def check_cancelled_switch(browser):
    for first_frame in (False, True):
        context, page, errors = setup(browser, 'light', reduced_motion='no-preference')
        try:
            previous, switch = pending_switch(page)
            sample = 'c=>Array.from(c.getContext("2d").getImageData(5,5,1,1).data)'
            still = page.locator('#switchStill')
            pixels = still.evaluate(sample)
            late_frame = "async epoch=>feed(await records({id:1,mediaEpoch:epoch,epoch:12,color:'#00ff00'}))"
            if first_frame:
                page.evaluate(late_frame, switch['media_epoch'])
            page.keyboard.press('Escape')
            expect(page.locator('#switchMotion')).to_be_hidden()
            page.evaluate('deliver', {**switch, 'type': 'targetSelected', 'epoch': 12})
            page.evaluate(late_frame, switch['media_epoch'])
            expect(page.locator('#cTargetName')).to_have_text(previous, timeout=800)
            expect(still).to_be_visible()
            assert still.evaluate(sample) == pixels
            expect(page.locator('#plane canvas')).to_be_hidden()
            assert page.evaluate("epoch=>!commands.some(m=>m.type==='acquire'&&m.media_epoch===epoch)", switch['media_epoch'])
            rollback = page.wait_for_function("""epoch=>commands.find(m=>m.type==='selectTarget'&&
                m.windowId==='editor'&&m.media_epoch>epoch)""", arg=switch['media_epoch']).json_value()
            page.evaluate('deliver', {**rollback, 'type': 'targetSelected', 'epoch': 13})
            page.evaluate("async epoch=>feed(await records({id:1,mediaEpoch:epoch,epoch:13}))", rollback['media_epoch'])
            expect(page.locator('#switchStill')).to_be_hidden()
            claim = page.wait_for_function("epoch=>commands.find(m=>m.type==='acquire'&&m.media_epoch===epoch)",
                                           arg=rollback['media_epoch']).json_value()
            assert claim['windowId'] == 'editor' and claim['automatic'] is True
            grant(page, claim)
            expect(page.locator('#cTargetName')).to_have_text(previous)
            assert not errors, errors
        finally:
            context.close()


def check_host_protection_during_rollback(browser):
    for kind in ('pong', 'targetStatus'):
        context, page, errors = setup(browser, 'light', reduced_motion='no-preference')
        try:
            page.evaluate('deliver', {**CATALOG, 'continuity': 'v1'})
            previous, switch = pending_switch(page)
            reply = {**switch, 'type': 'targetSelected', 'epoch': 12}
            page.evaluate('deliver', reply)
            page.keyboard.press('Escape')
            page.wait_for_function("""epoch=>commands.some(m=>m.type==='selectTarget'&&
                m.windowId==='editor'&&m.media_epoch>epoch)""", arg=switch['media_epoch'])
            still = page.locator('#switchStill')
            expect(still).to_be_visible()
            expect(page.locator('#cTargetName')).to_have_text(previous)
            page.evaluate('deliver', {**reply, 'targetState': 'protected', 'mediaProtected': True, 'statusSeq': 1})
            expect(still).to_be_visible()
            page.evaluate('deliver', {'type': kind, 'windowId': switch['windowId'], 'media_epoch': switch['media_epoch'],
                                      'targetState': 'protected', 'statusSeq': 2, 'hostInstanceId': 'desktop',
                                      **({'mediaProtected': True} if kind=='pong' else {})})
            cleared = still.evaluate('c=>c.hidden&&c.width===0&&c.height===0')
            assert cleared, f'{kind} left the abandoned switch snapshot visible'
            expect(page.locator('#plane canvas')).to_be_hidden()
            expect(page.locator('#dynamicPill')).to_contain_text('电脑已锁定')
            expect(page.locator('#keyboard')).to_be_disabled()
            assert not errors, errors
        finally:
            context.close()


def check_view_only_while_host_locked(browser):
    context, page, errors = setup(browser, 'light')
    try:
        page.evaluate('deliver', {**CATALOG, 'continuity': 'v1'})
        stage(page)
        page.locator('#more').tap()
        check_settings(page.locator('#overlaySheet'), remote=True)
        page.evaluate('deliver', {'type': 'targetStatus', 'targetState': 'protected', 'statusSeq': 10,
                                  'hostInstanceId': 'desktop', 'viewOnly': True, 'mediaProtected': True})
        expect(page.locator('#dynamicPill')).to_contain_text('电脑已锁定')
        expect(page.locator('#plane canvas')).to_be_hidden()
        expect(page.locator('#keyboard')).to_be_disabled()
        assert not errors, errors
    finally:
        context.close()


def check_stale_host_protection_after_recovery(browser):
    context, page, errors = setup(browser, 'light')
    try:
        page.evaluate('deliver', {**CATALOG, 'continuity': 'v1'})
        stage(page)
        canvas = page.locator('#plane canvas')
        status = {'type': 'targetStatus', 'hostInstanceId': 'desktop'}
        protected = {**status, 'targetState': 'protected', 'mediaProtected': True}
        page.evaluate('deliver', {**protected, 'statusSeq': 9})
        expect(canvas).to_be_hidden()
        page.evaluate('deliver', {**status, 'targetState': 'ready', 'statusSeq': 11})
        page.wait_for_function('()=>hello.media_epoch>1')
        page.evaluate("async()=>feed(await records({id:1,epoch:12,color:'#325a81'}))")
        claim = page.wait_for_function("()=>commands.find(m=>m.type==='acquire'&&m.epoch===12)").json_value()
        grant(page, claim)
        pixel = 'c=>Array.from(c.getContext("2d").getImageData(5,5,1,1).data)'
        restored = canvas.evaluate(pixel)
        assert restored[3] == 255
        for kind in ('pong', 'targetStatus'):
            page.evaluate('deliver', {**protected, 'type': kind, 'statusSeq': 10,
                                      'windowId': 'editor', 'media_epoch': claim['media_epoch']})
            assert canvas.evaluate(pixel) == restored
            expect(canvas).to_be_visible()
            expect(page.locator('#dynamicPill')).to_be_hidden()
            expect(page.locator('#keyboard')).to_be_enabled()
        page.locator('#trackpad').tap()
        page.wait_for_function("epoch=>commands.some(m=>m.type==='tap'&&m.media_epoch===epoch)",
                               arg=claim['media_epoch'])
        assert not errors, errors
    finally:
        context.close()


def check_feel(browser, output, settings_shots=()):
    with workspace(browser, enter=False, batch3=True, scale=2 if output else 1) as (page, host):
        cast = page.context.new_cdp_session(page)
        recording = []
        if output:
            def capture(frame):
                cast.send('Page.screencastFrameAck', {'sessionId': frame['sessionId']})
                recording.append((frame['metadata']['timestamp'], base64.b64decode(frame['data'])))
            cast.on('Page.screencastFrame', capture)
            cast.send('Page.startScreencast', {'format': 'jpeg', 'quality': 90, 'maxWidth': 390, 'maxHeight': 844})
        expect(page.locator('#choices .app-slide[aria-label^="Terminal"]')).to_be_visible()
        page.evaluate("""()=>{
          document.querySelector('#bar').addEventListener('animationstart',event=>{
            if(event.animationName==='landing-arch-enter'&&event.pseudoElement==='::before')window.sharedLandingArch=true;
          });
        }""")
        if output:
            page.wait_for_timeout(260)
        choose(page, 'Terminal', 'fixture')
        expect(page.locator('#keyboard')).to_be_enabled()
        assert not page.evaluate('firstHand')
        page.wait_for_function('()=>window.sharedLandingArch')
        page.locator('#bar').evaluate('bar=>Promise.allSettled(bar.getAnimations().map(a=>a.finished))')
        stage = page.locator('#stage')
        start_height = stage.bounding_box()['height']

        page.evaluate("""()=>{
          const stage=document.querySelector('#stage'),bar=document.querySelector('#bar');
          const hand=document.querySelector('.switch-hand'),plane=document.querySelector('#plane');
          const slit=document.querySelector('.switch-seam');
          const old=document.querySelector('#switchStill'),next=plane.querySelector('canvas');
          const eyes=document.querySelector('#seamEyes'),split=document.querySelector('#split');
          const tray=document.querySelector('#filmstripTray'),find=tray.querySelector('.window-find');
          window.switchFrames=[];
          function sample(now){
            const sweep=hand.getAnimations()[0],flip=stage.getAnimations()[0],reveal=plane.getAnimations()[0];
            const stageBox=stage.getBoundingClientRect(),barBox=bar.getBoundingClientRect();
            const timing=sweep?.effect.getTiming();
            const phase=timing?(sweep.currentTime-timing.delay)/timing.duration:null;
            const handBox=hand.getBoundingClientRect(),eyeBox=eyes.getBoundingClientRect();
            const slitBox=slit.getBoundingClientRect(),m=new DOMMatrix(getComputedStyle(hand).transform);
            const eyeGaze=eyes.querySelector('.seam-eyes-gaze');
            const pixel=old.hidden?null:[...old.getContext('2d').getImageData(3,3,1,1).data];
            switchFrames.push({wall:(performance.timeOrigin+now)/1000,phase,pixel,concealed:plane.classList.contains('switch-concealed'),
              next:!next.hidden,h:stageBox.height,bar:barBox.top,stageBottom:stageBox.bottom,
              hand:handBox.toJSON(),eyeBox:eyeBox.toJSON(),slitX:slitBox.x+slitBox.width/2,seam:slitBox.y+slitBox.height/2,
              tilt:Math.atan2(m.b,m.a)*180/Math.PI,pupils:eyes.querySelector('.seam-eyes-lids').getBoundingClientRect().toJSON(),
              eyeOpacity:Number(getComputedStyle(eyes).opacity),opacity:Number(getComputedStyle(hand).opacity),
              gaze:new DOMMatrix(getComputedStyle(eyeGaze).transform).m41,
              eyes:eyes.getBoundingClientRect().top,split:split.getBoundingClientRect().top,
              flip:flip?.effect.getTiming().duration??null,reveal:reveal?.effect.getTiming().duration??null,
              closing:!tray.classList.contains('is-shown'),find:Number(getComputedStyle(find).opacity)});
            if(sweep||!switchFrames.some(row=>row.flip)||flip)requestAnimationFrame(sample);
          }
          requestAnimationFrame(sample);
        }""")
        choose(page, 'Notes', 'orca', open_picker=True)
        expect(page.locator('#switchMotion')).to_be_visible()
        expect(page.locator('#switchStill')).to_be_hidden()
        page.wait_for_function('()=>switchFrames.some(row=>row.flip)&&switchFrames.at(-1).flip===null&&switchFrames.at(-1).phase===null')
        expected_height = stage.bounding_box()['height']
        assert expected_height-start_height > 30
        page.wait_for_function("""()=>{
          const grip=document.querySelector('#split').getBoundingClientRect();
          const mouth=document.querySelector('#seamMouth').getBoundingClientRect();
          return Math.abs(grip.top+grip.height/2-mouth.top-mouth.height/2)<1;
        }""", timeout=1000)
        frames = page.evaluate('switchFrames')
        seeking = [f for f in frames if f['phase'] is not None and .14 <= f['phase'] < .61]
        assert max(f['slitX'] for f in seeking)-min(f['slitX'] for f in seeking) > 145
        assert all(f['eyeOpacity'] < .01 for f in seeking)
        # The release cue and the sweep are sampled on separate compositor clocks.
        handoff = next(frame for frame in frames if frame['phase'] is not None and frame['closing'])
        assert handoff['phase'] >= .775 - 20 / 1360, handoff
        before_throw = [frame for frame in frames if frame['phase'] is not None and
                        0 <= frame['phase'] < .7 and not frame['closing']]
        assert len(before_throw) >= 8
        assert len({tuple(frame['pixel']) for frame in before_throw}) == 1
        assert all(frame['pixel'][3] == 255 and frame['concealed'] for frame in before_throw)
        assert any(frame['next'] and frame['phase'] < .61 for frame in before_throw)
        assert all(abs(frame['h']-start_height)<1 for frame in before_throw)
        during_flip = [frame for frame in frames if frame['flip']]
        assert len({round(frame['h']) for frame in during_flip}) >= 6
        assert all(frame['flip'] == 280 for frame in during_flip)
        assert any(frame['reveal'] == 280 and frame['pixel'][3] == 255 for frame in during_flip)
        assert all(frame['next'] and not frame['concealed'] for frame in during_flip)
        closing = [frame['find'] for frame in during_flip if frame['closing']]
        assert closing and closing[-1] == 0 and closing == sorted(closing, reverse=True), closing
        assert all(abs((f['bar']-f['stageBottom'])-(during_flip[-1]['bar']-during_flip[-1]['stageBottom']))<1.5
                   for f in during_flip)
        for feature in ('eyes', 'split'):
            assert abs((during_flip[-1][feature]-during_flip[0][feature]) -
                       (during_flip[-1]['bar']-during_flip[0]['bar'])) < 2

        page.locator('#more').tap()
        settings = page.locator('#overlaySheet')
        check_settings(settings, remote=True)
        expect(page.locator('#actionsSheet')).to_be_hidden()
        settings.evaluate('el=>Promise.allSettled(el.getAnimations().map(a=>a.finished))')
        if output:
            page.wait_for_timeout(580)
            cast.send('Page.stopScreencast')
        page.evaluate('history.back()')
        expect(settings).to_be_hidden()
        expect(page.locator('#keyboard')).to_be_enabled()

        pad = page.locator('#trackpad').bounding_box()
        left, right = pad['x'] + 17, pad['x'] + pad['width'] - 17
        middle, comfort = pad['x'] + pad['width']/2, pad['y'] + pad['height']*.59
        event = touch_points(page)
        def wheels():
            return [m['wheelDelta'] for m in host.messages if m['type'] == 'wheel']

        for side in (left, right):
            top = pad['y'] + pad['height']*.12
            moves = sum(m['type'] == 'move' for m in host.messages)
            event('Start', (side, top))
            event('Move', (side, top+34))
            event('End')
            page.wait_for_timeout(60)
            assert not wheels() and sum(m['type'] == 'move' for m in host.messages) > moves
        # Anchor a 19ms touch cadence to Chrome's real pointerdown timestamp.
        # DevTools round trips must not turn a flick into a slow drag or a
        # pause before lift (the production inertia cutoff is 85ms).
        page.evaluate("""()=>{
          const pad=document.querySelector('#trackpad');
          pad.addEventListener('pointerdown',e=>{
            if(e.isPrimary)window.stroke={start:performance.timeOrigin+e.timeStamp};
          });
          pad.addEventListener('pointermove',e=>{if(e.isPrimary)stroke.move=e.timeStamp});
          pad.addEventListener('pointerup',e=>{if(e.isPrimary)stroke.liftGap=e.timeStamp-stroke.move});
        }""")

        def flick_scroll(points, edge=None):
            def contacts(i):
                return [dict(x=x,y=y,id=j) for j,(x,y) in enumerate(points(i),1)]
            cast.send('Input.dispatchTouchEvent', dict(type='touchStart', touchPoints=contacts(0)))
            if edge:
                expect(page.locator('#trackpad')).to_have_attribute('data-edge-scroll', edge)
            start = page.evaluate('stroke.start')
            for i in range(1, 5):
                cast.send('Input.dispatchTouchEvent', dict(type='touchMove', touchPoints=contacts(i),
                          timestamp=(start+i*19)/1000))
            cast.send('Input.dispatchTouchEvent', dict(type='touchEnd', touchPoints=[], timestamp=(start+95)/1000))
            active = len(wheels())
            assert 0 <= page.evaluate('stroke.liftGap') < 85
            # Sample real paint opportunities, including at least two 24ms
            # wheel intervals even when Chrome drops animation frames.
            page.evaluate("""()=>new Promise(resolve=>{
              const start=performance.now();
              let frames=0;
              function sample(now){
                if(++frames>=4&&now-start>=115)resolve();
                else requestAnimationFrame(sample);
              }
              requestAnimationFrame(sample);
            })""")
            assert len(wheels()) > active+1, 'No inertial tail after lift'
            return active

        edge_shot = None
        for name, side, direction in (('left', left, 1), ('right', right, -1)):
            n = len(wheels())
            flick_scroll(lambda i: [(side, comfort+direction*i*13)], name)
            assert all(direction*d > 0 for d in wheels()[n:]) and any(abs(d)<120 for d in wheels()[n:])
            event('Start', (middle, comfort))
            count = len(wheels())
            page.wait_for_timeout(155)
            assert len(wheels()) == count, 'New touch did not brake momentum'
            event('End')
            if output and not edge_shot:
                event('Start', (side, comfort))
                page.wait_for_timeout(110)
                edge_shot = shoot(page)
                event('End')

        def pair(y):
            return (middle-30, y), (middle+30, y)
        active = flick_scroll(lambda i: pair(comfort-14*i))
        assert all(n<0 for n in wheels()[active:])
        page.wait_for_timeout(380)
        assert len(wheels()) > active

        event('Start', (middle, comfort))
        event('Move', (middle+28, comfort-6))
        event('Move', (middle+62, comfort-9))
        page.wait_for_timeout(365)
        expect(page.locator('#focusZoom')).to_be_hidden()
        event('Move', (middle+63, comfort-9))
        for i in (64, 65, 66):
            page.wait_for_timeout(36)
            event('Move', (middle+i, comfort-9))
        page.wait_for_timeout(125)
        expect(page.locator('#focusZoom')).to_be_hidden()
        wait_for_zoom(page, 2)
        expect(page.locator('#focusReticle')).to_be_visible()
        event('Move', (middle+115, comfort-8))
        wait_for_zoom(page, 1)
        event('End')

        taps = sum(m['type']=='tap' for m in host.messages)
        event('Start', *pair(comfort))
        page.wait_for_timeout(100)
        expect(page.locator('#focusZoom')).to_be_hidden()
        wait_for_zoom(page, 2)
        expect(page.locator('#focusZoom')).to_have_text('2.0×')
        focus_shot = shoot(page) if output else None
        event('End')
        wait_for_zoom(page, 1)
        assert sum(m['type']=='tap' for m in host.messages) == taps

        host.frame_delay = 3
        choose(page, 'Terminal', 'fixture', open_picker=True)
        expect(page.locator('#switchMotion')).to_be_visible()
        expect(page.locator('#switchMotion')).to_be_hidden()
        expect(page.locator('#switchStill')).to_be_visible()
        assert page.locator('#plane').evaluate("el=>el.classList.contains('switch-concealed')")
        expect(page.locator('#switchStill')).to_be_hidden()
        expect(page.locator('#keyboard')).to_be_enabled()

        host.frame_delay = 0
        page.emulate_media(reduced_motion='reduce')
        choose(page, 'Notes', 'orca', open_picker=True)
        expect(page.locator('#keyboard')).to_be_enabled()
        expect(page.locator('#switchStill')).to_be_hidden()
        expect(page.locator('#switchMotion')).to_be_hidden()
        assert stage.bounding_box()['height'] == expected_height
        assert stage.evaluate('el=>el.getAnimations().length') == 0
        page.locator('#more').tap()
        privacy = settings.locator('#privacyMode')
        privacy.tap()
        expect(privacy).to_have_attribute('aria-checked', 'true')
        expect(page.locator('#privacyCurtain')).to_be_visible()
        expect(page.locator('#keyboard')).to_be_disabled()
        privacy.tap()
        expect(privacy).to_have_attribute('aria-checked', 'false')
        expect(page.locator('#keyboard')).to_be_enabled()
        privacy.tap()
        settings.locator('[data-back]').tap()
        page.locator('#privacyCurtain').tap()
        expect(page.locator('#privacyCurtain')).to_be_hidden()
        page.locator('#more').tap()
        expect(privacy).to_have_attribute('aria-checked', 'false')
        settings.locator('[data-open="connectionSheet"]').tap()
        connection = page.locator('#connectionSheet')
        expect(connection.locator('#reconnectStage')).to_be_visible()
        connection.locator('[data-back]').tap()
        settings.locator('#control').tap()
        expect(page.locator('#screen')).to_have_class('landing')
        expect(settings).to_be_hidden()

        if output:
            montage([*settings_shots, edge_shot, focus_shot], output / '01-settings-flat-and-dual-scroll.png')
            targets = [min(before_throw, key=lambda row: abs(row['phase']-t)) for t in (.15,.30,.50,.675)]
            targets.append(next(row for row in reversed(during_flip) if row['reveal']))
            images = [Image.open(BytesIO(min(recording, key=lambda entry: abs(entry[0]-row['wall']))[1])).convert('RGB') for row in targets]
            montage(images, output / '02-switch-no-blackout-storyboard.png')
            save_feel_loop(recording, output / '03-batch3-feel-loop.gif')
        print('Batch 3 headless production page passed first entry, early/late swap, FLIP, flat settings, dual-edge inertia and 2× focus')


def save_feel_loop(recording, path):
    timestamps = [timestamp for timestamp, _ in recording]
    frames = []
    source = 0
    for frame in range(math.ceil((timestamps[-1]-timestamps[0])*24)+1):
        at = timestamps[0]+frame/24
        while source+1<len(timestamps) and timestamps[source+1]<=at:
            source += 1
        frames.append(Image.open(BytesIO(recording[source][1])).convert('RGB').quantize(colors=256))
    # GIF stores centiseconds. Four 40 ms frames and one 50 ms frame
    # followed by another 40 ms frame average exactly 24 fps.
    durations = [50 if i % 6 == 5 else 40 for i in range(len(frames))]
    frames[0].save(path, save_all=True, append_images=frames[1:], duration=durations, loop=0)


def exercise(browser, output=None):
    sockets = SOCKETS.replace("JSON.stringify({type:'pong'})",
                              "JSON.stringify({type:'pong',nonce:message.nonce})")
    artwork = WINDOW_ART.replace("!roi && kind === 'jpeg'", "!roi && kind === 'jpeg' && mediaEpoch !== 2")
    sockets = sockets.replace("  const image = await", artwork + "  const image = await")
    context, page, _ = fixture(browser, init=sockets, replies=[(200, SESSION)],
                               mock_socket=False, dpr=2 if output else 1)
    page.route('**/v2/status', lambda route: route.fulfill(json=CATALOG['status'], headers={'X-NX': '2'}))
    page.set_default_timeout(5000)
    errors = []
    page.on('pageerror', lambda error: errors.append(str(error)))
    cdp = context.new_cdp_session(page)
    recording = []
    if output:
        def capture(frame):
            try:
                cdp.send('Page.screencastFrameAck', {'sessionId': frame['sessionId']})
            except Error:
                if not page.is_closed():
                    raise
            recording.append((frame['metadata']['timestamp'], base64.b64decode(frame['data'])))
        cdp.on('Page.screencastFrame', capture)
    page.goto(ORIGIN + '/')
    page.wait_for_function('() => !!window.ctl')
    listing = {**CATALOG, 'continuity': 'v1'}
    listing['windows'] = [*listing['windows'], *(
        {'id': f'result-{i}', 'kind': 'window', 'app': '浏览器', 'label': f'回归结果 {i:02d}', 'control': True}
        for i in range(16)
    )]
    page.evaluate('deliver', listing)
    home = page.locator('#windowHome')
    search = page.locator('#windowSearch')
    home_find = home.locator('.window-find')
    results = page.locator('#choices .win-index')
    expect(home.locator('.window-find')).to_be_visible()
    expect(page.locator('#homeSettings')).to_be_visible()
    if output:
        expect(page.locator('#startup')).to_be_hidden()
        page.wait_for_timeout(550)
        dark = shoot(page)
    page.emulate_media(color_scheme='light')
    expect(page.locator('html')).to_have_attribute('data-appearance', 'light')
    if output:
        page.wait_for_timeout(260)
        light = shoot(page)
        cast_options = {'format': 'jpeg', 'quality': 80, 'maxWidth': 390, 'maxHeight': 844}
        cdp.send('Page.startScreencast', cast_options)

    def back():
        page.evaluate('history.back()')

    def touch(kind, x=0, y=0):
        cdp.send('Input.dispatchTouchEvent', {
            'type': kind, 'touchPoints': [{'x': x, 'y': y}] if kind != 'touchEnd' else []})

    def swipe(x, y, dx, dy, snapshot=False, pull=None):
        touch('touchStart', x, y)
        for i in range(1, 7):
            touch('touchMove', x + dx*i/6, y + dy*i/6)
        if pull:
            wait_bar(page, pull, 56, 7)
        shot = shoot(page) if snapshot else None
        touch('touchEnd')
        return shot

    def command(kind, count=1):
        return page.wait_for_function(
            '([type,n])=>commands.filter(m=>m.type===type).length>=n&&commands.filter(m=>m.type===type).at(-1)',
            arg=[kind, count]).json_value()

    page.locator('#homeSettings').tap()
    settings = page.locator('#overlaySheet')
    check_settings(settings, remote=False)
    settle(settings)
    baseline = settings.locator('.sh-head').bounding_box()['y'] - settings.bounding_box()['y']
    home_back = assert_header_icon(settings, '[data-back]', 'left')
    settings.locator('[data-open="aboutSheet"]').tap()
    expect(page.locator('#aboutSheet.is-shown')).to_be_visible()
    back()
    expect(page.locator('#overlaySheet.is-shown')).to_be_visible()
    back()
    expect(settings).to_be_hidden()
    expect(home.locator('.sh-handle')).to_have_count(0)
    home_anchor = assert_search_arch(home, False, baseline)
    if output:
        collapsed_shot = shoot(page)
    record_search_motion(home.locator('.window-search-dock'))
    home_find.tap()
    expect(search).to_be_focused()
    assert_search_motion(page, opening=True)
    search.fill('work')
    expect(results.locator('.win-row')).to_have_count(1)
    search.fill('workspacex')
    expect(results.locator('.win-row')).to_have_count(0)
    search.fill('workspace')
    expect(results.locator('[data-target=terminal]')).to_be_visible()
    assert assert_search_arch(home, True, baseline) == home_anchor
    search_shot = shoot(page) if output else None
    page.emulate_media(color_scheme='dark')
    expect(page.locator('html')).to_have_attribute('data-appearance', 'dark')
    assert assert_search_arch(home, True, baseline) == home_anchor
    dark_search_shot = shoot(page) if output else None
    page.emulate_media(color_scheme='light')
    expect(page.locator('html')).to_have_attribute('data-appearance', 'light')
    home_find.tap()
    expect(search).not_to_be_focused()
    expect(search).to_have_value('workspace')
    expect(home_find).to_have_attribute('aria-expanded', 'true')
    expect(results.locator('.win-row')).to_have_count(1)
    page.touchscreen.tap(195, 780)
    assert_search_closed(page, home)
    expect(home.locator('.app-wheel')).to_be_visible()
    home_find.tap()
    expect(search).to_be_focused()
    settle(home.locator('.window-search-dock'))
    record_search_motion(home.locator('.window-search-dock'))
    home_find.tap()
    assert_search_closed(page, home)
    assert_search_motion(page, opening=False)
    assert assert_search_arch(home, False, baseline) == home_anchor
    home_find.tap()
    search.fill('workspace')
    box = results.bounding_box()
    page.touchscreen.tap(box['x'] + box['width']/2, box['y'] + box['height'] - 12)
    assert_search_closed(page, home)

    home_find.tap()
    search.fill('远程协作方案')
    expect(results.locator('.win-row')).to_have_count(1)
    home_find.tap()
    expect(search).not_to_be_focused()
    grant(page, select_editor(page))
    expect(search).to_have_value('')
    bar_shots = check_bar_morph(page, bool(output))
    page.locator('#keyboard').tap()
    page.locator('#systemText').fill('草稿保持')
    back()
    expect(page.locator('#kbdSheet')).to_be_hidden()
    page.locator('#more').tap()
    expect(page.locator('#overlaySheet.is-shown')).to_be_visible()
    settings.evaluate('el=>Promise.allSettled(el.getAnimations().map(a=>a.finished))')
    sheet_top = settings.bounding_box()['y']
    child = page.locator('#aboutSheet')
    page.evaluate('''()=>{
      overlaySheet.querySelector('[data-open="aboutSheet"]').click();
      window.sheetTransitions=[...aboutSheet.getAnimations(),...overlaySheet.getAnimations({subtree:true})];
      for(const animation of sheetTransitions){
        animation.pause();
        animation.currentTime=animation.effect.getTiming().duration*.35;
      }
    }''')
    expect(child).to_have_class('overlay-sheet is-shown')
    assert page.evaluate("sheetTransitions.filter(a=>a.effect.getKeyframes().some(k=>k.transform)).length") == 2
    paused = page.evaluate("""()=>['#overlaySheet','#aboutSheet'].map(id=>
      new DOMMatrix(getComputedStyle(document.querySelector(id)).transform).m41)""")
    assert paused[0] < 0 < paused[1]
    assert_sheet_arch(shoot(page), sheet_top)
    page.evaluate('sheetTransitions.forEach(transition => transition.play())')
    child.evaluate('el=>Promise.allSettled(el.getAnimations().map(a=>a.finished))')
    rect = child.bounding_box()
    right_shot = swipe(rect['x'] + 95, rect['y'] + 24, 170, 1, True)
    assert_sheet_arch(right_shot, rect['y'])
    expect(page.locator('#overlaySheet.is-shown')).to_be_visible()
    settings.evaluate('el=>Promise.allSettled(el.getAnimations().map(a=>a.finished))')
    rect = settings.locator('.sh-handle').bounding_box()
    down_shot = swipe(rect['x'] + rect['width']/2, rect['y'] + 4, 0, 135, bool(output),
                      pull='#overlaySheet .sh-handle')
    expect(settings).to_be_hidden()

    status_seq = 0
    def status(state, *, kind='pong', epoch=11, media_epoch=1, **extra):
        nonlocal status_seq
        status_seq += 1
        page.evaluate('deliver', dict(type=kind, windowId='editor', media_epoch=media_epoch,
                                      epoch=epoch, generation=epoch, protection=epoch,
                                      targetState=state, hostInstanceId='desktop', statusSeq=status_seq, **extra))

    page.locator('#more').tap()
    check_settings(settings, remote=True)
    settle(settings)
    remote_baseline = settings.locator('.sh-head').bounding_box()['y'] - settings.bounding_box()['y']
    remote_back = assert_header_icon(settings, '[data-back]', 'left')
    remote_right = assert_header_icon(settings, '#control')
    expect(settings.locator('#full')).to_have_count(0)
    assert_icon_alignment(home_back, remote_back, same_sheet_top=False)
    assert bar_style(page, '#overlaySheet .sh-handle') == bar_style(page, '#inputBar #pick', '::after')
    settings_shots = []
    if output:
        settings_shots.append(shoot(page))
    page.emulate_media(color_scheme='dark')
    expect(page.locator('html')).to_have_attribute('data-appearance', 'dark')
    settle(settings)
    assert bar_style(page, '#overlaySheet .sh-handle') == bar_style(page, '#inputBar #pick', '::after')
    if output:
        settings_shots.append(shoot(page))
    page.emulate_media(color_scheme='light')
    for name, right in (('shortcutSheet', '#newShortcut'), ('accountSheet', '#scan'),
                        ('connectionSheet', '[data-close]'), ('aboutSheet', '[data-close]')):
        settings.locator(f'[data-open="{name}"]').tap()
        nested = page.locator('#' + name)
        expect(nested).to_be_visible()
        settle(nested)
        assert_icon_alignment(remote_back, assert_header_icon(nested, '[data-back]', 'left'))
        assert_icon_alignment(remote_right, assert_header_icon(nested, right))
        nested.locator('[data-back]').tap()
        expect(settings).to_be_visible()
    back()
    expect(settings).to_be_hidden()
    page.locator('#pick').tap()
    picker = page.locator('#filmstripTray')
    picker_anchor = assert_search_arch(picker, False, remote_baseline)
    assert_icon_alignment(home_anchor, picker_anchor, same_sheet_top=False)
    assert_icon_alignment(remote_right, picker_anchor)
    assert bar_style(page, '#filmstripTray .sh-handle') == bar_style(page, '#inputBar #pick', '::after')
    picker_find = picker.locator('.window-find')
    picker_find.tap()
    search.fill('项目文档')
    assert assert_search_arch(picker, True, remote_baseline) == picker_anchor
    picker_shot = shoot(page) if output else None
    search.fill('回归结果')
    expect(results.locator('.win-row')).to_have_count(16)
    box = results.bounding_box()
    x = box['x'] + box['width']/2
    swipe(x, box['y'] + 190, 0, -130)
    page.wait_for_function("()=>document.querySelector('#choices .win-index').scrollTop>20")
    settle(results)
    expect(search).to_have_value('回归结果')
    expect(picker_find).to_have_attribute('aria-expanded', 'true')
    results.evaluate('el => el.scrollTop=0')
    swipe(x, box['y'] + 30, 0, 145)
    expect(picker).to_be_visible()
    expect(picker_find).to_have_attribute('aria-expanded', 'true')
    expect(search).to_have_value('回归结果')
    page.keyboard.press('Escape')
    assert_search_closed(page, picker)
    assert assert_search_arch(picker, False, remote_baseline) == picker_anchor

    picker_find.tap()
    search.fill('项目文档')
    page.wait_for_function("()=>history.state.layers.at(-1)==='search'")
    back()
    assert_search_closed(page, picker)
    expect(picker).to_be_visible()

    picker_find.tap()
    search.fill('项目文档')
    settle(picker)
    grip = picker.locator('.sh-handle').bounding_box()
    swipe(grip['x'] + grip['width']/2, grip['y'] + grip['height']/2, 0, 150)
    expect(picker).to_be_hidden()
    assert_search_closed(page, picker)
    page.locator('#pick').tap()
    assert_search_closed(page, picker)
    back()
    expect(picker).to_be_hidden()

    status('input_unavailable', kind='viewOnly', viewOnly=True)
    expect(page.locator('#keyboard')).to_be_disabled()
    expect(page.locator('#plane canvas')).to_be_visible()
    status('ready', kind='viewOnly', epoch=12, viewOnly=False)
    page.evaluate('async () => feed(await records({id:2,epoch:12}))')
    grant(page, command('acquire', 2))
    if output:
        cdp.send('Page.stopScreencast')
    page.evaluate('async () => feed(await records({id:3,epoch:12,shape:[2400,1440],overlay:true}))')
    box = page.locator('#trackpad').bounding_box()
    touch('touchStart', box['x'] + box['width']/2, box['y'] + box['height']/2)
    expect(page.locator('#cursorCue')).to_be_visible()
    touch('touchEnd')
    if page.locator('#kbdSheet').get_attribute('inert') is not None:
        page.locator('#keyboard').tap()
    expect(page.locator('#systemText')).to_have_value('草稿保持')
    page.locator('#fnKey').tap()
    arrow = page.locator('#arrowKeys [data-key=ArrowRight]')
    expect(arrow).to_be_visible()
    expect(arrow).to_be_enabled()
    page.locator('#kbdSheet').evaluate('sheet=>Promise.allSettled(sheet.getAnimations({subtree:true}).map(a=>a.finished))')
    page.evaluate("""() => {
      const send=ctl.send.bind(ctl);
      ctl.send=raw=>{
        send(raw);const m=JSON.parse(raw);
        if(m.type==='key')setTimeout(()=>{
          deliver({...m,type:'ack'});
          window.keyAck=m.seq;
        },65);
      };
    }""")
    arrow.tap()
    first_key = command('key')
    page.wait_for_function('seq=>window.keyAck===seq', arg=first_key['seq'])
    page.evaluate('async () => feed(await records({id:4,epoch:12,shape:[2400,1440],overlay:true}))')
    expect(arrow).to_be_enabled()
    rect = arrow.bounding_box()
    touch('touchStart', rect['x'] + rect['width']/2, rect['y'] + rect['height']/2)
    command('key', 2)
    page.evaluate('async () => feed(await records({id:5,epoch:12,shape:[2400,1440],overlay:true}))')
    command('key', 4)
    touch('touchEnd')
    count = page.evaluate("commands.filter(m=>m.type==='key').length")
    page.wait_for_timeout(240)
    assert page.evaluate("commands.filter(m=>m.type==='key').length") == count

    page.evaluate('async () => feed(await records({id:6,epoch:12,shape:[2400,1440],overlay:true}))')
    page.locator('#commitText').tap()
    text = command('text')
    query = command('operationStatus')
    for key in ('operationId', 'segmentIndex', 'windowId', 'media_epoch', 'generation'):
        assert text[key] == query[key]
    page.evaluate('deliver', {'type': 'operationReceipt', 'windowId': 'editor',
                             'operationId': text['operationId'], 'segmentIndex': text['segmentIndex'],
                             'operationStatus': 'unknown'})
    expect(page.locator('#systemText')).to_have_value('草稿保持')

    page.locator('#resumeInput').tap()
    if page.locator('#kbdSheet').get_attribute('inert') is not None:
        page.locator('#keyboard').tap()
    uploads = []
    def save(route):
        request = route.request.post_data_json
        uploads.append(request['action'])
        payload = base64.urlsafe_b64decode(request.get('bytes', '') + '===')
        reply = {'ok': True, 'received': request.get('offset', 0) + len(payload)}
        if request['action'] == 'finish':
            reply.update(name='计划.txt', reference='D:\\Inbox\\计划.txt')
        route.fulfill(json=reply, headers={'X-NX': '2'})
    page.route('**/v2/files/upload', save)
    page.locator('#files').tap()
    with page.expect_file_chooser() as chooser:
        page.locator('#chooseFile').tap()
    command('mediaPause')
    chooser.value.set_files({'name': '计划.txt', 'mimeType': 'text/plain', 'buffer': b'plan'})
    picker_resume = command('mediaResume')
    status('ready', kind='mediaResume', epoch=13, visibilitySeq=picker_resume['visibilitySeq'], mediaPaused=False)
    page.evaluate('async () => feed(await records({id:6,epoch:13}))')
    grant(page, command('acquire', 3))
    path_input = command('text', 2)
    expect(page.locator('#composerStatus,#fileTotal')).to_have_count(0)
    assert path_input['value'].startswith('"D:\\Inbox\\')
    page.evaluate('m=>deliver({...m,type:"rejected",error:"focus_denied"})', path_input)
    expect(page.locator('#transferList .file-entry')).to_have_count(1)
    expect(page.locator('#systemText')).to_have_value('草稿保持')
    assert uploads.count('finish') == 1

    back()
    expect(page.locator('#kbdSheet')).to_be_hidden()
    page.locator('#more').tap()
    settings.locator('[data-open="connectionSheet"]').tap()
    page.evaluate("""() => {
      Object.defineProperty(document,'hidden',{configurable:true,value:true});
      document.dispatchEvent(new Event('visibilitychange'));
    }""")
    paused = command('mediaPause', 2)
    expect(page.locator('#connectionSheet.is-shown')).to_be_visible()
    page.evaluate("""() => {
      Object.defineProperty(document,'hidden',{configurable:true,value:false});
      document.dispatchEvent(new Event('visibilitychange'));
    }""")
    resumed = command('mediaResume', 2)
    assert resumed['visibilitySeq'] > paused['visibilitySeq']
    status('capture_wait', kind='mediaResume', epoch=13, visibilitySeq=resumed['visibilitySeq'], mediaPaused=False)
    expect(page.locator('#connectionSheet.is-shown')).to_be_visible()
    assert not page.locator('#systemText').evaluate('el=>document.activeElement===el')
    back()
    expect(page.locator('#overlaySheet.is-shown')).to_be_visible()
    back()
    expect(settings).to_be_hidden()
    if page.locator('#kbdSheet').get_attribute('inert') is None:
        back()
        expect(page.locator('#kbdSheet')).to_be_hidden()

    def choose(target, epoch, serial):
        page.locator('#pick').tap()
        expect(page.locator('#filmstripTray .window-find')).to_be_visible()
        if output:
            sheet = page.locator('#filmstripTray')
            sheet.evaluate('el=>Promise.allSettled(el.getAnimations().map(a=>a.finished))')
            montage([light, dark, shoot(page)], output / '01-landing-unified-light-dark.png')
        page.locator('#filmstripTray .window-find').tap()
        page.locator('#windowSearch').fill('项目文档')
        row = page.locator(f'#choices [data-target={target}]')
        box = row.bounding_box()
        page.mouse.move(box['x'] + box['width']/2, box['y'] + box['height']/2)
        page.mouse.down()
        expect(search).not_to_be_focused()
        expect(search).to_have_value('项目文档')
        expect(row).to_be_visible()
        page.mouse.up()
        select = command('selectTarget', serial)
        assert select['windowId'] == target
        page.evaluate('deliver', dict(select, type='targetSelected', epoch=epoch))
        page.evaluate("async ([mediaEpoch,epoch]) => feed(await records({id:1,mediaEpoch,epoch,color:'#273a51'}))",
                      [select['media_epoch'], epoch])
        expect(page.locator('#plane canvas')).to_be_visible()
        return select

    if output:
        cdp.send('Page.startScreencast', cast_options)
    choose('browser', 12, 1)
    expect(page.locator('#filmstripTray')).to_be_hidden()
    assert_search_closed(page, picker)
    box = page.locator('#pick').bounding_box()
    swipe(box['x'] + max(4, box['width'] - 12), box['y'] + box['height']/2, -37, 0)
    flashed = command('selectTarget', 2)
    assert flashed['windowId'] == 'editor'
    expect(page.locator('#switchMotion')).to_be_visible()
    page.evaluate('deliver', dict(flashed, type='targetSelected', epoch=13))
    page.evaluate('async mediaEpoch => feed(await records({id:1,mediaEpoch,epoch:13}))', flashed['media_epoch'])
    expect(page.locator('#plane canvas')).to_be_visible()
    expect(page.locator('#switchMotion')).to_be_hidden()
    expect(page.locator('#switchStill')).to_be_hidden()
    if output:
        cdp.send('Page.stopScreencast')

    status('minimized', epoch=13, media_epoch=flashed['media_epoch'])
    expect(page.locator('#dynamicPill')).to_have_text('窗口已最小化 · 点此恢复')
    expect(page.locator('#switchMotion')).to_be_hidden()
    page.locator('#dynamicPill').tap()
    assert command('restoreWindow')['generation'] == 13
    status('protected', epoch=13, media_epoch=flashed['media_epoch'], mediaProtected=True)
    expect(page.locator('#plane canvas')).to_be_hidden()
    assert page.evaluate("document.querySelector('#plane canvas').getContext('2d').getImageData(0,0,1,1).data[3]") == 0
    expect(page.locator('#dynamicPill')).to_contain_text('电脑已锁定')
    page.evaluate('deliver', {'type': 'pong', 'targetState': 'capture_wait',
                             'hostInstanceId': 'desktop', 'statusSeq': status_seq+1})
    page.wait_for_function('()=>opens>=2')
    page.wait_for_function('()=>hello.media_epoch>3')
    active_epoch = page.evaluate('hello.media_epoch')
    status_seq += 1
    status('destroyed', epoch=13, media_epoch=active_epoch, targetGone=active_epoch)
    expect(page.locator('#dynamicPill')).to_have_text('窗口已关闭')
    expect(page.locator('#dynamicPill')).to_be_visible()
    back()
    expect(page.locator('#screen')).to_have_class('landing')

    page.evaluate('deliver', {'type': 'busy', 'reason': 'taken_over'})
    expect(page.locator('#controlBusy')).to_be_visible()
    count = len(page.evaluate("commands.filter(m=>m.csrf)"))
    page.wait_for_timeout(950)
    assert len(page.evaluate("commands.filter(m=>m.csrf)")) == count
    page.locator('#takeover').tap()
    page.wait_for_function("()=>commands.some(m=>m.csrf&&m.takeover===true)")
    assert not errors, errors
    print(f'Search stayed inside both arches with 24px gutters and settings baselines '
          f'{baseline:g}px / {remote_baseline:g}px in all four states')
    print(f'Headers use 42px targets and 19px icons with stroke 2. Right center x={remote_right["cx"]:g}px, '
          f'y={remote_right["relativeY"]:g}px from each sheet top. Search SVG inset 11.5px on three sides.')
    if output:
        montage([search_shot, collapsed_shot, down_shot, right_shot, picker_shot],
                output / '02-search-morph-and-gestures.png')
        montage([collapsed_shot, search_shot, dark_search_shot, picker_shot],
                output / '04-search-arch-clearance.png')
        montage(bar_shots, output / '05-dynamic-bar-morph.png')
        frames = []
        start = recording[0][0]
        for index, (timestamp, image) in enumerate(recording):
            if index and timestamp-recording[index-1][0] > .27:
                start += timestamp-recording[index-1][0]-.27
            target = round((timestamp-start)*24)
            if target < len(frames):
                continue
            frame = Image.open(BytesIO(image)).convert('RGB').quantize(colors=40)
            if frames:
                frames.extend([frames[-1]] * (target-len(frames)))
            frames.append(frame)
        frames[0].save(output / '03-item211-interactions.gif', save_all=True,
                       append_images=frames[1:], duration=[50 if i%6 == 5 else 40 for i in range(len(frames))],
                       loop=0, optimize=True)
    context.close()
    print('Item 211 Chrome navigation, gestures, input and continuity passed')
    return settings_shots


def check_theme_and_tray(browser, output=None):
    context, page, errors = setup(browser, 'light', reduced_motion='no-preference')
    try:
        toggle = page.locator('#homeTheme')
        gear = page.locator('#homeSettings')
        tray_app = {'id': 'tray:flclash', 'kind': 'tray', 'name': 'FlClash', 'label': 'FlClash',
                    'iconDataUrl': fixture_icon('flclash')}
        windows = [
            {**CATALOG['windows'][0], 'app': 'ChatGPT', 'iconPngHd': fixture_icon('chatgpt').split(',')[1]},
            {**CATALOG['windows'][1], 'app': 'Orca', 'label': 'ChatGPTnx',
             'iconPngHd': fixture_icon('orca').split(',')[1]},
        ]
        listing = {**CATALOG, 'windows': windows, 'trayApps': [tray_app], 'continuity': 'v1'}
        page.evaluate('deliver', listing)
        home = page.locator('#windowHome')
        row = page.locator('#choices [data-target="tray:flclash"]')
        search = page.locator('#windowSearch')
        pill = page.locator('#dynamicPill')

        def check_home_icons():
            settle(home)
            expect(home.locator('.app-caption')).to_have_text('ChatGPT')
            for name in ('ChatGPT', 'Orca', 'FlClash'):
                assert_app_icon(home.get_by_role('button', name=f'{name}，1 个窗口').locator('.win-icon'))
            carousel_photo = shoot(page) if output else None
            home.locator('.window-find').tap()
            for target in ('editor', 'browser', 'tray:flclash'):
                assert_app_icon(page.locator(f'#choices [data-target="{target}"] .win-icon'))
            settle(home)
            if output:
                photos.extend((carousel_photo, shoot(page)))
            search.press('Escape')
            expect(home.locator('.app-wheel')).to_be_visible()

        settle(page.locator('.c-top'))
        metrics = page.locator('.home-actions > button').evaluate_all("""buttons=>buttons.map(button=>{
          const svg=button.querySelector('svg'),box=button.getBoundingClientRect(),ink=svg.getBoundingClientRect();
          return [box.x,box.y,box.width,box.height,ink.width,ink.height,parseFloat(getComputedStyle(svg).strokeWidth)];
        })""")
        assert all(icon[2:] == [42, 42, 19, 19, 2] for icon in metrics), metrics
        assert metrics[0][1] == metrics[1][1] and metrics[1][0] - metrics[0][0] == 44, metrics
        expect(toggle).to_have_attribute('aria-label', '切换到深色')
        settle(page.locator('.c-top'))
        photos = []
        check_home_icons()
        toggle.tap()
        expect(page.locator('html')).to_have_attribute('data-appearance', 'dark')
        expect(toggle).to_have_attribute('aria-label', '切换到浅色')
        assert page.evaluate("localStorage.getItem('nx-mobile-appearance')") == 'dark'
        check_home_icons()
        if output:
            montage(photos, output / '01-landing-theme-toggle.png', columns=2)
        gear.tap()
        settings = page.locator('#overlaySheet')
        expect(settings.locator('#theme [data-value=dark]')).to_have_attribute('aria-checked', 'true')
        settings.locator('#theme [data-value=light]').tap()
        settings.locator('[data-back]').tap()
        expect(toggle).to_have_attribute('aria-label', '切换到深色')
        expect(page.locator('html')).to_have_attribute('data-appearance', 'light')

        page.locator('#windowHome .window-find').tap()
        search.fill('不匹配')
        expect(row).to_have_count(0)
        search.fill('flclash')
        expect(row).to_contain_text('托盘')
        assert_app_icon(row.locator('.tray-art'))
        page.locator('html').evaluate("root=>root.dataset.appearance='dark'")
        assert_app_icon(row.locator('.tray-art'))
        page.locator('html').evaluate("root=>root.dataset.appearance='light'")
        expect(page.locator('#choices .win-row')).to_have_count(1)
        row.tap()
        page.wait_for_function("()=>commands.some(m=>m.type==='wakeTrayApp'&&m.id==='tray:flclash')")
        page.evaluate('deliver', {'type': 'trayWakeResult', 'id': tray_app['id'], 'ok': False,
                                 'reason': '应用暂无可用窗口'})
        expect(pill).to_have_text('应用暂无可用窗口')
        search.fill('远程协作方案')
        stage(page)
        assert_app_icon(page.locator('#activeIcon .win-icon'))
        page.locator('#pick').tap()
        page.locator('#filmstripTray .window-find').tap()
        search.fill('托盘')
        expect(row).to_be_visible()
        assert_app_icon(row.locator('.tray-art'))
        row.tap()
        page.wait_for_function("()=>commands.filter(m=>m.type==='wakeTrayApp').length===2")
        page.evaluate('deliver', {**listing, 'windows': [*listing['windows'],
                      {'id': 'unrelated', 'kind': 'window', 'label': 'Other app'}]})
        assert not page.evaluate("commands.some(m=>m.type==='selectTarget')")
        page.evaluate('deliver', {**listing, 'trayApps': [], 'windows': [*listing['windows'],
                      {'id': 'tray-window', 'kind': 'window', 'app': 'FlClash', 'label': 'FlClash'}]})
        page.wait_for_function("()=>commands.some(m=>m.type==='selectTarget'&&m.windowId==='tray-window')")
        assert not errors, errors
    finally:
        context.close()


def check_landscape_notice(browser):
    check_notice_reach(browser, 844, 390, '任务已完成，点击查看结果')


def check_long_notice(browser):
    # The widest card puts the icon furthest from the pivot for the steepest throw.
    check_notice_reach(browser, 390, 844, '远程协作材料已经整理完成，点此打开文档。'*5)


def check_notice_reach(browser, width, height, text):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        stage(page)
        page.set_viewport_size({'width': width, 'height': height})
        settle(page.locator('#work'))
        hold_next_switch(page)
        page.evaluate('deliver', {'type':'hostNotification','id':'wide','app':'ChatGPT',
                                  'body':text,'windowId':'browser'})
        settle(page.locator('#island'))
        icon = page.locator('#dynamicPill .pill-icon').bounding_box()
        page.locator('#dynamicPill').tap()
        page.wait_for_function('()=>heldSwitch')
        if width > height:
            assert_notice_handoff(page, icon)
        else:
            frames = sample_held_hand(page)
            assert abs(frames[0]['icon'][0]-icon['x']-icon['width']/2) < .1
            assert_swing(frames, notice=True)
        assert not errors, errors
    finally:
        context.close()


def check_island_morph(browser):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        stage(page)
        settle(page.locator('#work'))
        island = page.locator('#island')
        for theme, ink in [('dark', 'rgb(242, 242, 245)'), ('light', 'rgb(22, 22, 24)')]:
            page.emulate_media(color_scheme=theme)
            expect(page.locator('html')).to_have_attribute('data-appearance', theme)
            page.evaluate('deliver', {'type':'hostNotification','id':'morph','app':'ChatGPT',
                                      'body':'任务已完成，点击查看结果','windowId':'browser'})
            for opening in (True, False):
                if not opening:
                    page.locator('#dynamicPill').press('Escape')
                samples = island.evaluate("""(el,opening)=>{
                  const surface=el.querySelector('#islandShape'),lip=document.querySelector('#split #seamMouth');
                  const button=el.querySelector('#dynamicPill');
                  const icon=button.querySelector('.pill-icon');
                  const animations=el.getAnimations({subtree:true});
                  const morph=surface.getAnimations()[0];
                  const {duration}=morph.effect.getTiming(),samples=[];
                  animations.forEach(a=>a.pause());
                  for(let ms=0;ms<duration;ms+=10){
                    for(const a of animations)a.currentTime=ms;
                    const box=surface.getBoundingClientRect(),style=getComputedStyle(surface);
                    samples.push({ms,w:box.width,h:box.height,x:box.x+box.width/2,y:box.y,
                      ink:style.backgroundColor,opacity:style.opacity,second:getComputedStyle(lip).visibility==='visible',
                      inset:opening?icon.getBoundingClientRect().left-box.left:0,
                      content:getComputedStyle(button).opacity});
                  }
                  for(const a of animations)a.finish();
                  return samples;
                }""", opening)
                assert len(samples) == (36 if opening else 26)
                for sample in samples:
                    assert sample['ink'] == ink and sample['opacity'] == '1' and not sample['second'], sample
                    assert abs(sample['x']-195)<.1 and abs(sample['y']-samples[0]['y'])<.1, sample
                if opening:
                    assert samples[0]['w'] == 28 and samples[0]['h'] == 4
                    assert all(s['inset']>0 for s in samples[9:])
                    assert 0 < float(samples[10]['content']) < float(samples[15]['content']) < 1
                    assert 1.014 < max(s['w'] for s in samples)/samples[-1]['w'] < 1.021
                else:
                    assert samples[-1]['w'] < 28.2 and samples[-1]['h'] < 4.2
                    expect(page.locator('#seamMouth')).to_be_visible()
                settle(island)
        assert not errors, errors
    finally:
        context.close()


def record_notice(page, notification, output):
    # Seek the live Chrome animations at 30 fps so PNG readback never drops a gesture.
    cdp = page.context.new_cdp_session(page)
    cdp.send('Animation.enable')
    cdp.send('Animation.setPlaybackRate', {'playbackRate': 0})
    frames, durations = [], []

    def capture(ms, delay):
        page.evaluate("""async time=>{
          for(const animation of document.getAnimations()){
            const {endTime}=animation.effect.getComputedTiming();
            if(!Number.isFinite(endTime))continue;
            const elapsed=animation.effect.target.id==='plane'?time-420:time;
            if(elapsed>=endTime)animation.finish();
            else animation.currentTime=Math.max(0,elapsed);
          }
          await new Promise(requestAnimationFrame);
        }""", ms)
        frame = Image.open(BytesIO(page.screenshot(clip=dict(x=0, y=0, width=390, height=370)))).convert('RGB')
        assert frame.size == (780, 740)
        frames.append(frame.quantize(colors=256))
        durations.append(delay)

    try:
        capture(0, 240)
        page.evaluate('deliver', notification)
        assert_app_icon(page.locator('#dynamicPill .pill-icon'), '10px')
        for i in range(13):
            capture(i*1000/30, (30,40,30)[i%3])
        capture(460, 520)
        box = page.locator('#dynamicPill').bounding_box()
        page.touchscreen.tap(box['x'] + box['width']/2, box['y'] + box['height']/2)
        assert_app_icon(page.locator('.switch-symbol .pill-icon'), '10px')
        command = page.evaluate("()=>commands.findLast(m=>m.type==='selectTarget')")
        assert command['windowId'] == notification['windowId']
        page.evaluate('deliver', dict(command, type='targetSelected', epoch=14))
        page.evaluate('async mediaEpoch=>feed(await records({id:1,mediaEpoch,epoch:14}))', command['media_epoch'])
        expect(page.locator('#plane canvas')).to_be_visible()
        for i in range(21):
            capture(i*1000/30, (30,40,30)[i%3])
        capture(750, 400)
        expect(page.locator('#switchMotion')).to_be_hidden()
    finally:
        cdp.send('Animation.setPlaybackRate', {'playbackRate': 1})
        cdp.detach()
    frames[0].save(output / '03-mouth-expressions-loop.gif', save_all=True,
                   append_images=frames[1:], duration=durations, loop=0)


def check_notification_island(browser, output=None):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        listing = {**CATALOG, 'continuity': 'v1'}
        page.evaluate('deliver', listing)
        stage(page)
        settle(page.locator('#work'))
        pill = page.locator('#dynamicPill')
        island = page.locator('#island')
        shape = page.locator('#islandShape')
        path = page.locator('#seamMouth path')
        wait_bar(page, '#split', 28, 4)
        expect(pill).to_be_hidden()
        photos = {'light': [], 'dark': []}

        def capture_tier():
            if not output:
                return
            for theme in photos:
                page.emulate_media(color_scheme=theme)
                expect(page.locator('html')).to_have_attribute('data-appearance', theme)
                settle(island)
                grip = page.locator('#split').bounding_box()
                image = shoot(page)
                assert image.width == 780
                seam = round((grip['y'] + grip['height'] / 2) * 2)
                photos[theme].append(image.crop((0, seam - 104, image.width, seam + 186)))

        capture_tier()
        page.evaluate("""async build=>{
          const {announcePill}=await import(`/assets/${build}/surface.js?v=${build}`);
          window.postFile=()=>announcePill({text:'文件已发送',icon:'file',feel:'smile'});
          document.querySelector('#trackpad').addEventListener('pointerdown',()=>window.padHit=true,{once:true});
          postFile();
          for(const anim of document.querySelector('#islandShape').getAnimations()){
            anim.pause();anim.currentTime=1;
          }
        }""", BUILD)
        pad = page.locator('#trackpad').bounding_box()
        page.touchscreen.tap(pad['x'] + pad['width']/2, pad['y'] + pad['height']*.55)
        assert page.evaluate('window.padHit===true')
        page.evaluate("document.querySelector('#islandShape').getAnimations().forEach(a=>a.play())")
        settle(island)
        expect(pill).to_have_text('文件已发送')
        assert 96 <= pill.bounding_box()['width'] < 160
        expect(pill).to_have_css('height', '30px')
        expect(pill).to_have_css('border-radius', '999px')
        capture_tier()

        def lock(protection=1):
            page.evaluate('deliver', {'type': 'targetStatus', 'windowId': 'editor', 'targetState': 'protected',
                                     'protection': protection, 'mediaProtected': True, 'statusSeq': 1,
                                     'hostInstanceId': 'fixture'})
        lock('elevated_window')
        expect(pill).to_contain_text('需管理员权限')
        expect(pill).to_have_css('height', '30px')
        capture_tier()
        notification = {'type': 'hostNotification', 'id': 'notification', 'app': 'ChatGPT',
                        'body': ('远程协作材料已经整理完成，点此打开文档。' * 11)[:200],
                        'windowId': 'browser', 'iconDataUrl': fixture_icon('chatgpt')}
        page.evaluate('deliver', notification)
        page.evaluate('postFile()')
        expect(pill).to_contain_text('需管理员权限')
        page.evaluate('deliver', {'type': 'pong', 'targetState': 'capture_wait',
                                 'hostInstanceId': 'fixture', 'statusSeq': 2})
        expect(pill.locator('.pill-app')).to_have_text('ChatGPT')

        def check_rich(long):
            assert_app_icon(pill.locator('.pill-icon'), '10px')
            settle(island)
            expect(pill).to_have_css('border-radius', '22px')
            expect(shape).to_have_css('border-radius', '22px')
            title, summary = pill.locator('.pill-app'), pill.locator('.pill-summary')
            for element, props in ((title, {'font-size': '13px', 'font-weight': '600', 'line-height': '16.25px',
                                            'text-overflow': 'ellipsis'}),
                                   (summary, {'font-size': '12px', 'font-weight': '400', 'line-height': '16.2px',
                                              'margin-top': '2px', '-webkit-line-clamp': '2'})):
                for name, value in props.items():
                    expect(element).to_have_css(name, value)
            geometry = pill.evaluate("""node=>{
              const bar=document.getElementById('bar'),paper=bar.getBoundingClientRect();
              const r=node.getBoundingClientRect(), s=node.querySelector('.pill-summary');
              const copy=s.parentElement.getBoundingClientRect();
              const icon=node.querySelector('.pill-icon').getBoundingClientRect();
              const arch=parseFloat(getComputedStyle(bar,'::before').borderTopLeftRadius);
              const radius=parseFloat(getComputedStyle(node).borderTopLeftRadius);
              const gutter=Math.min(r.left-paper.left,paper.right-r.right),clearance=8;
              const safe=Array.from({length:91},(_,degree)=>{
                const angle=degree*Math.PI/180;
                const x=gutter+radius*(1-Math.cos(angle))-clearance;
                const y=r.top-paper.top+radius*(1-Math.sin(angle))-clearance;
                return x>=0&&y>=0&&Math.hypot(Math.max(0,arch-x),Math.max(0,arch-y))<=arch;
              }).every(Boolean);
              return {width:r.width,height:r.height,limit:Math.min(292,paper.width-56),gutter,
                safe,
                clipped:s.scrollHeight>s.clientHeight,lines:Math.round(s.clientHeight/16.2),
                icon:[icon.width,icon.height,icon.left-r.left,copy.left-icon.right],
                iconCenter:icon.top+icon.height/2-r.top-r.height/2};
            }""")
            assert 56 <= geometry['height'] <= 62 and geometry['width'] <= geometry['limit'], geometry
            assert geometry['gutter'] >= 28 and geometry['safe'], geometry
            assert geometry['icon'] == [36, 36, 10, 10] and abs(geometry['iconCenter']) < .01, geometry
            assert geometry['clipped'] == long and geometry['lines'] == (2 if long else 1), geometry
            if long:
                assert geometry['width'] == geometry['limit'], geometry
            else:
                assert 200 <= geometry['width'] <= 240, geometry

        check_rich(long=True)
        for theme, fill, ink, secondary in (
            ('light', 'rgb(22, 22, 24)', 'rgb(255, 255, 255)', 'rgba(255, 255, 255, 0.74)'),
            ('dark', 'rgb(242, 242, 245)', 'rgb(17, 17, 20)', 'rgb(82, 82, 91)'),
        ):
            page.emulate_media(color_scheme=theme)
            expect(shape).to_have_css('background-color', fill)
            expect(pill.locator('.pill-app')).to_have_css('color', ink)
            expect(pill.locator('.pill-summary')).to_have_css('color', secondary)
        capture_tier()
        page.set_viewport_size({'width': 320, 'height': 720})
        expect(pill).to_have_css('max-width', '264px')
        check_rich(long=True)
        page.set_viewport_size({'width': 390, 'height': 844})
        expect(pill).to_have_css('max-width', '292px')

        touch = touch_points(page)
        box = pill.bounding_box()
        x, y = box['x'] + box['width']/2, box['y'] + box['height']/2
        touch('Start', (x, y))
        touch('Move', (x+35, y))
        touch('End')
        expect(pill).to_have_text('文件已发送')
        expect(pill).to_be_hidden()

        page.emulate_media(color_scheme='light')
        page.evaluate('deliver', {**notification, 'body': '任务已完成，点击查看结果'})
        check_rich(long=False)
        artwork = pill.locator('.pill-icon').bounding_box()
        x, y = round(artwork['x'] * 2), round(artwork['y'] * 2)
        shot = shoot(page)
        assert shot.width == 780
        assert max(shot.getpixel((x + 1, y + 1))) < 40
        assert min(shot.getpixel((x + 2, y + 36))) > 240
        if output:
            capture_tier()
            # Keep the short card before the long card for both themes.
            for images in photos.values():
                images[-2], images[-1] = images[-1], images[-2]
            montage(photos['light'] + photos['dark'], output / '02-dynamic-island-tiers.png', columns=5)
        page.emulate_media(color_scheme='dark')
        page.evaluate('deliver', {**notification, 'iconDataUrl': None})
        expect(pill.locator('.pill-icon')).to_have_text('C')
        hold_next_switch(page)
        page.evaluate("""msg=>{
          deliver(msg);
          for(const el of document.querySelectorAll('#islandShape,#dynamicPill'))
            for(const anim of el.getAnimations()){anim.pause();anim.currentTime=1}
        }""", {**notification, 'body': '任务已完成，点击查看结果'})
        assert_app_icon(pill.locator('.pill-icon'), '10px')
        assert pill.evaluate("""el=>{
          const r=el.getBoundingClientRect();
          return document.elementFromPoint(r.x+r.width/2,r.y+r.height/2)===el&&
            getComputedStyle(el).opacity==='0';
        }""")
        box = pill.bounding_box()
        page.touchscreen.tap(box['x'] + box['width']/2, box['y'] + box['height']/2)
        page.wait_for_function("()=>commands.some(m=>m.type==='selectTarget'&&m.windowId==='browser')")
        expect(pill).to_be_hidden()
        expect(page.locator('#switchMotion')).to_be_visible()
        page.wait_for_function('()=>heldSwitch')
        assert_app_icon(page.locator('.switch-symbol .pill-icon'), '10px')
        notice = sample_held_hand(page)
        assert_swing(notice, notice=True)
        page.evaluate('()=>heldSwitch.animations.forEach(animation=>animation.play())')

        def finish_switch(window_id, epoch):
            selected = page.wait_for_function(
                "id=>commands.findLast(m=>m.type==='selectTarget'&&m.windowId===id)", arg=window_id).json_value()
            page.evaluate('deliver', dict(selected, type='targetSelected', epoch=epoch))
            page.evaluate("async ([mediaEpoch,epoch])=>feed(await records({id:1,mediaEpoch,epoch}))",
                          [selected['media_epoch'], epoch])
            expect(page.locator('#plane canvas')).to_be_visible()
            expect(page.locator('#switchMotion')).to_be_hidden()
            expect(page.locator('#seamEyes')).to_have_class('is-visible')
            claim = page.wait_for_function("""([selected, epoch])=>commands.find(m=>
              m.type==='acquire'&&m.windowId===selected.windowId&&
              m.media_epoch===selected.media_epoch&&m.epoch===epoch)""",
              arg=[selected, epoch]).json_value()
            grant(page, claim)

        finish_switch('browser', 12)
        pill.evaluate("el=>el.dir='rtl'")
        hold_next_switch(page)
        page.evaluate('deliver', {**notification, 'body': '任务已完成，点击查看结果', 'windowId': 'editor'})
        assert_app_icon(pill.locator('.pill-icon'), '10px')
        settle(island)
        icon = pill.locator('.pill-icon').bounding_box()
        pill.tap()
        page.wait_for_function('()=>heldSwitch')
        assert_notice_handoff(page, icon)
        page.evaluate('()=>heldSwitch.animations.forEach(animation=>animation.play())')
        finish_switch('editor', 13)
        pill.evaluate("el=>el.removeAttribute('dir')")
        if output:
            record_notice(page, {**notification, 'body': '任务已完成，点击查看结果', 'windowId': 'terminal'}, output)
        page.evaluate("()=>{window.oldControl=ctl;ctl.onclose({code:1006})}")
        expect(pill).to_have_text('正在重连电脑…')
        assert path.evaluate("el=>el.getAnimations().some(a=>a.effect.getTiming().iterations===Infinity)")
        page.wait_for_function("()=>ctl!==oldControl")
        page.evaluate('deliver', listing)
        expect(pill).to_have_text('连接已恢复')
        assert path.evaluate("el=>el.getAnimations().some(a=>a.effect.getTiming().duration===380)")
        lock()
        expect(pill).to_have_text('电脑已锁定')
        assert not errors, errors
    finally:
        context.close()


def check_tray_wake_receipt(browser):
    context, page, errors = setup(browser, 'light')
    try:
        page.evaluate('deliver', {'type': 'hostNotification', 'app': 'FlClash', 'body': '已就绪',
                                 'trayAppId': 'tray:flclash'})
        page.locator('#dynamicPill').tap()
        page.wait_for_function("()=>commands.some(m=>m.type==='wakeTrayApp'&&m.id==='tray:flclash')")
        page.evaluate('deliver', {'type': 'trayWakeResult', 'id': 'tray:other', 'ok': True, 'windowId': 'wrong'})
        assert page.evaluate('typeof hello') == 'undefined'
        page.evaluate('deliver', {'type': 'trayWakeResult', 'id': 'tray:flclash', 'ok': True, 'windowId': 'new'})
        page.wait_for_function("()=>window.hello?.windowId==='new'")
        assert not errors, errors
    finally:
        context.close()


def check_draft_freshness(browser):
    context, page, errors = setup(browser, 'light')
    try:
        page.evaluate('deliver', {**CATALOG, 'continuity': 'v1'})
        page.locator('#choices [data-target=editor]').tap()
        media = page.wait_for_function('()=>window.hello?.media_epoch').json_value()
        field, commit = page.locator('#systemText'), page.locator('#commitText')
        attachment = page.locator('#attachments .attachment')
        pill = page.locator('#dynamicPill')
        draft = '保留图片和草稿'
        uploads, finishes = [], []

        def save(route):
            data = route.request.post_data_json
            uploads.append(data['action'])
            if data['action']=='finish':
                finishes.append(route)
                return
            payload = base64.urlsafe_b64decode(data.get('bytes', '')+'===')
            route.fulfill(json={'ok': True, 'received': data.get('offset', 0)+len(payload)}, headers={'X-NX':'2'})

        def command(kind, n=1):
            return page.wait_for_function(
                "([kind,n])=>commands.filter(m=>m.type===kind)[n-1]", arg=[kind,n]).json_value()

        def paint(id):
            page.evaluate('async id=>feed(await records({id,epoch:1}))', id)

        def status(seq, reason, **extra):
            page.evaluate('deliver', dict(type='targetStatus', windowId='editor', state='VIEWING',
                hostInstanceId='desktop', statusSeq=seq, revision=seq, epoch=1, generation=1,
                media_epoch=media, protection=1, targetState=reason, inputReady=reason=='ready') | extra)

        def recover(n, frame, revision):
            if n!=3: paint(frame)
            claim = command('acquire', n)
            if n==3: paint(frame)
            assert (claim['epoch'],claim['media_epoch'],claim['frameId'])==(1,media,frame-1 if n==3 else frame)
            assert claim['automatic']==(n==2) and bool(claim.get('activate'))==(n==3)
            page.evaluate("""([claim,revision])=>deliver({...claim,type:'acquired',state:'CONTROLLING',
                inputAck:'lease-v1',leaseId:'type-'+revision,revision})""", [claim,revision])
            expect(page.locator('#keyboard')).to_be_enabled()

        def retained():
            expect(field).to_have_value(draft)
            expect(attachment).to_have_count(1)
            expect(page.locator('#resumeInput')).to_have_count(0)
            assert not page.evaluate("commands.some(m=>m.type==='text')")

        recover(1,1,1)
        page.locator('#keyboard').tap()
        field.fill(draft)
        page.route('**/v2/files/upload', save)
        page.locator('#files').tap()
        with page.expect_file_chooser() as chooser:
            page.locator('#chooseFile').tap()
        command('mediaPause')
        image = base64.b64decode(fixture_icon('chatgpt').split(',')[1])+bytes(65536)
        chooser.value.set_files({'name':'图片.png', 'mimeType':'image/png', 'buffer':image})
        resume = command('mediaResume')
        status(2, 'ready', type='mediaResume', visibilitySeq=resume['visibilitySeq'], mediaPaused=False)
        recover(2,2,3)
        expect(commit).to_be_enabled()
        retained()
        status(4,'local_input')
        expect(commit).to_be_disabled()
        retained()
        status(5,'ready')
        expect(pill).to_contain_text('电脑正在操作')
        pill.tap()
        recover(3,3,6)
        expect(commit).to_be_enabled()
        assert page.evaluate('opens')==1
        # The transfer starts on selection. The text draft still needs fresh proof.
        expect(commit).to_be_disabled(timeout=4000)
        expect(pill).to_have_text('等待画面刷新后再提交')
        box = commit.bounding_box()

        def viewport_reports():
            return page.evaluate("commands.filter(m=>m.type==='viewport')")

        before = viewport_reports()
        last = before[-1]['viewport'] if before else page.evaluate('hello.viewport')
        point = (box['x']+box['width']/2, box['y']+box['height']/2)
        page.touchscreen.tap(*point)
        press = touch_points(page)
        press('Start', point)
        refreshes = viewport_reports()[len(before):]
        assert len(refreshes)==1, refreshes
        refresh = refreshes[0]
        assert refresh['media_epoch']==media and refresh['viewport']['revision']>last['revision']
        assert refresh['viewport']==dict(last, revision=refresh['viewport']['revision'])
        retained()
        assert uploads.count('start')==1
        # A fresh paint during the second press must not turn it into a send.
        paint(4)
        expect(commit).to_be_enabled()
        press('End')
        assert page.evaluate("opens===1 && commands.filter(m=>m.type==='acquire').length===3")
        retained()
        assert uploads.count('start')==1
        page.wait_for_timeout(2110)
        assert uploads.count('chunk')>=3 and len(finishes)==1, uploads
        reference = r'D:\Inbox\图片.png'
        finishes[0].fulfill(json={'ok':True,'name':'图片.png','reference':reference}, headers={'X-NX':'2'})
        expect(commit).to_have_attribute('aria-busy','false')
        expect(commit).to_be_disabled()
        expect(pill).to_have_text('等待画面刷新后再提交')
        expect(attachment).to_have_count(0)
        expect(field).to_have_value(draft)
        assert not page.evaluate("commands.some(m=>m.type==='text')")
        paint(5)
        expect(commit).to_be_enabled()
        # The desktop took over mid-upload. Never replay this path without
        # deliberate intent, even when the same target gets a new lease.
        assert not page.evaluate("commands.some(m=>m.type==='text')")
        page.locator('#files').tap()
        page.locator('#transferList .file-entry button').last.tap()
        page.locator('#filesSheet [data-close]').evaluate('e=>e.click()')
        path = command('text')
        assert path['value']==f'"{reference}" ' and path['leaseId']=='type-6'
        page.evaluate("m=>deliver({...m,type:'ack'})", path)
        commit.tap()
        text = command('text',2)
        assert text['value']==draft and text['frameId']==5
        page.evaluate("m=>deliver({...m,type:'ack'})", text)
        expect(field).to_have_value('')
        expect(attachment).to_have_count(0)
        assert uploads.count('finish')==1 and uploads.count('start')==1
        assert not errors, errors
        print('Picker and local input recovered in the same epoch. Expired paint retained the draft and uploaded file.')
    finally:
        context.close()


def check_foreground_intent(browser):
    context, page, errors = setup(browser, 'light')
    try:
        page.evaluate('deliver', {**CATALOG, 'continuity': 'v1'})
        first = select_editor(page)
        grant(page, first)
        keyboard = page.locator('#keyboard')
        pill = page.locator('#dynamicPill')
        sequence = 1
        paint_id = 1
        touch = touch_points(page)

        def status(reason, target='input_unavailable'):
            nonlocal sequence
            sequence += 1
            message = dict(type='targetStatus', state='VIEWING', windowId='editor',
                           epoch=first['epoch'], media_epoch=first['media_epoch'], generation=first['generation'],
                           protection=first['protection'], hostInstanceId='desktop', statusSeq=sequence,
                           revision=sequence, inputReady=not reason, inputPaused=reason, retryable=False)
            if target:
                message['targetState'] = target
            page.evaluate('deliver', message)

        def count():
            return page.evaluate("commands.filter(m=>m.type==='acquire').length")

        def paint():
            nonlocal paint_id
            paint_id += 1
            page.evaluate('async id=>feed(await records({id}))', paint_id)
            page.wait_for_timeout(90)

        def center(selector):
            box = page.locator(selector).bounding_box()
            return box['x']+box['width']/2, box['y']+box['height']/2

        for action, reason in (('pad', 'focus_lost'), ('trackpad', 'occluded'), ('rail', 'local_input'),
                               ('move', 'focus_lost'), ('wheel', 'focus_lost'), ('keyboard', 'occluded'),
                               ('files', 'occluded'), ('files', 'focus_lost'), ('typing', 'focus_lost'),
                               ('shortcut', 'occluded')):
            if action in ('files','typing','shortcut'):
                fn_bar(page)
            n = count()
            if action=='move':
                page.mouse.move(*center('#trackpad'))
                page.mouse.down()
            status(reason, None if action=='pad' else 'input_unavailable')
            expect(keyboard).to_be_disabled()
            expect(page.locator('#plane canvas')).to_be_visible()
            expect(page.locator('#stateCard')).to_be_hidden()
            expect(pill).not_to_contain_text('此窗口无法远程输入')
            if action=='trackpad':
                page.wait_for_timeout(2100)  # Occlusion can stop frame delivery.
            else:
                paint()
            if action!='move':
                page.mouse.move(*center('#trackpad'))
            page.wait_for_timeout(310)
            assert count() == n, (action, 'passive activation')
            if action=='rail':
                x, y = center('#edgeWheel')
                touch('Start', (x,y))
                touch('Move', (x,y+24))
                touch('End')
            elif action=='move':
                x, y = center('#trackpad')
                page.mouse.move(x+28, y, steps=3)
                page.mouse.up()
            elif action=='wheel':
                page.mouse.wheel(0, 64)
            elif action=='files':
                # A disabled button blocks click, but a real touch must request
                # control without opening a picker or replaying the action.
                expect(page.locator('#files')).to_be_disabled()
                page.touchscreen.tap(*center('#files'))
            elif action=='typing':
                page.locator('#systemText').press('a')
            elif action=='shortcut':
                page.touchscreen.tap(*center('#arrowKeys button:first-child'))
            else:
                page.touchscreen.tap(*center('#'+action))
            claim = page.wait_for_function("n=>commands.filter(m=>m.type==='acquire')[n]", arg=n,
                                           timeout=1300).json_value()
            assert claim['activate'] is True and claim['automatic'] is False and claim['frameId']==paint_id, claim
            assert all(claim[k]==first[k] for k in ('media_epoch','windowId','epoch','generation','protection'))
            if action=='pad':
                page.touchscreen.tap(*center('#pad'))
                page.wait_for_timeout(320)
                page.touchscreen.tap(*center('#pad'))
                assert count()==n+1
                # A host can report a visible window before it has a fresh
                # foreground sample. That snapshot must not cancel the claim.
                status('capture_wait', 'ready')
                status('stale_frame', 'ready')
                paint()
                status(None, 'ready')
            expect(keyboard).to_be_disabled()
            sequence += 1
            page.evaluate("""([r,revision])=>deliver({...r,type:'acquired',state:'CONTROLLING',revision,
                leaseId:'fresh-'+revision,inputAck:'lease-v1',inputReady:true,
                targetState:'ready',hostInstanceId:'desktop',statusSeq:revision})""", [claim,sequence])
            if action!='pad':
                expect(keyboard).to_be_disabled()
                if action=='wheel':
                    paint_id += 1
                    page.evaluate("async id=>feed(await records({id,kind:'repeat'}))", paint_id)
                    page.wait_for_timeout(80)
                    expect(keyboard).to_be_disabled()
                paint()
            expect(keyboard).to_be_enabled()
            if action=='keyboard':
                expect(page.locator('#systemText')).to_be_focused()
            assert count()==n+1 and page.evaluate('opens')==1
            assert not page.evaluate("commands.filter(m=>['tap','wheel','key','text','move','mouse_down'].includes(m.type))")
        page.touchscreen.tap(*center('#trackpad'))  # dismiss the keyboard
        page.touchscreen.tap(*center('#trackpad'))
        tap = page.wait_for_function("()=>commands.find(m=>m.type==='tap')").json_value()
        assert tap['leaseId']==f'fresh-{sequence}' and tap['frameId']==paint_id
        # A legacy host can refuse while the PC user is still active.
        # No automatic replay or second claim until the next deliberate gesture.
        status('local_input')
        paint()
        page.wait_for_timeout(320)
        n = count()
        page.touchscreen.tap(*center('#trackpad'))
        denied = page.wait_for_function("n=>commands.filter(m=>m.type==='acquire')[n]", arg=n).json_value()
        page.evaluate("r=>deliver({...r,type:'focus',state:'VIEWING',error:'local_input'})", denied)
        page.touchscreen.tap(*center('#trackpad'))
        paint()
        page.wait_for_timeout(350)
        assert count()==n+1
        page.touchscreen.tap(*center('#trackpad'))
        retry = page.wait_for_function("n=>commands.filter(m=>m.type==='acquire')[n+1]", arg=n).json_value()
        page.evaluate("r=>deliver({...r,type:'rejected',error:'focus_lost'})", retry)
        page.wait_for_timeout(325)
        assert count()==n+2
        page.touchscreen.tap(*center('#trackpad'))
        page.wait_for_function("n=>commands.filter(m=>m.type==='acquire').length===n+3", arg=n, timeout=850)
        assert not errors, errors
    finally:
        context.close()

    for reason, text in (('elevated','管理员权限'),('locked','电脑已锁定')):
        context, page, errors = setup(browser, 'light')
        try:
            page.evaluate('deliver', {**CATALOG, 'continuity': 'v1'})
            first = select_editor(page)
            grant(page, first)
            status(reason, reason)
            expect(page.locator('#dynamicPill')).to_contain_text(text)
            expect(page.locator('#keyboard')).to_be_disabled()
            for _ in range(2):
                page.touchscreen.tap(*center('#trackpad'))
                page.wait_for_timeout(320)
            assert count()==1 and not errors, errors
        finally:
            context.close()
    print('Explicit foreground acquisition waits for a new paint, never replays input or overrides protection')


def check_scroll_rail(browser, output=None):
    photos = []
    for theme in ('light', 'dark'):
        context, page, errors = setup(browser, theme, reduced_motion='no-preference')
        try:
            stage(page)
            settle(page.locator('#work'))
            touch = touch_points(page)
            rails = page.locator('.edge-wheel')

            def profile():
                # Measure the rendered canvas, including subpixel edge coverage.
                return rails.evaluate_all("""rails=>rails.map(c=>{
                  const w=c.width,h=c.height,p=c.getContext('2d').getImageData(0,0,w,h).data;
                  const gap=Math.min(15*c.width/c.clientWidth,h/13);
                  return Array.from({length:11},(_,i)=>{
                    const y=h/2+(i-5)*gap;
                    let mass=0,peak=0;
                    for(let row=Math.round(y-gap/2);row<Math.round(y+gap/2);row++)
                      for(let x=0;x<w;x++){
                        const a=p[(row*w+x)*4+3];
                        mass+=a;peak=Math.max(peak,a);
                      }
                    return [Math.sqrt(mass/peak*4/Math.PI)*c.clientWidth/w,peak];
                  });
                })""")

            for index, side in enumerate(('left', 'right')):
                box = rails.nth(index).bounding_box()
                x = box['x'] + (15 if not index else box['width']-15)
                mid = box['y'] + box['height']/2
                gap = min(15, box['height']/13)
                touch('Start', (x, mid-2*gap))
                expect(page.locator('#trackpad')).to_have_attribute('data-edge-scroll', side)
                page.wait_for_timeout(150)
                top = profile()
                baseline = top[1-index]
                for half in (baseline[:6], baseline[5:][::-1]):
                    assert all(a < c and b < d for (a, b), (c, d) in zip(half, half[1:])), half
                    assert 1 <= half[0][0] <= 1.8 and 5.2 <= half[-1][0] <= 5.8, half
                assert all(abs(a-c)<.25 and abs(b-d)<=3 for (a,b),(c,d) in zip(baseline,baseline[::-1])), baseline
                touch('Move', (x, mid+2*gap))
                page.wait_for_timeout(200)
                bottom = profile()
                for active, other, i in ((top, bottom, 3), (bottom, top, 7)):
                    assert all(a>b for a,b in zip(active[index][i], other[index][i])), (active,other)
                if output and index:
                    touch('Move', (x, mid))
                    page.wait_for_timeout(200)
                    photo = shoot(page)
                    scale = photo.width/page.viewport_size['width']
                    y = round((page.locator('#trackpad').bounding_box()['y']-58)*scale)
                    photos.append(photo.crop((0, y, photo.width, photo.height)))
                page.emulate_media(reduced_motion='reduce')
                page.wait_for_timeout(80)
                frozen = profile()
                touch('Move', (x, mid-2*gap))
                page.wait_for_timeout(100)
                assert profile() == frozen, (profile(),frozen)
                assert frozen[0] == frozen[1], frozen
                assert all(abs(a-c)<.25 and abs(b-d)<=3
                           for (a,b),(c,d) in zip(frozen[0],frozen[0][::-1])), frozen
                touch('End')
                page.emulate_media(reduced_motion='no-preference')
            assert not errors, errors
        finally:
            context.close()
    if output:
        montage(photos, output/'04-scroll-rail-taper.png')
    print('Both rails taper symmetrically, follow contact and stay static with reduced motion')


def check_same_epoch_lifecycle(browser):
    context, page, errors = setup(browser, 'light')
    try:
        listing = {**CATALOG, 'continuity': 'v1'}
        page.evaluate('deliver', listing)
        first = select_editor(page)
        epoch, media_epoch = first['epoch'], first['media_epoch']
        keyboard = page.locator('#keyboard')
        canvas = page.locator('#plane canvas')
        pill = page.locator('#dynamicPill:visible')
        status_seq = 0

        def count(kind):
            return page.evaluate('kind=>commands.filter(m=>m.type===kind).length', kind)

        def command(kind, n=1):
            return page.wait_for_function(
                "([kind,n])=>commands.filter(m=>m.type===kind)[n-1]", arg=[kind, n]).json_value()

        def status(state, **extra):
            nonlocal status_seq
            status_seq += 1
            page.evaluate('deliver', {'type': 'targetStatus', 'windowId': 'editor', 'targetState': state,
                'hostInstanceId': 'desktop', 'statusSeq': status_seq, 'epoch': epoch, 'generation': epoch,
                'protection': 1, 'media_epoch': media_epoch, **extra})

        def grant_claim(claim, serial):
            page.evaluate("""([claim,serial])=>deliver({...claim,type:'acquired',state:'CONTROLLING',
                inputAck:'lease-v1',leaseId:'fixture-'+serial,revision:serial})""", [claim, serial])
            expect(keyboard).to_be_enabled()

        def packet(id):
            page.evaluate('async id=>feed(await records({id}))', id)

        def visibility(hidden):
            page.evaluate("""hidden=>{
              Object.defineProperty(document,'hidden',{configurable:true,value:hidden});
              document.dispatchEvent(new Event('visibilitychange'));
            }""", hidden)

        grant_claim(first, 1)
        page.evaluate("()=>{dispatchEvent(new Event('blur'));dispatchEvent(new Event('focus'))}")
        expect(keyboard).to_be_enabled()

        # Visibility, BFCache and picker events can overlap and arrive in either order.
        page.evaluate("""()=>{
          document.dispatchEvent(new Event('nx-picker-pause'));
          dispatchEvent(new PageTransitionEvent('pagehide',{persisted:true}));
          Object.defineProperty(document,'hidden',{configurable:true,value:true});
          document.dispatchEvent(new Event('visibilitychange'));
          dispatchEvent(new PageTransitionEvent('pageshow',{persisted:true}));
          Object.defineProperty(document,'hidden',{configurable:true,value:false});
          document.dispatchEvent(new Event('visibilitychange'));
          document.dispatchEvent(new Event('nx-picker-resume'));
          dispatchEvent(new Event('focus'));
        }""")
        expect(keyboard).to_be_disabled()
        page.wait_for_timeout(330)
        assert count('mediaPause') == count('mediaResume') == 0
        assert count('releaseTargetInput') == 1
        expect(canvas).to_be_visible()
        packet(1)  # The pre-hide frame can neither re-grant input nor replace the proof.
        page.wait_for_timeout(100)
        assert count('acquire') == 1
        packet(2)
        second = command('acquire', 2)
        assert second['automatic'] and second['media_epoch'] == media_epoch and second['epoch'] == epoch
        page.evaluate('m=>deliver({...m,type:"released",state:"VIEWING"})', command('releaseTargetInput'))
        page.evaluate('m=>deliver({...m,type:"acquired",state:"CONTROLLING",leaseId:"old"})', first)
        expect(keyboard).to_be_disabled()
        grant_claim(second, 2)

        visibility(True)
        paused = command('mediaPause')
        status('capture_wait', type='mediaPause', visibilitySeq=paused['visibilitySeq'], mediaPaused=True)
        visibility(False)
        resumed = command('mediaResume')
        packet(3)
        page.wait_for_timeout(100)
        assert count('acquire') == 2 and page.evaluate('opens') == 1
        status('ready', type='mediaResume', visibilitySeq=paused['visibilitySeq'], mediaPaused=False)
        expect(keyboard).to_be_disabled()
        status('ready', type='mediaResume', visibilitySeq=resumed['visibilitySeq'], mediaPaused=False)
        third = command('acquire', 3)
        assert third['automatic'] and third['epoch'] == epoch
        grant_claim(third, 3)
        keyboard.tap()
        page.locator('#systemText').fill('恢复前保留的草稿')
        page.locator('#commitText').tap()
        pending = command('text')
        page.evaluate("m=>deliver({...m,type:'rejected',error:'input_unavailable',leaseId:undefined})", pending)
        expect(keyboard).to_be_disabled()
        expect(pill).to_have_text('正在恢复窗口操控')
        expect(page.locator('#systemText')).to_have_value('恢复前保留的草稿')

        status('local_input')
        expect(pill).to_have_text('电脑正在操作 · 点击恢复')
        expect(keyboard).to_be_disabled()
        expect(canvas).to_be_visible()
        packet(4)
        assert count('acquire') == 3
        status('ready')
        packet(5)
        assert count('acquire') == 3
        pill.tap()
        fourth = command('acquire', 4)
        assert fourth['activate'] and not fourth['automatic']
        packet(6)
        grant_claim(fourth, 4)

        status('focus_lost')
        expect(page.locator('#dynamicPill')).not_to_contain_text('等待窗口回到电脑前台')
        expect(keyboard).to_be_disabled()
        expect(canvas).to_be_visible()
        status('ready')
        packet(7)
        grant_claim(command('acquire', 5), 5)

        status('minimized')
        expect(pill).to_contain_text('窗口已最小化')
        visibility(True)
        paused = command('mediaPause', 2)
        status('minimized', type='mediaPause', visibilitySeq=paused['visibilitySeq'], mediaPaused=True)
        visibility(False)
        page.wait_for_timeout(150)
        assert count('mediaResume') == 1
        status('ready', mediaPaused=True)
        resumed = command('mediaResume', 2)
        status('ready', type='mediaResume', visibilitySeq=resumed['visibilitySeq'], mediaPaused=False)
        packet(8)
        fifth = command('acquire', 6)
        assert fifth['automatic'] and fifth['epoch'] == epoch
        grant_claim(fifth, 6)
        assert page.evaluate('opens') == 1 and count('acquire') == 6

        # A resume timer from a retired route cannot tear down its replacement.
        visibility(True)
        command('mediaPause', 3)
        visibility(False)
        retired = command('mediaResume', 3)
        page.evaluate("""() => {
          ctl.routeGeneration=1;
          ctl.onroutechange({routeGeneration:1});
        }""")
        page.wait_for_function('epoch=>opens===2&&hello.media_epoch>epoch', arg=media_epoch)
        page.evaluate("""resume=>ctl.onmessage({routeGeneration:0,data:JSON.stringify({
          ...resume,type:'mediaResume',targetState:'ready',mediaPaused:false,statusSeq:999
        })})""", retired)
        page.evaluate("()=>ctl.onclose({code:4009,side:'control',routeGeneration:0})")
        expect(page.locator('#controlBusy')).to_be_hidden()
        packet(1)
        seventh = command('acquire', 7)
        assert seventh['automatic'] and seventh['media_epoch'] != media_epoch
        grant_claim(seventh, 7)
        page.wait_for_timeout(1550)
        assert page.evaluate('opens') == 2

        await_recovery = """async () => {
          const [record]=await records({id:2});
          const data=new DataView(record,34), headerSize=data.getUint32(0);
          const broken=new Uint8Array(4+headerSize+3);
          broken.set(new Uint8Array(record,34,4+headerSize));
          await media.onmessage({data:broken.buffer});
        }"""
        page.evaluate(await_recovery)
        page.wait_for_function("()=>commands.some(m=>m.type==='painted'&&m.ack===2&&m.video==='idr')")
        assert page.evaluate('opens') == 2
        expect(canvas).to_be_visible()
        packet(3)

        # A stale visible focus gets one probe and its ACK is route-scoped.
        page.evaluate("""()=>{
          const now=performance.now.bind(performance);
          Object.defineProperty(performance,'now',{configurable:true,value:()=>now()+4000});
          dispatchEvent(new Event('blur'));
          for(let i=0;i<4;i++)dispatchEvent(new Event('focus'));
        }""")
        probe = page.wait_for_function("()=>commands.find(m=>m.type==='ping'&&m.nonce)").json_value()
        assert probe['routeGeneration'] == 1 and isinstance(probe['transportGeneration'], int)
        page.evaluate("""nonce=>ctl.onmessage({routeGeneration:0,data:JSON.stringify({
          type:'pong',nonce,statusSeq:1000,targetState:'protected',mediaProtected:true
        })})""", probe['nonce'])
        page.evaluate("""nonce=>{
          delete performance.now;
          ctl.onmessage({routeGeneration:1,data:JSON.stringify({type:'pong',nonce})});
          dispatchEvent(new Event('focus'));
        }""", probe['nonce'])
        page.wait_for_timeout(1150)
        expect(canvas).to_be_visible()
        expect(keyboard).to_be_enabled()
        assert page.evaluate("commands.filter(m=>m.type==='ping'&&m.nonce).length") == 1
        assert page.evaluate('opens') == 2

        carriers = page.evaluate("""async build=>{
          const {channel}=await import(`/assets/${build}/relay.js?v=${build}`);
          const control=channel('control'),rawControl=window.ctl;
          const frames=channel('frames'),rawFrames=window.media;
          const events=[];
          control.onroutechange=e=>events.push(['route',e.routeGeneration]);
          control.onclose=e=>events.push([e.side,e.code,e.routeGeneration]);
          frames.onclose=e=>events.push([e.side,e.code,e.routeGeneration]);
          control.routeChanged();
          rawFrames.onclose({code:4009,reason:'busy'});
          rawControl.onclose({code:1013,reason:'retry'});
          return events;
        }""", BUILD)
        assert carriers == [['route', 1], ['frames', 4009, 0], ['control', 1013, 1]], carriers
        assert not errors, errors
        print('Same epoch requires explicit input after PC takeover and recovers across lifecycle changes')
        print('Late resume and probe receipts cannot affect the new route, close code retains its channel')
    finally:
        context.close()


if __name__ == '__main__':
    destination = Path(sys.argv[2]) if len(sys.argv) > 2 else None
    if destination:
        destination.mkdir(parents=True, exist_ok=True)
    with browser_session(sys.argv[1]) as chrome:
        check_same_epoch_lifecycle(chrome)
        check_theme_and_tray(chrome, destination)
        check_landscape_notice(chrome)
        check_long_notice(chrome)
        check_draft_freshness(chrome)
        check_foreground_intent(chrome)
        check_scroll_rail(chrome, destination)
        check_island_morph(chrome)
        check_notification_island(chrome, destination)
        check_tray_wake_receipt(chrome)
        check_arrow_release_with_late_ack(chrome)
        check_arrow_tap_after_other_hold(chrome)
        print('Arrow repeats stop on release and the next direction tap sends once')
        check_private_media(chrome)
        check_minimized_restore(chrome)
        check_landscape_sheets(chrome, destination)
        check_dock_catch(chrome, destination)
        check_picker_swing(chrome)
        check_protected_switch(chrome)
        check_cancelled_switch(chrome)
        check_host_protection_during_rollback(chrome)
        check_view_only_while_host_locked(chrome)
        check_stale_host_protection_after_recovery(chrome)
        photos = exercise(chrome, destination)
        check_feel(chrome, destination, photos)
