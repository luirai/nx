import {jsQR} from './vendor.js?v=__NXV__';
import {createCharacter,updateCharacter,sampleCharacter,drawHand,mouthCurve,eyePair,pickerGrip} from './hand-rig.js?v=__NXV__';
import {createNight,nightModes} from './ambience-night.js?v=__NXV__';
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
  let commitIsland,islandDirty=false;
  function positionIsland(){islandDirty=true;request()}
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
    // Preview, panel gestures and transfer jobs have now written this frame.
    if(!state.context.hidden&&(islandDirty||work.length||measure.length)){
      islandDirty=false;commitIsland?.();
    }
    running=false;
    if(jobs.size||reads.size||dirty||islandDirty)request();
  }
  function invalidate(){
    patch({layoutKey:++geometry,invalid:true});
    face?.measure();
  }
  function visibility(hidden){
    if(hidden){patch({hidden:true});face?.hide()}
    else{patch({hidden:false,invalid:true});face?.measure();positionIsland()}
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
  const api={queue,drop,send,patch,cancel,positionIsland,
    bindIsland(fn){commitIsland=fn;positionIsland()},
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
  const data=encoded instanceof Blob?encoded:
    new Blob([Uint8Array.from(atob(encoded),c=>c.charCodeAt(0))],{type:'image/png'});
  if(data.size>320*1024||data.type!=='image/png')return;
  const edge=iconEdge(encoded instanceof Blob?
    btoa(String.fromCharCode(...new Uint8Array(await data.slice(0,33).arrayBuffer()))):encoded);
  if(edge>(small?512:256)||edge<(small?1:24)||(!small&&edge!==24&&edge<32))return;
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
    return {canvas,contrast,data};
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
    if(!image||badge.painted)return;
    badge.classList.add('has-artwork');
    if(image.contrast)badge.classList.add(image.contrast);
    const canvas=image.canvas.cloneNode();
    canvas.getContext('2d').drawImage(image.canvas,0,0);
    badge.replaceChildren(canvas);
  }
  load();
  return badge;
}

// All edges are in viewport CSS pixels. Use the narrowest chord touched
// by the outline, including the expansion and the departing copy.
export function pillInterval({left,right,center,top,height,panel,buttons}){
  const inset=radius=>{
    const dy=Math.max(0,radius-Math.max(0,top-panel.top));
    return radius-Math.sqrt(Math.max(0,radius*radius-dy*dy));
  };
  if(panel&&top+height>panel.top&&top<panel.bottom){
    left=Math.max(left,panel.left+inset(panel.start)+8);
    right=Math.min(right,panel.right-inset(panel.end)-8);
  }
  for(const box of buttons){
    if(top>=box.bottom+8||top+height<=box.top-8)continue;
    if(box.left+box.right>2*center)right=Math.min(right,box.left-8);
    else left=Math.max(left,box.right+8);
  }
  return {left,right,maxWidth:Math.floor(Math.max(0,Math.min(292,2*Math.min(center-left,right-center))))};
}

