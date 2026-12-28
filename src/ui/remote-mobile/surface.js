import {createCharacter,updateCharacter,sampleCharacter,drawHand,mouthCurve,eyePair,pickerGrip} from './hand-rig.js?v=__NXV__';
import {icon} from './icons.js?v=__NXV__';
import {el,button} from './control.js?v=__NXV__';

const visibility=new WeakMap(),feedback=new Map();
// Keep the listener's MediaQueryList separate from animation-frame reads.
// A synchronous matches read can consume a pending change in Chromium.
const motionQuery=globalThis.matchMedia?.('(prefers-reduced-motion: reduce)');
const motionState=globalThis.matchMedia?.('(prefers-reduced-motion: reduce)');
const reducedMotion=motionQuery&&{
  get matches(){return motionState.matches},
  addEventListener:motionQuery.addEventListener.bind(motionQuery)
};
reducedMotion?.addEventListener('change',()=>{
  if(reducedMotion.matches)for(const animation of feedback.values())animation.cancel();
});

export function presence(node,shown){
  if((visibility.get(node)?.shown??false)===shown)return;
  const state={shown};
  visibility.set(node,state);
  if(shown)node.hidden=false;
  node.classList.toggle('is-shown',shown);
  node.inert=!shown;
  if(shown)return;
  const transitions=node.getAnimations().filter(a=>['transform','opacity'].includes(a.transitionProperty));
  const hide=()=>{if(visibility.get(node)===state)node.hidden=true};
  if(!transitions.length)hide();
  else Promise.allSettled(transitions.map(animation=>animation.finished)).then(hide);
}

// Unit mass, semi-implicit integration at 240 Hz. Sample all layers
// from the same curve so compositor timing cannot separate them.
export function spring(from,to,velocity,duration,k=420,c=38){
  const samples=[from],steps=Math.ceil(duration*.24),dt=duration/steps/1000;
  let x=from,v=velocity;
  for(let i=1;i<steps;i++){
    v+=(k*(to-x)-c*v)*dt;
    x+=v*dt;
    if(i%3===0)samples.push(x);
  }
  samples.push(to);
  return samples;
}

export function motion(node,frames,duration,ease='--ease-standard'){
  feedback.get(node)?.cancel();
  if(reducedMotion?.matches)return;
  const tokens=getComputedStyle(document.documentElement);
  const animation=node.animate(frames,typeof duration==='object'?duration:{
    duration:parseFloat(getComputedStyle(node).getPropertyValue(duration)||tokens.getPropertyValue(duration)),
    easing:tokens.getPropertyValue(ease).trim(),
  });
  feedback.set(node,animation);
  const clear=()=>{if(feedback.get(node)===animation)feedback.delete(node)};
  animation.finished.then(clear,clear);
}

const islandPriorities={status:0,host:1,connection:2};
// One clock per remote surface. The media layer subscribes to numbered
// release signals. It alone decides which stream is allowed to become visible.
const characters=new WeakMap();
export function character(screen){
  if(characters.has(screen))return characters.get(screen);
  const canvas=screen.querySelector('#characterHands'),ctx=canvas.getContext('2d');
  const jobs=new Set(),reads=new Set(),pending=new Set();
  let state=createCharacter(performance.now(),{invalid:true,reduced:reducedMotion.matches},Math.random());
  let raf=0,timer,dirty=true,running=false,regions=[],face,transfer,theme=false,geometry=0;
  const request=()=>{
    if(!raf&&!running&&!state.context.hidden)raf=requestAnimationFrame(frame);
  };
  function queue(fn,read=false){
    (read?reads:jobs).add(fn);request();
    return fn;
  }
  function drop(fn){jobs.delete(fn);reads.delete(fn)}
  function clear(){
    for(const box of regions)ctx.clearRect(...box);
    regions=[];
  }
  function hide(){
    if(canvas.hidden)return;
    clear();canvas.hidden=true;
  }
  function paint(pose){
    if(!pose.hands.length)return hide();
    const {width,height,radius}=state.context,dpr=devicePixelRatio||1;
    const w=Math.round(width*dpr),h=Math.round(height*dpr);
    if(canvas.width!==w||canvas.height!==h){
      canvas.width=w;canvas.height=h;
      ctx.setTransform(dpr,0,0,dpr,0,0);
      regions=[];
    }else clear();
    canvas.hidden=false;
    const options={width,radius:transfer?.radius??radius,dark:theme};
    for(const hand of pose.hands){
      if(hand.opacity<=0||hand.y<hand.clip-4)continue;
      // Cover the full bent forearm, its two joins and the shadow.
      const extent=Math.ceil(Math.abs(hand.rootX-hand.x)+hand.size*1.5+Math.abs(hand.y-hand.clip)*Math.abs(Math.tan(hand.angle*Math.PI/180))+12);
      regions.push([Math.floor(hand.x)-extent,Math.floor(hand.clip)-4,extent*2+2,
        Math.ceil(hand.y-hand.clip+hand.size+18)]);
      drawHand(ctx,hand,options);
    }
  }
  function send(event,now=performance.now()){
    const old=state;
    state=updateCharacter(state,event,now,Math.random());
    if(state===old)return;
    if(old.serial!==state.serial){
      clearTimeout(timer);hide();
      if(transfer&&transfer.serial===old.serial){
        const previous=transfer;transfer=null;
        previous.end(state.context);
      }
      face?.reset();
    }
    dirty=true;
    if(state.context.hidden){cancelAnimationFrame(raf);raf=0}
    else request();
    if(event.type==='select')return state.serial!==old.serial&&state.action?.o?state.serial:null;
    if(state.mode===event.type)return state.serial;
  }
  function patch(patch,reset=false){
    if(reset||Object.keys(patch).some(key=>patch[key]!==state.context[key]))send({type:'context',patch,reset});
  }
  function cancel(serial){if(serial!=null)send({type:'cancel',serial})}
  function frame(){
    raf=0;running=true;
    const work=[...jobs],measure=[...reads];jobs.clear();reads.clear();
    for(const fn of measure)fn();
    const now=performance.now();
    for(const fn of work)fn(now);
    if(dirty&&!state.context.hidden){
      dirty=false;
      if(now>=state.blinkAt+170&&!state.action&&!state.context.reduced&&state.mode!=='subpage_hidden')
        state=updateCharacter(state,{type:'tick'},now,Math.random());
      const pose=sampleCharacter(state,now);
      if(face?.render(pose))dirty=true;
      paint(pose);
      if(transfer?.serial===pose.serial)transfer.render(pose);
      if(state.serial===pose.serial){
        if(pose.done)cancel(pose.serial);
        else if(pose.animate)dirty=true;
        else if(Number.isFinite(pose.wakeAt)){
          clearTimeout(timer);
          timer=setTimeout(()=>{dirty=true;request()},Math.max(1,pose.wakeAt-now));
        }
      }
    }
    running=false;
    if(jobs.size||reads.size||dirty)request();
  }
  function invalidate(){
    patch({layoutKey:++geometry,invalid:true});
    face?.measure();
  }
  function visibility(hidden){
    if(hidden){patch({hidden:true});face?.hide()}
    else{patch({hidden:false,invalid:true});face?.measure()}
  }
  document.addEventListener('visibilitychange',()=>visibility(document.hidden));
  addEventListener('pagehide',()=>visibility(true));
  addEventListener('pageshow',()=>{if(state.context.hidden)visibility(document.hidden)});
  for(const event of ['resize','orientationchange'])addEventListener(event,invalidate);
  window.visualViewport?.addEventListener('resize',invalidate);
  reducedMotion.addEventListener('change',()=>{patch({reduced:reducedMotion.matches});face?.measure()});
  function appearance(){
    theme=document.documentElement.dataset.appearance==='dark';
    dirty=true;request();
  }
  new MutationObserver(appearance).observe(document.documentElement,{attributeFilter:['data-appearance']});
  appearance();
  const api={queue,drop,send,patch,cancel,
    redraw(){dirty=true;request()},
    react(name){face?.react(name)},
    get layoutKey(){return geometry},
    get context(){return state.context},
    get mode(){return state.mode},
    mount(view){face=view;face.measure()},
    select(event,owner){
      const serial=send(event);
      if(serial!=null)transfer={...owner,serial};
      return serial;
    },
    recovery(source,waiting,success=true){
      if(waiting)pending.add(source);
      else if(!pending.delete(source))return;
      patch({reconnecting:pending.size>0});
      if(!pending.size&&success)send({type:'recovered'});
    }
  };
  characters.set(screen,api);
  return api;
}

export function announcePill(entry){
  if(!entry.text?.trim()||$('#screen').hidden||(document.hidden&&!entry.persistent&&entry.kind!=='host'))return false;
  $('#island').dispatchEvent(new CustomEvent('pillannounce',{detail:entry}));
  return true;
}

export function clearPill(key,text){
  $('#island').dispatchEvent(new CustomEvent('pillclear',{detail:{key,text}}));
}

export function iconEdge(encoded){
  try{
    const bytes=Uint8Array.from(atob(encoded.slice(0,44)),c=>c.charCodeAt(0));
    const h=new DataView(bytes.buffer);
    if(bytes.length<33||h.getUint32(0)!==0x89504e47||h.getUint32(4)!==0x0d0a1a0a||
      h.getUint32(8)!==13||h.getUint32(12)!==0x49484452)return 0;
    const width=h.getUint32(16);
    return width===h.getUint32(20)?width:0;
  }catch{return 0}
}
async function decodeIcon(encoded,small=false){
  const bytes=Uint8Array.from(atob(encoded),c=>c.charCodeAt(0));
  const edge=iconEdge(encoded);
  if(edge>(small?512:256)||edge<(small?1:24)||(!small&&edge!==24&&edge<32))return;
  const data=new Blob([bytes],{type:'image/png'});
  let image,uri;
  try{
    if(typeof createImageBitmap==='function'){
      try{image=await createImageBitmap(data)}catch{}
    }
    if(!image){
      image=new Image();
      image.src=uri=URL.createObjectURL(data);
      await image.decode();
    }
    if(image.width!==edge||image.height!==edge)return;
    const canvas=document.createElement('canvas');
    canvas.width=canvas.height=edge;
    const ctx=canvas.getContext('2d');
    ctx.drawImage(image,0,0);
    // Detect low-contrast silhouettes once, at the source resolution.
    // Leave the application's RGB and alpha untouched on either theme.
    const pixels=ctx.getImageData(0,0,edge,edge).data;
    let covered=0,pale=0,ink=0;
    for(let i=0;i<pixels.length;i+=4){
      const a=pixels[i+3];
      covered+=a;
      if(Math.min(pixels[i],pixels[i+1],pixels[i+2])>190)pale+=a;
      if(Math.max(pixels[i],pixels[i+1],pixels[i+2])<88)ink+=a;
    }
    if(!covered)return;
    const contrast=covered>=edge*edge*128?'':pale>covered*.8?'pale':ink>covered*.8?'ink':'';
    return {canvas,contrast};
  }finally{
    image?.close?.();
    if(uri)URL.revokeObjectURL(uri);
  }
}

function appArtwork(name,url,className,fallback){
  const badge=el(className,Array.from(name.trim())[0]?.toUpperCase()||'·','span');
  badge.setAttribute('aria-hidden','true');
  const prefix='data:image/png;base64,';
  async function load(){
    let image;
    if(typeof url==='string'&&url.length<=100000&&url.startsWith(prefix+'iVBORw0KGgo'))
      image=await decodeIcon(url.slice(prefix.length),true).catch(()=>null);
    image??=await fallback?.();
    if(!image)return;
    badge.classList.add('has-artwork');
    if(image.contrast)badge.classList.add(image.contrast);
    const canvas=image.canvas.cloneNode();
    canvas.getContext('2d').drawImage(image.canvas,0,0);
    badge.replaceChildren(canvas);
  }
  load();
  return badge;
}

