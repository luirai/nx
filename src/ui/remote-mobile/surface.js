import {icon} from './icons.js?v=__NXV__';
import {el,button} from './control.js?v=__NXV__';
import {EmblaCarousel} from './vendor.js?v=__NXV__';

const visibility=new WeakMap(),feedback=new Map();
const reducedMotion=globalThis.matchMedia?.('(prefers-reduced-motion: reduce)');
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

export function motion(node,frames,duration,ease='--ease-standard'){
  feedback.get(node)?.cancel();
  if(reducedMotion?.matches)return;
  const tokens=getComputedStyle(document.documentElement);
  const animation=node.animate(frames,{
    duration:parseFloat(getComputedStyle(node).getPropertyValue(duration)||tokens.getPropertyValue(duration)),
    easing:tokens.getPropertyValue(ease).trim(),
  });
  feedback.set(node,animation);
  const clear=()=>{if(feedback.get(node)===animation)feedback.delete(node)};
  animation.finished.then(clear,clear);
}

const islandPriorities={status:0,host:1,connection:2};
const mouthRest='M2 7 Q14 7 26 7';
const mouthOpen='M12 7 Q14 8 16 7';
const mouthPath=(d,offset)=>({d:`path("${d}")`,offset});

export function announcePill(entry){
  if(!entry.text?.trim()||document.hidden||$('#screen').hidden)return false;
  $('#island').dispatchEvent(new CustomEvent('pillannounce',{detail:entry}));
  return true;
}

export function clearPill(key,text){
  $('#island').dispatchEvent(new CustomEvent('pillclear',{detail:{key,text}}));
}

