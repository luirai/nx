"""DPR 2 phone fixtures, real sky dispatch and uncomposited pixel checks."""
from io import BytesIO

from ui_remote_v011 import CHROME, OUTPUT, browser_session, setup, stage, compose, close_sheets
from ui_remote_mobile_startup import BUILD

MODES = ['biolum', 'fluff', 'clouds', 'ripples']


def measure(browser):
    context, page, errors = setup(browser, 'dark')
    timings = {}
    try:
        for width, height in [(390, 844), (844, 390)]:
            page.set_viewport_size(dict(width=width, height=height))
            for mode in MODES:
                result = page.evaluate("""async ([build,mode])=>{
                  const {createSkyEngine}=await import('/assets/'+build+'/surface.js?v='+build);
                  const canvas=document.createElement('canvas'), sky=createSkyEngine(canvas,{dpr:2});
                  const width=innerWidth,height=innerHeight,wide=width>height;
                  const world=(size,split)=>({width,height,wide,
                    upper:wide?{active:true,x:20,y:40,w:size,h:310,r:10}:
                               {active:true,x:40,y:20,w:310,h:size,r:5},
                    lower:wide?{active:true,x:split,y:0,w:width-split,h:height,radii:[68,0,0,68]}:
                               {active:true,x:0,y:split,w:width,h:height-split,radii:[68,68,0,0]}});
                  const normal=world(400,460), overlap=world(560,370), reveal=world(190,695);
                  const pixels=()=>canvas.getContext('2d').getImageData(0,0,canvas.width,canvas.height).data;
                  const inside=(b,x,y)=>{
                    x-=b.x;y-=b.y;
                    if(x<0||x>=b.w||y<0||y>=b.h)return false;
                    const r=b.r??b.radii[(y<b.h/2)?(x<b.w/2?0:1):(x<b.w/2?3:2)];
                    return Math.max(0,r-x,x-b.w+r)**2+Math.max(0,r-y,y-b.h+r)**2<=r*r;
                  };
                  sky.setWorld(normal,mode);
                  const times=[];
                  for(let i=-15;i<120;i++){
                    await new Promise(requestAnimationFrame);
                    const start=performance.now();
                    sky.render(5+i/60);
                    if(i>=0)times.push(performance.now()-start);
                  }
                  let leaks=0,diff=0,upper=0,lower=0;
                  for(const g of [normal,overlap,reveal]){
                    sky.setWorld(g,mode);
                    sky.render(2,0,true);
                    const a=pixels();
                    sky.render(25,0,true);
                    const b=pixels();
                    for(let i=0;i<a.length;i++)if(a[i]!==b[i])diff++;
                    sky.render(5.75);
                    const p=pixels();
                    for(let i=0;i<p.length;i+=4){
                      if(!p[i+3])continue;
                      const x=((i/4)%canvas.width+.5)/2,y=(Math.floor(i/4/canvas.width)+.5)/2;
                      if(inside(g.upper,x,y)||inside(g.lower,x,y))leaks++;
                      if(g===reveal){
                        // Stay clear of both new rims when sampling the previously hidden field.
                        const axis=wide?x:y;
                        if(axis>290&&inside(normal.upper,x,y))upper++;
                        if(axis<615&&inside(normal.lower,x,y))lower++;
                      }
                    }
                  }
                  sky.destroy();
                  return {leaks,diff,upper,lower,p95:+times.sort((a,b)=>a-b)[113].toFixed(3)};
                }""", [BUILD, mode])
                print(width, mode, result, flush=True)
                assert result['leaks'] == result['diff'] == 0, result
                assert min(result['upper'], result['lower']) > 0, result
                timings[width, mode] = result['p95']
        assert max(timings.values()) < 2.5, timings
        assert not errors, errors
    finally:
        context.close()


def captures(browser):
    panels, remote, reveal = [], [], []
    for theme in ['light', 'dark']:
        context, page, errors = setup(browser, theme, reduced_motion='no-preference')
        try:
            page.wait_for_timeout(500)
            page.locator('#homeSettings').tap()
            page.locator('#overlaySheet [data-open=appearanceSheet]').tap()
            page.locator('#ambience [data-value=ripples]').tap()
            page.wait_for_function("""()=>document.querySelector('#ambience').getAnimations({subtree:true})
                .every(a=>a.effect.getComputedTiming().iterations===Infinity || a.playState!=='running')""")
            page.wait_for_timeout(450)
            assert page.locator('#ambience').evaluate("""el=>{
              const cells=[...el.children],boxes=cells.map(e=>e.getBoundingClientRect());
              const body=el.closest('.sh-body');
              return cells.map(e=>e.textContent).join(' ')==='纯净 星穹 微雪 微雨 流萤 极光 轻瓣 星云 萤海 轻絮 云海 微涟' &&
                body.scrollHeight<=body.clientHeight+1 && body.scrollWidth<=body.clientWidth+1 &&
                cells.every((e,i)=>!e.querySelector('svg,img,canvas')&&e.scrollWidth<=e.clientWidth&&
                  boxes[i].x===boxes[i%4].x&&boxes[i].y===boxes[i-i%4].y&&
                  (i<4||boxes[i].top>=boxes[i-4].bottom));
            }""")
            panels.append(BytesIO(page.screenshot()))
            close_sheets(page)
            page.wait_for_function("""()=>seamScenery.hidden &&
                getComputedStyle(document.querySelector('#screen')).backgroundColor==='rgb(0, 0, 0)' """)
            if theme == 'dark':
                stage(page)
                # Keep the simulated video alive during all eight captures on slow hosts.
                page.evaluate("""()=>{
                  let id=1;
                  async function next(){
                    await feed(await records({id:++id}));
                    setTimeout(next,500);
                  }
                  setTimeout(next,500);
                }""")
                page.wait_for_timeout(650)
                for mode in MODES:
                    page.evaluate("m=>document.querySelector('#ambience [data-value='+m+']').click()", mode)
                    page.wait_for_timeout(600)
                    assert page.evaluate('!seamScenery.hidden && seamScenery.width===780')
                    remote.append(BytesIO(page.screenshot()))
                    grip = page.locator('#split').bounding_box()
                    x, y = grip['x'] + grip['width']/2, grip['y'] + grip['height']/2
                    page.mouse.move(x, y)
                    page.mouse.down()
                    page.mouse.move(x, y+330, steps=6)
                    page.wait_for_timeout(300)
                    assert page.locator('#split').bounding_box()['y'] > grip['y']+20
                    reveal.append(BytesIO(page.screenshot()))
                    page.mouse.up()
                    page.wait_for_timeout(550)
                page.emulate_media(reduced_motion='reduce')
                page.wait_for_function('()=>seamScenery.hidden && !seamScenery.width')
            assert not errors, errors
        finally:
            context.close()
    OUTPUT.mkdir(exist_ok=True, parents=True)
    compose(panels, OUTPUT / '01-appearance-3x4-light-dark.png')
    rows = []
    for group in (remote, reveal):
        row = BytesIO()
        row.name = 'row.png'
        compose(group, row)
        rows.append(row)
    compose(rows, OUTPUT / '02-4new-remote-and-reveal.png', vertical=True)


if __name__ == '__main__':
    with browser_session(CHROME) as browser:
        measure(browser)
        captures(browser)
