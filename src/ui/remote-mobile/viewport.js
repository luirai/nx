import {motion,presence} from './surface.js?v=__NXV__';
import {icon} from './icons.js?v=__NXV__';
import {autoUpdate,computePosition,flip,offset,shift} from './vendor.js?v=__NXV__';
const $=s=>document.querySelector(s);
const clamp=(v,limit)=>Math.max(0,Math.min(limit,v));

// Presentation only: never delay cursor packets on painting or a layout read.
function padFeedback(){
  const ticks=$('#edgeWheel'),edge=ticks.getContext('2d');
  if(!edge||!window.ResizeObserver)return;
  const reduced=matchMedia('(prefers-reduced-motion: reduce)');
  let width=0,height=0,position=0,goal=0,frame=0,last=0;
  function paint(now){
    frame=0;
    if(!width||!height)return;
    const dt=Math.min(50,now-last);
    last=now;
    const remaining=goal-position;
    position+=reduced.matches||Math.abs(remaining)<.025?remaining:remaining*(1-Math.exp(-dt/32));
    edge.clearRect(0,0,width,height);
    const gap=Math.min(15,height/13),center=height*.45;
    for(let i=-5;i<=5;i++){
      const weight=Math.max(0,1-Math.abs(i-position)/1.9);
      edge.fillStyle='rgba(24,24,24,'+(.19+weight*(position ? .66 : .18))+')';
      edge.beginPath();
      edge.arc(width-15,center+i*gap,1.75+weight*(position?1.25:.3),0,2*Math.PI);
      edge.fill();
    }
    if(position!==goal)frame=requestAnimationFrame(paint);
  }
  function drawTicks(lift=0){
    goal=Math.max(-5,Math.min(5,lift/7));
    if(!frame)frame=requestAnimationFrame(paint);
  }
  new ResizeObserver(()=>{
    const dpr=Math.min(3,devicePixelRatio||1);
    width=ticks.clientWidth;height=ticks.clientHeight;
    ticks.width=Math.round(width*dpr);ticks.height=Math.round(height*dpr);
    edge.setTransform(dpr,0,0,dpr,0,0);
    drawTicks();
  }).observe(ticks);
  return {drawTicks};
}