function dynamicPill(actor){
  const island=$('#island'),pill=$('#dynamicPill'),shape=$('#islandShape'),status=$('#pillStatus');
  const bar=$('#bar'),split=$('#split'),dockGrip=$('#dockGrip'),screen=$('#screen');
  const tray=$('#filmstripTray'),home=$('#windowHome'),pad=$('#trackpad');
  const editor=$('#kbdSheet'),stageNode=$('#stage');
  const composing=()=>editor.matches(':not([inert]),[data-folding]')&&!screen.matches('.landing,:fullscreen,.immersive');
  const entries=new Map();
  let current,timer,press,motion,contentMotion,fit;

  const work=$('#work'),control=$('#splitControl'),header=$('.c-top'),homeGrip=$('#homeGrip');
  const mouth=$('#seamMouth'),dot=island.querySelector('.grip-unread'),tools=$('#ratioTools');
  const capsule=$('#searchCapsule'),eyes=$('#seamEyes'),curvePath=mouth.querySelector('path');
  const panels=[...screen.querySelectorAll('.overlay-sheet')];
  const handles=panels.map(panel=>panel.querySelector(':scope > .sh-handle')).filter(Boolean);
  const landscape=matchMedia('(min-aspect-ratio: 23/20)');
  const position=actor.positionIsland;
  const number=(node,key)=>parseFloat(getComputedStyle(node).getPropertyValue(key))||0;
  const mid=r=>r.left+r.width/2;
  const px=n=>n+'px';
  const smooth=()=>!reducedMotion.matches&&!document.hidden;
  const menu=$('#islandMenu');
  let last,travel,departure;
  // All measurements below are in the screen's padding-box coordinates.
  function measure(){
    const page=screen.getBoundingClientRect();
    const sx=page.width/screen.offsetWidth||1,sy=page.height/screen.offsetHeight||1;
    const box=node=>{
      const r=node.getBoundingClientRect();
      const left=(r.left-page.left)/sx-screen.clientLeft,top=(r.top-page.top)/sy-screen.clientTop;
      const width=r.width/sx,height=r.height/sy;
      return {left,top,width,height,right:left+width,bottom:top+height};
    };
    const full=screen.matches(':fullscreen,.immersive'),landing=screen.classList.contains('landing');
    const safe=number(screen,'--safe-top'),start=number(screen,'--safe-start'),end=number(screen,'--safe-end');
    if(full){
      const x=(screen.clientWidth+start-end)/2,y=Math.max(0,safe)+10;
      const bounds={left:start,top:0,width:screen.clientWidth-start-end};
      return {box,full,wide:false,landing:false,safe,start,end,x,y,bounds,
        max:Math.max(0,Math.floor(screen.clientWidth-start-end-24)),key:'full'};
    }
    const wide=landing?landscape.matches:isHorizontalSplit(work);
    const rim=box(bar),grip=box(split),sheet=box(home),track=box(pad);
    const bounds=landing?sheet:wide?track:rim;
    let owner='',reference=grip,handle;
    if(landing&&homeGrip.offsetHeight){
      const head=box(header);
      const x=wide?head.right+16:mid(sheet);
      const y=wide?head.top+(number(header,'--grip-center')||head.height/2):sheet.top+number(home,'--grip-height')/2;
      reference={left:x-14,width:28,top:y-17,height:34};
      return {box,owner:'home',reference,landing,wide,full,rim,grip,bounds,safe,start,end,x,y};
    }
    handle=handles.find(node=>node.parentElement.matches('.is-shown:not([hidden],[inert])')&&node.offsetHeight);
    if(handle){owner='panel';reference=box(handle)}
    else if(!landing&&grip.height&&(!work.inert||wide&&screen.matches('.choosing'))&&!work.hasAttribute('data-flight'))owner='split';
    return {box,owner,reference,handle,landing,wide,full,rim,grip,bounds,safe,start,end,
      x:mid(reference),y:reference.top+reference.height/2};
  }
  function ratioSlot(g){
    const {wide,box,start,end}=g;
    if(g.full){
      island.style.setProperty('--ratio-max',px(g.max));
      return g;
    }
    const base=box(wide?pad:control),x=mid(base);
    const y=base.top+(wide?22:number(control,'--arc-top')+number(control,'--arc-size')/2);
    const room=Math.min(x-start-8,screen.clientWidth-end-x-19,wide?base.width/2-19:Infinity);
    const max=Math.max(0,Math.floor(2*room));
    island.style.setProperty('--ratio-max',px(max));
    return {x,y,max};
  }
  function statusSlot(g){
    const {landing,wide,full,box,rim,grip,bounds,safe,start,end}=g;
    const writing=composing();
    island.toggleAttribute('data-peel',writing);
    island.toggleAttribute('data-peel-left',writing&&wide);
    island.toggleAttribute('data-compact',writing&&!wide&&Math.min(rim.top-14,box(eyes).top-12)-safe<68);
    if(full)return g;
    if(writing){
      if(wide){
        const stage=box(stageNode),x=mid(stage);
        island.style.setProperty('--seam-offset',px(mid(grip)-x));
        return {x,y:safe+10,max:Math.min(292,stage.width-32),key:'left'};
      }
      const x=box(editor.offsetParent).left+editor.offsetLeft+editor.offsetWidth/2;
      return {x,y:Math.min(rim.top-14,box(eyes).top-12),max:Math.min(292,rim.width-40),key:'bottom'};
    }
    const center=mid(bounds),margin=wide&&!landing?44:28;
    const target=landing?(wide?bounds.top+12:bounds.top+5):
      wide?rim.top+8:grip.height?grip.top+grip.height/2-2:bounds.top+12;
    let y=Math.max(safe+8,Math.min(target,screen.clientHeight-84));
    const node=landing?home:!tray.hidden?tray:wide?pad:bar;
    const corners=getComputedStyle(node,node===bar?'::before':null);
    const panel={...box(node),start:parseFloat(corners.borderTopLeftRadius)||0,end:parseFloat(corners.borderTopRightRadius)||0};
    const buttons=[];
    for(const button of screen.querySelectorAll('.window-find,#bar > .icon-button,#refresh,.sh-head > .icon-button')){
      if(!button.offsetWidth||button.closest('[inert]'))continue;
      const style=getComputedStyle(button);
      if(style.visibility!=='hidden'&&style.pointerEvents!=='none')buttons.push(box(button));
    }
    const limit=(top,x=center)=>pillInterval({center:x,panel,buttons,top,height:64,
      left:Math.max(bounds.left+margin,start+8),right:Math.min(bounds.right-margin,screen.clientWidth-end-8)}).maxWidth;
    if(limit(y)<96)y=Math.max(y,panel.top+Math.max(panel.start,panel.end)+8,
      ...buttons.filter(b=>b.top<=y+64).map(b=>b.bottom+8));
    return {x:center,y,max:limit(y),limit,key:landing?'home':wide?'wide':'rim'};
  }
  function searchSlot({bounds,safe}){
    return {x:mid(bounds),y:Math.max(safe+8,bounds.top+16),max:Math.min(330,bounds.width-48),key:'search'};
  }
  function constrain(slot){
    island.style.setProperty('--island-max',px(Math.max(0,slot.max)));
  }
  function retireRatio(){
    tools.hidden=tools.inert=true;
    tools.replaceChildren();
  }
  island.addEventListener('ratiolayout',()=>ratioSlot(measure()));
  island.addEventListener('ratiochange',position);
  island.addEventListener('dockchange',position);

  // One layout box, one timeline. Read the live outline before cancelling a
  // flight, including its material when reversing a glass-to-grip transition.
  const outline=(width,height,radius)=>({width:px(width),height:px(height),borderRadius:px(radius)});
  const material=style=>({backgroundColor:style.backgroundColor,boxShadow:style.boxShadow,
    backdropFilter:style.backdropFilter});
  function morph(g,state,slot,pivot,width,height,content){
    const target=outline(width,height,state==='notice'&&current.kind==='host'?22:Math.min(width,height)/2);
    const key=[state,slot.key,g.full,g.wide,pivot,island.dataset.ratio].join('/');
    const changed=last?.key!==key||state==='notice'&&last.entry!==current||
      state!=='rest'&&(last.width!==width||last.height!==height);
    let old,initial;
    if(changed){
      old=g.box(shape);
      const style=getComputedStyle(shape);
      initial={...outline(old.width,old.height,parseFloat(style.borderTopLeftRadius)),...material(style)};
      const outgoing=last?.content;
      const alpha=outgoing&&getComputedStyle(outgoing).opacity;
      motion?.cancel();contentMotion?.cancel();fit?.cancel();departure?.cancel();
      if(smooth()&&outgoing!==content&&(outgoing===menu||outgoing===tools)&&!outgoing.hidden){
        departure=outgoing.animate([{opacity:alpha},{opacity:0}],{duration:90,fill:'forwards'});
        departure.onfinish=()=>{
          if(outgoing===menu&&menu.inert)menu.hidden=true;
        };
      }else if(content!==menu)menu.hidden=true;
      motion=travel=null;
      island.dataset.state=state;
      island.dataset.pivot=['top','center','bottom'][pivot*2];
      island.toggleAttribute('data-morphing',false);
    }
    Object.assign(shape.style,target);
    if(changed&&last&&smooth()&&last.full===g.full){
      const duration=state==='rest'?260:360;
      const timing={duration,easing:'cubic-bezier(.26,.68,.32,1)'};
      island.toggleAttribute('data-morphing',true);
      motion=shape.animate([initial,{...target,...material(getComputedStyle(shape))}],timing);
      travel={dx:mid(old)-slot.x,dy:old.top+pivot*old.height-slot.y,axis:last.axis};
      if(content){
        contentMotion=content.animate([{opacity:0},{opacity:1}],
          {duration:145,delay:65,fill:'backwards',easing:'ease-out'});
        if(content===pill){
          const scale=Math.min(1,old.width/width,old.height/height);
          fit=pill.firstChild.animate([{transform:'scale('+scale+')'},{transform:'none'}],timing);
        }
      }
      motion.finished.then(position,()=>{});
    }
    const active=motion&&['paused','running'].includes(motion.playState);
    const remaining=active?1-(motion.effect.getComputedTiming().progress??1):0;
    if(!active){
      island.removeAttribute('data-morphing');
      if(island.hasAttribute('data-folding')){
        island.removeAttribute('data-folding');
        actor.patch({pill:false});
      }
      // Keep the inert ratio slot until the unread dot completes its orbit.
      if(!island.dataset.ratio&&!tools.hidden)retireRatio();
    }
    // Apply only the residual displacement to today's live anchor. Moving
    // sheets, keyboard and split drags therefore never lag a frame behind.
    const ax=slot.x+(travel?.dx||0)*remaining,ay=slot.y+(travel?.dy||0)*remaining;
    if(slot.limit){
      const max=Math.min(slot.max,slot.limit(ay));
      island.toggleAttribute('data-narrow',max<96&&remaining>0);
      constrain({max:max<96&&remaining>0?23:max});
    }else island.removeAttribute('data-narrow');
    island.style.transform='translate3d('+px(ax)+','+px(ay)+',0)';
    const vertical=g.wide&&state!=='ratio'?1:0;
    const axis=vertical+((travel?.axis??vertical)-vertical)*remaining;
    last={key,full:g.full,entry:current,width,height,axis,slot:slot.key,content};
    return axis;
  }
  function moving(nodes){
    const seen=new Set();
    for(let node of nodes){
      for(;node&&!seen.has(node);node=node.parentElement){
        seen.add(node);
        if(node.getAnimations().some(a=>!a.effect.pseudoElement&&a.playState==='running'&&
          a.effect.getKeyframes().some(f=>['transform','translate','scale','width','height','top','left','--frame-scale'].some(k=>k in f))))return true;
        if(node===screen)break;
      }
    }
    return false;
  }
  function resolveIsland(){
    if(screen.hidden||!screen.offsetWidth)return;
    const g=measure(),{owner,wide,x,y,box,handle,landing}=g;
    if(owner==='home'){
      if(homeGrip.style.left!==px(x))homeGrip.style.left=px(x);
      if(homeGrip.style.top!==px(y))homeGrip.style.top=px(y);
    }
    if(!owner)delete island.dataset.owner;
    else if(island.dataset.owner!==owner)island.dataset.owner=owner;
    island.toggleAttribute('data-muted',owner==='split'&&(split.hasAttribute('data-zoom')||composing()));
    const pulling=handle?.parentElement.hasAttribute('data-pulling');
    island.toggleAttribute('data-stretched',!!pulling||!wide&&owner==='split'&&work.classList.contains('split-dragging'));
    if(pulling)island.style.setProperty('--bar-stretch',number(handle,'--bar-stretch'));
    else if(!work.classList.contains('split-dragging'))island.style.removeProperty('--bar-stretch');

    const search=island.classList.contains('is-search'),mode=island.dataset.ratio;
    const state=search?'search':current?'notice':mode?'ratio':
      g.full&&island.hasAttribute('data-menu')?'menu':'rest';
    menu.inert=state!=='menu';
    if(!menu.inert)menu.hidden=false;
    const ratio=state==='ratio';
    if(!ratio&&!tools.hidden&&state==='notice')retireRatio();
    const guide=box(mouth),full=g.full;
    let slot=full?g:{x,y,key:'rest'},pivot=full?0:.5,content;
    let width=full?42:guide.width*(wide?5/14:23/28),height=full?5:guide.height*(wide?23/28:5/14);
    if(state==='search'){
      slot=searchSlot(g);constrain(slot);pivot=0;
      width=slot.max;height=box(capsule).height;content=capsule;
    }else if(state==='notice'){
      slot=statusSlot(g);
      if(!current.persistent&&last?.entry===current&&last.slot!==slot.key&&last.slot!=='search'){
        dismiss();return resolveIsland();
      }
      pivot=island.matches('[data-peel]:not([data-peel-left])')?1:0;
      updateHitArea(current);constrain(slot);
      // The mask scales with the reveal. Measure its untransformed layout.
      const mask=getComputedStyle(pill.firstChild);
      width=parseFloat(mask.width);height=parseFloat(mask.height);content=pill;
    }else if(ratio){
      slot=ratioSlot(g);content=tools;
      width=Math.min(slot.max,number(island,'--ratio-width'));
      height=full?44:mode==='menu'?36:31;
    }else if(state==='menu'){
      // Reserve the fixed tools and divider before allocating whole app cells.
      const count=$('#fullRatio').hidden?3:4,room=slot.max-24;
      const cell=Math.max(1,Math.min(44,Math.floor(room/(count+1))));
      menu.style.setProperty('--tool-width',px(cell));
      menu.style.setProperty('--apps-width',px(cell*(Math.floor(room/cell)-count)));
      constrain(slot);width=box(menu).width;height=54;content=menu;
    }
    // Normalize the expressive SVG stroke into the same surface's mask.
    // Its quadratic control point moves 5t below the ends (sagitta 2.5t).
    const smile=state==='rest'&&!full&&!island.hasAttribute('data-folding')?Number(mouth.dataset.smile)||0:0;
    island.toggleAttribute('data-smile',smile>0);
    if(smile>0){
      const depth=5+2.5*smile;
      if(wide)width*=depth/5;else height*=depth/5;
      const transform=(wide?'translate(1 0) rotate(90) ':'')+
        'scale('+(1/23)+' '+(1/depth)+') translate(-2.5 '+(smile-4.5)+')';
      curvePath.setAttribute('transform',transform);
    }
    const axis=morph(g,state,slot,pivot,width,height,content);
    const resting=state==='rest'&&!full&&!island.hasAttribute('data-morphing');
    shape.style.opacity=resting?(owner&&!island.hasAttribute('data-muted')?getComputedStyle(mouth).opacity:'0'):'';
    if(state!=='notice'){
      delete island.dataset.peel;delete island.dataset.peelLeft;delete island.dataset.compact;
    }
    const length=!tools.hidden?box(shape).width:(wide?guide.height:guide.width)*23/28;
    const distance=Math.max(20,length/2+8);
    dot.style.transform='translate('+px((1-axis)*distance)+','+px(axis*distance)+')';
    dot.style.setProperty('--second-x',px(7*(1-axis)));
    dot.style.setProperty('--second-y',px(7*axis));
    if(ratio&&mode!=='drag')tools.inert=Number(getComputedStyle(tools).opacity)===0;
    if(motion?.playState==='running'||
        moving([bar,work,control,split,pad,editor,home,header,handle,stageNode])||
        mouth.getAnimations().some(a=>a.playState==='running'&&(!a.animationName||deck.length)))position();
  }
  actor.bindIsland(resolveIsland);
  function fold(accepted){
    const body=pill.querySelector('.pill-body');
    if(!body)return;
    // Keep the departing text inside the shrinking outline. The live button
    // stops taking input immediately and the picked icon moves independently.
    const bounds=measure().box(body),ghost=body.cloneNode(true);
    if(accepted)ghost.querySelector('.pill-icon')?.style.setProperty('visibility','hidden');
    const canvas=body.querySelector('canvas');
    if(canvas&&!accepted)ghost.querySelector('canvas').getContext('2d').drawImage(canvas,0,0);
    ghost.setAttribute('aria-hidden','true');
    Object.assign(ghost.style,{width:bounds.width+'px',height:bounds.height+'px'});
    shape.append(ghost);
    const fade=ghost.animate([{opacity:getComputedStyle(pill).opacity,transform:'none',filter:'blur(0)'},
      {opacity:0,transform:'translateY(-4px) scale(.83)',filter:'blur(3px)'}],
      {duration:100,easing:'ease-out',fill:'both'});
    fade.finished.then(()=>ghost.remove(),()=>ghost.remove());
    island.toggleAttribute('data-folding',true);
  }
  function present(accepted=false){
    position();
    const all=[...entries.values()];
    const highest=items=>items.reduce((top,entry)=>
      !top||(entry.priority??islandPriorities[entry.kind])>=
        (top.priority??islandPriorities[top.kind])?entry:top,null);
    const next=highest(all);
    status.textContent=next?.text||'';
    if(next===current)return;
    const previous=current;
    current=next;press=null;
    clearTimeout(timer);
    shape.querySelector(':scope > .pill-body')?.remove();
    island.removeAttribute('data-folding');
    pill.querySelector('#resumeInput,#focusZoom,#secondaryHint')?.removeAttribute('id');
    if(!next){
      if(!previous||!smooth()){
        delete island.dataset.peel;delete island.dataset.peelLeft;
      }
      const anchor=screen.matches(':fullscreen,.immersive')?dockGrip:split;
      if(document.activeElement===pill&&anchor.offsetHeight)anchor.focus({preventScroll:true});
      if(previous&&!reducedMotion.matches&&!document.hidden)fold(accepted);
      contentMotion?.cancel();fit?.cancel();
      status.textContent='';
      pill.inert=pill.hidden=true;
      if(!island.hasAttribute('data-folding'))actor.patch({pill:false});
      delete island.dataset.kind;delete bar.dataset.pillMood;
      return;
    }
    contentMotion?.cancel();fit?.cancel();
    actor.patch({pill:true});
    island.dataset.kind=next.kind;
    if(!island.classList.contains('is-search'))constrain(statusSlot(measure()));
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
    pill.inert=island.classList.contains('is-search');
    pill.hidden=false;
    updateHitArea(next);

    const mood=next.feel||(previous?'':'open');
    if(mood==='search'||mood==='lock')bar.dataset.pillMood=mood;
    else delete bar.dataset.pillMood;
    if(rich)actor.send({type:'notify_peel',value:-.75});
    if(!next.persistent)timer=setTimeout(dismiss,rich?5200:2750);
  }
  function updateHitArea(entry){
    const passive=entry.persistent===true&&!entry.onActivate;
    pill.inert=island.classList.contains('is-search')||passive&&!screen.matches(':fullscreen,.immersive')&&!isHorizontalSplit(work);
    pill.toggleAttribute('data-passive',passive);
    pill.tabIndex=pill.inert?-1:0;
  }
  let deck=[];
  function badge(){
    dot.dataset.count=Math.min(2,deck.length);
    position();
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
    if(!current||island.contains(event.target)||editor.contains(event.target)||!event.isPrimary)return;
    if(current.kind!=='host'&&!screen.matches(':fullscreen,.immersive'))return;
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
    for(const a of [fit])if(a?.playState==='running'||a?.playState==='paused')a.finish();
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
      for(const animation of [motion,contentMotion,fit]){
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
    position();
    if(!reducedMotion.matches)return;
    for(const animation of island.getAnimations({subtree:true}))animation.cancel();
    travel=null;
    if(menu.inert)menu.hidden=true;
    island.removeAttribute('data-folding');
    shape.querySelector(':scope > .pill-body')?.remove();
    pill.style.removeProperty('opacity');
    if(!island.dataset.ratio)retireRatio();
    if(!current){
      pill.hidden=true;delete island.dataset.kind;delete island.dataset.peel;
      delete island.dataset.peelLeft;delete bar.dataset.pillMood;
    }
    actor.patch({pill:!!current});
  });
  const resize=window.ResizeObserver&&new ResizeObserver(position);
  const changes=new MutationObserver(position);
  const references=[screen,work,bar,control,split,dockGrip,home,homeGrip,pad,editor,header,stageNode,
    $('#sheetStack'),...panels,...handles];
  for(const node of references){
    resize?.observe(node);
    if(node!==homeGrip)changes.observe(node,{attributeFilter:['class','hidden','inert','style','data-flight','data-zoom',
      'data-folding','data-pulling','data-dragging','data-activity','data-rail']});
  }
  changes.observe(island,{attributeFilter:['class','data-ratio']});
  resize?.observe(pill);resize?.observe(menu);
  for(const type of ['transitionrun','transitionend','transitioncancel','animationstart','animationend','animationcancel'])
    screen.addEventListener(type,e=>{if(references.includes(e.target))position()});
  addEventListener('resize',position);
  bar.addEventListener('seamlayout',position);
  island.addEventListener('searchchange',position);
  island.addEventListener('searchchange',()=>{
    pill.inert=pill.hidden||island.classList.contains('is-search');
  });
  window.visualViewport?.addEventListener('resize',position);
  window.visualViewport?.addEventListener('scroll',position);
  document.fonts?.addEventListener('loadingdone',position);
  document.addEventListener('fullscreenchange',position);
  document.addEventListener('visibilitychange',()=>{
    if(document.hidden){for(const [key,entry] of entries)if(!entry.persistent)entries.delete(key);present()}
    position();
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
  let drag,scale=1,rebound=[],paint;
  const pad=$('trackpad'),mouth=$('seamMouth');
  function stable(){
    bar.dispatchEvent(new Event('seamlayout'));
  }
  function reset(){
    actor.drop(paint);paint=0;actor.cancel(drag?.serial);
    for(const animation of rebound)animation.cancel();
    rebound=[];bounce=null;
    if(drag?.axis==='zoom')lens.finish();
    if(drag?.wide)work.style.setProperty('--frame-scale',scale);
    drag=null;
    work.classList.remove('split-dragging');
    for(const key of ['--seam-pull','--split-preview-scale','--split-preview-offset'])work.style.removeProperty(key);
    $('island').style.removeProperty('--bar-stretch');
    stable();
  }
  const interrupt=()=>{if(drag||rebound.length)reset()};
  for(const name of ['blur','orientationchange','resize'])addEventListener(name,interrupt);
  document.addEventListener('visibilitychange',interrupt);
  reducedMotion.addEventListener('change',interrupt);
  const locked=()=>$('island').matches('.is-search,[data-kind]');
  bar.addEventListener('seamcancel',interrupt);
  $('island').addEventListener('searchchange',interrupt);
  const horizontal=()=>isHorizontalSplit(work);
  const orient=()=>split.setAttribute('aria-orientation',horizontal()?'vertical':'horizontal');
  if(window.ResizeObserver)new ResizeObserver(orient).observe(work);
  else {orient();addEventListener('resize',orient)}
  const clampScale=value=>Math.min(1,Math.max(.55,value));
  function setScale(value){
    actor.positionIsland();
    scale=clampScale(value);
    work.style.setProperty('--frame-scale',scale);
    split.setAttribute('aria-valuenow',Math.round(scale*100));
  }
  split.setAttribute('aria-valuemin','55');
  window.nxPullPanel($('homeGrip'),$('windowHome'),$('seamEyes'),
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
    const limit=Math.max(0,Math.min(72,work.clientHeight*.1,pad.clientHeight-96-length*(1/scale-1)));
    const start=limit?-limit*Math.log(Math.max(.001,1-carry/limit))/.38:0;
    const normal=!page.matches('.landing,:fullscreen,.immersive')&&!work.inert&&editor.inert&&
      !editor.hasAttribute('data-folding')&&!$('island').matches('[data-kind],[data-folding]');
    // A landscape divider already moves horizontally.
    drag={normal,axis:normal&&!wide&&lens.ready?null:'resize',id:event.pointerId,wide,length,limit,start,base:scale,
      x:event.clientX,y:event.clientY,at:event.timeStamp,
      value:scale,pull:carry,offset:0,velocity:0,stretch:0};
    const video=$('plane').getBoundingClientRect(),paper=bar.getBoundingClientRect();
    drag.origin={picture:rect,video,top:paper.top};
    work.style.setProperty('--seam-pull',carry+'px');
    stable();
  };
  function sample(event){
    const d=drag,dx=event.clientX-d.x,dy=event.clientY-d.y;
    if(!d.moved&&Math.hypot(dx,dy)<8)return;
    if(Math.hypot(dx,dy)>=8)d.slop=true;
    if(!d.axis){
      d.axis=splitAxis(dx,dy);
      if(!d.axis){
        if(Math.hypot(dx,dy)>8)d.slop=true;
        return;
      }
      if(d.axis==='zoom')d.initial=lens.start();
    }
    d.moved=true;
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
    work.classList.add('split-dragging');
    if(drag.wide){
      // One grid boundary positions the mask, controls and grip, including on release.
      work.style.setProperty('--frame-scale',drag.value);
      actor.positionIsland();
      scenery.measure();
      return;
    }
    drag.serial=actor.send({type:'sheet_drag',value:(drag.offset+drag.pull)/72});
    $('island').style.setProperty('--bar-stretch',drag.stretch);
    work.style.setProperty('--seam-pull',drag.pull+'px');
    work.style.setProperty('--split-preview-scale',drag.value/scale);
    work.style.setProperty('--split-preview-offset',drag.offset+'px');
    scenery.preview(drag);
  }
  split.onpointermove=event=>{
    if(drag?.id!==event.pointerId)return;
    if(locked())return interrupt();
    sample(event);
    if(drag.moved&&drag.axis==='resize'&&!paint)paint=actor.queue(preview);
  };
  split.onpointerup=split.onpointercancel=split.onlostpointercapture=event=>{
    if(drag?.id!==event.pointerId)return;
    if(locked())return interrupt();
    if(event.type!=='pointerup'||drag.wide!==horizontal()){reset();return}
    sample(event);
    const d=drag;
    if(d.axis==='zoom'||(!d.moved&&d.slop)){reset();return}
    if(d.moved&&d.expand){
      reset();
      work.dispatchEvent(new CustomEvent('expandview',{detail:()=>setScale(d.base)}));
      return;
    }
    if(d.moved)setScale(d.value);
    else if(event.timeStamp-d.at<=280){
      if(d.normal&&!lens.zoomed&&split.dataset.unread){reset();$('island').dispatchEvent(new Event('reopen'));return}
      if(d.normal&&(lens.zoomed||split.dataset.activity)){
        reset();
        if(lens.zoomed)lens.restore();
        else announcePill({key:'activity',text:split.dataset.activity});
        return;
      }
      reset();
      if(d.normal)$('island').dispatchEvent(new Event('ratio-menu'));
      return;
    }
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
      if(!event.repeat)$('island').dispatchEvent(new Event('ratio-menu'));
      return;
    }
    const value={ArrowUp:scale-.05,ArrowDown:scale+.05,ArrowLeft:scale-.05,ArrowRight:scale+.05,Home:.55,End:1}[event.key];
    if(value===undefined)return;
    event.preventDefault();setScale(value);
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

// Keep a majority of particles moving behind both solid windows.
const FAR_SHARE = 0.60;
// Minimum upward component for a surface to accept weather contact.
const LANDING_NORMAL = 0.08;
const LANDING_FADE = 0.16;
const { sin, cos, sqrt, PI, abs, min, max, round, floor, atan2, exp, hypot } = Math;
const TAU = PI * 2;
const sat = x => min(1, max(0, x));
const smooth = x => {
  const t = sat(x);
  return t * t * (3 - 2 * t);
};
const lerp = (a, b, t) => a + (b - a) * t;

function sequence(seed) {
  let s = seed >>> 0;
  return () => {
    s = (Math.imul(1664525, s) + 1013904223) >>> 0;
    return s / 4294967296;
  };
}

/**
 * Normalize per-corner radii [tl, tr, br, bl] clamped to box half-dimensions.
 */
function normRadii(rect) {
  const hw = rect.w * 0.5, hh = rect.h * 0.5;
  const cap = max(0, min(hw, hh));
  if (Array.isArray(rect.radii)) {
    return [
      min(cap, max(0, rect.radii[0] || 0)),
      min(cap, max(0, rect.radii[1] || 0)),
      min(cap, max(0, rect.radii[2] || 0)),
      min(cap, max(0, rect.radii[3] || 0)),
    ];
  }
  const r = min(cap, max(0, rect.r || 0));
  return [r, r, r, r];
}

/**
 * Append a rounded rectangle (with optional per-corner radii and outward inflate) to a Path2D.
 */
function addRoundedRectPath(path, rect, inflate = 0) {
  const x = rect.x - inflate;
  const y = rect.y - inflate;
  const w = rect.w + inflate * 2;
  const h = rect.h + inflate * 2;
  if (w <= 0 || h <= 0) return;
  const [r0, r1, r2, r3] = normRadii(rect);
  const cap = min(w * 0.5, h * 0.5);
  const tl = min(cap, r0 > 0 ? r0 + inflate : 0);
  const tr = min(cap, r1 > 0 ? r1 + inflate : 0);
  const br = min(cap, r2 > 0 ? r2 + inflate : 0);
  const bl = min(cap, r3 > 0 ? r3 + inflate : 0);
  path.moveTo(x + tl, y);
  path.lineTo(x + w - tr, y);
  if (tr > 0) path.arc(x + w - tr, y + tr, tr, -PI * 0.5, 0);
  path.lineTo(x + w, y + h - br);
  if (br > 0) path.arc(x + w - br, y + h - br, br, 0, PI * 0.5);
  path.lineTo(x + bl, y + h);
  if (bl > 0) path.arc(x + bl, y + h - bl, bl, PI * 0.5, PI);
  path.lineTo(x, y + tl);
  if (tl > 0) path.arc(x + tl, y + tl, tl, PI, PI * 1.5);
  path.closePath();
}

/**
 * Exact signed distance, outward normal, and closest perimeter point for a
 * rounded rectangle with arbitrary per-corner radii [tl, tr, br, bl].
 */
function sdfRoundedRect(px, py, rect) {
  const { x, y, w, h } = rect;
  const [tl, tr, br, bl] = rect._radii || normRadii(rect);
  const cx = x + w * 0.5;
  const cy = y + h * 0.5;
  const rx = px - cx;
  const ry = py - cy;
  const r = rx >= 0 ? (ry >= 0 ? br : tr) : (ry >= 0 ? bl : tl);
  const bx = w * 0.5 - r;
  const by = h * 0.5 - r;
  const qx = abs(rx) - bx;
  const qy = abs(ry) - by;
  const sx = rx < 0 ? -1 : 1;
  const sy = ry < 0 ? -1 : 1;

  if (qx > 0 && qy > 0) {
    const len = hypot(qx, qy);
    const nx = (qx / len) * sx;
    const ny = (qy / len) * sy;
    const dist = len - r;
    return { dist, nx, ny, cx: px - nx * dist, cy: py - ny * dist };
  }
  const m = max(qx, qy);
  const dist = m - r;
  let nx = 0, ny = 0;
  if (qx > qy) nx = sx;
  else ny = sy;
  return { dist, nx, ny, cx: px - nx * dist, cy: py - ny * dist };
}

/**
 * Query signed distance to the nearest active solid occluder (upper or lower).
 */
function worldSDF(px, py, geom) {
  let best = null;
  for (let i = 0; i < geom.occluders.length; i++) {
    const occ = geom.occluders[i];
    const hit = sdfRoundedRect(px, py, occ);
    if (!best || hit.dist < best.dist) {
      hit.which = occ.id;
      hit.occ = occ;
      best = hit;
    }
  }
  return best;
}

/**
 * Exact swept disc intersection against a rounded rectangle with per-corner radii.
 * Generalizes v0.1.4 `sweepRim` to support asymmetric arch sheets like [68, 68, 0, 0].
 */
function sweepRoundedRect(x0, y0, x1, y1, rect, pad = 0.6, topOnly = false) {
  const { x: l, y: t, w, h } = rect;
  const rEdge = l + w, bEdge = t + h;
  if (max(x0, x1) < l - pad || min(x0, x1) > rEdge + pad ||
      max(y0, y1) < t - pad || min(y0, y1) > bEdge + pad) return null;

  const dx = x1 - x0, dy = y1 - y0;
  const A = dx * dx + dy * dy;
  if (A < 1e-9) return null;

  const [tl, tr, br, bl] = rect._radii || normRadii(rect);
  let best = null;
  function take(u, nx, ny, edge) {
    // Weather only lands on upward-facing surfaces. The lateral walls stay
    // pure occluders, so a side contact is not a hit at all.
    if (topOnly && ny > -LANDING_NORMAL) return;
    if (u >= 0 && u <= 1 && dx * nx + dy * ny < 0 && (!best || u < best.u)) {
      best = {
        u,
        x: x0 + u * dx,
        y: y0 + u * dy,
        nx,
        ny,
        angle: atan2(nx, -ny),
        edge,
        which: rect.id,
        occ: rect,
      };
    }
  }

  // Straight edges: top, bottom, left, right
  if (abs(dy) > 1e-9) {
    const uTop = (t - pad - y0) / dy;
    const xTop = x0 + uTop * dx;
    if (xTop >= l + tl && xTop <= rEdge - tr) take(uTop, 0, -1, 'top');

    const uBot = (bEdge + pad - y0) / dy;
    const xBot = x0 + uBot * dx;
    if (xBot >= l + bl && xBot <= rEdge - br) take(uBot, 0, 1, 'bottom');
  }
  if (abs(dx) > 1e-9) {
    const uLeft = (l - pad - x0) / dx;
    const yLeft = y0 + uLeft * dy;
    if (yLeft >= t + tl && yLeft <= bEdge - bl) take(uLeft, -1, 0, 'left');

    const uRight = (rEdge + pad - x0) / dx;
    const yRight = y0 + uRight * dy;
    if (yRight >= t + tr && yRight <= bEdge - br) take(uRight, 1, 0, 'right');
  }

  // Four corner circular arcs
  const corners = [
    [l + tl, t + tl, tl, -1, -1, 'tl'],
    [rEdge - tr, t + tr, tr, 1, -1, 'tr'],
    [rEdge - br, bEdge - br, br, 1, 1, 'br'],
    [l + bl, bEdge - bl, bl, -1, 1, 'bl'],
  ];
  for (let i = 0; i < 4; i++) {
    const [cx, cy, cr, sx, sy, label] = corners[i];
    const R = cr + pad;
    if (R <= 0) continue;
    const rx = x0 - cx, ry = y0 - cy;
    const B = rx * dx + ry * dy;
    const C = rx * rx + ry * ry - R * R;
    const D = B * B - A * C;
    if (D < 0) continue;
    const u = (-B - sqrt(D)) / A;
    if (u < 0 || u > 1) continue;
    const nx = (rx + u * dx) / R;
    const ny = (ry + u * dy) / R;
    if (nx * sx >= -1e-4 && ny * sy >= -1e-4) {
      take(u, nx, ny, label);
    }
  }
  return best;
}

/**
 * Sample evenly spaced contour points around the visible perimeter of an occluder,
 * skipping off-screen bottom/outer edges so optical rim bounce never wastes work.
 */
function samplePerimeter(rect, vw, vh, spacing = 13) {
  const { x, y, w, h } = rect;
  const [tl, tr, br, bl] = rect._radii || normRadii(rect);
  const pts = [];

  function pushPt(px, py, nx, ny, isArc) {
    // Only keep points inside or immediately touching the visible viewport
    if (px < -4 || px > vw + 4 || py < -4 || py > vh + 4) return;
    // Skip edges flush with viewport boundary (no sky outside them)
    if (nx < -0.95 && px <= 1) return;
    if (nx > 0.95 && px >= vw - 1) return;
    if (ny > 0.95 && py >= vh - 1) return;
    if (ny < -0.95 && py <= 1) return;
    pts.push({ x: px, y: py, nx, ny, tx: -ny, ty: nx, isArc });
  }

  function addLine(x0, y0, x1, y1, nx, ny) {
    const len = hypot(x1 - x0, y1 - y0);
    if (len < 1) return;
    const n = max(2, round(len / spacing));
    for (let i = 0; i < n; i++) {
      const f = (i + 0.5) / n;
      pushPt(lerp(x0, x1, f), lerp(y0, y1, f), nx, ny, false);
    }
  }

  function addArc(cx, cy, r, a0, a1) {
    if (r < 1) return;
    const arcLen = r * abs(a1 - a0);
    const n = max(4, round(arcLen / min(spacing, 10)));
    for (let i = 0; i < n; i++) {
      const f = (i + 0.5) / n;
      const a = lerp(a0, a1, f);
      const nx = cos(a), ny = sin(a);
      pushPt(cx + r * nx, cy + r * ny, nx, ny, true);
    }
  }

  // Clockwise starting at top-left arc
  addArc(x + tl, y + tl, tl, PI, PI * 1.5);
  addLine(x + tl, y, x + w - tr, y, 0, -1);
  addArc(x + w - tr, y + tr, tr, -PI * 0.5, 0);
  addLine(x + w, y + tr, x + w, y + h - br, 1, 0);
  addArc(x + w - br, y + h - br, br, 0, PI * 0.5);
  addLine(x + w - br, y + h, x + bl, y + h, 0, 1);
  addArc(x + bl, y + h - bl, bl, PI * 0.5, PI);
  addLine(x, y + h - bl, x, y + tl, -1, 0);

  return pts;
}

/**
 * Normalize both windows and their exterior masks.
 */
function buildGeometry(world, margin = 0) {
  const w = max(1, world.width || 390);
  const h = max(1, world.height || 844);
  const occluders = [];

  if (world.upper?.active && world.upper.w > 2 && world.upper.h > 2) {
    const u = { ...world.upper, id: 'upper' };
    u._radii = normRadii(u);
    u.perimeter = samplePerimeter(u, w, h, 14);
    occluders.push(u);
  }
  if (world.lower?.active && world.lower.w > 2 && world.lower.h > 2) {
    const l = { ...world.lower, id: 'lower' };
    l._radii = normRadii(l);
    l.perimeter = samplePerimeter(l, w, h, 14);
    occluders.push(l);
  }

  // Clip to the intersection of the exteriors. A single evenodd path
  // would toggle the intersection of two solid windows back to visible.
  const exteriors = occluders.map(occ => {
    const path = new Path2D();
    path.rect(0, 0, w, h);
    addRoundedRectPath(path, occ, margin);
    return path;
  });

  const eyes = world.eyes?.active
    ? {
        active: true,
        x: world.eyes.x,
        y: world.eyes.y,
        rx: world.eyes.rx || 16,
        ry: world.eyes.ry || 7,
      }
    : { active: false, x: -999, y: -999, rx: 1, ry: 1 };

  function clearAir(px, py) {
    if (!eyes.active) return 1;
    const dx = (px - eyes.x) / eyes.rx;
    const dy = (py - eyes.y) / eyes.ry;
    return smooth((dx * dx + dy * dy - 0.72) * 1.45);
  }

  return {
    w,
    h,
    layout: world.layout || 'remote',
    wide: !!world.wide,
    upper: occluders.find(o => o.id === 'upper') || null,
    lower: occluders.find(o => o.id === 'lower') || null,
    occluders,
    exteriors,
    eyes,
    clearAir,
  };
}

/**
 * Check if a point lies inside any solid occluder (with optional margin).
 */
function insideAnyOccluder(px, py, geom, margin = 0) {
  for (let i = 0; i < geom.occluders.length; i++) {
    const occ = geom.occluders[i];
    if (px < occ.x - margin || px > occ.x + occ.w + margin ||
        py < occ.y - margin || py > occ.y + occ.h + margin) continue;
    if (sdfRoundedRect(px, py, occ).dist <= margin) return true;
  }
  return false;
}

/**
 * Create a cached radial spark sprite (same photometric curve as surface.js).
 */
function makeSpark(dpr, rgb, radius) {
  const c = document.createElement('canvas');
  const px = max(8, Math.ceil(2 * radius * dpr));
  c.width = c.height = px;
  const p = c.getContext('2d');
  const n = px * 0.5;
  const g = p.createRadialGradient(n, n, 0, n, n, n);
  for (const [u, a] of [[0, 1], [0.17, 0.62], [0.36, 0.26], [0.6, 0.08], [1, 0]]) {
    g.addColorStop(u, `rgba(${rgb},${a})`);
  }
  p.fillStyle = g;
  p.fillRect(0, 0, px, px);
  return c;
}

/**
 * Create a cached 4-point cold-silver diffraction ray sprite (exact surface.js recipe).
 */
function makeRays(scale, length) {
  const sprite = document.createElement('canvas');
  const edge = Math.ceil(9 * scale);
  sprite.width = sprite.height = 2 * edge;
  const pen = sprite.getContext('2d');
  pen.setTransform(scale, 0, 0, scale, edge, edge);
  pen.globalCompositeOperation = 'lighter';
  for (let axis = 0; axis < 2; axis++) {
    const dx = axis ? length * 0.78 : 0;
    const dy = axis ? 0 : length;
    const light = pen.createLinearGradient(-dx, -dy, dx, dy);
    for (const [k, c] of [[0, 0], [0.31, 0.29], [0.5, 1], [0.69, 0.29], [1, 0]]) {
      light.addColorStop(k, `rgba(191,225,255,${c})`);
    }
    pen.fillStyle = light;
    const wx = axis ? 0 : 0.29, wy = axis ? 0.27 : 0;
    pen.beginPath();
    pen.moveTo(-dx, -dy);
    pen.lineTo(wx, wy);
    pen.lineTo(dx, dy);
    pen.lineTo(-wx, -wy);
    pen.fill();
  }
  return sprite;
}

/**
 * Create a cached slanted rain streak sprite per depth band.
 */
function makeRainTail(scale, depth, windSign) {
  const c = document.createElement('canvas');
  const cw = 9, ch = 20;
  c.width = Math.ceil(cw * scale);
  c.height = Math.ceil(ch * scale);
  const pen = c.getContext('2d');
  const length = 8 + 8.5 * depth;
  const dx = -windSign * length * (0.18 + 0.032 * depth);
  const ox = windSign < 0 ? 1.5 : cw - 1.5;
  pen.scale(scale, scale);
  const g = pen.createLinearGradient(ox, ch - 1.5, ox + dx, ch - 1.5 - length);
  g.addColorStop(0, 'rgba(222,237,255,0.86)');
  g.addColorStop(0.36, 'rgba(193,212,235,0.46)');
  g.addColorStop(1, 'rgba(156,182,208,0)');
  pen.strokeStyle = g;
  pen.lineWidth = 0.62 + 0.34 * depth;
  pen.lineCap = 'round';
  pen.beginPath();
  pen.moveTo(ox, ch - 1.5);
  pen.lineTo(ox + dx, ch - 1.5 - length);
  pen.stroke();
  return { canvas: c, ox, oy: ch - 1.5, w: cw, h: ch };
}

/**
 * Draw a completely seamless, zero-overlap continuous perimeter rim ribbon along an occluder.
 * Each perimeter point owns [mid(i-1,i) -> mid(i,i+1)] with lineCap='butt', eliminating
 * additive overlap beads while keeping zero per-frame gradient allocations.
 */
function drawContinuousRim(ctx, pts, sampleFn, baseWidth, spreadWidth, spreadAlphaMul) {
  const n = pts.length;
  if (n < 2) return 0;
  let drawn = 0;

  ctx.save();
  ctx.globalCompositeOperation = 'source-over';
  ctx.lineCap = 'butt';
  ctx.lineJoin = 'round';

  for (let i = 0; i < n; i++) {
    const cur = pts[i];
    const s = sampleFn(cur, i);
    if (!s || s.a < 0.012) continue;

    const prev = pts[(i - 1 + n) % n];
    const next = pts[(i + 1) % n];
    const dPrev = hypot(cur.x - prev.x, cur.y - prev.y);
    const dNext = hypot(next.x - cur.x, next.y - cur.y);

    // Compute exact non-overlapping segment endpoints [ax,ay] -> [bx,by]
    const ax = dPrev < 28 ? (prev.x + cur.x) * 0.5 : cur.x - cur.tx * 5;
    const ay = dPrev < 28 ? (prev.y + cur.y) * 0.5 : cur.y - cur.ty * 5;
    const bx = dNext < 28 ? (cur.x + next.x) * 0.5 : cur.x + cur.tx * 5;
    const by = dNext < 28 ? (cur.y + next.y) * 0.5 : cur.y + cur.ty * 5;

    // Pass 1: Soft outer atmospheric bounce strictly on the air side
    if (spreadWidth > 0) {
      const o2x = cur.nx * (spreadWidth * 0.42);
      const o2y = cur.ny * (spreadWidth * 0.42);
      ctx.strokeStyle = `rgba(${s.rgb},${sat(s.a * spreadAlphaMul).toFixed(3)})`;
      ctx.lineWidth = spreadWidth;
      ctx.beginPath();
      ctx.moveTo(ax + o2x, ay + o2y);
      ctx.lineTo(cur.x + o2x, cur.y + o2y);
      ctx.lineTo(bx + o2x, by + o2y);
      ctx.stroke();

      const o1x = cur.nx * (spreadWidth * 0.22);
      const o1y = cur.ny * (spreadWidth * 0.22);
      ctx.strokeStyle = `rgba(${s.rgb},${sat(s.a * spreadAlphaMul * 1.9).toFixed(3)})`;
      ctx.lineWidth = spreadWidth * 0.48;
      ctx.beginPath();
      ctx.moveTo(ax + o1x, ay + o1y);
      ctx.lineTo(cur.x + o1x, cur.y + o1y);
      ctx.lineTo(bx + o1x, by + o1y);
      ctx.stroke();
    }

    // Pass 2: Crisp optical rim highlight hugging the exact outer contour
    const ox = cur.nx * 0.75;
    const oy = cur.ny * 0.75;
    ctx.strokeStyle = `rgba(${s.rgb},${sat(s.a).toFixed(3)})`;
    ctx.lineWidth = baseWidth;
    ctx.beginPath();
    ctx.moveTo(ax + ox, ay + oy);
    ctx.lineTo(cur.x + ox, cur.y + oy);
    ctx.lineTo(bx + ox, by + oy);
    ctx.stroke();
    drawn++;
  }

  ctx.restore();
  return drawn;
}

/**
 * Draw a tapered gradient glint for isolated point sources (meteors / individual fireflies).
 */
function drawRimGlint(ctx, cx, cy, nx, ny, halfSpan, thickness, rgb, alpha, spread = 4.5) {
  if (alpha < 0.008) return;
  const tx = -ny, ty = nx;
  const ox = cx + nx * 0.85;
  const oy = cy + ny * 0.85;
  const x0 = ox - tx * halfSpan;
  const y0 = oy - ty * halfSpan;
  const x1 = ox + tx * halfSpan;
  const y1 = oy + ty * halfSpan;

  const lg = ctx.createLinearGradient(x0, y0, x1, y1);
  lg.addColorStop(0, `rgba(${rgb},0)`);
  lg.addColorStop(0.28, `rgba(${rgb},${(alpha * 0.68).toFixed(3)})`);
  lg.addColorStop(0.5, `rgba(${rgb},${sat(alpha).toFixed(3)})`);
  lg.addColorStop(0.72, `rgba(${rgb},${(alpha * 0.68).toFixed(3)})`);
  lg.addColorStop(1, `rgba(${rgb},0)`);
  ctx.strokeStyle = lg;
  ctx.lineWidth = thickness;
  ctx.lineCap = 'round';
  ctx.globalAlpha = 1;
  ctx.beginPath();
  ctx.moveTo(x0, y0);
  ctx.lineTo(x1, y1);
  ctx.stroke();

  if (spread > 0) {
    const gx = cx + nx * 1.5;
    const gy = cy + ny * 1.5;
    const rg = ctx.createRadialGradient(gx, gy, 0, gx, gy, halfSpan * 0.78 + spread);
    rg.addColorStop(0, `rgba(${rgb},${(alpha * 0.36).toFixed(3)})`);
    rg.addColorStop(0.45, `rgba(${rgb},${(alpha * 0.12).toFixed(3)})`);
    rg.addColorStop(1, `rgba(${rgb},0)`);
    ctx.fillStyle = rg;
    ctx.beginPath();
    ctx.arc(gx, gy, halfSpan * 0.78 + spread, 0, TAU);
    ctx.fill();
  }
}

/**
 * Factory: create a unified full-screen ambient world engine bound to a Canvas 2D element.
 */
export function createSkyEngine(canvas, opts = {}) {
  const ctx = canvas.getContext('2d', { alpha: true });
  const seed = opts.seed ?? 619;
  let mode = opts.mode || 'stars';
  let dpr = min(3, max(1, opts.dpr || (typeof devicePixelRatio !== 'undefined' ? devicePixelRatio : 2)));
  let geom = null, night = null, lastTime = 0;

  // Shared sprite & field caches
  let blueSpark = null;
  let goldSpark = null;
  let snowSpark = null;
  let rainTails = null;

  // Per-mode state
  // Fixed-height strips in CSS pixels, independent of the address bar,
  // keyboard and split position. Extending the sky never re-seeds a strip.
  const stripHeight = 512, starStrips = [];
  let snowState = null;
  let rainState = null;
  let fireflyState = null;
  let petalState = null;
  let auroraState = null;
  let nebulaState = null;
  let meteorIndex = -1, meteorPath = null;

  // Diagnostics / performance stats
  const frameTimes = [];
  let lastRimSamples = 0;

  function point(x, y, diameter, color, alpha) {
    if (alpha < 0.006) return;
    ctx.globalAlpha = sat(alpha);
    ctx.fillStyle = color;
    ctx.beginPath();
    ctx.arc(x, y, diameter * 0.5, 0, TAU);
    ctx.fill();
  }

  function halo(img, x, y, a, size) {
    if (a < 0.005) return;
    ctx.globalAlpha = sat(a);
    ctx.drawImage(img, x - size, y - size, size * 2, size * 2);
  }

  // -------------------------------------------------------------------------
  // 1. STARS (星穹) - Stratified sky + full-screen occluding meteors + 1px grazing glint
  // -------------------------------------------------------------------------
  function buildStars(index) {
    const w = geom.w, h = stripHeight, top = index * h;
    const rand = sequence(seed + index * 7919);
    const area = w * h;
    const count = min(680, max(90, round(area / 390)));
    const field = [];
    const palette = ['#eff6ff', '#e8efff', '#e3f5ff', '#fff4df', '#b9dcff'];
    const snap = v => (floor(v * dpr) + 0.5) / dpr;

    for (let i = 0, tries = 0; i < count && tries < 5000; tries++) {
      const primary = i < round(count * 0.036);
      const mid = i < round(count * 0.16);
      const x = snap(w * rand());
      const y = snap(top + h * rand());
      const margin = primary ? 8 : 2;
      if (x < margin || x > w - margin || y < top + margin || y > top + h - margin) continue;
      const minDistSq = primary ? 54 * 54 : mid ? 11 * 11 : 4 * 4;
      let tooClose = false;
      for (let k = 0; k < field.length; k++) {
        const dx = x - field[k].x, dy = y - field[k].y;
        if (dx * dx + dy * dy < minDistSq) { tooClose = true; break; }
      }
      if (tooClose) continue;
      field.push({
        x, y, primary, mid,
        d: primary ? 1.25 + 0.35 * rand() : mid ? 0.95 + 0.42 * rand() : 0.48 + 0.46 * rand(),
        a: primary ? 0.98 : mid ? 0.62 + 0.34 * rand() : 0.24 + 0.54 * rand() ** 1.4,
        c: primary ? '#ffffff' : palette[floor(rand() * palette.length)],
        phase: TAU * rand(),
        rate: 0.58 + rand() * 1.32,
        ray: 4.8 + rand() * 3.0,
      });
      i++;
    }

    const bands = new Map();
    for (const s of field) {
      if (s.mid) continue;
      const key = s.c + round(s.a * 18);
      if (!bands.has(key)) bands.set(key, []);
      bands.get(key).push(s);
    }
    return { rays: [], bright: field.filter(s => s.mid), bands: [...bands.values()] };
  }

  function drawFirmament(t, alphaMul = 1) {
    for (let i = 0; i * stripHeight < geom.h; i++) {
      const strip = starStrips[i] ??= buildStars(i);
      drawStarStrip(strip, t, alphaMul);
    }
  }

  function drawStarStrip(starField, t, alphaMul) {
    // Keep the complete field in screen coordinates. Cache only the visible
    // paths, rebuilding them when a moving window exposes another region.
    if (starField.geometry !== geom) {
      starField.geometry = geom;
      starField.visible = starField.bright.filter(s => s.y < geom.h + 9 && !insideAnyOccluder(s.x, s.y, geom, -9));
      for (const band of starField.bands) {
        band.path = null;
        band.dim = [];
        for (const s of band) {
          if (s.y >= geom.h + 1 || insideAnyOccluder(s.x, s.y, geom, -1)) continue;
          const vis = geom.clearAir(s.x, s.y);
          if (vis < .99) {
            if (vis > .02) band.dim.push({s,vis});
            continue;
          }
          const path = band.path ??= new Path2D();
          path.moveTo(s.x + s.d * .5, s.y);
          path.arc(s.x, s.y, s.d * .5, 0, TAU);
        }
      }
    }
    for (const band of starField.bands) {
      if (!band.path && !band.dim.length) continue;
      const first = band[0];
      const brightness = first.a * (0.95 + 0.05 * sin(first.rate * t + first.phase)) * alphaMul;
      if (band.path) {
        ctx.fillStyle = first.c;
        ctx.globalAlpha = sat(brightness);
        ctx.fill(band.path);
      }
      for (const {s,vis} of band.dim) point(s.x,s.y,s.d,s.c,brightness*vis);
    }

    for (const s of starField.visible) {
      const pulse = sin(s.rate * t + s.phase) * 0.72 + 0.28 * cos(2.3 * s.rate * t + s.phase);
      const a = geom.clearAir(s.x, s.y) * s.a * (0.86 + 0.24 * pulse) * alphaMul;
      if (a < 0.01) continue;
      if (s.primary) {
        halo(blueSpark, s.x, s.y, 0.34 * a, 3.8);
        const key = round(s.ray * (1 + 0.12 * pulse) * 2);
        const sprite = starField.rays[key] ?? (starField.rays[key] = makeRays(dpr, key * 0.5));
        halo(sprite, s.x, s.y, a, sprite.width / (2 * dpr));
      }
      point(s.x, s.y, s.d, s.c, a);
    }
  }

  /**
   * One seam-anchored meteor with exact solid occlusion and a restrained 1px cold-silver glint.
   */
  // One straight meteor crosses the exposed seam band along its long axis,
  // tilted 15 degrees toward the shared down-left wind. The path is chosen at
  // launch so moving windows can only reveal or occlude it, never steer it.
  function meteorSeamPath() {
    const wide = geom.wide;
    const long = wide ? geom.h : geom.w;
    let cx = geom.w / 2, cy = geom.h / 2;
    if (wide) {
      const start = geom.upper ? geom.upper.x + geom.upper.w : 0;
      const end = geom.lower ? geom.lower.x : geom.w;
      if (end > start) cx = (start + end) / 2;
    } else {
      const start = geom.upper ? geom.upper.y + geom.upper.h : 0;
      const end = geom.lower ? geom.lower.y : geom.h;
      if (end > start) cy = (start + end) / 2;
    }
    const tilt = 15 * PI / 180;
    const dx = wide ? -sin(tilt) : -cos(tilt);
    const dy = wide ? cos(tilt) : sin(tilt);
    const span = long * 1.25;
    return { x: cx - dx * span / 2, y: cy - dy * span / 2, dx: dx * span, dy: dy * span };
  }

  function drawMeteors(t) {
    const local = (t + 2.18) % 5.8;
    const u = local / 1.35;
    if (u < 0 || u >= 1) return;
    const idx = floor((t + 2.18) / 5.8);
    if (meteorIndex !== idx || !meteorPath) {
      meteorIndex = idx;
      meteorPath = meteorSeamPath();
    }
    const path = meteorPath;
    const travel = 1 - (1 - u) ** 1.48;
    const sweep = min(travel, 0.44) * (0.78 + 0.22 * sin(PI * u));
    const posAt = k => ({ x: path.x + path.dx * k, y: path.y + path.dy * k });

    const head = posAt(travel);
    const tail = posAt(max(0, travel - sweep));
    const mid = posAt(max(0, travel - sweep * 0.5));
    const power = smooth(u / 0.16) * smooth((1 - u) / 0.28);
    if (power < 0.01) return;

    // Collinear points keep the streak straight; the existing evenodd air
    // clip still hides the portion behind either window.
    const g = ctx.createLinearGradient(head.x, head.y, tail.x, tail.y);
    g.addColorStop(0, '#ffffff');
    g.addColorStop(0.06, '#e6f7ff');
    g.addColorStop(0.28, 'rgba(164,218,255,0.68)');
    g.addColorStop(0.64, 'rgba(116,187,254,0.24)');
    g.addColorStop(1, 'rgba(102,155,255,0)');
    ctx.strokeStyle = g;
    ctx.lineCap = 'round';
    ctx.beginPath();
    ctx.moveTo(head.x, head.y);
    ctx.quadraticCurveTo(mid.x, mid.y, tail.x, tail.y);
    for (const [lw, a] of [[4.0, 0.045], [2.0, 0.12], [0.82, 0.96], [0.38, 0.68]]) {
      ctx.lineWidth = lw;
      ctx.globalAlpha = a * power;
      ctx.stroke();
    }
    halo(blueSpark, head.x, head.y, 0.56 * power, 4.0);
    point(head.x, head.y, 1.2, '#ffffff', power);

    // Grazing 1px cold-silver specular glint wherever the meteor crosses or skims a solid edge
    for (let s = 0; s < 5; s++) {
      const probe = posAt(max(0, travel - s * sweep * 0.19));
      const sdf = worldSDF(probe.x, probe.y, geom);
      if (!sdf) continue;
      const absD = abs(sdf.dist);
      if (absD < 26) {
        const proximity = (1 - absD / 26) ** 1.5;
        const weight = max(0.25, 1 - s * 0.16);
        const glintAlpha = power * proximity * weight * 0.82;
        drawRimGlint(ctx, sdf.cx, sdf.cy, sdf.nx, sdf.ny, 18 + 14 * proximity, 1.05, '228,244,255', glintAlpha, 3.0);
        lastRimSamples++;
      }
    }
  }

  // -------------------------------------------------------------------------
  // 2. SNOW (微雪) - 2-depth parallax + top-edge / r=68 shoulder accumulation and slide
  // -------------------------------------------------------------------------
  function buildSnow() {
    const { w, h } = geom;
    const rand = sequence(seed + 191 * 4);
    const nearRand = sequence(seed + 191 * 4 + 7919);
    const total = min(130, max(45, round((w * h) / 2800))) + min(220, max(85, round((w * h) / 1650)));
    const farCount = round(total * FAR_SHARE), nearCount = total - farCount;
    const wind = -0.22; // Gentle breeze from upper-right to lower-left

    const far = [];
    for (let i = 0; i < farCount; i++) {
      const depth = rand();
      const v = 13 + 12 * depth;
      far.push({
        x: rand() * (w + h * 0.32),
        y: rand() * (h + 24) - 12,
        v,
        wind: wind * (0.72 + 0.35 * depth),
        wave: 3.5 + 3.2 * rand(),
        freq: 0.042 + 0.025 * rand(),
        phase: rand() * TAU,
        diam: 0.55 + 0.62 * depth,
        alpha: 0.24 + 0.28 * depth,
      });
    }

    const near = [];
    const spawnSpanW = w + h * 0.35;
    // Every third near flake starts behind the upper window's lower edge,
    // so the lower sheet still receives top-edge impacts in the horizontal seam.
    for (let i = 0; i < nearCount; i++) {
      const depth = nearRand();
      const origin = nearRand();
      const seamBorn = !geom.wide && geom.upper && i % 3 === 0;
      const edge = seamBorn ? (geom.upper.r || 0) / 2 : 0;
      const x0 = seamBorn
        ? geom.upper.x + edge + origin * max(0, geom.upper.w - edge * 2)
        : origin * spawnSpanW - 14;
      const start = seamBorn ? geom.upper.y + geom.upper.h - 6 : -10;
      const v = 19 + 25 * depth;
      const wFactor = wind * (0.85 + 0.32 * depth);
      const wave = 4.8 + 2.8 * nearRand();
      const freq = 0.055 + 0.02 * nearRand();
      const phase = nearRand() * TAU;
      const px = z => x0 + wFactor * (z - start) + wave * (sin(z * freq + phase) - sin(start * freq + phase));

      // Solve first swept contact against upper and lower solid occluders
      let hit = null;
      const step = 6;
      for (let z = start; z < h + 16 && !hit; z += step) {
        const Z = min(z + step, h + 16);
        const ax = px(z), bx = px(Z);
        let best = null;
        for (let k = 0; k < geom.occluders.length; k++) {
          const c = sweepRoundedRect(ax, z, bx, Z, geom.occluders[k], 0.9, true);
          if (c && (!best || c.u < best.u)) best = c;
        }
        if (best) hit = best;
      }

      const endY = hit ? hit.y : h + 14;
      const fallDur = max(0.2, (endY - start) / v);
      const settleDur = hit ? (abs(hit.nx) > 0.24 ? 2.35 : 2.95) : 0;
      const period = max((h + 36) / v + 2.6, fallDur + settleDur + 0.35 + nearRand() * 0.55);

      near.push({
        px, start, endY, hit, fallDur, settleDur, period, v, depth, phase,
        offset: nearRand() * period,
        diam: 0.92 + 1.05 * depth,
        crystal: depth > 0.44,
      });
    }

    return { far, near };
  }

  function drawSnow(t) {
    const { w, h } = geom;

    // 1) Far background slow snow (occluded behind both windows -> rich depth)
    for (let i = 0; i < snowState.far.length; i++) {
      const f = snowState.far[i];
      const y = ((f.y + t * f.v) % (h + 24) + (h + 24)) % (h + 24) - 12;
      const rawX = f.x + f.wind * (y - f.y) + f.wave * sin(y * f.freq + f.phase);
      const span = w + 40;
      const x = ((rawX % span) + span) % span - 20;
      const a = geom.clearAir(x, y) * f.alpha;
      if (a < 0.01) continue;
      point(x, y, f.diam, '#dce9f8', a);
    }

    // 2) Subtle frosted micro-accumulation pillow along windward top edges & r=68 shoulders (seamless ribbon)
    for (let k = 0; k < geom.occluders.length; k++) {
      const occ = geom.occluders[k];
      drawContinuousRim(ctx, occ.perimeter, (pt, i) => {
        const upFactor = max(0, -pt.ny + pt.nx * 0.22);
        if (upFactor < 0.28) return null;
        if (occ.id === 'lower' && geom.upper) {
          const u = geom.upper;
          const wakeShift = -0.22 * max(0, pt.y - (u.y + u.h));
          if (pt.x > u.x + wakeShift + 4 && pt.x < u.x + u.w + wakeShift - 4) return null;
        }
        const breath = 0.76 + 0.24 * sin(t * 0.35 + i * 0.55);
        const a = geom.clearAir(pt.x, pt.y) * (upFactor ** 1.35) * 0.26 * breath;
        return a > 0.015 ? { rgb: '234,246,255', a } : null;
      }, 1.45, 4.2, 0.22);
    }

    // 3) Near interactive snow (top-edge bounce + arc shoulder glide)
    for (let i = 0; i < snowState.near.length; i++) {
      const p = snowState.near[i];
      const age = (p.offset + t) % p.period;

      if (age < p.fallDur) {
        const y = p.start + age * p.v;
        const x = p.px(y);
        if (x < -12 || x > w + 12) continue;
        const a = geom.clearAir(x, y) * (0.48 + 0.52 * p.depth);
        if (a < 0.01) continue;
        halo(snowSpark, x, y, a * 0.36, p.diam * 2.05);
        point(x, y, p.diam, '#eef6ff', a * (0.64 + 0.14 * sin(p.phase + t * 1.8)));
        if (p.crystal) {
          ctx.strokeStyle = '#e8f3ff';
          ctx.globalAlpha = sat(0.46 * a);
          ctx.lineWidth = 0.36;
          ctx.beginPath();
          for (let k = 0; k < 3; k++) {
            const th = p.phase + t * 0.55 + k * PI / 3;
            const dx = cos(th) * (1.2 + 0.45 * p.depth);
            const dy = sin(th) * (1.2 + 0.45 * p.depth);
            ctx.moveTo(x - dx, y - dy);
            ctx.lineTo(x + dx, y + dy);
          }
          ctx.stroke();
        }
        continue;
      }

      if (!p.hit || p.settleDur <= 0) continue;
      const u = (age - p.fallDur) / p.settleDur;
      if (u >= 1) continue;

      const hInfo = p.hit;
      const absNx = abs(hInfo.nx);
      let sx = hInfo.x, sy = hInfo.y;
      let fade = (1 - u) ** 1.45;
      let surfaceFade = 1;

      if (absNx > 0.22 && hInfo.occ) {
        // Curved shoulder (r=68 arch or corner): brief cling, then smooth gravity glide along exact arc
        const cling = smooth((u - 0.14) / 0.86);
        const dir = hInfo.nx >= 0 ? 1 : -1;
        const arcTravel = cling * cling * (18 + 26 * absNx);
        const approxX = hInfo.x + dir * arcTravel * max(0.25, abs(hInfo.ny));
        const approxY = hInfo.y + arcTravel * max(0.35, absNx);
        const proj = sdfRoundedRect(approxX, approxY, hInfo.occ);
        const clearance = -proj.ny - LANDING_NORMAL;
        if (clearance <= 0) continue;
        surfaceFade = smooth(clearance / LANDING_FADE);
        const detach = max(0, (u - 0.72) / 0.28);
        sx = proj.cx + proj.nx * (1.0 + detach * 4.5);
        sy = proj.cy + proj.ny * (1.0 + detach * 2.5) + detach * detach * 10;
      } else {
        // Flat top edge: soft micro-hop on landing, then settles into delicate snow bead
        const hop = sin(min(1, u * 5.2) * PI) * 1.45 * (1 - u);
        sx = hInfo.x - 1.2 * u;
        sy = hInfo.y - 0.65 - hop;
      }

      const a = geom.clearAir(sx, sy) * fade * surfaceFade;
      if (a < 0.01) continue;
      const core = (2.35 + 1.0 * p.depth) * (1 - 0.14 * u);
      halo(snowSpark, sx, sy, 0.42 * a, core * 1.5);
      point(sx, sy, core * 1.5, '#cfe7ff', 0.17 * a);
      point(sx, sy, core, '#f6fcff', 0.96 * a);
      if (u < 0.38) {
        ctx.globalAlpha = sat(0.48 * a * (1 - u / 0.38));
        ctx.strokeStyle = '#eaf6ff';
        ctx.lineWidth = 0.42;
        const arm = core * 0.48;
        ctx.beginPath();
        ctx.moveTo(sx - arm, sy); ctx.lineTo(sx + arm, sy);
        ctx.moveTo(sx, sy - arm); ctx.lineTo(sx, sy + arm);
        ctx.stroke();
      }
    }
  }

  // -------------------------------------------------------------------------
  // 3. RAIN (微雨) - 2-depth slanted rain + top-edge/r=68 splash + authentic rain shadow
  // -------------------------------------------------------------------------
  function buildRain() {
    const { w, h } = geom;
    const rand = sequence(seed + 191 * 5);
    const nearRand = sequence(seed + 191 * 5 + 7919);
    const windSign = -1; // Consistent upper-right to lower-left slanted rain
    const total = min(140, max(50, round((w * h) / 2500))) + min(280, max(110, round((w * h) / 1280)));
    const farCount = round(total * FAR_SHARE), nearCount = total - farCount;

    const far = [];
    for (let i = 0; i < farCount; i++) {
      const depth = rand();
      const v = 135 + 75 * depth;
      far.push({
        x: rand() * (w + h * 0.36),
        y: rand() * (h + 24) - 12,
        v,
        wind: windSign * (0.16 + 0.025 * depth),
        depth,
        alpha: 0.22 + 0.24 * depth,
      });
    }

    const near = [];
    const spawnSpanW = w + h * 0.36;
    // Every third near drop starts behind the upper window's lower edge,
    // so the lower sheet still receives top-edge impacts in the horizontal seam.
    for (let i = 0; i < nearCount; i++) {
      const depth = nearRand();
      const origin = nearRand();
      const seamBorn = !geom.wide && geom.upper && i % 3 === 0;
      const edge = seamBorn ? (geom.upper.r || 0) / 2 : 0;
      const x0 = seamBorn
        ? geom.upper.x + edge + origin * max(0, geom.upper.w - edge * 2)
        : origin * spawnSpanW - 12;
      const start = seamBorn ? geom.upper.y + geom.upper.h - 2 : -14;
      const v = 185 + 115 * depth;
      const wSlope = windSign * (0.18 + 0.032 * depth);
      const px = z => x0 + wSlope * (z - start);

      // Single exact swept segment from top to bottom against both occluders
      let hit = null;
      const endProbeY = h + 18;
      const endProbeX = px(endProbeY);
      for (let k = 0; k < geom.occluders.length; k++) {
        const c = sweepRoundedRect(x0, start, endProbeX, endProbeY, geom.occluders[k], 0.55, true);
        if (c && (!hit || c.u < hit.u)) hit = c;
      }

      const endY = hit ? hit.y : endProbeY;
      const fallDur = max(0.08, (endY - start) / v);
      const splashDur = hit ? 0.88 : 0;
      const period = max((h + 44) / v + 0.95, fallDur + splashDur + nearRand() * 0.38);

      near.push({
        x0, start, wSlope, px, endY, hit, fallDur, splashDur, period, v, depth,
        offset: nearRand() * period,
        tailIdx: min(15, max(0, round(depth * 15))),
      });
    }

    return { far, near, windSign };
  }

  function drawRain(t) {
    const { w, h } = geom;

    // 1) Subtle atmospheric rain mist outside the leeward shelter pocket (highlights authentic rain shadow)
    if (geom.upper) {
      const u = geom.upper;
      const shadowDrop = min(h - (u.y + u.h), 190);
      if (shadowDrop > 20) {
        const windDx = -0.195 * shadowDrop;
        ctx.save();
        // Very subtle cool ambient mist only in the rain-washed corridor, leaving the leeward shadow organically darker
        ctx.globalCompositeOperation = 'source-over';
        const g = ctx.createLinearGradient(u.x, u.y + u.h, u.x + windDx, u.y + u.h + shadowDrop);
        g.addColorStop(0, 'rgba(3,5,9,0.42)');
        g.addColorStop(0.55, 'rgba(3,5,9,0.22)');
        g.addColorStop(1, 'rgba(3,5,9,0)');
        ctx.fillStyle = g;
        ctx.beginPath();
        ctx.moveTo(u.x + 2, u.y + u.h);
        ctx.lineTo(u.x + u.w - 4, u.y + u.h);
        ctx.lineTo(u.x + u.w + windDx - 10, u.y + u.h + shadowDrop);
        ctx.lineTo(u.x + windDx - 6, u.y + u.h + shadowDrop);
        ctx.closePath();
        ctx.fill();
        ctx.restore();
      }
    }

    // 2) Far distant fine rain (occluded directly behind both windows)
    for (let i = 0; i < rainState.far.length; i++) {
      const f = rainState.far[i];
      const y = ((f.y + t * f.v) % (h + 24) + (h + 24)) % (h + 24) - 12;
      const span = w + h * 0.36;
      const x = ((f.x + f.wind * (y - f.y)) % span + span) % span - 16;
      const a = geom.clearAir(x, y) * f.alpha;
      if (a < 0.01) continue;
      const sprite = rainTails[min(15, round(f.depth * 7))];
      ctx.globalAlpha = sat(a * 0.72);
      ctx.drawImage(sprite.canvas, x - sprite.ox, y - sprite.oy, sprite.w, sprite.h);
    }

    // 3) Near foreground rain + top splashes + r=68 shoulder gliding beads
    for (let i = 0; i < rainState.near.length; i++) {
      const p = rainState.near[i];
      const age = (p.offset + t) % p.period;

      if (age < p.fallDur) {
        const y = p.start + age * p.v;
        const x = p.px(y);
        if (x < -12 || x > w + 12) continue;
        const a = geom.clearAir(x, y) * (0.52 + 0.48 * p.depth);
        if (a < 0.01) continue;
        const sprite = rainTails[p.tailIdx + (p.wSlope > 0 ? 16 : 0)];
        ctx.globalAlpha = sat(0.9 * a);
        ctx.drawImage(sprite.canvas, x - sprite.ox, y - sprite.oy, sprite.w, sprite.h);
        continue;
      }

      if (!p.hit || p.splashDur <= 0) continue;
      const u = (age - p.fallDur) / p.splashDur;
      if (u >= 1) continue;

      const hInfo = p.hit;
      const { nx, ny, angle } = hInfo;
      const fade = (1 - u) ** 1.62;
      let surfaceFade = 1;

      // Compute sliding water bead along the r=68 arch shoulder
      let bx = hInfo.x, by = hInfo.y;
      if (abs(nx) > 0.16 && hInfo.occ) {
        // Curved shoulder (r=68 lower arch or corner): bead rolls smoothly along the curve
        const dir = nx >= 0 ? 1 : -1;
        const arcSlide = u * u * (24 + 34 * abs(nx));
        const proj = sdfRoundedRect(hInfo.x + dir * arcSlide * abs(ny), hInfo.y + arcSlide * max(0.35, abs(nx)), hInfo.occ);
        const clearance = -proj.ny - LANDING_NORMAL;
        if (clearance <= 0) continue;
        surfaceFade = smooth(clearance / LANDING_FADE);
        bx = proj.cx + proj.nx * 0.8;
        by = proj.cy + proj.ny * 0.8;
      } else {
        // Flat top edge: slight wind-pushed micro-bead
        bx = hInfo.x - 1.8 * u;
        by = hInfo.y - 0.45 * (1 - u);
      }

      const a = geom.clearAir(hInfo.x, hInfo.y) * fade * surfaceFade;
      if (a < 0.008) continue;
      const main = (1.55 + 0.85 * p.depth) * (1 - 0.14 * u);
      point(bx, by, main * 1.85, '#9ec3ec', 0.24 * a * (1 - u));
      point(bx, by, main, '#eaf5ff', 0.96 * a);
      // Elongated water streak tail for sliding shoulder beads
      if (abs(nx) > 0.35 && u > 0.12) {
        ctx.strokeStyle = 'rgba(206,230,255,0.42)';
        ctx.globalAlpha = sat(a * 0.72);
        ctx.lineWidth = 0.75;
        ctx.beginPath();
        ctx.moveTo(bx, by);
        ctx.lineTo(lerp(bx, hInfo.x, 0.42), lerp(by, hInfo.y, 0.42));
        ctx.stroke();
      }

      // Crisp normal-aligned splash micro-droplets
      const n = p.depth > 0.52 ? 3 : 2;
      const ca = cos(angle), sa = sin(angle);
      for (let k = 0; k < n; k++) {
        const side = k === 0 ? -1 : k === 1 ? 1 : 0.18;
        const ldx = side * (1.1 + u * (3.4 + p.depth * 2.4)) - 0.55 * u;
        const ldy = -0.6 - (k === 0 ? 11.5 : k === 1 ? 7.8 : 14.5) * u * (1 - 0.72 * u);
        const sx = hInfo.x + ca * ldx - sa * ldy;
        const sy = hInfo.y + sa * ldx + ca * ldy;
        const bead = (0.78 + 0.36 * p.depth) * (1 - 0.26 * u);
        point(sx, sy, bead * 1.15, '#b7d5f4', 0.36 * a * (1 - u));
        point(sx, sy, bead, '#ddf0ff', 0.88 * a * (1 - 0.26 * u));
      }
    }
  }

  // -------------------------------------------------------------------------
  // 4. FIREFLIES (流萤) - Full-screen 2-depth roaming + SDF steering/lingering + <=14px warm rim bounce
  // -------------------------------------------------------------------------
  // Only upward-facing rims take part in steering or glow; vertical walls
  // simply occlude the background world.
  function landingSDF(px, py) {
    let best = null;
    for (let i = 0; i < geom.occluders.length; i++) {
      const occ = geom.occluders[i];
      const hit = sdfRoundedRect(px, py, occ);
      if (hit.ny < -LANDING_NORMAL && (!best || hit.dist < best.dist)) {
        hit.which = occ.id;
        hit.occ = occ;
        best = hit;
      }
    }
    return best;
  }

  function buildFireflies() {
    const { w, h } = geom;
    const rand = sequence(seed + 21);
    const total = min(130, max(54, round((w * h) / 3600)));
    const list = [];

    for (let i = 0; i < total; i++) {
      const isNear = i >= round(total * FAR_SHARE);
      const depth = rand();
      // Place some near fireflies near window edges so lingering & rim bounce are immediately alive
      let x = (0.04 + 0.92 * rand()) * w;
      let y = (0.04 + 0.92 * rand()) * h;
      let lingerOcc = null;

      if (isNear && geom.occluders.length > 0 && rand() < 0.58) {
        const occ = geom.occluders[floor(rand() * geom.occluders.length)];
        const rimPts = occ.perimeter.filter(p => p.ny < -LANDING_NORMAL);
        if (rimPts.length > 0) {
          // Prefer upward-facing shoulders so lingering reflections stay on top edges.
          const arcPts = rimPts.filter(p => p.isArc);
          const pool = arcPts.length > 4 && rand() < 0.62 ? arcPts : rimPts;
          const pt = pool[floor(rand() * pool.length)];
          const standoff = 4.2 + rand() * 8.5;
          x = pt.x + pt.nx * standoff;
          y = pt.y + pt.ny * standoff;
          lingerOcc = occ.id;
        }
      } else if (isNear && insideAnyOccluder(x, y, geom, 6)) {
        const sdf = landingSDF(x, y);
        if (sdf) {
          x = sdf.cx + sdf.nx * (8 + rand() * 16);
          y = sdf.cy + sdf.ny * (8 + rand() * 16);
        }
      }

      const ang = rand() * TAU;
      const spd = isNear ? (10 + 13 * rand()) : (7 + 9 * rand());
      list.push({
        isNear,
        x, y,
        baseX: x, baseY: y,
        vx: cos(ang) * spd,
        vy: sin(ang) * spd,
        spd,
        lingerOcc,
        lingerDir: rand() < 0.5 ? -1 : 1,
        rate: 0.92 + 1.45 * rand(),
        phase: rand() * TAU,
        wanderFreq: 0.42 + 0.48 * rand(),
        depth: isNear ? (0.64 + 0.36 * depth) : (0.38 + 0.32 * depth),
        d: isNear ? (0.95 + 0.65 * depth) : (0.65 + 0.42 * depth),
        trail: isNear && rand() < 0.36,
        hist: [],
      });
    }
    return { list, lastT: 0 };
  }

  function stepFireflies(t, dt) {
    const { w, h } = geom;
    const safeDt = min(0.05, max(0, dt));
    if (safeDt <= 0) return;

    for (let i = 0; i < fireflyState.list.length; i++) {
      const f = fireflyState.list[i];
      const q = t * f.wanderFreq + f.phase;

      if (!f.isNear) {
        // Deep fireflies roam freely across the entire screen, passing cleanly behind windows
        f.vx += (cos(q * 1.15) * 10 - f.vx * 0.45) * safeDt;
        f.vy += (sin(q * 0.87 + 1.3) * 10 - f.vy * 0.45) * safeDt;
        f.x += f.vx * safeDt;
        f.y += f.vy * safeDt;
        if (f.x < -12) f.x += w + 24;
        if (f.x > w + 12) f.x -= w + 24;
        if (f.y < -12) f.y += h + 24;
        if (f.y > h + 12) f.y -= h + 24;
        continue;
      }

      // Near fireflies: organic wandering + upward-rim steering + lingering orbit
      let ax = cos(q * 1.3 + sin(q * 0.5)) * 16;
      let ay = sin(q * 1.1 + cos(q * 0.63)) * 14;

      const sdf = landingSDF(f.x, f.y);
      if (sdf) {
        const d = sdf.dist;
        const tx = -sdf.ny * f.lingerDir;
        const ty = sdf.nx * f.lingerDir;

        if (d < 26) {
          // Smooth repulsive cushion keeps fireflies from penetrating solid windows
          const push = max(0, (26 - d) / 26);
          const repel = (d < 4 ? 140 : 48) * push * push;
          ax += sdf.nx * repel;
          ay += sdf.ny * repel;
          // Follow the local tangent through the rounded shoulders.
          const glide = (f.lingerOcc ? 22 : 14) * smooth((24 - d) / 18);
          ax += tx * glide;
          ay += ty * glide;
        } else if (f.lingerOcc && d < 54 && sdf.which === f.lingerOcc) {
          // Gentle attraction back toward the preferred upward-rim corridor (6..14px)
          ax -= sdf.nx * 7.5;
          ay -= sdf.ny * 7.5;
          ax += tx * 8;
          ay += ty * 8;
        }
      }

      f.vx = (f.vx + ax * safeDt) * exp(-1.15 * safeDt);
      f.vy = (f.vy + ay * safeDt) * exp(-1.15 * safeDt);
      const speed = hypot(f.vx, f.vy);
      if (speed > f.spd * 1.35) {
        const s = (f.spd * 1.35) / speed;
        f.vx *= s;
        f.vy *= s;
      }

      f.x += f.vx * safeDt;
      f.y += f.vy * safeDt;

      // Wrap beyond the glow radius, preserving velocity and upward-rim steering.
      if (f.x < -12) f.x += w + 24;
      if (f.x > w + 12) f.x -= w + 24;
      if (f.y < -12) f.y += h + 24;
      if (f.y > h + 12) f.y -= h + 24;

      // Keep the same upward-rim contact stable; side walls stay pure occlusion.
      const post = landingSDF(f.x, f.y);
      if (post && post.dist < 3.0) {
        f.x = post.cx + post.nx * 3.0;
        f.y = post.cy + post.ny * 3.0;
        const vn = f.vx * post.nx + f.vy * post.ny;
        if (vn < 0) {
          f.vx -= 1.35 * vn * post.nx;
          f.vy -= 1.35 * vn * post.ny;
        }
      }

      if (f.trail) {
        f.hist.push(f.x, f.y);
        if (f.hist.length > 14) f.hist.splice(0, 2);
      }
    }
  }

  function drawFireflies(t) {
    for (let i = 0; i < fireflyState.list.length; i++) {
      const f = fireflyState.list[i];
      const q = t * f.wanderFreq + f.phase;
      const pulse = (0.5 + 0.5 * cos(f.phase + t * f.rate + 0.65 * sin(q))) ** 1.45;
      const a = geom.clearAir(f.x, f.y) * (0.14 + 0.86 * pulse) * f.depth;
      if (a < 0.012) continue;

      // Subtle flight trail for bright foreground fireflies
      if (f.trail && pulse > 0.42 && f.hist.length >= 4) {
        const n = f.hist.length >> 1;
        for (let k = 0; k < n - 1; k++) {
          const frac = (k + 1) / n;
          point(f.hist[k * 2], f.hist[k * 2 + 1], 0.68, '#ffc271', a * frac * 0.16);
        }
      }

      halo(goldSpark, f.x, f.y, (f.isNear ? 0.64 : 0.42) * a, 2.4 + 3.0 * f.depth);
      point(f.x, f.y, f.d, '#ffd993', a);
      point(f.x, f.y, f.d * 0.82, '#fffbea', a * 1.15);

      // Warm breathing rim bounce when a near firefly glides above an upward-facing edge/arch.
      if (f.isNear) {
        const sdf = landingSDF(f.x, f.y);
        if (sdf && sdf.dist >= 0 && sdf.dist <= 16) {
          const prox = (1 - sdf.dist / 16) ** 1.3;
          const rimA = a * prox * 0.95;
          if (rimA > 0.015) {
            drawRimGlint(ctx, sdf.cx, sdf.cy, sdf.nx, sdf.ny, 8 + 5 * prox, 1.65, '255,208,128', rimA, 4.0);
            lastRimSamples++;
          }
        }
      }
    }
  }

  // -------------------------------------------------------------------------
  // 5. PETALS (轻瓣) - 2-depth pearlescent petals + fall->cling->arc-slide->liftoff physics
  // -------------------------------------------------------------------------
  function drawPetalShape(x, y, diam, tilt, z, alpha, tintShift = 0) {
    if (alpha < 0.01) return;
    const face = 0.24 + 0.76 * abs(z);
    ctx.save();
    ctx.translate(x, y);
    ctx.rotate(tilt);
    ctx.scale(diam / 9, (diam / 8) * face);
    const light = ctx.createLinearGradient(-1.4, -2.2, 1.4, 2.2);
    if (tintShift > 0.5) {
      // Signature surface.js pearlescent moonlight ivory with whisper-blush warmth
      light.addColorStop(0, '#fffafe');
      light.addColorStop(0.42, '#ded6de');
      light.addColorStop(0.58, '#a69da9');
      light.addColorStop(1, 'rgba(255,248,252,0.42)');
    } else {
      // Classic surface.js silvery-ivory pearl petal
      light.addColorStop(0, '#f9fbff');
      light.addColorStop(0.41, '#c8cdd4');
      light.addColorStop(0.55, '#9399a4');
      light.addColorStop(1, 'rgba(255,255,255,0.4)');
    }
    ctx.globalAlpha = sat(alpha * (0.64 + 0.20 * z + 0.14 * face));
    ctx.fillStyle = light;
    ctx.beginPath();
    ctx.moveTo(-4.5, 0.6);
    ctx.bezierCurveTo(-2.1, -1.2, 2.5, -3.2, 4.5, -0.95);
    ctx.bezierCurveTo(3.7, 1.45, -1.1, 2.45, -4.5, 0.6);
    ctx.fill();
    ctx.strokeStyle = 'rgba(255,255,255,0.68)';
    ctx.lineWidth = 0.32;
    ctx.beginPath();
    ctx.moveTo(-4.15, 0.56);
    ctx.quadraticCurveTo(1, -1.25, 4.33, -0.93);
    ctx.stroke();
    ctx.restore();
  }

  function buildPetals() {
    const { w, h } = geom;
    const rand = sequence(seed + 191 * 6);
    const total = min(40, max(18, round((w * h) / 9600))) + min(76, max(38, round((w * h) / 4700)));
    const farCount = round(total * FAR_SHARE), nearCount = total - farCount;

    const far = [];
    for (let i = 0; i < farCount; i++) {
      const depth = rand();
      far.push({
        x: rand() * (w + 160),
        y: rand() * (h + 40) - 20,
        v: 10 + 8 * depth,
        wind: -0.24 - 0.08 * depth,
        wave: 6 + 4 * rand(),
        freq: 0.068 + 0.02 * rand(),
        phase: rand() * TAU,
        yaw: rand() * TAU,
        diam: 3.8 + 2.8 * depth,
        alpha: 0.24 + 0.22 * depth,
        tint: rand(),
      });
    }

    const near = [];
    function spawnNear(p, initialSpread = false) {
      const depth = rand();
      const x = rand() * (w + h * 0.34) - 10;
      const y = initialSpread ? rand() * (h * 0.92) : -12 - rand() * 40;
      p.x = x;
      p.y = y;
      p.vx = -(6.5 + 6.5 * depth);
      p.vy = 14 + 13 * depth;
      p.baseVy = p.vy;
      p.baseVx = p.vx;
      p.depth = depth;
      p.diam = 5.0 + 4.4 * depth;
      p.phase = rand() * TAU;
      p.yaw = rand() * TAU;
      p.tint = rand();
      p.state = 'fall'; // 'fall' | 'cling' | 'slide' | 'liftoff'
      p.stateAge = 0;
      p.clingDur = 0.55 + 0.55 * rand();
      p.slideDur = 1.25 + 1.10 * rand();
      p.slideDir = 0;
      p.occ = null;
      p.nx = 0;
      p.ny = -1;
      p.surfAngle = 0;
      p.cooldown = 0;
      // Seed natural initial shoulder/rim population on mount so all 4 stages are alive from frame 1
      if (initialSpread && geom.occluders.length > 0 && rand() < 0.28) {
        const occ = geom.occluders[rand() < 0.55 && geom.lower ? geom.occluders.length - 1 : 0];
        const rimPts = occ.perimeter.filter(pt => pt.ny < -LANDING_NORMAL);
        if (rimPts.length > 0) {
          const pt = rimPts[floor(rand() * rimPts.length)];
          p.x = pt.x + pt.nx * 1.6;
          p.y = pt.y + pt.ny * 1.6;
          p.occ = occ;
          p.nx = pt.nx;
          p.ny = pt.ny;
          p.surfAngle = atan2(pt.nx, -pt.ny);
          p.slideDir = abs(pt.nx) > 0.14 ? (pt.nx >= 0 ? 1 : -1) : -1;
          p.state = rand() < 0.45 ? 'cling' : 'slide';
          p.stateAge = rand() * 0.4;
          return;
        }
      }
      // If initially spawned inside a solid window, push cleanly to air or onto rim
      if (initialSpread && insideAnyOccluder(p.x, p.y, geom, 2)) {
        const sdf = landingSDF(p.x, p.y);
        if (sdf) {
          p.x = sdf.cx + sdf.nx * 2.2;
          p.y = sdf.cy + sdf.ny * 2.2;
          if (rand() < 0.65) {
            p.state = rand() < 0.45 ? 'cling' : 'slide';
            p.stateAge = rand() * 0.35;
            p.occ = sdf.occ;
            p.nx = sdf.nx;
            p.ny = sdf.ny;
            p.surfAngle = atan2(sdf.nx, -sdf.ny);
            p.slideDir = abs(sdf.nx) > 0.14 ? (sdf.nx >= 0 ? 1 : -1) : -1;
          }
        }
      }
    }

    for (let i = 0; i < nearCount; i++) {
      const p = {};
      spawnNear(p, true);
      near.push(p);
    }

    return { far, near, spawnNear };
  }

  function stepPetals(t, dt) {
    const { w, h } = geom;
    const safeDt = min(0.05, max(0, dt));
    if (safeDt <= 0) return;

    for (let i = 0; i < petalState.near.length; i++) {
      const p = petalState.near[i];
      p.stateAge += safeDt;
      if (p.cooldown > 0) p.cooldown -= safeDt;

      const gust = sin(t * 0.85 + p.phase) * 5.5 + cos(t * 0.42 + p.y * 0.015) * 3.5;

      if (p.state === 'fall' || p.state === 'liftoff') {
        const liftBoost = p.state === 'liftoff' ? exp(-p.stateAge * 2.4) : 0;
        const targetVx = p.baseVx + gust - liftBoost * 16;
        const targetVy = p.baseVy + sin(t * 1.6 + p.phase) * 3.2 - liftBoost * 24;
        p.vx = lerp(p.vx, targetVx, min(1, safeDt * 2.6));
        p.vy = lerp(p.vy, targetVy, min(1, safeDt * 2.4));

        const nxPos = p.x + p.vx * safeDt;
        const nyPos = p.y + p.vy * safeDt;

        if (p.state === 'liftoff' && p.stateAge > 0.72) {
          p.state = 'fall';
          p.stateAge = 0;
        }

        // Check swept collision with solid windows
        let hit = null;
        if (p.cooldown <= 0) {
          for (let k = 0; k < geom.occluders.length; k++) {
            const c = sweepRoundedRect(p.x, p.y, nxPos, nyPos, geom.occluders[k], 1.4, true);
            if (c && (!hit || c.u < hit.u)) hit = c;
          }
        }

        if (hit) {
          // Land softly -> enter CLING (轻贴停顿)
          p.x = hit.x + hit.nx * 0.5;
          p.y = hit.y + hit.ny * 0.5;
          p.occ = hit.occ;
          p.nx = hit.nx;
          p.ny = hit.ny;
          p.surfAngle = hit.angle;
          p.slideDir = abs(hit.nx) > 0.14 ? (hit.nx >= 0 ? 1 : -1) : -1;
          p.state = 'cling';
          p.stateAge = 0;
        } else {
          p.x = nxPos;
          p.y = nyPos;
        }
      } else if (p.state === 'cling') {
        // Gentle pause on upward-facing edges and r=68 arch shoulders with micro-tremor
        if (p.occ) {
          const proj = sdfRoundedRect(p.x, p.y, p.occ);
          p.x = proj.cx + proj.nx * 1.4;
          p.y = proj.cy + proj.ny * 1.4;
          p.nx = proj.nx;
          p.ny = proj.ny;
          p.surfAngle = atan2(proj.nx, -proj.ny);
        }
        if (p.stateAge >= p.clingDur) {
          p.state = 'slide';
          p.stateAge = 0;
        }
      } else if (p.state === 'slide') {
        // Smooth tumbling slide along the r=68 circular shoulder or edge tangent
        if (!p.occ) {
          p.state = 'liftoff';
          p.stateAge = 0;
        } else {
          // Tangent unit vector pointing along slideDir (downward on curved shoulders)
          let tx = -p.ny * p.slideDir;
          let ty = p.nx * p.slideDir;
          // Make sure tangent runs downward on curved shoulders or with wind on flat top
          if (abs(p.nx) > 0.14 && ty < 0) { tx = -tx; ty = -ty; }
          if (abs(p.nx) <= 0.14 && tx > 0) { tx = -tx; ty = -ty; }

          const slopeAccel = 14 + 34 * abs(p.nx);
          const slideSpeed = (8 + slopeAccel * min(1, p.stateAge * 1.4));
          const stepX = p.x + tx * slideSpeed * safeDt;
          const stepY = p.y + ty * slideSpeed * safeDt;
          const proj = sdfRoundedRect(stepX, stepY, p.occ);

          p.x = proj.cx + proj.nx * 1.5;
          p.y = proj.cy + proj.ny * 1.5;
          p.nx = proj.nx;
          p.ny = proj.ny;
          p.surfAngle = atan2(proj.nx, -proj.ny);

          // Peeling liftoff: finished slide, reached a lateral face, or breeze lifts it.
          const pastShoulder = p.ny > -LANDING_NORMAL || (abs(p.nx) > 0.86 && p.stateAge > 0.35);
          if (p.stateAge >= p.slideDur || pastShoulder) {
            p.state = 'liftoff';
            p.stateAge = 0;
            p.cooldown = 0.65;
            p.vx = p.nx * 15 + p.baseVx * 1.15;
            p.vy = p.ny * 14 - 8;
            p.occ = null;
          }
        }
      }

      if (p.y > h + 28 || p.x < -36 || p.x > w + 48) {
        petalState.spawnNear(p, false);
      }
    }
  }

  function drawPetals(t) {
    const { w, h } = geom;

    // 1) Far drifting petals (occluded behind both solid windows)
    for (let i = 0; i < petalState.far.length; i++) {
      const f = petalState.far[i];
      const y = ((f.y + t * f.v) % (h + 40) + (h + 40)) % (h + 40) - 20;
      const span = w + 160;
      const x = ((f.x + f.wind * (y - f.y) + f.wave * sin(y * f.freq + f.phase)) % span + span) % span - 40;
      const a = geom.clearAir(x, y) * f.alpha;
      if (a < 0.01) continue;
      const q = f.phase + t * 1.32;
      const z = cos(q + f.yaw + 0.34 * sin(q));
      const tilt = 0.52 * sin(q * 0.82) + 0.72 * sin(f.yaw) - 0.42;
      drawPetalShape(x, y, f.diam, tilt, z, a, f.tint);
    }

    // 2) Near interactive petals
    for (let i = 0; i < petalState.near.length; i++) {
      const p = petalState.near[i];
      if (p.x < -20 || p.x > w + 20 || p.y < -20 || p.y > h + 20) continue;
      const a = geom.clearAir(p.x, p.y) * (0.56 + 0.44 * p.depth);
      if (a < 0.01) continue;

      const q = p.phase + t * (p.state === 'cling' ? 0.55 : p.state === 'slide' ? 2.4 : 1.54);
      let z = cos(q + p.yaw + 0.36 * sin(q));
      let tilt = 0.56 * sin(q * 0.86) + 0.75 * sin(p.yaw) - 0.42;

      if (p.state === 'cling') {
        // Flush rest with micro-breeze flutter
        const settle = smooth(p.stateAge / 0.18);
        tilt = lerp(tilt, p.surfAngle + 0.06 * sin(t * 4.5 + p.phase), settle);
        z = lerp(z, 0.82, settle * 0.65);
      } else if (p.state === 'slide') {
        // Tumbling roll along the r=68 shoulder curve
        const roll = sin(p.stateAge * 5.2 + p.phase) * 0.38;
        tilt = p.surfAngle + roll;
        z = cos(p.stateAge * 3.8 + p.yaw);
      }

      drawPetalShape(p.x, p.y, p.diam, tilt, z, a, p.tint);
    }
  }

  // -------------------------------------------------------------------------
  // 6. AURORA (极光) - Full-screen continuous silk curtains + live sampled atmospheric rim bounce
  // -------------------------------------------------------------------------
  function buildAurora() {
    // Upscale a small column buffer rather than sampling every screen pixel.
    const cw = min(92, max(68, round(geom.w * 0.21)));
    const ch = min(260, max(160, round(geom.h * 0.31)));
    const layer = document.createElement('canvas');
    layer.width = cw;
    layer.height = ch;
    const c = layer.getContext('2d');

    function beam(rgb) {
      const band = document.createElement('canvas');
      band.width = 1;
      band.height = 256;
      const b = band.getContext('2d');
      const grad = b.createLinearGradient(0, 0, 0, 256);
      for (const [k, a, j] of [
        [0, 0, 0], [0.22, 0.12, 0], [0.48, 0.32, 1], [0.65, 0.58, 1],
        [0.76, 0.94, 2], [0.79, 1, 2], [0.82, 0.85, 2], [0.87, 0.38, 1],
        [0.92, 0.12, 1], [1, 0, 1],
      ]) {
        grad.addColorStop(k, `rgba(${rgb[j]},${a})`);
      }
      b.fillStyle = grad;
      b.fillRect(0, 0, 1, 256);
      return band;
    }

    // Exact surface.js northern-lights palette (refined indigo-violet, emerald-teal, luminous mint)
    const palette = [
      [[80, 72, 165], [45, 90, 175], [75, 121, 196]],
      [[55, 89, 158], [33, 137, 153], [88, 207, 175]],
      [[52, 97, 139], [55, 152, 159], [126, 220, 196]],
    ];
    const bands = palette.map(p => beam(p.map(rgb => rgb.join(','))));

    return { layer, c, cw, ch, bands, palette, tick: -999 };
  }

  /**
   * Shared analytical aurora radiance profile: drives both the curtain buffer
   * and real-time window-edge atmospheric rim sampling.
   */
  function evalAuroraColumn(xNorm, t) {
    const a = 0.23 * t, b = 0.39 * t;
    const z = xNorm * TAU + (geom.wide ? 1.25 : 0);
    const f = z * 2.15 + a;
    const ripple = sin(f * 2.6 + 1.65 * sin(f + 1.2) - b);
    const fold = f + 1.15 * sin(f - 0.7) + 0.19 * ripple;
    const warp = sin(fold) + 0.17 * ripple + 0.036 * sin(13 * fold - b);
    const grain = 0.56 + 0.23 * sin(z * 27 + 3 * warp + b) + 0.14 * sin(59 * z + 6 * warp - a) + 0.07 * sin(z * 97 + b);
    const base = (geom.wide ? 0.64 : 0.53) + 0.14 * warp + 0.065 * cos(3 * z - b);
    const power = (0.66 + 0.34 * cos(z * 3 + 0.5 * sin(f) - a)) * (0.64 + 0.40 * grain);

    return {
      b0: { level: 0.42 + 0.16 * sin(z * 1.54 + 0.6 * ripple - b), span: 0.96, alpha: 0.38 * (0.5 + 0.5 * grain) },
      b1: { level: base, span: 0.72 + 0.22 * cos(f + a), alpha: 0.58 * power },
      b2: { level: base + 0.064 * sin(1.84 * f - b) + 0.038, span: 0.48 + 0.1 * grain, alpha: 0.30 * power * grain },
    };
  }

  function sampleAuroraAt(px, py, t) {
    const xNorm = sat(px / geom.w);
    const yNorm = sat(py / geom.h);
    const col = evalAuroraColumn(xNorm, t);
    const list = [col.b0, col.b1, col.b2];
    let r = 0, g = 0, b = 0, total = 0;

    for (let k = 0; k < 3; k++) {
      const s = list[k];
      const top = s.level - 0.79 * s.span;
      const u = (yNorm - top) / max(0.05, s.span);
      if (u <= 0 || u >= 1) continue;
      // Analytical match to vertical beam luminance curve (peaks near u=0.79)
      const env = u < 0.79 ? (u / 0.79) ** 1.85 : max(0, 1 - (u - 0.79) / 0.21) ** 1.65;
      const w = env * s.alpha;
      const pal = auroraState.palette[k];
      const cIdx = u < 0.35 ? 0 : u < 0.68 ? 1 : 2;
      r += pal[cIdx][0] * w;
      g += pal[cIdx][1] * w;
      b += pal[cIdx][2] * w;
      total += w;
    }
    if (total < 0.01) return null;
    const inv = 1 / total;
    return {
      r: min(255, round(r * inv * 1.12)),
      g: min(255, round(g * inv * 1.12)),
      b: min(255, round(b * inv * 1.12)),
      intensity: sat(total * 1.25),
    };
  }

  function drawAurora(t) {
    const { w, h } = geom;
    const st = auroraState;
    const tick = floor(16 * t);
    if (st.tick !== tick) {
      st.tick = tick;
      const { c, cw, ch, bands } = st;
      c.clearRect(0, 0, cw, ch);
      c.globalCompositeOperation = 'lighter';
      for (let i = 0; i < cw; i++) {
        const xNorm = (i + 0.5) / cw;
        const col = evalAuroraColumn(xNorm, t);
        const list = [col.b0, col.b1, col.b2];
        for (let k = 0; k < 3; k++) {
          const s = list[k];
          c.globalAlpha = sat(s.alpha);
          c.drawImage(bands[k], i, ch * (s.level - 0.79 * s.span), 1, ch * s.span);
        }
      }
      c.globalAlpha = 1;
    }

    ctx.globalAlpha = 0.94;
    ctx.imageSmoothingEnabled = true;
    ctx.drawImage(st.layer, 0, 0, w, h);

    // Keep subtle quiet darkness immediately behind the two eyes
    if (geom.eyes.active) {
      ctx.save();
      ctx.globalCompositeOperation = 'destination-out';
      ctx.translate(geom.eyes.x, geom.eyes.y);
      ctx.scale(geom.wide ? 22 : 42, geom.wide ? 42 : 22);
      const mask = ctx.createRadialGradient(0, 0, 0.48, 0, 0, 1);
      mask.addColorStop(0, 'rgba(0,0,0,0.85)');
      mask.addColorStop(1, 'rgba(0,0,0,0)');
      ctx.fillStyle = mask;
      ctx.fillRect(-1, -1, 2, 2);
      ctx.restore();
    }

    // Core Upgrade: Seamless Real-time Atmospheric Rim Bounce along upper 4 edges & lower r=68 arch
    for (let k = 0; k < geom.occluders.length; k++) {
      lastRimSamples += drawContinuousRim(ctx, geom.occluders[k].perimeter, pt => {
        const sample = sampleAuroraAt(pt.x, pt.y, t);
        if (!sample || sample.intensity < 0.06) return null;
        const skyFacing = 0.60 + 0.40 * max(0, -pt.ny * 0.7 + 0.3);
        const a = geom.clearAir(pt.x, pt.y) * sample.intensity * skyFacing * 0.76;
        return a > 0.02 ? { rgb: `${sample.r},${sample.g},${sample.b}`, a } : null;
      }, 1.45, 7.6, 0.22);
    }
  }

  // -------------------------------------------------------------------------
  // 7. NEBULA (星云) - Full-screen translucent cosmic dust + depth stardust + ridge edge backlight
  // -------------------------------------------------------------------------
  function buildNebula() {
    const { w, h } = geom;
    const rand = sequence(seed + 73);
    const noise = Array.from({ length: 4096 }, rand);

    function cloud(x, y) {
      const i = floor(x), j = floor(y);
      const u = smooth(x - i), v = smooth(y - j);
      const row = n => noise[(i + n * 64) & 4095] * (1 - u) + noise[(i + 1 + n * 64) & 4095] * u;
      return row(j) * (1 - v) + row(j + 1) * v;
    }

    // Preserve exact surface.js slate-blue + dusty-lavender palette + delicate bright-ridge spine
    const layerSpecs = [
      { rgb: [132, 160, 198], phase: 0, widthMul: 34, gain: 74 },
      { rgb: [153, 136, 190], phase: 1.25, widthMul: 38, gain: 68 },
      { rgb: [180, 202, 232], phase: 0.45, widthMul: 86, gain: 44 }, // Gossamer luminous spine
    ];

    const layers = layerSpecs.map((spec, k) => {
      const layer = document.createElement('canvas');
      const nx = layer.width = max(1, round(240 * w / max(w, h)));
      const ny = layer.height = max(1, round(240 * h / max(w, h)));
      const ink = layer.getContext('2d');
      const pixels = ink.createImageData(nx, ny);
      const field = new Float32Array(nx * ny);

      for (let j = 0; j < ny; j++) {
        for (let i = 0; i < nx; i++) {
          const x = i / nx, y = j / ny;
          const u = i / 36 + 11 * k, v = j / 36;
          const swirl = cloud(u, v) - 0.5;
          const lane = y - 0.36 - 0.18 * sin(4.8 * x + spec.phase) - 0.16 * swirl;
          const dust = 0.62 * cloud(u * 2, v * 2 + swirl) + 0.26 * cloud(u * 5, v * 5) + 0.12 * cloud(u * 13, v * 13);
          const a = spec.gain * exp(-lane * lane * spec.widthMul) * dust * dust;
          const idx = j * nx + i;
          field[idx] = sat(a / 75);
          const pos = idx * 4;
          pixels.data[pos] = spec.rgb[0];
          pixels.data[pos + 1] = spec.rgb[1];
          pixels.data[pos + 2] = spec.rgb[2];
          pixels.data[pos + 3] = min(255, round(a));
        }
      }
      ink.putImageData(pixels, 0, 0);
      return { canvas: layer, nx, ny, field, rgb: spec.rgb, k };
    });

    // Subtle multi-depth cosmic stardust orbiting around the windows
    const dustCount = min(75, max(32, round((w * h) / 5600)));
    const stardust = [];
    for (let i = 0; i < dustCount; i++) {
      const isNear = i >= round(dustCount * FAR_SHARE);
      stardust.push({
        isNear,
        x: rand() * w,
        y: rand() * h,
        vx: (rand() - 0.5) * (isNear ? 5.5 : 2.5),
        vy: (rand() - 0.5) * (isNear ? 3.8 : 1.8),
        phase: rand() * TAU,
        d: isNear ? (0.7 + 0.65 * rand()) : (0.45 + 0.45 * rand()),
        a: isNear ? (0.28 + 0.34 * rand()) : (0.16 + 0.22 * rand()),
        c: rand() < 0.55 ? '#dce8fb' : '#dfd6f5',
      });
    }

    return { layers, stardust };
  }

  function sampleNebulaAt(px, py, t) {
    const { w, h } = geom;
    let r = 0, g = 0, b = 0, total = 0;
    for (let i = 0; i < nebulaState.layers.length; i++) {
      const L = nebulaState.layers[i];
      const ox = w * (-0.08 + 0.05 * sin(0.056 * t + 3 * L.k));
      const oy = h * (-0.08 + 0.05 * cos(0.07 * t + 2 * L.k));
      const u = (px - ox) / (w * 1.16);
      const v = (py - oy) / (h * 1.16);
      if (u < 0 || u >= 1 || v < 0 || v >= 1) continue;
      const ix = min(L.nx - 1, max(0, floor(u * L.nx)));
      const iy = min(L.ny - 1, max(0, floor(v * L.ny)));
      const layerAlpha = 0.56 + 0.12 * sin(0.19 * t + 3 * L.k);
      const val = L.field[iy * L.nx + ix] * layerAlpha;
      r += L.rgb[0] * val;
      g += L.rgb[1] * val;
      b += L.rgb[2] * val;
      total += val;
    }
    if (total < 0.04) return null;
    const inv = 1 / total;
    return {
      r: min(255, round(r * inv * 1.18)),
      g: min(255, round(g * inv * 1.18)),
      b: min(255, round(b * inv * 1.18)),
      intensity: sat(total * 1.45),
    };
  }

  function drawNebula(t) {
    const { w, h } = geom;
    for (let i = 0; i < nebulaState.layers.length; i++) {
      const L = nebulaState.layers[i];
      ctx.globalAlpha = 0.56 + 0.12 * sin(0.19 * t + 3 * L.k);
      ctx.drawImage(
        L.canvas,
        w * (-0.08 + 0.05 * sin(0.056 * t + 3 * L.k)),
        h * (-0.08 + 0.05 * cos(0.07 * t + 2 * L.k)),
        w * 1.16,
        h * 1.16
      );
    }
    ctx.globalAlpha = 1;

    // Depth stardust motes (near motes gently curve around upward rims for parallax)
    for (let i = 0; i < nebulaState.stardust.length; i++) {
      const m = nebulaState.stardust[i];
      let x = ((m.x + t * m.vx) % w + w) % w;
      let y = ((m.y + t * m.vy) % h + h) % h;
      if (m.isNear) {
        const sdf = landingSDF(x, y);
        if (sdf && sdf.dist < 14) {
          // Gentle aerodynamic streamline deflection around the solid contour
          const push = (14 - sdf.dist) * 0.85;
          x += sdf.nx * push;
          y += sdf.ny * push;
        }
      }
      const a = geom.clearAir(x, y) * m.a * (0.72 + 0.28 * sin(t * 1.1 + m.phase));
      if (a < 0.01) continue;
      point(x, y, m.d, m.c, a);
    }

    // Core Upgrade: Seamless Nebula Ridge Edge Backlight along upper 4 walls & lower r=68 arch
    for (let k = 0; k < geom.occluders.length; k++) {
      lastRimSamples += drawContinuousRim(ctx, geom.occluders[k].perimeter, pt => {
        const sample = sampleNebulaAt(pt.x, pt.y, t);
        if (!sample || sample.intensity < 0.14) return null;
        const crest = smooth((sample.intensity - 0.14) / 0.56);
        const a = geom.clearAir(pt.x, pt.y) * crest * 0.46;
        return a > 0.018 ? { rgb: `${sample.r},${sample.g},${sample.b}`, a } : null;
      }, 1.2, 7.2, 0.20);
    }
  }

  // -------------------------------------------------------------------------
  // Lifecycle & Rendering
  // -------------------------------------------------------------------------
  function ensureCaches(resetAll = false) {
    if (!geom) return;
    if (resetAll) {
      blueSpark = goldSpark = snowSpark = rainTails = null;
      snowState = rainState = fireflyState = petalState = auroraState = nebulaState = null;
    }
    if (mode === 'stars' || mode === 'aurora' || mode === 'nebula') {
      blueSpark ??= makeSpark(dpr, '139,191,255', 4.2);
      if (mode === 'aurora') auroraState ??= buildAurora();
      if (mode === 'nebula') nebulaState ??= buildNebula();
    } else if (mode === 'snow') {
      snowSpark ??= makeSpark(dpr, '220,242,255', 4.2);
      snowState = buildSnow();
    } else if (mode === 'rain') {
      rainTails ??= Array.from({ length: 32 }, (_, i) => makeRainTail(dpr, (i % 16) / 15, i < 16 ? -1 : 1));
      rainState = buildRain();
    } else if (mode === 'fireflies') {
      goldSpark ??= makeSpark(dpr, '255,179,74', 5.2);
      fireflyState = buildFireflies();
    } else if (mode === 'petals') {
      petalState = buildPetals();
    }
  }

  // Window geometry may change every frame during a split drag. Re-solve the
  // landing contacts for the new geometry, but rotate each particle to the
  // same point of its life cycle at the last rendered time.
  function carryWeatherPhase(previous, next, now) {
    if (!previous || !next || !previous.near || !next.near) return;
    const count = min(previous.near.length, next.near.length);
    for (let i = 0; i < count; i++) {
      const from = previous.near[i], to = next.near[i];
      if (!(from.period > 0) || !(to.period > 0)) continue;
      const phase = ((from.offset + now) / from.period) % 1;
      to.offset = (phase * to.period - now) % to.period;
      if (to.offset < 0) to.offset += to.period;
    }
  }

  function setWorld(world, nextMode = mode) {
    const previousMode = mode, changed = previousMode !== nextMode;
    const previousWeather = !changed && (previousMode === 'snow' ? snowState : previousMode === 'rain' ? rainState : null);
    mode = nextMode;
    if (changed) {
      frameTimes.length = 0;
      meteorIndex = -1;
      meteorPath = null;
    }
    const nextDpr = min(3, max(1, world.dpr || dpr));
    const gridChanged = !geom || geom.w !== world.width || nextDpr !== dpr;
    const sizeChanged = gridChanged || geom.h !== world.height;
    if (gridChanged) starStrips.length = 0;
    dpr = nextDpr;
    if (changed) night = null;
    if (nightModes.has(mode)) night ??= createNight(ctx, mode);
    geom = buildGeometry(world, night ? 1.85 / dpr : 0);
    night?.setWorld(geom);

    const pw = round(geom.w * dpr);
    const ph = round(geom.h * dpr);
    if (canvas.width !== pw || canvas.height !== ph) {
      canvas.width = pw;
      canvas.height = ph;
    }
    ctx.setTransform(pw / geom.w, 0, 0, ph / geom.h, 0, 0);

    if (sizeChanged || changed) {
      ensureCaches(sizeChanged);
    } else if (mode === 'rain' || mode === 'snow') {
      if (mode === 'snow') snowState = buildSnow();
      else rainState = buildRain();
    }
    if (previousWeather) carryWeatherPhase(previousWeather, mode === 'snow' ? snowState : rainState, lastTime);
  }

  function render(t, dt = 1 / 60) {
    if (!geom) return 0;
    lastTime = t;
    const t0 = performance.now();
    lastRimSamples = 0;

    const effDt = min(0.05, max(0, dt));

    if (effDt > 0) {
      if (mode === 'fireflies' && fireflyState) stepFireflies(t, effDt);
      else if (mode === 'petals' && petalState) stepPetals(t, effDt);
    }

    ctx.clearRect(0, 0, geom.w, geom.h);
    ctx.save();
    for (const path of geom.exteriors) ctx.clip(path, 'evenodd');
    ctx.globalCompositeOperation = 'lighter';

    if (night) {
      night.draw(t);
    } else if (mode === 'stars') {
      drawFirmament(t, 1);
      drawMeteors(t);
    } else if (mode === 'snow') {
      drawSnow(t);
    } else if (mode === 'rain') {
      drawRain(t);
    } else if (mode === 'fireflies') {
      drawFireflies(t);
    } else if (mode === 'petals') {
      drawPetals(t);
    } else if (mode === 'aurora') {
      drawAurora(t);
      drawFirmament(t, 0.72);
    } else if (mode === 'nebula') {
      drawNebula(t);
      drawFirmament(t, 0.88);
    }

    ctx.restore();

    const elapsed = performance.now() - t0;
    frameTimes.push(elapsed);
    if (frameTimes.length > 240) frameTimes.shift();
    return elapsed;
  }

  function getStats() {
    if (!frameTimes.length) return { p50: 0, p95: 0, max: 0, samples: 0, rimSamples: lastRimSamples };
    const sorted = [...frameTimes].sort((a, b) => a - b);
    const p50 = sorted[floor(sorted.length * 0.5)];
    const p95 = sorted[min(sorted.length - 1, floor(sorted.length * 0.95))];
    return {
      p50: Number(p50.toFixed(3)),
      p95: Number(p95.toFixed(3)),
      max: Number(sorted[sorted.length - 1].toFixed(3)),
      samples: sorted.length,
      rimSamples: lastRimSamples,
    };
  }

  function destroy() {
    starStrips.length = 0;
    blueSpark = goldSpark = snowSpark = rainTails = null;
    snowState = rainState = fireflyState = petalState = auroraState = nebulaState = null;
    night = null;
    geom = null;
    lastTime = 0;
    meteorIndex = -1;
    meteorPath = null;
  }

  if (opts.world) setWorld(opts.world);

  return {
    setWorld,
    render,
    getStats,
    destroy,
  };
}

function seamWorld(bar,measure,actor,previewPending,reboundState){
  const canvas=$('#seamScenery'),sky=createSkyEngine(canvas);
  const modes=$('#ambience'),key='nx-mobile-ambience';
  const stage=$('#stage');
  let mode='stars',layoutBox,box,frame,last=0,time=0,scale,fade,skyTimer;
  const choices=segmentedChoice(modes,value=>{
    mode=value;
    try{localStorage.setItem(key,value)}catch{}
    label();time=last=0;
    fade?.cancel();fade=null;
    layout(layoutBox,true);
    if(!canvas.hidden&&typeof canvas.animate==='function')
      fade=canvas.animate([{opacity:0},{opacity:1}],{duration:180,easing:'cubic-bezier(.22,.7,.18,1)'});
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

  function geometry(b){
    const {wide,viewportWidth:width,viewportHeight:height,centerX:x,centerY:y,radius:r}=b;
    const left=wide?b.top:0,top=wide?b.paperTop:b.top;
    if(!(width>0&&height>0&&b.videoRight>b.videoLeft&&b.videoBottom>b.videoTop))return null;
    if(b.full)return {width,height,dpr:1,
      upper:{active:true,x:b.videoLeft,y:b.videoTop,w:b.videoRight-b.videoLeft,
        h:b.videoBottom-b.videoTop,r:0}};
    return {width,height,wide,dpr:scale,
      upper:{active:!b.landing,x:b.videoLeft,y:b.videoTop,w:b.videoRight-b.videoLeft,
        h:b.videoBottom-b.videoTop,r:12},
      lower:{active:true,x:left,y:top,w:width-left,h:height-top,radii:wide?[r,0,0,r]:[r,r,0,0]},
      eyes:{active:true,x,y,rx:10,ry:3.5}};
  }
  function draw(){
    const now=performance.now(),dt=last?min(50,now-last)*.001:0;
    last=now;time+=dt;
    sky.render(time,dt);
    // No per-refresh island layout or high-DPR render loop over live video.
    if(layoutBox.full)skyTimer=setTimeout(()=>{
      skyTimer=0;
      paintSeam();
    },50);
    else if(!frame)frame=actor.queue(paintSeam,true);
  }
  function paintSeam(){
    frame=0;
    // A layout read may have promoted this frame to fullscreen after the
    // actor took its queue snapshot. Never start a second timer from it.
    if(!box||skyTimer)return;
    if(document.hidden)return layout(null);
    if(layoutBox.full||layoutBox.landing)return draw();
    // The queued preview projects this frame from the pointer-down bounds.
    // Avoid drawing the previous frame or reading animated styles first.
    if(previewPending())return;
    // While the entrance clip moves, measure its current edge before
    // painting. A changed aperture already renders inside layout().
    if(layoutBox.inset>0){
      measure();
      if(!box||frame)return;
    }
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
    draw();
  }
  function layout(next,reset=false,stop=false){
    const prev=layoutBox;
    layoutBox=next;
    const dpr=next?.full?1:min(3,max(1,devicePixelRatio||1));
    const active=next&&mode!=='clean'&&!document.hidden;
    if(active&&box&&!reset&&scale===dpr&&Object.keys(next).every(k=>next[k]===prev[k])){
      if(!frame&&!skyTimer)draw();
      return;
    }
    clearTimeout(skyTimer);skyTimer=0;
    if(next?.full){actor.drop(frame);frame=0}
    scale=dpr;
    box=active?geometry(next):null;
    stage.toggleAttribute('data-scenery',!!(box&&next.full));
    if(!box){
      actor.drop(frame);frame=last=0;
      fade?.cancel();fade=null;
      canvas.hidden=true;
      if(reset||stop||mode==='clean'){
        time=0;
        sky.destroy();
        if(canvas.width)canvas.width=0;
      }
      return;
    }
    sky.setWorld(box,mode);
    canvas.hidden=false;
    draw();
  }
  // Project from the stage origin (top center or left center) to keep the
  // clipped video and lip together without layout reads after CSS writes.
  function preview({origin,value,base,offset,pull}){
    if(!box||!origin)return;
    const {picture:p,video:v,top}=origin,k=value/base,cx=p.left+p.width/2;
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
  const mouth=$('#seamMouth path'),header=$('.c-top'),landingPanel=$('#windowHome');
  const landscape=matchMedia('(min-aspect-ratio: 23/20)');
  const sky=seamWorld(bar,measure,actor,previewPending,reboundState);
  let fullContact;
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
    if(mouth.parentNode.style.opacity!==mouthOpacity){
      mouth.parentNode.style.opacity=mouthOpacity;
      actor.positionIsland();
    }
    if(value!==curve){
      curve=value;
      mouth.setAttribute('d',mouthCurve(curve));
      mouth.parentNode.dataset.smile=curve;
      actor.positionIsland();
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
      const mid=bounds.top+bounds.height/2;
      header.style.setProperty('--grip-center',(mid-head.top)+'px');
      centerX=landscape.matches?(head.right+paper.left)/2:head.left+head.width/2;
      centerY=landscape.matches?mid-33:head.bottom-14;
      visible=!screen.hidden&&!document.hidden&&head.height>=60&&paper.width>0;
      eyes.classList.toggle('is-visible',visible);
      const radius=parseFloat(getComputedStyle(landingPanel).borderTopLeftRadius)||0;
      actor.patch({wide:false,invalid:!visible,width:bounds.width,height:bounds.height,
        radius,center:paper.left+paper.width/2-bounds.left,seam:paper.top-bounds.top});
      sky.layout(visible&&$('#appearanceSheet').classList.contains('is-shown')?{
        landing:true,wide:false,viewportWidth:innerWidth,viewportHeight:innerHeight,
        top:paper.top,radius,centerX,centerY,videoTop:0,videoBottom:1,videoLeft:0,videoRight:1
      }:null,false,true);
      reflectExpression();return;
    }
    if(screen.matches(':fullscreen,.immersive')){
      visible=false;
      eyes.classList.remove('is-visible');
      bar.toggleAttribute('data-seam-hidden',true);
      actor.patch({wide:false,invalid:true});
      if(screen.hidden||document.hidden||fullContact?.moving||work.inert||work.matches('.split-dragging,[data-flight]')||
          stage.matches('[data-magnified],[data-resizing]'))return sky.layout(null);
      const plane=$('#plane'),motion=plane.getAnimations().find(a=>a.playState==='running');
      if(motion){
        motion.finished.then(queueLayout,queueLayout);
        return sky.layout(null);
      }
      const p=stage.getBoundingClientRect(),v=plane.getBoundingClientRect();
      const videoTop=Math.max(p.top,v.top),videoBottom=Math.min(p.bottom,v.bottom);
      const videoLeft=Math.max(p.left,v.left),videoRight=Math.min(p.right,v.right);
      const margin=Math.max(videoTop-p.top,p.bottom-videoBottom,videoLeft-p.left,p.right-videoRight);
      return sky.layout(margin>=8?{full:true,viewportWidth:innerWidth,viewportHeight:innerHeight,
        videoTop,videoBottom,videoLeft,videoRight}:null);
    }
    const anchor=split;
    const paper=bar.getBoundingClientRect(),picture=stage.getBoundingClientRect(),grip=anchor.getBoundingClientRect();
    const bounds=screen.getBoundingClientRect();
    const viewportWidth=innerWidth,viewportHeight=innerHeight;
    wide=isHorizontalSplit(work);
    const availableGap=Math.max(0,wide?paper.left-picture.right:paper.top-picture.bottom);
    if(availableGap!==gap)current=null;
    gap=availableGap;
    centerX=wide?paper.left-gap/2:grip.left+grip.width/2;
    const mid=bounds.top+bounds.height/2;
    if(wide)bar.style.setProperty('--grip-center',(mid-paper.top)+'px');
    centerY=wide?mid-33:paper.top-gap/2;
    dragging=work.classList.contains('split-dragging');
    const edgeLength=wide?picture.height:paper.width;
    const paperStyle=getComputedStyle(wide?work:bar,'::before');
    const radius=Math.min(parseFloat(paperStyle.borderTopLeftRadius)||0,edgeLength/2);
    const aligned=wide?centerY>=picture.top&&centerY<=picture.bottom:centerX>=picture.left&&centerX<=picture.right;
    const available=grip.height>0&&aligned&&gap>=(wide?18:14)&&paperStyle.display!=='none'&&
      !document.hidden&&!screen.hidden;
    const inset=wide?0:archInset(paperStyle);
    actor.patch({wide,invalid:!available,width:bounds.width,height:bounds.height,
      radius,
      center:centerX-bounds.left,seam:paper.top+inset-bounds.top});
    const video=$('#plane').getBoundingClientRect();
    bar.toggleAttribute('data-seam-hidden',!available);
    bar.style.setProperty('--eyes-gap',gap+'px');
    bar.style.setProperty('--eyes-center',(centerX-paper.left)+'px');
    bar.style.setProperty('--eyes-top',(centerY-paper.top-11)+'px');
    sky.layout(!screen.hidden&&!document.hidden&&radius>0?{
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
  layout.observe(work,{attributeFilter:['class','inert','data-flight']});
  layout.observe(stage,{attributeFilter:['data-magnified','data-resizing']});
  layout.observe($('#plane'),{attributeFilter:['style']});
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
    const corner=stage.dataset.resizing;
    if(corner){actor.send({type:'gaze',value:corner==='left'?-1:1,vertical:-.75});return}
    actor.send({type:'gaze',value:(event.clientX-centerX)/Math.max(1,actor.context.width/2),
      vertical:(event.clientY-centerY)/100});
  }
  for(const node of [stage,trackpad])
    for(const event of ['pointerdown','pointermove'])node.addEventListener(event,look,passive);
  const inside=event=>Math.abs(event.clientX-centerX)<=(wide?gap/2:21)&&Math.abs(event.clientY-centerY)<=(wide?9:gap/2);
  screen.addEventListener('pointerdown',event=>{
    flash=tracking=null;activity();
    if(event.isPrimary&&stage.contains(event.target)&&screen.matches(':fullscreen,.immersive'))
      fullContact={id:event.pointerId};
    if(event.isPrimary&&event.button===0&&visible&&!reducedMotion.matches&&!dragging&&inside(event))
      tap={id:event.pointerId,x:event.clientX,y:event.clientY,t:event.timeStamp};
  },passive);
  screen.addEventListener('pointermove',event=>{
    if(fullContact?.id===event.pointerId&&!fullContact.moving){
      fullContact.moving=true;
      sky.layout(null);
    }
    if(tap?.id===event.pointerId&&Math.hypot(event.clientX-tap.x,event.clientY-tap.y)>4)tap=null;
  },passive);
  function releaseContact(event){
    if(fullContact&&(event.pointerId==null||event.pointerId===fullContact.id)){
      fullContact=null;queueLayout();
    }
  }
  for(const type of ['pointercancel','pointerup','blur'])addEventListener(type,releaseContact,passive);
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
  return {measure,preview:sky.preview};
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
    const full=screen.matches(':fullscreen,.immersive');
    const grip=$(full?'#dockGrip':home?'#homeGrip':'#split').getBoundingClientRect();
    const rim=home?$('#windowHome'):picker?tray:$('#seamEyes'),edge=rim.getBoundingClientRect();
    const radius=picker?parseFloat(getComputedStyle(tray).borderTopLeftRadius)||0:actor.context.radius;
    const center=grip.left+grip.width/2-box.left;
    const seam=(home&&app?Math.min(edge.top,app.top-20):picker?edge.top:edge.bottom)-box.top;
    const local=r=>({left:r.left-box.left,top:r.top-box.top,width:r.width,height:r.height});
    if(!home)freeze();
    const s=session={id,previous,released:false,ready:false,composing,home};
    if(full||!source||source.layoutKey!==actor.layoutKey||!app?.width||!grip.height||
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
  const events=new AbortController(),signal=events.signal;
  let count=slides.length,loop=count>=5;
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
    reset(next,at){
      slides=next;count=slides.length;loop=count>=5;
      x=target=at;visible.clear();
      slides.forEach(s=>s.style.visibility='hidden');draw();
    },
    selectedScrollSnap:()=>index(target),get busy(){return !!(drag||frame)},
    destroy(){events.abort();observer.disconnect();actor.drop(frame);release();track.style.transform=''}};
}

// Only PNGs and opaque source keys are persisted. A session preloads its
// own bounded set before the control handshake, never rendering from it until
// the authenticated catalogue confirms both source and content.
let artDatabase;
function artTransaction(run){
  return new Promise((resolve,reject)=>{
    artDatabase??=new Promise((ready,fail)=>{
      const req=indexedDB.open('nx-mobile-art',1);
      req.onupgradeneeded=()=>req.result.createObjectStore('png',{keyPath:['host','key']}).createIndex('used','used');
      req.onerror=req.onblocked=fail;
      req.onsuccess=()=>ready(req.result);
    });
    artDatabase.then(db=>{
      const tx=db.transaction('png','readwrite');
      const result=run(tx.objectStore('png'));
      tx.oncomplete=()=>resolve(result);
      tx.onabort=tx.onerror=reject;
    }).catch(reject);
  }).catch(()=>null); // Private browsing or quota denial: retain the live catalogue only.
}
function iconCache(){
  const limit=96;
  let host,loading;
  const entries=new Map();
  function forget(id=host){
    if(id===host){entries.clear();host=loading=null}
    return artTransaction(store=>id?store.delete(IDBKeyRange.bound([id],[id,[]])):store.clear());
  }
  function preload(session){
    const id=session.write&&(session.computerId||session.sourceRef);
    if(!id){if(host)forget();return}
    if(host===id)return;
    host=id;entries.clear();
    const task=loading=artTransaction(store=>{
      // The browser may also switch hosts via a bookmark or a fresh scan.
      const keys=store.getAllKeys();
      keys.onsuccess=()=>{
        for(const key of keys.result)if(key[0]!==id)store.delete(key);
      };
      const request=store.getAll(IDBKeyRange.bound([id],[id,[]]),limit);
      request.onsuccess=()=>{
        if(task!==loading)return;
        for(const row of request.result)if(!entries.has(row.key))entries.set(row.key,row.data);
      };
    });
  }
  function put(key,data){
    if(!host||!data)return;
    entries.delete(key);entries.set(key,data);
    if(entries.size>limit)entries.delete(entries.keys().next().value);
    const row={host,key,data,used:Date.now()};
    artTransaction(store=>{
      store.put(row);
      // Count and evict inside the writer transaction to bound concurrent tabs.
      const count=store.count();
      count.onsuccess=()=>{
        let extra=count.result-limit;
        if(extra<=0)return;
        const oldest=store.index('used').openCursor();
        oldest.onsuccess=()=>{
          const cursor=oldest.result;
          if(cursor&&extra-- > 0){cursor.delete();cursor.continue()}
        };
      };
    });
  }
  return {preload,forget,put,async get(key){
    await loading;
    const blob=entries.get(key);
    if(blob instanceof Blob)return decodeIcon(blob).catch(()=>null);
  }};
}

export function directory(select,command,actor,refreshCatalog=()=>{}){
  const list=$('#choices'),search=$('#windowSearch');
  let rows=[],current='',session,landing,carousel,focusedKey;
  const isScreen=w=>w.kind?w.kind==='display':/^(整个桌面|屏幕)/.test(w.label);
  // Artwork can arrive asynchronously. It is presentation data and must never change the identity of a metadata-less window group, otherwise a late icon replaces the carousel slide and resets the list scroll.
  const groupKey=w=>w.kind==='tray'?'tray':isScreen(w)?'display':w.appKey?'key:'+w.appKey:w.app?'app:'+w.app:'other';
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
    capsule.inert=!open;
    capsule.setAttribute('aria-hidden',String(!open));
    search.inert=!open;
    search.tabIndex=open?0:-1;
    island.dispatchEvent(new Event('searchchange'));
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
  // Tray pull handles rotate with the approved batch. Neither decoded pixels
  // nor the last good image for a source depend on that handle.
  const native=new Map(),lastGood=new Map(),failed=new Set();
  const cache=iconCache(),pulls=new Map(),checked=new Set(),checking=new Map();
  let scheduled,queued,versions;
  const sourceKey=w=>JSON.stringify([w.id,w.kind,w.artSource||w.appKey||w.app]);
  const tileSource=w=>w.appKey?groupKey(w):sourceKey(w);
  const artKey=w=>JSON.stringify([w.kind,w.artSource||w.appKey||w.id,w.artRevision]);
  const pending=w=>w.kind==='tray'&&/^p(?:[0-9a-f]{23}|missing)$/.test(w.artRevision);
  const persistent=revision=>/^[0-9a-f]{24}$/.test(revision);
  function cancel(job){
    clearTimeout(job.timer);pulls.delete(job.artId);
  }
  function cancelArt(){
    for(const job of pulls.values())cancel(job);
    clearTimeout(versions?.timer);versions=null;
  }
  function resolveVersions(){
    const tray=rows.find(w=>w.artId&&pending(w));
    if(!tray||versions||document.hidden)return;
    const task=versions={batch:tray.artId,tries:0};
    function request(){
      if(versions!==task)return;
      if(++task.tries>12||!command({type:'artVersions',batch:task.batch})){
        versions=null;
        for(const row of rows)if(pending(row))failed.add(artKey(row));
        return;
      }
      task.timer=setTimeout(request,Math.min(1000,75*2**task.tries));
    }
    request();
  }
  function scheduleArt(){
    if(scheduled||document.hidden||carousel?.busy||!command)return;
    scheduled=true;
    queueMicrotask(()=>{
      scheduled=false;
      if(carousel?.busy||document.hidden)return;
      const apps=[...new Set(rows.map(groupKey))],at=Math.max(0,apps.indexOf(focusedKey));
      const near=[0,-1,1,-2,2].map(n=>apps[(at+n+apps.length)%apps.length]);
      const order=[rows.find(w=>w.id===current),...near.map(k=>rows.find(w=>groupKey(w)===k)),...rows];
      const busy=new Set(Array.from(pulls.values(),j=>j.key));
      for(const row of order){
        if(!row?.artRevision)continue;
        const key=artKey(row);
        if(native.has(key)||failed.has(key)||busy.has(key)||checking.has(key))continue;
        if(pending(row)){resolveVersions();continue}
        if(persistent(row.artRevision)&&!checked.has(key)){
          const task=cache.get(key);
          checking.set(key,task);
          task.then(image=>{
            if(checking.get(key)!==task)return;
            checking.delete(key);checked.add(key);
            if(image){native.set(key,image);cache.put(key,image.data);publish()}
            scheduleArt();
          });
          continue;
        }
        if(!row.artId||pulls.size>=3||pulls.has(row.artId))continue;
        const job={artId:row.artId,revision:row.artRevision,key,tray:row.kind==='tray',offset:0,data:''};
        pulls.set(job.artId,job);busy.add(key);nextChunk(job);
      }
    });
  }
  function abandon(job){
    failed.add(job.key);cancel(job);publish();scheduleArt();
  }
  function nextChunk(job){
    const {artId,revision,offset}=job;
    job.timer=setTimeout(()=>abandon(job),4000);
    if(!command({type:'art',artId,revision,offset}))abandon(job);
  }
  async function receive(m){
    if(m.type==='artVersions'){
      if(!versions||m.batch!==versions.batch||m.pending)return;
      clearTimeout(versions.timer);versions=null;
      for(const row of rows)if(pending(row)){
        const revision=m.versions?.[row.artId];
        if(/^[0-9a-f]{24}$/.test(revision))row.artRevision=revision;
        else failed.add(artKey(row));
      }
      scheduleArt();return;
    }
    const job=pulls.get(m.artId);
    if(!job||m.revision!==job.revision||m.offset!==job.offset)return;
    clearTimeout(job.timer);
    if(m.pending&&((job.polls=(job.polls||0)+1)<=30)){job.timer=setTimeout(()=>nextChunk(job),160);return}
    const size=Math.min(12288,m.total-m.offset);
    if(!Number.isInteger(m.total)||m.total>320*1024||size<=0||job.total&&job.total!==m.total||
       typeof m.data!=='string'||m.data.length!==4*Math.ceil(size/3))return abandon(job);
    job.total=m.total;job.data+=m.data;job.offset+=size;
    if(job.offset<job.total)return nextChunk(job);
    if(![24,32,48,64,96,128,192,256].includes(iconEdge(job.data)))return abandon(job);
    const image=await artwork(job.data,437000);
    if(job!==pulls.get(job.artId))return;
    if(!image)return abandon(job);
    native.set(job.key,image);cancel(job);
    // Legacy tray revisions fingerprinted only the preview.
    if(persistent(job.revision)&&(!job.tray||m.contentRevision===job.revision))
      cache.put(job.key,image.data);
    publish();scheduleArt();
  }
  function paintBadge(badge,image){
    if(!image||badge.painted===image)return;
    const canvas=image.canvas.cloneNode();
    canvas.getContext('2d').drawImage(image.canvas,0,0);
    if(!badge.tile)canvas.style.maxWidth=canvas.style.maxHeight=canvas.width+'px';
    badge.classList.remove('fallback','pale','ink');
    badge.classList.add('has-artwork');
    if(image.contrast)badge.classList.add(image.contrast);
    badge.replaceChildren(canvas);
    badge.painted=image;
  }
  function publish(){
    if(carousel?.busy)return;
    for(const badge of page.querySelectorAll('.win-icon[data-source]')){
      const row=rows.find(w=>w.id===badge.dataset.source);
      if(row)refreshBadge(badge,row);
    }
  }
  document.addEventListener('visibilitychange',()=>document.hidden?cancelArt():scheduleArt());
  function artwork(data,limit,tray=false){
    if(typeof data!=='string'||data.length>limit||!data.startsWith('iVBORw0KGgo'))return;
    const key=tray?'tray:'+data:data;
    if(!symbols.has(key)){
      // Share in-flight decodes. Only live catalogue sources hold on to
      // their last good canvas independently of this bounded cache.
      if(symbols.size>=48)symbols.delete(symbols.keys().next().value);
      symbols.set(key,decodeIcon(data,tray).catch(()=>null));
    }
    return symbols.get(key);
  }
  function refreshBadge(badge,w){
    const source=badge.tile?tileSource(w):sourceKey(w),key=artKey(w);
    badge.dataset.source=w.id;
    if(badge.source!==source){
      badge.source=source;
      badge.className='win-icon '+(w.kind==='tray'?'tray-art ':'')+'fallback';
      badge.replaceChildren(icon('window'));
      badge.painted=null;
    }
    badge.row=w;
    const hd=native.get(key);
    if(hd)lastGood.set(source,hd);
    paintBadge(badge,lastGood.get(source));
    if(hd||lastGood.has(source)&&w.artId&&!failed.has(key))return;
    const tray=w.kind==='tray';
    const finalInline=!w.artId&&persistent(w.artRevision);
    const shared=!tray&&!finalInline&&!w.iconPngHd&&groupKey(w)!=='other'&&rows.find(r=>r.iconPngHd&&groupKey(r)===groupKey(w)&&
      (!r.iconPng||!w.iconPng||r.iconPng===w.iconPng));
    const large=tray?typeof w.iconDataUrl==='string'&&w.iconDataUrl.startsWith('data:image/png;base64,')&&
      w.iconDataUrl.slice(22):w.iconPngHd||shared?.iconPngHd;
    const small=tray?null:w.iconPng;
    async function decode(){
      const image=await artwork(large,tray?100000:16384,tray)||await artwork(small,3200);
      if(!image||badge.row!==w||!rows.includes(w)||carousel?.busy)return;
      // Every badge sharing this decode needs a paint, even if a sibling
      // already published its thumbnail or the final PNG won the race.
      const latest=native.get(key)||(w.artId&&!failed.has(key)&&lastGood.get(source));
      if(latest)return paintBadge(badge,latest);
      if(finalInline){
        native.set(key,image);cache.put(key,image.data);
      }
      lastGood.set(source,image);
      paintBadge(badge,image);
    }
    if(large||small)decode();
  }
  function identity(w,tile=false){
    const badge=el('win-icon');
    badge.tile=tile;
    badge.setAttribute('aria-hidden','true');
    if(isScreen(w)){
      badge.classList.add('windows');
      badge.append(icon('windows'));
    }else refreshBadge(badge,w);
    return badge;
  }
  // Preserve nodes, pointer targets and scroll anchors even across insertions.
  function reconcile(parent,items,key,create,patch){
    const old=new Map(Array.from(parent.children,node=>[node.itemKey,node]));
    const nodes=items.map((item,i)=>{
      const id=key(item),node=old.get(id)||create(item);
      old.delete(id);node.itemKey=id;
      patch(node,item,i);
      return node;
    });
    for(const node of old.values())node.remove();
    nodes.forEach((node,i)=>{
      if(parent.children[i]!==node)parent.insertBefore(node,parent.children[i]||null);
    });
    return nodes;
  }
  function microTray(box,items){
    box.dataset.cells=Math.min(items.length,4);
    reconcile(box,items.slice(0,4),w=>w.id,identity,refreshBadge);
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
  function updateTitle(b,w,withIcons){
    const name=b.querySelector('.target-name');
    name.textContent=title(w);
    if(withIcons&&w.app&&w.app!==title(w))name.append(el('window-title',w.app,'small'));
    if(isScreen(w)){
      const size=w.title?.match(/\d+ × \d+$/)?.[0];
      b.querySelector('.resolution')?.remove();
      if(size)name.after(el('resolution',size,'small'));
    }
  }
  function showRows(items,withIcons,animate=false,refresh=false){
    const top=results.scrollTop;
    const first=results.firstElementChild;
    const origin=first?.offsetTop||0;
    const anchor=refresh&&top&&Array.from(results.children).find(b=>
      b.offsetTop-origin+b.offsetHeight>top&&items.some(w=>w.id===b.dataset.target));
    const offset=anchor&&anchor.offsetTop-origin-top;
    reconcile(results,items,w=>w.id,w=>{
      const b=button('target-item fs-card win-row','',event=>enter(b.row,event.currentTarget));
      b.dataset.target=w.id;
      b.append(el('target-name','','span'),icon('launch'));
      return b;
    },(b,w)=>{
      const old=b.row,active=w.id===current;
      b.row=w;
      b.classList.toggle('tray-row',w.kind==='tray');
      b.disabled=w.control===false;
      if(active!==b.hasAttribute('aria-current')){
        if(active)b.setAttribute('aria-current','true');
        else b.removeAttribute('aria-current');
        b.lastElementChild.replaceWith(icon(active?'check':'launch'));
      }
      const badge=b.querySelector('.win-icon');
      if(withIcons){
        markArtwork(b,'window:'+w.id);
        if(!badge)b.prepend(identity(w));
        else if(!isScreen(w))refreshBadge(badge,w);
      }else badge?.remove();
      if(!old||title(old)!==title(w)||old.app!==w.app||!!badge!==withIcons)updateTitle(b,w,withIcons);
    });
    if(!items.length)results.append(el('empty-windows',search.value.trim()?'没有匹配的窗口':'暂无可选窗口'));
    if(animate&&!reducedMotion.matches){
      // Measure the new list only after the snap frame has committed.
      caption.style.opacity=results.style.opacity='0';
      actor.queue(revealRows,true);
    }else{
      actor.drop(revealRows);
      caption.style.opacity=results.style.opacity='';
      results.scrollTop=anchor?anchor.offsetTop-results.firstElementChild.offsetTop-offset:refresh?top:0;
    }
  }
  function matches(refresh=false){
    const query=search.value.trim().toLocaleLowerCase();
    const found=rows.filter(w=>[title(w),w.label,w.app,w.kind==='tray'?'托盘':'']
      .join(' ').toLocaleLowerCase().includes(query));
    showRows(found,true,false,refresh);
  }
  let groupsInWheel=[],slides=[],focused;
  function tabStops(){
    if(!track.contains(slides[focused]))return;
    for(const [i,item] of slides.entries())if(item.tabIndex!==(i===focused?0:-1))item.tabIndex=i===focused?0:-1;
  }
  function focusGroup(index,animate,refresh=false){
    const app=groupsInWheel[index];
    focusedKey=app.key;focused=index;
    if(animate)actor.queue(tabStops,true);
    else tabStops();
    slides.forEach((item,i)=>item.setAttribute('aria-pressed',String(i===index)));
    caption.textContent=app.name;
    showRows(app.items,app.key==='other'||app.key==='tray',animate,refresh);
  }
  function film(refresh=false){
    if(carousel?.busy)return;
    const searching=(landing?home:tray).classList.contains('searching');
    controls.hidden=!!rows.length;
    find.disabled=!rows.length;
    const windowRows=rows.filter(w=>w.kind!=='tray'),trayRows=rows.filter(w=>w.kind==='tray');
    wheel.hidden=caption.hidden=searching||!rows.length||!window.ResizeObserver||!window.IntersectionObserver;
    $('#appCount').textContent=String(windowRows.length);
    if(wheel.hidden){
      carousel?.destroy();carousel=null;
      track.replaceChildren();slides=groupsInWheel=[];
      matches(refresh);return;
    }

    // A desktop lacking app metadata still exposes every window in one group.
    const groups=new Map();
    for(const w of windowRows){
      const key=groupKey(w);
      if(!groups.has(key))groups.set(key,{key,items:[],name:isScreen(w)?'整个桌面':w.app||'应用窗口'});
      groups.get(key).items.push(w);
    }
    if(trayRows.length)groups.set('tray',{key:'tray',name:'托盘应用',items:trayRows});
    const ordered=[...groups.values()].sort((a,b)=>Number(a.key==='display')-Number(b.key==='display'));
    const count=ordered.length;
    const activeKey=groups.has(focusedKey)?focusedKey:ordered[0].key;
    // With too few applications for continuous looping, give the first
    // application a visible neighbour on each side wherever possible.
    const apps=count===3||count===4?[ordered.at(-1),...ordered.slice(0,-1)]:ordered;
    const initial=apps.findIndex(app=>app.key===activeKey);
    const sameGroup=groupsInWheel[focused]?.key===activeKey;
    const reposition=!sameGroup||focused!==initial||apps.length!==slides.length||
      apps.some((app,i)=>app.key!==slides[i].itemKey);
    groupsInWheel=apps;
    slides=reconcile(track,apps,app=>app.key,app=>{
      const slide=button('app-slide','',()=>{
        const group=groupsInWheel[slide.index];
        if(slide.getAttribute('aria-pressed')==='true'&&group.key!=='tray'&&group.items.length===1)enter(group.items[0],slide);
        else carousel?.scrollTo(slide.index);
      });
      slide.append(app.key==='tray'?el('win-icon micro-tray'):identity(app.items[0],true));
      return slide;
    },(slide,app,i)=>{
      slide.index=i;
      markArtwork(slide,app.key);
      slide.setAttribute('aria-label',app.name+'，'+app.items.length+(app.key==='display'?' 个屏幕':' 个窗口'));
      const badge=slide.firstElementChild;
      if(app.key==='tray')microTray(badge,app.items);
      else if(app.key!=='display')refreshBadge(badge,app.items[0]);
    });
    focusGroup(initial,false,refresh&&sameGroup);
    if(count<2||(!landing&&tray.hidden)||!wheel.clientWidth){
      carousel?.destroy();carousel=null;
      for(const slide of slides){
        slide.style.visibility=slide.style.transform=slide.firstElementChild.style.transform='';
      }
      return;
    }
    if(carousel){if(reposition)carousel.reset(slides,initial);return}
    const tokens=getComputedStyle(document.documentElement);
    const timing=ease=>({duration:parseFloat(tokens.getPropertyValue('--dur-ui')),
      easing:tokens.getPropertyValue(ease).trim()});
    rowTiming={caption:timing('--ease-standard'),results:timing('--ease-spring')};
    carousel=createWheel(wheel,track,slides,initial,index=>{
      if(queued){
        const fresh=queued;queued=null;focusedKey=groupsInWheel[index].key;
        update(...fresh);return;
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
      const image=native.get(artKey(row))||lastGood.get(sourceKey(row))||await artwork(row.iconPngHd,16384);
      if(image)return image;
    }
    for(const row of sources){
      const png=row.iconDataUrl?.startsWith('data:image/png;base64,')?row.iconDataUrl.slice(22):row.iconPng;
      const image=await artwork(png,100000,row.kind==='tray');
      if(image)return image;
    }
  }
  function jumpBack(source){
    const back=$('#jumpBack'),mark=$('#jumpIcon');
    back.hidden=!source;
    if(!source){mark.replaceChildren();return}
    back.setAttribute('aria-label','返回 '+source.title);
    if(mark.firstElementChild!==source.icon)mark.replaceChildren(source.icon);
  }
  return {notificationArt,clear,film,showSearch,identity,jumpBack,receive,update,forgetArt:cache.forget,bind(next){
    cache.preload(next);
    if(session?.csrf!==next.csrf||session?.computerId!==next.computerId||session?.sourceRef!==next.sourceRef||session?.write!==next.write){
      clear();checked.clear();checking.clear();symbols.clear();native.clear();lastGood.clear();failed.clear();cancelArt();queued=null;rows=[];
      carousel?.destroy();carousel=null;track.replaceChildren();results.replaceChildren();
      $('#fullApps').replaceChildren();$('#activeIcon').replaceChildren();groupsInWheel=slides=[];
    }
    session={computerId:next.computerId,csrf:next.csrf,sourceRef:next.sourceRef,write:next.write};
  }};
  function update(items,selected,fallbackTitle=''){
    if(carousel?.busy){
      if(selected===current&&items.length&&(!current||items.some(w=>w.id===current&&w.control!==false))){
        queued=[items,selected,fallbackTitle];return;
      }
      queued=null;carousel.destroy();carousel=null;
    }
    const changed=selected&&selected!==current;
    const previous=new Map(rows.map((w,i)=>[w.id,i]));
    const priority=w=>previous.get(w.id)??rows.length;
    items=items.map(w=>{
      const old=rows[previous.get(w.id)];
      if(!old||old.kind!==w.kind||old.app!==w.app)return w;
      if(w.kind==='tray'&&!w.artSource&&old.artSource)return {...w,artSource:old.artSource};
      if(w.kind==='window'&&!w.appKey&&old.appKey)return {...w,appKey:old.appKey};
      return w;
    });
    for(const job of pulls.values())if(!items.some(w=>w.artId===job.artId&&artKey(w)===job.key))cancel(job);
    if(versions&&!items.some(w=>w.artId===versions.batch)){clearTimeout(versions.timer);versions=null}
    // Enumeration order may follow Windows z-order or UIA timing.
    rows=items.sort((a,b)=>Number(a.kind==='tray')-Number(b.kind==='tray')||priority(a)-priority(b));
    current=selected;
    const keys=new Set(rows.map(artKey)),sources=new Set(rows.map(sourceKey));
    for(const w of rows)if(w.appKey)sources.add(tileSource(w));
    for(const map of [native,checked,checking])for(const key of map.keys())if(!keys.has(key))map.delete(key);
    for(const source of lastGood.keys())if(!sources.has(source))lastGood.delete(source);
    failed.clear();scheduleArt();
    mount(!current);
    const target=rows.find(w=>w.id===selected);
    if(target&&(changed||!focusedKey))focusedKey=groupKey(target);
    reconcile($('#fullApps'),rows.filter(w=>w.control!==false),w=>w.id,w=>{
      const item=button('full-app','',()=>select(w.id,item.firstElementChild,'fullscreen'));
      item.dataset.target=w.id;
      item.append(identity(w));
      return item;
    },(item,w)=>{
      item.setAttribute('aria-label',title(w));
      item.setAttribute('aria-pressed',String(w.id===current));
      if(!isScreen(w))refreshBadge(item.firstElementChild,w);
    });
    const mark=$('#activeIcon');
    if(!target)mark.replaceChildren();
    else if(!mark.firstElementChild||changed)mark.replaceChildren(identity(target));
    else if(!isScreen(target))refreshBadge(mark.firstElementChild,target);
    $('#cTargetName').textContent=target?title(target):fallbackTitle||'选择窗口';
    if(changed)motion($('#pick .target-face'),[
      {opacity:.55,transform:'translateY(3px) scale(.96)'},{opacity:1,transform:'none'}
    ],'--dur-ui','--ease-spring');
    film(true);
  }
}

export function scanPairing(){
  const sheet=$('#pairSheet'),start=$('#startScan'),video=$('#scanPreview'),input=$('#pairLink'),
    message=$('#scanMessage'),camera=$('#pairCamera');
  let stream,sequence=0,timer;
  function state(value){camera.dataset.state=value}
  function stop(leaving=false){
    ++sequence;
    clearTimeout(timer);
    stream?.getTracks().forEach(track=>track.stop());
    stream=null;
    video.pause();
    if(leaving)return;
    video.srcObject=null;
    start.disabled=false;
    state('idle');
  }
  function report(text){
    message.textContent=text;message.hidden=false;
  }
  function failed(error){
    stop();state('fallback');
    const reason={
      NotAllowedError:'请在浏览器设置中允许相机权限',
      SecurityError:'浏览器禁止此页面使用相机',
      NotFoundError:'未找到相机，请粘贴配对链接',
      NotReadableError:'相机可能被占用，请关闭其他相机应用后重试',
      OverconstrainedError:'未找到可用相机',
      AbortError:'相机已中断，请重试'
    };
    report(reason[error?.name]||'相机打开失败，请重试或粘贴配对链接');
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
    if(!open(input.value)){stop();state('fallback');report('请使用电脑端生成的配对链接。')}
  };
  async function begin(){
    stop();
    const attempt=sequence;
    message.hidden=true;
    if(!window.isSecureContext||!navigator.mediaDevices?.getUserMedia){
      state('fallback');
      report(!window.isSecureContext?'请通过 HTTPS 打开页面，或粘贴配对链接':'浏览器不支持相机，请粘贴配对链接');
      return;
    }
    start.disabled=true;state('starting');
    try{
      const media=await navigator.mediaDevices.getUserMedia({video:{facingMode:{ideal:'environment'}},audio:false});
      if(attempt!==sequence){media.getTracks().forEach(track=>track.stop());return}
      stream=media;video.srcObject=media;
      media.getVideoTracks()[0]?.addEventListener('ended',()=>{
        if(attempt===sequence)failed({name:'AbortError'});
      },{once:true});
      await video.play();
      if(attempt!==sequence)return;
      state('scanning');
      let detector,canvas,ctx;
      const Native=window.BarcodeDetector;
      try{
        if(Native&&(!Native.getSupportedFormats||(await Native.getSupportedFormats()).includes('qr_code')))
          detector=new Native({formats:['qr_code']});
      }catch{} // Unsupported formats and partial implementations use the local decoder.
      function decodeFrame(){
        const w=video.videoWidth,h=video.videoHeight;
        if(!w||!h||video.readyState<2)return;
        const scale=Math.min(1,720/Math.max(w,h));
        canvas??=document.createElement('canvas');
        if(canvas.width!==Math.round(w*scale))canvas.width=Math.round(w*scale);
        if(canvas.height!==Math.round(h*scale))canvas.height=Math.round(h*scale);
        ctx??=canvas.getContext('2d',{willReadFrequently:true});
        ctx.drawImage(video,0,0,canvas.width,canvas.height);
        const frame=ctx.getImageData(0,0,canvas.width,canvas.height);
        return jsQR(frame.data,frame.width,frame.height)?.data;
      }
      const scan=async()=>{
        if(attempt!==sequence)return;
        if(detector){
          try{
            const result=await detector.detect(video);
            if(attempt!==sequence||result.some(code=>open(code.rawValue)))return;
          }catch{
            if(attempt!==sequence)return;
            detector=null;
          }
        }
        if(!detector){
          try{
            const value=decodeFrame();
            if(value&&open(value))return;
          }catch{
            stop();state('fallback');report('无法识别二维码，请粘贴配对链接');return;
          }
        }
        timer=setTimeout(scan,detector?180:250);
      };
      scan();
    }catch(error){
      if(attempt===sequence)failed(error);
    }
  }
  start.onclick=begin;
  sheet.addEventListener('sheetopen',()=>{
    camera.inert=false;
    if(!document.hidden)begin();
  });
  sheet.addEventListener('sheetclose',()=>{
    camera.inert=true;
    stop(true);
  });
  sheet.addEventListener('pairhidden',()=>{
    stop();message.hidden=true;input.value='';
  });
  addEventListener('pagehide',()=>stop());
  document.addEventListener('visibilitychange',()=>{if(document.hidden)stop()});
}
