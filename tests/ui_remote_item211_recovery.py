"""Capture production Chrome poses and assert recovery, layout and motion contracts."""
import math
import sys
from pathlib import Path

from ui_remote_composer import notify, viewport
from ui_remote_mobile_phase4 import WINDOW_ART
from ui_remote_item211 import (BUILD, CATALOG, browser_session, expect, hold_next_switch,
                               montage, pending_switch, setup, shoot, stage)


def sample(page):
    return shoot(page).resize((390, 844))


def proof_timeout(browser):
    ctx, page, errors = setup(browser, 'light')
    try:
        page.evaluate('deliver', dict(CATALOG, continuity='v1'))
        page.locator('#choices [data-target=editor]').tap()
        page.wait_for_function('()=>!!window.hello')
        status = dict(type='targetStatus', windowId='editor', media_epoch=1, epoch=11,
                      generation=11, protection=11, hostInstanceId='desktop',
                      targetState='ready', inputReady=False, statusSeq=1)
        page.evaluate('deliver', status)
        page.evaluate('async()=>feed(await records({id:1,epoch:11}))')
        pill = page.locator('#dynamicPill')
        expect(pill).to_have_text('等待画面确认 · 点此重试', timeout=3000)
        page.evaluate('deliver', dict(status, statusSeq=2))
        assert not page.evaluate("commands.some(m=>m.type==='acquire')")
        pill.tap()
        expect(pill).to_have_text('正在恢复窗口操控')
        page.locator('#trackpad').tap()
        page.mouse.wheel(0, 150)
        expect(pill).to_have_text('电脑未响应 · 点此重试', timeout=6500)
        sent = page.evaluate("commands.filter(m=>['acquire','releaseTargetInput','tap','wheel','text'].includes(m.type))")
        assert [m['type'] for m in sent] == ['acquire', 'releaseTargetInput'], sent
        assert sent[0].get('refresh') and sent[0]['automatic'] and not sent[0].get('activate')
        assert not errors, errors
    finally:
        ctx.close()
    print('Proof wait and recovery expire, trusted retry is single-flight and never replays')


def composer(browser, output):
    photos = []
    for theme in ('light', 'dark'):
        for width, height, ime in [(390, 844, 440), (844, 390, 230), (320, 568, 300)]:
            ctx, page, errors = setup(browser, theme, width, height)
            try:
                stage(page)
                page.locator('#keyboard').tap()
                page.locator('#systemText').fill('请核对这次调整的进度。')
                notify(page)
                page.evaluate("""async build=>{
                  const {announcePill}=await import(`/assets/${build}/surface.js?v=${build}`);
                  announcePill({kind:'connection',key:'target',text:'正在恢复窗口操控',persistent:true});
                }""", BUILD)
                expect(page.locator('#dynamicPill')).to_have_text('正在恢复窗口操控')
                expect(page.locator('#island[data-peel]')).to_be_visible()
                for h in (height, ime):
                    viewport(page, h)
                    page.wait_for_timeout(100)
                    stats = page.evaluate("""()=>{
                      const box=node=>node.getBoundingClientRect();
                      const v=box(videoCanvas), e=box(kbdSheet), b=box(dynamicPill);
                      const overlap=node=>{
                        const a=box(node);
                        return Math.max(0,Math.min(a.right,v.right)-Math.max(a.left,v.left))*
                          Math.max(0,Math.min(a.bottom,v.bottom)-Math.max(a.top,v.top));
                      };
                      return [v.width,b.width,Math.min(b.bottom-e.top,b.right-e.left),
                        ...[hint,stateCard,inputUpdate,controlBusy,focusZoom].map(overlap)];
                    }""")
                    assert stats[0] > 0 and stats[1] > 40 and stats[2] <= .1 and not any(stats[3:]), stats
                    if width == 390 and h == height:
                        photos.append(sample(page))
                    page.evaluate("""async build=>{
                      const {announcePill}=await import(`/assets/${build}/surface.js?v=${build}`);
                      announcePill({kind:'connection',key:'target',text:'正在重新连接工作电脑，草稿已保留。'.repeat(8),persistent:true});
                    }""", BUILD)
                assert not errors, errors
            finally:
                ctx.close()
    montage(photos, output / '01-composer-no-video-overlap.png')
    print('12 portrait/landscape/IME combinations, floating pill clears the editor')