export function viewport(send,discardMove,release,inputLease,changed,horizontalWheel,sustainedMouse=()=>false){
  const area=$('#pad'),plane=$('#plane'),cursor=$('#pointer');
  const split=$('#split');
  let controlled=false,zoom=1,x=0,y=0,hold,start,multi,moved,meta,px=.5,py=.5;
  const fingers=new Map(),track=$('#trackpad'),stage=$('#screen'),work=$('#work');
  const feedback=padFeedback();
  let origin,gestureLease,held,drag,two,swipe,padWidth;
  let full=stage.matches(':fullscreen,.immersive');
  const direct=()=>origin===area&&!full;
  const authorized=()=>controlled&&gestureLease&&gestureLease===inputLease();
  function syncMode(){
    const next=stage.matches(':fullscreen,.immersive');
    if(next===full)return;
    cancel();full=next;
  }
  document.addEventListener('fullscreenchange',syncMode);
  new MutationObserver(syncMode).observe(stage,{attributeFilter:['class']});

  function padRect(){
    const box=area.getBoundingClientRect();
    const scale=Number(work.style.getPropertyValue('--split-preview-scale'));
    if(!scale||scale===1)return box;
    // During split preview keep the media viewport at its committed geometry.
    const horizontal=getComputedStyle(work).getPropertyValue('--split-horizontal').trim()==='1';
    const width=box.width/scale,height=box.height/scale;
    const left=box.left+(horizontal?0:(box.width-width)/2);
    const top=box.top+(horizontal?(box.height-height)/2:0);
    return {width,height,left,top,right:left+width,bottom:top+height};
  }
  function bounds(a=padRect()){
    const [w,h]=meta?.size||[16,10];
    const k=Math.min(a.width/w,a.height/h);
    return {cx:a.left+a.width/2,cy:a.top+a.height/2,w:w*k,h:h*k};
  }
  function geometry(){
    const box=padRect(),b=bounds(box);
    const w=b.w*zoom,h=b.h*zoom;
    const left=b.cx+x-w/2,top=b.cy+y-h/2;
    const rect=[clamp((box.left-left)/w,1),clamp((box.top-top)/h,1),
      clamp((box.right-left)/w,1),clamp((box.bottom-top)/h,1)];
    const [l,t,r,d]=rect;
    const cssWidth=(r-l)*w,cssHeight=(d-t)*h;
    if(!(cssWidth>=1&&cssHeight>=1))return;
    const dpr=Math.max(.25,Math.min(8,window.devicePixelRatio||1));
    const physical=[cssWidth,cssHeight].map(n=>Math.max(1,Math.min(3072,Math.round(n*dpr))));
    return {rect,physical,cssWidth:Math.round(cssWidth),cssHeight:Math.round(cssHeight),
      dpr:Math.round(dpr*100),zoom:zoom>1.05?Math.max(106,Math.round(zoom*100)):100,
      orientation:innerWidth>innerHeight?'landscape':'portrait',
      roi:zoom>1.05?rect.map(n=>Math.round(n*10000)):undefined};
  }
  // Auto framing is temporary. A pinch or a pan takes ownership of the
  // displayed transform, and a saved view never inherits auto magnification.
  const reduceMotion=matchMedia('(prefers-reduced-motion: reduce)');
  let awaitingEdit,followed,transition,focusTimer;
  function cancelFollow(){
    clearTimeout(focusTimer);
    if(transition)cancelAnimationFrame(transition.id);
    awaitingEdit=followed=transition=null;
  }
  function animateFocus(target){
    if(transition)cancelAnimationFrame(transition.id);
    const b=bounds();
    if(!b.w||!b.h)return;
    const goal=target?Math.min(2.15,Math.max(1,.58*meta.size[0]/b.w)):1;
    const margin=(goal-1)/2;
    const center=v=>clamp((.5-v)*goal+margin,2*margin)-margin;
    const stopX=target?center(target.u):0,stopY=target?center(target.v):0;
    const fromX=x/b.w,fromY=y/b.h,fromZoom=zoom;
    const anim=transition={start:performance.now()};
    function tick(now){
      if(transition!==anim)return;
      const t=reduceMotion.matches?1:clamp((now-anim.start)/(target?245:190),1);
      const k=1-(1-t)**3,box=bounds();
      zoom=t===1?goal:fromZoom+(goal-fromZoom)*k;
      x=(fromX+(stopX-fromX)*k)*box.w;
      y=(fromY+(stopY-fromY)*k)*box.h;
      if(t===1)transition=null;
      else anim.id=requestAnimationFrame(tick);
      draw();
    }
    tick(anim.start);
  }
  function unfollow(animate=true){
    const automatic=followed||transition;
    cancelFollow();
    if(!automatic)return;
    if(animate)animateFocus(null);
    else {zoom=1;x=y=0}
  }
  function expectEdit(seq){
    if(!meta?.fragmented||meta.depth===2||(!followed&&zoom>1.05))return;
    clearTimeout(focusTimer);
    awaitingEdit={seq,after:meta.frameId,lease:inputLease()};
    focusTimer=setTimeout(()=>unfollow(),followed?600:1500);
  }
  function editFrame(m){
    if(!awaitingEdit||!controlled||fingers.size||m.frameId<=awaitingEdit.after)return;
    if(!awaitingEdit.lease||awaitingEdit.lease!==inputLease()||m.editFocusSeq!==awaitingEdit.seq)return;
    const p=m.editFocus;
    if(p===null){unfollow();return}
    if(!Array.isArray(p)||p.length!==2||!p.every((v,i)=>Number.isInteger(v)&&v>=0&&v<m.size[i]))return;
    clearTimeout(focusTimer);
    awaitingEdit=null;
    const point={u:p[0]/m.size[0],v:p[1]/m.size[1]};
    if(followed&&Math.abs(followed.u-point.u)*zoom<.21&&Math.abs(followed.v-point.v)*zoom<.22)return;
    followed=point;
    animateFocus(point);
  }
  function typing(open){
    if(!open)unfollow();
  }
  function zoomHome(){cancelFollow();clearPrecision(false);zoom=1;x=y=0;draw()}
  $('#zoomPill').onclick=zoomHome;
  const marker=document.createElement('span');
  marker.style.cssText='position:absolute;pointer-events:none;width:10px;height:10px;border-radius:50%;border:1.5px solid white;box-shadow:0 0 0 1px #0009,inset 0 0 0 1px #0009';
  marker.hidden=true;cursor.after(marker);
  const source=$('#plane canvas'),mark=$('#tapMark'),focusPill=$('#focusZoom');
  let fade,tapTimer,tapAnimation;
  // The precision view crops the already-painted picture. It never changes
  // the requested stream ROI, the user's pinch zoom or a saved window view.
  const precisionZoom=1.8;
  let precision=1,precisionGoal=1,precisionFrame=0,precisionTimer,anchorX=0,anchorY=0,panX=0,panY=0;
  const displayZoom=()=>zoom*precision;
  const precisionOffset=(anchor,pan)=>{
    const limit=(precision-1)/2;
    return clamp(anchor*(precision-1)+pan*limit+limit,2*limit)-limit;
  };
  function ratios(pos){
    const [l,t,w,h]=meta.client||[0,0,...meta.size];
    return [(l+pos.x*w)/meta.size[0],(t+pos.y*h)/meta.size[1]];
  }
  function animatePrecision(goal){
    if(precisionGoal===goal)return;
    precisionGoal=goal;
    cancelAnimationFrame(precisionFrame);
    const from=precision,start=performance.now();
    const duration=goal===1?220:235;
    function tick(now){
      const t=reduceMotion.matches?1:clamp((now-start)/duration,1);
      // Critically damped return, with no undershoot past the fitted image.
      const progress=goal===1?(1-(1+7*t)*Math.exp(-7*t))/(1-8*Math.exp(-7)):1-(1-t)**3;
      precision=t===1?goal:from+(goal-from)*progress;
      drawMedia();
      precisionFrame=t===1?0:requestAnimationFrame(tick);
    }
    tick(start);
  }
  function clearPrecision(animate){
    clearTimeout(precisionTimer);precisionTimer=undefined;
    if(animate){animatePrecision(1);return}
    cancelAnimationFrame(precisionFrame);precisionFrame=0;
    if(precision!==1||precisionGoal!==1){
      precision=precisionGoal=1;drawMedia();
    }
  }
  function aimPrecision(distance,velocity){
    if(origin!==track||fingers.size!==1||held||swipe.edge||zoom!==1||followed||source.hidden)return;
    // After a pause, the first jump can be large even if its elapsed time
    // makes the average velocity look slow.
    if(distance>=24||velocity>=.36)clearPrecision(true);
    else if(velocity>=.16){
      clearTimeout(precisionTimer);precisionTimer=undefined;
    }
    if(precisionGoal!==1||precisionTimer!==undefined)return;
    precisionTimer=setTimeout(()=>{
      precisionTimer=undefined;
      if(!authorized()||fingers.size!==1||source.hidden||zoom!==1)return;
      if(precision===1){
        const [u,v]=ratios({x:px,y:py});
        anchorX=.5-u;anchorY=.5-v;panX=panY=0;
      }
      animatePrecision(precisionZoom);
    },precision>1?265:velocity<.16?85:155);
  }
  function acceptedTap(position,binding){
    if(!meta||binding!==inputLease()||!controlled||source.hidden)return;
    const [u,v]=ratios(position),p=plane.getBoundingClientRect(),rect=area.getBoundingClientRect();
    mark.style.left=p.left+u*p.width-rect.left+'px';
    mark.style.top=p.top+v*p.height-rect.top+'px';
    mark.hidden=false;
    clearTimeout(tapTimer);tapAnimation?.cancel();
    if(!reduceMotion.matches)tapAnimation=mark.animate([{transform:'scale(.65)',opacity:1},
      {transform:'scale(1.9)',opacity:0}],{duration:275,easing:'ease-out'});
    tapTimer=setTimeout(()=>{mark.hidden=true},reduceMotion.matches?145:265);
  }
  function visibility(){
    if(!controlled||meta?.overlay)marker.hidden=true;
    // SVG does not reflect the HTML hidden property. Only replace an omitted OS cursor.
    cursor.toggleAttribute('hidden',!controlled||meta?.overlay!==true);
  }
  function draw(){
    $('#zoomPill').classList.toggle('hidden',zoom<=1.05);
    $('#zoomPill span').textContent=zoom.toFixed(1)+'× · 复原';
    const b=bounds();
    const maxX=b.w*(zoom-1)/2,maxY=b.h*(zoom-1)/2;
    x=clamp(x+maxX,2*maxX)-maxX;y=clamp(y+maxY,2*maxY)-maxY;
    Object.assign(plane.style,{width:b.w+'px',height:b.h+'px'});
    drawMedia(b);
    if(changed)changed(geometry());
  }
  function drawMedia(b=bounds()){
    const left=x+b.w*precisionOffset(anchorX,panX),top=y+b.h*precisionOffset(anchorY,panY);
    plane.style.transform='translate(-50%,-50%) translate('+left+'px,'+top+'px) scale('+displayZoom()+')';
    focusPill.hidden=precision<=1.05;
    if(meta)drawPointer(b,left,top);
  }
  // Pointer feedback never waits for a new frame or recalculates the video viewport.
  function drawPointer(b,left,top){
    const [u,v]=ratios({x:px,y:py}),node=meta.overlay?cursor:marker;
    const shown=displayZoom();
    node.style.left=(u*100)+'%';
    node.style.top=(v*100)+'%';
    // The SVG tip is (2,2) in a 21×26 viewBox. Mirror about the tip
    // near an edge so the cursor remains visible on title-bar buttons.
    node.style.transform=meta.overlay
      ? 'scale('+(u>.94?-1:1)/shown+','+(v>.9?-1:1)/shown+') translate(-9.524%,-7.692%)'
      : 'translate(-50%,-50%) scale('+(1/shown)+')';
    if(!focusPill.hidden){
      const box=padRect();
      b??=bounds(box);
      const cx=b.cx+(left??x+b.w*precisionOffset(anchorX,panX))+(u-.5)*shown*b.w;
      const cy=b.cy+(top??y+b.h*precisionOffset(anchorY,panY))+(v-.5)*shown*b.h;
      focusPill.style.visibility=cx>box.right-64&&cy<box.top+41?'hidden':'';
    }
  }
  // Only the part of a relative pointer move beyond the inset travels
  // through the document. No momentum: reversing immediately moves the
  // cursor away from the edge. Use the client inset, including title bars.
  function trackPointer(next,travel=next){
    px=next.x;py=next.y;
    const shown=displayZoom();
    if(shown<=1||direct())return drawPointer();
    const box=padRect(),b=bounds(box);
    const [sw,sh]=meta.size,[l,t,w,h]=meta.client||[0,0,sw,sh];
    // Non-client margins can be wider than the pointer inset. Continue
    // through them using the residual movement after clamping the cursor.
    // Only the clamped position is sent to the PC.
    function overflow(offset,size,limit,ratio,residual){
      const edge=Math.max(0,limit/2-Math.min(16,limit*.08));
      const position=offset+(ratio-.5)*size*shown;
      const excess=position-Math.max(-edge,Math.min(edge,position));
      return excess+residual*size*shown;
    }
    const left=precisionOffset(anchorX,panX),top=precisionOffset(anchorY,panY);
    const dx=overflow(x+b.w*left,b.w,box.width,(l+px*w)/sw,(travel.x-px)*w/sw);
    const dy=overflow(y+b.h*top,b.h,box.height,(t+py*h)/sh,(travel.y-py)*h/sh);
    if(!dx&&!dy)return drawPointer();
    if(precision>1){
      const limit=(precision-1)/2;
      panX=clamp((left-dx/b.w)/limit+1,2)-1-2*anchorX;
      panY=clamp((top-dy/b.h)/limit+1,2)-1-2*anchorY;
      return drawMedia(b);
    }
    if(followed){
      // A deliberate motion past the temporary focus region takes over panning.
      cancelFollow();
    }
    x-=dx;y-=dy;
    draw();
  }
  function point(e){
    if(!meta)return;
    const b=bounds(),[w,h]=meta.size,[l,t,cw,ch]=meta.client||[0,0,w,h];
    const shown=displayZoom();
    const u=((e.clientX-b.cx-x-b.w*precisionOffset(anchorX,panX))/(shown*b.w)+.5)*w;
    const v=((e.clientY-b.cy-y-b.h*precisionOffset(anchorY,panY))/(shown*b.h)+.5)*h;
    if(!Number.isFinite(u)||!Number.isFinite(v)||u<l||v<t||u>=l+cw||v>=t+ch)return;
    return {x:(u-l)/cw,y:(v-t)/ch};
  }
  const hint=$('#secondaryHint');
  let hideHint;
  function secondaryFeedback(holding){
    if(origin!==track)return;
    const rect=track.getBoundingClientRect();
    const top=start.clientY-rect.top;
    hint.style.setProperty('--tap-x',clamp(start.clientX-rect.left-48,rect.width-96)+48+'px');
    hint.style.setProperty('--tap-y',Math.min(rect.height-18,top>76?top-56:top+56)+'px');
    hint.textContent=holding?'松开右键':'右键';
    hint.classList.add('show');
    clearTimeout(hideHint);
    if(!holding)hideHint=setTimeout(()=>hint.classList.remove('show'),480);
  }
  function tap(button){
    if(!authorized())return;
    const pos=direct()?point(start):{x:px,y:py};
    const binding=gestureLease;
    const seq=pos&&send('tap',button,{...pos,receipt:ok=>{if(ok)acceptedTap(pos,binding)}});
    if(!seq)return;
    if(button==='left')expectEdit(seq);
    else {unfollow();secondaryFeedback(false)}
    if(direct()){px=pos.x;py=pos.y;drawPointer()}
    if(origin!==track)return;
    const rect=track.getBoundingClientRect(),ripple=$('#padRipple');
    const center='translate3d('+(start.clientX-rect.left)+'px,'+(start.clientY-rect.top)+'px,0)';
    motion(ripple,[{transform:center+' scale(.45)',opacity:.15},{transform:center+' scale(1.2)',opacity:0}],'--dur-ripple');
  }
  function pair(){
    const [a,b=a]=fingers.values();
    return [(a.clientX+b.clientX)/2,(a.clientY+b.clientY)/2,Math.hypot(a.clientX-b.clientX,a.clientY-b.clientY)];
  }
  function endSwipe(){
    if(swipe?.edge){
      clearTimeout(swipe.idle);
      delete track.dataset.edgeScroll;
      feedback?.drawTicks();
    }
    swipe=null;
  }
  function cancel(finished=false){
    clearPrecision(false);mark.hidden=true;
    marker.hidden=true;
    hint.classList.remove('show');
    cancelAnimationFrame(edgeFrame);edgeFrame=0;
    endSwipe();
    two=gestureLease=null;
    track.classList.remove('drag-on');
    const previous=drag;
    drag=null;
    clearTimeout(previous?.timeout);
    if(previous?.gestureId)release(previous.gestureId,finished===true);
    fingers.clear();clearTimeout(hold);start=origin=null;
    const before=discardMove();
    if(before){[px,py]=before;draw()}
  }
  const views=new Map();
  function remember(){
    if(!meta?.viewId)return;
    unfollow(false);
    cancel();
    const b=bounds();
    if(views.size>=32)views.delete(views.keys().next().value);
    views.set(meta.viewId,{zoom,x:x/(b.w||1),y:y/(b.h||1),px,py,depth:meta.depth});
    meta=null;
  }
  function reset(clear=true){
    if(clear)views.clear();
    cancelFollow();
    cancel();zoom=1;x=y=0;meta=null;px=py=.5;
    work.style.removeProperty('--frame-aspect');
    visibility();draw();
  }
  let lastTick=-Infinity,edgeFrame=0;
  function wheel(state,y,axis){
    const ticks=Math.max(-4,Math.min(4,Math.trunc((y-state.line)/22)));
    const now=performance.now();
    if(!authorized()||!ticks||now-lastTick<32)return;
    const pos=direct()?point(start):{x:px,y:py};
    if(pos&&send('wheel',ticks,{...pos,...(axis?{axis}:{})})){
      lastTick=now;
      state.line=Math.abs(ticks)===4?y:state.line+ticks*22;
    }
  }
  // Keep at most one trailing packet across a normal lift. A different contact,
  // interrupted gesture or lease change must never inherit the pending ticks.
  function queueEdge(state,lease){
    if(edgeFrame)return;
    const target={x:px,y:py},deadline=performance.now()+96;
    let due=lastTick+32,retry=true;
    function flush(){
      edgeFrame=0;
      const now=performance.now();
      if(!controlled||lease!==inputLease()||document.hidden||now>deadline){
        state.pending=0;
        return;
      }
      // Mobile browsers can defer timers until a touch ends.
      if(now<due){edgeFrame=requestAnimationFrame(flush);return}
      if(send('wheel',state.dir*state.pending,target))lastTick=now;
      else if(retry){
        retry=false;
        due=now+32;
        edgeFrame=requestAnimationFrame(flush);
        return;
      }
      state.pending=0;
    }
    flush();
  }
  function edgeMove(state,e,prev){
    const dy=e.clientY-prev.clientY;
    if(!dy)return;
    const speed=Math.abs(dy)/Math.max(4,e.timeStamp-prev.timeStamp);
    track.dataset.edgeScroll=dy<0?'up':'down';
    // The highlighted notch follows travel and reverses with the finger.
    const lift=state.lift||0;
    state.lift=Math.sign(lift)===Math.sign(dy)?lift+dy:dy;
    feedback?.drawTicks(state.lift);
    clearTimeout(state.idle);
    state.idle=setTimeout(()=>{
      track.dataset.edgeScroll='idle';
      state.lift=0;
      feedback?.drawTicks();
    },100);

    // Measure a reversal from the last peak. Ignore 7px of finger jitter and
    // avoid making the user unwind a partial tick before changing direction.
    const delta=e.clientY-state.line,dir=Math.sign(delta);
    if(!dir)return;
    if(!state.pending&&e.timeStamp-prev.timeStamp>180)state.dir=0;
    if(state.dir!==dir){
      if(Math.abs(delta)<8)return;
      state.dir=dir;
      state.pending=0;
      state.fraction=1+(Math.abs(delta)-8)/26;
    }else{
      // A slow deliberate stroke needs less travel per whole desktop notch.
      state.fraction+=Math.abs(delta)/(18+8*Math.min(1,speed/.4));
    }
    state.line=e.clientY;
    const ticks=Math.trunc(state.fraction);
    state.fraction-=ticks;
    state.pending=Math.min(2,state.pending+ticks);
    if(state.pending)queueEdge(state,gestureLease);
  }
  function dragTo(next){
    if(!authorized()||!sustainedMouse())return cancel();
    const pos=direct()?point(start):{x:px,y:py};
    if(!pos)return cancel();
    const a=drag??={};
    a.next=next;
    function commit(){
      if(!authorized()||!sustainedMouse())return cancel();
      clearTimeout(a.timeout);a.timeout=setTimeout(cancel,8200);
      if(a.next&&send('move',null,{...a.next,gestureId:a.gestureId},[px,py])){
        trackPointer(a.next);
      }
    }
    if(a.ready)return commit();
    if(a.gestureId)return;
    a.gestureId=crypto.getRandomValues(new Uint32Array(4)).join('-');
    if(!send('mouse_down',null,{button:'left',gestureId:a.gestureId,...pos,
      receipt(ok){
        if(drag!==a)return;
        if(!ok)return cancel();
        a.ready=true;commit();
      }}))cancel();
  }
  // Never convert an interrupted pinch or a second contact on a toolbar into a tap.
  document.addEventListener('pointerdown',e=>{
    cancelAnimationFrame(edgeFrame);edgeFrame=0;
    if(!fingers.size)return;
    if(swipe?.edge||!origin.contains(e.target)||fingers.size>1||multi||drag){
      cancel();e.stopPropagation();e.preventDefault();
    }
  },true);
  function down(e){
    syncMode();
    hint.classList.remove('show');
    const pad=e.currentTarget===track&&!full;
    if(fingers.size&&(swipe?.edge||fingers.size>=2))return cancel();
    const secondary=e.button===2&&e.pointerType==='mouse';
    if(!meta||(!fingers.size&&e.isPrimary===false)||e.clientX<10||(!pad&&e.clientX>innerWidth-10)||(!secondary&&e.button!==0)){
      if(fingers.size)cancel();
      return;
    }
    if(transition){
      cancelAnimationFrame(transition.id);
      transition=null;
      if(!followed){zoom=1;x=y=0;draw()}
    }
    clearTimeout(focusTimer);awaitingEdit=null;
    origin=e.currentTarget;
    origin.setPointerCapture(e.pointerId);
    fingers.set(e.pointerId,e);clearTimeout(hold);
    if(fingers.size>1){
      clearPrecision(false);
      held=false;multi=true;track.classList.remove('drag-on');
      const [cx,cy,gap]=pair();
      two={cx,cy,gap,initial:[...fingers.values()],time:start.timeStamp,tap:!moved};
      return;
    }
    start=e;moved=multi=held=false;
    const rect=direct()?null:origin.getBoundingClientRect();
    padWidth=rect?.width||0;
    // The initial contact owns the entire stroke, even outside the visible grip.
    const inset=pad?parseFloat(getComputedStyle(track).getPropertyValue('--safe-end'))||0:0;
    swipe={rect,line:e.clientY,edge:pad&&e.clientX>=rect.right-44-inset};
    gestureLease=controlled&&inputLease();
    if(gestureLease&&meta.size[0]>=2300&&e.pointerType==='touch'&&
       !matchMedia('(prefers-reduced-motion: reduce)').matches){
      const node=meta.overlay?cursor:marker;
      const cue=$('#cursorCue');
      const bounds=node.getBoundingClientRect(),stageBox=cue.parentElement.getBoundingClientRect();
      cue.style.left=(bounds.left-stageBox.left+bounds.width/2)+'px';
      cue.style.top=(bounds.top-stageBox.top+bounds.height/2)+'px';
      cue.hidden=false;
      motion(cue,[{opacity:.72,scale:.6},{opacity:0,scale:1.45}],'--cursor-cue');
    }
    if(swipe.edge){
      clearPrecision(false);
      track.dataset.edgeScroll='idle';
      return;
    }
    if(gestureLease&&!secondary)hold=setTimeout(()=>{
      if(!authorized()||moved||multi)return;
      secondaryFeedback(true);
      if(!sustainedMouse())return;
      held=true;
      if(origin===track)track.classList.add('drag-on');
    },450);
  }
  function move(e){
    if(!fingers.has(e.pointerId))return;
    if(swipe.edge){
      if(!authorized())return cancel();
      const prev=fingers.get(e.pointerId);
      fingers.set(e.pointerId,e);
      return edgeMove(swipe,e,prev);
    }
    if(two?.tap){
      const initial=two.initial.find(t=>t.pointerId===e.pointerId);
      if(Math.hypot(e.clientX-initial.clientX,e.clientY-initial.clientY)>=9)two.tap=false;
    }
    if(multi&&fingers.size<2)return;
    const old=moved||multi?fingers.get(e.pointerId):start;
    let [a,b,d]=pair();
    fingers.set(e.pointerId,e);
    const [c,f,r]=pair();
    if(!multi){
      const slop=held||e.timeStamp-start.timeStamp>260?9:5;
      if(!moved&&Math.hypot(e.clientX-start.clientX,e.clientY-start.clientY)<slop)return;
      hint.classList.remove('show');
      moved=true;clearTimeout(hold);
      a=old.clientX;b=old.clientY;
    }
    if(multi){
      if(!two.kind){
        const horizontal=Math.abs(c-two.cx)>Math.abs(f-two.cy);
        // Opposing fingers can change the gap without moving the midpoint.
        // Measure each contact in both axes before choosing a scroll direction.
        const [first,second]=two.initial.map(t=>{
          const now=fingers.get(t.pointerId);
          return [now.clientX-t.clientX,now.clientY-t.clientY];
        });
        if(Math.max(Math.abs(c-two.cx),Math.abs(f-two.cy),Math.abs(r-two.gap))<9)return;
        two.tap=false;
        // Contacts arrive one at a time. Only classify a wheel after both fingers moved.
        if(direct())two.kind='pinch';
        else if(Math.min(Math.hypot(...first),Math.hypot(...second))<2){
          if(two.moving!==e.pointerId){two.moving=e.pointerId;return}
          if(Math.abs(r-two.gap)<8)return;
          two.kind='pinch';
        }
        else two.kind=first[0]*second[0]+first[1]*second[1]<0?'pinch':horizontal?'horizontal':'vertical';
        two.line=horizontal?two.cx:two.cy;
        a=two.cx;b=two.cy;d=two.gap;
      }
      if(two.kind==='vertical')return wheel(two,f);
      if(two.kind==='horizontal'){
        if(horizontalWheel())wheel(two,c,'horizontal');
        return;
      }
    }
    const dx=c-a,dy=f-b;
    if(!multi&&held&&direct()){
      const next=point(e);
      if(next)dragTo(next);
      return;
    }
    if(!multi&&direct()&&zoom===1)return wheel(swipe,f);
    if(multi||direct()){
      cancelFollow();
      const rect=origin.getBoundingClientRect();
      if(!rect.width||!rect.height)return cancel();
      const box=bounds(),z=d?Math.max(1,Math.min(6,zoom*r/d)):zoom;
      // Map the independent pad's midpoint and pan to the fitted image.
      const sx=origin===track?box.w/rect.width:1,sy=origin===track?box.h/rect.height:1;
      x+=dx*sx+((a-rect.left-rect.width/2)*sx-x)*(1-z/zoom);
      y+=dy*sy+((b-rect.top-rect.height/2)*sy-y)*(1-z/zoom);
      zoom=z;draw();
    }else if(authorized()&&padWidth>0){
      const distance=Math.hypot(dx,dy);
      const velocity=distance/Math.max(4,e.timeStamp-old.timeStamp);
      const precise=distance<=10&&zoom<2.5;
      const gain=(precise ? .24+1.86*velocity/(.55+velocity) : .55+1.55*velocity/(.65+velocity))/displayZoom();
      const [,,w,h]=meta.client||[0,0,...meta.size];
      const travel={x:(drag?.next?.x??px)+dx*gain/padWidth,
                    y:(drag?.next?.y??py)+dy*gain/(padWidth*h/w)};
      const next={x:clamp(travel.x,1),y:clamp(travel.y,1)};
      if(held)return dragTo(next);
      if(!send('move',null,next,[px,py]))return;
      trackPointer(next,travel);
      aimPrecision(distance,velocity);
      if(!meta.overlay){
        marker.hidden=false;clearTimeout(fade);
        fade=setTimeout(()=>{marker.hidden=true},240);
      }
    }
  }
  function up(e){
    if(!fingers.delete(e.pointerId))return;
    clearTimeout(hold);
    if(swipe.edge){
      endSwipe();
      gestureLease=origin=start=null;
      return;
    }
    const initial=two?two.initial.find(t=>t.pointerId===e.pointerId):start;
    const slop=two||held||e.timeStamp-start.timeStamp>260?9:5;
    if(Math.hypot(e.clientX-initial.clientX,e.clientY-initial.clientY)>=slop)moved=true;
    hint.classList.remove('show');
    if(fingers.size)return;
    clearPrecision(true);
    track.classList.remove('drag-on');
    if(drag)return cancel(true);
    if(two){
      if(two.tap&&!moved&&e.timeStamp-two.time<420)tap('right');
    }else if(!moved){
      const duration=e.timeStamp-start.timeStamp;
      tap(start.button===2||held||duration>=450?'right':'left');
    }
    endSwipe();
    two=gestureLease=origin=start=null;
  }
  for(const target of [area,track]){
    // Claim compatibility clicks here too. Otherwise touch hit testing can
    // snap the last few pixels of a stroke to the adjacent editor.
    target.onclick=e=>e.preventDefault();
    target.oncontextmenu=e=>e.preventDefault();
    target.onpointerdown=down;
    target.onpointermove=move;
    target.onpointerup=up;
    // A normal up already removed this id before implicit capture loss.
    target.onpointercancel=target.onlostpointercapture=e=>{if(fingers.has(e.pointerId))cancel()};
  }
  addEventListener('blur',cancel);
  split.addEventListener('pointerdown',e=>{if(e.isPrimary&&e.button===0)cancel()});
  function resizeView(){
    if(fingers.size||drag||edgeFrame)cancel();
    if(followed&&!transition){
      const b=bounds();
      x=(.5-followed.u)*b.w*zoom;y=(.5-followed.v)*b.h*zoom;
    }
    draw();
  }
  if(typeof ResizeObserver==='function'){
    const resize=new ResizeObserver(resizeView);
    resize.observe(area);
    resize.observe(track);
  }
  addEventListener('resize',resizeView);
  function correct(u,v){
    if(!controlled||drag||fingers.size||meta?.overlay!==true)return;
    px=u;py=v;drawPointer();
  }
  function control(value){
    // A gesture begun while viewing (including a local pinch) must never
    // become input when the lease or a fresh safe frame enables control.
    if(value!==controlled)cancel();
    if(!value&&(followed||transition||awaitingEdit)){unfollow(false);draw()}
    controlled=value;
    visibility();
  }
  return {cancel,reset,remember,correct,control,geometry,typing,frame(m){
    const [width,height]=m.size;
    const entering=m.viewId&&m.viewId!==meta?.viewId;
    if(entering)remember();
    const ratio=String(width/height);
    if(work.style.getPropertyValue('--frame-aspect')!==ratio)
      work.style.setProperty('--frame-aspect',ratio);
    if(entering){
      const saved=views.get(m.viewId);
      for(const [id,v] of views)if(v.depth>=m.depth&&v.depth>0)views.delete(id);
      cancel();meta=m;
      const b=bounds();
      zoom=saved?.zoom??1;x=(saved?.x??0)*b.w;y=(saved?.y??0)*b.h;
      px=saved?.px??.5;py=saved?.py??.5;

    }
    meta=m;
    editFrame(m);
    visibility();
    draw();
  }};
}

