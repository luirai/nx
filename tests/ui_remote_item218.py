"""Real mobile UI, controlled peer and installed headless Chrome."""
from pathlib import Path
import math
import sys
from playwright.sync_api import expect
from ui_remote_mobile_phase4 import grant
from ui_remote_item211 import BUILD, browser_session, check_settings, setup, montage, shoot, fixture_icon


def stage(page):
    # Keep the isolated peer streaming through the entrance animation.
    page.locator('#screen.landing #choices [data-target=editor]').tap()
    page.wait_for_function('()=>!!window.hello')
    page.evaluate("""async()=>{
      for(let id=1;id<=4&&!commands.some(m=>m.type==='acquire');id++){
        await feed(await records({id}));
        await new Promise(resolve=>setTimeout(resolve,150));
      }
    }""")
    claim=page.wait_for_function("()=>commands.find(m=>m.type==='acquire')").json_value()
    assert claim['windowId']=='editor' and claim['automatic'] is False
    grant(page,claim)


# Compare the bright cores submitted to the real canvas with the complete
# unmasked field. Faint stars are batched in Path2D and the sheet can hide
# or reveal stars between frames, so total arc counts need not stay fixed.
PROBE = """async () => {
  const canvas=document.querySelector('#seamScenery'),ctx=canvas.getContext('2d');
  const stats=window.skyStats={stars:[],pending:new Set(),hits:0,upper:0,shoulders:0,frames:0,leaks:0,drift:0};
  const {createSkyEngine}=await import('/assets/BUILD/surface.js?v=BUILD');
  const reference=document.createElement('canvas'),pen=reference.getContext('2d');
  const sky=createSkyEngine(reference),positions=new Set(),arc=pen.arc;
  pen.arc=function(x,y,r,...args){
    if(r>=.475&&r<=.81)positions.add(x+','+y);
    return arc.call(this,x,y,r,...args);
  };
  sky.setWorld({width:innerWidth,height:innerHeight});
  sky.render(0,0);
  sky.destroy();
  stats.total=positions.size;
  const request=window.requestAnimationFrame,cancel=window.cancelAnimationFrame;
  window.requestAnimationFrame=fn=>{
    if(fn.name!=='paintSeam')return request(fn);
    const id=request(t=>{stats.pending.delete(id);fn(t)});
    stats.pending.add(id);
    return id;
  };
  window.cancelAnimationFrame=id=>{stats.pending.delete(id);cancel(id)};
  const observe=(name,sample)=>{
    const orig=ctx[name];
    ctx[name]=function(...args){sample(...args);return orig.apply(this,args)};
  };
  let top,r,w,meteor,mode,video;
  observe('clearRect',()=>{
    const bar=document.querySelector('#bar');
    top=bar.getBoundingClientRect().top;
    meteor=false;
    mode=document.querySelector('#ambience [aria-checked=true]').dataset.value;
    w=bar.offsetWidth;
    r=parseFloat(getComputedStyle(bar,'::before').borderTopLeftRadius);
    video=plane.getBoundingClientRect();
    stats.frames++;
    stats.stars=[];
  });
  observe('quadraticCurveTo',()=>meteor=true);
  observe('arc',(x,y,radius)=>{
    if(!meteor&&mode==='stars'&&radius>=.475&&radius<=.81){
      stats.stars.push([x,y]);
      if(!positions.has(x+','+y))stats.drift++;
    }
    // Only the settled snow core / sliding water bead is a contact.
    // Background particles intentionally travel behind the windows.
    if(!((mode==='rain'&&ctx.fillStyle==='#eaf5ff')||
         (mode==='snow'&&ctx.fillStyle==='#f6fcff')))return;
    const distance=(left,top,right,bottom,radius)=>{
      const dx=Math.max(left+radius-x,0,x-right+radius);
      const dy=Math.max(top+radius-y,0,y-bottom+radius);
      return Math.hypot(dx,dy)-radius;
    };
    const upper=distance(video.left,video.top,video.right,video.bottom,5);
    const roof=distance(0,top,w,top+10000,r);
    // The core can bounce or slide off a corner. Count attached beads only.
    if(Math.abs(upper)<=4)stats.upper++;
    if(Math.abs(roof)<=4){
      stats.hits++;
      if(x<r||x>w-r)stats.shoulders++;
    }
  });
  // Read final alpha after compositing rather than counting masked draws.
  observe('restore',()=>{
    if(!['rain','snow'].includes(mode)||stats.frames%8)return;
    const d=devicePixelRatio, x=Math.floor(w*d/2),y=Math.ceil((top+3)*d);
    if(y<0||y>=canvas.height)return;
    const rgba=ctx.getImageData(x,y,1,canvas.height-y).data;
    for(let i=3;i<rgba.length;i+=4)if(rgba[i]){
      stats.leaks++;
      stats.firstLeak??={mode,x,y:y+(i>>2)};
      break;
    }
  });
}""".replace('BUILD',BUILD)