function dynamicPill(actor){
  const island=$('#island'),pill=$('#dynamicPill'),shape=$('#islandShape'),status=$('#pillStatus');
  const bar=$('#bar'),split=$('#split'),screen=$('#screen');
  const tray=$('#filmstripTray'),home=$('#windowHome'),pad=$('#trackpad');
  const editor=$('#kbdSheet'),stageNode=$('#stage');
  const composing=()=>editor.matches(':not([inert]),[data-folding]')&&!screen.matches('.landing,:fullscreen,.immersive');
  const entries=new Map();
  const tucked={transform:'translateY(14px) scale(.18,.42)',opacity:0};
  const afloat={transform:'none',opacity:1};
  const seamTip={transform:'translate(var(--seam-offset),-6px) scale(.09,.35)',opacity:0};
  let current,timer,press,morph,contentMotion,reveal,fit,peelMotion,peelLeft=false;

  function position(){actor.queue(place,true)}
  function place(entering=false){
    if(island.classList.contains('is-search')){
      const page=screen.getBoundingClientRect();
      const surface=tray.classList.contains('is-shown')?tray:home;
      const bounds=surface.getBoundingClientRect();
      const safeTop=parseFloat(getComputedStyle(screen).getPropertyValue('--safe-top'))||0;
      const center=bounds.left+bounds.width/2;
      const slotTop=Math.max(safeTop+8,bounds.top-page.top+16);
      island.style.setProperty('--island-x',center-page.left+'px');
      island.style.setProperty('--island-y',slotTop+'px');
      island.style.setProperty('--island-max',Math.max(0,Math.min(330,bounds.width-48))+'px');
      return;
    }
    // The aspect-ratio transition translates the bar without a resize event.
    if(!current&&!island.hasAttribute('data-folding'))return;
    if(bar.getAnimations().some(a=>a.playState==='running'))position();
    const page=screen.getBoundingClientRect(),grip=split.getBoundingClientRect();
    const landing=screen.classList.contains('landing');
    const sheet=screen.querySelector('.overlay-sheet.is-shown:not([inert]):not(#filmstripTray)');
    const surface=landing?home:isHorizontalSplit($('#work'))?pad:
      tray.classList.contains('is-shown')?tray:bar;
    const bounds=screen.matches(':fullscreen,.immersive')?page:surface.getBoundingClientRect();
    const width=bounds.width||page.width;
    const wide=surface===pad&&bounds!==page;
    const writing=composing();

    const safeTop=parseFloat(getComputedStyle(screen).getPropertyValue('--safe-top'))||0;
    island.toggleAttribute('data-peel',writing);
    const peelSide=writing&&isHorizontalSplit($('#work'));
    island.toggleAttribute('data-peel-left',peelSide);
    if(peelSide&&!peelLeft&&!entering&&current&&!reducedMotion.matches){
      peelMotion=island.animate([
        seamTip,
        {transform:'translateX(-3px) scale(1.015,1.02)',opacity:1,offset:.72},
        {transform:'none',opacity:1}
      ],{duration:300,easing:'cubic-bezier(.22,.78,.26,1)'});
    }
    peelLeft=peelSide;
    if(!writing)delete island.dataset.compact;
    if(writing){
      if(island.hasAttribute('data-peel-left')){
        const stageRect=stageNode.getBoundingClientRect();
        const center=stageRect.left+stageRect.width/2;
        island.style.setProperty('--seam-offset',(grip.left+grip.width/2-center)+'px');
        island.style.setProperty('--island-x',(center-page.left)+'px');
        island.style.setProperty('--island-y',(safeTop+10)+'px');
        island.style.setProperty('--island-max',Math.max(0,Math.min(292,stageRect.width-32))+'px');
        return;
      }
      // Use the stationary layout edge, not the editor's animated scale.
      const rim=bar.getBoundingClientRect(),top=rim.top-page.top;
      const bottom=wide?top+40:top-14;
      island.toggleAttribute('data-compact',wide||bottom-safeTop<68);
      const center=editor.offsetParent.getBoundingClientRect().left+editor.offsetLeft+editor.offsetWidth/2;
      island.style.setProperty('--island-x',center-page.left+'px');
      island.style.setProperty('--island-y',bottom+'px');
      island.style.setProperty('--island-max',Math.max(0,Math.min(292,rim.width-40))+'px');
      return;
    }
    if(sheet){
      const rim=sheet.getBoundingClientRect();
      island.style.setProperty('--island-x',rim.left+rim.width/2-page.left+'px');
      island.style.setProperty('--island-y',Math.max(safeTop+8,rim.top-page.top-12)+'px');
      island.style.setProperty('--island-max',Math.min(292,rim.width-64)+'px');
      return;
    }
    const center=bounds.width?bounds.left+width/2:page.left+width/2;
    // Keep status and recovery text clear of both the caret and the eyes.
    const y=landing?$('#homeGrip').getBoundingClientRect().top+5:grip.height&&!wide?grip.top+grip.height/2-2:wide?$('#bar').getBoundingClientRect().top+8:bounds.top+12;
    island.style.setProperty('--island-x',center-page.left+'px');
    const top=bounds===page?safeTop+8:Math.max(safeTop+8,Math.min(y-page.top,page.height-84));
    island.style.setProperty('--island-y',top+'px');
    island.style.setProperty('--island-max',Math.max(0,Math.min(292,width-(wide?88:56)))+'px');
  }
  const rest={width:'23px',height:'5px',borderRadius:'999px'};
  const outline=(width,height,radius)=>({width:width+'px',height:height+'px',borderRadius:radius});
  function fold(initial,accepted){
    const body=pill.querySelector('.pill-body');
    if(!body)return;
    // Keep the departing text inside the shrinking outline. The live button
    // stops taking input immediately and the picked icon moves independently.
    const bounds=pill.getBoundingClientRect(),ghost=body.cloneNode(true);
    if(accepted)ghost.querySelector('.pill-icon')?.style.setProperty('visibility','hidden');
    const canvas=body.querySelector('canvas');
    if(canvas&&!accepted)ghost.querySelector('canvas').getContext('2d').drawImage(canvas,0,0);
    ghost.setAttribute('aria-hidden','true');
    Object.assign(ghost.style,{width:bounds.width+'px',height:bounds.height+'px'});
    shape.append(ghost);
    const fade=ghost.animate([{opacity:getComputedStyle(pill).opacity,transform:'none',filter:'blur(0)'},
      {opacity:0,transform:'translateY(-4px) scale(.83)',filter:'blur(3px)'}],
      {duration:90,easing:'ease-out',fill:'both'});
    fade.finished.then(()=>ghost.remove(),()=>ghost.remove());
    island.toggleAttribute('data-folding',true);
    const closing=morph=shape.animate([
      {...initial,easing:'cubic-bezier(.34,.04,.62,1)'},
      {...outline(49,8,'8px'),offset:.45,easing:'cubic-bezier(.22,1,.36,1)'},
      rest
    ],{duration:260,fill:'both'});
    closing.finished.then(()=>{
      if(morph!==closing)return;
      island.removeAttribute('data-folding');
      closing.cancel();
      actor.patch({pill:false});
    },()=>{});
  }
  function present(accepted=false){
    const writing=composing(),all=[...entries.values()];
    const highest=items=>items.reduce((top,entry)=>
      !top||islandPriorities[entry.kind]>=islandPriorities[top.kind]?entry:top,null);
    const next=highest(all);
    status.textContent=next?.text||'';
    if(next===current)return;
    const old=shape.getBoundingClientRect(),previous=current;
    const initial=outline(old.width,old.height,getComputedStyle(shape).borderRadius);
    current=next;press=null;
    clearTimeout(timer);
    shape.querySelector('.pill-body')?.remove();
    island.removeAttribute('data-folding');
    pill.querySelector('#resumeInput,#focusZoom,#secondaryHint')?.removeAttribute('id');
    morph?.cancel();peelMotion?.cancel();
    if(!next){
      if(writing&&previous&&!reducedMotion.matches&&!document.hidden){
        if(accepted)pill.querySelector('.pill-icon')?.style.setProperty('visibility','hidden');
        pill.inert=true;
        const tuckedAway=island.hasAttribute('data-peel-left')
          ?seamTip:tucked;
        const exit=peelMotion=island.animate([afloat,tuckedAway],{duration:240,easing:'cubic-bezier(.5,0,.72,.25)',fill:'forwards'});
        exit.finished.then(()=>{
          if(exit!==peelMotion)return;
          pill.hidden=true;exit.cancel();actor.patch({pill:false});
          delete island.dataset.peel;delete island.dataset.kind;delete bar.dataset.pillMood;
        },()=>{});
        return;
      }
      delete island.dataset.peel;
      if(document.activeElement===pill&&split.getBoundingClientRect().height)split.focus({preventScroll:true});
      if(previous&&!composing()&&!reducedMotion.matches&&!document.hidden)fold(initial,accepted);
      contentMotion?.cancel();reveal?.cancel();fit?.cancel();
      status.textContent='';
      pill.hidden=true;
      if(!island.hasAttribute('data-folding'))actor.patch({pill:false});
      delete island.dataset.kind;delete bar.dataset.pillMood;
      return;
    }
    contentMotion?.cancel();reveal?.cancel();fit?.cancel();
    actor.patch({pill:true});
    place(true);
    island.dataset.kind=next.kind;
    bar.dispatchEvent(new Event('seamcancel'));
    const rich=next.kind==='host';
    const copy=rich?el('pill-copy'):el('pill-label',next.text,'span');
    if(rich)copy.append(el('pill-app',next.app,'strong'),el('pill-summary',next.text,'span'));
    const body=el(rich?'pill-body rich':'pill-body',null,'span');
    if(next.key==='input-review')copy.id='resumeInput';
    if(next.key==='precision')copy.id='focusZoom';
    if(next.key==='secondary'){copy.id='secondaryHint';copy.classList.add('show')}
    body.append(rich?appArtwork(next.app,next.iconDataUrl,'pill-icon win-icon',next.artwork):icon(next.icon||'info'),copy);
    pill.toggleAttribute('data-deck',rich&&deck.length>1);
    if(rich&&deck.length>1){
      body.append(el('deck-page',(deck.findIndex(e=>e.app===next.app)+1)+'/'+deck.length,'small'));
    }
    const mask=el('pill-mask','','span');
    mask.append(body);
    pill.replaceChildren(mask);
    pill.setAttribute('aria-label',rich?`${next.app}，${next.text}`:next.text);
    status.textContent=pill.getAttribute('aria-label');
    pill.inert=false;
    pill.hidden=false;
    updateHitArea(next);

    const mood=next.feel||(previous?'':'open');
    if(mood==='search'||mood==='lock')bar.dataset.pillMood=mood;
    else delete bar.dataset.pillMood;
    if(rich)actor.send({type:'notify_peel',value:-.75});
    if(!next.persistent)timer=setTimeout(dismiss,rich?5200:2750);
    if(!reducedMotion.matches&&composing()){
      const left=island.hasAttribute('data-peel-left');
      const from=left?seamTip:tucked;
      peelMotion=island.animate([from,
        left?{transform:'translateX(calc(var(--seam-offset)*.45)) scale(.58,1.1)',opacity:.8,offset:.32}
          :{transform:'translateY(7px) scale(.52,1.25)',opacity:.88,offset:.32},
        left?{transform:'translateX(-3px) scale(1.015,1.02)',opacity:1,offset:.72}
          :{transform:'translateY(-1px) scale(1.02,1.035)',opacity:1,offset:.72},afloat],
        {duration:left?390:320,easing:'cubic-bezier(.22,.78,.26,1)'});
    }else if(!reducedMotion.matches){
      pill.style.opacity='0';
      actor.queue(()=>{
        const box=pill.getBoundingClientRect(),radius=getComputedStyle(pill).borderRadius;
        pill.style.removeProperty('opacity');
        if(current!==next||reducedMotion.matches||composing())return;
        // The same top edge and solid ink persist from the 23 × 5 resting bar
        // through expansion, slight overshoot, interruption and return.
        const frames=[
          {...initial,easing:'cubic-bezier(.4,0,.33,1)'},
          {...outline(box.width*1.018,box.height*1.018,rich?'23px':radius),offset:.69,
            easing:'cubic-bezier(.34,0,.28,1)'},
          outline(box.width,box.height,radius)
        ];
        morph=shape.animate(frames,{duration:360});
        // Fit both the icon and copy inside the growing surface throughout the
        // reveal. Keep the full button hit area available on frame one.
        fit=mask.animate(frames.map(({width,height,offset,easing,transform})=>({
          transform:`${transform||'translate(0,0)'} scale(${Math.min(1,parseFloat(width)/box.width,parseFloat(height)/box.height)})`,
          offset,easing
        })),{duration:360});
        const timing={duration:158,delay:86,fill:'backwards',easing:'cubic-bezier(.22,.6,.35,1)'};
        contentMotion=pill.animate([{opacity:0},{opacity:1}],timing);
        reveal=body.animate([
          {transform:'scale(.88) translateY(-2px)',filter:'blur(4px)'},
          {transform:'none',filter:'blur(0)'}
        ],timing);
      },true);
    }
  }
  function updateHitArea(entry){
    const passive=entry.persistent===true&&!entry.onActivate;
    pill.toggleAttribute('data-passive',passive);
    pill.tabIndex=passive?-1:0;
  }
  let deck=[];
  function badge(){
    for(const grip of [split,$('#homeGrip')]){
      if(deck.length)grip.dataset.unread=Math.min(2,deck.length);
      else delete grip.dataset.unread;
    }
  }
  function reopen(index=0){
    if(!deck.length||island.classList.contains('is-search'))return;
    const entry=deck[(index+deck.length)%deck.length];
    entries.set('host',{...entry,key:'host',kind:'host'});
    present();
  }
  island.addEventListener('reopen',()=>reopen());
  island.addEventListener('forget-host',()=>{deck=[];badge();entries.delete('host');present()});
  function consume(){
    deck=deck.filter(e=>e.app!==current.app);badge();
  }
  function dismiss(){
    if(!current)return;
    entries.delete(current.key);
    present();
  }
  screen.addEventListener('pointerdown',event=>{
    if(current?.kind!=='host'||island.contains(event.target)||editor.contains(event.target)||!event.isPrimary)return;
    if(event.target.closest('#split,#homeGrip,#trackpad,#pad')){
      event.preventDefault();event.stopPropagation();
    }
    dismiss();
  },true);
  island.addEventListener('pillannounce',({detail})=>{
    const {kind='status',key=kind}=detail;
    if(kind==='host'){
      deck=[detail,...deck.filter(e=>e.app!==detail.app)].slice(0,5);badge();
      if(document.hidden||split.closest('.split-dragging'))return;
    }
    const last=entries.get(key);
    if(detail.persistent&&last?.text===detail.text&&last.feel===detail.feel){
      last.onActivate=detail.onActivate;
      if(last===current)updateHitArea(last);
      return;
    }
    entries.delete(key);
    // Within a tier only the newest transient needs to be read.
    const pending=[...entries.values()].find(entry=>entry.kind===kind&&!entry.persistent);
    if(pending)entries.delete(pending.key);
    entries.set(key,{...detail,key,kind});
    present();
  });
  island.addEventListener('pillclear',({detail:{key,text}})=>{
    if(!text||entries.get(key)?.text===text){entries.delete(key);present()}
  });
  function accept(event){
    const entry=current;
    for(const a of [reveal,fit])if(a?.playState==='running'||a?.playState==='paused')a.finish();
    if(entry?.kind==='host')consume();
    entry?.onActivate?.(entry.kind==='host'?pill.querySelector('.pill-icon'):event);
    if(current===entry&&entry&&!entry.persistent){
      entries.delete(entry.key);
      present(true);
    }
  }
  pill.onclick=e=>{if(e.detail===0)accept(e)};
  pill.onmousedown=e=>{if(composing())e.preventDefault()};
  pill.onpointerdown=e=>{
    if(e.isPrimary&&e.button===0){
      if(composing())e.preventDefault();
      for(const animation of [morph,contentMotion,reveal,fit]){
        if(!animation||!['running','paused'].includes(animation.playState))continue;
        animation.updatePlaybackRate(3);
        animation.play();
      }
      press={id:e.pointerId,x:e.clientX,y:e.clientY};
      pill.setPointerCapture(e.pointerId);
    }
  };
  pill.onpointermove=e=>{
    if(press?.id!==e.pointerId)return;
    if(press.y-e.clientY<24&&Math.abs(press.x-e.clientX)<24)return;
    if(current?.kind==='host'){
      const index=deck.findIndex(e=>e.app===current.app);
      if(press.y-e.clientY>=24){consume();dismiss()}
      else if(deck.length>1)reopen(index+(e.clientX<press.x?1:-1));
      press=null;return;
    }
    if(current?.key==='input-review')return;
    if(!current?.persistent||screen.matches(':fullscreen,.immersive')||isHorizontalSplit($('#work')))dismiss();
  };
  pill.onpointerup=e=>{
    if(press?.id===e.pointerId&&Math.hypot(e.clientX-press.x,e.clientY-press.y)<10)accept(e);
    press=null;
  };
  pill.onpointercancel=pill.onlostpointercapture=()=>{press=null};
  pill.onkeydown=e=>{
    if(e.key==='Escape'&&current&&!current.persistent){
      e.preventDefault();e.stopPropagation();dismiss();
    }
  };
  reducedMotion.addEventListener('change',()=>{
    if(!reducedMotion.matches)return;
    for(const animation of [morph,peelMotion,contentMotion,reveal,fit,...island.getAnimations({subtree:true})])animation?.cancel();
    island.removeAttribute('data-folding');
    shape.querySelector('.pill-body')?.remove();
    pill.style.removeProperty('opacity');
    if(!current){pill.hidden=true;delete island.dataset.kind;delete island.dataset.peel;delete bar.dataset.pillMood}
    actor.patch({pill:!!current});
  });
  new MutationObserver(()=>{
    if(composing()){
      for(const a of [morph,contentMotion,reveal,fit])a?.cancel();
      island.removeAttribute('data-folding');
      shape.querySelector('.pill-body')?.remove();
      actor.patch({pill:!!current});
    }
    present();position();
  }).observe(editor,{attributeFilter:['inert','data-folding']});
  const resize=window.ResizeObserver&&new ResizeObserver(position);
  for(const node of [screen,bar,split,home,pad,tray,editor,$('#stage')])resize?.observe(node);
  addEventListener('resize',position);
  bar.addEventListener('seamlayout',position);
  island.addEventListener('searchchange',position);
  for(const name of ['sheetopen','sheetclose','transitionend','animationend'])
    screen.addEventListener(name,e=>{if(e.target.matches('.overlay-sheet'))position()},true);
  new MutationObserver(position).observe(island,{attributeFilter:['class']});
  new MutationObserver(position).observe(screen,{attributeFilter:['class','hidden']});
  new MutationObserver(position).observe(tray,{attributeFilter:['class']});
  document.addEventListener('fullscreenchange',position);
  document.addEventListener('visibilitychange',()=>{
    if(document.hidden){for(const [key,entry] of entries)if(!entry.persistent)entries.delete(key);present()}
  });
}

export function segmentedChoice(group,onChange){
  const options=[...group.querySelectorAll('[role="radio"]')];
  let selected=options.find(option=>option.getAttribute('aria-checked')==='true');
  function set(value){
    selected=options.find(option=>option.dataset.value===value);
    for(const option of options){
      option.setAttribute('aria-checked',String(option===selected));
      option.tabIndex=option===selected?0:-1;
    }
  }
  function choose(option){
    if(option===selected)return;
    set(option.dataset.value);
    onChange(option.dataset.value,option.textContent);
  }
  for(const option of options)option.onclick=()=>choose(option);
  group.addEventListener('keydown',event=>{
    const step={ArrowLeft:-1,ArrowUp:-1,ArrowRight:1,ArrowDown:1}[event.key];
    if(!step)return;
    event.preventDefault();
    const index=options.indexOf(event.target);
    const option=options[(index+step+options.length)%options.length];
    option.focus();
    choose(option);
  });
  return {get value(){return selected.dataset.value},set};
}

export function splitAxis(dx,dy){
  const x=Math.abs(dx),y=Math.abs(dy);
  if(Math.max(x,y)<=8)return null;
  return x>1.3*y?'zoom':y>1.3*x?'resize':null;
}

export function scrubZoom(start,dx){
  return Math.max(1,Math.min(3,start+2*Math.tanh(dx/125)));
}

export function taskActivity({switching,resume}){
  if(switching?.active)return '正在切换账号';
  for(const group of [resume?.latest,resume?.active]){
    if(group?.phase==='resuming')return '正在接续任务';
    if(group?.phase==='queued')return '任务接续排队中';
  }
  return '';
}

