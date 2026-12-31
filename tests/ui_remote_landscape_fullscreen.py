"""Real Chrome geometry and target changes against the isolated streaming peer."""
import json
from pathlib import Path
import sys
from statistics import median

from playwright.sync_api import expect
from ui_remote_item208 import browser_session, workspace


def check(browser, theme, folder):
    with workspace(browser, theme, scale=2) as (page, host):
        page.set_viewport_size(dict(width=844, height=390))
        page.wait_for_timeout(650)
        loc = page.locator
        assert page.evaluate('devicePixelRatio') == 2

        def shot(name):
            if folder:
                page.screenshot(path=folder / f'{name}-{theme}.png')

        def drag(dx):
            r = loc('#split').bounding_box()
            x, y = r['x']+r['width']/2, r['y']+r['height']/2
            page.mouse.move(x, y)
            page.mouse.down()
            page.mouse.move(x+dx, y, steps=20)
            page.wait_for_timeout(55)

        def width():
            return loc('#stage').bounding_box()['width']

        initial = width()
        page.evaluate("""()=>{
          window.samples=[];
          // Sample after the production ResizeObserver has fitted the plane.
          // RAF runs before observer delivery and sees the preceding frame.
          const probe=new ResizeObserver(()=>{
            const t=performance.now();
            if(work.classList.contains('split-dragging')){
              const a=stage.getBoundingClientRect(),b=plane.getBoundingClientRect();
              samples.push([t,a.width,b.width,b.height,stage.offsetWidth]);
            }
          });
          probe.observe(stage);
        }""")
        drag(-102)
        moved = width()
        assert abs(initial-moved-102)<1, (initial, moved)
        frames = page.evaluate('samples')
        assert len(set(f[1] for f in frames))>=8, frames
        assert all(abs(a-b)<1 and abs(b-1.6*h)<1 and abs(a-css)<1 for _,a,b,h,css in frames), frames
        times = [b[0]-a[0] for a,b in zip(frames,frames[1:])]
        print('drag resize ms median/max', median(times), max(times), 'frames',len(frames))
        before = loc('#plane').bounding_box()
        page.mouse.up()
        page.wait_for_timeout(350)
        after = loc('#plane').bounding_box()
        jump = max(abs(v-after[k]) for k,v in before.items())
        print(theme, initial, moved, jump)
        assert jump<1 and abs(width()-moved)<1
        page.evaluate("""()=>{window.hits=[];
          const ctx=seamScenery.getContext('2d'),arc=ctx.arc.bind(ctx);
          ctx.arc=(x,y,...args)=>{hits.push([x,y]);arc(x,y,...args)};
          document.querySelector('#ambience [data-value=rain]').click()}""")
        rect = loc('#plane').bounding_box()
        page.wait_for_function('y=>hits.some(p=>Math.abs(p[1]-y)<1)',arg=rect['y'])
        assert any(rect['x']<x<rect['x']+rect['width'] and abs(y-rect['y'])<1
                   for x,y in page.evaluate('hits')), (rect,page.evaluate('hits.slice(0,4)'))
        if theme=='dark':
            page.evaluate("""()=>{hits.length=0;
              document.querySelector('#ambience [data-value=snow]').click()}""")
            page.wait_for_function('y=>hits.some(p=>Math.abs(p[1]-y)<1)',arg=rect['y'])
        host.control_socket.send(json.dumps(dict(type='hostNotification', id='edge', app='Orca',
                                                body='任务已完成', windowId='chrome')))
        expect(loc('#dynamicPill')).to_be_visible()
        page.wait_for_selector('#island[data-state=notice]:not([data-morphing])')
        shot('17-landscape-split')
        page.evaluate("""async()=>{
          const frame=()=>new Promise(requestAnimationFrame), rect=e=>e.getBoundingClientRect();
          const saved=work.style.getPropertyValue('--frame-scale');
          for(let i=55;i<=100;i++){
            work.style.setProperty('--frame-scale',i/100);await frame();await frame();
            const a=rect(trackpad), b=rect(dynamicPill);
            for(const el of [more,pick,keyboard,dynamicPill]){
              const r=rect(el);
              if(!r.width||r.left<a.left||r.right>a.right||r.top<0||r.bottom>390)
                throw Error(el.id+' '+i+' '+JSON.stringify([r,a]));
            }
            if(b.top>24||Math.abs(b.left+b.width/2-a.left-a.width/2)>1||b.left<rect(stage).right)
              throw Error('pill '+JSON.stringify([b,a]));
          }
          work.style.setProperty('--frame-scale',saved);await frame();await frame();
        }""")
        page.wait_for_function("()=>!island.hasAttribute('data-kind')", timeout=7000)
        page.evaluate("""()=>{window.sizes=[];
          function record(){sizes.push(stage.getBoundingClientRect().width);requestAnimationFrame(record)}
          record()}""")
        drag(280)
        # Start the flight trace at release, excluding the last held drag frame.
        page.evaluate("()=>window.addEventListener('pointerup',()=>sizes.length=0,{capture:true,once:true})")
        page.mouse.up()
        page.wait_for_timeout(520)
        sizes = page.evaluate('sizes')
        assert len(set(sizes))>=7 and all(b>=a for a,b in zip(sizes,sizes[1:])),sizes
        assert width()==844
        host.control_socket.send(json.dumps(dict(type='hostNotification', id='full', app='Orca',
                                                body='预览已就绪', windowId='chrome')))
        expect(loc('#dynamicPill')).to_be_visible()
        page.wait_for_selector('#island[data-state=notice]:not([data-morphing])')
        bubble = loc('#dynamicPill').bounding_box()
        assert page.evaluate('''()=>island.dataset.state==='notice'&&
            Math.abs(islandShape.getBoundingClientRect().top-10)<1&&
            getComputedStyle(dockGrip,'::before').content==='none' ''')
        assert bubble['y']<=12 and abs(bubble['x']+bubble['width']/2-422)<1

        def swipe(y, end):
            page.mouse.move(422,y)
            page.mouse.down()
            page.mouse.move(422,end,steps=6)
            page.mouse.up()

        swipe(40,4)
        expect(loc('#dynamicPill')).to_be_hidden()
        swipe(12,57)
        expect(loc('#fullApps')).to_be_visible()
        page.wait_for_timeout(280)
        swipe(47,3)
        expect(loc('#fullApps')).to_be_hidden()
        loc('#dockGrip').tap()
        page.touchscreen.tap(190,200)
        expect(loc('#fullApps')).to_be_hidden()
        loc('#dockGrip').tap()
        expect(loc('#fullApps')).to_be_visible()
        page.wait_for_timeout(320)
        shot('18-fullscreen-switcher')
        loc('#fullApps [data-target=chrome]').tap()
        expect(loc('#cTargetName')).to_have_text('Browser')
        expect(loc('#keyboard')).to_be_enabled()
        assert host.targets[-1]=='chrome' and width()==844
        loc('#dockGrip').tap()
        loc('#floatKeys').tap()
        expect(loc('#systemText')).to_be_focused()
        assert width()==844
        loc('#dockGrip').tap()
        page.evaluate('sizes.length=0')
        loc('#exitFull').tap()
        page.wait_for_timeout(550)
        sizes = page.evaluate('sizes')
        assert len(set(sizes))>=7 and all(b<=a for a,b in zip(sizes,sizes[1:])),sizes
        assert abs(width()-moved)<1
        page.emulate_media(reduced_motion='reduce')
        drag(280)
        page.mouse.up()
        assert width()==844
        loc('#dockGrip').tap()
        loc('#exitFull').tap()
        assert abs(width()-moved)<1

        # Force ellipsis on the narrowest supported pane and hit-test the
        # actual buttons, including the two controls next to rounded corners.
        page.set_viewport_size(dict(width=560, height=320))
        page.wait_for_function('()=>innerWidth===560&&work.getBoundingClientRect().bottom===320')
        page.evaluate("""async()=>{
          cTargetName.textContent='Window'.repeat(100);
          const rect=n=>n.getBoundingClientRect();
          for(let i=55;i<=100;i++){
            work.style.setProperty('--frame-scale',i/100);
            await new Promise(requestAnimationFrame);
            for(const e of [more,pick,keyboard]){
              const r=rect(e),b=rect(trackpad);
              if(r.left<b.left||r.right>b.right||r.bottom>innerHeight||
                 !e.contains(document.elementFromPoint(r.left+r.width/2,r.top+r.height/2)))
                throw Error(e.id+' at '+i+' '+JSON.stringify([r,b,document.elementFromPoint(r.left+r.width/2,r.top+r.height/2)?.id]));
            }
            if(cTargetName.scrollWidth<=cTargetName.clientWidth||
                getComputedStyle(cTargetName).textOverflow!=='ellipsis')throw Error('title');
          }
        }""")


if __name__ == '__main__':
    destination = Path(sys.argv[2]) if len(sys.argv)>2 else None
    if destination:
        destination.mkdir(exist_ok=True, parents=True)
    with browser_session(sys.argv[1]) as chrome:
        for theme in ('light','dark'):
            check(chrome, theme, destination)
