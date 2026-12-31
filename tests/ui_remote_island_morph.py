"""Seek the production WAAPI timeline in installed Chrome, using a synthetic peer."""
from pathlib import Path
import sys

from ui_mobile_wire import ART, CATALOG, CHROME, browser_session, setup


SAMPLE = """async ([action, target])=>{
  const frame=()=>new Promise(requestAnimationFrame), shape=islandShape;
  const detail={key:'morph',kind:'connection',text:'正在恢复窗口操控',persistent:true};
  const actions={
    menu:()=>dockGrip.click(),ratio:()=>fullRatio.click(),
    back:()=>ratioTools.querySelector('[data-action=back]').click(),
    escape:()=>document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'})),
    notice:()=>island.dispatchEvent(new CustomEvent('pillannounce',{detail})),
    clear:()=>island.dispatchEvent(new CustomEvent('pillclear',{detail}))
  };
  const sample=()=>{
    const r=shape.getBoundingClientRect(),css=getComputedStyle(shape),grip=getComputedStyle(dockGrip);
    const screen=getComputedStyle(document.querySelector('#screen')),safe=k=>parseFloat(screen.getPropertyValue('--safe-'+k))||0;
    const visible=node=>node.checkVisibility({checkOpacity:true,checkVisibilityCSS:true});
    if(document.querySelectorAll('#island').length!==1||document.querySelectorAll('#island > #islandShape').length!==1||
        islandShape!==shape||!visible(shape)||css.backgroundColor==='rgba(0, 0, 0, 0)'||
        visible(seamMouth)||getComputedStyle(dockGrip,'::before').content!=='none'||
        [grip,getComputedStyle(bar),getComputedStyle(islandMenu),getComputedStyle(ratioTools)].some(
          s=>s.backgroundColor!=='rgba(0, 0, 0, 0)'||s.boxShadow!=='none')||
        Math.abs(r.top-safe('top')-10)>.1||Math.abs(r.left+r.width/2-(innerWidth+safe('start')-safe('end'))/2)>.1||
        r.left<safe('start')||r.right>innerWidth-safe('end'))throw Error('unexpected surface '+JSON.stringify(r));
    return [r.width,r.height,parseFloat(css.borderTopLeftRadius)];
  };
  const before=sample();
  actions[action]();
  await frame();await frame();
  const anim=shape.getAnimations().find(a=>a.effect.getKeyframes()[0].width);
  if(!anim||island.dataset.state!==target)throw Error(action+' -> '+island.dataset.state);
  anim.pause();
  const samples=[];
  for(const t of [0,.35,.7,1]){
    anim.currentTime=anim.effect.getTiming().duration*t;
    bar.dispatchEvent(new Event('seamlayout'));await frame();
    samples.push(sample());
  }
  anim.finish();await frame();await frame();
  const end=sample();
  for(let i=0;i<3;i++){
    const values=samples.map(s=>s[i]),sign=Math.sign(end[i]-before[i]);
    if(Math.abs(values[0]-before[i])>.1||Math.abs(values[3]-end[i])>.1||
        values.slice(1).some((v,j)=>sign?(v-values[j])*sign<=0:Math.abs(v-values[j])>.1))
      throw Error(action+' discontinuity '+JSON.stringify([before,samples,end]));
  }
  if(target==='rest'&&(end[0]!==42||end[1]!==5)||target==='menu'&&end[1]!==54||
      target==='ratio'&&!ratioTools.querySelector('[data-action=back]')||
      target==='notice'&&dynamicPill.querySelector('.pill-label').scrollWidth>dynamicPill.querySelector('.pill-label').clientWidth)
    throw Error('bad endpoint '+target);
  return samples;
}"""