export function surface(lens){
  const $=id=>document.getElementById(id);
  const page=$('screen');
  const bar=$('bar');
  let measure;
  function resize(){
    if(measure)return;
    measure=requestAnimationFrame(()=>{
      measure=0;
      const v=window.visualViewport;
      const height=(v?.height||innerHeight)+'px',top=(v?.offsetTop||0)+'px';
      // Follow the system IME once per frame without a second easing curve.
      if(document.body.style.height!==height){
        document.body.style.height=height;
        page.style.setProperty('--visible-height',height);
      }
      if(document.body.style.top!==top){
        document.body.style.top=top;
        page.style.setProperty('--offset',top);
      }
    });
  }
  window.visualViewport?.addEventListener('resize',resize);
  window.visualViewport?.addEventListener('scroll',resize);
  addEventListener('resize',resize);
  document.addEventListener('fullscreenchange',resize);
  resize();

  const split=$('split'),work=$('work'),picture=$('stage'),editor=$('kbdSheet');
  const actor=character(page);
  let bounce;
  const scenery=seamEyes(actor,()=>paint&&drag?.origin,()=>bounce);
  dynamicPill(actor);
  if(window.ResizeObserver)new ResizeObserver(([entry])=>{
    const height=entry.target.offsetHeight;
    if(height)work.style.setProperty('--editor-height',height+'px');
  }).observe(editor,{box:'border-box'});
  const balancedScale=.84;
  let drag,lastTap,scale=1,rebound=[],paint;
  const pad=$('trackpad'),mouth=$('seamMouth');
  function stable(){
    bar.dispatchEvent(new Event('seamlayout'));
  }
  function reset(){
    actor.drop(paint);paint=0;actor.cancel(drag?.serial);
    for(const animation of rebound)animation.cancel();
    rebound=[];bounce=null;
    if(drag?.axis==='zoom')lens.finish();
    drag=null;
    work.classList.remove('split-dragging');
    for(const key of ['--seam-pull','--split-preview-scale','--split-preview-offset'])work.style.removeProperty(key);
    split.style.removeProperty('--bar-stretch');
    stable();
  }
  const interrupt=()=>{if(drag||rebound.length)reset()};
  for(const name of ['blur','orientationchange','resize'])addEventListener(name,interrupt);
  document.addEventListener('visibilitychange',interrupt);
  reducedMotion.addEventListener('change',interrupt);
  const locked=()=>$('island').matches('.is-search,[data-kind]');
  function cancelSplit(){lastTap=null;interrupt()}
  bar.addEventListener('seamcancel',cancelSplit);
  $('island').addEventListener('searchchange',cancelSplit);
  const horizontal=()=>isHorizontalSplit(work);
  const orient=()=>split.setAttribute('aria-orientation',horizontal()?'vertical':'horizontal');
  if(window.ResizeObserver)new ResizeObserver(orient).observe(work);
  else {orient();addEventListener('resize',orient)}
  const clampScale=value=>Math.min(1,Math.max(.55,value));
  function setScale(value,smooth=false){
    scale=clampScale(value);
    work.classList.toggle('split-toggling',smooth);
    work.style.setProperty('--frame-scale',scale);
    split.setAttribute('aria-valuenow',Math.round(scale*100));
  }
  function toggleScale(){
    setScale(scale===1?balancedScale:1,true);
    motion(split,[{'--bar-pulse':1},{'--bar-pulse':.8,offset:.22},
      {'--bar-pulse':1.37,offset:.57},{'--bar-pulse':.94,offset:.82},{'--bar-pulse':1}],'--dur-sheet');
    actor.send({type:'gaze',value:0});
  }
  split.setAttribute('aria-valuemin','55');
  window.nxPullPanel($('homeGrip'),$('windowHome'),$('nx-brand'),
    ()=>$('island').matches('.is-search,[data-kind]'),
    ()=>$('island').dispatchEvent(new Event('reopen')));
  split.oncontextmenu=event=>event.preventDefault();
  split.onpointerdown=event=>{
    if(drag||!event.isPrimary||event.button!==0||locked())return;
    if(event.pointerType==='touch'){
      // Touch adjustment can target the grip from inside the eyes' seam.
      const box=split.getBoundingClientRect();
      if(event.clientX<box.left||event.clientX>box.right||event.clientY<box.top||event.clientY>box.bottom)return;
    }
    const carry=rebound.length?new DOMMatrixReadOnly(getComputedStyle(bar).transform).m42:0;
    interrupt();
    split.setPointerCapture(event.pointerId);
    const wide=horizontal(),rect=picture.getBoundingClientRect(),length=wide?rect.width:rect.height;
    if(work.classList.contains('split-toggling'))
      setScale(Number(getComputedStyle(work).getPropertyValue('--frame-scale'))||scale);
    const limit=Math.max(0,Math.min(72,work.clientHeight*.1,pad.clientHeight-96-length*(1/scale-1)));
    const start=limit?-limit*Math.log(Math.max(.001,1-carry/limit))/.38:0;
    const normal=!page.matches('.landing,:fullscreen,.immersive')&&!work.inert&&editor.inert&&
      !editor.hasAttribute('data-folding')&&!$('island').matches('[data-kind],[data-folding]');
    // A landscape divider already moves horizontally.
    drag={normal,axis:normal&&!wide&&lens.ready?null:'resize',id:event.pointerId,wide,length,limit,start,base:scale,
      x:event.clientX,y:event.clientY,at:event.timeStamp,
      value:scale,pull:carry,offset:0,velocity:0,stretch:0};
    const video=$('plane').getBoundingClientRect(),paper=bar.getBoundingClientRect();
    drag.origin={picture:rect,video,top:paper.top,left:paper.left};
    work.style.setProperty('--seam-pull',carry+'px');
    work.classList.add('split-dragging');
    stable();
  };
  function sample(event){
    const d=drag,dx=event.clientX-d.x,dy=event.clientY-d.y;
    if(!d.axis){
      d.axis=splitAxis(dx,dy);
      if(!d.axis){
        if(Math.hypot(dx,dy)>8)d.slop=true;
        return;
      }
      if(d.axis==='zoom')d.initial=lens.start();
    }
    if(!d.moved&&Math.hypot(dx,dy)<=4)return;
    d.moved=true;lastTap=null;
    if(d.axis==='zoom'){
      lens.set(scrubZoom(d.initial,dx),dx);
      if(!reducedMotion.matches&&['idle','gaze'].includes(actor.mode))actor.send({type:'gaze',value:Math.tanh(dx/150),vertical:0});
      return;
    }
    const travel=(d.wide?dx:dy)+d.start;
    d.value=clampScale(d.base*(1+travel/Math.max(1,d.length)));
    d.stretch=Math.min(1,Math.abs(travel)/72);
    d.offset=d.length*(d.value/d.base-1);
    const over=Math.max(0,travel-d.offset);
    d.expand=d.wide&&over>=56;
    const pull=!d.wide&&d.limit&&!reducedMotion.matches?d.limit*(1-Math.exp(-.38*over/d.limit)):0;
    if(pull!==d.pull){
      d.velocity=(pull-d.pull)*1000/Math.max(1,event.timeStamp-(d.lastAt??d.at));
      d.lastAt=event.timeStamp;
    }
    d.pull=pull;
  }
  function preview(){
    paint=0;
    if(!drag)return;
    drag.serial=actor.send({type:'sheet_drag',value:(drag.offset+drag.pull)/72});
    split.style.setProperty('--bar-stretch',drag.stretch);
    work.style.setProperty('--seam-pull',drag.pull+'px');
    work.style.setProperty('--split-preview-scale',drag.value/scale);
    work.style.setProperty('--split-preview-offset',drag.offset+'px');
    scenery.preview(drag);
  }
  split.onpointermove=event=>{
    if(drag?.id!==event.pointerId)return;
    if(locked())return cancelSplit();
    sample(event);
    if(drag.moved&&drag.axis==='resize'&&!paint)paint=actor.queue(preview);
  };
  split.onpointerup=split.onpointercancel=split.onlostpointercapture=event=>{
    if(drag?.id!==event.pointerId)return;
    if(locked())return cancelSplit();
    if(event.type!=='pointerup'||drag.wide!==horizontal()){lastTap=null;reset();return}
    sample(event);
    const d=drag;
    if(d.axis==='zoom'||(!d.moved&&d.slop)){lastTap=null;reset();return}
    if(d.moved&&d.expand){
      reset();
      work.dispatchEvent(new CustomEvent('expandview',{detail:()=>setScale(d.base)}));
      return;
    }
    if(d.moved)setScale(d.value);
    else if(event.timeStamp-d.at<=280){
      if(d.normal&&!lens.zoomed&&split.dataset.unread){reset();$('island').dispatchEvent(new Event('reopen'));return}
      if(d.normal&&(lens.zoomed||split.dataset.activity)){
        lastTap=null;reset();
        if(lens.zoomed)lens.restore();
        else announcePill({key:'activity',text:split.dataset.activity});
        return;
      }
      const {clientX:x,clientY:y,timeStamp:at,pointerType:type}=event;
      if(lastTap&&type===lastTap.type&&at-lastTap.at<=320&&Math.hypot(x-lastTap.x,y-lastTap.y)<=16){
        lastTap=null;toggleScale();
      }else lastTap={x,y,at,type};
    }else lastTap=null;
    reset();
    if(d.wide||reducedMotion.matches||!d.pull&&!d.moved)return;
    const speed=event.timeStamp-d.lastAt<70?Math.max(-26*d.pull,Math.min(800,d.velocity)):0;
    const samples=Array.from({length:49},(_,i)=>{
      const t=i/120;
      return i===48?0:(d.pull+(speed+26*d.pull)*t)*Math.exp(-26*t);
    });
    if(d.pull){
      const frames=samples.map(y=>({transform:'translate3d(0,'+y+'px,0)'}));
      rebound=[bar,pad].map(node=>node.animate(frames,{duration:400}));
      bounce={drag:d,samples,animation:rebound[0]};
      rebound.push($('seamEyes').animate(samples.map(y=>({translate:'0 '+(-y/2)+'px'})),{duration:400}));
    }
    const pose='scaleX('+((38+18*d.stretch)/23)+') scaleY('+(1.1+.3*d.stretch)+')';
    rebound.push(mouth.animate([{transform:pose},{transform:'none'}],{duration:230,easing:'cubic-bezier(.22,.7,.18,1)'}));
    const run=rebound;
    Promise.allSettled(run.map(a=>a.finished)).then(()=>requestAnimationFrame(()=>{
      if(rebound===run){bounce=null;rebound=[];stable()}
    }));
    stable();
  };
  split.onkeydown=event=>{
    if(locked()||drag){
      if(['Enter',' ','ArrowUp','ArrowDown','ArrowLeft','ArrowRight','Home','End'].includes(event.key))event.preventDefault();
      return;
    }
    if(event.key==='Enter'||event.key===' '){
      event.preventDefault();
      if(!event.repeat){lastTap=null;toggleScale()}
      return;
    }
    const value={ArrowUp:scale-.05,ArrowDown:scale+.05,ArrowLeft:scale-.05,ArrowRight:scale+.05,Home:.55,End:1}[event.key];
    if(value===undefined)return;
    event.preventDefault();lastTap=null;setScale(value);
  };
  return status=>{
    const text=taskActivity(status);
    if(text===(split.dataset.activity||''))return;
    clearPill('activity');
    if(text){
      split.dataset.activity=text;
      announcePill({key:'activity',text,persistent:true});
    }
    else delete split.dataset.activity;
  };
}


const $=s=>document.querySelector(s);
export const viewportOrientation=()=>matchMedia('(min-aspect-ratio: 23/20)').matches?'landscape':'portrait';
export const isHorizontalSplit=work=>getComputedStyle(work).getPropertyValue('--split-horizontal').trim()==='1';

// The moving sheet is a horizontal segment and two quarter circles. Work in
// its local coordinates (rotated in landscape), with the flat edge at y = 0.
export function seamArc(width,r){
  const quarter=Math.PI*r/2,length=2*quarter+width-2*r;
  const height=x=>r-Math.sqrt(Math.max(0,r*r-Math.max(0,r-x,x-width+r)**2));
  function distance(x){
    if(x<r)return r*Math.acos(1-x/r);
    if(x>width-r)return length-r*Math.acos(1-(width-x)/r);
    return quarter+x-r;
  }
  function point(s){
    s=Math.min(length,Math.max(0,s));
    if(s>=quarter&&s<=length-quarter)return {x:s-quarter+r,y:0,angle:0};
    const left=s<quarter,angle=(s-(left?quarter:length-quarter))/r;
    return {x:(left?r:width-r)+r*Math.sin(angle),y:r*(1-Math.cos(angle)),angle};
  }
  function contact(x,y,dx,dy){
    // Relative dy includes the sweep of the sheet since the last sample.
    // The entry root also catches a transient crossing with both ends outside.
    const a=dx*dx+dy*dy;
    if(!a)return null;
    const flat=-y/dy,at=x+dx*flat;
    if(dy>0&&flat>=0&&flat<=1&&at>=r&&at<=width-r)return at;
    for(const cx of [r,width-r]){
      const full=r===width-r;
      if(!full&&(cx===r?Math.min(x,x+dx)>r:Math.max(x,x+dx)<width-r))continue;
      const u=x-cx,v=y-r,m=u*dx+v*dy,d=m*m-a*(u*u+v*v-r*r);
      if(d<0)continue;
      const t=(-m-Math.sqrt(d))/a,h=x+dx*t;
      if(t>=0&&t<=1&&y+t*dy<=r&&(full||(cx===r?h<=r:h>=width-r)))
        return Math.max(0,Math.min(width,h));
    }
    return null;
  }
  const air=new Path2D();
  air.arc(r,r,r,Math.PI,1.5*Math.PI);
  air.lineTo(width-r,0);
  air.arc(width-r,r,r,-Math.PI/2,0);
  air.lineTo(width,-10000);air.lineTo(0,-10000);air.closePath();
  return {width,length,height,distance,point,contact,air};
}

// The entering sheet is clipped below its layout box. Read the animated
// inset from the same pseudo-element that paints the rounded paper.
function archInset(style){
  const clip=style.clipPath;
  return clip.startsWith('inset(')?parseFloat(clip.slice(6))||0:0;
}