def visible_stars(page):
    page.wait_for_function('()=>skyStats.stars.length>0')
    sample=page.evaluate('()=>({stars:skyStats.stars,total:skyStats.total,drift:skyStats.drift})')
    stars=set(map(tuple,sample['stars']))
    assert sample['total']>=100 and not sample['drift'],sample
    assert len(stars)==len(sample['stars'])
    return stars


def collisions(page):
    counts = page.evaluate("""async build=>{
      const {seamArc}=await import('/assets/'+build+'/surface.js?v='+build);
      let seed=519,maxError=0,hits=0,shoulders=0;
      const rand=()=>((seed=(Math.imul(1664525,seed)+1013904223)>>>0)/4294967296);
      for(const [width,r] of [[390,74.1],[320,60.8],[844,80],[124,62]]){
        const arc=seamArc(width,r);
        const y=x=>r-Math.sqrt(Math.max(0,r*r-Math.max(0,r-Math.min(x,width-x))**2));
        for(let i=0;i<5000;i++){
          const a=rand()*width,b=rand()*width,h=y(a)-.001-rand()*120;
          const dy=rand()*230-30;
          if(h+dy<y(b))continue;
          const x=arc.contact(a,h,b-a,dy);
          if(x===null)throw Error('missed impact '+[width,a,h,b,dy]);
          let lo=0,hi=1;
          for(let j=0;j<50;j++){
            const t=(lo+hi)/2;
            if(h+dy*t>=y(a+t*(b-a)))hi=t;else lo=t;
          }
          const point=arc.point(arc.distance(x));
          maxError=Math.max(maxError,Math.abs(x-a-hi*(b-a)),Math.abs(point.x-x),Math.abs(point.y-y(x)));
          hits++;
          if(x<r||x>width-r)shoulders++;
        }
        // A fast side sweep can enter a shoulder then exit before t=1.
        if(arc.contact(0,r*.5,width,0)===null)throw Error('transient crossing');
      }
      return {hits,shoulders,maxError};
    }""", BUILD)
    assert counts['hits'] > 8000 and counts['shoulders'] > 1000 and counts['maxError'] < 1e-8, counts
    print('20,000 segments, independent bisection', counts)


def home_settings(browser, folder):
    for theme in ('light','dark'):
        context,page,errors=setup(browser,theme,reduced_motion='no-preference',appearance=theme)
        try:
            panel=page.locator('#windowHome')
            bounds=panel.bounding_box()
            grip=panel.locator('#homeGrip').bounding_box()
            assert abs(grip['y']+grip['height']/2-bounds['y']-17)<.1
            page.locator('#homeSettings').tap()
            for name in ('overlaySheet','appearanceSheet'):
                sheet=panel.locator('#'+name)
                expect(sheet).to_be_visible()
                sheet.evaluate('el=>Promise.all(el.getAnimations().map(a=>a.finished))')
                assert sheet.bounding_box()==bounds
                assert panel.locator('#homeGrip').bounding_box()==grip
                title=sheet.locator('.sh-head h2').bounding_box()
                assert title['y']-(grip['y']+grip['height'])>=12, (title,grip)
                expect(sheet).to_have_css('border-top-left-radius','0px')
                expect(panel.locator('.window-find')).to_be_hidden()
                expect(page.locator('#seamEyes')).to_be_visible()
                assert sheet.locator('.sh-handle').evaluate("el=>getComputedStyle(el,'::before').content==='none'")
                if name=='overlaySheet':
                    if folder:
                        shoot(page).save(folder/f'25-home-settings-single-sheet-{theme}.png')
                    sheet.locator('[data-open=appearanceSheet]').tap()
            assert not errors,errors
        finally:
            context.close()


