import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';

const root=new URL('../src/ui/remote-mobile/',import.meta.url);
const read=name=>readFileSync(new URL(name,root),'utf8').replaceAll('\r\n','\n');
const css=read('mobile.css'),surface=read('surface.js'),viewport=read('viewport.js');
const html=read('index.html'),hand=read('hand-rig.js');
const night=read('ambience-night.js'),mobileWindow=read('window.js'),keyboard=read('keyboard.js');

test('desktop pause and stop guard live devices, including a connection after polling',async()=>{
  for(const action of ['toggle','stop']){
    for(const live of ['idle','connected','late']){
      for(const consent of [false,true]){
        const window={NXComponents:{}};
        const document={querySelector(selector){
          assert.equal(selector,'.inline-confirm [data-action="remote-cancel"]');
          return {focus(){prompts++}};
        }};
        runInNewContext(read('../views/remote.js'),{window,document,clearTimeout,setTimeout});
        const remote=window.NXRemote;
        let prompts=0,changes=0;
        const ctx={
          active:()=>true,render(){},
          api:async(method,op,payload)=>{
            if(op===action){
              if(live!=='idle'&&!payload?.confirmedDisconnect)return {confirmDisconnect:true};
              changes++;
            }
            return {enabled:true,devices:[{id:'phone',live:live==='connected'}]};
          }
        };
        await remote.enter(ctx);
        const click=verb=>remote.handle({dataset:{action:'remote-'+verb}},ctx,document);
        await click(action);
        if(live!=='idle'){
          assert.equal(changes,0);
          await click(consent?'disconnect':'cancel');
          if(!consent)await click('disconnect');
        }
        assert.equal(prompts,live==='idle'?0:1);
        assert.equal(changes,live==='idle'||consent?1:0);
      }
    }
  }
});

test('weather collisions keep visible mist and snow crystals below the eyes',()=>{
  assert.match(surface,/eyes:\{active:true,x,y,rx:10,ry:3\.5\}/);
  assert.ok(surface.includes("point(bx, by, main, '#eaf5ff', 0.96 * a)"));
  assert.ok(surface.includes("point(sx, sy, core, '#f6fcff', 0.96 * a)"));
  assert.ok(surface.includes('const n = p.depth > 0.52 ? 3 : 2;'));
  assert.ok(!surface.includes('sideCurrent'));
  assert.ok(surface.includes('sweepRoundedRect(ax, z, bx, Z, geom.occluders[k], 0.9, true)'));
  assert.ok(surface.includes('sweepRoundedRect(x0, start, endProbeX, endProbeY, geom.occluders[k], 0.55, true)'));
  assert.ok(!surface.includes('Windward side wall'));
  assert.ok(!surface.includes('Windward vertical wall'));
  assert.ok(surface.includes('function carryWeatherPhase('));
  assert.ok(surface.includes('fade=canvas.animate([{opacity:0},{opacity:1}],{duration:180,easing:\'cubic-bezier(.22,.7,.18,1)\'})'));
});