function seamWorld(bar,measure,actor,previewPending,reboundState){
  const canvas=$('#seamScenery'),ctx=canvas.getContext('2d');
  const stage=$('#stage'),plane=$('#plane');
  const modes=$('#ambience'),key='nx-mobile-ambience',seed=619;
  let mode='stars',layoutBox,box,frame,last=0,time=0,scale,stars,flies,tracks,blue,gold,snowGlow,rainTails,veil;
  const choices=segmentedChoice(modes,value=>{
    mode=value;
    try{localStorage.setItem(key,value)}catch{}
    label();time=last=0;
    layout(layoutBox,true);
  });
  try{
    const saved=localStorage.getItem(key);
    if([...modes.children].some(button=>button.dataset.value===saved))mode=saved;
  }catch{}
  choices.set(mode);
  function label(){
    $('#ambienceName').textContent=modes.querySelector('[aria-checked=true]').textContent;
  }
  label();

  const {sin,cos,sqrt,PI,abs,min,max,round,floor} = Math;
  const TAU = PI*2;
  const sat = x => min(1,max(0,x));
  const smooth = x => (x=sat(x), x*x*(3-2*x));
  function sequence(seed) {
    return () => ((seed = Math.imul(1664525,seed)+1013904223 >>> 0)/4294967296);
  }

  // The sheet and the video are disjoint. Cut both from the same viewport
  // mask so even glow, rain tails and rotated petals stay outside the UI.
  function geometry(b){
    const {wide,viewportWidth,viewportHeight,centerX:cx,centerY:cy}=b;
    const w=viewportWidth;
    const y=wide?viewportHeight:b.top,r=wide?0:min(b.radius,w/2);
    const l=max(0,b.videoLeft),right=min(w,b.videoRight);
    const top=max(0,b.videoTop),bottom=min(y,b.videoBottom);
    if(!(w>0&&y>0&&right>l&&bottom>top))return null;
    const h=Math.ceil(y+r),air=new Path2D();
    if(wide)air.rect(0,0,w,y);
    else air.addPath(seamArc(w,r).air,new DOMMatrix().translate(0,y));
    air.roundRect(l,top,right-l,bottom-top,wide?10:5);
    const offset=x=>max(-r,min(r,x<r?x-r:x>w-r?x-w+r:0));
    const roof=x=>y+r-sqrt(max(0,r*r-offset(x)**2));
    function clear(x,z){
      // Only the two pupil centres stay clear; the roof arc directly under
      // the eyes belongs to the weather surface and keeps its collisions.
      const dx=(x-cx)/10,dy=(z-cy)/3.5;
      return smooth((dx*dx+dy*dy-.72)*1.35);
    }
    return {wide,w,h,l,right,top,bottom,y,r,cx,cy,air,offset,roof,clear};
  }

  // Near-black transparent fringes are precomputed, never blurred scene-wide.
  function spark(dpr, color, radius) {
    const c=document.createElement('canvas');
    c.width=c.height=Math.ceil(2*radius*dpr);
    const p=c.getContext('2d'), n=c.width/2;
    const g=p.createRadialGradient(n,n,0,n,n,n);
    for (const [u,a] of [[0,1],[.17,.62],[.36,.26],[.6,.08],[1,0]])
      g.addColorStop(u,'rgba('+color+','+a+')');
    p.fillStyle=g; p.fillRect(0,0,c.width,c.height);
    return c;
  }
  const clearAir=(x,y)=>box.clear(x,y);
  function point(x,y,diameter,color,alpha) {
    if (alpha<.006 && !stars) return;
    ctx.globalAlpha=sat(alpha); ctx.fillStyle=color;
    ctx.beginPath(); ctx.arc(x,y,diameter*.5,0,TAU); ctx.fill();
  }
  function halo(img,x,y,a,size) {
    ctx.globalAlpha=sat(a);ctx.drawImage(img,x-size,y-size,size*2,size*2);
  }
  // Stratify photometric classes, then use rejection to keep close doubles rare.
  function sky() {
    // A fixed field in screen coordinates survives keyboard resize, drag
    // and target changes. Only the aperture moves with the sheet.
    const rand=sequence(seed), w=layoutBox.viewportWidth,h=min(1100,max(600,w*1.25)),area=w*h;
    const count=min(800,max(32,round(area/274)));
    const field=[], palette=['#eff6ff','#e8efff','#e3f5ff','#fff4df','#b9dcff'];
    const grid=scale;
    const snap=x=>(floor(x*grid)+.5)/grid;
    for (let i=0, tries=0; i<count && tries<4000; tries++) {
      const primary=i<round(count*.03), mid=i<round(count*.15);
      const x=snap(w*rand()), y=snap(h*rand()), margin=primary?6:1;
      if (x<margin || x>w-margin || y<margin || y>h-margin) continue;
      if (field.some(s=>(x-s.x)**2+(y-s.y)**2<(primary?58:mid?10:3.7)**2)) continue;
      field.push({x,y,primary,mid,d:primary?1.2+.3*rand():mid?1+.4*rand():.5+.45*rand(),
        a:primary ? .98:mid ? .65+.33*rand():.27+.55*rand()**1.4,
        c:primary?'white':palette[floor(rand()*palette.length)],phase:TAU*rand(),
        rate:.59+rand()*1.36,ray:4.8+rand()*2.8});
      i++;
    }
    // Batch faint stars by colour and brightness. Their slow twinkle is
    // shared within each band, while brighter stars keep individual pulses.
    const bands=new Map();
    for(const star of field){
      if(star.mid)continue;
      const key=star.c+Math.round(star.a*20);
      if(!bands.has(key))bands.set(key,[]);
      bands.get(key).push(star);
    }
    return {rays:[],bright:field.filter(s=>s.mid),bands:[...bands.values()]};
  }
  // Cache the two tapered rays at half-pixel intervals. The star field
  // stays fixed, so moving the aperture only changes which sprites show.
  function rays(length){
    const sprite=document.createElement('canvas');
    const edge=Math.ceil(9*scale);
    sprite.width=sprite.height=2*edge;
    const pen=sprite.getContext('2d'),x=0,y=0;
    pen.setTransform(scale,0,0,scale,edge,edge);
    pen.globalCompositeOperation='lighter';
    for (let axis=0;axis<2;axis++) {
      const dx=axis?length*.78:0, dy=axis?0:length;
      const light=pen.createLinearGradient(x-dx,y-dy,x+dx,y+dy);
      for (const [k,c] of [[0,0],[.31,.29],[.5,1],[.69,.29],[1,0]])
        light.addColorStop(k,'rgba(191,225,255,'+c+')');
      pen.fillStyle=light;
      const wx=axis?0 : .29, wy=axis ? .27:0;
      pen.beginPath();pen.moveTo(x-dx,y-dy);pen.lineTo(x+wx,y+wy);
      pen.lineTo(x+dx,y+dy);pen.lineTo(x-wx,y-wy);pen.fill();
    }
    return sprite;
  }
  function diffraction(x,y,length,a){
    const margin=10;
    if(y>box.h+margin||x>box.w+margin||
       (x>box.l+margin&&x<box.right-margin&&y>box.top+margin&&y<box.bottom-margin))return;
    halo(blue,x,y,.34*a,3.6);
    const key=round(length*2);
    const sprite=stars.rays[key]??=rays(key/2);
    halo(sprite,x,y,a,sprite.width/(2*scale));
  }
  function firmament(t) {
    for(const band of stars.bands){
      const first=band[0];
      const brightness=first.a*(.96+.04*sin(first.rate*t+first.phase));
      ctx.fillStyle=first.c;
      ctx.beginPath();
      for(const s of band){
        const visibility=clearAir(s.x,s.y);
        if(visibility<1){
          ctx.globalAlpha=brightness;ctx.fill();
          point(s.x,s.y,s.d,s.c,brightness*visibility);
          ctx.beginPath();
          continue;
        }
        ctx.moveTo(s.x+s.d/2,s.y);
        ctx.arc(s.x,s.y,s.d/2,0,TAU);
      }
      ctx.globalAlpha=brightness;
      ctx.fill();
    }
    for (const s of stars.bright) {
      const pulse=sin(s.rate*t+s.phase)*.72+.28*cos(2.3*s.rate*t+s.phase);
      const a=clearAir(s.x,s.y)*s.a*(.87+.24*pulse);
      if (s.primary) diffraction(s.x,s.y,s.ray*(1+.12*pulse),a);
      point(s.x,s.y,s.d,s.c,a);
    }
  }
  function meteor(t) {
    const cycle=8.7, u=(t%cycle)/1.12;
    if (u>=1) return;
    const {w,l,right,y}=box, flip=floor(t/cycle)%2;
    const margin=flip?w-right:l;
    const narrow=box.wide || margin<37;
    const space=box.wide ? right-l : narrow ? (flip?w-box.cx:box.cx)-43 : margin;
    if(space<24) return;
    const travel=1-(1-u)**1.68;
    const path=k=>space*(.99-1.42*k+.43*k*k);
    const extent=box.wide ? .82*box.top : narrow ? .72*(y-box.bottom) : min(151,.86*y);
    const headX=path(travel),headY=(narrow&&!box.wide?box.bottom+2:0)+extent*travel;
    const sweep=min(travel,.71)*(.72+.28*sin(PI*u));
    const endX=path(travel-sweep),endY=headY-extent*sweep;
    const controlX=headX+space*sweep*(.71-.43*travel);
    const power=smooth(u/.23)*smooth((1-u)/.4);
    ctx.save();
    if (flip) {ctx.translate(w,0); ctx.scale(-1,1)}
    const g=ctx.createLinearGradient(headX,headY,endX,endY);
    g.addColorStop(0,'#fff');g.addColorStop(.055,'#e2f7ff');
    g.addColorStop(.24,'#a1d9ff9f');g.addColorStop(.57,'#74bbfe37');
    g.addColorStop(1,'#669bff00');
    ctx.strokeStyle=g; ctx.lineCap='butt';
    ctx.beginPath();ctx.moveTo(headX,headY);
    ctx.quadraticCurveTo(controlX,(headY+endY)*.5+(narrow?3:0),endX,endY);
    for (const [width,a] of [[4,.034],[2,.09],[.69,1],[.32,.58]]) {
      ctx.lineWidth=width;ctx.globalAlpha=a*power;ctx.stroke();
    }
    halo(blue,headX,headY,.48*power,3.4);
    point(headX,headY,1.08,'white',power);
    ctx.restore();
  }

  // Cache two translucent dust fields. Their positions only depend on
  // viewport coordinates and elapsed time, never on the divider or video.
  function nebula(){
    const {viewportWidth:w,viewportHeight:h}=layoutBox;
    const rand=sequence(seed+73);
    // Sample a continuous, warped dust lane once at low resolution.
    const noise=Array.from({length:4096},rand);
    function cloud(x,y){
      const i=floor(x),j=floor(y),u=smooth(x-i),v=smooth(y-j);
      const row=n=>noise[(i+n*64)&4095]*(1-u)+noise[(i+1+n*64)&4095]*u;
      return row(j)*(1-v)+row(j+1)*v;
    }
    const layers=[[132,160,198],[153,136,190]].map((rgb,k)=>{
      const layer=document.createElement('canvas');
      const nx=layer.width=max(1,round(256*w/max(w,h)));
      const ny=layer.height=max(1,round(256*h/max(w,h)));
      const ink=layer.getContext('2d'),pixels=ink.createImageData(nx,ny);
      for(let j=0;j<ny;j++)for(let i=0;i<nx;i++){
        const x=i/nx,y=j/ny,u=i/40+11*k,v=j/40;
        const swirl=cloud(u,v)-.5;
        const lane=y-.39-.19*sin(5*x+1.25*k)-.17*swirl;
        const dust=.62*cloud(u*2,v*2+swirl)+.26*cloud(u*5,v*5)+.12*cloud(u*13,v*13);
        const a=65*Math.exp(-lane*lane*42)*dust*dust;
        const pos=4*(j*nx+i);
        pixels.data.set(rgb,pos);pixels.data[pos+3]=a;
      }
      ink.putImageData(pixels,0,0);
      return layer;
    });
    return t=>{
      for(const [k,layer] of layers.entries()){
        ctx.globalAlpha=.53+.12*sin(.19*t+3*k);
        ctx.drawImage(layer,w*(-.08+.05*sin(.056*t+3*k)),h*(-.08+.05*cos(.07*t+2*k)),w*1.16,h*1.16);
      }
      ctx.globalAlpha=1;
    };
  }

  // A vertical radiance profile per folded sheet. Both ends go to zero.
  // Draw a physical column at a time into a small, slowly refreshed buffer.
  function curtain() {
    const layer=document.createElement('canvas'), {viewportWidth:w,viewportHeight:h}=layoutBox;
    layer.width=round(w*min(2,scale)); layer.height=h;
    const c=layer.getContext('2d');
    function beam(rgb) {
      const band=document.createElement('canvas');
      band.width=1; band.height=256;
      const b=band.getContext('2d'), grad=b.createLinearGradient(0,0,0,256);
      for(const [k,a,j] of [[0,0,0],[.24,.11,0],[.49,.29,1],[.65,.56,1],
        [.76,.94,2],[.79,1,2],[.82,.85,2],[.86,.39,1],[.91,.12,1],[1,0,1]])
        grad.addColorStop(k,'rgba('+rgb[j]+','+a+')');
      b.fillStyle=grad;b.fillRect(0,0,1,256);
      return band;
    }
    const bands=[
      beam(['80,72,165','45,90,175','75,121,196']),
      beam(['55,89,158','33,137,153','88,207,175']),
      beam(['52,97,139','55,152,159','126,220,196'])
    ];
    let tick=-1;
    return t=>{
      if (tick!==floor(24*t)) {
        tick=floor(24*t);
        c.clearRect(0,0,layer.width,h); c.globalCompositeOperation='lighter';
        const a=.23*t, b=.39*t;
        for(let i=0;i<layer.width;i++) {
          const x=(i+.5)/layer.width, z=x*TAU, f=z*2.3+a;
          const ripple=sin(f*2.8+1.75*sin(f+1.2)-b);
          const fold=f+1.19*sin(f-.7)+.19*ripple;
          const warp=sin(fold)+.17*ripple+.038*sin(13*fold-b);
          const grain=.55+.24*sin(z*29+3*warp+b)+.14*sin(63*z+6*warp-a)+.07*sin(z*101+b);
          const base=.66+.134*warp+.063*cos(3*z-b);
          const power=(.65+.35*cos(z*3+.5*sin(f)-a))*(.63+.42*grain);

          const glow=(band,level,span,alpha)=>{
            c.globalAlpha=sat(alpha);
            c.drawImage(bands[band],i,h*(level-.79*span),1,h*span);
          };
          glow(0,.54+.18*sin(z*1.54+.6*ripple-b),1.05,.32*(.5+.5*grain));
          glow(1,base,.71+.23*cos(f+a),.55*power);
          glow(2,base+.064*sin(1.84*f-b)+.043,.47+.1*grain,.27*power*grain);
        }
      }
      ctx.globalAlpha=1;ctx.drawImage(layer,0,0,w,h);
      // Preserve the darkness immediately behind the eyes, even in a fold.
      ctx.save();
      ctx.globalCompositeOperation='destination-out';
      ctx.translate(box.cx,box.cy);ctx.scale(box.wide?21:44,box.wide?44:21);
      const mask=ctx.createRadialGradient(0,0,.57,0,0,1);
      mask.addColorStop(0,'#000');mask.addColorStop(1,'#0000');
      ctx.fillStyle=mask;ctx.fillRect(-1,-1,2,2);
      ctx.restore();
    };
  }
  function drift(t) {
    for (const s of flies) {
      const q=t*s.speed+s.phase;
      const x=s.x+9*sin(q)+5*sin(1.74*q+2);
      const y=s.y+6*sin(q*1.32+.9)+3*cos(q*.59);
      if(x<-6||x>box.w+6||y>box.h+6||
        (x>box.l+10&&x<box.right-10&&y>box.top+10&&y<box.bottom-10))continue;
      const pulse=(.5+.5*cos(s.phase+t*s.rate+.68*sin(q)))**1.55;
      const a=clearAir(x,y)*(.11+.89*pulse)*s.depth;
      if (a<.01) continue;
      if (s.trail && pulse>.52) {
        for(let i=1;i<=5;i++) {
          const u=q-i*.054;
          point(s.x+9*sin(u)+5*sin(1.74*u+2),s.y+6*sin(u*1.32+.9)+3*cos(u*.59),
            .66,'#ffc271',a*(6-i)*.037);
        }
      }
      halo(gold,x,y,.58*a,2.2+2.4*s.depth);
      point(x,y,s.d,'#ffd993',a);
      point(x,y,s.d*.85,'#fffbea',a*1.16);
    }
  }

  // Solve each trajectory once. Particles born behind the video are a
  // separate stream, so a roof strike cannot fall through its edge.
  // Cache depth bands once per pixel ratio, keeping the gradient off the drag path.
  function rainTail(depth) {
    const c=document.createElement('canvas');
    c.width=Math.ceil(6*scale);c.height=Math.ceil(16*scale);
    const pen=c.getContext('2d'),length=7+7*depth,dx=length*(.174+.027*depth);
    pen.scale(scale,scale);
    const g=pen.createLinearGradient(1,15,1+dx,15-length);
    g.addColorStop(0,'#dae9ffcf');g.addColorStop(.36,'#c1d4eb74');g.addColorStop(1,'#9cb6d000');
    pen.strokeStyle=g;pen.lineWidth=.6+.3*depth;
    pen.beginPath();pen.moveTo(1,15);pen.lineTo(1+dx,15-length);pen.stroke();
    return c;
  }
  function weatherPaths() {
    const rain=mode==='rain', petal=mode==='petals';
    const {y,top,l,right,roof,wide}=box;
    const paths=[], density=rain?1080:petal?1610:490;

    const rand=sequence(seed+mode.length*191);
    function add(lower) {
      const x=rand()*width;
      const start=-7;
      const depth=rand(), phase=TAU*rand(), yaw=rand()*TAU;
      const v=rain?166+103*depth:petal?12+12*depth:15+27*depth;
      const wind=rain?-.174-.027*depth:petal?-.28:-.16;
      const wave=rain?0:petal?6.8:5.4, freq=petal ? .084 : .064;
      const px=z=>x+wind*(z-start)+wave*(sin(z*freq+phase)-sin(start*freq+phase));
      const jitter=rand(),birth=rand();
      const crossing=px(top),upper=crossing>=l+5 && crossing<=right-5;
      if(lower && !upper || !lower && upper && top<=0)return;
      const hit=upper&&!lower;
      let end=top;
      if(!hit) {
        let lo=y,hi=y+box.r;
        if(roof(px(y))===y) hi=y;
        for(let j=0;j<32 && hi>lo;j++) {
          const mid=(lo+hi)*.5;
          if(mid<roof(px(mid))) lo=mid; else hi=mid;
        }
        end=lo;
      }
      const ex=px(end);
      const angle=hit||wide?0:Math.asin(box.offset(ex)/box.r);
      const duration=(end-start)/v, fade=rain ? .84:petal ? .74 : 2.4;
      const period=span/v+fade+jitter*.34;
      paths.push({px,start,end,ex,upper:hit,lower,angle,duration,period,v,fade,depth,phase,yaw,
        offset:birth*period,diam:rain ? .6+.3*depth:petal?4.6+4.8*depth:.52+.95*depth});
    }
    // Use independent phases below the video. Keep each trajectory's
    // clock and origin stable when the moving roof changes its lifetime.
    const span=max(480,layoutBox.viewportHeight+32),width=layoutBox.viewportWidth+span*.31;
    const count=min(1800,Math.ceil(width*span/density));
    for(let i=0;i<count;i++){
      add(false);
      add(true);
    }
    return paths;
  }
  function leaf(x,y,p,t,a,rest=0) {
    const q=p.phase+t*1.54, z=cos(q+p.yaw+.36*sin(q));
    const face=.22+.78*abs(z), tilt=.56*sin(q*.86)+.75*sin(p.yaw)-.42;
    ctx.save();ctx.translate(x,y);
    ctx.rotate(tilt*(1-rest)+p.angle*rest);
    ctx.scale(p.diam/9,p.diam/8*face);
    const light=ctx.createLinearGradient(-1,-2,1,2);
    light.addColorStop(0,'#f9fbff');light.addColorStop(.41,'#c8cdd4');
    light.addColorStop(.55,'#9399a4');light.addColorStop(1,'#ffffff66');
    ctx.globalAlpha=sat(a*(.6+.21*z+.14*face));
    ctx.fillStyle=light; ctx.beginPath();ctx.moveTo(-4.5,.6);
    ctx.bezierCurveTo(-2.1,-1.2,2.5,-3.2,4.5,-.95);
    ctx.bezierCurveTo(3.7,1.45,-1.1,2.45,-4.5,.6);
    ctx.fill();
    ctx.strokeStyle='#ffffffa6';ctx.lineWidth=.31;
    ctx.beginPath();ctx.moveTo(-4.15,.56);
    ctx.quadraticCurveTo(1,-1.25,4.33,-.93);ctx.stroke();
    ctx.restore();
  }
  function impact(p,u,t) {
    const {ex,end,angle,depth}=p,fade=(1-u)**1.75;
    const a=clearAir(ex,end)*fade;
    if(a<.006 || ex<0 || ex>box.w || (!p.upper&&box.wide)) return;
    ctx.save();ctx.translate(ex,end);
    if (mode==='rain') {
      let drift=0,drop=0;
      if(!p.upper&&angle){
        const x=max(0,min(box.w,ex+Math.sign(angle)*u*u*box.r));
        drift=x-ex;
        drop=box.roof(x)-end+(x===0||x===box.w?u*u*14:0);
      }
      const main=(1.6+.8*depth)*(1-.14*u);
      point(drift,drop-.35*(1-u),main*1.7,'#a9c9ef',.24*a*(1-u));
      point(drift,drop-.35*(1-u),main,'#eaf5ff',.96*a);
      const n=depth>.58?3:2;
      for(let k=0;k<n;k++) {
        const side=k===0?-1:k===1?1 : .16;
        const dx=side*(1.0+u*(3.0+depth*2.2))-.62*u;
        const dy=-.52-(k===0?11:k===1?7:14)*u*(1-.72*u);
        const x=cos(angle)*dx-sin(angle)*dy,y=sin(angle)*dx+cos(angle)*dy;
        const bead=(.82+.34*depth)*(1-.26*u);
        point(drift+x*1.28,drop+y+.35,bead*.72,'#b7d3f2',.38*a*(1-u));
        point(drift+x,drop+y,bead,'#d7eaff',.86*a*(1-.3*u));
      }
    } else if(mode==='snow') {
      const core=(2.2+.8*depth)*(1-.12*u);
      const x=.5*sin(angle),y=-.5*cos(angle);
      if(snowGlow)halo(snowGlow,x,y,.58*a,core*1.55);
      point(x,y,core*1.72,'#cfe7ff',.26*a);
      point(x,y,core,'#f2fbff',.95*a);
      if(u<.42){
        ctx.globalAlpha=.72*a*(1-u/.42);ctx.strokeStyle='#eaf6ff';ctx.lineWidth=.42;
        ctx.beginPath();
        const arm=core*.52;
        ctx.moveTo(x-arm,y);ctx.lineTo(x+arm,y);
        ctx.moveTo(x,y-arm);ctx.lineTo(x,y+arm);
        ctx.stroke();
      }
    } else {
      const dx=(p.upper?-.9:sin(angle)*4-.4)*u;
      const z=p.upper?0:box.roof(ex+dx)-end;
      leaf(dx,z-.94+u,p,t,a*.8,smooth(u*3));
    }
    ctx.restore();
  }
  function falling(t) {
    for(const p of tracks) {
      const age=(p.offset+t)%p.period;
      if(age>=p.duration) {
        const u=(age-p.duration)/p.fade;
        if(u<1) impact(p,u,t);
        continue;
      }
      const y=p.start+age*p.v, x=p.px(y);
      if (x<-10 || x>box.w+10 || (p.lower && y<box.bottom)) continue;
      const a=clearAir(x,y)*(.5+.5*p.depth);
      if(!a) continue;
      if(mode==='rain') {
        ctx.globalAlpha=.86*a;
        ctx.drawImage(rainTails[round(p.depth*15)],x-1,y-15,6,16);
      } else if(mode==='snow') {
        if(snowGlow)halo(snowGlow,x,y,a*.42,p.diam*2);
        point(x,y,p.diam,'#eef6ff',a*(.56+.14*sin(p.phase+t*1.83)));
        if (p.depth>.46) {
          ctx.strokeStyle='#e8f2ff';ctx.globalAlpha=.48*a;ctx.lineWidth=.34;
          ctx.beginPath();
          for (let i=0;i<3;i++) {
            const th=p.phase+t*.57+i*PI/3;
            const dx=cos(th)*1.33, dy=sin(th)*1.33;
            ctx.moveTo(x-dx,y-dy);ctx.lineTo(x+dx,y+dy);
          }
          ctx.stroke();
        }
      } else leaf(x,y,p,t,a);
    }
  }


  function build(reset){
    if(reset)stars=flies=tracks=veil=blue=gold=snowGlow=rainTails=null;
    if(mode==='stars'||mode==='aurora'||mode==='nebula'){
      stars??=sky();blue??=spark(scale,'139,191,255',4);
      if(mode==='aurora')veil??=curtain();
      if(mode==='nebula')veil??=nebula();
    }else if(mode==='fireflies'){
      const rand=sequence(seed+21),w=layoutBox.viewportWidth,h=max(600,w);
      gold??=spark(scale,'255,179,74',5);
      flies??=Array.from({length:min(900,round(w*h/690))},()=>{
        const depth=rand();
        return {x:w*rand(),y:h*rand()+6,speed:.31+.39*rand(),
          rate:.9+1.58*rand(),phase:TAU*rand(),depth:.52+.48*depth,
          d:.7+.6*depth,trail:rand()<.19};
      });
    }else {
      tracks=weatherPaths();
      if(mode==='rain')rainTails??=Array.from({length:16},(_,i)=>rainTail(i/15));
      if(mode==='snow')snowGlow??=spark(scale,'220,242,255',4);
    }
  }
  function draw(){
    const now=performance.now();
    if(last)time+=min(64,now-last)*.001;
    last=now;
    ctx.clearRect(0,0,layoutBox.viewportWidth,layoutBox.viewportHeight);
    ctx.save();ctx.clip(box.air,'evenodd');
    ctx.globalCompositeOperation='lighter';
    if(veil)veil(time);
    if(stars){
      firmament(time);
      if(mode==='stars')meteor(time);
    }else if(flies)drift(time);
    else falling(time);
    ctx.restore();
    if(!frame)frame=actor.queue(paintSeam,true);
  }
  function paintSeam(){
    frame=0;
    if(!box)return;
    if(document.hidden||reducedMotion.matches)return layout(null);
    if(layoutBox.landing)return draw();
    // The queued preview projects this frame from the pointer-down bounds.
    // Avoid drawing the previous frame or reading animated styles first.
    if(previewPending())return;
    // WAAPI interpolates the same evenly spaced samples on the compositor.
    // Read its clock instead of flushing the moving sheet's layout.
    const bounce=reboundState();
    if(bounce&&bounce.drag.origin&&bounce.drag.value===bounce.drag.base){
      const {samples,animation,drag}=bounce;
      const index=min(48,max(0,(animation.currentTime??400)*.12)),i=floor(index);
      const pull=samples[i]+((samples[i+1]??0)-samples[i])*(index-i);
      preview({...drag,pull});
      return;
    }
    // Other animations can precede the resize observer. Sample the actual lip.
    const paper=bar.getBoundingClientRect(),picture=stage.getBoundingClientRect(),video=plane.getBoundingClientRect();
    if(layoutBox.inset||(box.wide?paper.left:paper.top)!==layoutBox.top||
        max(video.top,picture.top)!==layoutBox.videoTop||min(video.bottom,picture.bottom)!==layoutBox.videoBottom||
        max(video.left,picture.left)!==layoutBox.videoLeft||min(video.right,picture.right)!==layoutBox.videoRight){
      measure();
      if(frame||!box)return;
    }
    draw();
  }
  function layout(next,reset=false){
    const prev=layoutBox;
    layoutBox=next;
    const dpr=min(3,max(1,devicePixelRatio||1));
    const active=next&&mode!=='clean'&&!document.hidden&&!reducedMotion.matches;
    if(active&&box&&!reset&&scale===dpr&&Object.keys(next).every(k=>next[k]===prev[k]))return;
    box=active?geometry(next):null;
    if(!box){
      actor.drop(frame);frame=last=time=0;
      stars=flies=tracks=veil=blue=gold=snowGlow=rainTails=null;
      canvas.hidden=true;
      if(canvas.width)canvas.width=0;
      return;
    }
    const {viewportWidth:w,viewportHeight:h}=next;
    const pw=round(w*dpr),ph=round(h*dpr);
    if(canvas.width!==pw||canvas.height!==ph){
      canvas.width=pw;canvas.height=ph;
      ctx.setTransform(pw/w,0,0,ph/h,0,0);
    }
    canvas.hidden=false;
    reset=reset||scale!==dpr||prev?.viewportWidth!==w||prev?.viewportHeight!==h;
    scale=dpr;build(reset);
    draw();
  }
  // Project from the stage origin (top center or left center) to keep the
  // clipped video and lip together without layout reads after CSS writes.
  function preview({origin,value,base,offset,pull}){
    if(!box||!origin)return;
    const {picture:p,video:v,top,left}=origin,k=value/base,cx=p.left+p.width/2;
    if(box.wide){
      const cy=p.top+p.height/2,edge=left+offset;
      layout({...layoutBox,top:edge,centerX:edge-layoutBox.gap/2,
        videoLeft:p.left+(max(v.left,p.left)-p.left)*k,
        videoRight:p.left+(min(v.right,p.right)-p.left)*k,
        videoTop:cy+(max(v.top,p.top)-cy)*k,videoBottom:cy+(min(v.bottom,p.bottom)-cy)*k});
      if(box&&!frame)draw();
      return;
    }
    const paperTop=top+offset+pull,bottom=p.top+p.height*k;
    layout({...layoutBox,paperTop,top:paperTop+layoutBox.inset,
      centerY:(bottom+paperTop)/2,gap:paperTop-bottom+layoutBox.inset,
      videoLeft:cx+(max(v.left,p.left)-cx)*k,videoRight:cx+(min(v.right,p.right)-cx)*k,
      videoTop:p.top+(max(v.top,p.top)-p.top)*k,videoBottom:p.top+(min(v.bottom,p.bottom)-p.top)*k});
    if(box&&!frame)draw();
  }
  return {layout,preview};
}

