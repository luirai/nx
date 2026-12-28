"""Full-page Chrome tests of the mobile character with isolated peer fixtures."""
from pathlib import Path
import math
import statistics
import sys

from playwright.sync_api import expect

from character_probe import hold_next_switch, ink, seek
from ui_remote_composer import notify, viewport
from ui_remote_item208 import choose, workspace
from ui_remote_item211 import CATALOG, browser_session, montage, setup, shoot, stage


def save(image, folder, name, theme):
    assert image.size == (780, 1688)
    if folder:
        image.save(folder / f'{name}-{theme}.png')


def picker(browser, folder, theme, search=False):
    with workspace(browser, theme, scale=2) as (page, host):
        page.evaluate('window.recordRig=[]')
        hold_next_switch(page)
        if search:
            page.locator('#pick').tap()
            page.locator('#filmstripTray .window-find').tap()
            # Keep the bottom result in place for a full-length reach.
            page.locator('#windowSearch').fill('e')
            page.locator('#choices [data-target="chrome"]').tap()
        else:
            choose(page, 'Browser', 'chrome', open_picker=True)
        page.wait_for_function('()=>window.heldSwitch')
        action = page.evaluate('heldSwitch.action.o')
        center, app = action['center'], action['app']
        side = 'left' if app['left']+app['width']/2 < center else 'right'
        assert side == ('left' if search else 'right'), action
        glance = seek(page, 95)
        assert glance['eyes']['dy'] > 1 and glance['icon'] is None
        frames = []
        cdp = page.context.new_cdp_session(page)
        cdp.send('Animation.enable')
        # Sample the three measured silhouette lengths on the real approach.
        reaches = page.evaluate('''()=>[378,521,686].map(height=>{
          for(let ms=350;ms<=844;ms++){
            const h=heldSwitch.sample(ms).hands[0];
            if((h.y-h.clip)*172.6/h.size>=height)return ms;
          }
          return null;
        })''') if search else []
        if search:
            assert None not in reaches and len(set(reaches)) == 3, reaches
            print('Reference reach times (ms)', reaches)
        for ms in (350, 429, 642, 844, 916, 974, 1028, 1120):
            # Photograph the exact handoff, before the separate video fade advances.
            if ms == 1028:
                cdp.send('Animation.setPlaybackRate', {'playbackRate': 0})
            pose = seek(page, ms)
            assert pose['hands'][0]['side'] == side
            if 350 <= ms <= 1028:
                expect(page.locator('#seamEyes')).to_have_css('opacity','1')
                for selector in ('#seamMouth','#filmstripTray .sh-handle svg'):
                    expect(page.locator(selector)).to_have_css('opacity','0')
            if ms == 916:
                assert pose['hands'][0]['pinch'] == 1
                edge = ink(page, theme)['first']-action['seam']
                assert -1 < edge < 2, edge
                root = page.evaluate('''()=>{
                  const c=characterHands,d=devicePixelRatio;
                  const row=c.getContext('2d').getImageData(0,Math.ceil((rigFrame.hands[0].clip+8)*d),c.width,1).data;
                  const xs=Array.from({length:c.width},(_,i)=>i).filter(i=>row[4*i+3]>180);
                  return (xs[0]+xs.at(-1)+1)/(2*d);
                }''')
                # The outer fillet is clipped by the round sheet. Measure the
                # shaft below it as well as the geometric root and wrist.
                hand = pose['hands'][0]
                assert abs(root-hand['rootX']) < 10, root
                target = app['left'] + app['width']/2
                assert abs(hand['rootX']-center) >= 18
                assert abs(hand['x']-target) < .01
                assert abs(hand['rootX']-target-(hand['y']-hand['clip'])*math.tan(math.radians(hand['angle']))) < .01
                grip = page.locator('#switchMotion').evaluate('''layer=>{
                  const icon=layer.querySelector('[style*="transform-origin"]');
                  return parseFloat(getComputedStyle(icon).transformOrigin.split(' ')[1]);
                }''')
                assert .25 <= grip/app['height'] <= .35
                assert (10 if search else 5) <= abs(hand['angle']) <= (15 if search else 8)
                print(theme, 'angle, root, target, icon height, grip', hand['angle'], hand['rootX'], target, app['height'], grip)
                # Check the actual antialiased separators over the icon.
                cuts = page.evaluate("""()=>{
                  const h=rigFrame.hands[0],d=devicePixelRatio,s=h.size/172.6;
                  const ctx=characterHands.getContext('2d');
                  return [[-36,-44],[1,-40],[44,-83]].map(([x,y])=>{
                    const a=h.angle*Math.PI/180,dx=(h.side==='left'?x:-x)*s;
                    const u=h.x+dx*Math.cos(a)-y*s*Math.sin(a),v=h.y+dx*Math.sin(a)+y*s*Math.cos(a);
                    const row=ctx.getImageData(Math.round(u*d)-3,Math.round(v*d),7,1).data;
                    return Math.max(...Array.from({length:7},(_,i)=>row[i*4]*row[i*4+3]/255));
                  });
                }""")
                assert min(cuts) >= (140 if search else 220), cuts
                save(shoot(page), folder, '11-character-left-right', theme)
            if ms == 1028:
                assert pose['release'] and pose['detached']
            if ms == 1120:
                assert min(pose['mouth'], pose['eyes']['smile']) > .9
                assert page.locator('#seamMouth path').get_attribute('d') != 'M2 7 Q14 7 26 7'
                page.wait_for_timeout(380)
                expect(page.locator('#seamEyes')).to_have_css('opacity','1')
                assert page.evaluate('''()=>{
                  const eye=seamEyes.querySelector('span').getBoundingClientRect();
                  const top=stage.getBoundingClientRect().bottom,bottom=bar.getBoundingClientRect().top;
                  return eye.top>top && eye.bottom<bottom && Math.abs(eye.top+eye.bottom-top-bottom)<1;
                }''')
            if search:
                frames.append(shoot(page))
            if ms == 1028:
                cdp.send('Animation.setPlaybackRate', {'playbackRate': 1})
        cdp.detach()
        if folder and frames:
            montage(frames, folder / '13-character-picker-frames.png', columns=4)
        page.evaluate('heldSwitch.ms=1280')
        page.wait_for_function('()=>recordRig.some(p=>p.mode==="picker"&&p.done&&p.ms===1280&&!p.hands.length&&!p.icon)')
        expect(page.locator('#switchMotion')).to_be_hidden()
        expect(page.locator('#characterHands')).to_be_hidden()
        expect(page.locator('#seamMouth path')).to_have_attribute('d', 'M2 7 Q14 7 26 7')
        expect(page.locator('#cTargetName')).to_have_text('Browser')
        print(theme, side, 'picker glance, reach, pinch, lift, release, smile and cleanup at 1280 ms')


