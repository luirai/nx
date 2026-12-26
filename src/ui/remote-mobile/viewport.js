import {motion,presence} from './surface.js?v=__NXV__';
import {autoUpdate,computePosition,flip,offset,shift} from './vendor.js?v=__NXV__';
const $=s=>document.querySelector(s);
const clamp=(v,limit)=>Math.max(0,Math.min(limit,v));

// Presentation only: never delay cursor packets on painting or a layout read.
function padFeedback(work){
  const field=$('#nxCloud'),ticks=$('#edgeWheel');
  const c=field.getContext('2d'),edge=ticks.getContext('2d');
  if(!c||!edge||!window.ResizeObserver)return;
  const reduced=matchMedia('(prefers-reduced-motion: reduce)');
  const {min,max,sin,cos,PI,exp}=Math;
  let w=0,h=0,tw=0,th=0,ink,pressed=false;
  let x=0,y=0,dx=0,dy=0,weight=0,last=0,frame=0,timer=0;

  function drawTicks(lift=0){
    if(!tw||!th)return;
    edge.clearRect(0,0,tw,th);
    const gap=min(12.2,th/9),center=th*.47;
    const r=max(-2.85,min(2.85,lift/12));
    edge.lineCap='round';
    for(let i=-3;i<=3;i++){
      const strength=max(0,1-Math.abs(r-i));
      const p=center+gap*i,width=5.5+strength*(lift?8:5);
      edge.strokeStyle='rgba(40,45,51,'+(.25+strength*(lift ? .61 : .33))+')';
      edge.lineWidth=.9+strength*.9;
      edge.beginPath();
      edge.moveTo(tw-11-width,p);
      edge.lineTo(tw-11,p);
      edge.stroke();
    }
  }

  function wake(){
    clearTimeout(timer);
    if(!frame&&!document.hidden&&!work.inert&&w&&h)frame=requestAnimationFrame(draw);
  }
  function draw(now){
    frame=0;
    if(!w||!h||document.hidden||work.inert)return;
    const still=reduced.matches;
    const time=still?0:now/1000,mix=still?1:1-exp(-min(70,now-last)/84);
    last=now;
    dx+=(x-dx)*mix;
    dy+=(y-dy)*mix;
    weight+=(Number(pressed)-weight)*mix;
    const scale=min(1,w/293,h/100),breath=sin(time*.86);
    c.clearRect(0,0,w,h);
    c.save();
    c.translate(w/2+11*dx,h/2+7*dy);
    c.scale(scale,scale);
    c.lineWidth=.39+.12*weight;
    c.strokeStyle=ink;
    // Threads meet near the crests and separate as the slope increases.
    for(let k=-5;k<=5;k++){
      const lane=k/5;
      const phase=lane*(.61+.04*breath+.17*weight)+.09*sin(.71*time)+.4*dx;
      const height=18.4+.85*breath+weight*3+lane*.8;
      c.beginPath();
      for(let u=-110;u<=110;u+=2){
        const v=height*sin(u*PI/(81+lane*4)+phase)
          +2.4*dy*cos(.06*u+lane)+.7*sin(.045*u+time+lane);
        c.lineTo(u,v);
      }
      c.stroke();
    }
    c.restore();
    if(still)return;
    if(Math.abs(x-dx)+Math.abs(y-dy)+Math.abs(Number(pressed)-weight)>.005)wake();
    else timer=setTimeout(wake,56);
  }
  function size(canvas,ctx,dpr){
    const width=canvas.clientWidth,height=canvas.clientHeight;
    canvas.width=Math.round(width*dpr);
    canvas.height=Math.round(height*dpr);
    if(width&&height)ctx.setTransform(canvas.width/width,0,0,canvas.height/height,0,0);
    return [width,height];
  }
  function measure(){
    const dpr=min(3,devicePixelRatio||1);
    [w,h]=size(field,c,max(2,dpr));
    [tw,th]=size(ticks,edge,dpr);
    ink=c.createLinearGradient(-110,0,110,0);
    for(const [at,alpha] of [[0,0],[.13,.11],[.34,.42],[.55,.4],[.78,.29],[1,0]])
      ink.addColorStop(at,'rgba(92,108,129,'+alpha+')');
    drawTicks();
    wake();
  }
  const resize=new ResizeObserver(measure);
  resize.observe(field);
  resize.observe(ticks);
  new MutationObserver(wake).observe(work,{attributeFilter:['inert']});
  document.addEventListener('visibilitychange',wake);
  reduced.addEventListener?.('change',wake);
  return {
    drawTicks,
    touch(e,rect){
      if(reduced.matches)return;
      pressed=true;
      x=clamp(2*(e.clientX-rect.left)/rect.width,2)-1;
      y=clamp(2*(e.clientY-rect.top)/rect.height,2)-1;
      wake();
    },
    release(){
      if(!pressed)return;
      pressed=false;x=y=0;
      wake();
    }
  };
}

