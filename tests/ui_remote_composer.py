"""Exercise the mobile composer with a real Chrome executable and an isolated host."""
import sys

from playwright.sync_api import expect

from ui_remote_item211 import (browser_session, fixture_icon,
                               touch_points)
from ui_remote_item218 import PROBE
from ui_remote_mobile_phase4 import CATALOG, setup, stage


DRAFT = '把这张截图放进报告，\n再补上连接步骤。'


def viewport(page, height):
    page.evaluate("""height=>{
      Object.defineProperty(visualViewport,'height',{configurable:true,value:height});
      visualViewport.dispatchEvent(new Event('resize'));
    }""", height)
    page.wait_for_function('h=>document.getElementById("screen").offsetHeight===h', arg=height)


def notify(page, target='browser'):
    page.evaluate('deliver', dict(type='hostNotification', id='composer-' + target, app='Orca',
                                  body='任务已完成', windowId=target, iconDataUrl=fixture_icon('orca')))


def geometry(page, bubble=False, wide=False, right=12):
    data = page.evaluate("""wide=>{
      const rect=x=>x.getBoundingClientRect(), sheet=rect(kbdSheet), pad=rect(trackpad);
      const host=rect(bar), ball=rect(dynamicPill), eyes=rect(seamEyes);
      const outer=parseFloat(getComputedStyle(wide?work:bar,'::before').borderTopLeftRadius);
      const style=getComputedStyle(kbdSheet);
      const controls=[systemText,files,fnKey,commitText,...(island.hasAttribute('data-peel')?[dynamicPill]:[])];
      const failed=controls.filter(x=>{
        const r=rect(x);
        return r.bottom>visualViewport.height||r.top<0||r.right>innerWidth||r.left<0||
          !x.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));
      }).map(x=>x.id);
      return {outer,inner:parseFloat(style.borderTopLeftRadius),ink:style.backgroundColor,
        gaps:[sheet.left-host.left,sheet.top-host.top,pad.right-sheet.right],
        center:ball.top+ball.height/2-host.top,
        width:sheet.width,height:sheet.height,bubble:[ball.width,ball.height,Math.min(ball.bottom-sheet.top,sheet.bottom-ball.top),ball.right-sheet.left,ball.x+ball.width/2],
        space:pad.height,rails:[...document.querySelectorAll('.edge-wheel')].filter(x=>
          rect(x).top>=sheet.bottom&&rect(x).bottom<=visualViewport.height+.1&&rect(x).height>0).length,
        eyes:!eyes.width||(wide?eyes.right<=sheet.left:eyes.bottom<=sheet.top),
        overflow:[kbdSheet,systemText,systemBar,dynamicPill].filter(x=>x.scrollWidth>x.clientWidth+1).map(x=>x.id),failed};
    }""", wide)
    assert abs(data['inner'] - max(24, data['outer'] - 12)) < .02, data
    for gap, target in zip(data['gaps'], [12, 12, right]):
        assert abs(gap - target) < .04, data
    if wide:
        corners=page.evaluate('''()=>{
          const style=getComputedStyle(kbdSheet),edge=getComputedStyle(work,'::before');
          const box=kbdSheet.getBoundingClientRect(),clip=files.querySelector('svg').getBoundingClientRect();
          return [style.borderBottomLeftRadius,style.borderBottomRightRadius,edge.borderBottomLeftRadius,
            clip.left-box.left,box.bottom-clip.bottom];
        }''')
        assert corners[:3]==['20px','20px','0px'] and min(corners[3:])>=8,corners
    if bubble:
        w,h,dy,dx,cx = data['bubble']
        assert w > 40 and h >= 32 and (dx <= 0 if wide else dy <= 0), data
        assert page.evaluate('''()=>{
          const box=n=>n.getBoundingClientRect(),b=box(dynamicPill),e=box(kbdSheet);
          if(b.right<=e.left)return b.top>=0&&b.top<=20&&Math.abs(b.left+b.right-box(stage).left-box(stage).right)<1;
          return b.top>=0&&b.bottom<=e.top&&Math.abs(b.left+b.right-e.left-e.right)<1;
        }''')
        if not wide:
            assert abs(cx - data['width']/2 - 12) < .1, data
        expect(page.locator('#dynamicPill canvas')).to_be_visible()
    assert not data['overflow'] and not data['failed'], data
    assert data['space'] >= 26 and data['rails'] == 2 and data['eyes'], data
    return data


