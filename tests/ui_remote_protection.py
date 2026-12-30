"""Synthetic control carrier, real decoder, capture and Chrome layout."""
from pathlib import Path
import sys

from ui_remote_proof import session
from ui_remote_v011 import browser_session, setup, CATALOG, CHROME


def switch(browser, modern):
    ctx, p, errors = session(browser)
    try:
        p.evaluate("""async modern=>{
          window.block={...base,type:'targetStatus',hostInstanceId:'proof',sessionRev:3,statusSeq:3,
            targetState:'protected',inputReady:false,...(modern?{protectionScope:'target',
            blockReason:'elevated_window'}:{protection:'elevated_window'})};
          await draw(1);statusAt(2,1);
        }""", modern)
        p.wait_for_function("()=>claims().length")
        p.evaluate("grant(claims()[0]);deliver(block)")
        assert p.evaluate("media.readyState===3&&keyboard.disabled&&videoCanvas.hidden")
        assert p.locator("#dynamicPill").text_content() == "管理员窗口受系统保护 · 换个窗口"
        p.locator("#dynamicPill").tap()
        p.locator("#filmstripTray .window-find").tap()
        p.locator("#windowSearch").fill("项目文档")
        p.locator("#choices [data-target=browser]").tap()
        p.wait_for_function("()=>hello.windowId==='browser'&&hello.media_epoch===2")
        p.evaluate("""async()=>{
          window.stale=()=>{
            for(const type of ['pong','targetStatus'])for(const statusSeq of [2,3,4,99])
              deliver({...block,type,statusSeq});
          };
          stale();base.windowId='browser';base.media_epoch=2;
          await draw(2);statusAt(4,2);
        }""")
        p.wait_for_function("()=>claims().length===2")
        p.evaluate("grant(claims()[1]);stale()")
        assert p.evaluate("!keyboard.disabled&&opens===2&&media.readyState===1")
        p.evaluate("""()=>{
          for(const extra of [{hostInstanceId:'old'},{sessionRev:2}])
            deliver({...block,...extra,mediaProtected:true,statusSeq:90});
        }""")
        assert p.evaluate("!keyboard.disabled")
        p.evaluate("deliver({...block,statusSeq:5,mediaProtected:true})")
        assert p.evaluate("keyboard.disabled&&media.readyState===3&&dynamicPill.textContent==='电脑已锁定'")
        p.evaluate("control.click()")
        assert p.evaluate("commands.some(m=>m.type==='leave'&&m.windowId==='browser'&&m.media_epoch===2&&m.sessionRev===3)")
        assert not errors, errors
    finally:
        ctx.close()