def check_entry(browser, mode):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        if mode != 'stars':
            page.locator('#homeSettings').tap()
            page.locator('[data-open=appearanceSheet]').tap()
            page.locator(f'#ambience [data-value={mode}]').tap()
            page.locator('#appearanceSheet [data-back]').tap()
            page.locator('#overlaySheet [data-back]').tap()
            expect(page.locator('#overlaySheet')).to_be_hidden()
        page.evaluate(r"""weather=>{
          const ctx=document.querySelector('#seamScenery').getContext('2d');
          const bar=document.querySelector('#bar'),stroke=ctx.stroke,clip=ctx.clip,arc=ctx.arc;
          window.rimStrokes=0;
          window.entryRim=[];
          ctx.stroke=function(path){
            if(path instanceof Path2D)rimStrokes++;
            return stroke.apply(this,arguments);
          };
          ctx.clip=function(path,rule){
            const style=getComputedStyle(bar,'::before'),box=bar.getBoundingClientRect();
            const inset=Number(style.clipPath.match(/^inset\(([\d.]+)px/)?.[1]||0);
            const visible=box.top+inset,d=devicePixelRatio;
            // The upper clip leaves the bottom center unobstructed.
            if(this.isPointInPath(path,innerWidth*d/2,(innerHeight-1)*d,rule))
              return clip.apply(this,arguments);
            let lo=visible-2,hi=visible+2;
            for(let i=0;i<14;i++){
              const mid=(lo+hi)/2;
              if(this.isPointInPath(path,innerWidth*d/2,mid*d,rule))lo=mid;else hi=mid;
            }
            entryRim.push({inset,visible,drawn:lo,error:Math.abs(lo-visible),hits:0});
            return clip.apply(this,arguments);
          };
          ctx.arc=function(x,y){
            if(weather&&(this.fillStyle==='#f6fcff'||this.fillStyle==='#eaf5ff')){
              const sample=entryRim.at(-1);
              if(sample)sample.hits++;
            }
            return arc.apply(this,arguments);
          };
        }""", mode != 'stars')
        stage(page)
        page.wait_for_function("""()=>entryRim.length&&
          getComputedStyle(document.querySelector('#bar'),'::before').clipPath==='none'""")
        page.evaluate('()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(()=>resolve())))')
        assert page.evaluate('rimStrokes') == 0
        samples = page.evaluate('entryRim')
        moving = [s for s in samples if s['inset'] > 0]
        assert moving and moving[0]['inset'] > 25, samples[:2]
        worst = max(samples, key=lambda s: s['error'])
        hits = sum(s['hits'] for s in moving)
        print(mode, 'entry paints', len(samples), 'initial inset', moving[0]['inset'],
              'impact draws', hits, 'max error', worst['error'])
        assert mode == 'stars' or hits > 0, mode
        assert worst['error'] < .01, worst
        assert samples[-1]['inset'] == 0, samples[-1]
        assert len(moving) >= 3 and not errors, (len(moving), errors)
    finally:
        context.close()