def switching(browser, output):
    photos, widths = [], []
    for picker in (True, False):
        art = WINDOW_ART.replace('if (!roi', 'if (epoch===12) {ctx.save();ctx.scale(.625,.625);} if (!roi')
        art += '''
        if (epoch===12) {
          ctx.restore();
          ctx.fillStyle='#16171a';ctx.fillRect(0,750,1200,650);
          ctx.fillStyle='#eef0f3';ctx.font='bold 42px Segoe UI';
          ctx.fillText('项目进度',60,855);
          ctx.fillStyle='#414651';ctx.fillRect(60,920,1080,16);
          ctx.fillStyle='#70c1a3';ctx.fillRect(60,920,780,16);
          ctx.font='26px Segoe UI';ctx.fillText('已完成  72%',60,1000);
        }
        '''
        ctx, page, errors = setup(browser, 'light', reduced_motion='no-preference', window_art=art)
        try:
            hold_next_switch(page)
            if picker:
                _, request = pending_switch(page)
                phases = (.14, .34, .54, .61)
            else:
                stage(page)
                page.wait_for_timeout(450)
                widths.append(sample(page))
                notify(page)
                page.wait_for_timeout(440)
                page.locator('#dynamicPill').tap()
                request = page.evaluate("commands.find(m=>m.type==='selectTarget')")
                phases = (.12, .3, .42, .62)
            page.wait_for_function('()=>heldSwitch')
            assert page.locator('#switchMotion').get_attribute('data-origin') == ('picker' if picker else 'notification')
            for t in phases:
                page.evaluate("""t=>{
                  const cue=switchMotion.getAnimations()[0];
                  for(const a of heldSwitch.animations){
                    const {delay,duration}=a.effect.getTiming();
                    if(a!==cue)a.currentTime=delay+duration*t;
                  }
                  return new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)));
                }""", t)
                photos.append(sample(page))
            if not picker:
                page.evaluate('deliver', dict(request, type='targetSelected', epoch=12))
                page.evaluate("""async mediaEpoch=>feed(await records({
                  id:1,epoch:12,mediaEpoch,shape:[1200,1400],color:'#305378'}))""", request['media_epoch'])
                page.evaluate('heldSwitch.artwork.forEach(a=>a.finish())')
                expect(page.locator('#switchStill')).to_be_hidden()
                page.wait_for_timeout(400)
                fit = page.evaluate("""()=>{
                  const area=work.getBoundingClientRect(),s=stage.getBoundingClientRect(),style=getComputedStyle(work);
                  return [area.width-parseFloat(style.paddingLeft)-parseFloat(style.paddingRight)-s.width,
                    s.width/s.height,commands.filter(m=>m.type==='viewport'&&m.media_epoch===2).length];
                }""")
                assert abs(fit[0]) < 1 and abs(fit[1]-12/14) < .01 and fit[2] == 1, fit
                widths.append(sample(page))
            assert not errors, errors
        finally:
            ctx.close()
    montage(photos, output / '02-picker-classic-vs-notif.png', 4)
    montage(widths, output / '04-max-width-switch.png')
    print('Two switch origins, full available width, one viewport revision')


def sheets(browser, output):
    ctx, page, errors = setup(browser, 'light', reduced_motion='no-preference')
    photos = []
    try:
        stage(page)
        page.wait_for_timeout(450)
        grip = page.locator('#split').bounding_box()
        x, y = 195, grip['y'] + grip['height']/2
        page.mouse.move(x, y)
        page.mouse.down()
        for d in (30, 100, 200):
            page.mouse.move(x, y+d)
            page.evaluate("()=>new Promise(requestAnimationFrame)")
            displacement = page.locator('#split').bounding_box()['y']-grip['y']
            assert abs(displacement-72*(1-math.exp(-.38*d/72))) < 1, displacement
        page.mouse.up()
        page.wait_for_timeout(350)
        page.locator('#more').tap()
        page.wait_for_timeout(400)
        page.evaluate("""()=>{
          overlaySheet.querySelector('[data-open=connectionSheet]').click();
          window.layers=[...connectionSheet.getAnimations(),...overlaySheet.getAnimations({subtree:true})];
          layers.forEach(a=>a.pause());
        }""")
        for fraction in (0, .15, .31, .95):
            page.evaluate("f=>layers.forEach(a=>a.currentTime=f*a.effect.getTiming().duration)", fraction)
            photos.append(sample(page))
        page.evaluate('layers.forEach(a=>a.finish())')
        page.wait_for_timeout(80)
        page.mouse.move(22, 550)
        page.mouse.down()
        for d in (42, 121, 205, 335):
            page.mouse.move(22+d, 550)
            page.wait_for_timeout(35)
            data = page.evaluate("""()=>{
              const p=getComputedStyle(overlaySheet),c=getComputedStyle(connectionSheet);
              return [+p.opacity,+c.opacity,+c.zIndex-Number(p.zIndex),
                +getComputedStyle(overlaySheet.querySelector('.sheet-shade')).opacity,
                new DOMMatrix(p.transform).m41];
            }""")
            assert data[:2] == [1, 1] and data[2] > 0, data
            assert abs(data[3]-.12*(1-d/390)) < .002 and abs(data[4]+.28*(390-d)) < 1, data
            photos.append(sample(page))
        page.mouse.up()
        expect(page.locator('#connectionSheet')).to_be_hidden()
        expect(page.locator('#overlaySheet')).to_be_visible()
        page.wait_for_timeout(350)
        root = page.locator('#overlaySheet')
        rect = root.bounding_box()
        start = rect['y'] + 14
        page.mouse.move(195, start)
        page.mouse.down()
        limit = min(168, .45*rect['height'])
        for distance in (30, 70, 100):
            page.mouse.move(195, start+distance)
            page.wait_for_timeout(40)
            actual = root.bounding_box()['y']-rect['y']
            assert abs(actual-limit*(1-math.exp(-.68*distance/limit))) < 1, actual
        # A slow, sub-threshold release must return to the identical rest pose.
        page.wait_for_timeout(120)
        page.mouse.up()
        page.wait_for_timeout(350)
        assert abs(root.bounding_box()['y']-rect['y']) < .1
        page.mouse.move(195, start)
        page.mouse.down()
        page.mouse.move(195, start+140)
        page.wait_for_timeout(120)
        page.mouse.up()
        expect(root).to_be_hidden()
        assert not errors, errors
    finally:
        ctx.close()
    montage(photos, output / '03-settings-push-pop-frames.png', 4)
    print('Spring pull and two-layer settings push and swipe-back passed')


if __name__ == '__main__':
    folder = Path(sys.argv[2])
    folder.mkdir(exist_ok=True, parents=True)
    with browser_session(sys.argv[1]) as chrome:
        proof_timeout(chrome)
        composer(chrome, folder)
        switching(chrome, folder)
        sheets(chrome, folder)
