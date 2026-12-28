"""Run against the real browser UI and an isolated, authenticated peer fixture."""
import base64
import sys
from ui_remote_item211 import BUILD, CATALOG, setup, stage
from ui_remote_proof import browser_session, session
from playwright.sync_api import expect


def takeover(page):
    page.evaluate("draw(1)")
    page.evaluate("statusAt(2,1)")
    page.wait_for_function("()=>claims().length===1")
    page.evaluate("grant(claims()[0])")
    page.evaluate("statusAt(3,undefined,{state:'VIEWING',inputPaused:'local_input'})")
    page.evaluate("statusAt(4,1)")
    page.wait_for_timeout(5100)
    assert page.evaluate("claims().length") == 1
    expect(page.locator('#dynamicPill')).to_contain_text('电脑正在操作', timeout=1000)
    assert page.locator('#keyboard').is_disabled()
    page.locator('#trackpad').tap()
    page.wait_for_function("()=>claims().length===2", timeout=2000)
    assert page.evaluate("claims()[1].activate")
    page.evaluate("grant(claims()[1])")
    page.evaluate("draw(2)")
    page.wait_for_function("()=>!keyboard.disabled")
    assert not page.evaluate("commands.some(m=>m.type==='tap')")


def anchor(page):
    assert page.locator('#split > #seamMouth').count() == 1


def artwork(browser):
    ctx, page, errors = setup(browser, "dark")
    try:
        data = page.evaluate("""async build=>{
          const {iconEdge}=await import('/assets/'+build+'/surface.js?v='+build);
          const canvas=document.createElement('canvas');canvas.width=canvas.height=256;
          const c=canvas.getContext('2d');
          for(let x=0;x<256;x++)for(let y=0;y<256;y++){
            c.fillStyle='rgb('+x+','+y+','+(x*y%255)+')';c.fillRect(x,y,1,1);
          }
          const png=canvas.toDataURL().split(',')[1];
          if(iconEdge(png)!==256||iconEdge('x'+png)!==0)throw Error('IHDR');
          return png;
        }""", BUILD)
        image = base64.b64decode(data)
        listing = dict(CATALOG, windows=[dict(CATALOG['windows'][0], artId="a", artRevision="r"), *CATALOG['windows'][1:]])
        page.evaluate('deliver', listing)
        for i in range(0, len(image), 12288):
            req = page.wait_for_function("i=>commands.find(m=>m.type==='art'&&m.offset===i)", arg=i).json_value()
            assert req['revision'] == 'r' and req['artId'] == 'a'
            page.evaluate('deliver', dict(req,total=len(image),data=base64.b64encode(image[i:i+12288]).decode()))
        expect(page.locator('.app-slide canvas[width="256"]')).to_have_count(1)
        page.evaluate('deliver', listing)
        page.wait_for_timeout(150)
        assert page.evaluate("commands.filter(m=>m.type==='art'&&!m.offset).length") == 1
        assert not errors, errors
    finally:
        ctx.close()


def rebound(browser):
    ctx, page, errors = setup(browser, 'light', reduced_motion='no-preference')
    try:
        stage(page)
        page.wait_for_timeout(580)
        anchor(page)
        box = page.locator('#split').bounding_box()
        y = box['y']+box['height']/2
        page.mouse.move(195,y)
        page.mouse.down()
        page.evaluate("""()=>{
          window.samples=[];
          function sample(){
            const mid=el=>{const r=el.getBoundingClientRect();return r.top+r.height/2};
            const eye=seamEyes.getBoundingClientRect();
            samples.push([mid(split),mid(seamMouth),eye.top,eye.bottom,
              stage.getBoundingClientRect().bottom,bar.getBoundingClientRect().top]);
            if(samples.length<90)requestAnimationFrame(sample);
          }
          sample();
        }""")
        assert page.evaluate('devicePixelRatio') == 2
        page.mouse.move(195,y+175,steps=10)
        page.wait_for_timeout(85)
        release=page.evaluate('samples.length')
        page.mouse.up()
        page.wait_for_timeout(600)
        samples = page.evaluate('samples')
        centers = [(a+b)/2 for _,_,a,b,_,_ in samples]
        error = max(abs(c-(s[4]+s[5])/2) for c,s in zip(centers,samples))
        jump = max(abs(a-b) for a,b in zip(centers,centers[1:]))
        print('Eye frames, max midpoint error, step',len(samples),error,jump)
        assert all(a>=top-1 and b<=bottom+1 for _,_,a,b,top,bottom in samples)
        assert error<1 and jump<10
        samples=[s[:2] for s in samples[release-1:]]
        assert all(abs(g-m)<.01 and round(g*2)==round(m*2) for g,m in samples)
        print('Rebound', len(samples), 'frames, max anchor delta', max(abs(g-m) for g,m in samples))
        assert abs(samples[-1][0]-y)<=1 and samples[0][0]-y>25
        assert max(a[0]-b[0] for a,b in zip(samples,samples[1:]))<20, samples
        assert not errors, errors
    finally:
        ctx.close()