def viewport_layout(browser, folder):
    context,page,errors=setup(browser,'dark')
    try:
        stage(page)
        mouth=page.locator('#seamMouth').bounding_box()
        assert abs(mouth['y']+mouth['height']/2-page.locator('#bar').bounding_box()['y']-17)<.1
        for width,height in ((844,390),(1180,820),(1280,760),(1280,800),(820,1180),(800,800),(920,800),(919,800)):
            page.set_viewport_size(dict(width=width,height=height))
            wide=width*20>=height*23
            expect(page.locator('#split')).to_have_attribute('aria-orientation','vertical' if wide else 'horizontal')
            page.wait_for_timeout(370)
            def bounds():
                return page.evaluate("""()=>{
                  const rect=id=>document.getElementById(id).getBoundingClientRect();
                  const s=rect('stage'),p=rect('trackpad'),b=rect('inputBar');
                  return [s.right<=p.left+1,s.bottom<=p.top+1,b.right<=innerWidth+1,
                    b.bottom<=innerHeight+1,p.width>0,p.height>0,b.width>0,
                    document.documentElement.scrollWidth<=innerWidth];
                }""")
            checks=bounds()
            assert all([checks[0 if wide else 1],*checks[2:]]),(width,height,checks)
            if wide:
                box=page.locator('#split').bounding_box()
                bar=page.locator('#bar').bounding_box()
                eyes=page.locator('#seamEyes').bounding_box()
                assert abs(eyes['y']+eyes['height']/2-box['y']-box['height']/2)<1
                assert 14<=bar['x']-eyes['x']-eyes['width']/2<=18
                if width>=900:
                    assert abs(width-bar['x']-min(400,max(320,width*.32)))<1,(width,bar)
                if (width,height)==(1280,760) and folder:
                    page.locator('#split').blur()
                    page.screenshot(path=folder/'26-tablet-landscape-split-dark.png')
                x,y=box['x']+box['width']/2,box['y']+box['height']/2
                before=page.locator('#stage').bounding_box()['width']
                page.mouse.move(x,y)
                page.mouse.down()
                page.mouse.move(x-60,y,steps=6)
                page.mouse.up()
                page.wait_for_timeout(350)
                assert page.locator('#stage').bounding_box()['width']<before-10
                assert all(bounds()[2:])
                page.locator('#split').press('End')
                page.wait_for_timeout(350)
        assert not errors,errors
    finally:
        context.close()


def check_landscape_rim(browser):
    context, page, errors = setup(browser, 'dark', width=844, height=390, reduced_motion='no-preference')
    try:
        stage(page)
        page.wait_for_timeout(650)
        positions = []
        for y in (60, 310):
            page.mouse.move(100, y)
            page.wait_for_timeout(118)
            positions.append(page.evaluate("""()=>{
              const gaze=document.querySelector('.seam-eyes-gaze');
              const eyes=new DOMMatrixReadOnly(getComputedStyle(gaze).transform);
              const ctx=document.querySelector('#seamScenery').getContext('2d');
              const bar=document.querySelector('#bar').getBoundingClientRect();
              // Sample the visible edge at physical resolution, along its straight section.
              const d=devicePixelRatio,x=Math.floor(bar.left*d)-2,h=Math.floor(innerHeight*d);
              const rgba=ctx.getImageData(x,0,1,h).data;
              const blue=Array.from({length:h},(_,i)=>rgba[i*4+2]*rgba[i*4+3]);
              const lit=blue.filter(v=>v>0).length/h;
              return {x:eyes.m41,y:eyes.m42,lit};
            }"""))
        up, down = positions
        print('Landscape gaze and lit fraction', positions)
        assert up['y'] < -1 and down['y'] > 1 and abs(up['x']-down['x']) < .1, positions
        assert max(up['lit'],down['lit'])<.1, positions
        assert not errors, errors
    finally:
        context.close()