def live(browser, theme, probe=True):
    ctx, page, errors = setup(browser, theme, reduced_motion='no-preference', appearance=theme, probe=probe)
    page.evaluate('deliver', dict(CATALOG, continuity='v1'))
    stage(page)
    page.evaluate("""()=>{
      let id=1;
      setInterval(async()=>feed(await records({id:++id})),600);
    }""")
    page.wait_for_timeout(550)
    return ctx, page, errors


def waiting(browser, folder, theme):
    ctx, page, errors = setup(browser, theme, reduced_motion='no-preference', appearance=theme)
    try:
        page.locator('#screen.landing #choices [data-target=editor]').tap()
        page.wait_for_function('()=>!!window.hello')
        page.wait_for_timeout(550)
        expect(page.locator('#stage')).to_have_text('')
        expect(page.locator('#stage #hint')).to_be_visible()
        expect(page.locator('#hint')).to_have_css('color','rgb(255, 255, 255)')
        assert page.evaluate("document.querySelector('#hint path').getAttribute('d')===document.querySelector('#bootArt path').getAttribute('d')")
        assert page.evaluate("getComputedStyle(stage,'::after').content==='none'")
        assert page.locator('#stage circle').evaluate_all('''nodes=>nodes.map(n=>{
          const style=getComputedStyle(n);
          return [style.animationName,style.animationDuration,style.animationDelay];
        })''') == [['nxLink','1.28s',delay] for delay in ('0s','0.14s','0.28s')]
        save(shoot(page), folder, '14-stage-three-dots', theme)
        page.evaluate('async()=>feed(await records({id:1}))')
        expect(page.locator('#hint')).to_be_hidden()
        assert not errors, errors
    finally:
        ctx.close()