async function decodeIcon(encoded,small=false){
  const bytes=Uint8Array.from(atob(encoded),c=>c.charCodeAt(0));
  const header=new DataView(bytes.buffer);
  if(bytes.length<33||header.getUint32(8)!==13||header.getUint32(12)!==0x49484452)return;
  const edge=header.getUint32(16);
  if(edge!==header.getUint32(20)||edge>(small?512:128)||edge<(small?1:24)||
      (!small&&edge!==24&&edge<32))return;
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

function appArtwork(name,url,className){
  const badge=el(className,Array.from(name.trim())[0]?.toUpperCase()||'·','span');
  badge.setAttribute('aria-hidden','true');
  const prefix='data:image/png;base64,';
  if(typeof url==='string'&&url.length<=100000&&url.startsWith(prefix+'iVBORw0KGgo'))
    decodeIcon(url.slice(prefix.length),true).then(image=>{
      if(image){badge.classList.add('has-artwork');badge.replaceChildren(image.canvas)}
    }).catch(()=>{});
  return badge;
}

function dynamicPill(){
  const island=$('#island'),pill=$('#dynamicPill'),shape=$('#islandShape'),status=$('#pillStatus');
  const bar=$('#bar'),split=$('#split'),mouth=$('#seamMouth path'),screen=$('#screen');
  const tray=$('#filmstripTray'),home=$('#windowHome'),pad=$('#trackpad');
  const entries=new Map();
  let current,timer,press,morph,expression,contentMotion,mouthVisibility;

  function position(){
    const page=screen.getBoundingClientRect(),grip=split.getBoundingClientRect();
    const landing=screen.classList.contains('landing');
    const surface=landing?home:tray.classList.contains('is-shown')?tray:
      isHorizontalSplit($('#work'))?pad:bar;
    const bounds=screen.matches(':fullscreen,.immersive')?page:surface.getBoundingClientRect();
    const width=bounds.width||page.width;
    const center=bounds.width?bounds.left+width/2:page.left+width/2;
    const safeTop=parseFloat(getComputedStyle(screen).getPropertyValue('--safe-top'))||0;
    const y=landing?bounds.top-82:grip.height&&surface!==pad?grip.top+grip.height/2+4:bounds.top+12;
    island.style.setProperty('--island-x',center-page.left+'px');
    island.style.setProperty('--island-y',Math.max(safeTop+8,Math.min(y-page.top,page.height-84))+'px');
    island.style.setProperty('--island-max',Math.max(0,Math.min(292,width-56))+'px');
  }
  function animateMouth(feel){
    expression?.cancel();
    if(reducedMotion.matches||!feel)return;
    const frames=[mouthPath(mouthRest,0)],end=mouthPath(mouthRest,1);
    const peak={smile:'M2 6 Q14 13 26 6',lock:'M2 8 Q14 3 26 8',search:mouthOpen,open:mouthOpen}[feel];
    frames.push(mouthPath(peak,feel==='smile'?.35:.22),end);
    expression=mouth.animate(frames,{
      duration:feel==='smile'?380:feel==='search'?1500:360,
      iterations:feel==='search'?Infinity:1,easing:'cubic-bezier(.2,.65,.3,1)'
    });
  }
  function present(){
    const next=[...entries.values()].reduce((top,entry)=>
      !top||islandPriorities[entry.kind]>=islandPriorities[top.kind]?entry:top,null);
    if(next===current)return;
    const oldRect=shape.getBoundingClientRect(),oldRadius=getComputedStyle(shape).borderRadius;
    const previous=current;
    current=next;press=null;
    clearTimeout(timer);
    morph?.cancel();contentMotion?.cancel();mouthVisibility?.cancel();
    if(!next){
      if(document.activeElement===pill&&split.getBoundingClientRect().height)split.focus({preventScroll:true});
      status.textContent='';
      pill.hidden=true;
      delete island.dataset.kind;delete bar.dataset.pillMood;delete bar.dataset.pillOpen;
      if(previous&&!reducedMotion.matches)
        morph=shape.animate([{width:oldRect.width+'px',height:oldRect.height+'px',borderRadius:oldRadius,opacity:1},
          {width:'28px',height:'4px',borderRadius:'999px',opacity:0}],
          {duration:260,easing:'cubic-bezier(.25,.7,.35,1)' });
      animateMouth(null);
      return;
    }
    island.dataset.kind=next.kind;
    position();
    const copy=next.kind==='host'?el('pill-copy'):el('pill-label',next.text,'span');
    if(next.kind==='host')copy.append(el('pill-app',next.app,'strong'),el('pill-summary',next.text,'span'));
    pill.replaceChildren(next.kind==='host'?appArtwork(next.app,next.iconDataUrl,'pill-icon win-icon'):icon(next.icon||'info'),copy);
    pill.setAttribute('aria-label',next.kind==='host'?`${next.app}，${next.text}`:next.text);
    status.textContent=pill.getAttribute('aria-label');
    pill.hidden=false;
    updateHitArea(next);
    const box=pill.getBoundingClientRect(),radius=getComputedStyle(pill).borderRadius;
    const mood=next.feel||(previous?'':'open');
    bar.toggleAttribute('data-pill-open',true);
    if(mood==='search'||mood==='lock')bar.dataset.pillMood=mood;
    else delete bar.dataset.pillMood;
    animateMouth(mood);
    bar.dispatchEvent(new CustomEvent('seamreact',{detail:{mood}}));
    if(!reducedMotion.matches){
      if(previous&&(mood==='smile'||mood==='lock'))mouthVisibility=mouth.parentElement.animate([
        {opacity:0},{opacity:1,offset:.2},{opacity:1,offset:.55},{opacity:0}
      ],{duration:mood==='smile'?380:360,easing:'ease-out'});
      const initial=previous?{width:oldRect.width+'px',height:oldRect.height+'px',borderRadius:oldRadius,opacity:1}:
        {width:'8px',height:'8px',borderRadius:'999px',opacity:0};
      const delay=previous?0:mood==='smile'?150:80;
      morph=shape.animate([initial,{width:box.width+'px',height:box.height+'px',borderRadius:radius,opacity:1}],
        {duration:280,delay,fill:'backwards',easing:'cubic-bezier(.19,.8,.3,1)'});
      contentMotion=pill.animate([{opacity:0},{opacity:1}],{duration:155,delay:delay+48,fill:'backwards',easing:'ease-out'});
    }
    if(!next.persistent)timer=setTimeout(dismiss,next.kind==='host'?5200:2750);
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
  function accept(){
    const entry=current;
    entry?.onActivate?.(pill.querySelector('.pill-icon'));
    if(current===entry&&!entry?.persistent)dismiss();
  }
  pill.onclick=e=>{if(e.detail===0)accept()};
  pill.onpointerdown=e=>{
    if(e.isPrimary&&e.button===0){
      for(const animation of [morph,contentMotion]){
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
    if(!current?.persistent&&(press.y-e.clientY>=24||Math.abs(press.x-e.clientX)>=24))dismiss();
  };
  pill.onpointerup=e=>{
    if(press?.id===e.pointerId&&Math.hypot(e.clientX-press.x,e.clientY-press.y)<10)accept();
    press=null;
  };
  pill.onpointercancel=pill.onlostpointercapture=()=>{press=null};
  pill.onkeydown=e=>{
    if(e.key==='Escape'&&current&&!current.persistent){
      e.preventDefault();e.stopPropagation();dismiss();
    }
  };
  screen.addEventListener('pointerdown',()=>{
    if(expression?.playState!=='running')return;
    const pose=getComputedStyle(mouth).d;
    expression.cancel();
    expression=mouth.animate([{d:pose},mouthPath(mouthRest,1)],{duration:95,easing:'ease-out'});
  },{capture:true,passive:true});
  reducedMotion.addEventListener('change',()=>{
    if(reducedMotion.matches)for(const animation of [morph,expression,contentMotion,mouthVisibility])animation?.cancel();
  });
  const resize=window.ResizeObserver&&new ResizeObserver(position);
  for(const node of [screen,bar,split,home,pad,tray])resize?.observe(node);
  addEventListener('resize',position);
  new MutationObserver(position).observe(screen,{attributeFilter:['class','hidden']});
  new MutationObserver(position).observe(tray,{attributeFilter:['class']});
  document.addEventListener('fullscreenchange',position);
  document.addEventListener('visibilitychange',()=>{
    if(document.hidden){entries.clear();present()}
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

export function surface(){
  const $=id=>document.getElementById(id);
  const page=$('screen');
  const settings=$('overlaySheet'),full=$('full'),slot=$('fullSlot'),bar=$('bar');
  const fullscreen=()=>document.fullscreenElement===page||page.classList.contains('immersive');
  let fullMode;
  function syncFullscreen(){
    const next=fullscreen();
    // In fullscreen the same button is available on the floating bar and in settings.
    if(next&&!settings.classList.contains('is-shown')){
      if(full.parentNode!==bar)bar.append(full);
    }else if(full.parentNode!==slot)slot.prepend(full);
    if(fullMode===next)return;
    if(fullMode!==undefined)
      motion(next?$('bar'):document.querySelector('.c-top'),[{opacity:.65},{opacity:1}],'--dur-ui','--ease-spring');
    fullMode=next;
    full.title=next?'退出全屏':'全屏';
    full.setAttribute('aria-label',full.title);
    full.setAttribute('aria-pressed',String(next));
    full.replaceChildren(icon(next?'shrink':'full'));
  }
  document.addEventListener('fullscreenchange',syncFullscreen);
  new MutationObserver(syncFullscreen).observe(page,{attributeFilter:['class']});
  new MutationObserver(syncFullscreen).observe(settings,{attributeFilter:['class']});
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
  syncFullscreen();

  const split=$('split'),work=$('work'),picture=$('stage'),editor=$('kbdSheet');
  dynamicPill();
  if(window.ResizeObserver)new ResizeObserver(([entry])=>{
    const height=entry.target.offsetHeight;
    if(height)work.style.setProperty('--editor-height',height+'px');
  }).observe(editor,{box:'border-box'});
  const balancedScale=.84;
  let drag,lastTap,scale=balancedScale;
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
    for(const grip of [split,$('seamMouth')])motion(grip,[{'--bar-pulse':1},{'--bar-pulse':.8,offset:.22},
      {'--bar-pulse':1.37,offset:.57},{'--bar-pulse':.94,offset:.82},{'--bar-pulse':1}],'--dur-sheet');
    bar.dispatchEvent(new Event('seamreact'));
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
    split.setPointerCapture(event.pointerId);
    const wide=horizontal();
    drag={id:event.pointerId,wide,x:event.clientX,y:event.clientY,at:event.timeStamp};
    work.classList.add('split-dragging');
  };
  split.onpointermove=event=>{
    if(drag?.id!==event.pointerId)return;
    const dx=event.clientX-drag.x,dy=event.clientY-drag.y;
    if(!drag.moved){
      if(Math.hypot(dx,dy)<=4)return;
      const rect=picture.getBoundingClientRect();
      if(work.classList.contains('split-toggling'))
        setScale(Number(getComputedStyle(work).getPropertyValue('--frame-scale'))||scale);
      drag.length=drag.wide?rect.width:rect.height;
      drag.moved=true;
      lastTap=null;
    }
    drag.value=clampScale(scale*(1+(drag.wide?dx:dy)/Math.max(1,drag.length)));
    work.style.setProperty('--bar-stretch',Math.min(1,Math.abs(drag.wide?dx:dy)/72));
    const preview=drag.value/scale;
    const offset=drag.length*(preview-1);
    // Keep video geometry and relay viewport stable until pointer release.
    work.style.setProperty('--split-preview-scale',preview);
    work.style.setProperty('--split-preview-offset',offset+'px');
  };
  split.onpointerup=split.onpointercancel=split.onlostpointercapture=event=>{
    if(drag?.id!==event.pointerId)return;
    if(event.type==='pointerup'&&drag.wide===horizontal()){
      split.onpointermove(event);
      if(drag.moved)setScale(drag.value);
      else if(event.timeStamp-drag.at<=280){
        const {clientX:x,clientY:y,timeStamp:at,pointerType:type}=event;
        if(lastTap&&type===lastTap.type&&at-lastTap.at<=320&&Math.hypot(x-lastTap.x,y-lastTap.y)<=16){
          lastTap=null;toggleScale();
        }else lastTap={x,y,at,type};
      }else lastTap=null;
    }else lastTap=null;
    drag=null;
    work.classList.remove('split-dragging');
    work.style.removeProperty('--bar-stretch');
    work.style.removeProperty('--split-preview-scale');
    work.style.removeProperty('--split-preview-offset');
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
}


const $=s=>document.querySelector(s);
const isHorizontalSplit=work=>getComputedStyle(work).getPropertyValue('--split-horizontal').trim()==='1';

function seamEyes(){
  const screen=$('#screen'),work=$('#work'),stage=$('#stage'),bar=$('#bar'),split=$('#split');
  const eyes=$('#seamEyes'),gaze=eyes.querySelector('.seam-eyes-gaze'),lids=eyes.querySelector('.seam-eyes-lids');
  const scene=$('#seamScenery'),paperEdge=$('#seamPaperEdge'),darkSpace=scene.querySelector('clipPath path');
  const stars=[...scene.querySelectorAll('circle')];
  const constellation=[[.11,.64],[.34,.38],[.65,.52],[.61,.56],[.30,.36],[.13,.72]];
  const card=$('#stateCard'),home=$('#home'),trackpad=$('#trackpad'),focus=$('#focusZoom'),hint=$('#secondaryHint');
  const clamp=(value,limit)=>Math.min(limit,Math.max(-limit,value));
  const searching=value=>value==='waiting'||value==='reconnecting';
  let available=false,visible=false,watching=false,dragging,wide,gap,centerX,centerY,halfWidth;
  let expression,tap,pointerX,pointerY,lastActivity=performance.now(),asleep=false;
  let blinkTimer,blink,gazeTimer,gazeFrame,sleepTimer,layoutFrame,shyTimer;

  function resetGaze(){
    clearTimeout(gazeTimer);cancelAnimationFrame(gazeFrame);gazeFrame=0;
    gaze.style.removeProperty('--eyes-x');gaze.style.removeProperty('--eyes-y');
  }
  function stopBlink(){
    clearTimeout(blinkTimer);blinkTimer=0;blink?.cancel();blink=null;
  }
  function blinkNow(twice=false){
    if(!visible||reducedMotion.matches)return;
    blink?.cancel();
    const frames=twice?[[0,1],[.18,.1],[.43,1],[.62,.1],[1,1]]:[[0,1],[.45,.1],[.55,.1],[1,1]];
    blink=lids.animate(frames.map(([offset,y])=>({offset,transform:`scaleY(${y})`})),{
      duration:twice?336:160,easing:'ease-in-out'
    });
  }
  function blinkLater(delay=4500+Math.random()*2000,twice=false){
    clearTimeout(blinkTimer);blinkTimer=0;
    if(!visible||reducedMotion.matches||searching(expression)||expression==='sleep')return;
    blinkTimer=setTimeout(()=>{blinkNow(twice);blinkLater()},delay);
  }
  function reflectExpression(){
    const prior=expression;
    const waiting=!card.hidden||!home.classList.contains('live');
    const squint=hint.classList.contains('show')||trackpad.classList.contains('drag-on');
    if(!visible||reducedMotion.matches)expression='rest';
    else if(bar.dataset.pillMood==='lock')expression='locked';
    else if(bar.dataset.pillMood==='search'||screen.classList.contains('media-reconnecting'))expression='reconnecting';
    else if(waiting)expression='waiting';
    else if(dragging)expression='squeeze';
    else if(squint)expression='squint';
    else if(!focus.hidden)expression='focus';
    else expression=asleep?'sleep':'rest';
    if(prior===expression)return;
    eyes.dataset.expression=expression;
    if(searching(expression)||expression==='sleep'){
      if(searching(expression))asleep=false;
      stopBlink();resetGaze();
    }else if(searching(prior)&&visible){
      lastActivity=performance.now();asleep=false;blinkLater(50,true);
    }else if(prior==='sleep'&&visible)blinkLater();
  }
  function scheduleSleep(){
    clearTimeout(sleepTimer);sleepTimer=0;
    if(!visible||reducedMotion.matches||asleep)return;
    const delay=Math.max(0,25000-(performance.now()-lastActivity));
    sleepTimer=setTimeout(()=>{
      sleepTimer=0;
      if(expression!=='rest'||eyes.classList.contains('is-shy')){
        lastActivity=performance.now();scheduleSleep();return;
      }
      asleep=true;reflectExpression();
    },delay);
  }
  function activity(){
    lastActivity=performance.now();
    if(asleep){asleep=false;reflectExpression()}
    if(!sleepTimer)scheduleSleep();
  }
  function stopShy(){
    clearTimeout(shyTimer);shyTimer=0;eyes.classList.remove('is-shy');
  }
  bar.addEventListener('seamreact',({detail})=>{
    reflectExpression();activity();stopShy();stopBlink();
    if(!searching(expression))blinkNow(!detail||detail.mood==='smile');
    if(detail?.mood==='open'&&!watching){
      aim(centerX+36,centerY+18);
      clearTimeout(gazeTimer);gazeTimer=setTimeout(resetGaze,220);
    }
    blinkLater();
  });
  new MutationObserver(reflectExpression).observe(bar,{attributeFilter:['data-pill-mood']});
  function show(){
    split.classList.toggle('switch-retreat',watching);
    const next=available;
    if(next===visible){reflectExpression();return}
    visible=next;
    eyes.classList.toggle('is-visible',visible);
    if(visible){
      lastActivity=performance.now();asleep=false;reflectExpression();blinkLater();scheduleSleep();
    }else{
      stopBlink();resetGaze();stopShy();clearTimeout(sleepTimer);sleepTimer=0;
      reflectExpression();
    }
  }
  function drawScenery(width,radius){
    const right=width-radius,bottom=gap+radius;
    const edge=`M0 ${bottom}A${radius} ${radius} 0 0 1 ${radius} ${gap}H${right}A${radius} ${radius} 0 0 1 ${width} ${bottom}`;
    scene.setAttribute('viewBox',`0 0 ${width} ${bottom}`);
    paperEdge.setAttribute('d',edge);
    darkSpace.setAttribute('d',`${edge}V0H0Z`);
    for(const [index,[u,v]] of constellation.entries()){
      const x=index<3?radius*u:width-radius*u,fromShoulder=radius*(1-u);
      const floor=bottom-Math.sqrt(radius*radius-fromShoulder*fromShoulder);
      stars[index].setAttribute('cx',x);
      stars[index].setAttribute('cy',gap+(floor-gap)*v);
    }
  }
  function measure(){
    cancelAnimationFrame(layoutFrame);
    layoutFrame=0;
    const paper=bar.getBoundingClientRect(),picture=stage.getBoundingClientRect(),grip=split.getBoundingClientRect();
    wide=isHorizontalSplit(work);
    gap=Math.max(0,wide?paper.left-picture.right:paper.top-picture.bottom);
    centerX=wide?paper.left-gap/2:grip.left+grip.width/2;
    centerY=wide?grip.top-7:paper.top-gap/2;
    halfWidth=(wide?work.clientWidth:paper.width)/2;
    dragging=work.classList.contains('split-dragging');
    const edgeLength=wide?picture.height:paper.width;
    const paperStyle=getComputedStyle(wide?work:bar,'::before');
    const radius=Math.min(parseFloat(paperStyle.borderTopLeftRadius)||0,edgeLength/2);
    const aligned=wide?centerY>=picture.top&&centerY<=picture.bottom:centerX>=picture.left&&centerX<=picture.right;
    available=grip.height>0&&aligned&&gap>=(wide?18:14)&&paperStyle.display!=='none'&&
      !document.hidden&&!screen.hidden&&!screen.matches('.landing,:fullscreen,.immersive');
    bar.toggleAttribute('data-seam-hidden',!available);
    bar.style.setProperty('--eyes-gap',gap+'px');
    bar.style.setProperty('--eyes-center',(centerX-paper.left)+'px');
    bar.style.setProperty('--eyes-top',(centerY-paper.top-11)+'px');
    bar.style.setProperty('--seam-edge-length',edgeLength+'px');
    bar.style.setProperty('--seam-scene-height',(gap+radius)+'px');
    const decorated=available&&radius>0;
    scene.classList.toggle('is-visible',decorated);
    if(decorated)drawScenery(edgeLength,radius);
    const displacement=Math.abs(parseFloat(work.style.getPropertyValue('--split-preview-offset'))||0);
    const compression=dragging&&!reducedMotion.matches?Math.min(.44,displacement/150):0;
    eyes.style.setProperty('--eyes-squeeze',1-compression);
    eyes.style.setProperty('--eyes-spread',1+compression*.22);
    show();
  }
  function queueLayout(){
    if(!layoutFrame)layoutFrame=requestAnimationFrame(measure);
  }
  const observer=window.ResizeObserver&&new ResizeObserver(measure);
  for(const node of [bar,stage,split,work])observer?.observe(node);
  const layout=new MutationObserver(queueLayout);
  layout.observe(screen,{attributeFilter:['class','hidden']});
  layout.observe(work,{attributeFilter:['class','style']});
  const expressions=new MutationObserver(reflectExpression);
  for(const node of [home,trackpad,focus,hint,card])expressions.observe(node,{attributeFilter:['class','hidden']});
  addEventListener('resize',queueLayout);
  document.addEventListener('fullscreenchange',queueLayout);
  document.addEventListener('visibilitychange',queueLayout);
  measure();

  function aim(x,y){
    const xRoom=wide?Math.min(2,Math.max(0,(gap-17)/2-1)):4.5;
    const yRoom=wide?2:Math.min(2,Math.max(0,(gap-Math.min(gap*.575,11.5))/2-1));
    gaze.style.setProperty('--eyes-x',clamp((x-centerX)/halfWidth,1)*xRoom+'px');
    gaze.style.setProperty('--eyes-y',clamp((y-centerY)/100,1)*yRoom+'px');
  }
  function look(event){
    if(!visible||reducedMotion.matches||!event.isPrimary||watching)return;
    pointerX=event.clientX;pointerY=event.clientY;
    if(gazeFrame)return;
    gazeFrame=requestAnimationFrame(()=>{
      gazeFrame=0;
      activity();
      if(searching(expression))return;
      aim(pointerX,pointerY);
      clearTimeout(gazeTimer);gazeTimer=setTimeout(resetGaze,1800);
    });
  }
  const passive={passive:true,capture:true};
  for(const node of [stage,trackpad]){
    for(const event of ['pointerdown','pointermove'])node.addEventListener(event,look,passive);
  }
  const inside=event=>Math.abs(event.clientX-centerX)<=(wide?gap/2:21)&&
    Math.abs(event.clientY-centerY)<=(wide?9:gap/2);
  screen.addEventListener('pointerdown',event=>{
    // A new tap can arrive before the frame scheduled by the preceding split gesture.
    if(layoutFrame)measure();
    activity();
    if(event.isPrimary&&event.button===0&&visible&&!reducedMotion.matches&&!dragging&&!watching&&inside(event))
      tap={id:event.pointerId,x:event.clientX,y:event.clientY,t:event.timeStamp};
  },passive);
  screen.addEventListener('pointermove',event=>{
    if(tap?.id===event.pointerId&&Math.hypot(event.clientX-tap.x,event.clientY-tap.y)>4)tap=null;
  },passive);
  screen.addEventListener('pointercancel',()=>{tap=null},passive);
  screen.addEventListener('pointerup',event=>{
    if(tap?.id!==event.pointerId)return;
    const start=tap;tap=null;
    if(!visible||dragging||watching||reducedMotion.matches||!inside(event)||
       Math.hypot(event.clientX-start.x,event.clientY-start.y)>4||event.timeStamp-start.t>280)return;
    stopShy();stopBlink();blinkNow(true);
    shyTimer=setTimeout(()=>{
      eyes.classList.add('is-shy');
      shyTimer=setTimeout(()=>{stopShy();blinkLater()},450);
    },318);
  },passive);
  screen.addEventListener('keydown',activity,passive);

  function restore(){
    watching=false;
    eyes.classList.remove('is-glancing');
    resetGaze();show();
  }
  reducedMotion.addEventListener('change',()=>{
    stopBlink();resetGaze();stopShy();tap=null;asleep=false;
    if(reducedMotion.matches&&watching)restore();
    reflectExpression();blinkLater();scheduleSleep();queueLayout();
  });
  function watch(targetX,targetY){
    if(!visible||!watching)return;
    aim(centerX+Math.sign(targetX-centerX)*halfWidth*.9,targetY);
  }
  return {
    depart(targetX,targetY){
      stopShy();stopBlink();resetGaze();tap=null;activity();
      watching=true;show();
      if(!visible||reducedMotion.matches)return 0;
      eyes.classList.add('is-glancing');
      watch(targetX,targetY);
      return 160;
    },
    watch,
    arrive(immediate=false){
      restore();
      blinkLater(immediate?undefined:150);
    }
  };
}

export function windowSwitch(close,restoreTarget){
  const layer=$('#switchMotion'),tray=$('#filmstripTray'),plane=$('#plane');
  const stage=$('#stage'),frozen=document.createElement('canvas');
  frozen.id='switchStill';
  frozen.hidden=true;
  plane.before(frozen);
  const still=frozen.getContext('2d');
  const wrist=layer.querySelector('.switch-wrist'),hand=wrist.querySelector('.switch-hand');
  const slit=layer.querySelector('.switch-seam');
  const shadow=layer.querySelector('.switch-shadow');
  const shadowInk=shadow.firstElementChild,shadowHand=shadowInk.firstElementChild;
  const symbol=layer.querySelector('.switch-symbol');
  const eyes=seamEyes(),eyeLayer=$('#seamEyes');
  let session,reveal;
  function restoreEyes(s,immediate){
    if(!s?.watchingHand)return;
    s.watchingHand=false;
    eyes.arrive(immediate);
  }
  function removeArtwork(s,immediate=false){
    cancelAnimationFrame(s?.seamFrame);
    for(const animation of s?.animations||[])animation.cancel();
    if(s)s.animations=[];
    layer.hidden=true;
    layer.style.removeProperty('--wrist-seam');
    slit.setAttribute('hidden','');
    shadow.hidden=true;
    for(const element of [hand,shadow,shadowHand,slit,symbol])element.removeAttribute('style');
    symbol.replaceChildren();
    delete tray.dataset.switchSource;
    s?.sourceButton?.classList.remove('switch-source');
    $('#choices .switch-source')?.classList.remove('switch-source');
    restoreEyes(s,immediate);
  }
  function clearReveal(){
    reveal?.cancel();reveal=null;
    plane.classList.remove('switch-concealed');
    frozen.hidden=true;
    frozen.width=frozen.height=0;
  }
  function cancel(retargeting=false,keepPicture=false){
    removeArtwork(session,!retargeting);
    session=null;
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
    const clip=s.thrown;
    reveal=plane.animate([{opacity:0,...(clip&&{clipPath:'inset(96% 0 0 round 5px)'})},
      {opacity:1,...(clip&&{clipPath:'inset(0% round 0px)'})}],
    {duration:clip?205:165,easing:'cubic-bezier(.22,.7,.18,1)'});
    reveal.finished.then(()=>{
      if(session!==s)return;
      clearReveal();
      if(!s.hand)restoreEyes(s);
    },()=>{});
  }
  // Close the selector at the top of the swing. Until then it remains
  // usable, so another choice can replace the animation and media request.
  function release(s){
    if(session!==s||s.released)return;
    s.released=true;
    close();
    if(s.ready)s.layout?.();
    showPicture(s);
  }
  tray.addEventListener('sheetclose',()=>{
    if(!session||session.released)return;
    const id=session.previous;
    cancel(false,true);
    session={id,released:true,animations:[]};
    restoreTarget(id);
  });
  reducedMotion.addEventListener('change',()=>{
    if(!reducedMotion.matches||!session)return;
    if(session.hand){session.hand=false;removeArtwork(session,true);release(session)}
    if(session.revealed)clearReveal();
  });
  function animateSeamGlow(s,sweep,origin,delay,flight){
    const ease=(time,start,end)=>{
      const t=Math.min(1,Math.max(0,(time-start)/(end-start)));
      return t*t*(3-2*t);
    };
    let entered=null,lastTime;
    function draw(){
      if(session!==s||!s.hand||layer.hidden)return;
      const time=Math.max(0,(sweep.currentTime??0)-delay)*1000/flight;
      if(time<lastTime)entered=null;
      if(time!==lastTime){
        if(entered===null&&time>=680&&time<900&&symbol.getBoundingClientRect().top<=origin.top+s.seam)entered=time;
        const {m41:x,m42:y}=new DOMMatrix(getComputedStyle(hand).transform);
        eyes.watch(origin.left+s.shoulder+x,origin.top+s.seam+Math.min(20,y));
        const age=entered===null?-1:time-entered;
        const flash=age<0?0:ease(age,-9,13)*(1-ease(age,37,98));
        const open=ease(time,16,115)*(1-ease(time,805,951));
        slit.style.transform=`scaleX(${open*(1+.29*flash)})`;
        slit.style.opacity=Math.min(1,open*(.94+.12*flash));
        lastTime=time;
      }
      s.seamFrame=requestAnimationFrame(draw);
    }
    draw();
  }
  function play(id,badge,previousTarget){
    const previousWindow=session&&!session.released?session.previous:previousTarget;
    const previous=layer.hidden?null:{
      transform:getComputedStyle(hand).transform,
      opacity:getComputedStyle(hand).opacity,
      shoulder:session.shoulder,seam:session.seam,
      width:parseFloat(hand.style.width)
    };
    cancel(!!previous,true);
    freeze();
    const s=session={id,previous:previousWindow,animations:[],released:false,ready:false};
    const fromNotice=badge?.closest('#dynamicPill');
    const fromDock=fromNotice||badge?.closest('#pick');
    if(!badge||(!fromDock&&!tray.classList.contains('is-shown'))){
      if(previous)eyes.arrive(true);
      release(s);
      return;
    }
    if(reducedMotion.matches){
      if(previous)eyes.arrive(true);
      release(s);
      return;
    }
    const box=$('#screen').getBoundingClientRect(),frame=$('#stage').getBoundingClientRect();
    const app=badge.getBoundingClientRect();
    const sheet=fromDock?{top:Math.min(app.top-23,frame.bottom+12),left:box.left,right:box.right,bottom:box.bottom}:tray.getBoundingClientRect();
    const ox=box.left,oy=box.top,ax=app.left-ox,ay=app.top-oy;
    const seam=sheet.top-oy;
    if(!app.width||!frame.width||ay-seam<20||box.width<200){
      if(previous)eyes.arrive(true);
      release(s);
      return;
    }
    const size=previous?.width||.77*Math.max(72,Math.min(106,app.width*1.6));
    const height=size*148/152;
    const pupilBox=eyeLayer.getBoundingClientRect();
    const eyesX=pupilBox.width?pupilBox.left+pupilBox.width/2-ox:box.width/2;
    const iconX=ax+app.width/2;
    // Reserve enough horizontal room for the rotated palm and its outline.
    const clearance=Math.max(66,pupilBox.width/2+size*.62+25);
    const gutter=size/2+2;
    let side=iconX<eyesX?-1:1;
    if(eyesX+side*clearance<gutter||eyesX+side*clearance>box.width-gutter)side=-side;
    const shoulder=eyesX+side*clearance;
    if(shoulder<gutter||shoulder>box.width-gutter){
      eyes.arrive(true);release(s);return;
    }
    s.shoulder=shoulder;s.seam=seam;
    s.hand=true;
    s.watchingHand=true;
    const delay=eyes.depart(ox+shoulder,oy+seam+18);
    Object.assign(hand.style,{width:size+'px',left:(shoulder-size/2)+'px',top:(seam-height)+'px'});
    layer.style.setProperty('--wrist-seam',seam+'px');
    layer.style.setProperty('--hand-facing',side);
    const paper=getComputedStyle(tray);
    shadow.style.clipPath=`inset(${seam}px ${Math.max(0,box.right-sheet.right)}px ${Math.max(0,box.bottom-sheet.bottom)}px ${Math.max(0,sheet.left-ox)}px round ${paper.borderTopLeftRadius} ${paper.borderTopRightRadius} 0 0)`;
    Object.assign(shadowHand.style,{width:size+'px',left:(shoulder-size/2+2.1)+'px',top:(seam-height+4.1)+'px'});
    const slitWidth=size*.85;
    Object.assign(slit.style,{width:slitWidth+'px',left:(shoulder-slitWidth/2)+'px'});
    slit.removeAttribute('hidden');
    shadow.hidden=false;
    const clone=badge.cloneNode(true);
    const badgeStyle=getComputedStyle(badge);
    Object.assign(clone.style,{transform:'none',fontSize:badgeStyle.fontSize,borderRadius:badgeStyle.borderRadius});
    const pixels=badge.querySelector('canvas');
    if(pixels)clone.querySelector('canvas').getContext('2d').drawImage(pixels,0,0);
    symbol.replaceChildren(clone);
    Object.assign(symbol.style,{width:app.width+'px',height:app.height+'px',left:(shoulder-app.width/2)+'px',top:(seam-8)+'px'});
    if(!fromDock){
      s.sourceButton=badge.parentElement;
      tray.dataset.switchSource=s.sourceButton.dataset.artworkKey;
      s.sourceButton.classList.add('switch-source');
    }
    layer.hidden=false;

    const grip=ay+8, depth=grip-seam;
    const radians=Math.PI/180;
    const room=clearance-pupilBox.width/2-size*.55-5;
    const maxReach=Math.max(depth+22,height+30);
    const maxTilt=Math.asin(Math.min(.38,room/maxReach))/radians;
    const aimedTilt=Math.atan2(shoulder-iconX,depth)/radians;
    // Reach across the center below the eyes only after extending past their lower edge.
    const deepReach=Math.abs(aimedTilt)<=48&&grip-height*1.06-size*.54*Math.sin(Math.abs(aimedTilt)*radians)
      >=pupilBox.bottom-oy+6;
    const contactTilt=deepReach?aimedTilt:Math.max(-maxTilt,Math.min(maxTilt,aimedTilt));
    const reachAt=(depth,tilt)=>depth/Math.cos(tilt*radians);
    const point=(reach,tilt)=>[shoulder-reach*Math.sin(tilt*radians),seam+reach*Math.cos(tilt*radians)];
    const contactReach=reachAt(depth,contactTilt);
    const [attach]=point(contactReach,contactTilt);
    const movesIcon=Math.abs(attach-iconX)>1;
    const chargeTilt=Math.max(-maxTilt,Math.min(maxTilt,contactTilt+side*2));
    const chargeReach=reachAt(depth+14,chargeTilt);
    const feelReach=Math.min(depth-1,height*1.19);
    const detach=.775,swingTilt=side*maxTilt*.55;
    const swingY=Math.min(seam-11,frame.bottom-oy-5);
    const swingReach=reachAt(swingY-seam,swingTilt);
    const [swingX]=point(swingReach,swingTilt);
    const raisedSeam=Math.max(0,swingY-49);
    const landX=frame.left-ox+frame.width*.53;
    const landY=frame.top-oy+frame.height*.50-app.height/2+8;
    const glide='cubic-bezier(.32,0,.2,1)',whip='cubic-bezier(.22,.71,.48,1)';
    const pose=(offset,x,y,tilt,opacity=1,easing=glide)=>({offset,opacity,easing,
      transform:`translate3d(${x-shoulder}px,${y-seam}px,0) rotate(${tilt}deg)`});
    const stretch=(frame,x,y)=>({...frame,transform:`${frame.transform} scale(${x},${y})`});
    // The SVG's bottom-center transform origin is pinned to the slit.
    // Translation extends the arm along its rotated axis through that point.
    const arm=(offset,reach,tilt,opacity=1,easing=glide)=>({offset,opacity,easing,
      transform:`rotate(${tilt}deg) translateY(${reach}px)`});
    const followsPrevious=previous&&Math.abs(previous.shoulder-shoulder)<1&&Math.abs(previous.seam-seam)<1;
    const first=followsPrevious?{offset:0,easing:glide,transform:previous.transform,opacity:previous.opacity}:
      arm(0,-5,0,0);
    const contact=arm(.61,contactReach,contactTilt);
    const charge=arm(.663,chargeReach,chargeTilt);
    const throwStart={...charge,offset:.68,easing:whip};
    const crossing=arm(detach,swingReach,swingTilt,1,whip);
    const flight=1360,options={duration:flight,delay:fromDock?0:delay,fill:'both'};
    const handFrames=[
      first,arm(.14,Math.min(38,feelReach),0),
      arm(.245,feelReach-7,-side*maxTilt*.85),arm(.27,feelReach,-side*maxTilt*.85),
      stretch(arm(.34,feelReach,-side*maxTilt*.85),1,1.035),
      arm(.445,feelReach-7,side*maxTilt*.9),arm(.47,feelReach,side*maxTilt*.9),
      stretch(arm(.54,feelReach,side*maxTilt*.9),1,1.035),
      ...(deepReach?[arm(.56,reachAt(depth,side*maxTilt*.9),side*maxTilt*.9)]:[]),
      contact,stretch(charge,1.055,.95),stretch(throwStart,1.055,.95),
      stretch(crossing,.965,1.05),
      arm(.85,-22,0,0),arm(1,-5,0,0)
    ];
    const sweep=hand.animate(handFrames,options);
    // Use the same compositor timeline for the paper shadow, so it cannot lag behind the hand.
    const shade=shadowHand.animate(handFrames,options);
    const shadeContact=shadowInk.animate([
      {offset:0,opacity:0},{offset:.067,opacity:0,easing:'ease-out'},{offset:.155,opacity:1},
      {offset:.675,opacity:1,easing:'ease-in'},{offset:.701,opacity:0},{offset:1,opacity:0}
    ],options);
    const toss=symbol.animate([
      pose(0,iconX,grip,0,fromNotice?1:0),
      ...(movesIcon?[pose(.52,iconX,grip,0,fromNotice?1:0),pose(.54,iconX,grip,0)]:
        [pose(.607,attach,grip,0,fromNotice?1:0)]),
      contact,
      stretch(charge,1.06,.92),stretch(throwStart,1.06,.92),stretch(crossing,.94,1.08),
      stretch(pose(.835,(swingX+landX)/2+13,(swingY+landY)/2-20,-7,1,whip),.94,1.08),
      stretch(pose(.90,landX,landY,0,1),1.07,1.04),
      stretch(pose(1,landX,landY,0,0),1.78,1.64)
    ],options);
    const edge=wrist.animate([
      {offset:0,clipPath:`inset(${seam}px 0 0)`},
      {offset:.68,clipPath:`inset(${seam}px 0 0)`},
      {offset:.75,clipPath:`inset(${raisedSeam}px 0 0)`},
      {offset:1,clipPath:`inset(${raisedSeam}px 0 0)`}
    ],options);
    const source=tray.animate([
      {offset:0,'--switch-source-opacity':1,easing:'steps(1,end)'},
      {offset:movesIcon ? .54 : .61,'--switch-source-opacity':0},{offset:1,'--switch-source-opacity':0}
    ],options);
    const cue=layer.animate([{opacity:1},{opacity:1}],{duration:flight*detach,delay:options.delay});
    s.animations.push(sweep,shade,shadeContact,toss,edge,source,cue);
    animateSeamGlow(s,sweep,box,options.delay,flight);
    cue.finished.then(()=>{s.thrown=true;release(s)},()=>{});
    sweep.finished.then(()=>{
      if(session===s){
        s.hand=false;
        removeArtwork(s);
      }
    },()=>{});
  }
  addEventListener('resize',()=>{
    if(!session?.hand)return;
    session.hand=false;removeArtwork(session,true);release(session);
  });
  return {play,cancel,get holding(){return !frozen.hidden},get blocking(){return !!session&&!session.revealed},
    get playing(){return !!session?.hand&&!session.released},
    layout(id,commit){
      if(session?.id===id&&!session.released){session.layout=commit;return}
      commit();
    },present(id,onReveal){
    const s=session;
    if(!s||s.id!==id||s.revealed)return;
    s.onReveal=onReveal;
    s.ready=true;
    if(s.released)showPicture(s);
  }};
}

export function directory(select){
  const list=$('#choices'),search=$('#windowSearch');
  let rows=[],current='',session,landing,carousel,focusedKey;
  const isScreen=w=>w.kind?w.kind==='display':/^(整个桌面|屏幕)/.test(w.label);
  const groupKey=w=>w.kind==='tray'?w.id:isScreen(w)?'display':w.app?'app:'+w.app:w.iconPng?'icon:'+w.iconPng:'other';
  const title=w=>isScreen(w)?(w.title||w.label||'整个桌面').replace(/^整个桌面 · /,'').split(' · ')[0]:w.title||w.label||w.app||'未命名窗口';
  function clear(){focusedKey=undefined}
  function enter(w,button){
    if(!rows.some(row=>row.id===w.id&&row.control!==false)||document.hidden)return;
    const badge=button.querySelector('.win-icon')||
      track.querySelector(`[data-artwork-key="${CSS.escape(groupKey(w))}"] > .win-icon`);
    select(w.id,badge);
  }
  // Keep the very same controls on the landing page and in the switcher.
  // This way selection, refresh, permissions and search always share a catalogue.
  const page=$('#screen'),home=$('#windowHome'),tray=$('#filmstripTray'),pick=$('#pick');
  const refresh=$('#refresh'),state=$('#stateCard'),handle=tray.querySelector('.sh-handle');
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
    home.classList.remove('searching');
    tray.classList.remove('searching');
    searchPanel.inert=true;search.tabIndex=-1;
    if(landing){
      const apps=$('#appList');
      apps.before(searchDock);
      apps.append(controls,state,list);
    }else{
      tray.append(searchDock,controls,list);
      bar.before(state);
    }
    if(changing){
      if(sharedArch){
        const offset=formerTop-bar.getBoundingClientRect().top;
        bar.style.setProperty('--landing-arch-offset',Math.max(0,offset)+'px');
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
  function iconEdge(data){
    try{return data?.startsWith('iVBORw0KGgo')?atob(data.slice(0,32)).charCodeAt(19):0}
    catch{return 0}
  }
  function artwork(data,limit){
    if(typeof data!=='string'||data.length>limit||!data.startsWith('iVBORw0KGgo'))return;
    if(!symbols.has(data)){
      // Up to 48 decoded 128px PNGs (3 MiB of RGBA). Release bitmap handles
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
    picture?.then(image=>{
      if(!image||!badge.isConnected)return;
      const canvas=image.canvas.cloneNode();
      canvas.getContext('2d').drawImage(image.canvas,0,0);
      badge.classList.add('has-artwork');
      if(image.contrast)badge.classList.add(image.contrast);
      badge.classList.remove('fallback');
      badge.replaceChildren(canvas);
    });
    return badge;
  }
  function markArtwork(button,key){
    button.dataset.artworkKey=key;
    button.classList.toggle('switch-source',tray.dataset.switchSource===key);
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
    results.scrollTop=0;
    if(animate)motion(results,[{opacity:.2,transform:'translateY(7px)'},{opacity:1,transform:'none'}],
      '--dur-ui','--ease-spring');
  }
  function matches(){
    const query=search.value.trim().toLocaleLowerCase();
    showRows(rows.filter(w=>[title(w),w.label,w.app,w.kind==='tray'?'托盘':''].join(' ').toLocaleLowerCase().includes(query)),true);
  }
  function film(){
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
    function focusGroup(index,animate){
      const app=apps[index];
      focusedKey=app.key;
      caption.textContent=app.name;
      if(animate)motion(caption,[{opacity:.4,transform:'translateY(4px)'},{opacity:1,transform:'none'}],
        '--dur-ui','--ease-standard');
      slides.forEach((item,i)=>{
        item.tabIndex=i===index?0:-1;
        item.setAttribute('aria-pressed',String(i===index));
      });
      showRows(app.items,app.key==='other',animate);
    }
    focusGroup(initial,false);
    if(count<2||(!landing&&tray.hidden)||!wheel.clientWidth)return;
    const loop=count>=5;
    // Embla drives translation. Derive scale from actual drag progress so the
    // icon under the thumb stays in sync even mid-fling or across the loop seam.
    function scale(api){
      const position=api.scrollProgress()*(loop?count:count-1);
      slides.forEach((slide,i)=>{
        const delta=Math.abs(position-i);
        const distance=loop?Math.min(delta,Math.abs(count-delta)):delta;
        const size=1/(1+.68*distance**1.65);
        slide.firstElementChild.style.transform=distance<.001?'none':'scale('+Math.max(.35,size)+')';
      });
    }
    carousel=EmblaCarousel(wheel,{
      align:'center',containScroll:false,startIndex:initial,loop,watchSlides:false,watchFocus:false,
      duration:23,breakpoints:{'(prefers-reduced-motion: reduce)':{duration:0}},
    });
    carousel.on('scroll',scale).on('reInit',scale).on('select',api=>focusGroup(api.selectedScrollSnap(),true))
      .on('pointerUp',api=>{if(reducedMotion?.matches)api.scrollTo(api.selectedScrollSnap(),true)});
    scale(carousel);
  }
  // A list can arrive before the first paint while the connection screen
  // still owns the viewport. Initialise Embla once real dimensions exist.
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
  return {clear,film,showSearch,bind(next){
    if(session?.csrf!==next.csrf||session?.hostName!==next.hostName){clear();symbols.clear();rows=[]}
    session={hostName:next.hostName,csrf:next.csrf};
  },update(items,selected,fallbackTitle=''){
    const changed=selected&&selected!==current;
    items=items.map(w=>{
      if(!w.iconPng||isScreen(w))return w;
      const old=rows.find(r=>r.id===w.id&&r.app===w.app&&r.iconPng===w.iconPng);
      return old?.iconPngHd&&iconEdge(old.iconPngHd)>iconEdge(w.iconPngHd)?{...w,iconPngHd:old.iconPngHd}:w;
    });
    const sameRows=selected===current&&items.length===rows.length&&items.every((w,i)=>
      ['id','kind','app','label','title','control','primary','iconDataUrl'].every(k=>w[k]===rows[i][k])&&groupKey(w)===groupKey(rows[i]));
    const same=sameRows&&items.every((w,i)=>w.iconPng===rows[i].iconPng&&w.iconPngHd===rows[i].iconPngHd);
    rows=items;current=selected;
    mount(!current);
    const target=rows.find(w=>w.id===selected);
    if(target&&(changed||!page.classList.contains('choosing')))focusedKey=groupKey(target);
    const mark=$('#activeIcon');
    if(!same)mark.replaceChildren(...(target?[identity(target)]:[]));
    $('#cTargetName').textContent=target?title(target):fallbackTitle||'选择窗口';
    if(changed)motion($('#pick .target-face'),[
      {opacity:.55,transform:'translateY(3px) scale(.96)'},{opacity:1,transform:'none'}
    ],'--dur-ui','--ease-spring');
    if(!sameRows||!results.childElementCount)film();
    else if(!same){
      // Shell artwork may arrive after the first list. Preserve the live
      // Embla instance, scale and scroll position underneath a moving finger.
      for(const badge of list.querySelectorAll('.win-icon[data-source]')){
        const row=rows.find(w=>w.id===badge.dataset.source);
        if(!row)continue;
        const replacement=identity(row);
        replacement.style.transform=badge.style.transform;
        badge.replaceWith(replacement);
      }
    }
  }};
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