def check(browser):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        collisions(page)
        stage(page)
        page.wait_for_timeout(650)
        page.evaluate(PROBE)
        canvas = page.locator('#seamScenery')
        grip = page.locator('#split')
        # The default is already full width. Let the intermediate size
        # actually paint before restoring it so the probe sees a redraw.
        grip.press('ArrowUp')
        visible_stars(page)
        grip.press('End')
        page.wait_for_timeout(350)
        stars = visible_stars(page)
        start = grip.bounding_box()
        y = start['y'] + start['height']/2
        page.mouse.move(195, y)
        page.mouse.down()
        for delta in [12, 44, 89, 155, 190, 112, 41, -25, -64]:
            page.mouse.move(195, y+delta)
            page.evaluate('()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(()=>resolve())))')
            assert visible_stars(page) & stars, delta
            if delta == 190:
                assert abs(grip.bounding_box()['y']-start['y']-72*(1-math.exp(-.38*delta/72))) < 1
        page.mouse.up()
        page.locator('#pick').tap()
        expect(page.locator('#filmstripTray')).to_be_visible()
        assert visible_stars(page) & stars
        page.locator('#filmstripTray .window-find').tap()
        page.locator('#windowSearch').fill('项目文档')
        page.locator('#choices [data-target=browser]').tap()
        request = page.wait_for_function("()=>commands.find(m=>m.type==='selectTarget')").json_value()
        page.evaluate('deliver', dict(request, type='targetSelected', epoch=12))
        page.evaluate("async mediaEpoch=>feed(await records({id:1,mediaEpoch,epoch:12,shape:[800,700]}))",
                      request['media_epoch'])
        # The fixture must answer the new window's claim too. Otherwise
        # the control timeout can close the sky during the weather checks.
        claim = page.wait_for_function("""()=>commands.find(m=>
            m.type==='acquire' && m.windowId==='browser' && m.epoch===12)""").json_value()
        grant(page, claim)
        expect(page.locator('#filmstripTray')).to_be_hidden()
        expect(page.locator('#switchMotion')).to_be_hidden()
        page.wait_for_function("()=>document.querySelector('#stage').getBoundingClientRect().height>200")
        assert visible_stars(page) & stars
        for theme in ('light', 'dark'):
            page.emulate_media(color_scheme=theme)
            assert page.evaluate("""()=>document.elementFromPoint(195,64).closest('#stage')!==null""")
        # Keep the isolated peer live throughout both sheet transitions and
        # the subsequent visibility/fullscreen pause checks.
        page.evaluate("""mediaEpoch=>{
          let id=1;
          setInterval(async()=>feed(await records({id:++id,mediaEpoch,epoch:12,shape:[800,700]})),500);
        }""", request['media_epoch'])
        page.locator('#more').tap()
        sheet = page.locator('#overlaySheet')
        check_settings(sheet, remote=True)
        assert visible_stars(page) & stars
        page.locator('[data-open=appearanceSheet]').tap()
        for width in [390, 320, 360, 390]:
            page.set_viewport_size({'width': width, 'height': 844})
            assert page.locator('#ambience').evaluate('el=>el.getBoundingClientRect().right<=el.parentNode.getBoundingClientRect().right+1'), width
        expect(canvas).to_have_css('pointer-events', 'none')
        expect(canvas).to_have_css('position', 'fixed')

        def choose(mode):
            result = page.evaluate("""mode=>{
              document.querySelector('#ambience [data-value="'+mode+'"]').click();
              return {stored:localStorage.getItem('nx-mobile-ambience'),visible:!seamScenery.hidden,
                animations:seamScenery.getAnimations().map(a=>({
                  duration:a.effect.getTiming().duration,
                  opacity:a.effect.getKeyframes().map(k=>k.opacity)}))};
            }""", mode)
            assert result['stored'] == mode
            if mode == 'clean':
                assert not result['visible'] and not result['animations'], result
            else:
                assert result['visible'], result
                assert any(a['duration'] == 180 and '0' in a['opacity'] and '1' in a['opacity']
                    for a in result['animations']), result

        def stopped():
            expect(canvas).to_be_hidden()
            assert page.evaluate('skyStats.pending.size') == 0
            count = page.evaluate('skyStats.frames')
            page.wait_for_timeout(140)
            assert page.evaluate('skyStats.frames') == count

        for mode in ('snow', 'rain'):
            page.evaluate('skyStats.upper=skyStats.hits=skyStats.shoulders=0')
            choose(mode)
            page.wait_for_function('()=>skyStats.upper>0&&skyStats.shoulders>0')
            page.locator('#appearanceSheet [data-back]').tap()
            sheet.locator('[data-back]').tap()
            expect(sheet).to_be_hidden()
            grip.press('End')
            pos = grip.bounding_box()
            y = pos['y'] + pos['height']/2
            page.mouse.move(195, y)
            page.mouse.down()
            page.mouse.move(195, y+170, steps=8)
            page.mouse.up()
            page.wait_for_timeout(420)
            assert page.evaluate('skyStats.leaks') == 0, page.evaluate('skyStats.firstLeak')
            print(mode, page.evaluate('()=>[skyStats.upper,skyStats.hits,skyStats.shoulders,skyStats.leaks]'), 'upper, lower, shoulder draws, leaks')
            page.locator('#more').tap()
            page.locator('[data-open=appearanceSheet]').tap()
        choose('clean')
        stopped()
        assert page.evaluate('seamScenery.width===0')
        choose('rain')
        page.emulate_media(reduced_motion='reduce')
        expect(canvas).to_be_visible()
        page.emulate_media(reduced_motion='no-preference')
        expect(canvas).to_be_visible()
        page.evaluate("""()=>{Object.defineProperty(document,'hidden',{value:true,configurable:true});
          document.dispatchEvent(new Event('visibilitychange'))}""")
        stopped()
        assert page.evaluate('seamScenery.width>0')
        page.evaluate("""()=>{delete document.hidden;document.dispatchEvent(new Event('visibilitychange'))}""")
        expect(canvas).to_be_visible()
        page.locator('#screen').evaluate('el=>el.requestFullscreen()')
        stopped()
        assert page.evaluate('seamScenery.width>0')
        page.evaluate('()=>document.exitFullscreen()')
        expect(canvas).to_be_visible()
        page.reload()
        expect(page.locator('#ambience [data-value=rain]')).to_have_attribute('aria-checked','true')
        assert not errors, errors
        print('Fixed layered stars, touch targets, themes, persistence and clean/background/fullscreen pause paths passed')
    finally:
        context.close()