def touch_carousel(browser):
    ctx,page,errors=setup(browser,'dark',reduced_motion='no-preference')
    try:
        cdp=ctx.new_cdp_session(page)
        for home in (True,False):
            if not home:
                page.locator('#pick').tap()
            wheel=page.locator(('#windowHome' if home else '#filmstripTray')+' .app-wheel')
            expect(wheel).to_be_visible()
            wheel.evaluate("el=>Promise.all(el.closest('#windowHome,#filmstripTray').getAnimations().map(a=>a.finished))")
            slide=wheel.locator('.app-slide[aria-pressed=true]')
            box=slide.bounding_box()
            x,y=box['x']+box['width']/2,box['y']+box['height']/2
            for direction,target in [(-1,'browser'),(1,'editor')]:
                for i in range(9):
                    point=dict(x=x+direction*box['width']*i/8,y=y+i*.5)
                    cdp.send('Input.dispatchTouchEvent',dict(type='touchMove' if i else 'touchStart',touchPoints=[point]))
                page.wait_for_timeout(90)
                assert abs(slide.bounding_box()['x']-box['x']-direction*box['width'])<3
                cdp.send('Input.dispatchTouchEvent',dict(type='touchEnd',touchPoints=[]))
                expect(page.locator(f'#choices [data-target="{target}"]')).to_be_visible(timeout=1000)
                expect(wheel).to_be_visible()
                assert not page.evaluate("commands.some(m=>m.type==='selectTarget')")
                if home:
                    assert not page.evaluate('!!window.hello')
            if home:
                slide.tap()
                page.wait_for_function('()=>!!window.hello')
                page.evaluate('async()=>feed(await records({id:1}))')
                from ui_remote_mobile_phase4 import grant
                claim=page.wait_for_function("()=>commands.find(m=>m.type==='acquire')",timeout=1500).json_value()
                assert claim['windowId']=='editor' and not claim['automatic']
                grant(page,claim)
        cdp.detach()
        assert not errors,errors
    finally:
        ctx.close()


def carousel(browser):
    ctx,page,errors=setup(browser,'dark',reduced_motion='no-preference')
    try:
        def listing(count):
            return dict(CATALOG,windows=[dict(CATALOG['windows'][0],app=f'工具{i}',id=f'window{i}')
                                         for i in range(count)])
        page.evaluate('deliver',listing(12))
        slides=page.locator('.app-slide')
        expect(slides).to_have_count(12)
        page.wait_for_timeout(420)
        box=page.locator('.app-wheel').bounding_box()
        x,y=box['x']+box['width']/2,box['y']+box['height']/2
        page.mouse.move(x,y)
        page.mouse.down()
        page.mouse.move(x-65,y,steps=5)
        page.evaluate("window.originalSlide=document.querySelector('.app-slide')")
        for count in (10,9,11):
            page.evaluate('deliver',listing(count))
        assert page.evaluate("originalSlide.isConnected")
        expect(slides).to_have_count(12)
        assert slides.evaluate_all("a=>a.filter(e=>getComputedStyle(e).visibility==='visible').length")==5
        page.mouse.move(x-42,y,steps=4)
        page.mouse.up()
        expect(slides).to_have_count(11)
        expect(page.locator('.app-slide[aria-pressed=true]')).to_have_count(1)
        assert not errors,errors
    finally:
        ctx.close()


if __name__ == '__main__':
    with browser_session(sys.argv[1]) as browser:
        artwork(browser)
        rebound(browser)
        carousel(browser)
        touch_carousel(browser)
        ctx, page, errors = session(browser)
        try:
            takeover(page)
            anchor(page)
            assert not errors, errors
        finally:
            ctx.close()
