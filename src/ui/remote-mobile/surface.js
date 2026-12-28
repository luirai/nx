import {icon} from './icons.js?v=__NXV__';
import {el,button} from './control.js?v=__NXV__';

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
const mouthSmall='M6.5 7 Q14 7 21.5 7';
const mouthSmile='M6.5 6 Q14 11 21.5 6';
const mouthEase='cubic-bezier(.35,0,.35,1)';
const mouthPath=(d,offset)=>({d:`path("${d}")`,offset,easing:mouthEase});
function expressionFrames(feel,start=0){
  const peak={smile:mouthSmile,lock:'M6.5 8 Q14 4 21.5 8',
    search:'M7 7 Q14 9 21 7',open:'M7 7 Q14 10 21 7'}[feel];
  const at=t=>start+(1-start)*t;
  return [mouthPath(mouthRest,0),...(start?[mouthPath(mouthRest,start)]:[]),
    mouthPath(mouthSmall,at(.24)),mouthPath(peak,at(.49)),
    mouthPath(mouthSmall,at(.75)),mouthPath(mouthRest,1)];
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
  const editor=$('#kbdSheet');
  const composing=()=>editor.matches(':not([inert]),[data-folding]')&&!screen.matches('.landing,:fullscreen,.immersive');
  const entries=new Map(),slot=$('#composerStatus');
  let compact,slotTimer;
  function showStatus(entry){
    if(entry===compact)return;
    clearTimeout(slotTimer);
    compact=entry;slot.hidden=!entry;
    slot.textContent=slot.title=entry?.text||'';
    slot.disabled=!!entry?.persistent&&!entry.onActivate;
    if(entry&&!entry.persistent)slotTimer=setTimeout(()=>{
      if(entries.get(entry.key)===entry){entries.delete(entry.key);present()}
    },2750);
  }
  slot.onclick=e=>{
    const entry=compact;
    entry?.onActivate?.(e);
    if(entry&&!entry.persistent){entries.delete(entry.key);present()}
  };
  let current,timer,press,morph,expression,contentMotion,reveal,fit,followFrame,sideBySide,bubbleMotion;

  function position(){
    // The aspect-ratio transition translates the bar without a resize event.
    cancelAnimationFrame(followFrame);
    if(!current&&!island.hasAttribute('data-folding'))return;
    if(bar.getAnimations().some(a=>a.playState==='running')||$('#work').classList.contains('split-dragging'))
      followFrame=requestAnimationFrame(position);
    const page=screen.getBoundingClientRect(),grip=split.getBoundingClientRect();
    const landing=screen.classList.contains('landing');
    const surface=landing?home:tray.classList.contains('is-shown')?tray:
      isHorizontalSplit($('#work'))?pad:bar;
    const bounds=screen.matches(':fullscreen,.immersive')?page:surface.getBoundingClientRect();
    const width=bounds.width||page.width;
    // In landscape keep the badge within reach of the vertical divider.
    sideBySide=surface===pad&&bounds!==page&&grip.height>0;
    const writing=composing(),bubble=writing&&current?.kind==='host';
    island.toggleAttribute('data-bubble',bubble);
    if(bubble){
      const paper=bar.getBoundingClientRect();
      const edge=sideBySide?$('#work'):bar;
      const radius=parseFloat(getComputedStyle(edge,'::before').borderTopLeftRadius);
      const inset=sideBySide?Math.max(12,parseFloat(getComputedStyle(screen).getPropertyValue('--safe-end'))||0):12;
      island.style.setProperty('--island-x',bounds.right-page.left-inset-20+'px');
      island.style.setProperty('--island-y',paper.top-page.top+radius-20+'px');
      return;
    }
    let center=bounds.width?bounds.left+(sideBySide?Math.min(width/2,174):width/2):page.left+width/2;
    const safeTop=parseFloat(getComputedStyle(screen).getPropertyValue('--safe-top'))||0;
    // Keep status and recovery text clear of both the caret and the eyes.
    let y=landing?bounds.top-82:grip.height&&(surface!==pad||sideBySide)?grip.top+grip.height/2-2:bounds.top+12;
    island.style.setProperty('--island-x',center-page.left+'px');
    const top=Math.max(safeTop+8,Math.min(y-page.top,page.height-84));
    island.style.setProperty('--island-y',top+'px');
    island.style.setProperty('--island-max',Math.max(0,Math.min(292,width-56))+'px');
  }
  function animateMouth(feel){
    expression?.cancel();
    if(reducedMotion.matches||!feel)return;
    expression=mouth.animate(expressionFrames(feel),{
      duration:feel==='smile'?380:feel==='search'?1500:360,
      iterations:feel==='search'?Infinity:1
    });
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
    const grip=split.getBoundingClientRect();
    const end=sideBySide?{...outline(4,28,'999px'),
      transform:`translate(${grip.left+grip.width/2-bounds.left-bounds.width/2}px,-12px)`}:rest;
    const closing=morph=shape.animate([
      {...initial,easing:'cubic-bezier(.34,.04,.62,1)'},
      {...outline(49,8,'8px'),offset:.45,easing:'cubic-bezier(.22,1,.36,1)'},
      end
    ],{duration:260,fill:'both'});
    closing.finished.then(()=>{
      if(morph!==closing)return;
      island.removeAttribute('data-folding');
      closing.cancel();
      if(!accepted)animateMouth('smile');
    },()=>{});
  }
  function present(accepted=false){
    const writing=composing(),all=[...entries.values()];
    const highest=items=>items.reduce((top,entry)=>
      !top||islandPriorities[entry.kind]>=islandPriorities[top.kind]?entry:top,null);
    showStatus(writing?highest(all.filter(entry=>entry.kind!=='host')):null);
    const next=highest(writing?all.filter(entry=>entry.kind==='host'):all);
    status.textContent=[compact?.text,next?.text].filter(Boolean).join('，');
    if(next===current)return;
    const old=shape.getBoundingClientRect(),previous=current;
    const initial=outline(old.width,old.height,getComputedStyle(shape).borderRadius);
    current=next;press=null;
    clearTimeout(timer);
    shape.querySelector('.pill-body')?.remove();
    island.removeAttribute('data-folding');
    morph?.cancel();expression?.cancel();bubbleMotion?.cancel();
    if(!next){
      island.removeAttribute('data-bubble');
      if(document.activeElement===pill&&split.getBoundingClientRect().height)split.focus({preventScroll:true});
      if(previous&&!composing()&&!reducedMotion.matches&&!document.hidden)fold(initial,accepted);
      contentMotion?.cancel();reveal?.cancel();fit?.cancel();
      status.textContent=compact?.text||'';
      pill.hidden=true;
      delete island.dataset.kind;delete bar.dataset.pillMood;
      return;
    }
    contentMotion?.cancel();reveal?.cancel();fit?.cancel();
    island.dataset.kind=next.kind;
    position();
    const rich=next.kind==='host';
    const copy=rich?el('pill-copy'):el('pill-label',next.text,'span');
    if(rich)copy.append(el('pill-app',next.app,'strong'),el('pill-summary',next.text,'span'));
    const body=el(rich?'pill-body rich':'pill-body',null,'span');
    body.append(rich?appArtwork(next.app,next.iconDataUrl,'pill-icon win-icon'):icon(next.icon||'info'),copy);
    const mask=el('pill-mask','','span');
    mask.append(body);
    pill.replaceChildren(mask);
    pill.setAttribute('aria-label',rich?`${next.app}，${next.text}`:next.text);
    status.textContent=[compact?.text,pill.getAttribute('aria-label')].filter(Boolean).join('，');
    pill.hidden=false;
    updateHitArea(next);
    const box=pill.getBoundingClientRect(),radius=getComputedStyle(pill).borderRadius;
    const mood=next.feel||(previous?'':'open');
    if(mood==='search'||mood==='lock')bar.dataset.pillMood=mood;
    else delete bar.dataset.pillMood;
    animateMouth(mood);
    bar.dispatchEvent(new CustomEvent('seamreact',{detail:{mood}}));
    if(!reducedMotion.matches&&composing()){
      if(rich&&previous?.kind!=='host')bubbleMotion=island.animate([{scale:0,opacity:0},{scale:1,opacity:1}],
        {duration:280,easing:'cubic-bezier(.22,.7,.18,1)'});
    }else if(!reducedMotion.matches){
      // The same top edge and solid ink persist from the 28 × 4 resting bar
      // through expansion, slight overshoot, interruption and return.
      if(sideBySide)initial.transform=`translate(${old.left+old.width/2-box.left-box.width/2}px,${old.top-box.top}px)`;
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
    }
    if(!next.persistent)timer=setTimeout(()=>{
      if(!island.hasAttribute('data-bubble')||reducedMotion.matches)return dismiss();
      bubbleMotion=island.animate([{scale:1,opacity:1},{scale:.6,opacity:0}],{duration:145,easing:'ease-out'});
      bubbleMotion.finished.then(()=>{if(current===next)dismiss()},()=>{});
    },rich?5200:2750);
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
  pill.onpointerdown=e=>{
    if(e.isPrimary&&e.button===0){
      if(island.hasAttribute('data-bubble'))e.preventDefault();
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
    if(!current?.persistent&&(press.y-e.clientY>=24||Math.abs(press.x-e.clientX)>=24))dismiss();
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
  screen.addEventListener('pointerdown',()=>{
    if(expression?.playState!=='running')return;
    const pose=getComputedStyle(mouth).d;
    expression.cancel();
    expression=mouth.animate([{d:pose},mouthPath(mouthRest,1)],{duration:95,easing:'ease-out'});
  },{capture:true,passive:true});
  reducedMotion.addEventListener('change',()=>{
    if(!reducedMotion.matches)return;
    for(const animation of [morph,expression,...pill.getAnimations({subtree:true})])animation?.cancel();
    island.removeAttribute('data-folding');
    shape.querySelector('.pill-body')?.remove();
  });
  new MutationObserver(()=>{
    if(composing()){
      for(const a of [morph,contentMotion,reveal,fit])a?.cancel();
      island.removeAttribute('data-folding');
      shape.querySelector('.pill-body')?.remove();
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
  let drag,lastTap,scale=1,rebound=[],paint;
  const pad=$('trackpad'),mouth=$('seamMouth');
  function stable(){
    bar.dispatchEvent(new Event('seamlayout'));
  }
  function reset(){
    cancelAnimationFrame(paint);paint=0;
    for(const animation of rebound)animation.cancel();
    rebound=[];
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
    const carry=rebound.length?new DOMMatrixReadOnly(getComputedStyle(bar).transform).m42:0;
    interrupt();
    split.setPointerCapture(event.pointerId);
    const wide=horizontal(),rect=picture.getBoundingClientRect(),length=wide?rect.width:rect.height;
    if(work.classList.contains('split-toggling'))
      setScale(Number(getComputedStyle(work).getPropertyValue('--frame-scale'))||scale);
    const limit=Math.max(0,Math.min(72,work.clientHeight*.1,pad.clientHeight-96-length*(1/scale-1)));
    const start=limit?-limit*Math.log(Math.max(.001,1-carry/limit))/.38:0;
    drag={id:event.pointerId,wide,length,limit,start,x:event.clientX,y:event.clientY,at:event.timeStamp,
      value:scale,pull:carry,offset:0,velocity:0,stretch:0};
    work.style.setProperty('--seam-pull',carry+'px');
    work.classList.add('split-dragging');
    stable();
  };
  function sample(event){
    const d=drag,dx=event.clientX-d.x,dy=event.clientY-d.y;
    if(!d.moved&&Math.hypot(dx,dy)<=4)return;
    d.moved=true;lastTap=null;
    const travel=(d.wide?dx:dy)+d.start;
    d.value=clampScale(scale*(1+travel/Math.max(1,d.length)));
    d.stretch=Math.min(1,Math.abs(travel)/72);
    d.offset=d.length*(d.value/scale-1);
    const over=Math.max(0,travel-d.offset);
    const pull=!d.wide&&d.limit&&!reducedMotion.matches?d.limit*(1-Math.exp(-.38*over/d.limit)):0;
    if(pull!==d.pull){
      d.velocity=(pull-d.pull)*1000/Math.max(1,event.timeStamp-(d.lastAt??d.at));
      d.lastAt=event.timeStamp;
    }
    d.pull=pull;
  }
  function preview(){
    paint=0;
    split.style.setProperty('--bar-stretch',drag.stretch);
    work.style.setProperty('--seam-pull',drag.pull+'px');
    work.style.setProperty('--split-preview-scale',drag.value/scale);
    work.style.setProperty('--split-preview-offset',drag.offset+'px');
    bar.dispatchEvent(new CustomEvent('seamoffset',{detail:drag.offset+drag.pull}));
  }
  split.onpointermove=event=>{
    if(drag?.id!==event.pointerId)return;
    sample(event);
    if(drag.moved&&!paint)paint=requestAnimationFrame(preview);
  };
  split.onpointerup=split.onpointercancel=split.onlostpointercapture=event=>{
    if(drag?.id!==event.pointerId)return;
    if(event.type!=='pointerup'||drag.wide!==horizontal()){lastTap=null;reset();return}
    sample(event);
    const d=drag;
    if(d.moved)setScale(d.value);
    else if(event.timeStamp-d.at<=280){
      const {clientX:x,clientY:y,timeStamp:at,pointerType:type}=event;
      if(lastTap&&type===lastTap.type&&at-lastTap.at<=320&&Math.hypot(x-lastTap.x,y-lastTap.y)<=16){
        lastTap=null;toggleScale();
      }else lastTap={x,y,at,type};
    }else lastTap=null;
    reset();
    if(reducedMotion.matches||!d.pull&&!d.moved)return;
    const speed=event.timeStamp-d.lastAt<70?Math.max(-26*d.pull,Math.min(800,d.velocity)):0;
    const samples=Array.from({length:49},(_,i)=>{
      const t=i/120;
      return i===48?0:(d.pull+(speed+26*d.pull)*t)*Math.exp(-26*t);
    });
    if(d.pull){
      const frames=samples.map(y=>({transform:'translate3d(0,'+y+'px,0)'}));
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
  const edge=new Path2D();
  edge.arc(r,r,r,Math.PI,1.5*Math.PI);
  edge.lineTo(width-r,0);
  edge.arc(width-r,r,r,-Math.PI/2,0);
  const air=new Path2D(edge);
  air.lineTo(width,-10000);air.lineTo(0,-10000);air.closePath();
  return {width,length,height,distance,point,contact,edge,air};
}

// The entering sheet is clipped below its layout box. Read the animated
// inset from the same pseudo-element that paints the rounded paper.
function archInset(style){
  const clip=style.clipPath;
  return clip.startsWith('inset(')?parseFloat(clip.slice(6))||0:0;
}

function seamWorld(gaze,bar,measure){
  const canvas=$('#seamScenery'),ctx=canvas.getContext('2d');
  const toggle=$('#ambienceToggle'),modes=$('#ambience'),theme=$('#theme');
  const key='nx-mobile-ambience';
  let mode='stars',box,arc,frame=0,last=0,wave=-Infinity,hand=-Infinity,side=0;
  let drops=[],hits=[],stars=[],worldWidth=0;
  const choices=segmentedChoice(modes,value=>{
    mode=value;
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
    const name=modes.querySelector('[aria-checked=true]').textContent;
    toggle.querySelector('span').textContent=modes.hidden?name:'返回';
    toggle.setAttribute('aria-label',modes.hidden?'间隙氛围，'+name:'返回外观');
  }
  function expand(open){
    modes.hidden=!open;theme.hidden=open;
    toggle.setAttribute('aria-expanded',String(open));
    label();
  }
  label();
  toggle.onclick=()=>expand(modes.hidden);
  new MutationObserver(()=>expand(false)).observe($('#overlaySheet'),{attributeFilter:['hidden']});

  function world(){
    // Remap only on physical width/orientation changes, never on IME height,
    // window aspect, zoom, dialog or divider changes.
    const w=canvas.clientWidth,h=canvas.clientHeight;
    const dpr=Math.min(3,devicePixelRatio||1),pw=Math.round(w*dpr),ph=Math.round(h*dpr);
    if(canvas.width!==pw||canvas.height!==ph){
      canvas.width=pw;canvas.height=ph;
      ctx.setTransform(pw/w,0,0,ph/h,0,0);
    }
    if(w===worldWidth)return;
    worldWidth=w;
    let seed=218;
    const random=()=>((seed=(Math.imul(1664525,seed)+1013904223)>>>0)/4294967296);
    // Include both the narrow resting seam of a desktop frame and the
    // portion exposed by pulling beyond maximum zoom.
    const lanes=[
      [.035,.27],[.956,.34],[.076,.45],[.451,1.55],[.28,.572],[.776,.58],[.13,.598],
      [.948,.639],[.024,.667],[.69,.684],[.32,.709],[.088,.742],[.887,.79],
      [.07,1.716],[.97,.99],[.045,1.16],[.82,1.30],[.825,1.771],[.95,1.49],
      [.244,1.511],[.734,1.523],[.073,1.57],[.896,1.612],[.36,1.669],[.645,1.74],[.19,1.79]
    ];
    stars=lanes.map(([u,v],i)=>{
      const near=i%3===1;
      const x=w>h?w*(.32+i*.018):w*u,y=w>h?h*u:Math.min(w,h*.54)*v;
      return {x,y,near,r:near ? .92+.31*random() : .59+.32*random(),alpha:.64+.35*random()};
    });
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
  function rim(now){
    const matrix=new DOMMatrixReadOnly(getComputedStyle(gaze).transform);
    // In landscape local +x runs from the bottom of the screen to the top.
    const look=Math.max(-1,Math.min(1,box.wide?-matrix.m42/2:matrix.m41/4.5));
    const reach=Math.sin(Math.PI*Math.min(1,(now-hand)/600));
    const phase=Math.min(1,(now-wave)/1230);
    const focus=arc.length*(.5+.335*look*(1-reach)+.27*side*reach);
    const light=ctx.createLinearGradient(0,0,arc.width,0);
    for(let i=0;i<=64;i++){
      const s=arc.length*i/64;
      const base=.09+.67*Math.exp(-.5*((s-focus)/(70-12*reach))**2);
      const pulse=.74*Math.sin(Math.PI*phase)*Math.exp(-.5*((s+50-(arc.length+100)*phase)/33)**2);
      light.addColorStop(arc.point(s).x/arc.width,'rgba(184,214,255,'+Math.min(.98,base+pulse)+')');
    }
    ctx.strokeStyle=light;
    for(const [width,opacity] of [[18,.05],[10,.09],[5,.16],[3,.29],[1.6,1]]){
      ctx.lineWidth=width;ctx.globalAlpha=opacity;ctx.stroke(arc.edge);
    }
    ctx.globalAlpha=1;
  }
  function spawn(initial){
    const x=2+Math.random()*(arc.width-4),v=Math.random(),rain=mode==='rain';
    const y=initial?Math.random()*(box.top+arc.height(x)-1)-box.top:-box.top-2-12*Math.random();
    return {x,y,v,dx:rain?-17-14*v:-4+7*Math.random(),dy:rain?158+91*v:24+31*v,phase:Math.random()*6.28};
  }
  function weather(now,dt,sweep){
    const rain=mode==='rain',lifetime=rain?350:470;
    // The stage is opaque above this canvas. Keep an even density behind it
    // so newly exposed sky has particles immediately after a resize.
    const count=Math.min(460,Math.max(39,Math.ceil(arc.width*(box.top+.43*box.radius**2/arc.width)/(rain?550:430))));
    if(drops.length>count)drops.length=count;
    while(drops.length<count)drops.push(spawn(true));
    for(const [i,p] of drops.entries()){
      const dx=dt*(p.dx+(rain?0:8*Math.sin(now*.0019+p.phase))),dy=dt*p.dy+sweep;
      const hit=arc.contact(p.x,p.y,dx,dy);
      if(hit!==null){
        hits.push({s:arc.distance(hit),at:now});
        drops[i]=spawn(false);continue;
      }
      p.x+=dx;p.y+=dy;
      if(p.x<0||p.x>arc.width||p.y<-box.top-28){drops[i]=spawn(false);continue}
      const alpha=clearance(p.x,p.y);
      if(!alpha)continue;
      if(rain){
        const length=5+6*p.v,tail=p.x-length*p.dx/p.dy;
        const thread=ctx.createLinearGradient(p.x,p.y,tail,p.y-length);
        thread.addColorStop(0,'rgba(220,232,249,'+alpha*(.32+.4*p.v)+')');
        thread.addColorStop(1,'rgba(220,232,249,0)');
        ctx.strokeStyle=thread;ctx.lineWidth=.78;ctx.beginPath();
        ctx.moveTo(p.x,p.y);ctx.lineTo(tail,p.y-length);ctx.stroke();
      }else dot(p.x,p.y,.5+.63*p.v,alpha*(.41+.47*p.v));
    }
    hits=hits.filter(hit=>now-hit.at<lifetime);
    for(const hit of hits){
      const k=(now-hit.at)/lifetime;
      const slide=rain?17*k*Math.sin(arc.point(hit.s).angle):0;
      const {x,y,angle}=arc.point(hit.s+slide),alpha=clearance(x,y)*(1-k)**1.4;
      if(!alpha)continue;
      ctx.save();ctx.translate(x,y);ctx.rotate(angle);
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
    if(!frame&&!canvas.hidden)frame=requestAnimationFrame(paintSeam);
  }
  function paintSeam(){
    frame=0;
    // A weather frame may run before the pending layout callback during a
    // spring return or window swap. Sweep to the current lip before painting.
    if(box?.inset){measure();return}
    if(performance.now()-last<31){schedule();return}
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
      cancelAnimationFrame(frame);frame=last=0;
      wave=hand=-Infinity;drops=[];hits=[];
      if(!canvas.hidden){canvas.hidden=true;canvas.width=0}
      return;
    }
    if(canvas.hidden)canvas.hidden=false;
    world();
    const now=performance.now(),dt=last?Math.min(.1,(now-last)/1000):0;
    last=now;
    ctx.clearRect(0,0,worldWidth,canvas.clientHeight);
    const viewport=mode==='stars'&&ctx.getTransform();
    ctx.save();
    if(box.wide){ctx.translate(box.top,box.left);ctx.rotate(-Math.PI/2)}
    else ctx.translate(box.left,box.top);
    ctx.clip(arc.air);
    if(mode==='stars'){
      // Only the clip and eye mask belong to the moving sheet. Draw directly
      // in viewport space to avoid even subpixel transform round trips.
      ctx.save();ctx.setTransform(viewport);
      for(const star of stars){
        const x=box.wide?box.left-star.y:star.x-box.left;
        const y=(box.wide?star.x:star.y)-box.top;
        const alpha=star.alpha*clearance(x,y);
        if(star.near)haze(star.x,star.y,star.r*5,.22*alpha);
        dot(star.x,star.y,star.r,alpha);
      }
      ctx.restore();
    }else weather(now,dt,sweep);
    rim(now);
    ctx.restore();
    if(mode!=='stars'||now-wave<1230||now-hand<600||gaze.getAnimations().some(a=>a.playState==='running'))schedule();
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
          !reducedMotion.matches&&!document.hidden&&canvas.clientWidth===worldWidth&&
          canvas.height===Math.round(canvas.clientHeight*Math.min(3,devicePixelRatio||1)))return;
      let sweep=0;
      if(next&&(!box||box.width!==next.width||box.radius!==next.radius||box.wide!==next.wide)){
        arc=seamArc(next.width,next.radius);drops=[];hits=[];
      }else if(next)sweep=box.top-next.top;
      box=next;
      render(sweep);
    },
    wave(){
      const now=performance.now();
      if(!canvas.hidden&&now-wave>=1230){wave=now;schedule()}
    },
    reach(source){
      if(!canvas.hidden){side=source< -1?-1:1;hand=performance.now();schedule()}
    }
  };
}

function seamEyes(){
  const screen=$('#screen'),work=$('#work'),stage=$('#stage'),bar=$('#bar'),split=$('#split');
  const eyes=$('#seamEyes'),gaze=eyes.querySelector('.seam-eyes-gaze'),lids=eyes.querySelector('.seam-eyes-lids');
  const sky=seamWorld(gaze,bar,measure);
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
    if(!visible||reducedMotion.matches||dragging)return;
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
      if(!waiting&&available)sky.wave();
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
    if(detail)sky.wave();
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
    const next=available&&!eyes.classList.contains('picker-away');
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
  function measure(){
    cancelAnimationFrame(layoutFrame);
    layoutFrame=0;
    if(work.classList.contains('split-dragging')&&dragging)return;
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
    // The eyes follow the grip. Only the paper and the sky's collision
    // boundary move with the entrance clip, leaving the spawning edge fixed.
    const inset=wide?0:archInset(paperStyle);
    sky.layout(available&&radius>0?{
      wide,width:edgeLength,radius,inset,gap:gap+inset,centerX,centerY,
      left:wide?picture.bottom:paper.left,top:wide?paper.left:paper.top+inset
    }:null);
    if(available&&inset>0&&!sky.hidden)queueLayout();
    eyes.style.setProperty('--eyes-squeeze',dragging?.92:1);
    eyes.style.setProperty('--eyes-spread',dragging?1.02:1);
    show();
  }
  function queueLayout(){
    if(!layoutFrame)layoutFrame=requestAnimationFrame(measure);
  }
  const observer=window.ResizeObserver&&new ResizeObserver(measure);
  for(const node of [bar,stage,split,work,trackpad])observer?.observe(node);
  const layout=new MutationObserver(queueLayout);
  layout.observe(screen,{attributeFilter:['class','hidden']});
  layout.observe(work,{attributeFilter:['class']});
  bar.addEventListener('seamlayout',queueLayout);
  bar.addEventListener('seamoffset',e=>sky.offset(e.detail));
  const expressions=new MutationObserver(reflectExpression);
  for(const node of [home,trackpad,focus,hint,card])expressions.observe(node,{attributeFilter:['class','hidden']});
  addEventListener('resize',queueLayout);
  document.addEventListener('fullscreenchange',queueLayout);
  document.addEventListener('visibilitychange',measure);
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

  let departure;
  function restore(){
    clearTimeout(departure);eyes.classList.remove('picker-away');
    watching=false;
    eyes.classList.remove('is-glancing');
    resetGaze();show();
  }
  reducedMotion.addEventListener('change',()=>{
    stopBlink();resetGaze();stopShy();tap=null;asleep=false;
    if(reducedMotion.matches&&watching)restore();
    reflectExpression();blinkLater();scheduleSleep();measure();
  });
  return {
    departPicker(x,y){
      stopShy();stopBlink();resetGaze();tap=null;activity();
      watching=true;show();
      if(!visible)return 0;
      aim(x,y);eyes.classList.add('is-glancing');
      clearTimeout(departure);
      departure=setTimeout(()=>{eyes.classList.add('picker-away');show()},70);
      return 160;
    },
    depart(animate,key,source,contact,release,lag){
      stopShy();stopBlink();resetGaze();tap=null;activity();
      watching=true;show();
      if(!visible)return;
      sky.reach(source);
      eyes.classList.add('is-glancing');
      const glance=(time,x,y)=>key(time,`translate(${clamp(x/28,wide?2:4.5)}px,${y}px)`);
      animate(gaze,[glance(0,0,0),glance(64,source*.6,lag?2.8:1.5),glance(180+lag,contact,2),
        glance(360+lag,release,1.6),glance(414+lag,release*.65,-1.6),glance(460+lag,0,-2),
        glance(475+lag,0,-1.8),glance(600,0,0)]);
    },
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
    for(const animation of s?.animations||[])animation.cancel();
    if(s)s.animations=[];
    cancelAnimationFrame(s?.seamFrame);
    layer.hidden=true;
    delete layer.dataset.origin;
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
  function cancel(keepPicture=false){
    session?.cue?.cancel();
    removeArtwork(session,true);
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
    reveal=plane.animate([{opacity:0},{opacity:1}],
      {duration:280,easing:'cubic-bezier(.22,.7,.18,1)'});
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
    s.cue?.cancel();
    close();
    if(s.ready){s.layout?.();s.layout=s.preview=null}
    showPicture(s);
  }
  tray.addEventListener('sheetclose',()=>{
    if(!session||session.released)return;
    const id=session.previous;
    cancel(true);
    session={id,released:true,animations:[]};
    restoreTarget(id);
  });
  reducedMotion.addEventListener('change',()=>{
    if(!reducedMotion.matches||!session)return;
    if(session.hand){session.hand=false;removeArtwork(session,true)}
    release(session);
    if(session.revealed)clearReveal();
  });
  function animateSeamGlow(s,sweep,seamY,delay,flight){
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
        if(entered===null&&time>=680&&time<900&&symbol.getBoundingClientRect().top<=seamY)entered=time;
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
  function playPicker(s,badge,app,previous){
    const box=$('#screen').getBoundingClientRect(),frame=stage.getBoundingClientRect();
    const sheet=tray.getBoundingClientRect();
    const ox=box.left,oy=box.top,ax=app.left-ox,ay=app.top-oy;
    const seam=sheet.top-oy;
    if(!app.width||!frame.width||ay-seam<20||box.width<200){
      if(previous)eyes.arrive(true);
      release(s);
      return;
    }
    s.hand=true;
    s.watchingHand=true;
    const delay=eyes.departPicker(app.left+app.width/2,app.top+app.height/2);
    const size=previous?.width||.77*Math.max(72,Math.min(106,app.width*1.6));
    const height=size*148/152;
    Object.assign(hand.style,{width:size+'px',left:-size/2+'px',top:-height+'px'});
    layer.style.setProperty('--wrist-seam',seam+'px');
    const paper=getComputedStyle(tray);
    shadow.style.clipPath=`inset(${seam}px ${Math.max(0,box.right-sheet.right)}px ${Math.max(0,box.bottom-sheet.bottom)}px ${Math.max(0,sheet.left-ox)}px round ${paper.borderTopLeftRadius} ${paper.borderTopRightRadius} 0 0)`;
    Object.assign(shadowHand.style,{width:size+'px',left:(-size/2+2.1)+'px',top:(-height+4.1)+'px'});
    const slitWidth=size*.85;
    Object.assign(slit.style,{width:slitWidth+'px',left:-slitWidth/2+'px'});
    slit.removeAttribute('hidden');
    shadow.hidden=false;
    const clone=badge.cloneNode(true);
    const badgeStyle=getComputedStyle(badge);
    Object.assign(clone.style,{transform:'none',fontSize:badgeStyle.fontSize,borderRadius:badgeStyle.borderRadius});
    const pixels=badge.querySelector('canvas');
    if(pixels)clone.querySelector('canvas').getContext('2d').drawImage(pixels,0,0);
    symbol.replaceChildren(clone);
    Object.assign(symbol.style,{width:app.width+'px',height:app.height+'px',left:-app.width/2+'px',top:'-8px'});
    if(badge.parentElement){
      s.sourceButton=badge.parentElement;
      tray.dataset.switchSource=s.sourceButton.dataset.artworkKey;
      s.sourceButton.classList.add('switch-source');
    }
    layer.hidden=false;

    const cx=box.width/2,attach=ax+app.width/2,grip=ay+8;
    const side=Math.min(106,box.width*.245);
    const tuck=seam-5,feel=Math.min(ay-1,seam+height*1.19),detach=.775;
    const swingX=attach+Math.min(24,app.width*.32),swingY=Math.min(seam-11,frame.bottom-oy-5);
    const raisedSeam=Math.max(0,swingY-49);
    const landX=frame.left-ox+frame.width*.53;
    const landY=frame.top-oy+frame.height*.50-app.height/2+8;
    const glide='cubic-bezier(.32,0,.2,1)',whip='cubic-bezier(.22,.71,.48,1)';
    const pose=(offset,x,y,tilt,opacity=1,easing=glide)=>({offset,opacity,easing,
      transform:`translate3d(${x}px,${y}px,0) rotate(${tilt}deg)`});
    const stretch=(frame,x,y)=>({...frame,transform:`${frame.transform} scale(${x},${y})`});
    const first=previous?{offset:0,easing:glide,transform:previous.transform,opacity:previous.opacity}:pose(0,cx,tuck,0,0);
    // Both elements rotate around the same finger-to-icon contact point.
    const contact=pose(.61,attach,grip,0);
    const charge=pose(.663,attach,grip+14,-10);
    const throwStart={...charge,offset:.68,easing:whip};
    const crossing=pose(detach,swingX,swingY,8,1,whip);
    const flight=1360,options={duration:flight,delay,fill:'both'};
    const handFrames=[
      first,pose(.14,cx,seam+38,0),
      pose(.245,cx-side,feel-7,0),pose(.27,cx-side,feel,0),pose(.34,cx-side,feel,0),
      pose(.445,cx+side,feel-7,0),pose(.47,cx+side,feel,0),pose(.54,cx+side,feel,0),
      contact,stretch(charge,1.055,.95),stretch(throwStart,1.055,.95),stretch(crossing,.965,1.05),
      pose(.85,swingX+8,raisedSeam-6,-7,0),pose(1,cx,tuck,0,0)
    ];
    const sweep=hand.animate(handFrames,options);
    // Animate the forearm's intersection with the seam on the same timeline as the hand.
    const seamTrack=slit.animate(handFrames.map(({offset,easing,transform})=>{
      const {m41,m42,m21,m22}=new DOMMatrix(transform);
      return {offset,easing,translate:`${m41+(seam-m42)*m21/m22}px`};
    }),options);
    // Use the same compositor timeline for the paper shadow, so it cannot lag behind the hand.
    const shade=shadowHand.animate(handFrames,options);
    const shadeContact=shadowInk.animate([
      {offset:0,opacity:0},{offset:.067,opacity:0,easing:'ease-out'},{offset:.155,opacity:1},
      {offset:.675,opacity:1,easing:'ease-in'},{offset:.701,opacity:0},{offset:1,opacity:0}
    ],options);
    const toss=symbol.animate([
      pose(0,attach,grip,0,0),pose(.607,attach,grip,0,0),contact,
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
      {offset:.61,'--switch-source-opacity':0},{offset:1,'--switch-source-opacity':0}
    ],options);
    const cue=layer.animate([{opacity:1},{opacity:1}],{duration:flight*detach,delay:options.delay});
    s.cue=cue;
    s.animations.push(sweep,seamTrack,shade,shadeContact,toss,edge,source);
    animateSeamGlow(s,sweep,box.top+seam,options.delay,flight);
    cue.finished.then(()=>{s.thrown=true;release(s)},()=>{});
    sweep.finished.then(()=>{
      if(session===s){
        s.hand=false;
        removeArtwork(s);
      }
    },()=>{});
  }
  function play(id,badge,previousTarget,dockIcon,origin,app){
    const picker=origin==='picker';
    const previous=picker&&layer.dataset.origin==='picker'&&!layer.hidden?{
      transform:getComputedStyle(hand).transform,opacity:getComputedStyle(hand).opacity,
      width:parseFloat(hand.style.width)
    }:null;
    const previousWindow=session&&!session.released?session.previous:previousTarget;
    cancel(true);
    freeze();
    const s=session={id,previous:previousWindow,animations:[],released:false,ready:false};
    if(reducedMotion.matches||!badge||!app?.width||(picker&&!tray.classList.contains('is-shown'))){
      release(s);
      return;
    }
    const box=$('#screen').getBoundingClientRect(),frame=stage.getBoundingClientRect();
    layer.dataset.origin=origin;
    for(const node of [hand,shadowHand])node.setAttribute('viewBox',picker?'0 0 152 148':'0 0 100 100');
    shadowHand.querySelector('use').setAttribute('href',picker?'#pickerHandArt':'#switchHandArt');
    if(picker)return playPicker(s,badge,app,previous);
    const pupils=eyeLayer.getBoundingClientRect();
    const ox=box.left,oy=box.top;
    const center=pupils.width?pupils.left+pupils.width/2-ox:box.width/2;
    const seam=pupils.width?pupils.bottom-oy:frame.bottom-oy;
    const iconX=app.left+app.width/2-ox,iconY=app.top+8-oy;
    const handoff=origin==='notification'&&iconX>=center-1;
    const airborne=!!dockIcon||handoff;
    const size=Math.min(36,center*.24);
    const shoulder=center-52;
    const art=hand.querySelector('#switchHandArt');
    art.setAttribute('transform','translate(100 0) scale(-1 1)');
    if(!app.width||!frame.width||size<32||seam<=0||seam+size*1.6>box.height){
      release(s);return;
    }
    s.hand=true;
    s.watchingHand=true;
    layer.style.setProperty('--wrist-seam',seam+'px');
    const locate=(node,dx,dy)=>Object.assign(node.style,{width:size+'px',
      left:(shoulder-size/2+dx)+'px',top:(seam-size+dy)+'px'});
    locate(hand,0,0);
    locate(shadowHand,1.4,3);
    shadow.style.clipPath=`inset(${seam}px 0 0)`;
    const slitWidth=size*1.09;
    Object.assign(slit.style,{width:slitWidth+'px',left:(shoulder-slitWidth/2)+'px'});
    slit.removeAttribute('hidden');
    shadow.hidden=false;

    const clone=dockIcon||badge.cloneNode(true),badgeStyle=getComputedStyle(badge);
    Object.assign(clone.style,{transform:'none',fontSize:badgeStyle.fontSize,borderRadius:badgeStyle.borderRadius});
    const pixels=badge.querySelector('canvas');
    if(!dockIcon&&pixels)clone.querySelector('canvas').getContext('2d').drawImage(pixels,0,0);
    symbol.replaceChildren(clone);
    Object.assign(symbol.style,{width:app.width+'px',height:app.height+'px',left:(shoulder-app.width/2)+'px',top:(seam-8)+'px'});
    layer.hidden=false;

    const duration=600,options={duration,fill:'both'};
    const smooth='cubic-bezier(.37,0,.28,1)';
    // Dock and right-side icons move first. Unfold after 120ms and catch
    // at the same point, keeping the arm clear of the eyes.
    const lag=airborne?36:0,contact=180+lag;
    const beat=ms=>!airborne||ms===duration?ms:ms<180?120+ms*96/180:ms+lag;
    const track=knots=>!airborne?knots:[[0,knots[0][1]],...knots.map(([ms,...rest])=>[beat(ms),...rest])];
    const at=ms=>beat(ms)/duration;
    function animate(node,frames){
      const animation=node.animate(frames,options);
      s.animations.push(animation);
      return animation;
    }
    const key=(ms,transform,opacity=1,easing=smooth)=>({offset:ms/duration,transform,opacity,easing});
    // Left-side notifications keep their original in-place pickup.
    const reachX=airborne?-32:iconX-shoulder;
    const reachY=airborne?size:iconY-seam-2;
    const radius=Math.hypot(reachX,reachY);
    const angle=-Math.atan2(reachX,reachY)*180/Math.PI;
    // Each knot is [time, value, velocity per ms]. Matching the outgoing
    // and incoming tangents lets the wrist lead the quicker final tuck.
    const detach=beat(372),flight=132,tucked=372+126;
    const full=radius+2,flick=-18,rate=(flick-angle)/174;
    const turn=track([[0,angle*.78],[180,angle],[222,angle+21*rate,rate],
      [354,flick-21*rate,rate],[396,flick],[tucked,-9],[duration,-9]]);
    const reach=track([[0,0],[180,radius],[216,full],[390,full*.49,-full*.00175],[tucked,0],[duration,0]]);
    const grip=track([[0,1],[180,1],[216,.95],[240,1.02],[300,1],[372,1],[444,.94],[duration,.94]]);
    const blend='cubic-bezier(.333333,0,.666667,1)';
    const motion=[];
    function channel(name,values,unit=''){
      for(const [i,[ms,value,v=0]] of values.entries()){
        const [end,next,w=0]=values[i+1]||[];
        const factor=(v||w)?(end-ms)/(3*(next-value)):0;
        // Linear time controls turn the Hermite velocities into Bézier slopes.
        const easing=factor?`cubic-bezier(.333333,${v*factor},.666667,${1-w*factor})`:blend;
        motion.push({offset:ms/duration,easing,[name]:value+unit});
      }
    }
    channel('--swing-angle',turn,'deg');
    channel('--swing-reach',reach,'px');
    channel('--swing-scale',grip);
    channel('opacity',track([[0,0],[26,0],[80,1],[414,1],[tucked,0],[duration,0]]));
    motion.sort((a,b)=>a.offset-b.offset);
    const sweep=animate(hand,motion);
    animate(shadowHand,motion);
    animate(wrist,[{offset:at(402),'--wrist-fade':'0px',easing:blend},
      {offset:at(468),'--wrist-fade':'10px'},{'--wrist-fade':'10px'}]);
    animate(shadowInk,[{opacity:0},{offset:at(48),opacity:0},{offset:at(168),opacity:.85},
      {offset:at(228),opacity:1},{offset:at(372),opacity:.35},{offset:at(486),opacity:0},{opacity:0}]);
    const fingers=art.querySelector('path');
    const shape=d=>`path("${d.replace(/\s+/g,' ')}")`;
    const open=shape(fingers.getAttribute('d')),pinch=shape(fingers.dataset.grip),spread=shape(fingers.dataset.release);
    animate(fingers,[{d:open},{offset:at(147),d:open,easing:smooth},{offset:at(216),d:pinch},
      {offset:at(318),d:pinch,easing:blend},{offset:detach/duration,d:spread,easing:blend},
      {offset:at(468),d:open},{d:open}]);
    animate(slit,[key(0,'scaleX(0)',0),key(beat(30),'scaleX(0)',0),
      key(beat(96),'scaleX(1)',.96),key(beat(220),'scaleX(.92)',.84),
      key(beat(310),'scaleX(1.12)'),key(beat(480),'scaleX(.98)',.85),key(duration,'scaleX(0)',0)]);

    const landX=frame.left-ox+frame.width/2,landY=frame.top-oy+frame.height/2-(app.height/2-8)*.56;
    // Use the very same polar curve for the icon's contact point. Keep the
    // fingers in front throughout so the departing icon never unmasks a palm.
    function sample(track,ms){
      const i=track.findIndex(([end])=>ms<=end);
      if(i===0)return track[0][1];
      const [start,a,v=0]=track[i-1],[end,b,w=0]=track[i],t=(ms-start)/(end-start);
      return a+(b-a)*t*t*(3-2*t)+(end-start)*t*(1-t)*(v*(1-t)-w*t);
    }
    const tip=ms=>{
      const a=sample(turn,ms)*Math.PI/180,r=sample(reach,ms);
      return [shoulder-r*Math.sin(a),seam+r*Math.cos(a)];
    };
    const [catchX,catchY]=tip(contact),[startX,startY]=tip(detach);
    const tilt=[[contact,-2],[beat(216),-7],[detach,4]];
    const pose=(ms,x,y,angle,scale=1,opacity=1)=>key(ms,
      `translate(${x-shoulder}px,${y-seam}px) rotate(${angle}deg) scale(${scale})`,opacity,'linear');
    const toss=[];
    if(dockIcon){
      const startY=iconY+.15*(app.height/2-8);
      for(let i=0;i<36;i++){
        const t=i/36,u=1-(1-t)**2.2,arc=4*u*(1-u);
        toss.push(pose(t*contact,iconX+(catchX-iconX)*u-24*arc,
          startY+(catchY-startY)*u,-2*u-6*arc,.85+.19*u));
      }
      // A longer incoming title can extend beneath the old launch point.
      animate($('#cTargetName'),[key(0,'none',0),key(100,'none'),key(duration,'none')]);
      animate($('#activeIcon'),[key(0,'scale(.85)',0),key(68,'scale(.85)',0),
        key(contact,'scale(1)'),key(duration,'scale(1)')]);
    }else{
      // Ease into contact at zero speed, with enough clearance below the slit.
      const lift=handoff?Math.max(0,Math.min(20,Math.min(iconY,catchY)-seam-12)):1;
      const steps=handoff?36:18;
      for(let i=0;i<steps;i++){
        const t=i/steps,u=t*t*(3-2*t);
        toss.push(pose(t*contact,iconX+(catchX-iconX)*u,
          iconY+(catchY-iconY)*u-4*lift*u*(1-u),-2*u));
      }
    }
    for(let ms=contact;ms<=detach;ms+=12){
      const scale=sample(grip,ms)+(dockIcon?.04*Math.max(0,1-(ms-contact)/36):0);
      toss.push(pose(ms,...tip(ms),sample(tilt,ms),scale));
    }
    // Match the fingertip velocity at release, then bend towards the window
    // centre only after the icon has cleared the eyes.
    const [prevX,prevY]=tip(detach-1);
    for(let i=1;i<=16;i++){
      const t=i/16,u=1-t,k=t*t*(3-2*t);
      const x=startX+(startX-prevX)*flight*t*u*u+(landX-startX)*t*t*t*(4-3*t);
      const y=startY+(startY-prevY)*flight*t*u*u+(landY-startY)*k;
      toss.push(pose(detach+flight*t,x,y,4*(1-k),1-.44*k,Math.min(1,u*3)));
    }
    toss.push(pose(duration,landX,landY,0,.56,0));
    animate(symbol,toss);
    eyes.depart(animate,key,iconX-center,catchX-center,startX-center,lag);
    animate($('#seamMouth path'),expressionFrames('smile',.44+lag/duration));
    s.cue=layer.animate([{opacity:1},{opacity:1}],{duration:420+lag});
    s.cue.finished.then(()=>{s.thrown=true;release(s)},()=>{});
    sweep.finished.then(()=>{
      if(session===s){
        s.hand=false;
        removeArtwork(s);
      }
    },()=>{});
  }

  // A second choice can still replace a pending target. Leave its sheet open
  // until selection or dismissal so a pointerdown cannot swallow that click.
  $('#screen').addEventListener('pointerdown',()=>{
    if(!session?.hand)return;
    session.hand=false;
    removeArtwork(session,true);
    if(!tray.classList.contains('is-shown'))release(session);
  },{capture:true,passive:true});
  addEventListener('resize',()=>{
    if(!session?.hand)return;
    session.hand=false;removeArtwork(session,true);release(session);
  });
  return {play,cancel,get holding(){return !frozen.hidden},get blocking(){return !!session&&!session.revealed},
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
function createWheel(wheel,track,slides,initial,settle){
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
    cancelAnimationFrame(frame);frame=0;v=0;last=0;
    x=target=index(target);draw();
    settle(target);
  }
  function tick(now){
    frame=0;
    if(drag){x=drag.position;draw();return}
    const dt=Math.max(0,(now-last)/1000),y=x-target,b=v+28*y,q=Math.exp(-28*dt);
    x=target+(y+b*dt)*q;v=(v-28*b*dt)*q;last=now;
    if(Math.abs(x-target)*step<.2&&Math.abs(v)*step<4)return finish();
    draw();frame=requestAnimationFrame(tick);
  }
  function snap(n,speed=0){
    target=loop?n:index(n);v=speed;
    if(reducedMotion.matches||document.hidden||Math.abs(x-target)<.001&&!v)return finish();
    last=performance.now();
    if(!frame)frame=requestAnimationFrame(tick);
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
    cancelAnimationFrame(frame);frame=0;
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
    if(drag?.locked&&!frame)frame=requestAnimationFrame(tick);
  },{signal});
  window.addEventListener('pointerup',e=>{
    if(drag?.id!==e.pointerId)return;
    if(drag.locked)sample(e);
    const d=drag;drag=null;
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
  for(const event of ['blur','orientationchange'])window.addEventListener(event,cancel,{signal});
  document.addEventListener('visibilitychange',cancel,{signal});
  const observer=new ResizeObserver(()=>{
    const width=slides[0].getBoundingClientRect().width;
    if(width&&width!==step){step=width;center=(wheel.clientWidth-step)/2;cancel();draw()}
  });
  observer.observe(wheel);
  slides.forEach(s=>s.style.visibility='hidden');draw();
  return {scrollTo,scrollPrev:()=>scrollTo(target-1),scrollNext:()=>scrollTo(target+1),
    selectedScrollSnap:()=>index(target),get busy(){return !!(drag||frame)},
    destroy(){events.abort();observer.disconnect();cancelAnimationFrame(frame);track.style.transform=''}};
}

export function directory(select,command){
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
      tray.append(searchDock,controls,state,list);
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
    carousel=createWheel(wheel,track,slides,initial,index=>{
      if(queued){
        const fresh=queued;queued=null;focusedKey=apps[index].key;
        update(...fresh);
        if(!slides[index].isConnected)return;
      }
      if(slides[index].getAttribute('aria-pressed')!=='true')focusGroup(index,true);
      publish();scheduleArt();
    });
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
  return {clear,film,showSearch,identity,receive,update,bind(next){
    if(session?.csrf!==next.csrf||session?.hostName!==next.hostName){clear();symbols.clear();native.clear();failed.clear();cancelArt();queued=null;rows=[]}
    session={hostName:next.hostName,csrf:next.csrf};
  }};
  function update(items,selected,fallbackTitle=''){
    if(pull&&!items.some(w=>artKey(w)===pull.key))cancelArt();
    if(carousel?.busy){
      if(selected===current&&rows.every(r=>items.some(w=>w.id===r.id&&w.control!==false))){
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
