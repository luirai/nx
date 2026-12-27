"""Exercise the mobile composer with a real Chrome executable and an isolated host."""
import sys

from playwright.sync_api import expect

from ui_remote_item211 import browser_session, fixture_icon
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
      const controls=[systemText,files,fnKey,commitText,...(island.hasAttribute('data-bubble')?[dynamicPill]:[])];
      const failed=controls.filter(x=>{
        const r=rect(x);
        return r.bottom>visualViewport.height||r.top<0||r.right>innerWidth||r.left<0||
          !x.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));
      }).map(x=>x.id);
      return {outer,inner:parseFloat(style.borderTopLeftRadius),ink:style.backgroundColor,
        gaps:[sheet.left-host.left,sheet.top-host.top,pad.right-sheet.right],
        center:ball.top+ball.height/2-host.top,
        width:sheet.width,height:sheet.height,bubble:[ball.width,ball.height,ball.left-sheet.right,pad.right-ball.right],
        space:pad.height,rails:[...document.querySelectorAll('.edge-wheel')].filter(x=>
          rect(x).top>=sheet.bottom&&rect(x).bottom<=visualViewport.height+.1&&rect(x).height>0).length,
        eyes:!eyes.width||(wide?eyes.right<=sheet.left:eyes.bottom<=sheet.top),
        overflow:[kbdSheet,systemText,systemBar,dynamicPill].filter(x=>x.scrollWidth>x.clientWidth+1).map(x=>x.id),failed};
    }""", wide)
    assert abs(data['inner'] - max(24, data['outer'] - 12)) < .02, data
    for gap, target in zip(data['gaps'], [12, 12, right + (48 if bubble else 0)]):
        assert abs(gap - target) < .04, data
    if bubble:
        assert all(abs(v - n) < .04 for v, n in zip(data['bubble'], [40, 40, 8, right])), data
        assert abs(data['center'] - data['outer']) < .04, data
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
    assert abs(sizes[0][0] - 28) < .1 and abs(sizes[0][1] - 4) < .1, sizes[0]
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
        assert initial['height'] == 122 and abs(initial['inner'] - 62.1) < .02, initial
        assert initial['ink'] == ('rgb(242, 242, 245)' if theme == 'dark' else 'rgb(22, 22, 24)')
        field.fill(DRAFT * 8)
        expect(field).to_have_css('height', '69px')
        assert field.evaluate('e=>e.scrollHeight>e.clientHeight')
        field.fill(DRAFT)
        expect(field).to_have_css('height', '46px')
        page.locator('#fnKey').tap()
        expect(page.locator('#manageShortcuts')).to_be_visible()
        page.locator('#fnKey').tap()
        notify(page)
        # Sample both animations on the same clock to catch transient overlap.
        steps = page.evaluate("""()=>{
          const slide=kbdSheet.getAnimations().find(a=>a.transitionProperty==='margin-right');
          const pop=island.getAnimations()[0], samples=[];
          for(const a of [slide,pop])a.pause();
          for(let ms=0;ms<=280;ms+=20){
            slide.currentTime=pop.currentTime=ms;
            const sheet=kbdSheet.getBoundingClientRect(),ball=dynamicPill.getBoundingClientRect();
            samples.push([sheet.width,ball.left-sheet.right]);
          }
          slide.finish();pop.finish();
          return samples;
        }""")
        assert all(a[0] > b[0] and b[1] >= -.05 for a, b in zip(steps, steps[1:])), steps
        page.wait_for_timeout(100)
        split = geometry(page, True)
        assert initial['width'] - split['width'] == 48
        expect(field).to_be_focused()
        expect(field).to_have_value(DRAFT)
        expect(page.locator('#island[data-bubble]')).to_have_count(0, timeout=6500)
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
        with page.expect_file_chooser() as picker:
            page.locator('#files').tap()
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
        for target, epoch in [('browser', 12), ('editor', 13)]:
            notify(page, target)
            page.wait_for_timeout(450)
            page.locator('#dynamicPill').tap()
            selected = page.wait_for_function(
                "id=>commands.find(m=>m.type==='selectTarget'&&m.windowId===id)", arg=target).json_value()
            expect(page.locator('#switchMotion')).to_be_visible()
            assert page.locator('#kbdSheet').evaluate('e=>e.inert')
            viewport(page, 844)
            page.evaluate('deliver', dict(selected, type='targetSelected', epoch=epoch))
            page.evaluate('async a=>feed(await records(a))', dict(id=1, mediaEpoch=selected['media_epoch'], epoch=epoch))
            expect(page.locator('#switchMotion')).to_be_hidden()
            expect(field).to_have_value(DRAFT if target == 'editor' else '')
        assert not errors, errors
    finally:
        context.close()


def check_sizes(browser):
    for width, height, ime in [(320, 568, 300), (390, 844, 220), (430, 932, 550), (568, 320, 180), (844, 390, 210)]:
        context, page, errors = setup(browser, 'light', width, height)
        try:
            stage(page)
            page.locator('#keyboard').tap()
            viewport(page, ime)
            page.locator('#systemText').fill(DRAFT)
            geometry(page, False, width > height)
            notify(page)
            geometry(page, True, width > height)
            if width > height:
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
        check_sizes(chrome)
        print('Portrait and landscape edges, safe area, eye clearance, both rails and hit testing passed')
        for color in ('dark', 'light'):
            check_editor(chrome, color)
            print(color, 'composer morph, growth, shortcuts, file chooser, expiry, viewport and back passed')
        check_switch(chrome)
        print('Notification handoff and per-window draft restoration passed')