def reentry(browser):
    ctx, p, errors = session(browser)
    try:
        p.evaluate("""async()=>{
          window.inputs=()=>commands.filter(m=>['tap','mouse_down','move','key','wheel','hold'].includes(m.type));
          window.picture=id=>records({id,epoch:1,shape:[360,300],overlay:true}).then(feed);
          await picture(1);statusAt(2,1);
        }""")
        p.wait_for_function("()=>claims().length===1")
        p.evaluate("grant(claims()[0]);statusAt(3,null,{targetState:'focus_lost'})")
        pad = p.locator("#trackpad")
        pad.tap()
        p.wait_for_function("()=>claims().length===2")
        p.evaluate("""()=>{
          deliver({...base,type:'focus',claim_id:claims()[1].claim_id,error:'foreground_locked'});
          statusAt(4,null,{targetState:'focus_lost'});
        }""")
        assert p.evaluate("keyboard.disabled&&!inputs().length&&pointer.hasAttribute('hidden')")
        p.evaluate("control.click()")
        p.locator("#choices [data-target=editor]").tap()
        p.wait_for_function("()=>hello.media_epoch===2")
        p.evaluate("async()=>{base.media_epoch=2;await picture(2);statusAt(5,2)}")
        p.wait_for_function("()=>claims().length===3")
        p.evaluate("statusAt(6,null,{targetState:'focus_lost',claim_id:claims()[2].claim_id})")
        pad.tap()
        p.wait_for_function("()=>claims().length===4")
        p.evaluate("""()=>{
          window.fresh={...base,type:'acquired',state:'CONTROLLING',leaseId:'new',inputAck:'lease-v1',
            claim_id:claims()[3].claim_id,inputReady:true,
            cursor:{...base,leaseId:'new',protocol:'cursor-v1',seq:0,x:.2,y:.6}};
          deliver(fresh);
        }""")
        assert p.evaluate("keyboard.disabled&&!inputs().length&&pointer.hasAttribute('hidden')")
        p.evaluate("picture(3)")
        p.wait_for_function("()=>!keyboard.disabled&&!pointer.hasAttribute('hidden')")
        p.evaluate("""()=>{
          deliver({...fresh,cursor:{...fresh.cursor,x:.8}});
          for(const extra of [{leaseId:'test'},{media_epoch:1},{generation:0},{epoch:0}]){
            deliver({...base,type:'ack',leaseId:'new',seq:1,cursor:{...fresh.cursor,seq:1,x:.8,...extra}});
          }
        }""")
        pad.tap()
        assert p.evaluate("inputs().length===1&&inputs()[0].leaseId==='new'&&inputs()[0].x===.2")
        box = pad.bounding_box()
        cdp = ctx.new_cdp_session(p)
        p.evaluate("""()=>{
          window.ids=[];
          trackpad.addEventListener('gotpointercapture',e=>ids.push(e.pointerId));
        }""")
        for kind, delta in [('Start', 0), ('Move', 3)]:
            cdp.send("Input.dispatchTouchEvent", dict(type="touch"+kind, touchPoints=[
                dict(id=i, x=box['x']+box['width']*.4+i*35+delta, y=box['y']+box['height']*.5)
                for i in range(2)]))
        p.wait_for_function("()=>ids.length===2")
        p.evaluate("statusAt(7,null,{targetState:'focus_lost'})")
        assert p.evaluate("ids.every(i=>!trackpad.hasPointerCapture(i))")
        cdp.send("Input.dispatchTouchEvent", dict(type="touchEnd", touchPoints=[]))
        p.wait_for_timeout(600)
        assert p.evaluate("inputs().length===1&&pointer.hasAttribute('hidden')")
        assert not errors, errors
    finally:
        ctx.close()