def sample_morph(page, opening):
    sizes = page.evaluate("""()=>{
      const animation=kbdSheet.getAnimations().find(a=>a.effect.getKeyframes()[0].transform);
      const frames=[],duration=animation.effect.getTiming().duration;
      animation.pause();
      for(let n=0;n<=20;n++){
        animation.currentTime=duration*n/20;
        const r=kbdSheet.getBoundingClientRect();
        if(getComputedStyle(seamMouth).visibility==='visible')throw Error('duplicate grip');
        frames.push([r.width,r.height]);
      }
      animation.finish();
      return frames;
    }""")
    if not opening:
        sizes.reverse()
    assert abs(sizes[0][0] - 23) < .1 and abs(sizes[0][1] - 5) < .1, sizes[0]
    assert all(0 < b[0] - a[0] < 90 and b[1] > a[1] for a, b in zip(sizes, sizes[1:])), sizes
    page.wait_for_timeout(350)


def check_editor(browser, theme):
    context, page, errors = setup(browser, theme, reduced_motion='no-preference')
    try:
        page.evaluate('deliver', {**CATALOG, 'continuity': 'v1'})
        stage(page)
        # Keep the simulated desktop current through the real notification timeout.
        page.evaluate("""()=>{
          let id=1;
          setInterval(async()=>feed(await records({id:++id})),600);
        }""")
        page.wait_for_timeout(500)
        field, key = page.locator('#systemText'), page.locator('#keyboard')
        box = page.locator('#inputBar').bounding_box()
        assert box == dict(x=0, y=774, width=390, height=70), box
        key.tap()
        sample_morph(page, True)
        expect(field).to_be_focused()
        expect(page.locator('#commitText')).to_be_disabled()
        viewport(page, 574)
        field.fill(DRAFT)
        expect(page.locator('#commitText')).to_be_enabled()
        initial = geometry(page)
        assert initial['height'] == 122 and abs(initial['inner'] - 62) < .02, initial
        assert initial['ink'] == ('rgb(242, 242, 245)' if theme == 'dark' else 'rgb(22, 22, 24)')
        field.fill(DRAFT * 8)
        expect(field).to_have_css('height', '69px')
        assert field.evaluate('e=>e.scrollHeight>e.clientHeight')
        field.fill(DRAFT)
        expect(field).to_have_css('height', '46px')
        page.locator('#fnKey').tap()
        expect(page.locator('#manageShortcuts')).to_be_visible()
        page.evaluate('()=>Promise.all(quickBar.getAnimations().map(a=>a.finished))')
        assert page.locator('#kbdSheet').bounding_box()['height']==initial['height']
        assert page.evaluate('''()=>{
          const [fn,rail,send]=[fnKey,quickBar,commitText].map(n=>n.getBoundingClientRect());
          return rail.left>=fn.right&&rail.right<=send.left-4&&rail.width>80&&
            Math.abs(rail.top+rail.bottom-fn.top-fn.bottom)<1&&
            Math.abs(rail.top+rail.bottom-send.top-send.bottom)<1;
        }''')
        page.locator('#fnKey').tap()
        expect(page.locator('#quickBar')).to_be_hidden()
        notify(page)
        page.wait_for_function('islandShape.getAnimations().length>0')
        steps = page.evaluate("""()=>{
          const pop=islandShape.getAnimations()[0], samples=[];
          pop.pause();
          for(let ms=0;ms<=320;ms+=20){
            pop.currentTime=ms;
            const sheet=kbdSheet.getBoundingClientRect(),ball=islandShape.getBoundingClientRect();
            samples.push([sheet.width,ball.width,seamEyes.getBoundingClientRect().top-dynamicPill.getBoundingClientRect().bottom]);
          }
          pop.finish();
          return samples;
        }""")
        assert all(a[0]==initial['width'] for a in steps) and steps[0][1]<steps[-1][1], steps
        assert all(step[2]>=12 for step in steps), steps
        assert initial['width'] == geometry(page, True)['width']
        expect(field).to_be_focused()
        expect(field).to_have_value(DRAFT)
        expect(page.locator('#island[data-peel]')).to_have_count(0, timeout=6500)
        page.wait_for_timeout(350)
        assert geometry(page)['width'] == initial['width']
        page.locator('#trackpad').tap()
        sample_morph(page, False)
        expect(field).to_be_hidden()
        expect(field).to_have_value(DRAFT)
        assert not page.evaluate("commands.some(m=>['click','text'].includes(m.type))")
        viewport(page, 844)
        key.tap()
        viewport(page, 574)
        page.wait_for_timeout(400)
        viewport(page, 844)
        expect(field).to_be_hidden()
        key.tap()
        page.wait_for_timeout(400)
        page.go_back()
        expect(field).to_be_hidden()
        expect(field).to_have_value(DRAFT)
        key.tap()
        page.wait_for_timeout(380)
        page.locator('#files').tap()
        with page.expect_file_chooser() as picker:
            page.locator('#chooseFile').tap()
        picker.value.set_files([])
        field.focus()
        expect(field).to_have_value(DRAFT)
        assert not errors, errors
    finally:
        context.close()