def appearance(browser, folder=None):
    for theme, mode in [('light', 'snow'), ('dark', 'rain')]:
        context, page, errors = setup(browser, theme, reduced_motion='no-preference')
        try:
            def capture(name):
                page.wait_for_timeout(430)
                assert page.evaluate('[innerWidth,innerHeight,devicePixelRatio]') == [390,844,2]
                if folder:
                    page.screenshot(path=folder / f'{name}-{theme}.png')

            page.wait_for_timeout(950)
            expect(page.locator('#seamEyes')).to_be_visible()
            assert page.locator('#homeGrip svg').bounding_box()['width']==28
            expect(page.locator('#seamScenery')).to_be_hidden()
            dock = page.locator('#windowHome .window-search-dock')
            wheel = page.locator('#windowHome .app-wheel')
            def center(selector):
                rect = page.locator(selector).bounding_box()
                return rect['y'] + rect['height']/2
            assert 12 <= page.locator('#windowHome').bounding_box()['y'] - center('#seamEyes') <= 16
            assert abs(center('#homeGrip') - page.locator('#windowHome').bounding_box()['y'] - 17) < .1
            def positions():
                return [el.evaluate('n=>n.getBoundingClientRect().toJSON()') for el in (dock, wheel)]
            capture('24-home-character-bar')
            before = positions()
            page.evaluate('deliver', dict(type='hostNotification',id='home',app='Orca',
                body='任务已完成，点击查看结果',windowId='editor',iconDataUrl=fixture_icon('orca')))
            expect(page.locator('#dynamicPill canvas')).to_be_visible()
            expect(dock).to_have_css('opacity','0')
            capture('24-home-notification')
            assert abs(page.locator('#islandShape').bounding_box()['y'] - (center('#homeGrip') - 2)) < 1
            assert before == positions(), (before, positions())
            assert page.locator('#dynamicPill').bounding_box()['y']>=page.locator('#windowHome').bounding_box()['y']
            page.locator('#dynamicPill').press('Escape')
            expect(dock).to_have_css('opacity','1')
            assert before == positions(), (before, positions())
            stage(page)
            page.wait_for_timeout(600)
            page.locator('#split').press('Home')
            page.locator('#more').tap()
            row = page.locator('[data-open=appearanceSheet]')
            row.tap()
            panel = page.locator('#appearanceSheet')
            expect(panel.locator('h2')).to_have_text('外观')
            page.locator(f'#theme [data-value={theme}]').tap()
            page.locator(f'#ambience [data-value={mode}]').tap()
            page.evaluate('document.activeElement.blur()')
            capture('19-appearance-subpage')
            box = panel.locator('.sh-head').bounding_box()
            cdp = context.new_cdp_session(page)
            for i in range(8):
                cdp.send('Input.dispatchTouchEvent', {
                    'type': 'touchStart' if i==0 else 'touchEnd' if i==7 else 'touchMove',
                    'touchPoints': [] if i==7 else [{'x': 80+i*30, 'y': box['y']+24}]})
            cdp.detach()
            expect(panel).to_be_hidden()
            expect(row).to_contain_text('浅色 · 微雪' if theme=='light' else '深色 · 微雨')
            assert row.evaluate("""r=>r.scrollWidth<=r.clientWidth&&
              r.querySelector('span').offsetHeight<30&&r.offsetHeight===r.nextElementSibling.offsetHeight""")
            capture('05-settings')
            page.locator('[data-open=aboutSheet]').tap()
            expect(page.locator('#aboutSheet .about-brand strong')).to_have_text('nx')
            expect(page.locator('#aboutSheet a').last).to_have_attribute('href','https://github.com/luirai/nx')
            expect(page.locator('#aboutSheet #mobileVersion')).to_have_text('v0.1.1')
            capture('21-about-subpage')
            page.locator('#aboutSheet [data-back]').tap()
            page.locator('#overlaySheet [data-back]').tap()
            if theme=='dark':
                capture('20-portrait-window-weather')
            assert not errors, errors
        finally:
            context.close()