function seamEyes(actor,previewPending,reboundState){
  const screen=$('#screen'),work=$('#work'),stage=$('#stage'),bar=$('#bar'),split=$('#split');
  const eyes=$('#seamEyes'),gaze=eyes.querySelector('.seam-eyes-gaze'),lids=eyes.querySelector('.seam-eyes-lids');
  const mouth=$('#seamMouth path'),trayMouth=$('#filmstripTray .sh-handle path');
  const homeMouth=$('#homeGrip svg'),header=$('.c-top'),landingPanel=$('#windowHome');
  const sky=seamWorld(bar,measure,actor,previewPending,reboundState);
  const refresh=$('#refresh'),home=$('#home'),trackpad=$('#trackpad'),focus=$('#focusReticle');
  let visible=false,dragging=false,wide,gap,centerX,centerY,tap,sleepTimer,shyTimer,asleep=false;
  let curve=0,current,last=0,flash,tracking,peekTimer,previousBlink=0;
  const nodes=[...lids.children];
  function react(name){
    if(!visible||reducedMotion.matches)return;
    flash={name,start:performance.now(),duration:({wink:320,perk_up:330,curious_peek:1480,
      double_blink:356,confused:970,happy_arc:520})[name]};
    actor.redraw();
  }
  function animateEyes(e,mode){
    const now=performance.now(),reduced=reducedMotion.matches;
    if(!visible||reduced){flash=tracking=null}
    if(flash&&now-flash.start>=flash.duration)flash=null;
    if(tracking&&now>=tracking.until)tracking=null;
    if(!previousBlink&&e.blink&&mode==='idle'&&!flash&&!asleep&&Math.random()<.18)react('double_blink');
    previousBlink=e.blink;
    const expression=eyes.dataset.expression;
    const searching=expression==='reconnecting'||expression==='waiting'||mode==='reconnecting';
    const name=reduced?'neutral':e.opacity!=null||mode==='recovered'?(e.smile>.96?'happy_arc':'neutral'):
      expression==='locked'?'locked_rest':flash?.name==='confused'?'confused':
      searching?'reconnecting_search':mode==='local_input'?'pc_busy_watch':
      mode==='composer_send'?'look_up_send':split.dataset.zoom&&split.dataset.zoom!=='1.0×'?'focus_zoom':
      flash?.name|| (asleep?'sleepy':mode==='composer_focus'?'look_down':
      tracking||mode==='carousel_drag'||mode==='sheet_drag'?'track_gaze':e.blink?'blink':'neutral');
    if(eyes.dataset.pose!==name)eyes.dataset.pose=name;
    if(name==='track_gaze'&&tracking&&['idle','gaze'].includes(mode)){
      const t=(now-tracking.at)/70;
      e={...e,dx:tracking.x+tracking.kick*Math.exp(-t)*Math.cos(t*2),dy:tracking.y};
    }
    const target=eyePair(name,name===flash?.name?now-flash.start:now,e,gap||24,wide);
    if(wide&&!reduced&&$('#island').matches('[data-peel-left][data-kind]'))
      for(const eye of target)eye.dy-=1.5;
    const snap=!current||reduced||e.opacity!=null||!visible;
    const alpha=snap?1:1-Math.exp(-Math.min(48,now-last)/(e.blink||flash||wide?22:53));
    last=now;
    let settling=false;
    current=target.map((goal,i)=>{
      if(snap)return goal;
      for(const key in goal){
        const delta=goal[key]-current[i][key];
        if(Math.abs(delta)<.002)continue;
        goal[key]-=delta*(1-alpha);settling=true;
      }
      return goal;
    });
    const dx=(current[0].dx+current[1].dx)/2,dy=(current[0].dy+current[1].dy)/2;
    gaze.style.transform='translate('+dx+'px,'+dy+'px)';
    current.forEach((p,i)=>{
      const style=nodes[i].style;
      style.transform='translate('+(p.dx-dx)+'px,'+(p.dy-dy)+'px) rotate('+p.tilt+'deg) scale('+p.scaleX+','+p.scaleY+')';
      style.setProperty('--arc',p.arcSmile);
      style.setProperty('--upper',p.upperLid*100+'%');
      style.setProperty('--lower',p.lowerLid*100+'%');
    });
    return visible&&!reduced&&(settling||!!flash||tracking&&(tracking.until!==Infinity||now-tracking.at<400)||name==='reconnecting_search');
  }
  function draw({eyes:e,mouth:value,mode}){
    const opacity=e.opacity==null?'':String(e.opacity);
    if(eyes.style.opacity!==opacity){
      eyes.style.opacity=opacity;
      eyes.style.transition=opacity?'none':'';
    }
    const mouthOpacity=e.mouthOpacity==null?opacity:String(e.mouthOpacity);
    if(mouth.parentNode.style.opacity!==mouthOpacity)homeMouth.style.opacity=mouth.parentNode.style.opacity=trayMouth.parentNode.style.opacity=mouthOpacity;
    if(value!==curve){
      curve=value;
      const d=mouthCurve(curve);homeMouth.firstElementChild.setAttribute('d',d);
      mouth.setAttribute('d',d);trayMouth.setAttribute('d',d);
    }
    const busy=mode!=='idle'&&mode!=='gaze';
    if(busy!==eyes.classList.contains('directed'))eyes.classList.toggle('directed',busy);
    return animateEyes(e,mode);
  }
  function reset(){
    stopShy();
    if(actor.mode!=='idle')tracking=null;
    if(!visible||actor.context.hidden)flash=null;
  }
  function reflectExpression(){
    const waiting=refresh.hasAttribute('aria-busy')||!home.classList.contains('live');
    const squint=trackpad.classList.contains('secondary')||trackpad.classList.contains('drag-on');
    const expression=!visible||reducedMotion.matches?'rest':
      bar.dataset.pillMood==='lock'?'locked':
      bar.dataset.pillMood==='search'||screen.classList.contains('media-reconnecting')?'reconnecting':
      waiting?'waiting':dragging?'squeeze':squint?'squint':!focus.hidden?'focus':asleep?'sleep':'rest';
    if(eyes.dataset.expression===expression)return;

    eyes.dataset.expression=expression;actor.redraw();
  }
  function activity(){
    if(asleep){asleep=false;reflectExpression();react('perk_up')}
    clearTimeout(peekTimer);
    clearTimeout(sleepTimer);
    if(!visible||reducedMotion.matches)return;
    peekTimer=setTimeout(()=>{
      if(actor.mode==='idle'&&!flash)react('curious_peek');
    },12000+Math.random()*18000);
    sleepTimer=setTimeout(()=>{
      if(actor.mode!=='idle'||eyes.dataset.expression!=='rest')return activity();
      asleep=true;reflectExpression();
    },90000);
  }
  for(const type of ['sheetopen','sheetclose'])$('#appearanceSheet').addEventListener(type,queueLayout);
  function stopShy(){clearTimeout(shyTimer);eyes.classList.remove('is-shy')}
  function measure(){
    if(screen.classList.contains('landing')){
      const paper=landingPanel.getBoundingClientRect();
      const bounds=screen.getBoundingClientRect(),head=header.getBoundingClientRect();
      wide=dragging=false;gap=24;
      centerX=head.left+head.width/2;centerY=head.bottom-14;
      visible=!screen.hidden&&!document.hidden&&head.height>=60&&paper.width>0;
      eyes.classList.toggle('is-visible',visible);
      const radius=parseFloat(getComputedStyle(landingPanel).borderTopLeftRadius)||0;
      actor.patch({wide:false,invalid:!visible,width:bounds.width,height:bounds.height,
        radius,center:paper.left+paper.width/2-bounds.left,seam:paper.top-bounds.top});
      sky.layout(visible&&$('#appearanceSheet').classList.contains('is-shown')?{
        landing:true,wide:false,viewportWidth:innerWidth,viewportHeight:innerHeight,
        top:paper.top,radius,centerX,centerY,videoTop:0,videoBottom:1,videoLeft:0,videoRight:1
      }:null);
      reflectExpression();return;
    }
    const paper=bar.getBoundingClientRect(),picture=stage.getBoundingClientRect(),grip=split.getBoundingClientRect();
    const bounds=screen.getBoundingClientRect();
    const viewportWidth=innerWidth,viewportHeight=innerHeight;
    wide=isHorizontalSplit(work);
    const availableGap=Math.max(0,wide?paper.left-picture.right:paper.top-picture.bottom);
    if(availableGap!==gap)current=null;
    gap=availableGap;
    centerX=wide?paper.left-gap/2:grip.left+grip.width/2;
    centerY=wide?grip.top+grip.height/2:paper.top-gap/2;
    dragging=work.classList.contains('split-dragging');
    const edgeLength=wide?picture.height:paper.width;
    const paperStyle=getComputedStyle(wide?work:bar,'::before');
    const radius=Math.min(parseFloat(paperStyle.borderTopLeftRadius)||0,edgeLength/2);
    const aligned=wide?centerY>=picture.top&&centerY<=picture.bottom:centerX>=picture.left&&centerX<=picture.right;
    const available=grip.height>0&&aligned&&gap>=(wide?18:14)&&paperStyle.display!=='none'&&
      !document.hidden&&!screen.hidden&&!screen.matches('.landing,:fullscreen,.immersive');
    const inset=wide?0:archInset(paperStyle);
    actor.patch({wide,invalid:!available,width:bounds.width,height:bounds.height,
      radius,
      center:centerX-bounds.left,seam:paper.top+inset-bounds.top});
    const video=$('#plane').getBoundingClientRect();
    bar.toggleAttribute('data-seam-hidden',!available);
    bar.style.setProperty('--eyes-gap',gap+'px');
    bar.style.setProperty('--eyes-center',(centerX-paper.left)+'px');
    bar.style.setProperty('--eyes-top',(centerY-paper.top-11)+'px');
    sky.layout((available||(!screen.hidden&&!document.hidden&&
      !screen.matches(':fullscreen,.immersive')))&&radius>0?{
      videoTop:Math.max(video.top,picture.top),videoLeft:Math.max(video.left,picture.left),
        videoRight:Math.min(video.right,picture.right),paperTop:paper.top,videoBottom:Math.min(video.bottom,picture.bottom),
      wide,viewportWidth,viewportHeight,width:edgeLength,radius,inset,gap:gap+inset,centerX,centerY,
      left:wide?picture.bottom:paper.left,top:wide?paper.left:paper.top+inset
    }:null);
    if(available&&inset>0)queueLayout();
    eyes.style.setProperty('--eyes-squeeze',dragging?.92:1);
    eyes.style.setProperty('--eyes-spread',dragging?1.02:1);
    if(available!==visible){
      visible=available;
      eyes.classList.toggle('is-visible',visible);
      activity();
    }
    reflectExpression();
  }
  function queueLayout(){actor.queue(measure,true)}
  const observer=window.ResizeObserver&&new ResizeObserver(queueLayout);
  for(const node of [header,landingPanel,bar,stage,split,work,trackpad,$('#plane')])observer?.observe(node);
  const layout=new MutationObserver(queueLayout);
  layout.observe(screen,{attributeFilter:['class','hidden']});
  layout.observe(work,{attributeFilter:['class']});
  bar.addEventListener('seamlayout',queueLayout);
  const expressions=new MutationObserver(reflectExpression);
  for(const node of [home,trackpad,focus,refresh,bar])expressions.observe(node,{attributeFilter:['class','hidden','aria-busy','data-pill-mood']});
  document.addEventListener('fullscreenchange',queueLayout);
  const passive={passive:true,capture:true};
  function look(event){
    if(!visible||!event.isPrimary||reducedMotion.matches||!['idle','gaze'].includes(actor.mode))return;
    activity();
    if(event.currentTarget===trackpad&&!wide){
      const prev=tracking,now=performance.now(),rect=prev?.rect||trackpad.getBoundingClientRect();
      const velocity=prev?(event.clientX-prev.client)/Math.max(8,now-prev.at):0;
      const edge=trackpad.hasAttribute('data-edge-scroll');
      const x=edge?0:10.8*Math.tanh((event.clientX-centerX)/85);
      const y=edge?Math.tanh(event.movementY*.2):4.2*Math.tanh((event.clientY-rect.top-rect.height/2)/65);
      tracking={rect,x,y,kick:edge?0:2.2*Math.tanh(velocity),client:event.clientX,at:now,until:event.buttons?Infinity:now+450};
      actor.redraw();return;
    }
    actor.send({type:'gaze',value:(event.clientX-centerX)/Math.max(1,actor.context.width/2),
      vertical:(event.clientY-centerY)/100});
  }
  for(const node of [stage,trackpad])
    for(const event of ['pointerdown','pointermove'])node.addEventListener(event,look,passive);
  const inside=event=>Math.abs(event.clientX-centerX)<=(wide?gap/2:21)&&Math.abs(event.clientY-centerY)<=(wide?9:gap/2);
  screen.addEventListener('pointerdown',event=>{
    flash=tracking=null;activity();
    if(event.isPrimary&&event.button===0&&visible&&!reducedMotion.matches&&!dragging&&inside(event))
      tap={id:event.pointerId,x:event.clientX,y:event.clientY,t:event.timeStamp};
  },passive);
  screen.addEventListener('pointermove',event=>{
    if(tap?.id===event.pointerId&&Math.hypot(event.clientX-tap.x,event.clientY-tap.y)>4)tap=null;
  },passive);
  screen.addEventListener('pointercancel',()=>{tap=tracking=null;actor.redraw()},passive);
  screen.addEventListener('pointerup',event=>{
    if(tracking){tracking.until=performance.now()+450;actor.redraw()}
    if(tap?.id!==event.pointerId)return;
    const start=tap;tap=null;
    if(!visible||dragging&&!wide||reducedMotion.matches||!inside(event)||
       Math.hypot(event.clientX-start.x,event.clientY-start.y)>4||event.timeStamp-start.t>280)return;
    stopShy();
    shyTimer=setTimeout(()=>{
      if(actor.mode!=='idle')return;
      eyes.classList.add('is-shy');shyTimer=setTimeout(stopShy,450);
    },318);
  },passive);
  screen.addEventListener('keydown',activity,passive);
  reducedMotion.addEventListener('change',activity);
  $('#island').addEventListener('pillannounce',({detail})=>{
    if(/权限|管理员|拒绝|未获|不允许/.test(detail.text))react('confused');
  });
  trackpad.addEventListener('zoomrestore',()=>react('wink'));
  actor.mount({render:draw,react,reset,measure:queueLayout,hide:()=>sky.layout(null)});
  return sky;
}