def check_switch(browser):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        page.evaluate('deliver', {**CATALOG, 'continuity': 'v1'})
        stage(page)
        page.locator('#keyboard').tap()
        field = page.locator('#systemText')
        field.fill(DRAFT)
        viewport(page, 574)
        held=[]
        page.route('**/v2/files/upload',lambda route:held.append(route))
        page.evaluate("""()=>{
          const dt=new DataTransfer();
          dt.items.add(new File(['notes'],'资料.txt',{type:'text/plain'}));
          systemText.dispatchEvent(new ClipboardEvent('paste',{clipboardData:dt,bubbles:true,cancelable:true}));
        }""")
        expect(page.locator('#attachments .cancel-upload')).to_be_visible()
        for target, epoch in [('browser', 12), ('editor', 13)]:
            notify(page, target)
            page.wait_for_timeout(450)
            expect(page.locator('#island[data-peel]')).to_be_visible()
            expect(field).to_be_focused()
            page.evaluate("()=>{window.lostFocus=false;systemText.onblur=()=>window.lostFocus=true}")
            start = page.locator('#kbdSheet').bounding_box()
            icon = page.locator('#dynamicPill .pill-icon').bounding_box()
            page.locator('#dynamicPill').tap()
            expect(page.locator('#switchMotion[data-origin=composer]')).to_be_visible()
            expect(page.locator('#characterHands')).to_be_hidden()
            page.wait_for_timeout(95)
            flying = page.locator('.switch-symbol').bounding_box()
            assert flying['y'] < icon['y'] and not page.evaluate('lostFocus')
            expect(field).to_be_focused()
            assert page.locator('#kbdSheet').bounding_box() == start
            expect(page.locator('#attachments .cancel-upload')).to_be_visible()
            selected = page.wait_for_function(
                "id=>commands.find(m=>m.type==='selectTarget'&&m.windowId===id)", arg=target).json_value()
            expect(page.locator('#switchMotion')).to_be_visible()
            expect(field).to_be_focused()
            page.evaluate('deliver', dict(selected, type='targetSelected', epoch=epoch))
            page.evaluate('async a=>feed(await records(a))', dict(id=1, mediaEpoch=selected['media_epoch'], epoch=epoch))
            expect(page.locator('#switchMotion')).to_be_hidden()
            expect(field).to_be_focused()
            assert not page.evaluate("lostFocus||commands.some(m=>m.type==='text')")
            assert page.evaluate("()=>{const mid=e=>e.getBoundingClientRect().top+e.getBoundingClientRect().height/2;return Math.abs(mid(split)-mid(seamMouth))<=1||!split.offsetHeight}")
            expect(field).to_have_value(DRAFT if target == 'editor' else '')
            expect(page.locator('#attachments .cancel-upload')).to_be_visible()
            assert len(held)==1 and held[0].request.post_data_json['action']=='start'
        held[0].abort()
        assert not errors, errors
    finally:
        context.close()


def check_stale_press(browser):
    context, page, errors = setup(browser, 'dark')
    try:
        page.evaluate('deliver', {**CATALOG, 'continuity': 'v1'})
        stage(page)
        page.locator('#keyboard').tap()
        field = page.locator('#systemText')
        field.fill(DRAFT)
        commit = page.locator('#commitText')
        expect(commit).to_be_enabled()
        expect(commit).to_be_disabled(timeout=4000)
        expect(commit).to_have_attribute('data-waiting', '')
        box = commit.bounding_box()
        touch = touch_points(page)
        touch('Start', (box['x'] + box['width']/2, box['y'] + box['height']/2))
        page.evaluate('async()=>feed(await records({id:2}))')
        expect(commit).to_be_enabled()
        touch('End')
        page.wait_for_timeout(100)
        assert not page.evaluate("commands.some(m=>m.type==='text')"), 'Sent on release after fresh paint'
        expect(field).to_have_value(DRAFT)
        commit.tap()
        assert page.evaluate("commands.filter(m=>m.type==='text').length===1")
        assert not errors, errors
    finally:
        context.close()