def local_input(browser, theme):
    ctx, page, errors = live(browser, theme)
    try:
        page.evaluate("""()=>deliver({type:'targetStatus',targetState:'local_input',windowId:'editor',
          media_epoch:hello.media_epoch,epoch:11,generation:11,protection:11,hostInstanceId:'desktop',
          inputReady:false,inputPaused:'local_input',statusSeq:2})""")
        pill = page.locator('#dynamicPill')
        expect(pill).to_contain_text('电脑正在操作')
        page.wait_for_function("()=>rigFrame.mode==='local_input'")
        assert not page.evaluate('rigFrame.hands.length')
        expect(page.locator('#stage')).to_have_text('')
        expect(page.locator('#hint')).to_be_hidden()
        expect(pill).to_contain_text('点击恢复')
        expect(page.locator('#seamEyes')).to_have_css('opacity', '1')
        page.wait_for_function('()=>rigFrame.eyes.blink>.5', timeout=6500)
        assert 3500 <= page.evaluate('rigFrame.ms') < 6300
        assert page.evaluate("commands.filter(m=>m.type==='acquire').length") == 1
        hands = page.locator('#characterHands')
        page.locator('#more').tap()
        expect(hands).to_be_hidden()
        assert page.evaluate('rigFrame.hidden')
        page.keyboard.press('Escape')
        expect(hands).to_be_hidden()
        page.set_viewport_size({'width': 844, 'height': 390})
        expect(hands).to_be_hidden()
        page.set_viewport_size({'width': 390, 'height': 844})
        expect(hands).to_be_hidden()
        page.emulate_media(reduced_motion='reduce')
        expect(hands).to_be_hidden()
        expect(pill).to_contain_text('电脑正在操作')
        page.emulate_media(reduced_motion='no-preference')
        expect(hands).to_be_hidden()
        page.evaluate('window.recordRig=[]')
        pill.tap()
        expect(hands).to_be_hidden()
        page.wait_for_function("()=>recordRig.some(p=>p.mode==='resuming'&&p.eyes.light>0)")
        assert page.evaluate("commands.filter(m=>m.type==='acquire').length") == 2
        assert not page.evaluate("commands.some(m=>m.type==='tap')")
        assert not errors, errors
        print(theme, 'local input, blink, sheet, orientation, reduced motion and trusted resume')
    finally:
        ctx.close()


def editor(browser):
    ctx, page, errors = live(browser, 'dark')
    try:
        page.locator('#keyboard').tap()
        viewport(page, 574)
        field = page.locator('#systemText')
        page.wait_for_function('()=>rigFrame.mode==="composer_focus"&&rigFrame.eyes.dy>1.75')
        page.evaluate('window.recordRig=[]')
        field.fill('测'*257)
        field.dispatch_event('compositionstart')
        expect(page.locator('#commitText')).to_be_disabled()
        field.dispatch_event('compositionend')
        page.locator('#commitText').tap()
        for i in range(2):
            packet = page.wait_for_function("i=>commands.filter(m=>m.type==='text')[i]", arg=i).json_value()
            assert len(packet['value']) == (256 if i == 0 else 1)
            assert not page.evaluate("recordRig.some(p=>p.mode==='composer_send')")
            page.evaluate("m=>deliver({...m,type:'ack'})", packet)
        page.wait_for_function("()=>recordRig.some(p=>p.mode==='composer_send'&&p.eyes.blink>.4)")
        assert page.evaluate("""()=>{const sent=recordRig.filter(p=>p.mode==='composer_send');
          return new Set(sent.map(p=>p.serial)).size===1&&sent.some(p=>p.eyes.dy<0)}""")
        field.fill('保留草稿与选区')
        field.evaluate('e=>e.setSelectionRange(1,4)')
        notify(page)
        page.wait_for_timeout(450)
        hold_next_switch(page)
        snapshot = """()=>[document.activeElement===systemText,systemText.value,systemText.selectionStart,
          systemText.selectionEnd,visualViewport.height,visualViewport.offsetTop,kbdSheet.getBoundingClientRect().top]"""
        before = page.evaluate(snapshot)
        assert before[:4] == [True, '保留草稿与选区', 1, 4]
        page.locator('#dynamicPill').tap()
        page.wait_for_function('()=>window.heldSwitch')
        for ms in (0, 180, 359):
            p = seek(page, ms)
            assert p['mode'] == 'notify_tap_composer' and not p['hands'] and p['icon']
            assert page.evaluate(snapshot) == before
        page.evaluate('heldSwitch.ms=360')
        expect(page.locator('#switchMotion')).to_be_hidden()
        assert not page.evaluate("recordRig.some(p=>p.hands.length)")
        assert not errors, errors
        print('IME, single final acknowledgement, editor selection, focus and handless transfer')
    finally:
        ctx.close()