export function windowSwitch(close,restoreTarget,enter){
  const layer=$('#switchMotion'),tray=$('#filmstripTray'),plane=$('#plane');
  const stage=$('#stage'),frozen=document.createElement('canvas');
  frozen.id='switchStill';
  frozen.hidden=true;
  plane.before(frozen);
  const still=frozen.getContext('2d');
  const symbol=layer.querySelector('.switch-symbol'),screen=$('#screen'),actor=character(screen);
  let session,reveal;
  function removeArtwork(s){
    layer.hidden=true;
    delete layer.dataset.origin;
    symbol.removeAttribute('style');
    symbol.replaceChildren();
    delete tray.dataset.switchSource;
    s?.sourceButton?.classList.remove('switch-source');
    for(const button of tray.querySelectorAll('.switch-source'))button.classList.remove('switch-source');
  }
  function clearReveal(){
    reveal?.cancel();reveal=null;
    plane.classList.remove('switch-concealed');
    frozen.hidden=true;
    frozen.width=frozen.height=0;
  }
  function cancel(keepPicture=false){
    const old=session;session=null;
    $('#work').classList.remove('preparing');
    actor.cancel(old?.visualSerial);
    removeArtwork(old);
    if(!keepPicture)clearReveal();
  }
  function freeze(){
    reveal?.cancel();reveal=null;
    if(frozen.hidden){
      const source=plane.querySelector('#videoStage :is(canvas,video):not([hidden])');
      if(!source)return;
      const width=source.videoWidth||source.width,height=source.videoHeight||source.height;
      if(!width||!height)return;
      const box=stage.getBoundingClientRect(),image=source.getBoundingClientRect();
      if(!box.width||!box.height||!image.width||!image.height)return;
      const density=Math.max(1,Math.min(devicePixelRatio||1,3,Math.max(width/image.width,height/image.height)));
      frozen.width=Math.round(box.width*density);frozen.height=Math.round(box.height*density);
      still.scale(density,density);
      still.drawImage(source,image.left-box.left,image.top-box.top,image.width,image.height);
      frozen.hidden=false;
    }
    plane.classList.add('switch-concealed');
  }
  function showPicture(s){
    if(!s.ready||!s.released||s.revealed)return;
    s.revealed=true;
    plane.classList.remove('switch-concealed');
    s.onReveal?.();
    if(reducedMotion.matches){clearReveal();return}
    reveal=plane.animate([{opacity:0},{opacity:1}],
      {duration:280,easing:'cubic-bezier(.22,.7,.18,1)'});
    reveal.finished.then(()=>{
      if(session!==s)return;
      clearReveal();
    },()=>{});
  }
  // Close the selector at the top of the swing. Until then it remains
  // usable, so another choice can replace the animation and media request.
  function release(s,skipClose=false){
    if(session!==s||s.released)return;
    s.released=true;
    if(s.home){
      $('#work').classList.remove('preparing');
      enter();
    }
    if(!s.composing&&!skipClose)close();
    if(s.ready){s.layout?.();s.layout=s.preview=null}
    showPicture(s);
  }
  tray.addEventListener('sheetclose',()=>{
    if(!session||session.released)return;
    const id=session.previous;
    cancel(true);
    session={id,released:true};
    restoreTarget(id);
  });
  reducedMotion.addEventListener('change',()=>{
    if(!reducedMotion.matches||!session)return;
    release(session);
    if(session?.revealed)clearReveal();
  });
  function snapshot(badge){
    const app=badge?.getBoundingClientRect();
    if(!app?.width)return;
    const copy=badge.cloneNode(true),pixels=badge.querySelector('canvas'),style=getComputedStyle(badge);
    if(pixels)copy.querySelector('canvas').getContext('2d').drawImage(pixels,0,0);
    Object.assign(copy.style,{transform:'none',fontSize:style.fontSize,borderRadius:style.borderRadius});
    return {app,copy,layoutKey:actor.layoutKey,composing:actor.context.composer};
  }
  function play(id,badge,previousTarget,dockIcon,origin,rect,capture){
    const previous=session&&!session.released?session.previous:previousTarget;
    cancel(true);
    const source=capture||snapshot(badge),app=rect||source?.app;
    const composing=origin==='notification'&&(source?.composing||actor.context.composer);
    const home=screen.classList.contains('landing');
    if(home&&origin==='notification')origin='picker';
    const picker=origin==='picker',box=screen.getBoundingClientRect();
    const widePicker=!home&&picker&&isHorizontalSplit($('#work'));
    const frame=(home?$('.c-top'):stage).getBoundingClientRect();
    const grip=$(home?'#homeGrip':'#split').getBoundingClientRect();
    const rim=home?$('#windowHome'):picker?tray:$('#seamEyes'),edge=rim.getBoundingClientRect();
    const radius=picker?parseFloat(getComputedStyle(tray).borderTopLeftRadius)||0:actor.context.radius;
    const center=grip.left+grip.width/2-box.left;
    const seam=(home&&app?Math.min(edge.top,app.top-20):picker?edge.top:edge.bottom)-box.top;
    const local=r=>({left:r.left-box.left,top:r.top-box.top,width:r.width,height:r.height});
    if(!home)freeze();
    const s=session={id,previous,released:false,ready:false,composing,home};
    if(!source||source.layoutKey!==actor.layoutKey||!app?.width||!grip.height||
        !home&&picker&&!tray.classList.contains('is-shown'))return release(s);
    const rest=actor.context;
    actor.patch({center,seam});
    s.visualSerial=actor.select({type:'select',origin,home,wide:widePicker,
      app:local(app),frame:local(frame),composing},{
      radius,
      render(pose){
        if(s!==session||s.visualSerial!==pose.serial)return;
        const p=pose.icon;
        if(p){
          if(picker&&!s.caught){
            s.caught=true;
            tray.dataset.switchSource=s.sourceButton?.dataset.artworkKey||'';
            s.sourceButton?.classList.add('switch-source');
            for(const button of tray.querySelectorAll('[data-artwork-key]'))
              if(button.dataset.artworkKey===tray.dataset.switchSource)button.classList.add('switch-source');
          }
          const {x:px,y:py}=p;
          symbol.style.transform='translate3d('+px+'px,'+py+'px,0) rotate('+p.angle+'deg) scale('+p.sx+','+p.sy+')';
          symbol.style.opacity=p.opacity;
        }else symbol.style.opacity=0;
        if(pose.release)release(s);
      },
      end(context){
        if(s!==session)return;
        s.visualSerial=null;
        removeArtwork(s);
        if(!s.interrupted)release(s,context.subpage||context.composer);
      }
    });
    actor.patch({center:rest.center,seam:rest.seam});
    if(s.visualSerial==null)return release(s);
    if(home)$('#work').classList.add('preparing');
    s.sourceButton=picker?badge.parentElement:null;
    symbol.replaceChildren(dockIcon||source.copy);
    const pivot=picker?pickerGrip(app.height):8;
    Object.assign(symbol.style,{width:app.width+'px',height:app.height+'px',left:-app.width/2+'px',top:-pivot+'px',transformOrigin:'50% '+pivot+'px',opacity:0});
    layer.dataset.origin=composing?'composer':origin;
    layer.hidden=false;
  }

  // A pointer can replace a pending choice. Keep the picker open until its
  // next selection or dismissal; neither the old icon nor a timer owns it.
  screen.addEventListener('pointerdown',()=>{
    const s=session;
    if(s?.visualSerial==null)return;
    s.interrupted=tray.classList.contains('is-shown');
    actor.cancel(s.visualSerial);
  },{capture:true,passive:true});
  return {play,snapshot,cancel,get entering(){return session?.home&&!session.released},get holding(){return !frozen.hidden},get blocking(){return !!session&&!session.revealed},
    get playing(){return !!session&&!session.released},
    layout(id,commit,prepare){
      if(session?.id===id&&!session.released){
        session.layout=commit;
        return session.preview??=prepare();
      }
      commit();
    },present(id,onReveal){
    const s=session;
    if(!s||s.id!==id||s.revealed)return;
    s.onReveal=onReveal;
    s.ready=true;
    if(s.released)showPicture(s);
  }};
}

