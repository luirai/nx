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

export function motion(node,frames,duration,ease='--ease-standard'){
  feedback.get(node)?.cancel();
  if(reducedMotion?.matches)return;
  const tokens=getComputedStyle(document.documentElement);
  const animation=node.animate(frames,{
    duration:parseFloat(tokens.getPropertyValue(duration)),
    easing:tokens.getPropertyValue(ease).trim(),
  });
  feedback.set(node,animation);
  const clear=()=>{if(feedback.get(node)===animation)feedback.delete(node)};
  animation.finished.then(clear,clear);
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

// The ornament never owns pointer capture. viewport.js handles all real input.
function metalPad(canvas){
  const c=canvas.getContext('2d');
  if(!c||!window.Path2D||!window.ResizeObserver){canvas.hidden=true;return}
  const track=canvas.parentElement,work=document.getElementById('work'),talk=document.getElementById('talkBar');
  const marks=document.createElementNS('http://www.w3.org/2000/svg','svg');
  marks.setAttribute('aria-hidden','true');
  marks.setAttribute('viewBox','-108 -72 216 144');
  const ticks=document.createElementNS(marks.namespaceURI,'path');
  ticks.setAttribute('d','M-105 -65h8m-4 -4v8M97 -65h8m-4 -4v8M-105 65h8m-4 -4v8M97 65h8m-4 -4v8');
  ticks.setAttribute('stroke','currentColor');
  ticks.setAttribute('opacity','.26');
  marks.append(ticks);
  marks.style.cssText='position:absolute;pointer-events:none;inset:0;margin:auto';
  canvas.before(marks);

  let quiet=reducedMotion?.matches,dark,voice,cancel;
  let w=0,h=0,d=1,scale=1,t=0,prev=0,sound=0,timer,frame=0;
  let contact,returning;

  // A rounded, milled arrow. Coordinates are in its unrotated object space.
  const outline=[[0,-73],[45,19],[12,11],[12,58],[-12,58],[-12,11],[-45,19]];
  function section(inset) {
    const path=new Path2D();
    const points=outline.map(([x,y],i)=>{
      const dir=([a,b])=>{const n=Math.hypot(a-x,b-y);return [(a-x)/n,(b-y)/n]};
      const [u,v]=dir(outline[(i+6)%7]),[a,b]=dir(outline[(i+1)%7]);
      const k=-inset/(u*b-v*a);
      return [x+k*(a+u), y+k*(b+v),u,v,a,b];
    });
    points.forEach(([x,y,u,v,a,b],i)=>{
      const r=(i===0?13:i===2||i===5?4:7)-inset*(i===2||i===5?-.85:.64);
      path.lineTo(x+u*r,y+v*r);
      path.quadraticCurveTo(x,y,x+a*r,y+b*r);
    });
    path.closePath();
    return path;
  }
  const rim=section(0),bevel=section(1.25),face=section(3.15);
  const silver=[
   [0,'#fafbfb'],[.13,'#caced2'],[.31,'#f2f4f4'],[.425,'white'],
   [.56,'#d5d8d9'],[.73,'#797f81'],[.775,'#aeb3b5'],[.96,'#f6f6f5'],[1,'#cdd0d1']];
  const steel=[
   [0,'#383d40'],[.08,'#c0c8ca'],[.17,'#fff'],[.25,'#666b70'],
   [.38,'#e6e8e9'],[.42,'white'],[.48,'#7f8689'],[.5,'#3e4245'],
   [.55,'#939899'],[.61,'white'],[.72,'#c6c8c7'],[.86,'#606569'],[.94,'white'],[1,'#363b3d']];
  const shine=[
   [0,'#f8fafa'],[.12,'#676d70'],[.18,'white'],[.28,'#bbc0c0'],[.315,'#505557'],
   [.39,'#f5f8f8'],[.48,'#818686'],[.61,'#fdfdfd'],[.65,'#959a9c'],[.75,'#f5f8fa'],
   [.89,'#777e80'],[.92,'#c9cdce'],[1,'#f8fafa']];
  function lit(gradient,stops){
    for(const [k,c] of stops)gradient.addColorStop(k,c);
    return gradient;
  }
  function arrow(bob) {
    const lift=1+.19*bob;
    const yaw=-.762+.035*bob;
    const pitch=.42+.06*bob;
    const roll=-.22+.08*Math.cos(t*1.32);
    const cs=Math.cos(yaw),sn=Math.sin(yaw);
    const cp=Math.cos(pitch),sp=Math.sin(pitch),cr=Math.cos(roll),sr=Math.sin(roll);
    const mx=roll*32, my=pitch*18-5;
    c.save();
    c.translate(w/2,h/2-3*lift);
    c.scale(scale*(1-.5*sound),scale*(1-.5*sound));
    c.transform(cr*cs,cp*sn+sp*sr*cs,-cr*sn,cp*cs-sp*sr*sn,0,0);
    const depth=(z)=>c.translate(z*(-sr*cs+sp*sn),z*(sr*sn+sp*cs));
    const fill=(p,color)=>{c.fillStyle=color;c.fill(p)};
    const stroke=(p,color,width)=>{c.strokeStyle=color;c.lineWidth=width;c.stroke(p)};
    c.save();
    // Soft key light, with a tighter contact shadow on touchdown.
    for(const [offset,blur,opacity] of [[21,21,.17],[10,7,.13]]) {
      c.shadowBlur=(blur*(.38+.62*lift)+2)*d*scale;
      c.shadowColor='rgba(27,31,33,'+(opacity)+')';
      c.shadowOffsetY=(offset*lift+7)*d*scale;
      c.shadowOffsetX=(4*lift+1)*d*scale;
      fill(rim,'#555');
    }
    c.restore();
    const side=lit(c.createLinearGradient(-46+mx*.36,-13,47+mx*.36,2),steel);
    const edge=lit(c.createConicGradient?.(.4+roll*.54,0,-3)??c.createLinearGradient(-40,-25,35,45),shine);
    const inner=lit(c.createConicGradient?.(2.5+roll,0,0)??c.createLinearGradient(-25,35,40,-25),shine);
    const plate=lit(c.createLinearGradient(-64+mx,-31+my,46+mx,10+my),silver);
    depth(13.5);
    stroke(rim,'#777d80',.9);
    for(let i=0;i<9;i++){
      fill(rim,side);
      depth(-1.5);
    }
    fill(rim,edge);
    stroke(rim,'rgba(59,64,68,.27)',.8);
    fill(bevel,inner);
    stroke(bevel,'rgba(255,255,255,.83)',.8);
    fill(face,plate);
    stroke(face,'rgba(255,255,255,.88)',1.1);
    c.restore();
  }
  function waveform(scale) {
    c.save();
    c.globalAlpha=sound*sound;
    c.translate(w/2,h/2);
    c.scale(scale*(.42+.58*sound),scale*sound);
    c.strokeStyle=cancel?'#cd513b':dark?'#e1e6e9':'#383e42';
    c.lineCap='round';c.lineWidth=3;
    for(let i=-17;i<=17;i++){
      const amp=Math.cos(i*.09)**2;
      const a=(1+Math.sin(t*9-i*.75)*.5+Math.cos(t*14+i*1.08)*.45);
      const bar=cancel ? .5 : 1+(quiet?12+9*Math.sin(i*2):a*17)*amp;
      c.beginPath();c.moveTo(i*6,-bar);c.lineTo(i*6,bar);c.stroke();
    }
    c.restore();
  }

  // Cap idle work and never rasterize the metal while the user scrolls or drags.
  function paused(){
    return document.hidden||work.inert||!w||!h||contact||track.hasAttribute('data-edge-scroll');
  }
  function paint(now){
    frame=0;
    if(paused())return;
    const dt=prev?Math.min(.07,(now-prev)/1000):0;
    prev=now;
    t=quiet?0:t+dt;
    sound=quiet?+voice:Math.max(0,Math.min(1,sound+(voice?1:-1)*dt*6));
    c.clearRect(0,0,w,h);
    if(sound<1){
      arrow(Math.sin(t*1.67));
      if(sound>0){
        c.save();
        c.globalCompositeOperation='destination-out';
        c.globalAlpha=sound;
        c.fillRect(0,0,w,h);
        c.restore();
      }
    }
    if(sound>0)waveform(scale);
    if(!quiet)timer=setTimeout(queue,sound||voice?24:50);
  }
  function queue(){
    clearTimeout(timer);
    if(paused()){
      cancelAnimationFrame(frame);frame=prev=0;
    }else if(!frame)frame=requestAnimationFrame(paint);
  }
  function sync(){
    quiet=reducedMotion?.matches;
    dark=document.documentElement.dataset.appearance==='dark';
    cancel=talk.dataset.state==='cancel';
    voice=cancel||talk.dataset.state==='listening';
    if(document.hidden||work.inert||quiet)release(false);
    queue();
  }
  // Reuse the last painted bitmap during gestures. Changes to the visual never
  // wait for a network acknowledgement or perform layout reads on pointermove.
  function follow(event){
    if(contact?.id!==event.pointerId)return;
    const x=Math.max(-1,Math.min(1,2*(event.clientX-contact.left)/w-1));
    const y=Math.max(-1,Math.min(1,2*(event.clientY-contact.top)/h-1));
    const dx=x*Math.min(w*.265,Math.max(0,w/2-60*scale));
    const dy=y*Math.min(h*.24,Math.max(0,h/2-60*scale));
    canvas.style.transform='translate3d('+dx+'px,'+dy+'px,0) rotate('+x*8+'deg) scale(.915,'+(.955-y*.07)+')';
  }
  function release(bounce){
    if(!bounce)returning?.cancel();
    if(!contact)return;
    const from=canvas.style.transform;
    canvas.style.transform='';
    contact=null;
    if(bounce&&!quiet&&from){
      returning=canvas.animate([{transform:from},{transform:'translate3d(0,0,0) rotate(0deg) scale(1,1)'}],
        {duration:360,easing:'cubic-bezier(.18,.88,.25,1.21)'});
    }
    queue();
  }
  track.addEventListener('pointerdown',e=>{
    if(contact){release(true);return}
    if(!e.isPrimary||e.button!==0||quiet||paused()||!track.hasPointerCapture(e.pointerId))return;
    const {left,top}=track.getBoundingClientRect();
    returning?.cancel();
    contact={id:e.pointerId,left,top};
    queue();follow(e);
  });
  track.addEventListener('pointermove',follow,{passive:true});
  for(const name of ['pointerup','pointercancel','lostpointercapture']){
    track.addEventListener(name,e=>{if(contact?.id===e.pointerId)release(name==='pointerup')});
  }
  addEventListener('blur',()=>release(false));
  document.addEventListener('visibilitychange',sync);
  reducedMotion?.addEventListener('change',sync);
  const changes=new MutationObserver(sync);
  changes.observe(work,{attributeFilter:['inert']});
  changes.observe(track,{attributeFilter:['data-edge-scroll']});
  changes.observe(talk,{attributeFilter:['data-state']});
  changes.observe(document.documentElement,{attributeFilter:['data-appearance']});
  new ResizeObserver(([entry])=>{
    ({width:w,height:h}=entry.contentRect);
    d=Math.min(2,devicePixelRatio||1);
    scale=Math.min(1.08,w/298,h/176);
    marks.setAttribute('width',216*scale);
    marks.setAttribute('height',144*scale);
    canvas.width=Math.round(d*w);canvas.height=Math.round(d*h);
    c.setTransform(d,0,0,d,0,0);
    release(false);sync();
  }).observe(canvas);
}

export function surface(){
  const $=id=>document.getElementById(id);
  const page=$('screen');
  metalPad($('nxCloud'));
  const fullscreen=()=>document.fullscreenElement===page||page.classList.contains('immersive');
  // Mirror only the two in-page layers in history. A normal page has
  // no guard entry. Never traverse history that belongs to another page.
  let depth=0,cleanup,exiting=false;
  function layers(){
    cancelAnimationFrame(cleanup);
    if(!fullscreen())exiting=false;
    if(exiting)return;
    const next=fullscreen()?(page.classList.contains('choosing')?2:1):0;
    // A concurrent browser Back may already be traversing the history.
    // Retire only one owned entry, then reconcile at the next popstate.
    if(next<depth){
      cleanup=requestAnimationFrame(()=>{
        if(history.state?.nxLayer===depth)history.back();
      });
    }
    while(depth<next)history.pushState({nxLayer:++depth},'');
  }
  addEventListener('popstate',()=>{
    const next=history.state?.nxLayer||0;
    if(next>=depth)return;
    cancelAnimationFrame(cleanup);
    depth=next;
    // An automatic fullscreen exit can already have opened a new, non-fullscreen picker.
    if(fullscreen()&&page.classList.contains('choosing'))$('pick').click();
    if(!depth){
      page.classList.remove('immersive');
      if(document.fullscreenElement===page){
        // Until fullscreenchange the browser still reports :fullscreen.
        exiting=true;
        document.exitFullscreen().catch(()=>{exiting=false;layers()});
      }
    }
    layers();
  });
  let fullMode;
  function syncFullscreen(){
    layers();
    const next=fullscreen();
    if(fullMode===next)return;
    if(fullMode!==undefined)
      motion(next?$('bar'):document.querySelector('.c-top'),[{opacity:.65},{opacity:1}],'--dur-ui','--ease-spring');
    fullMode=next;
    const full=$('full');
    full.setAttribute('aria-label',next?'退出全屏':'全屏');
    full.replaceChildren(icon(next?'shrink':'full'));
  }
  document.addEventListener('fullscreenchange',syncFullscreen);
  new MutationObserver(syncFullscreen).observe(page,{attributeFilter:['class']});
  function resize(){
    const v=window.visualViewport;
    document.body.style.height=(v?.height||innerHeight)+'px';
    document.body.style.top=(v?.offsetTop||0)+'px';
    page.style.setProperty('--visible-height',document.body.style.height);
    page.style.setProperty('--offset',document.body.style.top);
  }
  window.visualViewport?.addEventListener('resize',resize);
  window.visualViewport?.addEventListener('scroll',resize);
  addEventListener('resize',resize);
  document.addEventListener('fullscreenchange',resize);
  resize();
  syncFullscreen();

  const split=$('split'),work=$('work'),picture=$('stage'),track=$('trackpad');
  let drag,scale=1;
  const horizontal=()=>getComputedStyle(work).getPropertyValue('--split-horizontal').trim()==='1';
  const orient=()=>split.setAttribute('aria-orientation',horizontal()?'vertical':'horizontal');
  if(window.ResizeObserver)new ResizeObserver(orient).observe(work);
  else {orient();addEventListener('resize',orient)}
  const clampScale=value=>Math.min(1,Math.max(.55,value));
  function setScale(value){
    scale=clampScale(value);
    work.style.setProperty('--frame-scale',scale);
    split.setAttribute('aria-valuenow',Math.round(scale*100));
  }
  split.setAttribute('aria-valuemin','55');
  split.onpointerdown=event=>{
    if(!event.isPrimary||event.button!==0)return;
    split.setPointerCapture(event.pointerId);
    const wide=horizontal();
    drag={id:event.pointerId,wide,start:wide?event.clientX:event.clientY,length:wide?picture.offsetWidth:picture.offsetHeight,
      padLength:wide?track.offsetWidth:track.offsetHeight,value:scale};
    work.classList.add('split-dragging');
  };
  split.onpointermove=event=>{
    if(drag?.id!==event.pointerId)return;
    drag.value=clampScale(scale*(1+((drag.wide?event.clientX:event.clientY)-drag.start)/Math.max(1,drag.length)));
    const preview=drag.value/scale;
    const offset=drag.length*(preview-1);
    // Keep video geometry and relay viewport stable until pointer release.
    work.style.setProperty('--split-preview-scale',preview);
    work.style.setProperty('--split-preview-offset',offset+'px');
    work.style.setProperty('--split-preview-pad-scale',Math.max(.01,1-offset/Math.max(1,drag.padLength)));
  };
  split.onpointerup=split.onpointercancel=split.onlostpointercapture=event=>{
    if(drag?.id!==event.pointerId)return;
    if(event.type==='pointerup')setScale(drag.value);
    drag=null;
    work.classList.remove('split-dragging');
    work.style.removeProperty('--split-preview-scale');
    work.style.removeProperty('--split-preview-offset');
    work.style.removeProperty('--split-preview-pad-scale');
  };
  split.onkeydown=event=>{
    const value={ArrowUp:scale-.05,ArrowDown:scale+.05,ArrowLeft:scale-.05,ArrowRight:scale+.05,Home:.55,End:1}[event.key];
    if(value===undefined)return;
    event.preventDefault();setScale(value);
  };
}


const $=s=>document.querySelector(s);
export function directory(select){
  const list=$('#choices'),search=$('#windowSearch'),main=$('#mainDisplay');
  const cache=new Map();
  let rows=[],current='',session,revision;
  const isScreen=w=>w.kind?w.kind==='display':/^(整个桌面|屏幕)/.test(w.label);
  const key=id=>JSON.stringify([session?.hostName,session?.csrf,id,revision]);
  function expire(id){
    const record=cache.get(id);
    if(!record)return;
    clearTimeout(record.timer);
    record.image.width=0;
    cache.delete(id);
  }
  function clear(){
    for(const id of cache.keys())expire(id);
  }
  $('#screen').addEventListener('clearpreview',clear);
  function snapshot(source,meta){
    if(!current||document.hidden||meta.depth>0)return;
    if(revision!==meta.protection){clear();revision=meta.protection}
    const id=key(current),now=performance.now(),previous=cache.get(id);
    if(now-previous?.time<400)return;
    const [l,t,w,h]=meta.contentRect||[0,0,source.videoWidth||source.width,source.videoHeight||source.height];
    const scale=Math.min(1,560/Math.max(w,h)),image=previous?.image||document.createElement('canvas');
    image.width=Math.max(1,Math.round(w*scale));image.height=Math.max(1,Math.round(h*scale));
    try{image.getContext('2d').drawImage(source,l,t,w,h,0,0,image.width,image.height)}catch{return}
    clearTimeout(previous?.timer);cache.delete(id);
    cache.set(id,{image,time:now,timer:setTimeout(()=>expire(id),60000)});
    if(cache.size>8)expire(cache.keys().next().value);
  }
  function enter(w){
    if(rows.includes(w)&&!document.hidden)select(w.id);
  }
  function identity(w){
    const badge=el('win-icon',isScreen(w)?'':Array.from(w.app||w.label)[0]);
    if(isScreen(w))badge.append(icon('desktop'));
    if(!isScreen(w)&&typeof w.iconPng==='string'&&w.iconPng.length<=3200&&w.iconPng.startsWith('iVBORw0KGgo')){
      try{
        const bytes=Uint8Array.from(atob(w.iconPng),c=>c.charCodeAt(0));
        const header=new DataView(bytes.buffer);
        if(header.getUint32(16)===24&&header.getUint32(20)===24){
          createImageBitmap(new Blob([bytes],{type:'image/png'})).then(image=>{
            const canvas=document.createElement('canvas');
            canvas.width=canvas.height=24;
            canvas.getContext('2d').drawImage(image,0,0);
            image.close();badge.replaceChildren(canvas);
          }).catch(()=>{});
        }
      }catch{}
    }
    return badge;
  }
  let primary,lastStamp;
  main.onclick=()=>{if(primary)enter(primary)};
  function film(){
    const offset=list.scrollTop,query=search.value.trim().toLocaleLowerCase();
    const groups=new Map();
    for(const row of rows){
      const screen=isScreen(row),name=screen?'其他屏幕':'应用窗口';
      if((row===primary&&!query)||!([row.label,row.title,row.app].filter(Boolean).join(' ').toLocaleLowerCase().includes(query)))continue;
      if(!groups.has(name))groups.set(name,[]);
      groups.get(name).push(row);
    }
    list.replaceChildren();
    for(const [label,items] of groups){
      const group=el('win-section'),card=el('card win-list');
      for(const w of items){
        const active=w.id===current,b=button('target-item fs-card win-row','',()=>enter(w));
        b.dataset.target=w.id;
        if(active)b.setAttribute('aria-current','true');
        const title=el('target-name',w.app||w.label,'span');
        if(w.app&&w.app!==w.label)title.append(el('window-title',w.title||w.label,'small'));
        b.append(identity(w),title);
        if(active)b.append(icon('check'));
        const preview=cache.get(key(w.id))?.image;
        if(preview){
          preview.className='window-preview';
          b.insertBefore(preview,active?b.lastChild:null);
        }
        card.append(b);
      }
      if(groups.size>1)group.append(el('section-label',label,'h3'));
      group.append(card);list.append(group);
    }
    if(!groups.size)list.append(el('empty-windows',query?'没有匹配的窗口':'暂无可选窗口'));
    list.scrollTop=offset;
  }
  search.oninput=film;
  $('#filmstripTray').addEventListener('sheetclose',()=>{search.value=''});
  main.disabled=true;
  return {clear,snapshot,film,bind(next){
    if(session?.csrf!==next.csrf||session?.hostName!==next.hostName)clear();
    session={hostName:next.hostName,csrf:next.csrf};
  },update(items,selected,fallbackTitle=''){
    const changed=selected&&selected!==current;
    rows=items;current=selected;
    for(const id of cache.keys())if(!rows.some(w=>key(w.id)===id))expire(id);
    const displays=rows.filter(isScreen);
    primary=displays.find(w=>w.primary)||displays[0];
    main.disabled=!primary;
    main.hidden=!primary;
    if(primary)main.dataset.target=primary.id;else delete main.dataset.target;
    const target=rows.find(w=>w.id===selected);
    const stamp=JSON.stringify([current,target?.app,target?.label,target?.iconPng]);
    if(stamp!==lastStamp){
      lastStamp=stamp;
      $('#targetIcon').replaceChildren(target?identity(target):icon('window'));
    }
    $('#cTargetName').textContent=target?.app||target?.label||fallbackTitle||'选择窗口';
    if(changed)motion($('#pick .target-face'),[
      {opacity:.55,transform:'translateY(3px) scale(.96)'},{opacity:1,transform:'none'}
    ],'--dur-ui','--ease-spring');
    film();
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