def sky_regressions(browser):
    """Drive the shipped renderer with deterministic bounds, time and DPR."""
    context,page,errors=setup(browser,'dark',reduced_motion='no-preference')
    try:
        result=page.evaluate("""async build=>{
          const {createSkyEngine}=await import('/assets/'+build+'/surface.js?v='+build);
          const canvas=document.createElement('canvas'),ctx=canvas.getContext('2d');
          const sky=createSkyEngine(canvas,{dpr:2}),arc=ctx.arc;
          let bright=[];
          ctx.arc=function(x,y,r,...rest){
            if(r>=.475 && r<=.81)bright.push([x,y]);
            return arc.call(this,x,y,r,...rest);
          };
          const frames=[844,680,844].map(height=>{
            bright=[];
            sky.setWorld({width:390,height},'stars');
            sky.render(0,0);
            return bright.filter(([x,y])=>y<680).map(p=>p.join(',')).sort();
          });
          const reference=new Set(frames[0]);
          const matched=frames.map(frame=>new Set(frame.filter(key=>reference.has(key))).size);
          const overlap={};
          const lit=(x,y,w,h)=>{
            const data=ctx.getImageData(x*2,y*2,w*2,h*2).data;
            let n=0;
            for(let i=3;i<data.length;i+=4)if(data[i])n++;
            return n;
          };
          for(const mode of ['aurora','nebula','stars','snow','rain','petals','fireflies']){
            sky.setWorld({width:390,height:844,
              upper:{active:true,x:70,y:70,w:250,h:420,r:10},
              lower:{active:true,x:0,y:440,w:390,h:404,radii:[68,68,0,0]}},mode);
            sky.render(1,1/60);
            overlap[mode]={shared:lit(90,450,210,30),upper:lit(90,90,210,330),
              lower:lit(5,520,380,300),outside:lit(0,0,60,430)};
          }
          return {matched,counts:frames.map(f=>f.length),overlap};
        }""",BUILD)
        print('DPR 2 resize and overlapping windows',result,flush=True)
        assert not errors,errors
        n=result['counts'][0]
        assert n>40 and result['matched']==result['counts']==[n]*3, result['matched']
        for mode,pixels in result['overlap'].items():
            assert pixels['outside']>0 and pixels['shared']==pixels['upper']==pixels['lower']==0,(mode,pixels)
    finally:
        context.close()