def check(browser, landscape, output):
    width, height = (844, 390) if landscape else (390, 844)
    orientation = 'landscape' if landscape else 'portrait'
    context, page, errors = setup(browser, 'dark', width, height, reduced_motion='no-preference', window_art=ART)
    try:
        page.evaluate('deliver', dict(CATALOG, ratioV1=True, ratioRevision=0, ratioPrefs={}))
        page.locator('#choices [data-target=editor]').tap()
        page.wait_for_function('()=>!!window.hello')
        page.evaluate('''async shape=>{
          let id=0;
          const picture=async()=>feed(await records({id:++id,shape}));
          await picture();setInterval(picture,500);
        }''', [1688, 780] if landscape else [900, 1400])
        page.wait_for_function("()=>commands.some(m=>m.type==='acquire')")
        page.evaluate("""()=>deliver({...commands.find(m=>m.type==='acquire'),type:'acquired',
          state:'CONTROLLING',revision:1,inputAck:'lease-v1',leaseId:'fixture',ratioResizable:true,
          geometryRev:3,visibleWidth:900,visibleHeight:1400})""")
        page.wait_for_function('()=>!keyboard.disabled&&island.dataset.owner==="split"')
        page.wait_for_timeout(850)
        assert page.evaluate('devicePixelRatio===2')
        if output and not landscape:
            for number, theme in [(9, 'dark'), (10, 'light')]:
                page.emulate_media(color_scheme=theme)
                page.wait_for_timeout(500)
                page.screenshot(path=output / f'{number:02}-nonfs-portrait-{theme}.png')
            page.emulate_media(color_scheme='dark')
        page.locator('#fullscreenEnter').tap()
        page.wait_for_selector('#screen.immersive')
        page.wait_for_timeout(500)

        def shot(number, name):
            if output:
                page.wait_for_timeout(260)
                page.screenshot(path=output / f'{number + 4*landscape:02}-fs-{orientation}-{name}.png')

        shot(1, 'idle')
        for action, target, number in [('menu', 'menu', 2), ('ratio', 'ratio', 3), ('back', 'menu', 0),
                                       ('ratio', 'ratio', 0), ('escape', 'rest', 0),
                                       ('notice', 'notice', 4), ('clear', 'rest', 0)]:
            print(orientation, action, page.evaluate(SAMPLE, [action, target]), flush=True)
            if number:
                shot(number, target)
        # Reverse while the prior outline is still in flight. At zero time
        # the replacement must have exactly the interrupted geometry.
        page.evaluate("""async()=>{
          const frame=()=>new Promise(requestAnimationFrame);
          const rect=()=>{
            const r=islandShape.getBoundingClientRect();
            return [r.x,r.y,r.width,r.height,parseFloat(getComputedStyle(islandShape).borderTopLeftRadius)];
          };
          dockGrip.click();
          await frame();await frame();
          for(const action of ['escape','menu','ratio','back','escape']){
            const active=islandShape.getAnimations()[0];
            active.pause();active.currentTime=.35*active.effect.getTiming().duration;
            const before=rect();
            if(action==='escape')document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}));
            if(action==='menu')dockGrip.click();
            if(action==='ratio')fullRatio.click();
            if(action==='back')ratioTools.querySelector('[data-action=back]').click();
            await frame();await frame();
            const next=islandShape.getAnimations()[0];
            if(!next||next===active)throw Error('missing reversal '+action);
            next.pause();next.currentTime=0;
            const after=rect();
            if(before.some((x,i)=>Math.abs(after[i]-x)>.1))throw Error('jump '+action+' '+before+' '+after);
            if(action==='ratio')await new Promise(resolve=>setTimeout(resolve,240));
          }
          islandShape.getAnimations()[0].finish();await frame();await frame();
        }""")
        page.locator('#dockGrip').tap()
        page.locator('#fullRatio').tap()
        page.locator('#ratioTools [data-action=back]').tap()
        page.wait_for_selector('#island[data-state=menu]:not([data-morphing])')
        page.locator('#fullRatio').tap()
        page.wait_for_selector('#island[data-state=ratio]:not([data-morphing])')
        page.touchscreen.tap(width//2, height//2)
        page.wait_for_selector('#island[data-state=rest]:not([data-morphing])')
        page.evaluate("()=>document.querySelector('#screen').requestFullscreen()")
        page.wait_for_selector('#screen:fullscreen')
        page.evaluate("""()=>{
          const s=document.querySelector('#screen').style;
          s.setProperty('--safe-start','34px');s.setProperty('--safe-end','8px');s.setProperty('--safe-top','12px');
        }""")
        page.wait_for_timeout(450)
        for action, target in [('menu', 'menu'), ('notice', 'notice'), ('clear', 'rest'),
                               ('menu', 'menu'), ('ratio', 'ratio'), ('notice', 'notice'), ('clear', 'rest')]:
            page.evaluate(SAMPLE, [action, target])
        assert not errors, errors
    finally:
        context.close()


if __name__ == '__main__':
    destination = Path(sys.argv[1]) if len(sys.argv) > 1 else None
    if destination:
        destination.mkdir(parents=True, exist_ok=True)
    with browser_session(CHROME) as chrome:
        for wide in (False, True):
            check(chrome, wide, destination)
