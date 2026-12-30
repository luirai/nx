"""DPR 2 checks for the real desktop templates and phone canvas on synthetic data."""
from io import BytesIO

from ui_remote_v011 import CHROME, OUTPUT, browser_session, setup, stage, compose, shot
from build import panel
from ui_remote_mobile_startup import BUILD
from ui_remote_item218 import sky_regressions

R2 = ('M2.65 8.15 A6.4 6.4 0 0 1 14.57 5.85 L15.1 6.8 M15.1 4.6 V6.8 H12.9 '
      'M15.35 9.85 A6.4 6.4 0 0 1 3.43 12.15 L2.9 11.2 M2.9 13.4 V11.2 H5.1')


def desktop(browser):
    pages = []
    glyph = None
    for theme, route in [('light', ''), ('dark', ''), ('light', 'usage&email=work-01@example.com'),
                         ('light', 'quota-overview'), ('dark', 'detail'), ('light', 'update'), ('light', 'remote')]:
        page = browser.new_page(viewport={'width': 312, 'height': 458}, device_scale_factor=2,
                                color_scheme=theme, reduced_motion='reduce')
        try:
            page.set_default_timeout(4000)
            errors = []
            page.on('pageerror', lambda error: errors.append(str(error)))
            query = f'?appearance={theme}&material=solid&open={route}'
            page.set_content(panel(demo=True).replace('location.search', repr(query)))
            page.wait_for_function('window.NX_CASE_READY')
            page.wait_for_timeout(450)
            assert not errors, errors
            selector = '#sheet' if route else '#home'
            if route in ('remote', 'update', 'detail') or route.startswith('usage'):
                refresh = page.locator(selector+' svg:has(path[d="'+R2+'"])').first
                refresh.wait_for(state='visible')
                assert refresh.evaluate("e=>getComputedStyle(e).strokeWidth==='1.55px'")
                if route in ('remote', 'update'):
                    continue
            marks = page.locator(selector+' [data-agent-mark=codex]:visible svg')
            if route != 'detail':
                assert not page.evaluate('NXPreview.inspectLayout().problems'), route
            assert marks.count() > 0
            glyph = glyph or marks.first.evaluate('e=>e.outerHTML')
            assert all(mark == glyph for mark in marks.evaluate_all('els=>els.map(e=>e.outerHTML)'))
            assert marks.evaluate_all('''els=>els.every(e=>{
                const style=getComputedStyle(e.parentElement);
                return getComputedStyle(e).fill!==style.backgroundColor && +style.opacity>0;
            })''')
            if route:
                if route != 'detail':
                    pages.append(BytesIO(page.screenshot()))
                continue
            shot(page, ('01-desktop-home-light.png' if theme == 'light' else '02-desktop-home-dark.png'))
            assert page.locator('.footer svg path[d="'+R2+'"]').count()
            assert page.locator('.relay-label').evaluate("e=>getComputedStyle(e).display==='flex'")
            assert page.locator('#home .current-card .avatar').bounding_box()['width'] == 34
            assert page.locator('#home .row .avatar').first.bounding_box()['width'] == 28
            assert page.locator('#home .roster-quota strong').evaluate_all(
                "els=>els.every(e=>getComputedStyle(e).textAlign==='right'&&getComputedStyle(e).fontVariantNumeric==='tabular-nums')")
        finally:
            page.close()
    compose(pages, OUTPUT / '03-desktop-usage-overview-icons.png')


def mobile(browser):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        page.wait_for_function('''()=>seamScenery.hidden &&
            getComputedStyle(document.querySelector('#screen')).backgroundColor==='rgb(0, 0, 0)' ''')
        assert page.locator('#bootRetry path').get_attribute('d') == R2
        assert page.locator('#refresh .sync-action').get_attribute('d') == R2
        stage(page)
        page.wait_for_timeout(600)
        page.evaluate("async()=>feed(await records({id:2,shape:[600,1500],color:'#101116'}))")
        page.wait_for_timeout(700)
        images = []
        for mode in ('snow', 'rain', 'petals', 'fireflies', 'stars', 'aurora', 'nebula'):
            page.evaluate("mode=>document.querySelector('#ambience [data-value='+mode+']').click()", mode)
            page.wait_for_timeout(350)
            assert not errors, errors
            assert page.evaluate('!seamScenery.hidden && seamScenery.width===780')
            if mode in ('snow', 'fireflies', 'aurora'):
                images.append(BytesIO(page.screenshot()))
        compose(images, OUTPUT / '04-mobile-ambient-layered.png')
        results = page.evaluate("""async build=>{
          const {createSkyEngine}=await import('/assets/'+build+'/surface.js?v='+build);
          const canvas=document.createElement('canvas'), sky=createSkyEngine(canvas,{dpr:2});
          const world={width:390,height:844,upper:{active:true,x:80,y:40,w:230,h:350,r:10},
            lower:{active:true,x:0,y:440,w:390,h:404,radii:[68,68,0,0]}};
          const ctx=canvas.getContext('2d');
          function lit(x,y,w,h){
            const data=ctx.getImageData(x*2,y*2,w*2,h*2).data;
            let n=0;
            for(let i=3;i<data.length;i+=4)if(data[i])n++;
            return n;
          }
          const results={};
          for(const mode of ['snow','rain','petals','fireflies','stars','aurora','nebula']){
            sky.setWorld(world,mode);
            for(let i=0;i<60;i++)sky.render(i/60,1/60);
            const leaks=lit(90,50,210,330)+lit(5,520,380,300);
            sky.setWorld({...world,lower:{...world.lower,y:790,h:54},upper:{...world.upper,h:80}});
            sky.render(1,0);
            const upper=lit(90,140,210,240),lower=lit(5,520,380,260);
            results[mode]={leaks,upper,lower,p95:sky.getStats().p95};
          }
          return results;
        }""", BUILD)
        for mode, sample in results.items():
            print(mode, sample)
            assert sample['leaks'] == 0 and min(sample['upper'], sample['lower']) > 0, (mode, sample)
        page.emulate_media(reduced_motion='reduce')
        page.wait_for_function('()=>!seamScenery.hidden && seamScenery.width>0')
        assert not errors, errors
    finally:
        context.close()


if __name__ == '__main__':
    with browser_session(CHROME) as browser:
        desktop(browser)
        mobile(browser)
        sky_regressions(browser)