export function viewport(send,discardMove,release,inputLease,changed,horizontalWheel,sustainedMouse=()=>false){
  const area=$('#pad'),plane=$('#plane'),cursor=$('#pointer');
  const split=$('#split');
  let controlled=false,zoom=1,x=0,y=0,hold,start,multi,moved,meta,px=.5,py=.5;
  const fingers=new Map(),track=$('#trackpad'),stage=$('#screen'),work=$('#work');
  const feedback=padFeedback(work);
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
  function zoomHome(){zoom=1;x=y=0;draw()}
  $('#zoomPill').onclick=zoomHome;
  const marker=document.createElement('span');
  marker.style.cssText='position:absolute;pointer-events:none;width:16px;height:16px;border-radius:50%;border:2px solid white;box-shadow:0 0 0 1px #0009,inset 0 0 0 1px #0009';
  marker.hidden=true;cursor.after(marker);
  let fade;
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
    Object.assign(plane.style,{width:b.w+'px',height:b.h+'px',
      transform:'translate(-50%,-50%) translate('+x+'px,'+y+'px) scale('+zoom+')'});
    if(meta)drawPointer();
    if(changed)changed(geometry());
  }
  // Pointer feedback never waits for a new frame or recalculates the video viewport.
  function drawPointer(){
    const [l,t,w,h]=meta.client||[0,0,...meta.size];
    const node=meta.overlay?cursor:marker;
    node.style.left=((l+px*w)/meta.size[0]*100)+'%';
    node.style.top=((t+py*h)/meta.size[1]*100)+'%';
    node.style.transform=(meta.overlay?'':'translate(-50%,-50%) ')+'scale('+(1/zoom)+')';
  }
  function point(e){
    if(!meta)return;
    const b=bounds(),[w,h]=meta.size,[l,t,cw,ch]=meta.client||[0,0,w,h];
    const u=((e.clientX-b.cx-x)/(zoom*b.w)+.5)*w;
    const v=((e.clientY-b.cy-y)/(zoom*b.h)+.5)*h;
    if(!Number.isFinite(u)||!Number.isFinite(v)||u<l||v<t||u>=l+cw||v>=t+ch)return;
    return {x:(u-l)/cw,y:(v-t)/ch};
  }
  function tap(button){
    if(!authorized())return;
    const pos=direct()?point(start):{x:px,y:py};
    if(!pos||!send('tap',button,pos))return;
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
    feedback?.release();
    if(swipe?.edge){
      clearTimeout(swipe.idle);
      delete track.dataset.edgeScroll;
      feedback?.drawTicks();
    }
    swipe=null;
  }
  function cancel(finished=false){
    marker.hidden=true;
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
    cancel();
    const b=bounds();
    if(views.size>=32)views.delete(views.keys().next().value);
    views.set(meta.viewId,{zoom,x:x/(b.w||1),y:y/(b.h||1),px,py,depth:meta.depth});
    meta=null;
  }
  function reset(clear=true){
    if(clear)views.clear();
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
        px=a.next.x;py=a.next.y;drawPointer();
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
    const pad=e.currentTarget===track&&!full;
    if(!meta||(!fingers.size&&e.isPrimary===false)||e.clientX<10||(!pad&&e.clientX>innerWidth-10)||e.button!==0){
      if(fingers.size)cancel();
      return;
    }
    origin=e.currentTarget;
    origin.setPointerCapture(e.pointerId);
    fingers.set(e.pointerId,e);clearTimeout(hold);
    if(fingers.size>1){
      held=false;multi=true;track.classList.remove('drag-on');
      feedback?.release();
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
    if(swipe.edge){
      track.dataset.edgeScroll='idle';
      return;
    }
    if(pad)feedback?.touch(e,rect);
    if(gestureLease)hold=setTimeout(()=>{
      if(!authorized()||!sustainedMouse())return;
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
    if(!multi&&origin===track)feedback?.touch(e,swipe.rect);
    if(two?.tap){
      const initial=two.initial.find(t=>t.pointerId===e.pointerId);
      if(Math.hypot(e.clientX-initial.clientX,e.clientY-initial.clientY)>=5)two.tap=false;
    }
    if(multi&&fingers.size<2)return;
    const old=moved||multi?fingers.get(e.pointerId):start;
    let [a,b,d]=pair();
    fingers.set(e.pointerId,e);
    const [c,f,r]=pair();
    if(!multi){
      if(!moved&&Math.hypot(e.clientX-start.clientX,e.clientY-start.clientY)<5)return;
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
        if(Math.max(Math.abs(c-two.cx),Math.abs(f-two.cy),Math.abs(r-two.gap))<5)return;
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
      const rect=origin.getBoundingClientRect();
      if(!rect.width||!rect.height)return cancel();
      const box=bounds(),z=d?Math.max(1,Math.min(6,zoom*r/d)):zoom;
      // Map the independent pad's midpoint and pan to the fitted image.
      const sx=origin===track?box.w/rect.width:1,sy=origin===track?box.h/rect.height:1;
      x+=dx*sx+((a-rect.left-rect.width/2)*sx-x)*(1-z/zoom);
      y+=dy*sy+((b-rect.top-rect.height/2)*sy-y)*(1-z/zoom);
      zoom=z;draw();
    }else if(authorized()&&padWidth>0){
      const velocity=Math.hypot(dx,dy)/Math.max(4,e.timeStamp-old.timeStamp);
      const gain=(.55+1.55*velocity/(.65+velocity))/zoom;
      const [,,w,h]=meta.client||[0,0,...meta.size];
      const next={x:clamp((drag?.next?.x??px)+dx*gain/padWidth,1),
                  y:clamp((drag?.next?.y??py)+dy*gain/(padWidth*h/w),1)};
      if(held)return dragTo(next);
      if(!send('move',null,next,[px,py]))return;
      px=next.x;py=next.y;drawPointer();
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
    if(Math.hypot(e.clientX-initial.clientX,e.clientY-initial.clientY)>=5)moved=true;
    if(fingers.size)return;
    track.classList.remove('drag-on');
    if(drag)return cancel(true);
    if(two){
      if(two.tap&&!moved&&e.timeStamp-two.time<350)tap('right');
    }else if(!moved){
      const duration=e.timeStamp-start.timeStamp;
      tap(duration<450?'left':'right');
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
    controlled=value;
    visibility();
  }
  return {cancel,reset,remember,correct,control,geometry,frame(m){
    const [width,height]=m.size;
    const ratio=String(width/height);
    if(work.style.getPropertyValue('--frame-aspect')!==ratio)
      work.style.setProperty('--frame-aspect',ratio);
    if(m.viewId&&m.viewId!==meta?.viewId){
      remember();
      const saved=views.get(m.viewId);
      for(const [id,v] of views)if(v.depth>=m.depth&&v.depth>0)views.delete(id);
      cancel();meta=m;
      const b=bounds();
      zoom=saved?.zoom??1;x=(saved?.x??0)*b.w;y=(saved?.y??0)*b.h;
      px=saved?.px??.5;py=saved?.py??.5;

    }
    meta=m;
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
      Object.assign(menu.style,{left:Math.round(x)+'px',top:Math.round(y)+'px',transformOrigin:pivot});
    });
  }
  const stop=autoUpdate(trigger,menu,position);
  return ()=>{revision++;stop()};
}

export function tools(cancel,film,keyboard){
  const page=$('#screen'),backdrop=$('.sheet-backdrop'),deck=$('#work'),header=$('.c-top');
  let dialog,opener,workspaceOpener,drag,suppressClick,unpin;
  function close(restore=false,replacing=false){
    cancel();
    if(dialog){
      endDrag();
      unpin?.();unpin=null;
      presence(dialog,false);
      dialog.dispatchEvent(new Event('sheetclose'));
      opener?.setAttribute('aria-expanded','false');
      dialog=null;
      if(!replacing){
        presence(backdrop,false);
        header.inert=deck.inert=$('#windowHome').inert=false;
      }
      if(restore===true)workspaceOpener?.focus({preventScroll:true});
      opener=null;
      workspaceOpener=null;
    }
    page.classList.remove('choosing');
    keyboard.toggle(false);
    for(const b of document.querySelectorAll('.confirm-bar'))b.hidden=true;
  }
  function open(id,from){
    if(dialog?.id===id){close(true);return}
    const root=workspaceOpener||from;
    close(false,true);
    dialog=$('#'+id);opener=from;workspaceOpener=root;
    presence(backdrop,true);
    presence(dialog,true);
    if(id==='actionsSheet'||id==='filmstripTray')unpin=anchorActions(from,dialog);
    opener?.setAttribute('aria-expanded','true');
    header.inert=deck.inert=$('#windowHome').inert=true;
    if(id==='filmstripTray'){page.classList.add('choosing');film()}
    dialog.dispatchEvent(new Event('sheetopen'));
    dialog.tabIndex=-1;
    dialog.focus({preventScroll:true});
  }
  $('#pick').onclick=()=>{
    if(page.classList.contains('landing'))$('#pick').dispatchEvent(new Event('searchwindows'));
    else open('filmstripTray',$('#pick'));
  };
  backdrop.onclick=()=>close(true);
  page.addEventListener('click',e=>{
    const source=e.target.closest('[data-open]');
    if(source)open(source.dataset.open,source);
    const back=e.target.closest('[data-back]');
    if(back)open(back.dataset.back,workspaceOpener);
    const dismiss=e.target.closest('[data-close]');
    if(dismiss&&!(e.detail&&dismiss===suppressClick))close(true);
  });
  // Completing a transfer can disable the focused button and move focus to body.
  document.addEventListener('keydown',e=>{
    if(!dialog||page.hidden||e.defaultPrevented)return;
    if(e.key==='Escape'){e.preventDefault();close(true)}
    if(e.key!=='Tab')return;
    const stops=[...dialog.querySelectorAll('button, input, a[href]')]
      .filter(el=>!el.disabled&&el.tabIndex>=0&&el.getClientRects().length);
    if(!stops.length)return;
    const edge=e.shiftKey?stops[0]:stops.at(-1);
    if(document.activeElement===edge){
      e.preventDefault();(e.shiftKey?stops.at(-1):stops[0]).focus();
    }
  });
  function endDrag(){
    if(!drag)return;
    drag.sheet.removeAttribute('data-dragging');
    drag.sheet.style.removeProperty('--sheet-drag');
    drag=null;
  }
  for(const handle of page.querySelectorAll('.sh-handle')){
    handle.onpointerdown=e=>{
      if(!dialog?.contains(handle)||!e.isPrimary||e.button!==0)return;
      suppressClick=null;
      const offset=new DOMMatrixReadOnly(getComputedStyle(dialog).transform).m42;
      drag={id:e.pointerId,y:e.clientY,offset,sheet:dialog};
      dialog.style.setProperty('--sheet-drag',offset+'px');
      dialog.setAttribute('data-dragging','');
      handle.setPointerCapture(e.pointerId);
    };
    handle.onpointermove=e=>{
      if(drag?.id!==e.pointerId)return;
      const delta=e.clientY-drag.y;
      if(Math.abs(delta)>6)suppressClick=handle;
      drag.sheet.style.setProperty('--sheet-drag',Math.max(0,drag.offset+delta)+'px');
    };
    handle.onpointerup=e=>{
      if(drag?.id!==e.pointerId)return;
      if(e.clientY-drag.y>42){suppressClick=handle;close(true)}
      else endDrag();
    };
    handle.onpointercancel=handle.onlostpointercapture=e=>{if(drag?.id===e.pointerId)endDrag()};
  }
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