def p95(values):
    return round(sorted(values)[math.ceil(len(values)*.95)-1], 3)


def realtime(browser):
    """Trace the unmodified production frame function, without the sampler clock."""
    import time
    ctx, page, errors = live(browser, 'light', probe=False)
    try:
        cdp = ctx.new_cdp_session(page)
        data = []
        cdp.on('Tracing.dataCollected', lambda msg: data.extend(msg['value']))
        print('Chrome', browser.version, page.evaluate('[innerWidth,innerHeight,devicePixelRatio]'))
        cases = [('split', '#split'), ('carousel', '#choices .app-wheel'),
                 ('picker', '#choices [data-target="browser"]')]
        for kind, selector in cases:
            if kind == 'carousel':
                page.locator('#pick').tap()
                page.wait_for_timeout(550)
            if kind == 'picker':
                page.locator('#filmstripTray .window-find').tap()
                page.locator('#windowSearch').fill('项目文档')
                page.wait_for_timeout(350)
            box = page.locator(selector).bounding_box()
            x, y = box['x']+box['width']/2, box['y']+box['height']/2
            page.mouse.move(x, y)
            data.clear()
            cdp.send('Tracing.start', {'categories': 'devtools.timeline', 'transferMode': 'ReportEvents'})
            page.evaluate("""()=>{window.times=[];window.running=true;
              requestAnimationFrame(function observe(t){times.push(t);if(running)requestAnimationFrame(observe)})
            }""")
            if kind == 'picker':
                page.locator(selector).tap()
                expect(page.locator('#characterHands')).to_be_visible()
                expect(page.locator('#switchMotion')).to_be_hidden()
            else:
                page.mouse.down()
                start = time.monotonic()
                while (elapsed := time.monotonic()-start) < 5.1:
                    u = math.sin(elapsed*5)
                    if kind == 'split':
                        page.mouse.move(x, y+95+75*u)
                    else:
                        page.mouse.move(x-96*u, y)
                page.mouse.up()
                page.wait_for_timeout(530)
            times = page.evaluate('()=>{running=false;return times}')
            done = []
            cdp.once('Tracing.tracingComplete', lambda _: done.append(True))
            cdp.send('Tracing.end')
            for _ in range(100):
                if done:
                    break
                page.wait_for_timeout(40)
            assert done
            frames = [e for e in data if e['name']=='FunctionCall' and 'dur' in e
                      and e['args']['data'].get('functionName') == 'frame'
                      and '/surface.js' in e['args']['data'].get('url', '')]
            costs = [e['dur']/1000 for e in frames]
            assert len(costs) >= (40 if kind == "picker" else 100), len(costs)
            layouts = [e for e in data if e['name']=='Layout' and 'dur' in e]
            forced = sum(any(a['tid']==e['tid'] and a['ts'] <= e['ts'] < a['ts']+a['dur']
                             for a in frames) for e in layouts)
            intervals = [b-a for a,b in zip(times,times[1:])]
            typical = statistics.median(intervals)
            print(kind, len(intervals), 'RAF mean', round(statistics.mean(intervals), 3),
                  'P95', p95(intervals), 'gaps >1.5x', sum(t>1.5*typical for t in intervals),
                  'actor calls', len(costs), 'P95 ms', p95(costs), 'nested layouts', forced)
            if kind == "split":
                assert forced == 0, (kind, forced)
            assert p95(costs) <= 2, (kind, p95(costs))
        assert not errors, errors
    finally:
        ctx.close()

if __name__ == '__main__':
    output = Path(sys.argv[2]) if len(sys.argv) > 2 else None
    if output:
        output.mkdir(exist_ok=True, parents=True)
    with browser_session(sys.argv[1]) as chrome:
        picker(chrome, output, 'light')
        picker(chrome, output, 'dark', search=True)
        for appearance in ('light', 'dark'):
            waiting(chrome, output, appearance)
            local_input(chrome, appearance)
        editor(chrome)
        realtime(chrome)