// Keep the actions next to the thumb, including when the floating toolbar
// has been dragged to a different edge in fullscreen.
function anchorActions(trigger,menu){
  const page=$('#screen');
  const side={top:'bottom',bottom:'top',left:'right',right:'left'};
  let revision=0;
  function position(){
    const request=++revision;
    const style=getComputedStyle(page);
    const inset=name=>parseFloat(style.getPropertyValue(name))||0;
    const options={boundary:page,padding:{top:Math.max(10,inset('--safe-top')),
      bottom:Math.max(10,inset('--safe-bottom')),left:Math.max(10,inset('--safe-start')),
      right:Math.max(10,inset('--safe-end'))}};
    computePosition(trigger,menu,{
      placement:trigger.id==='more'?'bottom-end':'bottom-start',middleware:[offset(8),
        flip({...options,fallbackAxisSideDirection:'end'}),shift({...options,crossAxis:true})]
    }).then(({x,y,placement})=>{
      if(request!==revision)return;
      const anchor=trigger.getBoundingClientRect(),box=page.getBoundingClientRect();
      const edge=side[placement.split('-')[0]];
      const pivot=edge==='top'||edge==='bottom'
        ? clamp(anchor.left+anchor.width/2-box.left-x,menu.offsetWidth)+'px '+edge
        : edge+' '+clamp(anchor.top+anchor.height/2-box.top-y,menu.offsetHeight)+'px';
      // Floating coordinates only apply in fullscreen. Leaving fullscreen
      // must never carry this menu's position into the control area.
      menu.style.setProperty('--menu-x',Math.round(x)+'px');
      menu.style.setProperty('--menu-y',Math.round(y)+'px');
      menu.style.setProperty('--menu-pivot',pivot);
    });
  }
  const stop=autoUpdate(trigger,menu,position);
  return ()=>{revision++;stop()};
}