def geometry(browser, width, height, output):
    ctx, p, errors = setup(browser, 'light', width, height, reduced_motion='no-preference')
    try:
        p.evaluate("""()=>{
          window.notice=text=>island.dispatchEvent(new CustomEvent('pillannounce',
            {detail:{key:'test',kind:'connection',persistent:true,text}}));
          window.check=async text=>{
            notice(text);
            const raf=()=>new Promise(requestAnimationFrame);
            await raf();await raf();
            const anim=islandShape.getAnimations().find(a=>a.effect.getTiming().duration===360);
            if(!anim)throw Error('no morph');
            const animations=island.getAnimations({subtree:true});
            for(const a of animations)a.pause();
            const button=document.querySelector('.window-find'),b=button.getBoundingClientRect();
            const panel=button.closest('#windowHome,#filmstripTray'),r=panel.getBoundingClientRect();
            const radius=parseFloat(getComputedStyle(panel).borderTopRightRadius);
            const hits=[2,b.width/2,b.width-2].every(x=>
              document.elementFromPoint(b.left+x,b.top+b.height/2)?.closest('.window-find')===button);
            const gaps=[];
            for(const t of [0,248.4,360,160]){
              anim.currentTime=t;
              for(const node of [islandShape,dynamicPill]){
                const a=node.getBoundingClientRect();
                const dy=Math.max(0,radius-Math.max(0,a.top-r.top));
                const edge=r.right-radius+Math.sqrt(radius**2-dy**2);
                if(a.right>edge+.01)throw Error('outside arc');
                gaps.push(Math.max(b.left-a.right,a.top-b.bottom,b.top-a.bottom));
              }
            }
            for(const a of animations)a.currentTime=248.4;
            return {hits,min:Math.min(...gaps),width:islandShape.getBoundingClientRect().width,
              x:b.left,label:dynamicPill.getAttribute('aria-label')===text};
          };
        }""")
        for tray in [False, True]:
            if tray:
                p.evaluate("island.dispatchEvent(new CustomEvent('pillclear',{detail:{key:'test'}}))")
                p.wait_for_timeout(350)
                p.evaluate('deliver', dict(CATALOG, ratioV1=True, ratioRevision=0, ratioPrefs={}))
                p.locator("#choices [data-target=editor]").tap()
                p.wait_for_function("()=>!!window.hello")
                p.evaluate("async()=>feed(await records({id:1,shape:[360,300]}))")
                p.wait_for_function("()=>commands.some(m=>m.type==='acquire')")
                p.evaluate("""()=>{
                  const m=commands.find(m=>m.type==='acquire');
                  deliver({...m,type:'acquired',state:'CONTROLLING',leaseId:'fixture',inputAck:'lease-v1',
                    appKey:'app',geometryRev:3,ratioResizable:true,ratioSavable:true,visibleWidth:900,
                    visibleHeight:1400,logicalWidth:900,logicalHeight:1400});
                }""")
                p.wait_for_function("()=>!keyboard.disabled")
                p.evaluate("island.dispatchEvent(new Event('ratio-menu'))")
                p.wait_for_function("()=>island.dataset.ratio==='menu'")
                p.locator("#pick").tap()
                p.wait_for_timeout(600)
                assert p.evaluate("ratioTools.hidden&&!island.closest('#splitControl')")
            for large in [False, True]:
                p.evaluate("large=>dynamicPill.style.fontSize=large?'22px':'13px'", large)
                text = "管理员窗口受系统保护 · 换个窗口" + ("（请切换普通窗口）" if large else "")
                result = p.evaluate("check", text)
                print(width, height, 'tray' if tray else 'home', large, result, flush=True)
                assert result['hits'] and result['label'] and result['min'] >= 8 and result['width'] >= 96
                if output and width == 390:
                    p.screenshot(path=output / f"390-{'tray' if tray else 'home'}-{'large' if large else 'normal'}.png")
            p.evaluate("dynamicPill.style.fontSize=''")
            p.locator(".window-find").tap()
            p.wait_for_function("()=>island.classList.contains('is-search')")
            p.locator("#searchClose").tap()
            p.wait_for_function("()=>!island.classList.contains('is-search')")
            p.wait_for_timeout(250)
            assert p.evaluate("""()=>{
              const a=islandShape.getBoundingClientRect(),b=document.querySelector('.window-find').getBoundingClientRect();
              return Math.max(b.left-a.right,a.top-b.bottom,b.top-a.bottom)>=8;
            }""")
        assert not errors, errors
    finally:
        ctx.close()

# Keep only the last sample for a timestamp. The native loop also captures
# frames where a CSS animation ran but the application forgot to schedule work.
TRACE_CLOCK = """
window.nativeFrame=requestAnimationFrame.bind(window);
window.requestAnimationFrame=fn=>nativeFrame(t=>{
  try{return fn(t)}finally{window.sampleIsland?.(t)}
});
"""