test('all top controls share one arc slot and the wide fullscreen action',()=>{
  for(const token of ['--arc-top: 16px','--arc-size: 44px','--arc-icon: 21px','--arc-inline: clamp(30px, 8.5%, 36px)']){
    assert.ok(css.includes(token),token);
  }
  assert.match(css,/#bar #seamFiles \{ left: var\(--arc-inline\); \}/);
  assert.match(css,/#bar #seamKeys \{ right: var\(--arc-inline\); \}/);
  assert.match(css,/\.window-find \{[^}]*top: var\(--arc-top\);[^}]*right: var\(--arc-inline\)/);
  assert.match(css,/\.overlay-sheet > \.sh-head:not\(\.sr-only\) > \.icon-button\[data-back\] \{[^}]*top: var\(--arc-top\);[^}]*left: var\(--arc-inline\)/);
  assert.match(css,/#bar #fullscreenEnter \{\s*display: inline-grid;/);
  assert.doesNotMatch(viewport,/immersive'\)\|\|!isHorizontalSplit\(deck\)/);
  assert.equal(html.match(/id="fullscreenEnter"/g)?.length,1);
});

test('search lives in the island and never competes with a notification',()=>{
  const island=html.slice(html.indexOf('<div id="island">'),html.indexOf('<button id="dynamicPill"'));
  assert.ok(island.includes('id="searchCapsule"')&&island.includes('id="windowSearch"'),island);
  assert.equal(html.match(/id="windowSearch"/g)?.length,1);
  assert.match(css,/#island\.is-search #searchCapsule \{/);
  assert.ok(island.indexOf('id="islandShape"')<island.indexOf('id="searchCapsule"'));
  assert.doesNotMatch(css,/#island\.is-search #islandShape,/);
  assert.match(surface,/island\.classList\.toggle\('is-search',open\)/);
  assert.match(surface,/island\.addEventListener\('searchchange',position\)/);
  assert.ok(!surface.includes('searchPanel.inert'));
});

test('hover feedback is isolated to hover-capable desktops',()=>{
  const source=css;
  let stack=[],i=0;
  while(i<source.length){
    const open=source.indexOf('{',i),close=source.indexOf('}',i);
    if(open<0&&close<0)break;
    if(open>=0&&(close<0||open<close)){
      const prelude=source.slice(i,open).replace(/\/\*[\s\S]*?\*\//g,'').trim();
      stack.push(prelude.startsWith('@media')?prelude:null);
      if(prelude.includes(':hover')){
        assert.ok(stack.some(v=>v?.includes('(hover: hover) and (pointer: fine)')),'hover outside media: '+prelude);
      }
      i=open+1;
    }else{
      stack.pop();i=close+1;
    }
  }
  assert.match(source,/@media \(hover: hover\) and \(pointer: fine\) *\{/);
  assert.match(source,/#overlaySheet \.settings-row:enabled:hover/);
});

test('landscape picker uses screen coordinates and the same vertical grip as portrait',()=>{
  assert.match(surface,/app:local\(app\),frame:local\(frame\)/);
  assert.doesNotMatch(surface,/ctx\.transform\(0,-1,1,0|dy:-e\.dx/);
  assert.match(hand,/wide&&mode!=='picker'/);
});

test('zoomed viewport keeps a central deadzone with smooth lead and damping',()=>{
  assert.match(viewport,/const safeX=box\.width\*\.225,safeY=box\.height\*\.225/);
  assert.match(viewport,/const leadX=excessX&&Math\.sign\(vx\)===Math\.sign\(excessX\)/);
  assert.match(viewport,/function followStep\(now\)/);
  assert.match(viewport,/const k=1-Math\.exp\(-dt\/52\)/);
  assert.match(viewport,/if\(!excessX&&!excessY\)\{\s*stopFollow\(\);\s*return drawPointer\(\);/);
});

test('pairing starts the camera automatically and has a visible retry',()=>{
  assert.match(surface,/sheet\.addEventListener\('sheetopen',\(\)=>\{/);
  assert.match(surface,/state\('scanning'\)/);
  assert.match(surface,/state\('fallback'\)/);
  assert.ok(!/扫描电脑端「远程连接」中的二维码，或粘贴配对链接。/.test(html));
  assert.match(css,/#scanFallback \{[^}]*place-items: center/);
  assert.match(css,/\.scan-form \.btn-brand \{[^}]*background: var\(--accent\)/);
  assert.ok(!html.includes('pair-code')&&!html.includes('pairPin'));
});

test('sheet drag keeps rounded corners during the gesture',()=>{
  assert.ok(!css.includes('#sheetStack:has([data-dragging]) .overlay-sheet'));
  assert.match(viewport,/if\(parent\|\|axis==='X'\)clipSheets/);
  assert.match(css,/\.overlay-sheet > \.sh-handle \{\s*position: absolute;/);
});

test('drag glide accelerates over 24px, stops at center and mirrors all edges',()=>{
  const fn=viewport.slice(viewport.indexOf('export function edgeSpeed'),viewport.indexOf('export function viewport('));
  const speed=Function(fn.replace('export ','')+';return edgeSpeed')();
  for(const size of [164,390]){
    for(let i=0;i<24;i++){
      assert.equal(speed(i,size),-speed(size-i,size));
      assert.ok(Math.abs(speed(i,size))>Math.abs(speed(i+1,size)));
    }
    assert.equal(speed(-2,size),-1);
    assert.equal(speed(size+2,size),1);
    assert.equal(Math.abs(speed(24,size)),0);
    assert.equal(speed(size/2,size),0);
  }
});

test('aurora world coordinates do not follow the moving sheet',()=>{
  const beams=surface.slice(surface.indexOf('function drawAurora('),surface.indexOf('// Keep subtle quiet darkness'));
  assert.match(beams,/const \{ w, h \} = geom/);
  assert.ok(beams.includes('ctx.drawImage(st.layer, 0, 0, w, h)'));
  assert.doesNotMatch(beams,/geom\.(lower|upper)|clearAir/);
});

test('far particles cover the hidden area and do not move with a window',()=>{
  const geometry=surface.slice(surface.indexOf('const FAR_SHARE'),surface.indexOf('export function createSkyEngine'));
  const builders=surface.slice(surface.indexOf('  function buildSnow'),surface.indexOf('  function stepPetals'));
  const build=runInNewContext(geometry+`
    (top)=>{
      const seed=619;
      const geom=buildGeometry({width:390,height:844,
        upper:{active:true,x:60,y:22,w:270,h:350,r:5},
        lower:{active:true,x:0,y:top,w:390,h:844-top,radii:[68,68,0,0]}});
      ${builders}
      const {list}=buildFireflies();
      return [buildSnow(), buildRain(), buildPetals(),
        {far:list.filter(f=>!f.isNear),near:list.filter(f=>f.isNear)}];
    }`,{Path2D:class{rect(){} moveTo(){} lineTo(){} arcTo(){} closePath(){} arc(){} quadraticCurveTo(){}}});
  const before=build(420),after=build(690);
  before.forEach(({far,near},i)=>{
    const fraction=far.length/(far.length+near.length);
    assert.ok(fraction>=.55&&fraction<=.65);
    assert.deepEqual(far,after[i].far);
    assert.ok(far.some(p=>p.x>60&&p.x<330&&p.y>22&&p.y<372));
    assert.ok(far.some(p=>p.x<390&&p.y>480&&p.y<690));
  });
});

test('weather near particles keep their identity when the viewport height changes',()=>{
  const geometry=surface.slice(surface.indexOf('const FAR_SHARE'),surface.indexOf('export function createSkyEngine'));
  const builders=surface.slice(surface.indexOf('  function buildSnow'),surface.indexOf('  function stepPetals'));
  const build=runInNewContext(geometry+`(height)=>{
    const seed=619;
    const geom=buildGeometry({width:390,height,
      upper:{active:true,x:60,y:22,w:270,h:350,r:5},
      lower:{active:true,x:0,y:Math.min(height-40,640),w:390,h:Math.max(40,height-640),radii:[68,68,0,0]}});
    ${builders}
    return {snow:buildSnow(),rain:buildRain()};
  }`,{Path2D:class{rect(){} moveTo(){} lineTo(){} arcTo(){} closePath(){} arc(){} quadraticCurveTo(){}}});
  const before=build(844),after=build(805);
  for(const mode of ['snow','rain']){
    const a=before[mode],b=after[mode];
    assert.notEqual(a.far.length,b.far.length,`${mode} needs a different far count`);
    assert.ok(a.near.length>b.near.length,`${mode} needs a different near count`);
    const first=a.near[0],next=b.near[0];
    for(const key of ['start','v','depth'])assert.equal(next[key],first[key]);
    if(mode==='snow'){
      for(const key of ['phase','diam','crystal'])assert.equal(next[key],first[key]);
    }else{
      for(const key of ['wSlope','tailIdx'])assert.equal(next[key],first[key]);
    }
  }
});

test('some near weather starts behind the upper window and lands below it',()=>{
  const geometry=surface.slice(surface.indexOf('const FAR_SHARE'),surface.indexOf('export function createSkyEngine'));
  const builders=surface.slice(surface.indexOf('  function buildSnow'),surface.indexOf('  function stepPetals'));
  const build=runInNewContext(geometry+`()=>{
    const seed=619;
    const geom=buildGeometry({width:390,height:844,
      upper:{active:true,x:60,y:22,w:270,h:350,r:12},
      lower:{active:true,x:0,y:420,w:390,h:424,radii:[68,68,0,0]}});
    ${builders}
    return {snow:buildSnow(),rain:buildRain()};
  }`,{Path2D:class{rect(){} moveTo(){} lineTo(){} arcTo(){} closePath(){} arc(){} quadraticCurveTo(){}}});
  const states=build();
  for(const mode of ['snow','rain']){
    const near=states[mode].near;
    const seamBorn=near.filter(p=>p.start===372-(mode==='snow'?6:2));
    assert.ok(seamBorn.length>0,`${mode} needs particles behind the upper window`);
    assert.ok(seamBorn.some(p=>p.hit&&p.hit.which==='lower'),`${mode} must land on the lower sheet`);
    for(const p of seamBorn){
      const x=p.px(p.start);
      assert.ok(x>=66-1e-9&&x<=324+1e-9,`${mode} spawn x=${x} must stay inside the rounded window`);
    }
    assert.ok(near.some(p=>p.start<0),`${mode} keeps its screen-edge source`);
  }
});

test('the single meteor runs along the seam axis with the same down-left tilt',()=>{
  const helper=surface.slice(surface.indexOf('  function meteorSeamPath'),surface.indexOf('  function drawMeteors'));
  const pathFor=runInNewContext('(geom=>{const {sin,cos,PI}=Math;'+helper+';return meteorSeamPath();})');
  const portrait=pathFor({wide:false,w:390,h:844,
    upper:{x:24,y:60,w:342,h:400},lower:{x:0,y:520,w:390,h:324}});
  assert.ok(Math.abs(portrait.x+portrait.dx/2-195)<1e-9);
  assert.ok(Math.abs(portrait.y+portrait.dy/2-490)<1e-9);
  assert.ok(portrait.dx<0&&portrait.dy>0);
  assert.ok(Math.abs(Math.atan2(portrait.dy,-portrait.dx)*180/Math.PI-15)<1e-9);
  const landscape=pathFor({wide:true,w:844,h:390,
    upper:{x:20,y:40,w:400,h:310},lower:{x:480,y:0,w:364,h:390}});
  assert.ok(Math.abs(landscape.x+landscape.dx/2-450)<1e-9);
  assert.ok(Math.abs(landscape.y+landscape.dy/2-195)<1e-9);
  assert.ok(landscape.dx<0&&landscape.dy>0);
  assert.ok(Math.abs(Math.atan2(-landscape.dx,landscape.dy)*180/Math.PI-15)<1e-9);
  const draw=surface.slice(surface.indexOf('  function drawMeteors'),surface.indexOf('  // 2. SNOW'));
  assert.ok(!draw.includes('flip')&&!draw.includes('tracks'));
  assert.equal((draw.match(/ctx\.quadraticCurveTo/g)||[]).length,1);
});

test('remaining gap effects ignore lateral window faces and the notify hint is gone',()=>{
  const fireflies=surface.slice(surface.indexOf('  function buildFireflies'),surface.indexOf('// 5. PETALS'));
  assert.ok(surface.includes('function landingSDF('));
  assert.ok(!fireflies.includes('worldSDF('));
  assert.ok(fireflies.includes('p.ny < -LANDING_NORMAL'));
  assert.ok(surface.includes('sweepRoundedRect(p.x, p.y, nxPos, nyPos, geom.occluders[k], 1.4, true)'));
  assert.ok(surface.includes('p.ny > -LANDING_NORMAL || (abs(p.nx) > 0.86 && p.stateAge > 0.35)'));
  assert.ok(night.includes('const upFacing = v => v.m < -0.08'));
  assert.ok(night.includes('if(!upFacing(p))continue'));
  assert.ok(night.includes('if(!upFacing(q))continue'));
  assert.ok(night.includes('if(b&&!upFacing(o))continue'));
  assert.ok(!html.includes('notifyHint'));
  assert.ok(!css.includes('#notifyHint'));
  assert.ok(!mobileWindow.includes('notifyHint'));
  assert.ok(mobileWindow.includes("notifyNotice('浏览器未允许通知，请在网站设置中开启')"));
  assert.ok(mobileWindow.includes('announcePill({text,priority:3})'));
  assert.ok(surface.includes('(entry.priority??islandPriorities[entry.kind])'));
  const nebula=surface.slice(surface.indexOf('  function drawNebula'),surface.indexOf('  // Lifecycle'));
  assert.ok(!nebula.includes('worldSDF('));
});

test('landing queries choose the nearest upward rim across both windows',()=>{
  const shapes=surface.slice(surface.indexOf('function normRadii'),surface.indexOf('/**\n * Query signed distance'));
  const landing=surface.slice(surface.indexOf('  function landingSDF('),surface.indexOf('  function buildFireflies'));
  const result=runInNewContext(`
    const LANDING_NORMAL=0.08;
    const {max,min,abs,hypot}=Math;
    ${shapes}
    const geom={occluders:[
      {id:'upper',x:0,y:-100,w:300,h:101,r:0},
      {id:'lower',x:0,y:20,w:300,h:200,r:0},
    ]};
    ${landing}
    ({seam:landingSDF(150,6),side:landingSDF(-4,100)});
  `);
  assert.equal(result.seam.which,'lower');
  assert.ok(Math.abs(result.seam.dist-14)<1e-9);
  assert.ok(result.seam.ny < -0.99);
  assert.equal(result.side,null);
});

test('buffer marks keep the ambience behind them and history names wrap before the two-line clamp',()=>{
  assert.ok(css.includes('#stage:has(#hint:not([hidden])) {background:transparent}'));
  assert.ok(!css.includes('.file-entry:has(button[aria-label^="删除"]) .thumb'));
  assert.ok(css.includes('width: 40px; height: 40px; aspect-ratio: 1;'));
  assert.ok(keyboard.includes('name.textContent=item.name;'));
  assert.ok(!keyboard.includes('item.name.length>35'));
});