// Keep coordinates continuous across the loop seam. The track owns translation,
// each slide owns only its loop offset and the badge owns scale.
function createWheel(wheel,track,slides,initial,settle,actor){
  let owner;
  const release=()=>{actor.cancel(owner);owner=null};
  const count=slides.length,loop=count>=5,events=new AbortController(),signal=events.signal;
  let step=slides[0].getBoundingClientRect().width,center=(wheel.clientWidth-step)/2;
  let x=initial,target=x,v=0,last=0,frame=0,drag,blockClick=false,visible=new Set();
  const index=n=>loop?(n%count+count)%count:Math.max(0,Math.min(count-1,n));
  function draw(){
    track.style.transform='translate3d('+(center-x*step)+'px,0,0)';
    const next=new Set();
    for(let n=Math.round(x)-2;n<=Math.round(x)+2;n++){
      const i=index(n);
      if(!loop&&n!==i)continue;
      next.add(i);
      const slide=slides[i],d=Math.abs(x-n);
      if(!visible.has(i))slide.style.visibility='';
      slide.style.transform=n===i?'none':'translate3d('+((n-i)*step)+'px,0,0)';
      slide.firstElementChild.style.transform=d<.001?'none':'scale('+Math.max(.35,1/(1+.68*d**1.65))+')';
    }
    for(const i of visible)if(!next.has(i))slides[i].style.visibility='hidden';
    visible=next;
  }
  function finish(){
    actor.drop(frame);release();frame=0;v=0;last=0;
    x=target=index(target);draw();
    settle(target);
  }
  function tick(now){
    frame=0;
    if(drag){
      if(drag.locked&&wheel.closest('#filmstripTray'))owner=actor.send({type:'carousel_drag',value:drag.start-drag.position});
      x=drag.position;draw();return;
    }
    const dt=Math.max(0,(now-last)/1000),y=x-target,b=v+28*y,q=Math.exp(-28*dt);
    x=target+(y+b*dt)*q;v=(v-28*b*dt)*q;last=now;
    if(Math.abs(x-target)*step<.2&&Math.abs(v)*step<4)return finish();
    draw();frame=actor.queue(tick);
  }
  function snap(n,speed=0){
    target=loop?n:index(n);v=speed;
    if(reducedMotion.matches||document.hidden||Math.abs(x-target)<.001&&!v)return finish();
    last=performance.now();
    if(!frame)frame=actor.queue(tick);
  }
  function scrollTo(i){
    if(!drag)snap(loop?i+Math.round((x-i)/count)*count:i);
  }
  function cancel(){
    if(!drag&&!frame)return;
    if(drag&&wheel.hasPointerCapture(drag.id))wheel.releasePointerCapture(drag.id);
    drag=null;target=Math.round(x);finish();
  }
  wheel.addEventListener('pointerdown',e=>{
    blockClick=false;
    if(!e.isPrimary||drag){cancel();return}
    if(e.button!==0)return;
    actor.drop(frame);release();frame=0;
    drag={id:e.pointerId,start:x,position:x,x:e.clientX,y:e.clientY,samples:[[e.timeStamp,e.clientX]]};
  },{signal});
  function sample(e){
    const d=drag,dx=e.clientX-d.x,dy=e.clientY-d.y;
    if(!d.locked){
      if(Math.hypot(dx,dy)<6)return;
      if(Math.abs(dx)<=1.3*Math.abs(dy)){
        if(Math.abs(dy)>1.3*Math.abs(dx)||Math.hypot(dx,dy)>=12)cancel();
        return;
      }
      blockClick=d.locked=true;
      if(wheel.isConnected&&e.type==='pointermove')wheel.setPointerCapture(d.id);
    }
    const p=d.start-dx/step,bound=index(p),over=p-bound;
    d.position=loop?p:bound+Math.sign(over)*.55*(1-Math.exp(-Math.abs(over)/.55));
    const samples=d.samples,t=e.timeStamp,u=e.clientX,prev=samples.at(-1);
    if(prev[1]!==u){
      const direction=Math.sign(u-prev[1]);
      if(d.dir&&direction!==d.dir&&Math.abs(u-d.extreme)>4){
        samples.splice(0,samples.length-1);d.dir=direction;
      }
      if(!d.dir||d.dir===direction){d.extreme=u;d.dir=direction}
      if(t>prev[0])samples.push([t,u]);
    }
    while(samples.length>1&&t-samples[0][0]>70)samples.shift();
  }
  wheel.addEventListener('pointermove',e=>{
    if(drag?.id!==e.pointerId)return;
    for(const p of e.getCoalescedEvents?.()||[]){if(!drag)return;sample(p)}
    if(drag)sample(e);
    if(drag?.locked&&!frame)frame=actor.queue(tick);
  },{signal});
  window.addEventListener('pointerup',e=>{
    if(drag?.id!==e.pointerId)return;
    if(drag.locked)sample(e);
    const d=drag;drag=null;release();
    if(!d.locked){snap(Math.round(x));return}
    x=d.position;
    const [t,a]=d.samples[0],[end,z]=d.samples.at(-1);
    const speed=end>t&&e.timeStamp-end<70?Math.max(-3200,Math.min(3200,(a-z)*1000/(end-t)))/step:0;
    snap(Math.round(x+Math.max(-4,Math.min(4,speed*.155))),speed);
  },{signal});
  wheel.addEventListener('click',e=>{
    if(blockClick&&e.detail){e.preventDefault();e.stopImmediatePropagation();blockClick=false}
  },{capture:true,signal});
  window.addEventListener('pointercancel',e=>{if(e.pointerId===drag?.id)cancel()},{signal});
  // Touch implicitly captures the slide. Its loss bubbles here when the
  // wheel takes capture, before the wheel's own gotpointercapture.
  wheel.addEventListener('lostpointercapture',e=>{
    if(e.target===wheel&&e.pointerId===drag?.id)cancel();
  },{signal});
  reducedMotion.addEventListener('change',cancel,{signal});
  for(const event of ['blur','orientationchange'])window.addEventListener(event,cancel,{signal});
  document.addEventListener('visibilitychange',cancel,{signal});
  const observer=new ResizeObserver(()=>{
    const width=slides[0].getBoundingClientRect().width,mid=(wheel.clientWidth-width)/2;
    if(width&&(width!==step||center!==mid)){step=width;center=mid;cancel();draw()}
  });
  observer.observe(wheel);
  slides.forEach(s=>s.style.visibility='hidden');draw();
  return {scrollTo,scrollPrev:()=>scrollTo(target-1),scrollNext:()=>scrollTo(target+1),
    selectedScrollSnap:()=>index(target),get busy(){return !!(drag||frame)},
    destroy(){events.abort();observer.disconnect();actor.drop(frame);release();track.style.transform=''}};
}

