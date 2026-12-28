"""Trusted Chrome gestures on the production mobile viewport, with an isolated peer."""
from pathlib import Path
import sys
from playwright.sync_api import expect
from ui_remote_item211 import CATALOG, browser_session, setup
from ui_remote_mobile_phase4 import WINDOW_ART, grant, select_editor
from ui_remote_item208 import touch, zoom_state, wait_for_zoom


def exercise(browser, theme, output):
    art = WINDOW_ART.replace("ctx.fillStyle = '#202229';", """
    ctx.fillText('三、验收记录', 1200, 815);
    ctx.fillText('验证输入、静帧和连续切换。', 1200, 902);
    ctx.fillStyle = '#202229';""")
    ctx, page, errors = setup(browser, theme, reduced_motion='no-preference', window_art=art)
    try:
        grant(page, select_editor(page, overlay=True))
        page.wait_for_timeout(850)
        assert page.evaluate('devicePixelRatio') == 2
        grip = page.locator('#split')
        mouse = page.mouse
        finger = touch(page)

        def stroke(dx, dy=0, hold=False):
            box = grip.bounding_box()
            x, y = box['x']+box['width']/2, box['y']+box['height']/2
            finger('Start', (x, y))
            for step in range(1, 11):
                finger('Move', (x+dx*step/10, y+dy*step/10))
            if not hold:
                finger('End')

        frame = page.locator('#plane').bounding_box()
        u, v = (.2, .25) if theme == 'light' else (.82, .78)
        page.touchscreen.tap(frame['x']+frame['width']*u, frame['y']+frame['height']*v)
        before = zoom_state(page)
        stroke(140, 4, True)
        page.wait_for_timeout(300)
        after = zoom_state(page)
        assert grip.get_attribute('aria-valuenow') == '100'
        assert grip.get_attribute('data-zoom') == '2.6×'
        expect(page.locator('#seamEyes')).to_have_attribute('data-pose','focus_zoom')
        assert grip.evaluate('''node=>{
          const c=node.querySelector('#zoomWave'),ctx=c.getContext('2d');
          return getComputedStyle(node,'::before').backgroundImage==='none' &&
            getComputedStyle(c).opacity==='1' &&
            ctx.getImageData(0,0,c.width,c.height).data.some((v,i)=>i%4===3&&v>90);
        }''')
        assert 2.5 <= after['scale'] <= 3, after
        drift = max(abs(a-b) for a, b in zip(before['tip'], after['tip']))
        assert drift < 1, drift
        picture = page.locator('#plane').bounding_box()
        for pos, dim in [('x', 'width'), ('y', 'height')]:
            assert picture[pos] <= frame[pos]+.1
            assert picture[pos]+picture[dim] >= frame[pos]+frame[dim]-.1
        if output:
            page.screenshot(path=output / f'15-dynamic-bar-zoom-{theme}.png')
        finger('End')
        x, y = round(frame['x']+frame['width']*.45), round(frame['y']+frame['height']*.4)
        page.touchscreen.tap(x, y)
        tap = page.evaluate("commands.filter(m=>m.type==='tap').at(-1)")

        def inverse_error(packet, x, y):
            return max(abs(packet['x']-((x-picture['x'])/picture['width']*1920-20)/1880),
                       abs(packet['y']-((y-picture['y'])/picture['height']*1200-10)/1060))

        error = inverse_error(tap, x, y)
        assert error < .01, (tap, error)
        page.evaluate("async ()=>feed(await records({id:2,overlay:true}))")
        finger('Start', (x, y))
        page.wait_for_timeout(520)
        finger('Move', (x+30, y+20))
        down = page.wait_for_function("()=>commands.find(m=>m.type==='mouse_down')").json_value()
        page.evaluate("m=>deliver({...m,type:'ack'})", down)
        drag = page.wait_for_function("()=>commands.find(m=>m.type==='move'&&m.gestureId)").json_value()
        finger('End')
        drag_error = inverse_error(drag, x+30, y+20)
        assert drag_error < .01, (drag, drag_error)
        pad = page.locator('#trackpad').bounding_box()
        direction = 1 if theme == 'light' else -1
        mouse.move(195-145*direction, pad['y']+70)
        mouse.down()
        mouse.move(195+145*direction, pad['y']+70, steps=10)
        mouse.up()
        page.wait_for_timeout(350)
        delta = page.locator('#plane').bounding_box()['x']-picture['x']
        assert delta*direction < -10, delta
        tip = zoom_state(page)['tip']
        assert frame['x'] <= tip[0] <= frame['x']+frame['width']
        page.evaluate('''direction=>{
          const last=commands.filter(m=>m.type==='move').at(-1);
          deliver({...last,type:'ack',cursor:{...last,protocol:'cursor-v1',x:direction>0 ? .03 : .97,y:.5}});
        }''', direction)
        corrected = zoom_state(page)['tip']
        assert (corrected[0]-tip[0])*direction < -40
        assert frame['x'] <= corrected[0] <= frame['x']+frame['width']
        expect(grip).not_to_have_attribute('data-zoom', '2.6×')
        grip.tap()
        wait_for_zoom(page, 1)
        stroke(140)
        stroke(-137)
        wait_for_zoom(page, 1)
        stroke(3, -48)
        assert int(grip.get_attribute('aria-valuenow')) < 100
        page.wait_for_timeout(500)
        assert not grip.get_attribute('data-activity')
        status = dict(CATALOG['status'], resume=dict(enabled=True, latest=dict(phase='resuming', waiting=1)))
        page.evaluate('deliver', dict(CATALOG, status=status))
        expect(grip).to_have_attribute('data-activity', '正在接续任务')
        animation = "()=>getComputedStyle(seamMouth).animationName"
        assert page.evaluate(animation) == 'taskPulse'
        grip.tap()
        pill = page.locator('#dynamicPill')
        expect(pill).to_contain_text('正在接续任务')
        page.wait_for_timeout(450)
        stroke(90)
        expect(pill).to_be_hidden()
        wait_for_zoom(page, 1)
        page.emulate_media(reduced_motion='reduce')
        assert page.evaluate(animation) == 'none'
        status['switching'] = dict(active=True)
        page.evaluate('deliver', dict(CATALOG, status=status))
        expect(grip).to_have_attribute('data-activity', '正在切换账号')
        expect(page.locator('#videoCanvas')).to_be_hidden()
        expect(page.locator('#keyboard')).to_be_disabled()
        page.evaluate('deliver', CATALOG)
        expect(grip).not_to_have_attribute('data-activity', '正在切换账号')
        # A switch invalidates the old picture. Zoom resumes on the new binding.
        page.wait_for_function('()=>hello.media_epoch>1')
        page.evaluate('async()=>feed(await records({id:1,overlay:true}))')
        expect(page.locator('#videoCanvas')).to_be_visible()
        stroke(140)
        assert zoom_state(page)['scale'] > 2
        page.locator('#pick').click()
        page.locator('#choices .app-slide[aria-label^="浏览器"]').click()
        page.locator('#choices [data-target=browser]').click()
        page.wait_for_function("()=>commands.some(m=>m.type==='selectTarget')")
        page.evaluate("""async ()=>{
          const request=commands.find(m=>m.type==='selectTarget');
          deliver({...request,type:'targetSelected',epoch:12});
          await feed(await records({id:1,mediaEpoch:request.media_epoch,epoch:12,overlay:true}));
        }""")
        wait_for_zoom(page, 1)
        expect(page.locator('#switchMotion')).to_be_hidden()
        stroke(115)
        assert zoom_state(page)['scale'] > 2
        page.locator('#more').click()
        page.locator('#control').click()
        wait_for_zoom(page, 1)
        assert not errors, errors
        print(theme, after['scale'], 'anchor drift', drift, 'tap error', error, 'drag error', drag_error, 'pan', delta)
    finally:
        ctx.close()


if __name__ == '__main__':
    with browser_session(sys.argv[1]) as chrome:
        for theme in ('light', 'dark'):
            exercise(chrome, theme, Path(sys.argv[2]) if len(sys.argv)>2 else None)