TRACE = """()=>{
  const root=island,screen=document.querySelector('#screen');
  const ids=['#seamMouth','.grip-unread','#islandShape','#ratioTools','#dynamicPill','#searchCapsule','#pillStatus'];
  const fixed=ids.map(id=>root.querySelector(id)),nodes=new Set([root,...fixed]);
  const frames=[],errors=[],rect=n=>{
    if(!n)return [0,0,0,0];
    const r=n.getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2,r.width,r.height];
  };
  const observer=new MutationObserver(records=>{
    for(const r of records)for(const n of [...r.removedNodes,...r.addedNodes])
      if(nodes.has(n))errors.push([frames.length,'reparent',n.id||n.className]);
  });
  observer.observe(screen,{subtree:true,childList:true});
  const style=(n,key)=>parseFloat(getComputedStyle(n).getPropertyValue(key))||0;
  const wide=matchMedia('(min-aspect-ratio:23/20)');
  const visible=n=>n.checkVisibility({checkOpacity:true,checkVisibilityCSS:true});
  const animations=new Map();
  window.sampleIsland=t=>{
    try{
      if(!root.isConnected||root.parentElement!==screen||document.querySelectorAll('#island').length!==1||
        fixed.some((n,i)=>!n||n.parentElement!==root||document.querySelectorAll(ids[i]).length!==1||
          document.querySelector(ids[i])!==n))throw Error('island identity');
      const [m,d,s,q,p,c]=fixed.map(rect),a=rect(root);
      const handle=screen.querySelector('.overlay-sheet.is-shown:not([inert]) > .sh-handle');
      const mode=root.dataset.ratio||'',kind=root.dataset.kind||'',fold=root.hasAttribute('data-folding');
      const search=root.classList.contains('is-search'),ratio=!ratioTools.hidden&&!kind&&!search&&!fold;
      const anim=(ratio?root:search?searchCapsule:islandShape).getAnimations().find(a=>
        [260,360].includes(a.effect.getTiming().duration)&&a.effect.getKeyframes()[0].width);
      if(anim&&!animations.has(anim))animations.set(anim,animations.size+1);
      const time=anim?.currentTime,keys=anim?.effect.getKeyframes().map(k=>[parseFloat(k.width),parseFloat(k.height)]);
      const b=rect(split),h=rect(homeGrip),l=rect(handle),pad=rect(trackpad),control=rect(splitControl);
      const arc=style(splitControl,'--arc-top')+style(splitControl,'--arc-size')/2;
      const frame={t,a,m,d,s,q,p,c,b,h,l,pad,control,arc,bar:rect(bar),stage:rect(stage),
        eyes:rect(seamEyes),editor:rect(kbdSheet),page:rect(screen),wide:wide.matches,kind,mode,fold,search,
        bottom:root.matches('[data-peel]:not([data-peel-left])'),peel:root.hasAttribute('data-peel'),
        count:+fixed[1].dataset.count,ball:visible(fixed[1]),lip:visible(seamMouth),ratio,
        tools:visible(ratioTools),status:visible(dynamicPill),time,keys,id:animations.get(anim),
        hit:[style(dynamicPill,'width'),style(dynamicPill,'height')],
        scene:window.scene,seek:window.seek,parent:root.parentElement.id,safe:style(screen,'--safe-top'),
        reduced:matchMedia('(prefers-reduced-motion:reduce)').matches};
      if(frames.at(-1)?.t===t)frames.pop();
      frames.push(frame);
    }catch(e){errors.push([frames.length,String(e)])}
  };
  let raf;
  function loop(t){sampleIsland(t);raf=nativeFrame(loop)}
  raf=nativeFrame(loop);
  window.tick=async(n=1)=>{while(n--)await new Promise(nativeFrame)};
  window.notice=(app,kind='host')=>island.dispatchEvent(new CustomEvent('pillannounce',
    {detail:{kind,key:app,text:'fixture '+app,app,persistent:kind==='connection'}}));
  window.clearNotice=key=>island.dispatchEvent(new CustomEvent('pillclear',{detail:{key}}));
  window.stopIslandTrace=()=>{
    cancelAnimationFrame(raf);observer.disconnect();delete window.sampleIsland;
    const seen=new Set(),positions={},intermediate={},samples={},prev=new Map();
    const ease=(x,a,b,c,d)=>{
      const bez=(v,u,w)=>3*v*(1-v)**2*u+3*v*v*(1-v)*w+v**3;
      let l=0,r=1;
      for(let i=0;i<25;i++){const m=(l+r)/2;if(bez(m,a,c)>x)r=m;else l=m}
      return bez(l,b,d);
    };
    const near=(i,label,a,b,eps=.75)=>{
      if(!Number.isFinite(a-b)||Math.abs(a-b)>eps)errors.push([i,label,a,b]);
    };
    for(const [i,f] of frames.entries()){
      const {a,m,d,s,q,p,c,b,h,l,pad,control,wide,mode,kind,ratio,scene,fold,search,count,ball,id,time,keys}=f;
      const old=frames[i-1];
      function check(k,actual,expected){
        near(i,k,actual,expected);
        const previous=prev.get(k);
        if(previous?.i===i-1)near(i,'delta '+k,actual-previous.actual,expected-previous.expected,1);
        prev.set(k,{i,actual,expected});
      }
      if(scene)samples[scene]=(samples[scene]||0)+1;
      if(f.reduced&&id)errors.push([i,'animation in reduced motion',id]);
      if(f.status){
        // CSS layout sizes are exact. DOMRect subtracts fractional translated edges.
        if(Math.min(...f.hit)<44)errors.push([i,'small status',f.hit]);
        for(let j=0;j<2;j++)near(i,'hit size',p[j+2],f.hit[j],.001);
      }
      if(ball){near(i,'dot width',d[2],4,.001);near(i,'dot height',d[3],4,.001)}
      if(scene==='keyboard'&&f.status&&f.peel)seen.add('keyboard settled');
      if(scene==='coexist'&&ball&&f.tools)seen.add('coexist');
      if(kind&&f.status)seen.add(kind);
      if(search&&c[2])seen.add('search');
      if(mode&&f.tools)seen.add(mode);
      if(f.peel&&f.status)seen.add('keyboard');
      if(ball)seen.add('dot'+count);
      if(!count&&!ball)seen.add('empty');
      if(id&&!f.reduced&&ratio){
        const open=!!mode,u=Math.min(1,Math.max(0,time/(open?360:260)));
        const cut=open?.69:.45,side=+(u>=cut);
        const v=(u-(side?cut:0))/(side?1-cut:cut);
        const value=open?(side?ease(v,.34,0,.28,1):ease(v,.22,.85,.36,1)):
          (side?ease(v,.22,1,.36,1):ease(v,.34,.04,.62,1));
        f.progress=open?(side?1:value):(side?.45+.55*value:.45*value);
        if(u>0&&u<1)intermediate[id]=(intermediate[id]||0)+1;
        if(f.seek!=null)near(i,'seek time',time,360*f.seek,.01);
        if(old?.id===id&&time<old.time-.01&&f.seek!==0)errors.push([i,'time reversed',time,old.time]);
        for(let j=0;j<2;j++)near(i,'keyframe '+j,a[j+2],keys[side][j]+value*(keys[side+1][j]-keys[side][j]));
      }
      if(ratio){
        const target=wide?[pad[0],pad[1]-pad[3]/2+22]:[control[0],control[1]-control[3]/2+f.arc];
        const origin=old?.id===id&&id?old.origin:old?.a||b;
        f.origin=origin;
        for(let j=0;j<2;j++){
          check('shape '+j,s[j],a[j]);check('tools '+j,q[j],a[j]);check('pivot '+j,m[j],a[j]);
          if(scene==='menu'||scene==='close'||scene==='coexist'){
            const dest=mode?target[j]:b[j];
            const expected=dest+(origin[j]-dest)*(1-(f.progress??1));
            check('ratio '+j,a[j],expected);
          }
        }
      }
      if(kind&&!search&&p[2]){
        check('pill x',p[0],s[0]);
        const k=f.bottom?1:-1;
        check('pill edge',p[1]+k*p[3]/2,s[1]+k*s[3]/2);
        if(scene==='keyboard'&&f.peel){
          const edge=wide?f.safe+10:Math.min(f.bar[1]-f.bar[3]/2-14,f.eyes[1]-f.eyes[3]/2-12);
          check('editor edge',p[1]+k*p[3]/2,edge);
          check('editor center',p[0],wide?f.stage[0]:f.editor[0]);
        }
      }
      if(!kind&&!fold&&!ratio&&!search&&f.lip){
        for(let j=0;j<2;j++){
          check('lip '+j,m[j],a[j]);
          const ref=scene==='home'?h:scene==='panel'?l:
            ['split','drag','cancel','bounce','keyboardSplit','rotated','reduced'].includes(scene)?b:null;
          if(ref){
            check('grip '+j,a[j],ref[j]);
            (positions[scene]??=new Set()).add(ref.slice(0,2).map(Math.round).join(','));
          }
        }
      }
      if(ball&&!kind&&!search&&!fold){
        const distance=Math.max(20,(ratio?a[2]:m[wide?3:2]*23/28)/2+8);
        const dx=d[0]-a[0],dy=d[1]-a[1];
        check('dot total',dx+dy,distance);
        if(scene==='rotate'||scene==='motion'){
          if(Math.min(dx,dy)<-.75)errors.push([i,'axis',dx,dy]);
        }else{
          const progress=f.progress??1;
          const axis=!wide?0:!ratio?1:mode?1-progress:progress;
          check('dot x',dx,(1-axis)*distance);check('dot y',dy,axis*distance);
        }
      }
    }
    const n=errors[0]?.[0]||0;
    return {errors:errors.slice(0,6),bad:errors.length?frames.slice(Math.max(n-2,0),n+3):[],
      length:frames.length,seen:[...seen],samples,intermediate,
      positions:Object.fromEntries(Object.entries(positions).map(([k,v])=>[k,v.size]))};
  };
}"""