export function tools(cancel,film,keyboard,showSearch,leaveRemote,returnRemote){
  const page=$('#screen'),backdrop=$('.sheet-backdrop'),deck=$('#work'),header=$('.c-top');
  const sheetStack=$('#sheetStack');
  const selector=$('#pick'),dockRow=$('#inputBar');
  function placeControls(){
    if(selector.parentNode!==dockRow)$('#more').after(selector);
  }
  placeControls();
  new MutationObserver(placeControls).observe(page,{attributeFilter:['class']});
  // All sheets share the same divider. Measure after the keyboard closes,
  // even if the editor or a nested dialog was the original entry point.
  function measureDeck(){
    const row=$('#bar').getBoundingClientRect(),bounds=page.getBoundingClientRect();
    if(!row.width||page.classList.contains('landing')||fullscreen())return;
    const wide=getComputedStyle(deck).getPropertyValue('--split-horizontal').trim()==='1';
    const top=wide?deck.getBoundingClientRect().top:row.top;
    // If the app rail and a window row cannot both fit above the dock,
    // let the picker use the full control area instead of clipping the row.
    const dockHeight=dockRow.offsetHeight;
    if(dockHeight)page.style.setProperty('--dock-height',bounds.bottom-top-dockHeight>=158?dockHeight+'px':'0px');
    page.style.setProperty('--pad-top',(top-bounds.top)+'px');
    page.style.setProperty('--pad-left',wide?(row.left-bounds.left-12)+'px':'0px');
    // A phone IME can resize the sheet *after* the initial focus scroll.
    const field=document.activeElement;
    if(dialog?.contains(field)&&field.matches('input,textarea')){
      field.scrollIntoView({block:'nearest',inline:'nearest'});
    }
  }
  if(window.ResizeObserver){
    const sizes=new ResizeObserver(measureDeck);
    for(const region of [deck,$('#stage'),$('#bar'),dockRow])sizes.observe(region);
  }else addEventListener('resize',measureDeck);
  let dialog,opener,workspaceOpener,drag,suppressClick,unpin;
  let clipRevision=0;
  function clipSheets(...sheets){
    const shown=sheets.filter(sheet=>!sheet.hidden);
    // Use layout offsets so the silhouette stays fixed while both sheets slide.
    const top=Math.min(...shown.map(sheet=>sheet.offsetTop));
    const left=Math.min(...shown.map(sheet=>sheet.offsetLeft));
    const right=sheetStack.clientWidth-Math.max(...shown.map(sheet=>sheet.offsetLeft+sheet.offsetWidth));
    const bottom=sheetStack.clientHeight-Math.max(...shown.map(sheet=>sheet.offsetTop+sheet.offsetHeight));
    sheetStack.style.setProperty('--sheet-clip',`inset(${top}px ${right}px ${bottom}px ${left}px round var(--sheet-corners))`);
    return ++clipRevision;
  }
  function settleClip(...sheets){
    const revision=clipSheets(...sheets);
    requestAnimationFrame(async()=>{
      if(revision!==clipRevision)return;
      const animations=sheets.flatMap(sheet=>sheet.getAnimations());
      await Promise.allSettled(animations.map(animation=>animation.finished));
      if(revision===clipRevision)sheetStack.style.removeProperty('--sheet-clip');
    });
  }
  const parents=[];
  const editor=$('#kbdSheet');
  const doc=crypto.getRandomValues(new Uint32Array(2)).join('-');
  let path=[],traversing=false,applying=false,visualBack=false;
  const keyOf=id=>'sheet/'+id;
  function snapshot(){
    const home=page.classList.contains('landing');
    const layers=home?[]:['remote'];
    if(!home&&fullscreen())layers.push('full');
    if(!home&&!editor.inert)layers.push('keyboard');
    if(home&&$('#windowHome').classList.contains('searching'))layers.push('search');
    layers.push(...parents.map(p=>keyOf(p.id)));
    if(dialog)layers.push(keyOf(dialog.id));
    if(dialog?.id==='filmstripTray'&&dialog.classList.contains('searching'))layers.push('search');
    return layers;
  }
  const state=layers=>({nxNav:1,doc,layers});
  history.replaceState(state(path),'');
  function syncNav(){
    if(applying||traversing)return;
    const next=snapshot();
    let shared=0;
    while(shared<path.length&&path[shared]===next[shared])shared++;
    if(shared<path.length){
      traversing=true;visualBack=true;history.go(shared-path.length);
      return;
    }
    while(path.length<next.length){
      path=next.slice(0,path.length+1);
      history.pushState(state(path),'');
    }
  }
  addEventListener('popstate',event=>{
    const entry=event.state,old=path;
    const own=entry?.nxNav===1&&entry.doc===doc&&Array.isArray(entry.layers);
    const next=own?entry.layers:[];
    path=next;traversing=false;applying=true;
    if(visualBack){
      visualBack=false;applying=false;syncNav();return;
    }
    if(!next.includes('remote')&&old.includes('remote'))leaveRemote();
    else if(next.includes('remote')&&!old.includes('remote'))returnRemote();
    if(!next.includes('full')&&old.includes('full')){
      page.classList.remove('immersive');
      if(document.fullscreenElement===page)document.exitFullscreen().catch(()=>{});
    }else if(next.includes('full')&&!fullscreen())page.classList.add('immersive');
    const wanted=next.filter(id=>id.startsWith('sheet/')).map(id=>id.slice(6));
    const shown=parents.map(p=>p.id).concat(dialog?[dialog.id]:[]);
    if(shown.join()!==wanted.join()){
      if(wanted.length&&shown.slice(0,wanted.length).join()===wanted.join()){
        while(parents.length+1>wanted.length)goBack();
      }else{
        if(dialog)close(true);
        for(const id of wanted){
          const from=(dialog||page).querySelector(`[data-open="${CSS.escape(id)}"]:not([hidden])`)||
            (id==='filmstripTray'?selector:undefined);
          open(id,from);
        }
      }
    }
    if(!page.classList.contains('landing'))keyboard.toggle(next.includes('keyboard'),false);
    showSearch(next.includes('search'),false);
    applying=false;
  });
  const navObserver=new MutationObserver(syncNav);
  for(const [node,attr] of [[page,'class'],[editor,'inert'],[$('#windowHome'),'class'],[$('#filmstripTray'),'class']])
    navObserver.observe(node,{attributeFilter:[attr]});
  document.addEventListener('fullscreenchange',syncNav);
  for(const sheet of page.querySelectorAll('.overlay-sheet:not(#filmstripTray)')){
    const back=document.createElement('button');
    back.type='button';back.className='icon-button';back.dataset.back='';
    back.setAttribute('aria-label','返回');
    back.append(icon('back'));
    sheet.querySelector('.sh-head').prepend(back);
  }
  function close(restore=false,replacing=false){
    cancel();
    const hadDialog=!!dialog;
    if(dialog){
      endDrag();
      unpin?.();unpin=null;
      presence(dialog,false);
      dialog.dispatchEvent(new Event('sheetclose'));
      opener?.setAttribute('aria-expanded','false');
      dialog=null;
      if(!replacing){
        parents.length=0;
        presence(backdrop,false);
        header.inert=deck.inert=$('#windowHome').inert=false;
      }
      if(restore===true)workspaceOpener?.focus({preventScroll:true});
      opener=null;
      workspaceOpener=null;
    }
    page.classList.remove('choosing');
    if(!replacing&&!hadDialog)keyboard.toggle(false);
    for(const b of document.querySelectorAll('.confirm-bar'))b.hidden=true;
    queueMicrotask(syncNav);
  }
  function open(id,from,back=false){
    if(!$('#'+id))return;
    if(dialog?.id===id){close(true);return}
    const ancestor=parents.findIndex(parent=>parent.id===id);
    if(ancestor>=0&&!back){
      while(parents.length>ancestor)goBack();
      return;
    }
    const outgoing=dialog,root=workspaceOpener||from,nested=!!outgoing;
    if(nested&&!back)parents.push({id:dialog.id,from:opener,returnFocus:from});
    if(nested&&dialog)dialog.dataset.exit=back?'right':'left';
    close(false,true);
    dialog=$('#'+id);opener=from;workspaceOpener=root;
    dialog.style.removeProperty('--exit-travel');
    delete dialog.dataset.exit;
    if(nested)dialog.dataset.step=back?'back':'forward';
    else delete dialog.dataset.step;
    measureDeck();
    presence(backdrop,true);
    presence(dialog,true);
    if(nested)settleClip(outgoing,dialog);
    if(id==='actionsSheet'&&fullscreen())unpin=anchorActions(from,dialog);
    opener?.setAttribute('aria-expanded','true');
    header.inert=deck.inert=$('#windowHome').inert=true;
    if(id==='filmstripTray'){page.classList.add('choosing');film()}
    dialog.dispatchEvent(new Event('sheetopen'));
    dialog.tabIndex=-1;
    dialog.focus({preventScroll:true});
    queueMicrotask(syncNav);
  }
  function goBack(){
    const parent=parents.pop();
    if(!parent)return close(true);
    open(parent.id,parent.from,true);
    parent.returnFocus?.focus({preventScroll:true});
  }
  $('#pick').onclick=()=>{
    if(!page.classList.contains('landing'))open('filmstripTray',$('#pick'));
  };
  backdrop.onclick=event=>{
    // The dock remains visible under the picker. Activate the tapped control
    // in this gesture so mobile browsers can open the system keyboard.
    const action=dialog?.id==='filmstripTray'&&['#keyboard','#more'].find(id=>{
      const b=$(id).getBoundingClientRect();
      return event.clientX>=b.left&&event.clientX<b.right&&event.clientY>=b.top&&event.clientY<b.bottom;
    });
    close(true);
    if(action)$(action).click();
  };
  page.addEventListener('click',e=>{
    const source=e.target.closest('[data-open]');
    if(source)open(source.dataset.open,source);
    const back=e.target.closest('[data-back]');
    if(back)goBack();
    const dismiss=e.target.closest('[data-close]');
    if(dismiss&&!(e.detail&&dismiss===suppressClick))close(true);
  });
  // Completing a transfer can disable the focused button and move focus to body.
  document.addEventListener('keydown',e=>{
    if(!dialog||page.hidden||e.defaultPrevented)return;
    if(e.key==='Escape'){e.preventDefault();goBack()}
    if(e.key!=='Tab')return;
    const stops=[...dialog.querySelectorAll('button, input, a[href]')]
      .filter(el=>!el.disabled&&el.tabIndex>=0&&el.getClientRects().length);
    if(!stops.length)return;
    const edge=e.shiftKey?stops[0]:stops.at(-1);
    if(document.activeElement===edge){
      e.preventDefault();(e.shiftKey?stops.at(-1):stops[0]).focus();
    }
  });
  const excluded='input,textarea,select,[contenteditable],.app-wheel,.quick-track,.attachments,[draggable="true"],.reorder,[data-sort],#stage,#split';
  function startDrag(target,x,y,time){
    if(drag||!dialog?.contains(target)||target.closest(excluded))return;
    let atTop=true,horizontal=false;
    for(let node=target;node&&node!==dialog;node=node.parentElement){
      const styles=getComputedStyle(node);
      if(node.scrollTop>1&&/auto|scroll/.test(styles.overflowY))atTop=false;
      if(node.scrollWidth>node.clientWidth+1&&/auto|scroll/.test(styles.overflowX))horizontal=true;
    }
    if(horizontal||(!atTop&&!parents.length))return;
    const {width,height}=dialog.getBoundingClientRect();
    drag={sheet:dialog,x,y,width,height,atTop,samples:[[time,x,y]]};
  }
  function moveDrag(x,y,time,event){
    const d=drag;
    if(!d)return;
    const dx=x-d.x,dy=y-d.y;
    if(!d.axis){
      if(Math.max(Math.abs(dx),Math.abs(dy))<10)return;
      if(dx>Math.abs(dy)*1.35&&parents.length)d.axis='x';
      else if(dy>Math.abs(dx)*1.35&&d.atTop)d.axis='y';
      else if(Math.abs(dx)>Math.abs(dy)*1.35||Math.abs(dy)>Math.abs(dx)*1.35){endDrag();return}
      else return;
      d.sheet.dataset.dragging='';
      if(d.axis==='x'){
        d.parent=$('#'+parents.at(-1).id);
        d.parent.hidden=false;d.parent.inert=true;d.parent.dataset.preview='';
        clipSheets(d.parent,d.sheet);
      }
    }
    if(event.cancelable)event.preventDefault();
    d.travel=Math.max(0,d.axis==='x'?dx:dy);
    d.samples.push([time,x,y]);
    d.samples=d.samples.filter(([at])=>time-at<=85);
    if(!d.paint)d.paint=requestAnimationFrame(()=>{
      d.paint=0;
      const ratio=Math.min(1,d.travel/(d.axis==='x'?d.width:d.height));
      d.sheet.style.setProperty('--sheet-'+d.axis,(d.travel*(d.axis==='y'?.82:1))+'px');
      if(d.parent)d.parent.style.setProperty('--parent-x',(-.22*(1-ratio)*d.width)+'px');
      else backdrop.style.opacity=String(1-ratio);
    });
  }
  function endDrag(commit=false){
    if(!drag)return;
    const d=drag;drag=null;
    cancelAnimationFrame(d.paint);
    const transform=getComputedStyle(d.sheet).transform;
    const parentTransform=d.parent&&getComputedStyle(d.parent).transform;
    delete d.sheet.dataset.dragging;
    d.sheet.style.removeProperty('--sheet-x');
    d.sheet.style.removeProperty('--sheet-y');
    backdrop.style.removeProperty('opacity');
    if(d.parent){
      d.parent.style.removeProperty('--parent-x');
      delete d.parent.dataset.preview;
      if(!commit)d.parent.hidden=true;
    }
    if(!d.axis)return;
    if(commit){
      if(d.axis==='x')goBack();
      else close(true);
    }
    const end=commit?(d.axis==='x'?`translateX(${innerWidth}px)`:`translateY(${innerHeight}px)`):'none';
    motion(d.sheet,[{transform,opacity:1},{transform:end,opacity:1}],'--dur-ui');
    if(commit&&d.parent)motion(d.parent,[{transform:parentTransform},{transform:'none'}],'--dur-ui');
    if(d.parent)settleClip(d.parent,d.sheet);
  }
  function releaseDrag(x,y,time){
    if(!drag?.axis){endDrag();return}
    const d=drag,[at,px,py]=d.samples[0],horizontal=d.axis==='x';
    const travel=horizontal?x-d.x:y-d.y;
    const speed=(horizontal?x-px:y-py)/Math.max(1,time-at);
    const threshold=horizontal?.30*d.width:Math.min(112,.27*d.height);
    suppressClick=d.sheet;
    endDrag(travel>=threshold||(travel>=24&&time-at<=100&&speed>=.55));
    setTimeout(()=>{if(suppressClick===d.sheet)suppressClick=null},350);
  }
  page.addEventListener('click',e=>{
    if(e.detail&&suppressClick?.contains(e.target)){e.preventDefault();e.stopImmediatePropagation()}
  },true);
  page.addEventListener('pointerdown',e=>{
    if(e.pointerType==='touch'||e.button!==0||!e.isPrimary)return;
    startDrag(e.target,e.clientX,e.clientY,e.timeStamp);
  });
  addEventListener('pointermove',e=>{if(e.pointerType!=='touch')moveDrag(e.clientX,e.clientY,e.timeStamp,e)});
  addEventListener('pointerup',e=>{if(e.pointerType!=='touch')releaseDrag(e.clientX,e.clientY,e.timeStamp)});
  page.addEventListener('touchstart',e=>{
    if(e.touches.length!==1){endDrag();return}
    const t=e.changedTouches[0];
    startDrag(e.target,t.clientX,t.clientY,e.timeStamp);
  },{passive:true});
  page.addEventListener('touchmove',e=>{
    if(e.touches.length!==1||!e.cancelable){endDrag();return}
    const t=e.changedTouches[0];
    moveDrag(t.clientX,t.clientY,e.timeStamp,e);
  },{passive:false});
  page.addEventListener('touchend',e=>{
    const t=e.changedTouches[0];
    releaseDrag(t.clientX,t.clientY,e.timeStamp);
  },{passive:true});
  for(const event of ['touchcancel','pointercancel','resize','blur'])addEventListener(event,()=>endDrag());
  document.addEventListener('visibilitychange',()=>{if(document.hidden)endDrag()});
  const key=$('#keyboard'),floating=$('#floatKeys'),bar=$('#bar'),grip=$('#dockGrip');
  // Both entry points use the same keyboard and its control guard.
  function syncKeys(){
    floating.disabled=key.disabled;
    floating.setAttribute('aria-expanded',key.getAttribute('aria-expanded')||'false');
  }
  new MutationObserver(syncKeys).observe(key,{attributeFilter:['aria-expanded','disabled']});
  syncKeys();
  key.onclick=floating.onclick=()=>{
    if(key.disabled)return;
    const show=$('#kbdSheet').inert;
    close();
    if(show){
      keyboard.toggle(true);
      if(fullscreen()&&bar.style.top){
        const keys=$('#kbdSheet').getBoundingClientRect(),dock=bar.getBoundingClientRect();
        if(dock.left<keys.right&&dock.right>keys.left&&dock.bottom>keys.top)resetDock();
      }
    }
  };
  // Drag in offset-parent coordinates. On rotation or keyboard resize restore
  // the CSS position, so the exit control cannot stay off screen.
  let dock;
  function resetDock(){
    dock=null;
    for(const side of ['left','top','right'])bar.style.removeProperty(side);
  }
  const fullscreen=()=>page.matches(':fullscreen,.immersive');
  let wasFull=fullscreen();
  function syncDock(){
    const next=fullscreen();
    if(next===wasFull)return;
    wasFull=next;
    resetDock();
    if(!wasFull){
      unpin?.();unpin=null;
      measureDeck();
    }
    if(!wasFull&&!$('#kbdSheet').inert)keyboard.toggle(false);
  }
  document.addEventListener('fullscreenchange',syncDock);
  new MutationObserver(syncDock).observe(page,{attributeFilter:['class']});
  addEventListener('resize',resetDock);
  if(typeof ResizeObserver==='function')new ResizeObserver(resetDock).observe(deck);
  grip.oncontextmenu=e=>e.preventDefault();
  grip.onpointerdown=e=>{
    if(!fullscreen()||!e.isPrimary||e.button!==0)return;
    const parent=bar.offsetParent;
    if(!parent)return;
    cancel();
    grip.setPointerCapture(e.pointerId);
    dock={id:e.pointerId,x:e.clientX-bar.offsetLeft,y:e.clientY-bar.offsetTop,
      width:parent.clientWidth-bar.offsetWidth,height:parent.clientHeight-bar.offsetHeight};
  };
  grip.onpointermove=e=>{
    if(dock?.id!==e.pointerId)return;
    bar.style.right='auto';
    bar.style.left=clamp(e.clientX-dock.x,dock.width)+'px';
    bar.style.top=clamp(e.clientY-dock.y,dock.height)+'px';
  };
  grip.onpointerup=grip.onpointercancel=grip.onlostpointercapture=e=>{
    if(dock?.id===e.pointerId)dock=null;
  };
  $('#zoomPill').addEventListener('click',()=>close(true));
  $('#full').onclick=async()=>{
    close(true);
    if(document.fullscreenElement){await document.exitFullscreen();return}
    if(page.classList.contains('immersive')){page.classList.remove('immersive');return}
    try{await page.requestFullscreen()}
    catch{page.classList.add('immersive')}
  };
  return {close};
}