def optical_masks(browser):
    for width,height in [(390,844),(844,390),(1280,760)]:
        context,page,errors=setup(browser,'dark',width=width,height=height,reduced_motion='no-preference')
        try:
            home="""()=>seamScenery.hidden&&seamScenery.width===0&&
                getComputedStyle(document.querySelector('#screen')).backgroundColor==='rgb(0, 0, 0)'"""
            page.wait_for_function(home)
            stage(page)
            page.wait_for_timeout(650)
            page.locator('#split').press('Home')
            page.wait_for_timeout(400)
            assert page.evaluate('devicePixelRatio')==2
            for mode in ('stars','aurora','nebula','fireflies','petals','snow','rain'):
                sample=page.evaluate("""async mode=>{
                  document.querySelector('#ambience [data-value='+mode+']').click();
                  const canvas=seamScenery,c=canvas.getContext('2d'),times=[];
                  const frame=()=>new Promise(requestAnimationFrame);
                  let t=await frame();
                  for(let i=0;i<18;i++){
                    const next=await frame();times.push(next-t);t=next;
                  }
                  const {width:w,height:h}=canvas,rgba=c.getImageData(0,0,w,h).data;
                  const bar=document.querySelector('#bar'),paper=bar.getBoundingClientRect();
                  const wide=matchMedia('(min-aspect-ratio: 23/20)').matches;
                  const style=getComputedStyle(wide?document.querySelector('#work'):bar,'::before');
                  const r=parseFloat(style.borderTopLeftRadius);
                  const video=plane.getBoundingClientRect();
                  let leaks=0,lit=0;
                  for(let i=3;i<rgba.length;i+=4){
                    if(!rgba[i])continue;
                    lit++;
                    const x=((i>>2)%w+.5)/2,y=(Math.floor((i>>2)/w)+.5)/2;
                    const dx=Math.max(0,r-x,x-innerWidth+r);
                    // Compare normal distance so antialiasing at a vertical tangent
                    // has the same half-pixel tolerance as a horizontal edge.
                    const dy=Math.max(0,paper.top+r-y,y-innerHeight+r);
                    const inside=wide?y>=paper.top&&Math.hypot(dy,Math.max(0,paper.left+r-x))<r-.5
                      :Math.hypot(dx,Math.max(0,paper.top+r-y))<r-.5;
                    if(inside||x>video.left+10&&x<video.right-10&&y>video.top+1&&y<video.bottom-1)leaks++;
                  }
                  return {lit,leaks,medianMs:times.sort((a,b)=>a-b)[9]};
                }""",mode)
                print(width,mode,sample)
                assert sample['lit']>10 and not sample['leaks'] and sample['medianMs']<50,sample
            page.locator('#more').tap()
            page.locator('#control').tap()
            page.wait_for_function(home)
            assert not errors,errors
        finally:
            context.close()


def cosmos(browser, folder):
    context, page, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        stage(page)
        page.wait_for_timeout(550)
        page.locator('#split').press('Home')
        page.evaluate("""()=>{
          document.activeElement.blur();
          const c=seamScenery.getContext('2d'),curve=c.quadraticCurveTo;
          window.meteors=0;
          c.quadraticCurveTo=function(...args){
            meteors++;
            return curve.apply(this,args);
          }
        }""")
        page.wait_for_function('()=>meteors>=8', timeout=12000)
        frames=[shoot(page)]
        if folder:
            frames[0].save(folder/'22-cosmos-starfield-meteor-dark.png')
        for mode in ['aurora','fireflies','petals','snow','rain']:
            page.locator('#more').tap()
            page.locator('[data-open=appearanceSheet]').tap()
            page.locator(f'#ambience [data-value={mode}]').tap()
            assert page.evaluate("localStorage.getItem('nx-mobile-ambience')")==mode
            for sheet in ['appearanceSheet','overlaySheet']:
                page.locator(f'#{sheet} [data-back]').tap()
            page.wait_for_timeout(740)
            frames.append(shoot(page))
        if folder:
            montage(frames,folder/'23-cosmos-effects-gallery-dark.png',columns=3)
        assert not errors, errors
    finally:
        context.close()


if __name__ == '__main__':
    with browser_session(sys.argv[1]) as chrome:
        output = Path(sys.argv[2]) if len(sys.argv)>2 else None
        if output:
            output.mkdir(parents=True,exist_ok=True)
        viewport_layout(chrome, output)
        home_settings(chrome, output)
        appearance(chrome, output)
        cosmos(chrome, output)
        for mode in ('rain', 'snow', 'stars'):
            check_entry(chrome, mode)
        sky_regressions(chrome)
        optical_masks(chrome)
        check_landscape_rim(chrome)
        check(chrome)
