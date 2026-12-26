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

export function surface(){
  const $=id=>document.getElementById(id);
  const page=$('screen');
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
    // Keep a single fullscreen control with the same activation handler.
    const full=$('full');
    if(next)$('bar').append(full);
    else if(full.parentNode===$('bar'))$('more').before(full);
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
  // Keep the very same controls on the landing page and in the switcher.
  // This way selection, refresh, permissions and search always share a catalogue.
  const page=$('#screen'),home=$('#windowHome'),tray=$('#filmstripTray'),pick=$('#pick');
  const searchRow=search.closest('label'),refresh=$('#refresh'),state=$('#stateCard');
  const listHead=home.querySelector('.list-head'),switchHead=tray.querySelector('.sh-head');
  let landing;
  function searchHome(open){
    searchRow.hidden=!open;
    home.classList.toggle('searching',open);
    pick.setAttribute('aria-label',open?'取消搜索':'搜索窗口');
    pick.setAttribute('aria-expanded',String(open));
    if(open)search.focus({preventScroll:true});
    else {search.value='';search.blur();film()}
  }
  pick.addEventListener('searchwindows',()=>searchHome(searchRow.hidden));
  search.addEventListener('keydown',e=>{
    if(landing&&e.key==='Escape'){e.preventDefault();searchHome(false);pick.focus({preventScroll:true})}
  });
  function mount(atHome){
    if(landing===atHome)return;
    landing=atHome;
    search.value='';
    page.classList.toggle('landing',landing);
    home.classList.remove('searching');
    pick.setAttribute('aria-label',landing?'搜索窗口':'选择窗口');
    pick.setAttribute('aria-controls',landing?'windowSearch':'filmstripTray');
    pick.setAttribute('aria-expanded','false');
    searchRow.hidden=landing;
    if(landing){
      pick.removeAttribute('aria-haspopup');
      $('#displaySlot').append(main);
      listHead.append(refresh);
      $('#appList').append(searchRow,state,list);
    }else{
      pick.setAttribute('aria-haspopup','dialog');
      switchHead.querySelector('[data-close]').before(main,refresh);
      tray.append(list,searchRow);
      $('#bar').before(state);
    }
  }
  mount(true);

  // Decode only bounded icons supplied with this computer's authenticated list.
  // Reuse decoded pixels on search and when a window moves into the header.
  const symbols=new Map();
  async function decode(encoded){
    const bytes=Uint8Array.from(atob(encoded),c=>c.charCodeAt(0));
    const header=new DataView(bytes.buffer);
    if(header.getUint32(16)!==24||header.getUint32(20)!==24)return;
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
      const canvas=document.createElement('canvas');
      canvas.width=canvas.height=24;
      const ctx=canvas.getContext('2d');
      ctx.drawImage(image,0,0);
      return canvas;
    }finally{
      image?.close?.();
      if(uri)URL.revokeObjectURL(uri);
    }
  }
  function identity(w){
    const badge=el('win-icon');
    badge.setAttribute('aria-hidden','true');
    if(isScreen(w)){badge.append(icon('desktop'));return badge}
    badge.classList.add('fallback');
    badge.textContent=Array.from((w.app||w.label||w.title||'').trim())[0]?.toUpperCase()||'·';
    const data=w.iconPng;
    if(typeof data==='string'&&data.length<=3200&&data.startsWith('iVBORw0KGgo')){
      if(!symbols.has(data)){
        if(symbols.size>=48)symbols.delete(symbols.keys().next().value);
        symbols.set(data,decode(data).catch(()=>null));
      }
      symbols.get(data).then(image=>{
        if(!image||!badge.isConnected)return;
        const canvas=image.cloneNode();
        canvas.getContext('2d').drawImage(image,0,0);
        badge.classList.remove('fallback');
        badge.replaceChildren(canvas);
      });
    }
    return badge;
  }
  let primary;
  main.onclick=()=>{if(primary)enter(primary)};
  function film(){
    const offset=list.scrollTop,query=search.value.trim().toLocaleLowerCase();
    const groups=new Map();
    for(const row of rows){
      const screen=isScreen(row),name=screen?'其他屏幕':'应用窗口';
      if((row===primary&&(landing||!query))||!([row.label,row.title,row.app].filter(Boolean).join(' ').toLocaleLowerCase().includes(query)))continue;
      if(!groups.has(name))groups.set(name,[]);
      groups.get(name).push(row);
    }
    list.replaceChildren();
    $('#appCount').textContent=String(groups.get('应用窗口')?.length||'');
    home.classList.toggle('with-display',!!primary);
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
      if((!landing&&groups.size>1)||(landing&&label==='其他屏幕'))group.append(el('section-label',label,'h3'));
      group.append(card);list.append(group);
    }
    if(!groups.size)list.append(el('empty-windows',query?'没有匹配的窗口':'暂无可选窗口'));
    list.scrollTop=offset;
  }
  search.oninput=film;
  $('#filmstripTray').addEventListener('sheetclose',()=>{search.value=''});
  main.disabled=true;
  return {clear,snapshot,film,bind(next){
    if(session?.csrf!==next.csrf||session?.hostName!==next.hostName){clear();symbols.clear()}
    session={hostName:next.hostName,csrf:next.csrf};
  },update(items,selected,fallbackTitle=''){
    const changed=selected&&selected!==current;
    rows=items;current=selected;
    mount(!current);
    for(const id of cache.keys())if(!rows.some(w=>key(w.id)===id))expire(id);
    const displays=rows.filter(isScreen);
    primary=displays.find(w=>w.primary)||displays[0];
    main.disabled=!primary;
    main.hidden=!primary;
    if(primary)main.dataset.target=primary.id;else delete main.dataset.target;
    const target=rows.find(w=>w.id===selected);
    if(primary&&primary===target)main.setAttribute('aria-current','true');
    else main.removeAttribute('aria-current');
    const mark=$('#activeIcon');
    mark.replaceChildren();
    if(target)mark.append(identity(target));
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