def check_short(browser, width, height, ime, *, theme='dark', bubble=True):
    context, page, errors = setup(browser, theme, width, height)
    try:
        stage(page)
        page.locator('#keyboard').tap()
        viewport(page, ime)
        if bubble:
            notify(page)
        for state in ('empty', 'draft', 'shortcuts'):
            if state == 'draft':
                page.locator('#systemText').fill(DRAFT)
            elif state == 'shortcuts':
                page.locator('#fnKey').tap()
            page.evaluate('()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))')
            shape = geometry(page, bubble, width*20 >= height*23)
            # CSS scales every radius down if any opposing pair exceeds its edge.
            # A computed top-left radius on its own does not catch this.
            data = page.evaluate("""()=>{
              const style=getComputedStyle(kbdSheet),box=kbdSheet.getBoundingClientRect();
              const [tl,tr,br,bl]=['TopLeft','TopRight','BottomRight','BottomLeft']
                .map(c=>parseFloat(style['border'+c+'Radius']));
              const buttons=[...quickBar.querySelectorAll('button')];
              return {scale:Math.min(1,box.width/Math.max(tl+tr,bl+br),box.height/Math.max(tl+bl,tr+br)),
                overflow:kbdSheet.scrollHeight-kbdSheet.clientHeight,scroll:kbdSheet.scrollTop,
                lines:systemText.clientHeight/parseFloat(getComputedStyle(systemText).lineHeight),
                rows:new Set(buttons.map(b=>b.getBoundingClientRect().top)).size,
                extra:quickBar.scrollWidth-quickBar.clientWidth};
            }""")
            assert data['scale'] == 1 and not data['overflow'] and not data['scroll'], (state, shape, data)
            assert shape['space'] >= 32, (state, shape)
            if state != 'empty':
                assert data['lines'] >= 2, data
            if state == 'shortcuts':
                assert data['rows'] == 1 and data['extra'] > 0, data
                # Count distinct runs of painted pixels, not just canvas bounds.
                dots = page.locator('.edge-wheel').evaluate_all("""rails=>rails.map(c=>{
                  const pixels=c.getContext('2d').getImageData(0,0,c.width,c.height).data;
                  let groups=0,previous=false;
                  for(let y=0;y<c.height;y++){
                    let painted=false;
                    for(let x=0;x<c.width;x++)painted ||= pixels[4*(y*c.width+x)+3]>3;
                    if(painted&&!previous)groups++;
                    previous=painted;
                  }
                  return groups;
                })""")
                assert dots[0] == dots[1] and dots[0] >= 5, dots
                if width*20 >= height*23:
                    # Check the outermost corner of every painted pixel against
                    # the two left quarter circles, including antialiasing.
                    leak = page.locator('#edgeWheelLeft').evaluate("""c=>{
                      const rail=c.getBoundingClientRect(),pad=trackpad.getBoundingClientRect();
                      const sheet=work.getBoundingClientRect();
                      const r=parseFloat(getComputedStyle(work,'::before').borderTopLeftRadius);
                      const pixels=c.getContext('2d').getImageData(0,0,c.width,c.height).data;
                      for(let y=0;y<c.height;y++)for(let x=0;x<c.width;x++){
                        if(!pixels[(y*c.width+x)*4+3])continue;
                        const dx=rail.left+x*rail.width/c.width-pad.left;
                        const dy=Math.min(rail.top+y*rail.height/c.height-sheet.top,
                          sheet.bottom-rail.top-(y+1)*rail.height/c.height);
                        if(Math.hypot(Math.max(0,r-dx),Math.max(0,r-dy))>=r)return {r,dx,dy};
                      }
                      return null;
                    }""")
                    assert leak is None, (width, height, ime, theme, bubble, leak)
                box = page.locator('#quickBar').bounding_box()
                x, y = box['x'] + box['width'] - 26, box['y'] + box['height']/2
                swipe = touch_points(page)
                swipe('Start', (x, y))
                for step in range(1, 6):
                    swipe('Move', (x - step*22, y))
                swipe('End')
                page.wait_for_function('()=>quickBar.scrollLeft>0')
                expect(page.locator('#systemText')).to_be_focused()
                assert not page.evaluate("commands.some(m=>['key','text'].includes(m.type))")
                for selector in ('#arrowKeys button', '#selectAll', '#keys button', '#manageShortcuts'):
                    assert page.locator(selector).first.evaluate("""button=>{
                      const row=button.closest('#quickBar');
                      const bounds=row.getBoundingClientRect(),r=button.getBoundingClientRect();
                      row.scrollLeft+=r.x+r.width/2-bounds.x-bounds.width/2;
                      const b=button.getBoundingClientRect();
                      return button.contains(document.elementFromPoint(b.x+b.width/2,b.y+b.height/2));
                    }"""), selector
        expect(page.locator('#systemText')).to_have_value(DRAFT)
        assert not errors, errors
    finally:
        context.close()