def coanchor(browser, width, height, reduced):
    from unittest.mock import patch
    import ui_remote_mobile_phase4 as mobile

    with patch.object(mobile, 'SOCKETS', TRACE_CLOCK + mobile.SOCKETS):
        ctx, p, errors = setup(browser, 'light', width, height,
                               reduced_motion='reduce' if reduced else 'no-preference')
    try:
        wide = width > height
        cdp = ctx.new_cdp_session(p)

        def scene(name):
            p.evaluate('name=>window.scene=name', name)

        def settle(ms=450):
            if not reduced:
                p.wait_for_timeout(ms)
            p.evaluate('tick(4)')

        def drag(selector, distances, horizontal=False, cancel=False, announce=False):
            box = p.locator(selector).bounding_box()
            x, y = box['x'] + box['width']/2, box['y'] + box['height']/2

            def touch(kind, points):
                cdp.send('Input.dispatchTouchEvent', dict(type='touch'+kind, touchPoints=points))

            touch('Start', [dict(x=x, y=y, id=1)])
            for step, delta in enumerate(distances):
                touch('Move', [dict(x=x+(delta if horizontal else 0), y=y+(0 if horizontal else delta), id=1)])
                p.evaluate('tick()')
                if announce and step in (3, 9):
                    p.evaluate("notice", 'alpha' if step == 3 else 'beta')
            touch('Cancel' if cancel else 'End', [])

        p.evaluate(TRACE)
        p.wait_for_function("()=>island.dataset.owner==='home'&&homeGrip.style.top")
        scene('home')
        travel = list(range(6, 78, 6)) + list(range(66, 0, -6))
        drag('#homeGrip', travel)
        settle()
        scene('enter')
        p.evaluate('deliver', dict(CATALOG, ratioV1=True, ratioRevision=0, ratioPrefs={}))
        p.locator('#choices [data-target=editor]').tap()
        p.wait_for_function('()=>!!window.hello')
        p.evaluate("""async()=>{
          let id=0;
          window.picture=async()=>feed(await records({id:++id,shape:[360,300]}));
          await picture();
        }""")
        p.wait_for_function("()=>commands.some(m=>m.type==='acquire')")
        p.evaluate("""()=>{
          const claim=commands.find(m=>m.type==='acquire');
          const data={...claim,appKey:'app',ratioResizable:true,ratioSavable:true,geometryRev:3,
            visibleWidth:900,visibleHeight:1400,logicalWidth:900,logicalHeight:1400,
            resizeWidth:900,resizeHeight:1400,leaseId:'fixture',ratioRevision:0,ratioPrefs:{}};
          window.reply=(kind,extra={})=>{
            const req=commands.findLast(m=>m.type===kind);
            if(!req)throw Error('missing '+kind);
            Object.assign(data,extra);
            deliver({...data,...req,...extra,type:'ack',action:kind});
          };
          deliver({...data,type:'acquired',state:'CONTROLLING',revision:1,inputAck:'lease-v1'});
          window.refreshPictures=setInterval(picture,550);
        }""")
        p.wait_for_function('()=>!keyboard.disabled')
        p.wait_for_timeout(750)
        scene('split')
        settle(80)
        scene('keyboardSplit')
        for key,value in [('ArrowUp',95),('End',100)]:
            p.locator('#split').press(key)
            p.wait_for_function("v=>+split.getAttribute('aria-valuenow')===v", arg=value)
            settle()
        scene('cancel')
        drag('#split', [-i for i in travel], wide, cancel=True)
        settle()
        scene('drag')
        drag('#split', [-i for i in travel]+[0], wide, announce=True)
        settle()
        assert p.evaluate("split.dataset.unread==='2'&&!island.dataset.kind")
        if not wide:
            scene('bounce')
            drag('#split', range(8, 106, 8))
            p.evaluate('tick(2)')
            drag('#split', range(-5, -66, -5), cancel=True)
            settle()
        scene('coexist')
        p.evaluate("island.dispatchEvent(new Event('ratio-menu'))")
        settle()
        assert p.evaluate("island.dataset.ratio==='menu'&&split.dataset.unread==='2'")
        scene('close')
        p.keyboard.press('Escape')
        settle()
        scene('host')
        p.locator('#split').tap()
        p.wait_for_function("()=>island.dataset.kind==='host'")
        settle()
        p.evaluate("clearNotice('host')")
        settle()
        assert p.evaluate("split.dataset.unread==='2'&&!island.dataset.kind")
        p.evaluate("island.dispatchEvent(new Event('forget-host'))")
        settle(160)
        scene('menu')
        p.locator('#split').tap()
        p.wait_for_function("()=>island.dataset.ratio==='menu'")
        if not reduced:
            p.evaluate("""async()=>{
              await tick();
              const anim=island.getAnimations().find(a=>a.effect.getTiming().duration===360);
              if(!anim)throw Error('missing ratio clock');
              anim.pause();
              for(const fraction of [0,.25,.45,.69,.9,1]){
                window.seek=fraction;anim.currentTime=360*fraction;
                bar.dispatchEvent(new Event('seamlayout'));
                await tick(2);
              }
              delete window.seek;anim.finish();
            }""")
        settle()
        assert p.evaluate("""()=>[...ratioTools.querySelectorAll('button')].every(button=>{
          const r=button.getBoundingClientRect();
          return r.width>=44&&r.height>=44&&[[1,22],[r.width-1,22],[r.width/2,1],[r.width/2,43]]
            .every(([x,y])=>document.elementFromPoint(r.left+x,r.top+y)?.closest('button')===button);
        })""")
        scene('resize')
        for side in ['#resizeArcLeft', '#resizeArc']:
            p.evaluate("island.dispatchEvent(new Event('ratio-menu'))")
            settle()
            drag(side, range(-4, -49, -4))
            p.wait_for_function("()=>island.dataset.ratio==='quick'")
            p.evaluate("reply('resize_window',{geometryRev:4,resizedByRemote:true})")
            settle()
        p.locator('#ratioTools [data-action=save]').tap()
        p.evaluate("reply('save_app_ratio',{ratioRevision:1,ratioPrefs:{app:{w:9,h:14}}})")
        p.wait_for_function("()=>ratioTools.textContent.includes('★')")
        p.keyboard.press('Escape')
        p.evaluate("island.dispatchEvent(new Event('ratio-menu'))")
        settle()
        p.locator('#ratioTools [data-action=apply]').last.tap()
        p.evaluate("reply('apply_ratio',{geometryRev:5})")
        settle()
        scene('notice')
        p.evaluate("notice('first')")
        p.evaluate("tick(3)")
        p.evaluate("clearNotice('first')")
        settle()
        p.evaluate("notice('second')")
        p.evaluate('tick(3)')
        p.evaluate("clearNotice('second')")
        settle()
        p.evaluate("island.dispatchEvent(new Event('forget-host'));notice('online','connection')")
        settle()
        p.locator('#keyboard').tap()
        p.wait_for_function("()=>island.hasAttribute('data-peel')")
        settle(650)
        scene('keyboard')
        p.evaluate('tick(4)')
        scene('dismiss')
        p.locator('#trackpad').tap()
        p.wait_for_function("()=>!island.hasAttribute('data-peel')")
        p.evaluate("clearNotice('online')")
        settle()
        p.evaluate("island.dispatchEvent(new Event('ratio-menu'))")
        p.wait_for_function("()=>island.dataset.ratio==='menu'")
        p.locator('#pick').tap()
        p.wait_for_timeout(600)
        assert p.evaluate("ratioTools.hidden&&island.parentElement.id==='screen'")
        if not wide:
            scene('panel')
            drag('#filmstripTray .sh-handle', travel)
            p.wait_for_timeout(400)  # sheet suppresses synthetic clicks for 350 ms
        scene('find')
        p.evaluate("notice('resume','connection')")
        settle()
        p.locator('#filmstripTray .window-find').tap()
        settle()
        p.locator('#searchClose').tap()
        settle()
        assert p.evaluate("island.dataset.kind==='connection'&&dynamicPill.textContent.includes('resume')")
        p.evaluate("clearNotice('resume')")
        p.keyboard.press('Escape')
        settle()
        scene('rotate')
        p.evaluate("notice('rotation');clearNotice('rotation')")
        settle()
        p.evaluate("island.dispatchEvent(new Event('ratio-menu'))")
        p.evaluate('tick(3)')
        p.set_viewport_size(dict(width=height, height=width))
        settle(620)
        scene('rotated')
        p.evaluate('tick(5)')
        if reduced:
            scene('motion')
            p.emulate_media(reduced_motion='no-preference')
            p.evaluate("island.dispatchEvent(new Event('ratio-menu'))")
            p.wait_for_function("()=>island.getAnimations().some(a=>a.currentTime>0)")
            p.emulate_media(reduced_motion='reduce')
            p.evaluate('tick(3)')
            assert p.evaluate("!island.getAnimations({subtree:true}).length")
            p.keyboard.press('Escape')
            p.evaluate('tick(2)')
            assert p.evaluate('ratioTools.hidden')
        result = p.evaluate("()=>{clearInterval(refreshPictures);return stopIslandTrace()}")
        print('coanchor', width, height, reduced, result['length'], result['positions'], flush=True)
        assert not errors, errors
        assert result['length'] and not result['errors'], result
        assert {'keyboard settled', 'coexist', 'empty', 'dot1', 'dot2', 'menu', 'quick', 'drag', 'host', 'connection', 'keyboard',
                'search'} <= set(result['seen']), result
        for name in ['cancel', 'drag'] + ([] if wide else ['home', 'panel']):
            assert result['positions'].get(name, 0) >= 5, result
        assert result['positions']['keyboardSplit'] >= 2, result
        assert result['positions'].get('rotated') and result['samples']['rotated'] >= 3, result
        assert reduced or sum(n >= 3 for n in result['intermediate'].values()) >= 3, result
    finally:
        ctx.close()


if __name__ == '__main__':
    output = Path(sys.argv[1]) if len(sys.argv) > 1 else None
    with browser_session(CHROME) as browser:
        for modern in [False, True]:
            switch(browser, modern)
            print('switch passed', modern)
        reentry(browser)
        print('reentry passed')
        for size in [(390, 844), (320, 700), (360, 800), (430, 900), (844, 390)]:
            geometry(browser, *size, output)

        for size in [(390, 844), (320, 700), (360, 800), (430, 900), (844, 390)]:
            coanchor(browser, *size, False)
        for size in [(320, 700), (390, 844), (844, 390)]:
            coanchor(browser, *size, True)