export function directory(select,command,actor,refreshCatalog=()=>{}){
  const list=$('#choices'),search=$('#windowSearch');
  let rows=[],current='',session,landing,carousel,focusedKey;
  const isScreen=w=>w.kind?w.kind==='display':/^(整个桌面|屏幕)/.test(w.label);
  const groupKey=w=>w.kind==='tray'?w.id:isScreen(w)?'display':w.appKey?'key:'+w.appKey:w.app?'app:'+w.app:w.iconPng?'icon:'+w.iconPng:'other';
  const title=w=>isScreen(w)?(w.title||w.label||'整个桌面').replace(/^整个桌面 · /,'').split(' · ')[0]:w.title||w.label||w.app||'未命名窗口';
  function clear(){focusedKey=undefined}
  function enter(w,button){
    if(!rows.some(row=>row.id===w.id&&row.control!==false)||document.hidden)return;
    const badge=button.querySelector('.win-icon')||
      track.querySelector(`[data-artwork-key="${CSS.escape(groupKey(w))}"] > .win-icon`);
    select(w.id,badge,'picker');
  }
  // Keep the very same controls on the landing page and in the switcher.
  // This way selection, refresh, permissions and search always share a catalogue.
  const page=$('#screen'),home=$('#windowHome'),tray=$('#filmstripTray'),pick=$('#pick');
  const refresh=$('#refresh'),handle=tray.querySelector('.sh-handle');
  const island=$('#island'),capsule=$('#searchCapsule'),searchClose=$('#searchClose');
  const controls=el('window-filters'),wheel=el('app-wheel'),track=el('app-track');
  const searchDock=el('window-search-dock');
  const caption=el('app-caption'),results=el('win-index');
  const find=button('icon-button window-find','',submitSearch);
  find.setAttribute('aria-label','搜索窗口');
  find.setAttribute('aria-expanded','false');
  find.setAttribute('aria-controls',search.id);
  find.append(icon('search'));
  searchDock.append(find);
  controls.append(refresh);
  wheel.append(track);
  wheel.setAttribute('role','group');
  wheel.setAttribute('aria-label','切换应用');
  caption.setAttribute('aria-live','polite');
  list.append(wheel,caption,results);
  const searchSheet=()=>landing?home:tray;
  const searchOpen=()=>searchSheet().classList.contains('searching');
  function syncSearchCapsule(open){
    island.classList.toggle('is-search',open);
    capsule?.setAttribute('aria-hidden',String(!open));
    search.inert=!open;
    search.tabIndex=open?0:-1;
    if(open)island.dispatchEvent(new Event('searchchange'));
  }
  search.inert=true;search.tabIndex=-1;
  if(searchClose)searchClose.onclick=()=>showSearch(false);
  function showSearch(open,focus=true){
    if(searchOpen()===open)return;
    if(open)refreshCatalog();
    searchSheet().classList.toggle('searching',open);
    if(!open){search.blur();search.value=''}
    syncSearchCapsule(open);
    find.setAttribute('aria-expanded',String(open));
    film();
    if(focus)(open?search:find).focus({preventScroll:true});
  }
  function submitSearch(){
    if(!searchOpen())showSearch(true);
    else if(!search.value.trim())showSearch(false);
    else find.focus({preventScroll:true});
  }
  const withinSearch=node=>searchDock.contains(node)||results.contains(node)||
    island.contains(node);
  let keepSearch=false;
  page.addEventListener('pointerdown',e=>{
    if(e.isPrimary&&e.button===0)keepSearch=withinSearch(e.target)||handle.contains(e.target);
  },true);
  page.addEventListener('focusout',e=>{
    // A touch can blur the input without reporting its next focus target.
    // Leave the result nodes in place until the click or scroll has landed.
    if(withinSearch(e.target)&&!withinSearch(e.relatedTarget)&&!keepSearch)showSearch(false,false);
  });
  page.addEventListener('click',e=>{
    keepSearch=false;
    const path=e.composedPath();
    if(!path.includes(searchDock)&&!(path.includes(results)&&e.target.closest('.win-row')))showSearch(false,false);
  });
  page.addEventListener('keydown',e=>{
    keepSearch=false;
    if(e.isComposing||e.keyCode===229||!searchOpen())return;
    if(e.key==='Escape'){e.preventDefault();showSearch(false)}
    else if(e.key==='Enter'&&e.target===search){e.preventDefault();submitSearch()}
  });
  function mount(atHome){
    if(landing===atHome)return;
    const changing=landing!==undefined;
    const sharedArch=landing&&!atHome&&viewportOrientation()==='portrait';
    const formerTop=sharedArch?home.getBoundingClientRect().top:0;
    const bar=$('#bar');
    bar.classList.remove('landing-arch-enter');
    if(landing!==undefined)showSearch(false,false);
    landing=atHome;
    search.value='';
    page.classList.toggle('landing',landing);
    (landing?$('.c-top'):bar).prepend($('#seamEyes'));
    home.classList.remove('searching');
    tray.classList.remove('searching');
    syncSearchCapsule(false);search.tabIndex=-1;
    if(landing){
      const apps=$('#appList');
      apps.before(searchDock);
      apps.append(controls,list);
    }else{
      tray.append(searchDock,controls,list);
    }
    if(changing){
      if(sharedArch){
        const offset=formerTop-bar.getBoundingClientRect().top;
        bar.style.setProperty('--landing-arch-offset',Math.max(54,offset)+'px');
        bar.classList.add('landing-arch-enter');
      }
      const panel=landing?home:$('#videoStage');
      motion(panel,[
        {clipPath:'inset(7% 1% 0 round var(--arch))',opacity:.86},
        {clipPath:'inset(0 round 0px)',opacity:1}
      ],'--dur-sheet');
    }
  }
  mount(true);

  // Decode only bounded icons supplied with this computer's authenticated list.
  // Reuse decoded pixels on search and when a window moves into the header.
  const symbols=new Map();
  // A larger status packet can leave less space for PNGs on the next list.
  // Keep a better image only for the same approved target and unchanged icon.
  const native=new Map(),failed=new Set();
  let pull,scheduled,queued;
  const artKey=w=>w.artId+':'+w.artRevision;
  function cancelArt(){
    clearTimeout(pull?.timer);clearTimeout(scheduled);scheduled=pull=null;
  }
  function scheduleArt(){
    if(pull||scheduled||document.hidden||carousel?.busy||!command)return;
    scheduled=setTimeout(()=>{
      scheduled=null;
      if(pull||carousel?.busy||document.hidden)return;
      const apps=[...new Set(rows.map(groupKey))],at=Math.max(0,apps.indexOf(focusedKey));
      const near=[0,-1,1,-2,2].map(n=>apps[(at+n+apps.length)%apps.length]);
      const eligible=w=>w?.artId&&w.artRevision&&!native.has(artKey(w))&&!failed.has(artKey(w));
      const row=[rows.find(w=>w.id===current),...near.map(k=>rows.find(w=>groupKey(w)===k))].find(eligible);
      if(!row)return;
      pull={artId:row.artId,revision:row.artRevision,key:artKey(row),offset:0,data:''};
      nextChunk();
    },40);
  }
  function abandon(){
    if(pull)failed.add(pull.key);
    cancelArt();scheduleArt();
  }
  function nextChunk(){
    if(!pull)return;
    const {artId,revision,offset}=pull;
    if(!command({type:'art',artId,revision,offset}))return abandon();
    pull.timer=setTimeout(abandon,4000);
  }
  async function receive(m){
    const job=pull;
    if(!job||m.artId!==job.artId||m.revision!==job.revision||m.offset!==job.offset)return;
    clearTimeout(job.timer);
    const size=Math.min(12288,m.total-m.offset);
    if(!Number.isInteger(m.total)||m.total>320*1024||size<=0||job.total&&job.total!==m.total||
       typeof m.data!=='string'||m.data.length!==4*Math.ceil(size/3))return abandon();
    job.total=m.total;job.data+=m.data;job.offset+=size;
    if(job.offset<job.total){job.timer=setTimeout(nextChunk,12);return}
    if(![192,256].includes(iconEdge(job.data)))return abandon();
    const image=await artwork(job.data,437000);
    if(job!==pull)return;
    if(!image)return abandon();
    if(native.size>=24)native.delete(native.keys().next().value);
    native.set(job.key,image);pull=null;publish();scheduleArt();
  }
  function paintBadge(badge,image){
    if(!image||!badge.isConnected||carousel?.busy)return;
    const canvas=image.canvas.cloneNode();
    canvas.getContext('2d').drawImage(image.canvas,0,0);
    badge.classList.remove('fallback','pale','ink');
    badge.classList.add('has-artwork');
    if(image.contrast)badge.classList.add(image.contrast);
    badge.replaceChildren(canvas);
  }
  function publish(){
    if(carousel?.busy)return;
    for(const badge of page.querySelectorAll('.win-icon[data-source]')){
      const row=rows.find(w=>w.id===badge.dataset.source);
      if(!row)continue;
      const image=native.get(artKey(row))||badge.pendingArt;
      if(image&&badge.painted!==image){paintBadge(badge,image);badge.painted=image}
      badge.pendingArt=null;
    }
  }
  document.addEventListener('visibilitychange',()=>document.hidden?cancelArt():scheduleArt());
  function artwork(data,limit){
    if(typeof data!=='string'||data.length>limit||!data.startsWith('iVBORw0KGgo'))return;
    if(!symbols.has(data)){
      // Up to 48 decoded PNGs (at most 12 MiB of RGBA). Release bitmap handles
      // and object URLs in decode, retaining just the rendered source canvas.
      if(symbols.size>=48)symbols.delete(symbols.keys().next().value);
      symbols.set(data,decodeIcon(data).catch(()=>null));
    }
    return symbols.get(data);
  }
  const pinKey=()=> 'nx.pins.'+(session?.sourceRef||session?.hostName||location.host);
  function readPins(){
    try{return JSON.parse(localStorage.getItem(pinKey())||'[]').slice(0,3)}catch{return []}
  }
  function identity(w){
    if(w.kind==='tray')return appArtwork(title(w),w.iconDataUrl,'win-icon tray-art');
    const badge=el('win-icon');
    badge.setAttribute('aria-hidden','true');
    if(isScreen(w)){
      badge.classList.add('windows');
      badge.append(icon('windows'));
      return badge;
    }
    badge.dataset.source=w.id;
    badge.classList.add('fallback');
    badge.textContent=Array.from((w.app||w.label||w.title||'').trim())[0]?.toUpperCase()||'·';
    // The desktop sends a single larger image per app. Keep the original
    // per-window PNG as fallback for old computers and damaged artwork.
    const key=groupKey(w);
    const shared=key!=='other'&&rows.find(row=>row.iconPngHd&&groupKey(row)===key);
    const large=artwork(shared?.iconPngHd,16384);
    const small=()=>artwork(w.iconPng||(key!=='other'&&rows.find(r=>r.iconPng&&groupKey(r)===key)?.iconPng),3200);
    const picture=large?large.then(image=>image||small()):small();
    Promise.resolve(native.get(artKey(w))||picture).then(image=>{
      if(!badge.isConnected)return;
      badge.pendingArt=native.get(artKey(w))||image;
      if(!carousel?.busy&&badge.pendingArt){
        paintBadge(badge,badge.pendingArt);
        badge.painted=badge.pendingArt;badge.pendingArt=null;
      }
    });
    return badge;
  }
  function markArtwork(button,key){
    button.dataset.artworkKey=key;
    button.classList.toggle('switch-source',tray.dataset.switchSource===key);
  }
  let rowTiming;
  function revealRows(){
    results.scrollTop=0;
    caption.style.opacity=results.style.opacity='';
    if(reducedMotion.matches)return;
    motion(caption,[{opacity:.4,transform:'translateY(4px)'},{opacity:1,transform:'none'}],rowTiming.caption);
    motion(results,[{opacity:.2,transform:'translateY(7px)'},{opacity:1,transform:'none'}],rowTiming.results);
  }
  function showRows(items,withIcons,animate=false,trayItems=[]){
    const content=document.createDocumentFragment();
    for(const w of items){
      const active=w.id===current,b=button('target-item fs-card win-row','',event=>enter(w,event.currentTarget));
      b.dataset.target=w.id;
      b.disabled=w.control===false;
      if(active)b.setAttribute('aria-current','true');
      if(withIcons){
        markArtwork(b,'window:'+w.id);
        b.append(identity(w));
      }
      const name=el('target-name',title(w),'span');
      if(withIcons&&w.app&&w.app!==title(w))name.append(el('window-title',w.app,'small'));
      b.append(name);
      if(w.app&&!isScreen(w)&&w.kind!=='tray'){
        const pin=el('pin-app',readPins().includes(w.app)?'★':'☆','span');
        pin.setAttribute('aria-label','固定 '+w.app);
        pin.onclick=e=>{
          e.stopPropagation();
          const old=readPins(),pins=old.filter(a=>a!==w.app);
          if(!old.includes(w.app))pins.unshift(w.app);
          try{localStorage.setItem(pinKey(),JSON.stringify(pins.slice(0,3)))}catch{return}
          update(rows,current);pin.textContent=pins.includes(w.app)?'★':'☆';
        };
        b.append(pin);
      }
      if(isScreen(w)){
        const size=w.title?.match(/\d+ × \d+$/)?.[0];
        if(size)b.append(el('resolution',size,'small'));
      }
      b.append(icon(active?'check':'launch'));
      content.append(b);
    }
    if(trayItems.length){
      const group=el('tray-group');
      group.append(el('tray-heading','托盘应用'));
      for(const w of trayItems){
        const b=button('target-item fs-card win-row tray-row','',event=>enter(w,event.currentTarget));
        b.dataset.target=w.id;
        b.append(identity(w),el('target-name',title(w),'span'),icon('launch'));
        group.append(b);
      }
      content.append(group);
    }
    if(!items.length&&!trayItems.length)
      content.append(el('empty-windows',search.value.trim()?'没有匹配的窗口':'暂无可选窗口'));
    results.replaceChildren(content);
    if(animate&&!reducedMotion.matches){
      // Measure the new list only after the snap frame has committed.
      caption.style.opacity=results.style.opacity='0';
      actor.queue(revealRows,true);
    }else{
      actor.drop(revealRows);
      caption.style.opacity=results.style.opacity='';
      results.scrollTop=0;
    }
  }
  function matches(){
    const query=search.value.trim().toLocaleLowerCase();
    const matchesRow=w=>[title(w),w.label,w.app,w.kind==='tray'?'托盘':'']
      .join(' ').toLocaleLowerCase().includes(query);
    showRows(rows.filter(w=>w.kind!=='tray'&&matchesRow(w)),true,false,
      rows.filter(w=>w.kind==='tray'&&matchesRow(w)));
  }
  function film(){
    if(carousel?.busy)return;
    carousel?.destroy();
    carousel=null;
    track.replaceChildren();
    const searching=(landing?home:tray).classList.contains('searching');
    controls.hidden=!!rows.length;
    find.disabled=!rows.length;
    const windowRows=rows.filter(w=>w.kind!=='tray'),trayRows=rows.filter(w=>w.kind==='tray');
    wheel.hidden=caption.hidden=searching||!windowRows.length||!window.ResizeObserver||!window.IntersectionObserver;
    $('#appCount').textContent=String(windowRows.length);
    if(wheel.hidden){matches();return}

    // A desktop lacking app metadata still exposes every window in one group.
    const groups=new Map();
    for(const w of windowRows){
      const key=groupKey(w);
      if(!groups.has(key))groups.set(key,{key,items:[],name:isScreen(w)?'整个桌面':w.app||'应用窗口'});
      groups.get(key).items.push(w);
    }
    const apps=[...groups.values()].sort((a,b)=>Number(a.key==='display')-Number(b.key==='display'));
    if(!apps.length){wheel.hidden=caption.hidden=true;matches();return}
    const count=apps.length;
    const activeKey=groups.has(focusedKey)?focusedKey:apps[0].key;
    // With too few applications for continuous looping, give the first
    // application a visible neighbour on each side wherever possible.
    if(count===3||count===4)apps.unshift(apps.pop());
    const initial=apps.findIndex(app=>app.key===activeKey);
    const slides=apps.map((app,i)=>{
      const slide=button('app-slide','',()=>{
        if(slide.getAttribute('aria-pressed')==='true'&&app.items.length===1)enter(app.items[0],slide);
        else carousel?.scrollTo(i);
      });
      markArtwork(slide,app.key);
      slide.setAttribute('aria-label',app.name+'，'+app.items.length+(app.key==='display'?' 个屏幕':' 个窗口'));
      slide.append(identity(app.items.find(w=>w.iconPng)||app.items[0]));
      track.append(slide);
      return slide;
    });
    let focused;
    function tabStops(){
      if(!track.contains(slides[focused]))return;
      for(const [i,item] of slides.entries())if(item.tabIndex!==(i===focused?0:-1))item.tabIndex=i===focused?0:-1;
    }
    function focusGroup(index,animate){
      const app=apps[index];
      focusedKey=app.key;
      focused=index;
      if(animate)actor.queue(tabStops,true);
      else tabStops();
      slides.forEach((item,i)=>item.setAttribute('aria-pressed',String(i===index)));
      caption.textContent=app.name;
      showRows(app.items,app.key==='other',animate,trayRows);
    }
    focusGroup(initial,false);
    if(count<2||(!landing&&tray.hidden)||!wheel.clientWidth)return;
    const tokens=getComputedStyle(document.documentElement);
    const timing=ease=>({duration:parseFloat(tokens.getPropertyValue('--dur-ui')),
      easing:tokens.getPropertyValue(ease).trim()});
    rowTiming={caption:timing('--ease-standard'),results:timing('--ease-spring')};
    carousel=createWheel(wheel,track,slides,initial,index=>{
      if(queued){
        const fresh=queued;queued=null;focusedKey=apps[index].key;
        update(...fresh);
        if(!slides[index].isConnected)return;
      }
      if(slides[index].getAttribute('aria-pressed')!=='true')focusGroup(index,true);
      publish();scheduleArt();
    },actor);
  }
  // The control handshake may arrive before the first visible layout.
  if(window.ResizeObserver)new ResizeObserver(()=>{
    if(!carousel&&track.childElementCount>1&&wheel.clientWidth&&(landing||!tray.hidden))film();
  }).observe(wheel);
  wheel.addEventListener('keydown',e=>{
    if(!carousel)return;
    if(e.key==='ArrowLeft')carousel.scrollPrev();
    else if(e.key==='ArrowRight')carousel.scrollNext();
    else if(e.key==='Home')carousel.scrollTo(0);
    else if(e.key==='End')carousel.scrollTo(track.children.length-1);
    else return;
    e.preventDefault();
    track.children[carousel.selectedScrollSnap()].focus({preventScroll:true});
  });
  let searchRefresh;
  search.oninput=()=>{
    matches();
    clearTimeout(searchRefresh);
    searchRefresh=setTimeout(()=>{if(searchOpen())refreshCatalog()},200);
  };
  tray.addEventListener('sheetclose',()=>{
    if(!landing)showSearch(false,false);
    const selected=rows.find(w=>w.id===current);
    focusedKey=selected&&groupKey(selected);
  });
  async function notificationArt(message,app){
    const normalize=value=>typeof value==='string'?value.trim().toLowerCase().replace(/\.exe$/,''):'';
    const names=[app,message.process].map(normalize).filter(Boolean);
    const candidates=rows.filter(w=>!isScreen(w));
    const exact=candidates.find(w=>w.id===message.windowId)||candidates.find(w=>w.id===message.trayAppId);
    const matches=candidates.filter(w=>(exact&&groupKey(exact)!=='other'&&groupKey(w)===groupKey(exact))||
      (message.appKey&&w.appKey===message.appKey)||[w.app,w.process,w.label].some(v=>names.includes(normalize(v))));
    const sources=[...new Set([exact,...matches].filter(Boolean))];
    for(const row of sources){
      const image=native.get(artKey(row))||await artwork(row.iconPngHd,16384);
      if(image)return image;
    }
    for(const row of sources){
      const png=row.iconDataUrl?.startsWith('data:image/png;base64,')?row.iconDataUrl.slice(22):row.iconPng;
      const image=await artwork(png,100000);
      if(image)return image;
    }
  }
  return {notificationArt,clear,film,showSearch,identity,receive,update,bind(next){
    if(session?.csrf!==next.csrf||session?.hostName!==next.hostName){clear();symbols.clear();native.clear();failed.clear();cancelArt();queued=null;rows=[]}
    session={hostName:next.hostName,csrf:next.csrf,sourceRef:next.sourceRef};
  }};
  function update(items,selected,fallbackTitle=''){
    if(pull&&!items.some(w=>artKey(w)===pull.key))cancelArt();
    if(carousel?.busy){
      if(selected===current&&items.length&&(!current||items.some(w=>w.id===current&&w.control!==false))){
        queued=[items,selected,fallbackTitle];return;
      }
      queued=null;carousel.destroy();carousel=null;
    }
    if(failed.size>48)failed.clear();
    scheduleArt();
    const changed=selected&&selected!==current;
    const pins=readPins();
    const rank=w=>w.kind==='tray'?5:pins.includes(w.app)?pins.indexOf(w.app):4;
    items=[...items].sort((a,b)=>rank(a)-rank(b));
    items=items.map(w=>{
      if(!w.iconPng||isScreen(w))return w;
      const old=rows.find(r=>r.id===w.id&&r.app===w.app&&r.artRevision===w.artRevision&&r.iconPng===w.iconPng);
      return old?.iconPngHd&&iconEdge(old.iconPngHd)>iconEdge(w.iconPngHd)?{...w,iconPngHd:old.iconPngHd}:w;
    });
    const sameRows=selected===current&&items.length===rows.length&&items.every((w,i)=>
      ['id','kind','app','label','title','control','primary','iconDataUrl'].every(k=>w[k]===rows[i][k])&&groupKey(w)===groupKey(rows[i]));
    const changedIcons=new Set(items.filter((w,i)=>!sameRows||w.iconPng!==rows[i].iconPng||
      w.iconPngHd!==rows[i].iconPngHd||w.artRevision!==rows[i].artRevision).map(groupKey));
    const same=sameRows&&!changedIcons.size;
    rows=items;current=selected;
    mount(!current);
    const target=rows.find(w=>w.id===selected);
    if(target&&(changed||!page.classList.contains('choosing')))focusedKey=groupKey(target);
    if(!same){
      const apps=$('#fullApps');
      apps.replaceChildren(...rows.filter(w=>w.kind!=='tray'&&w.control!==false).map(w=>{
        const item=button('full-app','',()=>select(w.id,item.firstElementChild,'fullscreen'));
        item.dataset.target=w.id;
        item.setAttribute('aria-label',title(w));
        item.setAttribute('aria-pressed',String(w.id===current));
        item.append(identity(w));
        return item;
      }));
    }
    const mark=$('#activeIcon');
    if(!same)mark.replaceChildren(...(target?[identity(target)]:[]));
    $('#cTargetName').textContent=target?title(target):fallbackTitle||'选择窗口';
    if(changed)motion($('#pick .target-face'),[
      {opacity:.55,transform:'translateY(3px) scale(.96)'},{opacity:1,transform:'none'}
    ],'--dur-ui','--ease-spring');
    if(!sameRows||!results.childElementCount)film();
    else if(!same){
      // Shell artwork may arrive after the first list. Preserve the live
      // carousel, scale and scroll position underneath a moving finger.
      for(const badge of list.querySelectorAll('.win-icon[data-source]')){
        const row=rows.find(w=>w.id===badge.dataset.source);
        if(!row||!changedIcons.has(groupKey(row)))continue;
        const replacement=identity(row);
        replacement.style.transform=badge.style.transform;
        badge.replaceWith(replacement);
      }
    }
  }
}

export function scanPairing(){
  const sheet=$('#pairSheet'),start=$('#startScan'),video=$('#scanPreview'),input=$('#pairLink'),
    message=$('#scanMessage'),camera=$('#pairCamera');
  const canScan=()=>!!(window.BarcodeDetector&&navigator.mediaDevices?.getUserMedia);
  let stream,sequence=0;
  function state(value){if(camera)camera.dataset.state=value}
  function stop(clear=true){
    sequence++;
    stream?.getTracks().forEach(track=>track.stop());
    stream=null;video.pause?.();video.srcObject=null;
    state('idle');start.disabled=false;
    if(clear){input.value='';message.hidden=true;clearPill('scan')}
  }
  function report(text){
    message.textContent=text;message.hidden=false;
    announcePill({key:'scan',text});
  }
  function open(value){
    let url;
    try{url=new URL(value.trim())}catch{return false}
    const fields=new URLSearchParams(url.hash.slice(1)),ticket=fields.get('pair'),key=fields.get('k');
    const token=/^[\w-]{43}$/;
    if(url.username||url.password||url.search||!token.test(ticket||'')||
      !(/^\/$/.test(url.pathname)&&['http:','https:'].includes(url.protocol)||
        url.protocol==='https:'&&/^\/h\/[\w-]{22}\/[\w-]{22}\/$/.test(url.pathname)&&token.test(key||'')))return false;
    stop();location.assign(url.href);return true;
  }
  $('#scanForm').onsubmit=event=>{
    event.preventDefault();
    if(!open(input.value))report('请使用电脑端生成的配对链接。');
  };
  async function begin(){
    const attempt=++sequence;
    start.disabled=true;message.hidden=true;state('starting');
    try{
      if(!canScan())throw Error('unsupported');
      const detector=new BarcodeDetector({formats:['qr_code']});
      const camera=await navigator.mediaDevices.getUserMedia({video:{facingMode:{ideal:'environment'}},audio:false});
      if(attempt!==sequence){camera.getTracks().forEach(track=>track.stop());return}
      stream=camera;video.srcObject=camera;
      camera.getVideoTracks()[0]?.addEventListener('ended',()=>{
        if(attempt===sequence){stop(false);state('fallback')}
      },{once:true});
      await video.play();
      if(attempt!==sequence)return;
      state('scanning');
      const scan=async()=>{
        if(attempt!==sequence)return;
        try{
          const result=await detector.detect(video);
          if(attempt!==sequence)return;
          if(result.some(code=>open(code.rawValue)))return;
        }catch{
          if(attempt!==sequence)return;
          stop();report('相机扫码不可用。请使用系统相机，或粘贴配对链接。');return;
        }
        setTimeout(scan,180);
      };
      scan();
    }catch{
      if(attempt!==sequence)return;
      stop(false);state('fallback');
    }
  }
  start.onclick=()=>{
    if(start.disabled)return;
    if(!canScan()){report('相机扫码不可用。请使用系统相机，或粘贴配对链接。');return}
    begin();
  };
  const header=$('.c-top');
  function placeCamera(){
    const r=header.getBoundingClientRect(),page=$('#screen').getBoundingClientRect();
    Object.assign(camera.style,{left:r.left-page.left+'px',top:r.top-page.top+'px',
      width:r.width+'px',height:r.height+'px'});
  }
  const observer=window.ResizeObserver&&new ResizeObserver(placeCamera);
  sheet.addEventListener('sheetopen',()=>{
    camera.hidden=false;observer?.observe(header);addEventListener('resize',placeCamera);placeCamera();
    if(!canScan())start.setAttribute('aria-disabled','true');
    else start.removeAttribute('aria-disabled');
    stop(false);state('starting');begin();
  });
  sheet.addEventListener('sheetclose',()=>{observer?.disconnect();removeEventListener('resize',placeCamera);camera.hidden=true;stop()});
  addEventListener('pagehide',()=>stop(false));
  document.addEventListener('visibilitychange',()=>{if(document.hidden)stop(false)});
}
