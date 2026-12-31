"""Check the full-screen notice independently of splitter animation timing."""
import sys

from ui_remote_item208 import browser_session, workspace


def check_notice(page, screenshot=None):
    """Seek the actual morph so slow frame delivery cannot skip either endpoint."""
    for opening in (True, False):
        frames = page.evaluate("""async opening=>{
          const frame=()=>new Promise(requestAnimationFrame);
          const center=node=>{
            const r=node.getBoundingClientRect();
            return [r.x+r.width/2,r.y+r.height/2];
          };
          const grip=center(dockGrip), samples=[];
          const splitRect=split.getBoundingClientRect;
          let reads=0, animation;
          split.getBoundingClientRect=function(){reads++;return splitRect.call(this)};
          islandShape.animate=function(...args){
            animation=Element.prototype.animate.apply(this,args);
            animation.pause();
            animation.currentTime=0;
            return animation;
          };
          try{
            island.dispatchEvent(new CustomEvent(opening?'pillannounce':'pillclear',{
              detail:{kind:'connection',key:'anchor-test',text:'正在恢复窗口操控',persistent:true}
            }));
            await frame();
            for(const part of [0,.15,.45,.7,.999]){
              animation.currentTime=animation.effect.getTiming().duration*part;
              bar.dispatchEvent(new Event('seamlayout'));
              await frame();await frame();
              samples.push(center(islandShape));
            }
            animation.finish();
            await frame();await frame();
            samples.push(center(islandShape));
            return {samples,grip,reads};
          }finally{
            delete islandShape.animate;
            delete split.getBoundingClientRect;
          }
        }""", opening)
        x, y = frames['grip']
        points = frames['samples']
        assert frames['reads']==0 and abs(x-422)<1 and 0<y<32, frames
        assert all(abs(cx-x)<1 and 0<cy<40 for cx,cy in points), frames
        assert abs(points[0 if opening else -2][1]-12.5)<1, frames
        if opening:
            assert page.locator('#dynamicPill .pill-label').evaluate(
                'el=>el.clientWidth>=el.scrollWidth && el.clientWidth>90')
            if screenshot:
                page.screenshot(path=screenshot)
        else:
            assert abs(points[-1][1]-12.5)<1, frames


if __name__ == '__main__':
    with browser_session(sys.argv[1]) as chrome:
        for theme in ('light', 'dark'):
            with workspace(chrome, theme) as (page, _):
                page.set_viewport_size(dict(width=844, height=390))
                page.locator('#fullscreenEnter').tap()
                page.wait_for_selector('#screen.immersive')
                page.wait_for_timeout(600)
                check_notice(page)
                page.evaluate("()=>document.querySelector('#screen').requestFullscreen()")
                page.wait_for_selector('#screen:fullscreen')
                page.wait_for_timeout(500)
                check_notice(page)
                print(theme, 'immersive and fullscreen notice passed')