def check_ambience(browser, mode):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        if mode != 'stars':
            page.locator('#homeSettings').tap()
            page.locator('[data-open=appearanceSheet]').tap()
            page.locator(f'#ambience [data-value={mode}]').tap()
            page.locator('#appearanceSheet [data-back]').tap()
            page.locator('#overlaySheet [data-back]').tap()
            expect(page.locator('#overlaySheet')).to_be_hidden()
        canvas = page.locator('canvas#seamScenery')
        expect(canvas).to_have_count(1)
        if mode == 'stars':
            page.evaluate(PROBE)
        stage(page)
        page.wait_for_timeout(550)
        if mode != 'stars':
            page.evaluate(PROBE)
        page.locator('#keyboard').tap()
        page.wait_for_timeout(380)
        if mode == 'stars':
            page.wait_for_function('()=>skyStats.stars.length>=140')
            stars = page.evaluate('skyStats.stars')
        viewport(page, 574)
        page.locator('#systemText').fill(DRAFT)
        notify(page)
        page.wait_for_timeout(400)
        geometry(page, True)
        expect(page.locator('#seamEyes')).to_be_visible()
        if mode == 'clean':
            expect(canvas).to_be_hidden()
            assert page.evaluate('!skyStats.frames&&!skyStats.pending.size')
        else:
            expect(canvas).to_be_visible()
            expect(canvas).to_have_css('pointer-events', 'none')
            if mode == 'stars':
                page.wait_for_function('()=>!skyStats.pending.size')
                assert page.evaluate('skyStats.stars') == stars
            else:
                page.wait_for_function('()=>skyStats.hits>0')
                assert not page.evaluate('skyStats.leaks'), page.evaluate('skyStats.firstLeak')
            page.emulate_media(reduced_motion='reduce')
            expect(canvas).to_be_hidden()
            assert page.evaluate('skyStats.pending.size') == 0
        expect(page.locator('#systemText')).to_have_value(DRAFT)
        assert not errors, errors
    finally:
        context.close()


def check_integration(browser):
    check_stale_press(browser)
    for size in ((390, 844, 220), (430, 932, 220), (320, 568, 220), (844, 390, 210), (568, 320, 180)):
        if size[0] > size[1]:
            for theme in ('light', 'dark'):
                for bubble in (False, True):
                    check_short(browser, *size, theme=theme, bubble=bubble)
        else:
            check_short(browser, *size)
    print('Manual submit after fresh paint, unscaled corners and compact shortcut scroll passed')
    for mode in ('stars', 'rain', 'snow', 'clean'):
        check_ambience(browser, mode)
        print(mode, 'with the composer and floating notification passed')


def check_sizes(browser):
    for width, height, ime in [(320, 568, 300), (390, 844, 220), (430, 932, 550), (568, 320, 180), (844, 390, 210), (1280, 760, 380)]:
        context, page, errors = setup(browser, 'light', width, height)
        try:
            stage(page)
            page.locator('#keyboard').tap()
            viewport(page, ime)
            page.locator('#systemText').fill(DRAFT)
            geometry(page, False, width*20 >= height*23)
            notify(page)
            geometry(page, True, width*20 >= height*23)
            if width*20 >= height*23:
                # Both variables are derived from safe-area-inset-right on devices.
                page.locator('#screen').evaluate("""e=>{
                  e.style.setProperty('--safe-end','34px');
                  e.style.setProperty('--right','34px');
                  window.dispatchEvent(new Event('resize'));
                }""")
                page.wait_for_timeout(100)
                geometry(page, True, wide=True, right=34)
            assert not errors, errors
        finally:
            context.close()


if __name__ == '__main__':
    with browser_session(sys.argv[1]) as chrome:
        check_integration(chrome)
        check_sizes(chrome)
        print('Portrait and landscape edges, safe area, eye clearance, both rails and hit testing passed')
        for color in ('dark', 'light'):
            check_editor(chrome, color)
            print(color, 'composer morph, growth, shortcuts, file chooser, expiry, viewport and back passed')
        check_switch(chrome)
        print('Notification handoff and per-window draft restoration passed')
