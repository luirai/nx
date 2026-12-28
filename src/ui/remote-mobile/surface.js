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
  if(!entry.text?.trim()||document.hidden||$('#screen').hidden)return false;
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
  const editor=$('#kbdSheet');
  const composing=()=>editor.matches(':not([inert]),[data-folding]')&&!screen.matches('.landing,:fullscreen,.immersive');
  const entries=new Map();
  const tucked={transform:'translateY(14px) scale(.72,.68)',opacity:0};
  const afloat={transform:'none',opacity:1};
  let current,timer,press,morph,contentMotion,reveal,fit,peelMotion;

  function position(){actor.queue(place,true)}
  function place(){
    // The aspect-ratio transition translates the bar without a resize event.
    if(!current&&!island.hasAttribute('data-folding'))return;
    if(bar.getAnimations().some(a=>a.playState==='running'))position();
    const page=screen.getBoundingClientRect(),grip=split.getBoundingClientRect();
    const landing=screen.classList.contains('landing');
    const surface=landing?home:isHorizontalSplit($('#work'))?pad:
      tray.classList.contains('is-shown')?tray:bar;
    const bounds=screen.matches(':fullscreen,.immersive')?page:surface.getBoundingClientRect();
    const width=bounds.width||page.width;
    const wide=surface===pad&&bounds!==page;
    const writing=composing();
    const paper=writing?pad.getBoundingClientRect():null;
    const safeTop=parseFloat(getComputedStyle(screen).getPropertyValue('--safe-top'))||0;
    island.toggleAttribute('data-peel',writing);
    if(!writing)delete island.dataset.compact;
    if(writing){
      island.toggleAttribute('data-compact',paper.height<62);

      island.style.setProperty('--island-x',paper.left-page.left+paper.width/2+'px');
      // Anchor inside the touchpad below the editor in either orientation.
      island.style.setProperty('--island-y',Math.min(page.height,paper.top-page.top+Math.min(paper.height,68))+'px');
      island.style.setProperty('--island-max',Math.max(0,Math.min(292,paper.width-40))+'px');
      return;
    }
    const center=bounds.width?bounds.left+width/2:page.left+width/2;
    // Keep status and recovery text clear of both the caret and the eyes.
    const y=landing?bounds.top+10:grip.height&&!wide?grip.top+grip.height/2-2:bounds.top+(wide?8:12);
    island.style.setProperty('--island-x',center-page.left+'px');
    const top=bounds===page?safeTop+8:Math.max(safeTop+8,Math.min(y-page.top,page.height-84));
    island.style.setProperty('--island-y',top+'px');
    island.style.setProperty('--island-max',Math.max(0,Math.min(292,width-(wide?88:56)))+'px');
  }
  const rest={width:'28px',height:'4px',borderRadius:'999px'};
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
    morph?.cancel();peelMotion?.cancel();
    if(!next){
      if(writing&&previous&&!reducedMotion.matches&&!document.hidden){
        if(accepted)pill.querySelector('.pill-icon')?.style.setProperty('visibility','hidden');
        pill.inert=true;
        const exit=peelMotion=island.animate([afloat,tucked],{duration:240,easing:'cubic-bezier(.5,0,.72,.25)',fill:'forwards'});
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
    place();
    island.dataset.kind=next.kind;
    const rich=next.kind==='host';
    const copy=rich?el('pill-copy'):el('pill-label',next.text,'span');
    if(rich)copy.append(el('pill-app',next.app,'strong'),el('pill-summary',next.text,'span'));
    const body=el(rich?'pill-body rich':'pill-body',null,'span');
    body.append(rich?appArtwork(next.app,next.iconDataUrl,'pill-icon win-icon',next.artwork):icon(next.icon||'info'),copy);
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
      peelMotion=island.animate([tucked,
        {transform:'translateY(-1px) scale(1.02,1.035)',opacity:1,offset:.72},afloat],
        {duration:320,easing:'cubic-bezier(.22,.78,.26,1)'});
    }else if(!reducedMotion.matches){
      pill.style.opacity='0';
      actor.queue(()=>{
        const box=pill.getBoundingClientRect(),radius=getComputedStyle(pill).borderRadius;
        pill.style.removeProperty('opacity');
        if(current!==next||reducedMotion.matches||composing())return;
        // The same top edge and solid ink persist from the 28 × 4 resting bar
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
  function dismiss(){
    if(!current)return;
    entries.delete(current.key);
    present();
  }
  island.addEventListener('pillannounce',({detail})=>{
    const {kind='status',key=kind}=detail;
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
  for(const node of [screen,bar,split,home,pad,tray,$('#stage')])resize?.observe(node);
  addEventListener('resize',position);
  bar.addEventListener('seamlayout',position);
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
    document.body.style.height=(v?.height||innerHeight)+'px';
    document.body.style.top=(v?.offsetTop||0)+'px';
    page.style.setProperty('--visible-height',document.body.style.height);
    page.style.setProperty('--offset',document.body.style.top);
    });
  }
  window.visualViewport?.addEventListener('resize',resize);
  window.visualViewport?.addEventListener('scroll',resize);
  addEventListener('resize',resize);
  document.addEventListener('fullscreenchange',resize);
  resize();

  const split=$('split'),work=$('work'),picture=$('stage'),editor=$('kbdSheet');
  const actor=character(page);
  seamEyes(actor);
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
    rebound=[];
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
  bar.addEventListener('seamcancel',interrupt);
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
  split.oncontextmenu=event=>event.preventDefault();
  split.onpointerdown=event=>{
    if(drag||!event.isPrimary||event.button!==0)return;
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
    if(drag.wide){
      setScale(drag.value);
      lens.resizeView();
      return;
    }
    work.style.setProperty('--seam-pull',drag.pull+'px');
    work.style.setProperty('--split-preview-scale',drag.value/scale);
    work.style.setProperty('--split-preview-offset',drag.offset+'px');
    bar.dispatchEvent(new CustomEvent('seamoffset',{detail:drag.offset+drag.pull}));
  }
  split.onpointermove=event=>{
    if(drag?.id!==event.pointerId)return;
    sample(event);
    if(drag.moved&&drag.axis==='resize'&&!paint)paint=actor.queue(preview);
  };
  split.onpointerup=split.onpointercancel=split.onlostpointercapture=event=>{
    if(drag?.id!==event.pointerId)return;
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
      const frames=samples.map(y=>({transform:'translate3d(0,'+y+'px,0)','--seam-pull':y+'px'}));
      rebound=[bar,pad].map(node=>node.animate(frames,{duration:400}));
    }
    const pose='scaleX('+(1.36+.64*d.stretch)+') scaleY('+(1.375+.375*d.stretch)+')';
    rebound.push(mouth.animate([{transform:pose},{transform:'none'}],{duration:230,easing:'cubic-bezier(.22,.7,.18,1)'}));
    const run=rebound;
    Promise.allSettled(run.map(a=>a.finished)).then(()=>{if(rebound===run){rebound=[];stable()}});
    stable();
  };
  split.onkeydown=event=>{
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
    if(text)split.dataset.activity=text;
    else delete split.dataset.activity;
  };
}


const $=s=>document.querySelector(s);
const isHorizontalSplit=work=>getComputedStyle(work).getPropertyValue('--split-horizontal').trim()==='1';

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

function seamWorld(gaze,bar,measure,actor){
  const canvas=$('#seamScenery'),ctx=canvas.getContext('2d');
  const modes=$('#ambience');
  const key='nx-mobile-ambience';
  let mode='stars',box,arc,frame=0,last=0;
  let drops=[],hits=[],stars=[],worldWidth=0,meteor,nextMeteor=0;
  const celestial=()=>['stars','fireflies','aurora'].includes(mode);
  const choices=segmentedChoice(modes,value=>{
    mode=value;meteor=null;nextMeteor=0;
    try{localStorage.setItem(key,value)}catch{}
    label();
    drops=[];hits=[];
    last=0;render();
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

  function world(){
    // Remap only on physical width/orientation changes, never on IME height,
    // window aspect, zoom, dialog or divider changes.
    const {viewportWidth:w,viewportHeight:h}=box;
    const dpr=Math.min(3,devicePixelRatio||1),pw=Math.round(w*dpr),ph=Math.round(h*dpr);
    if(canvas.width!==pw||canvas.height!==ph){
      canvas.width=pw;canvas.height=ph;
      ctx.setTransform(pw/w,0,0,ph/h,0,0);
    }
    if(w===worldWidth)return;
    worldWidth=w;
    let seed=218;
    const random=()=>((seed=(Math.imul(1664525,seed)+1013904223)>>>0)/4294967296);
    // Seed in physical viewport coordinates. Height changes from the IME
    // only reveal or occlude the existing sky.
    const count=Math.min(420,Math.max(140,Math.round(w*h/1250)));
    stars=Array.from({length:count},(_,i)=>{
      const layer=i%13===0?2:i%3===0?1:0;
      return {x:random()*w,y:random()*h,r:[.32,.63,1.02][layer]+random()*.31,
        layer,phase:random()*6.28,rate:.7+random()**2*3.8,depth:.1+random()*.25,
        color:random()<.24?'#ffefd5':'#daebff'};
    });
    meteor=null;nextMeteor=0;
  }
  function sky(now){
    const t=now/1000,w=box.viewportWidth,h=box.viewportHeight;
    if(mode==='aurora'){
      for(let layer=0;layer<3;layer++){
        const color=['133,218,210','145,167,226','181,163,226'][layer];
        const curtain=ctx.createLinearGradient(0,0,w,0);
        for(let i=0;i<=12;i++){
          const wave=.5+.5*Math.sin(t*.48+i*.73+layer*1.8);
          curtain.addColorStop(i/12,'rgba('+color+','+(.025+.13*wave**2)+')');
        }
        ctx.fillStyle=curtain;
        ctx.beginPath();ctx.moveTo(0,0);ctx.lineTo(w,0);
        for(let x=w;x>=0;x-=2){
          const y=w*.38+layer*23+42*Math.sin(x/w*5+t*.3+layer*.8);
          ctx.lineTo(x,y);
        }
        ctx.closePath();ctx.fill();
      }
    }
    for(const star of stars){
      const {x,y,r,phase,rate,depth,color,layer}=star;
      const mask=box.wide?clearance(box.left-y,x-box.top):clearance(x-box.left,y-box.top);
      const alpha=[.44,.79,1][layer]*(1-depth*(1+Math.sin(t*rate+phase)))*mask;
      ctx.globalAlpha=alpha;
      if(layer===2)haze(x,y,r*6,.34);
      ctx.fillStyle=color;
      ctx.beginPath();ctx.arc(x,y,r,0,Math.PI*2);ctx.fill();
    }
    ctx.globalAlpha=1;
    if(mode==='fireflies'){
      for(const {x,y,phase,rate} of stars.slice(0,48)){
        const u=x+17*Math.cos(t*.49+phase),v=y*.45+13*Math.sin(t*.61+phase);
        const a=(.58+.4*Math.sin(t*rate*.55+phase))*
          (box.wide?clearance(box.left-v,u-box.top):clearance(u-box.left,v-box.top));
        const r=4+rate*1.6;
        const glow=ctx.createRadialGradient(u,v,0,u,v,r);
        glow.addColorStop(0,'rgba(255,245,190,'+a+')');
        glow.addColorStop(.16,'rgba(255,217,138,'+a*.5+')');
        glow.addColorStop(1,'rgba(255,202,111,0)');
        ctx.fillStyle=glow;ctx.fillRect(u-r,v-r,2*r,2*r);
      }
    }
    if(mode!=='stars')return;
    if(!nextMeteor)nextMeteor=now+1200;
    if(now>=nextMeteor){
      meteor={start:now,x:box.wide?box.top-15:w*(1.01+.02*Math.random()),
        y:box.wide?h*.2:box.top-38,angle:.24+.09*Math.random()};
      nextMeteor=now+3000+Math.random()*3000;
    }
    if(!meteor)return;
    const k=(now-meteor.start)/760;
    if(k>=1){meteor=null;return}
    const x=meteor.x-165*k,y=meteor.y+165*k*meteor.angle;
    ctx.save();ctx.translate(x,y);ctx.rotate(-Math.atan(meteor.angle));
    ctx.globalAlpha=Math.sin(k*Math.PI);
    const tail=ctx.createLinearGradient(0,0,96,0);
    tail.addColorStop(0,'#f7fbff');tail.addColorStop(.28,'#c5deff99');tail.addColorStop(1,'#94beff00');
    ctx.fillStyle=tail;ctx.beginPath();ctx.moveTo(0,-.78);ctx.lineTo(96,0);ctx.lineTo(0,.78);ctx.fill();
    haze(0,0,7,.6);ctx.fillStyle='#fff';ctx.fillRect(-1,-1,2.5,2);
    ctx.restore();
  }
  function petal(x,y,phase,alpha){
    ctx.save();ctx.translate(x,y);ctx.rotate(phase*.72);
    ctx.scale(.25+.75*Math.abs(Math.cos(phase)),1);
    ctx.fillStyle='rgba(255,218,223,'+alpha+')';
    ctx.beginPath();ctx.moveTo(0,-4);ctx.bezierCurveTo(4,-2,2,3,0,4);
    ctx.bezierCurveTo(-3,2,-3,-3,0,-4);ctx.fill();ctx.restore();
  }
  function haze(x,y,size,alpha){
    const glow=ctx.createRadialGradient(x,y,0,x,y,size);
    glow.addColorStop(0,'rgba(185,217,255,'+alpha+')');
    glow.addColorStop(1,'rgba(156,201,255,0)');
    ctx.fillStyle=glow;ctx.fillRect(x-size,y-size,size*2,size*2);
  }
  function dot(x,y,r,alpha){
    ctx.fillStyle='rgba(232,243,255,'+alpha+')';
    ctx.beginPath();ctx.arc(x,y,r,0,Math.PI*2);ctx.fill();
  }
  function clearance(x,y){
    const dx=x+box.left-box.centerX,dy=box.wide?y+box.gap/2:y+box.top-box.centerY;
    const d=box.wide?Math.hypot((x-box.left+box.centerY)/39,dy/24):Math.hypot(dx/53,dy/31);
    return Math.max(0,Math.min(1,(d-1)/.43));
  }
  // Landscape particles stay in viewport coordinates. Only the two
  // exposed top edges collect impacts, never the vertical divider.
  function roof(x){
    if(x>=box.videoLeft+10&&x<=box.videoRight-10)return box.videoTop;
    if(x>=box.top+box.radius)return box.paperTop;
    return null;
  }
  function upper(x){
    return box.videoTop>0&&box.videoBottom>box.videoTop&&
      x+box.left>=box.videoLeft+10&&x+box.left<=box.videoRight-10;
  }
  function spawn(initial){
    if(box.wide){
      const x=Math.random()*box.viewportWidth,v=Math.random(),rain=mode==='rain';
      return {x,y:initial?Math.random()*(roof(x)??0):-2-12*Math.random(),v,
        dx:rain?-17-14*v:-4+7*Math.random(),dy:rain?158+91*v:24+31*v,phase:Math.random()*6.28};
    }
    const x=2+Math.random()*(arc.width-4),v=Math.random(),rain=mode==='rain';
    const gap=box.top+arc.height(x)-box.videoBottom;
    const below=upper(x)&&gap>1&&Math.random()<gap/(gap+box.videoTop);
    const start=below?box.videoBottom:0;
    const end=!below&&upper(x)?box.videoTop:box.top+arc.height(x);
    const y=start-box.top+(initial?Math.random()*(end-start):below?0:-2-12*Math.random());
    return {x,y,v,dx:rain?-17-14*v:-4+7*Math.random(),dy:rain?158+91*v:24+31*v,phase:Math.random()*6.28};
  }
  function weather(now,dt,sweep){
    const rain=mode==='rain',petals=mode==='petals',lifetime=petals?880:rain?350:470;
    // The stage is opaque above this canvas. Keep an even density behind it
    // so newly exposed sky has particles immediately after a resize.
    const density=box.wide?Math.max(32,Math.ceil(box.videoTop*box.videoRight/680)):Math.min(460,Math.max(39,Math.ceil(arc.width*(box.top+.43*box.radius**2/arc.width)/(rain?550:430))));
    const count=petals?Math.ceil(density*.19):density;
    if(drops.length>count)drops.length=count;
    while(drops.length<count)drops.push(spawn(true));
    for(const [i,p] of drops.entries()){
      const dx=dt*(p.dx+(rain?0:8*Math.sin(now*.0019+p.phase))),dy=dt*p.dy+sweep;
      if(box.wide){
        const y=roof(p.x+dx);
        if(y===null||p.y+dy>=y){
          if(y!==null&&p.y<=y)hits.push({s:p.x+dx,at:now});
          drops[i]=spawn(false);continue;
        }
      }
      if(!box.wide&&dy>sweep){
        const q=(box.videoTop-box.top+sweep-p.y)/(dy-sweep);
        const x=p.x+q*dx;
        if(q>=0&&q<=1&&upper(x)){
          hits.push({s:x,at:now,upper:true});
          drops[i]=spawn(false);continue;
        }
      }
      const hit=box.wide?null:arc.contact(p.x,p.y,dx,dy);
      if(hit!==null){
        hits.push({s:arc.distance(hit),at:now});
        drops[i]=spawn(false);continue;
      }
      p.x+=dx;p.y+=dy;
      if(p.x<0||p.x>(box.wide?box.viewportWidth:arc.width)||p.y<-box.top-28){drops[i]=spawn(false);continue}
      const alpha=box.wide?1:clearance(p.x,p.y);
      if(!alpha)continue;
      if(rain){
        const length=5+6*p.v,tail=p.x-length*p.dx/p.dy;
        const thread=ctx.createLinearGradient(p.x,p.y,tail,p.y-length);
        thread.addColorStop(0,'rgba(220,232,249,'+alpha*(.32+.4*p.v)+')');
        thread.addColorStop(1,'rgba(220,232,249,0)');
        ctx.strokeStyle=thread;ctx.lineWidth=.78;ctx.beginPath();
        ctx.moveTo(p.x,p.y);ctx.lineTo(tail,p.y-length);ctx.stroke();
      }else if(petals)petal(p.x,p.y,p.phase+now*.0016,alpha*(.48+.46*p.v));
      else dot(p.x,p.y,.5+.63*p.v,alpha*(.41+.47*p.v));
    }
    hits=hits.filter(hit=>now-hit.at<lifetime);
    for(const hit of hits){
      const k=(now-hit.at)/lifetime;
      if(hit.upper&&!upper(hit.s))continue;
      const slide=(rain||petals)&&!box.wide&&!hit.upper?17*k*Math.sin(arc.point(hit.s).angle):0;
      const {x,y,angle}=box.wide?{x:hit.s,y:roof(hit.s),angle:0}:
        hit.upper?{x:hit.s,y:box.videoTop-box.top,angle:0}:arc.point(hit.s+slide);
      if(y===null)continue;
      const alpha=(box.wide?1:clearance(x,y))*(1-k)**1.4;
      if(!alpha)continue;
      ctx.save();ctx.translate(x,y);ctx.rotate(angle);
      if(petals){petal(-k*5,-2,hit.s+k*.6,alpha);ctx.restore();continue}
      haze(0,0,6+6*k,(rain ? .28 : .42)*alpha);
      if(rain){
        ctx.strokeStyle='rgba(220,238,255,'+alpha+')';ctx.lineWidth=.83;
        ctx.beginPath();ctx.ellipse(0,0,2+k,.62+1.3*k,0,0,2*Math.PI);ctx.stroke();
      }else{
        dot(0,0,1.25,alpha);
        dot(-4*k,-5*k,.76,alpha);dot(3*k,-3*k,.68,alpha);
      }
      ctx.restore();
    }
  }
  function schedule(){
    if(!frame&&!canvas.hidden)frame=actor.queue(paintSeam,true);
  }
  function paintSeam(){
    frame=0;
    // A weather frame may run before the pending layout callback during a
    // spring return or window swap. Sweep to the current lip before painting.
    if(box?.inset||!!box?.landing!==bar.closest('#screen').classList.contains('landing')){measure();return}
    if(performance.now()-last<(meteor?14:31)){schedule();return}
    if(mode!=='stars'&&box&&bar.getAnimations().some(a=>a.playState==='running')){
      const paper=bar.getBoundingClientRect();
      const top=box.wide?paper.left:paper.top+(box.inset?archInset(getComputedStyle(bar,'::before')):0);
      const sweep=box.top-top;
      box.top=top;
      render(sweep);return;
    }
    render();
  }
  function render(sweep=0){
    if(!box||!ctx||mode==='clean'||document.hidden||reducedMotion.matches){
      actor.drop(frame);frame=last=0;
      drops=[];hits=[];
      if(!canvas.hidden){canvas.hidden=true;canvas.width=0}
      return;
    }
    if(canvas.hidden)canvas.hidden=false;
    world();
    const now=performance.now(),dt=last?Math.min(.1,(now-last)/1000):0;
    last=now;
    ctx.clearRect(0,0,worldWidth,box.viewportHeight);
    const viewport=(celestial()||mode==='petals')&&ctx.getTransform();
    ctx.save();
    if(box.wide&&!celestial()){
      if(mode==='petals'){ctx.save();ctx.translate(box.top,box.left);ctx.rotate(-Math.PI/2);ctx.clip(arc.air);ctx.setTransform(viewport);sky(now);ctx.restore()}
      weather(now,dt,0);
      ctx.restore();schedule();return;
    }
    if(box.wide){ctx.translate(box.top,box.left);ctx.rotate(-Math.PI/2)}
    else ctx.translate(box.left,box.top);
    ctx.clip(arc.air);
    if(viewport){
      ctx.save();ctx.setTransform(viewport);sky(now);ctx.restore();
    }
    if(!celestial())weather(now,dt,sweep);
    ctx.restore();schedule();
  }
  gaze.addEventListener('transitionstart',schedule);
  gaze.addEventListener('animationstart',schedule);
  gaze.addEventListener('animationcancel',schedule);
  return {
    get hidden(){return canvas.hidden},
    offset(value){
      if(!box)return;
      const next=box.rest+value;
      if(!Number.isFinite(next))return;
      box.centerY+=box.wide?0:next-box.top;
      box.top=next;
      if(mode!=='stars')schedule();
    },
    layout(next){
      if(next)next.rest=next.top;
      if(next&&box&&!canvas.hidden&&Object.keys(next).every(k=>next[k]===box[k])&&
          !reducedMotion.matches&&!document.hidden&&next.viewportWidth===worldWidth&&
          canvas.height===Math.round(next.viewportHeight*Math.min(3,devicePixelRatio||1)))return;
      let sweep=0;
      if(next&&(!box||box.width!==next.width||box.radius!==next.radius||box.wide!==next.wide)){
        arc=seamArc(next.width,next.radius);drops=[];hits=[];
      }else if(next)sweep=box.top-next.top;
      box=next;
      render(sweep);
    }
  };
}

function seamEyes(actor){
  const screen=$('#screen'),work=$('#work'),stage=$('#stage'),bar=$('#bar'),split=$('#split');
  const eyes=$('#seamEyes'),gaze=eyes.querySelector('.seam-eyes-gaze'),lids=eyes.querySelector('.seam-eyes-lids');
  const mouth=$('#seamMouth path'),trayMouth=$('#filmstripTray .sh-handle path');
  const homeMouth=$('#homeGrip svg'),header=$('.c-top'),landingPanel=$('#windowHome');
  const sky=seamWorld(gaze,bar,queueLayout,actor);
  const refresh=$('#refresh'),home=$('#home'),trackpad=$('#trackpad'),focus=$('#focusZoom'),hint=$('#secondaryHint');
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
    const squint=hint.classList.contains('show')||trackpad.classList.contains('drag-on');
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
  function stopShy(){clearTimeout(shyTimer);eyes.classList.remove('is-shy')}
  function measure(){
    if(screen.classList.contains('landing')){
      const paper=landingPanel.getBoundingClientRect(),logo=home.getBoundingClientRect();
      const bounds=screen.getBoundingClientRect(),head=header.getBoundingClientRect();
      const offset=Math.max(0,(head.height-logo.height)/4-12);
      header.style.setProperty('--home-eye-offset',offset+'px');
      wide=dragging=false;gap=24;
      centerX=head.left+head.width/2;centerY=head.bottom-offset-12;
      visible=!screen.hidden&&!document.hidden&&head.height>=60&&paper.width>0;
      eyes.classList.toggle('is-visible',visible);
      const radius=parseFloat(getComputedStyle(landingPanel).borderTopLeftRadius)||0;
      actor.patch({wide:false,invalid:!visible,width:bounds.width,height:bounds.height,
        radius,center:paper.left+paper.width/2-bounds.left,seam:paper.top-bounds.top});
      sky.layout(visible&&paper.top>0?{landing:true,wide:false,viewportWidth:innerWidth,viewportHeight:innerHeight,
        width:paper.width,radius,inset:0,gap,centerX,centerY,left:paper.left,top:paper.top,
        videoLeft:0,videoRight:0,videoTop:0,videoBottom:0}:null);
      reflectExpression();return;
    }
    if(!wide&&work.classList.contains('split-dragging')&&dragging)return;
    const paper=bar.getBoundingClientRect(),picture=stage.getBoundingClientRect(),grip=split.getBoundingClientRect();
    const bounds=screen.getBoundingClientRect();
    const viewportWidth=innerWidth,viewportHeight=innerHeight;
    wide=isHorizontalSplit(work);
    const availableGap=Math.max(0,wide?paper.left-picture.right:paper.top-picture.bottom);
    if(availableGap!==gap)current=null;
    gap=availableGap;
    centerX=wide?paper.left-gap/2:grip.left+grip.width/2;
    centerY=wide?grip.top-7:paper.top-gap/2;
    dragging=work.classList.contains('split-dragging');
    const edgeLength=wide?picture.height:paper.width;
    const paperStyle=getComputedStyle(wide?work:bar,'::before');
    const radius=Math.min(parseFloat(paperStyle.borderTopLeftRadius)||0,edgeLength/2);
    const aligned=wide?centerY>=picture.top&&centerY<=picture.bottom:centerX>=picture.left&&centerX<=picture.right;
    const available=grip.height>0&&aligned&&gap>=(wide?18:14)&&paperStyle.display!=='none'&&
      !document.hidden&&!screen.hidden&&!screen.matches('.landing,:fullscreen,.immersive');
    const inset=wide?0:archInset(paperStyle);
    actor.patch({wide,invalid:!available,width:bounds.width,height:bounds.height,
      radius,center:centerX-bounds.left,seam:paper.top+inset-bounds.top});
    bar.toggleAttribute('data-seam-hidden',!available);
    bar.style.setProperty('--eyes-gap',gap+'px');
    bar.style.setProperty('--eyes-center',(centerX-paper.left)+'px');
    bar.style.setProperty('--eyes-top',(centerY-paper.top-11)+'px');
    const video=$('#plane').getBoundingClientRect();
    sky.layout(available&&radius>0?{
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
  bar.addEventListener('seamoffset',e=>sky.offset(e.detail));
  const expressions=new MutationObserver(reflectExpression);
  for(const node of [home,trackpad,focus,hint,refresh,bar])expressions.observe(node,{attributeFilter:['class','hidden','aria-busy','data-pill-mood']});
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
    if(!visible||dragging||reducedMotion.matches||!inside(event)||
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
    const frame=(home?$('.c-top'):stage).getBoundingClientRect();
    const grip=$(home?'#homeGrip':'#split').getBoundingClientRect();
    const rim=home?$('#windowHome'):picker?tray:$('#seamEyes'),edge=rim.getBoundingClientRect();
    const radius=picker?parseFloat(getComputedStyle(tray).borderTopLeftRadius)||0:actor.context.radius;
    const center=grip.left+grip.width/2-box.left;
    const seam=(home&&app?Math.min(edge.top,app.top-20):picker?edge.top:edge.bottom)-box.top;
    if(!home)freeze();
    const s=session={id,previous,released:false,ready:false,composing,home};
    if(!source||source.layoutKey!==actor.layoutKey||!app?.width||!grip.height||
        !home&&picker&&!tray.classList.contains('is-shown'))return release(s);
    const local=r=>({left:r.left-box.left,top:r.top-box.top,width:r.width,height:r.height});
    const rest=actor.context;
    actor.patch({center,seam});
    s.visualSerial=actor.select({type:'select',origin,app:local(app),frame:local(frame),composing},{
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
          symbol.style.transform='translate3d('+p.x+'px,'+p.y+'px,0) rotate('+p.angle+'deg) scale('+p.sx+','+p.sy+')';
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
  wheel.addEventListener('lostpointercapture',e=>{if(e.pointerId===drag?.id)cancel()},{signal});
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

export function directory(select,command,actor){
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
  const controls=el('window-filters'),wheel=el('app-wheel'),track=el('app-track');
  const searchDock=el('window-search-dock'),searchPanel=el('window-search-panel');
  const caption=el('app-caption'),results=el('win-index');
  const find=button('icon-button window-find','',submitSearch);
  find.setAttribute('aria-label','搜索窗口');
  find.setAttribute('aria-expanded','false');
  find.setAttribute('aria-controls',search.id);
  find.append(icon('search'));
  searchPanel.append(search);
  searchDock.append(searchPanel,find);
  controls.append(refresh);
  wheel.append(track);
  wheel.setAttribute('role','group');
  wheel.setAttribute('aria-label','切换应用');
  caption.setAttribute('aria-live','polite');
  list.append(wheel,caption,results);
  const searchSheet=()=>landing?home:tray;
  const searchOpen=()=>searchSheet().classList.contains('searching');
  function showSearch(open,focus=true){
    if(searchOpen()===open)return;
    searchSheet().classList.toggle('searching',open);
    if(!open){search.blur();search.value=''}
    searchPanel.inert=!open;
    search.tabIndex=open?0:-1;
    find.setAttribute('aria-expanded',String(open));
    film();
    if(focus)(open?search:find).focus({preventScroll:true});
  }
  function submitSearch(){
    if(!searchOpen())showSearch(true);
    else if(!search.value.trim())showSearch(false);
    else find.focus({preventScroll:true});
  }
  const withinSearch=node=>searchDock.contains(node)||results.contains(node);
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
    const sharedArch=landing&&!atHome&&innerHeight>=innerWidth;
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
    searchPanel.inert=true;search.tabIndex=-1;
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
  function showRows(items,withIcons,animate=false){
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
      if(w.kind==='tray')name.append(el('window-title tray-label','托盘','small'));
      b.append(name);
      if(isScreen(w)){
        const size=w.title?.match(/\d+ × \d+$/)?.[0];
        if(size)b.append(el('resolution',size,'small'));
      }
      b.append(icon(active?'check':'launch'));
      content.append(b);
    }
    if(!items.length)content.append(el('empty-windows',search.value.trim()?'没有匹配的窗口':'暂无可选窗口'));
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
    showRows(rows.filter(w=>[title(w),w.label,w.app,w.kind==='tray'?'托盘':''].join(' ').toLocaleLowerCase().includes(query)),true);
  }
  function film(){
    if(carousel?.busy)return;
    carousel?.destroy();
    carousel=null;
    track.replaceChildren();
    const searching=(landing?home:tray).classList.contains('searching');
    controls.hidden=!!rows.length;
    find.disabled=!rows.length;
    wheel.hidden=caption.hidden=searching||!rows.length||!window.ResizeObserver||!window.IntersectionObserver;
    $('#appCount').textContent=String(rows.length);
    if(wheel.hidden){matches();return}

    // A desktop lacking app metadata still exposes every window in one group.
    const groups=new Map();
    for(const w of rows){
      const key=groupKey(w);
      if(!groups.has(key))groups.set(key,{key,items:[],name:isScreen(w)?'整个桌面':w.app||'应用窗口'});
      groups.get(key).items.push(w);
    }
    const apps=[...groups.values()].sort((a,b)=>Number(a.key==='display')-Number(b.key==='display'));
    const count=apps.length;
    const activeKey=groups.has(focusedKey)?focusedKey:apps[0].key;
    // With too few applications for continuous looping, give the first
    // application a visible neighbour on each side wherever possible.
    if(count===3||count===4)apps.unshift(apps.pop());
    const initial=apps.findIndex(app=>app.key===activeKey);
    const slides=apps.map((app,i)=>{
      const slide=button('app-slide','',()=>carousel?.scrollTo(i));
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
      showRows(app.items,app.key==='other',animate);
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
  search.oninput=matches;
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
    session={hostName:next.hostName,csrf:next.csrf};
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
      apps.replaceChildren(...rows.filter(w=>w.control!==false).map(w=>{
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
  const sheet=$('#pairSheet'),start=$('#startScan'),video=$('#scanPreview'),input=$('#pairLink'),message=$('#scanMessage');
  const canScan=window.BarcodeDetector&&navigator.mediaDevices?.getUserMedia;
  start.hidden=!canScan;
  let stream,sequence=0;
  function stop(){
    sequence++;
    stream?.getTracks().forEach(track=>track.stop());
    stream=null;video.srcObject=null;video.hidden=true;start.disabled=false;
    input.value='';message.hidden=true;
  }
  function report(text){
    message.textContent=text;message.hidden=false;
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
  start.onclick=async()=>{
    const attempt=++sequence;
    start.disabled=true;message.hidden=true;
    try{
      const detector=new BarcodeDetector({formats:['qr_code']});
      const camera=await navigator.mediaDevices.getUserMedia({video:{facingMode:{ideal:'environment'}},audio:false});
      if(attempt!==sequence){camera.getTracks().forEach(track=>track.stop());return}
      stream=camera;video.srcObject=camera;video.hidden=false;
      await video.play();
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
      stop();report('相机不可用。请使用系统相机，或粘贴配对链接。');
    }
  };
  sheet.addEventListener('sheetclose',stop);
  addEventListener('pagehide',stop);
  document.addEventListener('visibilitychange',()=>{if(document.hidden)stop()});
}
