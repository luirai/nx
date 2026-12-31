import {announcePill,clearPill,motion,presence,spring,isHorizontalSplit,viewportOrientation} from './surface.js?v=__NXV__';
import {icon} from './icons.js?v=__NXV__';
const $=s=>document.querySelector(s);
const clamp=(v,limit)=>Math.max(0,Math.min(limit,v));
const bound=(v,max)=>Math.max(-max,Math.min(max,v));

// Each axis uses the same optical radius, Gaussian crest and travel phase.
function dotWave(ink,{center,gap,pairs,cross,sign,position,phase=0,scale=1,horizontal=false}){
  for(let i=-pairs-1;i<=pairs+1;i++){
    const u=i+phase%1;
    if(Math.abs(u)>pairs+.45)continue;
    const taper=Math.max(0,1-Math.abs(u)/pairs)**1.12;
    const along=center+u*gap;
    if(horizontal&&Math.abs(along-center)<24)continue;
    const lift=position==null?0:Math.exp(-.5*((along-position)/(gap*1.24))**2);
    const normal=cross+sign*lift*6*scale;
    ink.fillStyle='rgba(24,24,24,'+(.13+.48*taper+.26*lift)+')';
    ink.beginPath();
    ink.arc(horizontal?along:normal,horizontal?normal:along,scale*(1.4+4.1*taper)*(1+.22*lift)/2,0,2*Math.PI);
    ink.fill();
  }
}

// CSS finger travel is independent of the available pad. Apply gain in
// desktop pixels before normalizing each axis for the wire protocol.
const fingerSpan=360;
export function pointerDelta(dx,dy,elapsed,width,height,zoom,magnification){
  const distance=Math.hypot(dx,dy),velocity=distance/Math.max(4,elapsed);
  const precise=distance<=10&&zoom<2.5;
  const gain=precise ? .24+1.86*velocity/(.55+velocity) : .55+1.55*velocity/(.65+velocity);
  const pixels=width*gain/(fingerSpan*magnification);
  return {x:dx*pixels/width,y:dy*pixels/height,distance,velocity};
}


// Presentation only: never delay cursor packets on painting or a layout read.
function padFeedback(){
  const edges=[...document.querySelectorAll('.edge-wheel')].map(canvas=>({
    canvas,ink:canvas.getContext('2d'),side:canvas.dataset.side,center:0,gap:0
  }));
  if(edges.some(({ink})=>!ink)||!window.ResizeObserver)return;
  const reduced=matchMedia('(prefers-reduced-motion: reduce)');
  let width=0,height=0,position=0,goal=0,side,frame=0,last=0;
  const work=$('#work');
  let pairs=5,phase=0,contact=0;
  const zoom=$('#zoomWave'),pen=zoom.getContext('2d');
  let zoomWidth=0,zoomPosition=0,zoomGoal=0,zoomPhase=0;
  function scrub(dx){
    if(!zoomWidth)return;
    zoomGoal=zoomWidth/2+Math.tanh(dx/(zoomWidth*.56))*zoomWidth*.4;
    zoomPhase=dx/32;
    if(!frame)frame=requestAnimationFrame(paint);
  }
  function fitLeftRail(edge){
    const r=parseFloat(getComputedStyle(work,'::before').borderTopLeftRadius);
    if(!r||!height)return;
    const sheet=work.getBoundingClientRect(),rail=edge.canvas.getBoundingClientRect();
    const extra=rail.left-$('#trackpad').getBoundingClientRect().left;
    // Inset both quarter circles by the largest lifted dot plus antialiasing.
    // Keep a straight rail, shortening it only if it cannot fit in the canvas.
    const clearance=5.5*1.22/2+1;
    const inset=d=>r-Math.sqrt(Math.max(0,(r-clearance)**2-Math.max(0,r-d)**2));
    const margin=height/2-pairs*edge.gap;
    const room=Math.min(rail.top-sheet.top,sheet.bottom-rail.bottom)+margin;
    edge.x=Math.max(edge.x,Math.min(width-clearance,inset(room)-extra));
    const end=inset(edge.x+extra);
    const top=Math.max(margin,sheet.top+end-rail.top);
    const bottom=Math.min(height-margin,sheet.bottom-end-rail.top);
    edge.center=(top+bottom)/2;
    edge.gap=Math.max(0,bottom-top)/(2*pairs);
  }
  function paint(now){
    frame=0;
    if(!width||!height)return;
    const dt=Math.min(50,now-last);
    last=now;
    const remaining=goal-position;
    position+=reduced.matches||Math.abs(remaining)<.1?remaining:remaining*(1-Math.exp(-dt/36));
    for(const {side:name,ink,x,center,gap,scale} of edges){
      ink.clearRect(0,0,width,height);
      if(!gap)continue;
      const active=!reduced.matches&&name===side;
      dotWave(ink,{center,gap,pairs,cross:x,scale,sign:name==='left'?1:-1,
        position:active?position:null,phase:active?phase:0});
    }
    if(zoomWidth&&pen){
      const diff=zoomGoal-zoomPosition;
      zoomPosition+=reduced.matches||Math.abs(diff)<.1?diff:diff*(1-Math.exp(-dt/38));
      pen.clearRect(0,0,zoomWidth,26);
      dotWave(pen,{center:zoomWidth/2,gap:zoomWidth/22,pairs:10,cross:14,sign:-1,
        position:reduced.matches?null:zoomPosition,phase:reduced.matches?0:zoomPhase,horizontal:true});
    }
    if(position!==goal||zoomPosition!==zoomGoal)frame=requestAnimationFrame(paint);
  }
  function drawTicks(edge,y=0){
    // The contact is measured from the canvas top, independent of where a
    // stroke started. Read geometry only on pointerdown, never on each move.
    const {center,gap}=edges.find(e=>e.side===edge)||edges[0];
    const half=gap*pairs;
    goal=center+Math.max(-half,Math.min(half,y-center));
    if(edge!==side||!edge){position=goal;phase=0}
    else phase+=(y-contact)/36;
    contact=y;
    side=edge;
    if(!frame)frame=requestAnimationFrame(paint);
  }
  reduced.addEventListener('change',()=>{if(!frame)frame=requestAnimationFrame(paint)});
  const observer=new ResizeObserver(()=>{
    const dpr=Math.min(3,devicePixelRatio||1);
    zoomWidth=zoom.clientWidth;
    zoom.width=Math.round(zoomWidth*dpr);zoom.height=Math.round(26*dpr);
    pen?.setTransform(dpr,0,0,dpr,0,0);
    zoomGoal=zoomPosition=zoomWidth/2;
    width=edges[0].canvas.clientWidth;height=edges[0].canvas.clientHeight;
    // The keyboard and shortcut row can leave just 24px for the rail.
    const compact=!$('#kbdSheet').inert&&height<78;
    pairs=compact?Math.max(2,Math.floor(height/13)):5;
    const gap=Math.min(15,height/(compact?2*pairs+2:13));
    for(const edge of edges){
      const {canvas,ink}=edge,left=edge.side==='left';
      edge.x=left?22:width-22;edge.center=height/2;edge.gap=gap;
      if(left)fitLeftRail(edge);
      edge.scale=compact?Math.min(1,edge.gap/7):1;
      canvas.width=Math.round(width*dpr);canvas.height=Math.round(height*dpr);
      ink.setTransform(dpr,0,0,dpr,0,0);
    }
    drawTicks();
  });
  observer.observe(edges[0].canvas);
  observer.observe(work);
  return {drawTicks,scrub};
}

// Logical CSS pixels, monotonically increasing milliseconds. Only the wire
// adapter knows about the classic direction setting or 120-unit receivers.
function scrollKernel(start,emit){
  let at=start,dir=0,turn=null,hold=null,inertia=null,samples=[],position=0;
  function move(d,time){
    if(!d)return;
    inertia=null;
    const sign=Math.sign(d);
    if(dir&&sign!==dir){
      hold=null;
      turn??={distance:0,count:0,since:time};
      turn.distance+=d;turn.count++;
      if(Math.abs(turn.distance)<6||turn.count<2&&time-turn.since<40)return;
      d=turn.distance;samples=[];
    }
    turn=null;dir=sign;
    if(time-at>70)samples=[];
    if(!samples.length)samples.push({time:at,position});
    position+=d;at=time;
    samples.push({time,position});
    while(samples.length&&samples[0].time<time-70)samples.shift();
    emit(5*d);
  }
  function velocity(){
    let w=0,x=0,y=0,xy=0,xx=0;
    for(const p of samples){
      const t=p.time-at,k=1+t/100;
      w+=k;x+=k*t;y+=k*p.position;xy+=k*t*p.position;xx+=k*t*t;
    }
    return (w*xy-x*y)/(w*xx-x*x)||0;
  }
  function lift(time){
    const held=hold&&time>=hold.start;
    hold=null;
    if(held||turn||time-at>70)return;
    const v=velocity();
    if(v*dir>=.25)inertia={v:.68*Math.min(2.5,Math.abs(v))*dir,at:time,end:time+450};
  }
  return {move,lift,hold(speed,time){
    if(turn||speed*dir<=0){hold=null;return}
    hold??={start:time+140,at:time+140};
    hold.speed=Math.min(1,Math.abs(speed));
  },tick(time){
    if(hold){
      if(time<=hold.start)return true;
      const dt=Math.max(0,time-hold.at);hold.at=time;
      if(dt>120){hold=null;return false}
      if(dt)emit(dir*5*.35*dt*hold.speed*Math.min(1,(time-hold.start)/160));
      return true;
    }
    if(!inertia||time-inertia.at>120){inertia=null;return false}
    const dt=Math.max(0,Math.min(inertia.end,time)-inertia.at),decay=Math.exp(-dt/130);
    if(dt)emit(5*inertia.v*130*(1-decay));
    inertia.v*=decay;inertia.at=time;
    if(time>=inertia.end||Math.abs(inertia.v)<.04)inertia=null;
    return !!inertia;
  }};
}
export function edgeSpeed(position,extent,band=24){
  const t=Math.min(1,Math.max(0,1-Math.min(position,extent-position)/band));
  return (position<extent/2?-1:1)*t*t*(3-2*t);
}

export function viewport(send,discardMove,release,inputLease,changed,capabilities=()=>({})){
  const area=$('#pad'),plane=$('#plane'),cursor=$('#pointer');
  const split=$('#split');
  let positioned=false,controlled=false,zoom=1,x=0,y=0,hold,start,multi,moved,meta,px=.5,py=.5;
  const captures=new Map(),fingers=new Map(),track=$('#trackpad'),stage=$('#screen'),work=$('#work');
  const aspectSurfaces=[$('#stage'),$('#bar'),track];
  const feedback=padFeedback();
  let origin,gestureLease,held,drag,two,swipe;
  let aspectMotion;
  let full=stage.matches(':fullscreen,.immersive');
  const direct=()=>origin===area&&!full;
  const authorized=()=>!aspectMotion&&controlled&&gestureLease&&gestureLease===inputLease();
  function syncMode(){
    const next=stage.matches(':fullscreen,.immersive');
    if(next===full)return;
    cancel();full=next;
  }
  document.addEventListener('fullscreenchange',syncMode);
  new MutationObserver(syncMode).observe(stage,{attributeFilter:['class']});

  function padRect(){
    if(aspectMotion)return aspectMotion.pad;
    const box=area.getBoundingClientRect();
    const scale=Number(work.style.getPropertyValue('--split-preview-scale'));
    if(!scale||scale===1)return box;
    // Only the portrait elastic gesture has a transformed preview.
    const width=box.width/scale,height=box.height/scale;
    const left=box.left+(box.width-width)/2,top=box.top;
    return {width,height,left,top,right:left+width,bottom:top+height};
  }
  function bounds(a=padRect(),source=meta){
    const [w,h]=source?.size||[16,10];
    const k=Math.min(a.width/w,a.height/h);
    return {box:a,cx:a.left+a.width/2,cy:a.top+a.height/2,w:w*k,h:h*k};
  }
  function geometry(){
    const box=padRect();
    return geometryAt(box,bounds(box),zoom,x,y);
  }
  function preview(source){
    // Measure the CSS container constraints once without resizing the
    // visible stage or changing pointer coordinates before the reveal.
    const probe=document.createElement('div');
    probe.className='stage';
    probe.style.cssText='position:absolute;visibility:hidden;pointer-events:none';
    probe.style.setProperty('--frame-aspect',String(source.size[0]/source.size[1]));
    work.append(probe);
    const box=probe.getBoundingClientRect();
    probe.remove();
    const b=bounds(box,source),saved=views.get(source.viewId);
    return geometryAt(box,b,saved?.zoom??1,(saved?.x??0)*b.w,(saved?.y??0)*b.h);
  }
  function geometryAt(box,b,zoom,x,y){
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
      orientation:viewportOrientation(),
      roi:zoom>1.05?rect.map(n=>Math.round(n*10000)):undefined};
  }
  // Auto framing is temporary. A pinch or a pan takes ownership of the
  // displayed transform, and a saved view never inherits auto magnification.
  const reduceMotion=matchMedia('(prefers-reduced-motion: reduce)');
  function stopAspectMotion(){
    const running=aspectMotion;
    aspectMotion=null;
    for(const animation of running?.animations||[])animation.cancel();
    if(running)$('#bar').dispatchEvent(new Event('seamlayout'));
  }
  function frameAspect(ratio,smooth){
    if(work.style.getPropertyValue('--frame-aspect')===ratio)return;
    $('#bar').dispatchEvent(new Event('seamcancel'));
    const flip=smooth&&!reduceMotion.matches&&!full&&work.style.getPropertyValue('--frame-aspect');
    const first=flip&&aspectSurfaces.map(node=>node.getBoundingClientRect());
    stopAspectMotion();
    work.style.setProperty('--frame-aspect',ratio);
    if(!first){$('#bar').dispatchEvent(new Event('seamlayout'));return}
    const timing={duration:300,easing:'cubic-bezier(.22,1,.36,1)'};
    const running=aspectMotion={pad:area.getBoundingClientRect()};
    const last=aspectSurfaces.map(node=>node.getBoundingClientRect());
    running.animations=aspectSurfaces.map((node,i)=>{
      const a=first[i],b=last[i];
      if(!a.width||!a.height||!b.width||!b.height)return null;
      // Preserve both old edges on the first frame. The eyes belong to
      // the moving bar, so they follow its translation without a second clock.
      const scale=i===0?(a.width/b.width)+' '+(a.height/b.height):'1';
      return node.animate([
        {translate:`${a.left-b.left}px ${a.top-b.top}px`,scale,transformOrigin:'0 0'},
        {translate:'0px 0px',scale:'1',transformOrigin:'0 0'}
      ],timing);
    }).filter(Boolean);
    $('#bar').dispatchEvent(new Event('seamlayout'));
    Promise.allSettled(running.animations.map(animation=>animation.finished)).then(()=>{
      if(aspectMotion===running){stopAspectMotion();resizeView()}
    });
  }
  for(const name of ['blur','orientationchange','resize'])addEventListener(name,stopAspectMotion);
  reduceMotion.addEventListener('change',()=>{if(reduceMotion.matches&&aspectMotion){stopAspectMotion();draw()}});
  let awaitingEdit,followed,transition,focusTimer;
  function cancelFollow(){
    clearTimeout(focusTimer);
    if(transition)cancelAnimationFrame(transition.id);
    awaitingEdit=followed=transition=null;
  }
  function animateFocus(target,springBack=false){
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
      const k=springBack&&t<1?1-(1+8*t)*Math.exp(-8*t):1-(1-t)**3,box=bounds();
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
  const marker=document.createElement('span');
  marker.style.cssText='position:absolute;pointer-events:none;width:10px;height:10px;border-radius:50%;border:1.5px solid white;box-shadow:0 0 0 1px #0009,inset 0 0 0 1px #0009';
  marker.hidden=true;cursor.after(marker);
  const source=$('#plane canvas'),mark=$('#tapMark'),reticle=$('#focusReticle');
  let fade,tapTimer,tapAnimation;
  // The precision view crops the already-painted picture. It never changes
  // the requested stream ROI, the user's pinch zoom or a saved window view.
  const precisionZoom=2;
  let precision=1,precisionGoal=1,precisionFrame=0,precisionTimer,slowSince,fastSince;
  let anchorX=0,anchorY=0,panX=0,panY=0;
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
    const duration=260;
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
    slowSince=fastSince=undefined;
    if(animate){animatePrecision(1);return}
    cancelAnimationFrame(precisionFrame);precisionFrame=0;
    if(precision!==1||precisionGoal!==1){
      precision=precisionGoal=1;drawMedia();
    }
  }
  function canFocus(){
    return origin===track&&authorized()&&!held&&!swipe.edge&&zoom===1&&!followed&&!source.hidden;
  }
  function focusPointer(){
    const [u,v]=ratios({x:px,y:py});
    anchorX=.5-u;anchorY=.5-v;panX=panY=0;
    animatePrecision(precisionZoom);
  }
  function aimPrecision(distance,velocity,time){
    if(!canFocus()||fingers.size!==1)return;
    if(precisionGoal>1){
      if(distance>=24||(velocity>.3&&time-(fastSince??=time)>=75))clearPrecision(true);
      else if(velocity<=.3)fastSince=undefined;
      return;
    }
    if(distance>4||velocity>.105){
      clearTimeout(precisionTimer);precisionTimer=slowSince=undefined;
      return;
    }
    // Require a deliberate series of small moves before a pause can focus.
    if(slowSince===undefined){slowSince=time;return}
    if(precisionTimer!==undefined)return;
    precisionTimer=setTimeout(()=>{
      precisionTimer=undefined;
      if(canFocus()&&fingers.size===1)focusPointer();
    },Math.max(0,310-(time-slowSince)));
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
    cursor.toggleAttribute('hidden',!positioned||!controlled||meta?.overlay!==true);
  }
  let scrubbed=false,anchor,hideZoom,panFrame,exitZoom;
  let followRaf=0,followGoalX=0,followGoalY=0,followAt=0,followSample=null;
  function stopPan(){
    cancelAnimationFrame(panFrame);
    panFrame=0;
  }
  function stopFollow(){
    cancelAnimationFrame(followRaf);
    followRaf=0;followSample=null;
  }
  const lens={
    resizeView,
    get ready(){return !!meta&&!aspectMotion&&!full},
    get zoomed(){return zoom>1},
    start(){
      stopPan();stopFollow();cancelFollow();clearTimeout(hideZoom);
      const b=bounds(),[u,v]=ratios({x:px,y:py});
      anchor={b,u,v,x,y,zoom};
      scrubbed=true;
      return zoom;
    },
    set(value,dx){
      feedback?.scrub(dx);
      const a=anchor;
      zoom=value;
      x=a.x+(.5-a.u)*(zoom-a.zoom)*a.b.w;
      y=a.y+(.5-a.v)*(zoom-a.zoom)*a.b.h;
      const label=zoom.toFixed(1)+'×';
      if(split.dataset.zoom!==label)split.dataset.zoom=label;
      draw(a.b);
    },
    finish(){
      anchor=null;
      hideZoom=setTimeout(()=>delete split.dataset.zoom,450);
      if(zoom<=1.06)this.restore();
    },
    restore(){
      stopPan();stopFollow();cancelFollow();
      scrubbed=false;
      if(zoom>1)track.dispatchEvent(new Event('zoomrestore'));
      if(split.dataset.zoom)split.dataset.zoom='1.0×';
      animateFocus(null,true);
    }
  };
  function draw(b=bounds()){
    const maxX=b.w*(zoom-1)/2,maxY=b.h*(zoom-1)/2;
    x=clamp(x+maxX,2*maxX)-maxX;y=clamp(y+maxY,2*maxY)-maxY;
    if(plane.style.width!==b.w+'px'||plane.style.height!==b.h+'px')
    {
      Object.assign(plane.style,{width:b.w+'px',height:b.h+'px'});
      plane.parentElement.style.setProperty('--plane-w',b.w+'px');
      plane.parentElement.style.setProperty('--plane-h',b.h+'px');
    }
    drawMedia(b);
    if(changed)changed(geometryAt(b.box,b,zoom,x,y));
  }
  function drawMedia(b=bounds()){
    $('#stage').toggleAttribute('data-magnified',displayZoom()>1);
    const left=x+b.w*precisionOffset(anchorX,panX),top=y+b.h*precisionOffset(anchorY,panY);
    plane.style.transform='translate(-50%,-50%) translate3d('+left+'px,'+top+'px,0) scale('+displayZoom()+')';
    if(reticle.hidden!==(precision<=1.05)){
      reticle.hidden=precision<=1.05;
      if(reticle.hidden)clearPill('precision');
      else announcePill({key:'precision',text:'2.0×',persistent:true});
    }
    reticle.style.setProperty('--focus-strength',Math.min(1,(precision-1)*1.7));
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
    if(!reticle.hidden){
      const box=padRect();
      b??=bounds(box);
      const cx=b.cx+(left??x+b.w*precisionOffset(anchorX,panX))+(u-.5)*shown*b.w;
      const cy=b.cy+(top??y+b.h*precisionOffset(anchorY,panY))+(v-.5)*shown*b.h;
      reticle.style.setProperty('--focus-x',clamp(cx-box.left,box.width)+'px');
      reticle.style.setProperty('--focus-y',clamp(cy-box.top,box.height)+'px');
    }
  }
  // Keep the tip visible even on a large jump, then ease into the inner 45%.
  function followCursor(){
    stopPan();
    const b=bounds(),[u,v]=ratios({x:px,y:py});
    function shift(offset,size,ratio){
      const at=offset+(ratio-.5)*size*zoom;
      const inset=limit=>Math.max(-limit,Math.min(limit,at));
      const safe=inset(.46*size),goal=inset(.225*size);
      return safe-at+(goal-safe)*(reduceMotion.matches?1:.24);
    }
    const oldX=x,oldY=y;
    const dx=shift(x,b.w,u),dy=shift(y,b.h,v);
    if(!dx&&!dy)return drawPointer();
    x+=dx;y+=dy;
    draw(b);
    if(Math.max(Math.abs(x-oldX),Math.abs(y-oldY))>.1)panFrame=requestAnimationFrame(followCursor);
  }
  function followStep(now){
    followRaf=0;
    const dt=Math.max(1,Math.min(40,now-followAt));
    followAt=now;
    if(reduceMotion.matches){
      x=followGoalX;y=followGoalY;
    }else{
      const k=1-Math.exp(-dt/52);
      x+=(followGoalX-x)*k;y+=(followGoalY-y)*k;
      if(Math.abs(followGoalX-x)<.12)x=followGoalX;
      if(Math.abs(followGoalY-y)<.12)y=followGoalY;
    }
    draw();
    if(x!==followGoalX||y!==followGoalY)followRaf=requestAnimationFrame(followStep);
  }
  function smoothFollow(goalX,goalY,now){
    followGoalX=goalX;followGoalY=goalY;
    if(reduceMotion.matches){x=goalX;y=goalY;draw();return}
    if(!followRaf){followAt=now;followRaf=requestAnimationFrame(followStep)}
  }
  // Pinch and precision views retain the original edge-only pan.
  function trackPointer(next,travel=next,time=performance.now()){
    positioned=true;visibility();
    px=next.x;py=next.y;
    const shown=displayZoom();
    if(shown<=1||direct())return drawPointer();
    if(scrubbed)return followCursor();
    const box=padRect(),b=bounds(box);
    const [sw,sh]=meta.size,[l,t,w,h]=meta.client||[0,0,sw,sh];
    const left=precisionOffset(anchorX,panX),top=precisionOffset(anchorY,panY);
    const posX=x+b.w*left+((l+px*w)/sw-.5)*b.w*shown;
    const posY=y+b.h*top+((t+py*h)/sh-.5)*b.h*shown;
    const safeX=box.width*.225,safeY=box.height*.225;
    const excessX=posX-Math.max(-safeX,Math.min(safeX,posX));
    const excessY=posY-Math.max(-safeY,Math.min(safeY,posY));
    if(!excessX&&!excessY){
      stopFollow();
      return drawPointer();
    }
    // Light velocity lookahead keeps the view ahead of a fast long stroke.
    const sampleTime=Number.isFinite(time)?time:performance.now();
    const last=followSample;
    let vx=0,vy=0;
    if(last&&sampleTime>last.at&&sampleTime-last.at<120){
      const dt=sampleTime-last.at;
      vx=(posX-x-last.x)/dt;vy=(posY-y-last.y)/dt;
      last.vx=last.vx*.55+vx*.45;last.vy=last.vy*.55+vy*.45;
      vx=last.vx;vy=last.vy;
    }
    followSample={x:posX-x,y:posY-y,at:sampleTime,vx,vy};
    const leadX=excessX&&Math.sign(vx)===Math.sign(excessX)&&Math.abs(vx)>.28
      ?Math.max(-box.width*.16,Math.min(box.width*.16,vx*78)):0;
    const leadY=excessY&&Math.sign(vy)===Math.sign(excessY)&&Math.abs(vy)>.28
      ?Math.max(-box.height*.16,Math.min(box.height*.16,vy*78)):0;
    const dx=excessX+leadX,dy=excessY+leadY;
    if(precision>1){
      if(followed)cancelFollow();
      const limit=(precision-1)/2;
      panX=clamp((left-dx/b.w)/limit+1,2)-1-2*anchorX;
      panY=clamp((top-dy/b.h)/limit+1,2)-1-2*anchorY;
      return drawMedia(b);
    }
    if(followed){
      // A deliberate motion past the temporary focus region takes over panning.
      cancelFollow();
    }
    const maxX=b.w*(zoom-1)/2,maxY=b.h*(zoom-1)/2;
    const gx=bound(x-dx,maxX),gy=bound(y-dy,maxY);
    x=bound(x+bound(posX,box.width*.46)-posX,maxX);
    y=bound(y+bound(posY,box.height*.46)-posY,maxY);
    draw(b);
    smoothFollow(gx,gy,sampleTime);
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
  let hideHint;
  function clearSecondary(){
    if(!track.classList.contains('secondary'))return;
    track.classList.remove('secondary');
    clearTimeout(hideHint);
    clearPill('secondary');
  }
  function secondaryFeedback(){
    if(origin!==track)return;
    track.classList.add('secondary');
    clearTimeout(hideHint);
    announcePill({key:'secondary',text:'右键',persistent:true});
    hideHint=setTimeout(clearSecondary,480);
  }
  function tap(button){
    if(!authorized())return;
    const pos=direct()?point(start):positioned?{x:px,y:py}:null;
    const binding=gestureLease;
    const seq=pos&&send('tap',button,{...pos,receipt:ok=>{if(ok)acceptedTap(pos,binding)}});
    if(!seq)return;
    if(button==='left')expectEdit(seq);
    else {unfollow();secondaryFeedback()}
    if(direct())trackPointer(pos)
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
    if(swipe?.edge&&!scrolling?.lifted){
      delete track.dataset.edgeScroll;
      feedback?.drawTicks();
    }
    swipe=null;
  }
  function cancel(finished=false){
    stopGlide();
    stopFollow();
    clearPrecision(false);mark.hidden=true;
    marker.hidden=true;
    clearSecondary();
    stopScroll();
    endSwipe();
    clearTimeout(two?.focusHold);two=gestureLease=null;
    track.classList.remove('drag-on');
    const previous=drag;
    drag=null;
    clearTimeout(previous?.timeout);
    if(previous?.gestureId)release(previous.gestureId,finished===true);
    fingers.clear();clearTimeout(hold);start=origin=null;
    const heldPointers=[...captures];
    captures.clear();
    for(const [id,node] of heldPointers){
      if(node.hasPointerCapture(id))node.releasePointerCapture(id);
    }
    if(discardMove()){positioned=false;visibility()}
  }
  const views=new Map();
  function remember(){
    if(!meta?.viewId)return;
    positioned=false;visibility();
    stopPan();stopFollow();
    if(work.classList.contains('split-dragging'))$('#bar').dispatchEvent(new Event('seamcancel'));
    if(scrubbed){
      const from=plane.style.transform;
      scrubbed=false;zoom=1;x=y=0;
      drawMedia();
      if(!reduceMotion.matches)exitZoom=plane.animate([{transform:from},{transform:plane.style.transform}],
        {duration:190,easing:'cubic-bezier(.22,.7,.18,1)'});
      delete split.dataset.zoom;
    }
    unfollow(false);
    cancel();
    const b=bounds();
    if(views.size>=32)views.delete(views.keys().next().value);
    views.set(meta.viewId,{zoom,x:x/(b.w||1),y:y/(b.h||1),depth:meta.depth});
    meta=null;
  }
  function reset(clear=true){
    if(clear)views.clear();
    stopPan();stopFollow();scrubbed=false;delete split.dataset.zoom;
    cancelFollow();
    cancel();zoom=1;x=y=0;meta=null;positioned=false;px=py=.5;
    stopAspectMotion();work.style.removeProperty('--frame-aspect');
    visibility();draw();
  }
  let lastTick=-Infinity,scrollFrame=0,scrolling;
  function wheel(state,y){
    const ticks=Math.max(-4,Math.min(4,Math.trunc((y-state.line)/22)));
    const now=performance.now();
    if(!authorized()||!ticks||now-lastTick<32)return;
    const pos=direct()?point(start):positioned?{x:px,y:py}:null;
    if(pos&&send('wheel',ticks,pos)){
      lastTick=now;
      state.line=Math.abs(ticks)===4?y:state.line+ticks*22;
    }
  }
  function stopScroll(){
    if(scrolling?.edge){
      delete track.dataset.edgeScroll;feedback?.drawTicks();
    }
    cancelAnimationFrame(scrollFrame);scrollFrame=0;scrolling=null;
  }
  let wheelSerial=0;
  function advance(s,amount){
    if(s.direction&&Math.sign(amount)!==s.direction){
      // Seal the last unsent total before switching direction.
      dispatchScroll(s,true);
      s.rev++;s.total=s.sent=0;
    }
    s.direction=Math.sign(amount);s.total+=amount;
    if(s.edge)feedback?.drawTicks(s.edge,s.y+=amount/5);
  }
  function dispatchScroll(s,seal=false){
    if(!positioned)return false;
    const unit=s.fine?1:120;
    const pending=Math.trunc((s.total-s.sent)/unit)*unit;
    if(!pending)return false;
    const step=Math.sign(pending)*Math.min(480,Math.abs(pending));
    const sign=capabilities().classicWheel?-1:1;
    const args={x:px,y:py,...(s.axis?{axis:s.axis}:{}),...(s.fine?{wheelDelta:step*sign}:{})};
    if(s.cumulative)Object.assign(args,{gestureId:s.id,directionRev:s.rev,sampleSeq:++s.seq,
      signedTotal:(s.sent+step)*sign,seal});
    if(send('wheel',s.fine?null:step*sign/unit,args)){
      s.sent+=step;s.blocked=0;lastTick=performance.now();
    }else{
      s.blocked||=performance.now();
      if(performance.now()-s.blocked>125){s.total=s.sent;s.blocked=0}
    }
    return Math.abs(s.total-s.sent)>=unit;
  }
  function flushScroll(now){
    scrollFrame=0;
    const s=scrolling;
    if(!s||!controlled||s.lease!==inputLease()||document.hidden)return stopScroll();
    const busy=s.kernel.tick(now);
    const pending=now-lastTick<16?Math.abs(s.total-s.sent)>=(s.fine?1:120):dispatchScroll(s,s.lifted&&!busy);
    if(busy||pending)scrollFrame=requestAnimationFrame(flushScroll);
    else if(s.lifted)stopScroll();
  }
  function scrollMove(y,previous,time,axis){
    if(!authorized()||y===previous)return;
    if(!scrolling){
      const s=scrolling={lease:gestureLease,axis,edge:swipe?.edge,fine:capabilities().fineWheel===true,
        cumulative:capabilities().cumulativeWheel===true,id:++wheelSerial,rev:1,seq:0,total:0,sent:0,
        y:previous-(swipe?.edgeTop||0)};
      s.kernel=scrollKernel(start.timeStamp,v=>advance(s,v));
    }
    const s=scrolling;
    s.kernel.move(y-previous,time);
    if(s.edge){
      const r=padBounds();
      s.kernel.hold(edgeSpeed(y-r.top,r.height,16),time);
    }
    if(!scrollFrame)scrollFrame=requestAnimationFrame(flushScroll);
  }
  function liftScroll(time){
    const s=scrolling;
    if(!s)return;
    s.lifted=true;
    s.kernel.lift(reduceMotion.matches?Infinity:time);
    if(!scrollFrame)scrollFrame=requestAnimationFrame(flushScroll);
  }
  // Extend ownership through blank margins and bottom toolbar gaps. The
  // actual controls still win hit testing, including the splitter.
  function padBounds(){
    const r=track.getBoundingClientRect(),b=work.getBoundingClientRect();
    const bar=$('#bar').getBoundingClientRect(),bottom=Math.min(innerHeight,b.bottom);
    const top=Math.min(r.top,bar.top);
    const left=b.width>r.width*1.5?r.left:b.left;
    return {top,left,width:b.right-left,height:bottom-top,bottom,right:b.right};
  }
  function padContact(e){
    if(full||work.inert||!work.contains(e.target)||
       e.target.closest('#stage,#kbdSheet,#quickBar,.overlay-sheet,.app-wheel,#island'))return false;
    const control=e.target.closest('button,input,textarea,select,a,[role=separator]');
    if(control){
      // Mobile hit testing may snap a finger outside a button onto its DOM
      // target. Test the physical down point before the button can capture it.
      if(e.pointerType!=='touch')return false;
      const rect=control.getBoundingClientRect();
      if(e.clientX>=rect.left&&e.clientX<=rect.right&&e.clientY>=rect.top&&e.clientY<=rect.bottom)return false;
    }
    const b=padBounds();
    return e.clientX>=b.left&&e.clientX<=b.right&&e.clientY>=b.top&&e.clientY<=b.bottom;
  }
  let redirectedTouch;
  work.addEventListener('pointerdown',e=>{
    if(e.isPrimary)redirectedTouch=null;
    if(track.contains(e.target)||!padContact(e))return;
    if(e.pointerType==='touch'&&e.isPrimary)redirectedTouch=e.pointerId;
    e.preventDefault();
    e.stopPropagation();
    down(e,track);
  },true);
  // Chrome can synthesize a click at the snapped target despite pointer
  // capture. Consume only this pad contact, preserving keyboard activation.
  work.addEventListener('click',e=>{
    if(redirectedTouch==null||!e.detail||
       (e.pointerId!==redirectedTouch&&!e.sourceCapabilities?.firesTouchEvents))return;
    redirectedTouch=null;
    e.preventDefault();
    e.stopImmediatePropagation();
  },true);
  let glideFrame=0,glide;
  function stopGlide(){
    cancelAnimationFrame(glideFrame);glideFrame=0;glide=null;
    delete track.dataset.glide;
  }
  function edgeGlide(e,dx,dy){
    const r=padBounds();
    function outward(speed,delta,prior){
      return speed*delta>0||!delta&&speed*prior>0?speed:0;
    }
    const x=outward(edgeSpeed(e.clientX-r.left,r.width),dx,glide?.x);
    const y=outward(edgeSpeed(e.clientY-r.top,r.height),dy,glide?.y);
    if(!x&&!y)return stopGlide();
    const now=performance.now();
    if(!glide)glide={at:now};
    Object.assign(glide,{x,y});
    track.dataset.glide=Math.abs(x)>Math.abs(y)?'vertical':'horizontal';
    track.style.setProperty('--glide-x',(x?x<0?0:r.width:e.clientX-r.left)+'px');
    track.style.setProperty('--glide-y',(y?y<0?0:r.height:e.clientY-r.top)+'px');
    if(!glideFrame)glideFrame=requestAnimationFrame(glideStep);
  }
  function glideStep(now){
    glideFrame=0;
    if(!glide||origin!==track||fingers.size!==1)return stopGlide();
    if(!authorized()||document.hidden)return cancel();
    const dt=Math.max(0,Math.min(48,now-glide.at));
    glide.at=now;
    if(!drag){
      const [,,w,h]=meta.client||[0,0,...meta.size];
      const next={x:clamp(px+glide.x*dt*.52/w,1),y:clamp(py+glide.y*dt*.52/h,1)};
      if(send('move',null,next))trackPointer(next);
    }else if(drag.ready){
      const [,,w,h]=meta.client||[0,0,...meta.size];
      const next={x:clamp(drag.next.x+glide.x*dt*.52/w,1),
        y:clamp(drag.next.y+glide.y*dt*.52/h,1)};
      if(next.x!==drag.next.x||next.y!==drag.next.y)dragTo(next);
    }
    if(glide)glideFrame=requestAnimationFrame(glideStep);
  }
  function dragTo(next){
    if(!authorized()||!capabilities().sustainedMouse)return cancel();
    const pos=direct()?point(start):positioned?{x:px,y:py}:null;
    if(!pos)return cancel();
    const a=drag??={};
    a.next=next;
    function commit(){
      if(!authorized()||!capabilities().sustainedMouse)return cancel();
      clearTimeout(a.timeout);a.timeout=setTimeout(cancel,8200);
      if(a.next&&send('move',null,{...a.next,gestureId:a.gestureId})){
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
    stopScroll();
    if(!fingers.size)return;
    if(!(origin.contains(e.target)||origin===track&&padContact(e))||fingers.size>1||multi||drag){
      cancel();e.stopPropagation();e.preventDefault();
    }
  },true);
  function down(e,node=e.currentTarget){
    syncMode();
    clearSecondary();
    stopPan();stopFollow();
    const pad=node===track&&!full;
    if(fingers.size>=2)return cancel();
    const secondary=e.button===2&&e.pointerType==='mouse';
    if(!meta||(!fingers.size&&e.isPrimary===false)||(!secondary&&e.button!==0)){
      if(fingers.size)cancel();
      return;
    }
    if(transition){
      cancelAnimationFrame(transition.id);
      transition=null;
      if(!followed){zoom=1;x=y=0;draw()}
    }
    clearTimeout(focusTimer);awaitingEdit=null;
    origin=node;
    origin.setPointerCapture(e.pointerId);captures.set(e.pointerId,origin);
    fingers.set(e.pointerId,e);clearTimeout(hold);
    if(fingers.size>1){
      clearPrecision(false);
      delete track.dataset.edgeScroll;feedback?.drawTicks();swipe.edge=null;
      stopGlide();held=false;multi=true;track.classList.remove('drag-on');
      const [cx,cy,gap]=pair();
      two={cx,cy,gap,initial:[...fingers.values()],time:start.timeStamp,tap:!moved};
      const gesture=two;
      if(canFocus()&&gesture.tap)gesture.focusHold=setTimeout(()=>{
        if(two!==gesture||!gesture.tap||!canFocus()||fingers.size!==2)return;
        gesture.kind='focus';gesture.tap=false;focusPointer();
      },220);
      return;
    }
    start=e;moved=multi=held=false;
    const rect=direct()?null:origin.getBoundingClientRect();
    let edge,edgeTop;
    if(pad&&e.pointerType==='touch'&&e.clientY>=rect.top+rect.height*.3&&e.clientY<=rect.bottom){
      const left=track.querySelector('[data-side="left"]').getBoundingClientRect();
      const right=$('#edgeWheel').getBoundingClientRect();
      edgeTop=left.top;
      if(e.clientX>=left.left+16&&e.clientX<=left.right)edge='left';
      else if(e.clientX<=right.right-16&&e.clientX>=right.left)edge='right';
    }
    swipe={line:e.clientY,edge,edgeTop};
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
      track.dataset.edgeScroll=edge;
      feedback?.drawTicks(edge,e.clientY-edgeTop);
      return;
    }
    if(gestureLease&&!secondary)hold=setTimeout(()=>{
      if(!authorized()||moved||multi)return;
      if(!capabilities().sustainedMouse)return;
      held=true;
      if(origin===track)track.classList.add('drag-on');
    },300);
  }
  function move(e){
    if(!fingers.has(e.pointerId))return;
    if(swipe.edge){
      if(!authorized())return cancel();
      const dx=Math.abs(e.clientX-start.clientX),dy=Math.abs(e.clientY-start.clientY);
      if(!moved&&Math.max(dx,dy)<5)return;
      if(moved||dy>=dx){
        const previous=fingers.get(e.pointerId).clientY;
        fingers.set(e.pointerId,e);
        moved=true;
        feedback?.drawTicks(swipe.edge,e.clientY-swipe.edgeTop);
        if(e.clientY!==previous)scrollMove(e.clientY,previous,e.timeStamp);
        return;
      }
      swipe.edge=null;
      delete track.dataset.edgeScroll;
      feedback?.drawTicks();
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
      clearSecondary();
      moved=true;clearTimeout(hold);
      a=old.clientX;b=old.clientY;
    }
    if(multi){
      if(two.kind==='focus')return;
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
        a=two.cx;b=two.cy;d=two.gap;
      }
      if(two.kind==='vertical')return scrollMove(f,b,e.timeStamp);
      if(two.kind==='horizontal'){
        if(capabilities().horizontalWheel)scrollMove(c,a,e.timeStamp,'horizontal');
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
    }else if(authorized()){
      const [,,w,h]=meta.client||[0,0,...meta.size];
      const delta=pointerDelta(dx,dy,e.timeStamp-old.timeStamp,w,h,zoom,displayZoom());
      const travel={x:(drag?.next?.x??px)+delta.x,y:(drag?.next?.y??py)+delta.y};
      const next={x:clamp(travel.x,1),y:clamp(travel.y,1)};
      if(origin===track)edgeGlide(e,dx,dy);
      if(held)return dragTo(next);
      if(!send('move',null,next))return;
      trackPointer(next,travel,e.timeStamp);
      aimPrecision(delta.distance,delta.velocity,e.timeStamp);
      if(!meta.overlay){
        marker.hidden=false;clearTimeout(fade);
        fade=setTimeout(()=>{marker.hidden=true},240);
      }
    }
  }
  function up(e){
    if(!fingers.delete(e.pointerId))return;
    captures.delete(e.pointerId);
    stopGlide();
    clearTimeout(hold);
    if(swipe.edge&&moved){
      liftScroll(e.timeStamp);
      endSwipe();
      gestureLease=origin=start=null;
      return;
    }
    const initial=two?two.initial.find(t=>t.pointerId===e.pointerId):start;
    const slop=two||held||e.timeStamp-start.timeStamp>260?9:5;
    if(Math.hypot(e.clientX-initial.clientX,e.clientY-initial.clientY)>=slop)moved=true;
    clearSecondary();
    if(two){
      clearTimeout(two.focusHold);
      if(two.kind==='focus')clearPrecision(true);
      if(fingers.size===1&&(two.kind==='vertical'||two.kind==='horizontal'))liftScroll(e.timeStamp);
    }
    if(fingers.size)return;
    clearPrecision(true);
    track.classList.remove('drag-on');
    if(drag)return cancel(true);
    if(two){
      if(two.tap&&!moved&&e.timeStamp-two.time<420)tap('right');
    }else if(!moved){
      const duration=e.timeStamp-start.timeStamp;
      if(start.button===2)tap('right');else if(!held&&duration<300)tap('left');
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
  addEventListener('pagehide',stopScroll);
  document.addEventListener('visibilitychange',stopScroll);
  document.addEventListener('pointercancel',stopScroll,true);
  // Chrome emits a document leave immediately after lifting a non-hovering finger.
  document.addEventListener('pointerleave',e=>{
    if(e.pointerType!=='touch'||e.buttons)stopScroll();
  });
  reduceMotion.addEventListener('change',stopScroll);
  split.addEventListener('pointerdown',e=>{if(e.isPrimary&&e.button===0)cancel()});
  function resizeView(){
    stopFollow();
    if(aspectMotion)return;
    if(fingers.size||drag)cancel();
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
  addEventListener('resize',()=>{stopAspectMotion();resizeView()});
  function correct(u,v){
    if(!controlled||drag||fingers.size||!meta)return;
    positioned=true;visibility();
    if(displayZoom()>1&&!anchor&&(u!==px||v!==py))return trackPointer({x:u,y:v});
    px=u;py=v;drawPointer();
  }
  function control(value){
    // A gesture begun while viewing (including a local pinch) must never
    // become input when the lease or a fresh safe frame enables control.
    if(value!==controlled)cancel();
    if(!value&&(followed||transition||awaitingEdit)){unfollow(false);draw()}
    if(!value){
      positioned=false;px=py=.5;
      clearTimeout(fade);clearTimeout(tapTimer);tapAnimation?.cancel();
      clearTimeout(focusTimer);awaitingEdit=null;
    }
    controlled=value;
    visibility();
  }
  return {lens,cancel,reset,remember,correct,control,geometry,preview,typing,frame(m,smooth=false){
    const [width,height]=m.size;
    const entering=m.viewId&&m.viewId!==meta?.viewId;
    if(entering){remember();exitZoom?.cancel();exitZoom=null}
    frameAspect(String(width/height),smooth);
    if(entering){
      const saved=views.get(m.viewId);
      for(const [id,v] of views)if(v.depth>=m.depth&&v.depth>0)views.delete(id);
      cancel();meta=m;
      const b=bounds();
      zoom=saved?.zoom??1;x=(saved?.x??0)*b.w;y=(saved?.y??0)*b.h;
      positioned=false;px=py=.5;

    }
    meta=m;
    editFrame(m);
    visibility();
    draw();
  }};
}

export function tools(cancel,film,keyboard,showSearch,leaveRemote,returnRemote,actor){
  const page=$('#screen'),backdrop=$('.sheet-backdrop'),deck=$('#work'),header=$('.c-top');
  const sheetStack=$('#sheetStack'),homePanel=$('#windowHome');
  const stackParent=sheetStack.parentNode;
  function syncStack(){
    const home=page.classList.contains('landing')&&(dialog||activeMotion);
    const host=home?homePanel:stackParent;
    if(sheetStack.parentNode!==host)host.append(sheetStack);
    homePanel.inert=!!dialog&&!home;
    for(const node of homePanel.querySelectorAll(':scope > #appList,:scope > .window-search-dock'))
      node.inert=!!home&&!!dialog;
  }
  const selector=$('#windowDock'),dockRow=$('#inputBar');
  function placeControls(){
    if(selector.parentNode!==dockRow)$('#more').after(selector);
  }
  placeControls();
  new MutationObserver(placeControls).observe(page,{attributeFilter:['class']});
  // All sheets share the same divider. Measure after the keyboard closes,
  // even if the editor or a nested dialog was the original entry point.
  $('#bar').addEventListener('seamlayout',()=>requestAnimationFrame(measureDeck));
  function measureDeck(){
    if(deck.classList.contains('split-dragging')||$('#bar').getAnimations().some(a=>!a.effect.pseudoElement&&a.playState==='running'))return;
    const row=$('#bar').getBoundingClientRect(),bounds=page.getBoundingClientRect();
    if(!row.width||page.classList.contains('landing')||fullscreen())return;
    const wide=isHorizontalSplit(deck);
    const top=row.top;
    // If the app rail and a window row cannot both fit above the dock,
    // let the picker use the full control area instead of clipping the row.
    const dockHeight=dockRow.offsetHeight;
    if(dockHeight)page.style.setProperty('--dock-height',bounds.bottom-top-dockHeight>=198?dockHeight+'px':'0px');
    page.style.setProperty('--pad-top',(top-bounds.top)+'px');
    page.style.setProperty('--pad-left',wide?(row.left-bounds.left)+'px':'0px');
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
  let dialog,opener,workspaceOpener,drag,suppressClick;
  const pair=$('#pairSheet'),camera=$('#pairCamera'),stage=$('#stage');
  // In a short fullscreen viewport the drawer consumes almost all available height.
  // Keep the viewfinder in the moving page so both columns share its clip and spring.
  const cameraAnchor=camera.nextElementSibling;
  function mountCamera(inside){
    const host=inside?pair:page;
    if(camera.parentNode===host)return;
    const before=inside?pair.firstChild:cameraAnchor;
    if(host.moveBefore)host.moveBefore(camera,before);
    else host.insertBefore(camera,before);
    for(const key of ['left','top','width','height'])camera.style.removeProperty(key);
  }
  function placeCamera(){
    if(camera.hidden)return;
    const home=page.classList.contains('landing'),full=fullscreen();
    const inside=full&&page.clientWidth>page.clientHeight&&sheetStack.offsetTop<160;
    mountCamera(inside);
    if(inside)return;
    const bounds=page.getBoundingClientRect(),r=(home?header:stage).getBoundingClientRect();
    const bottom=full?bounds.top+sheetStack.offsetTop:r.bottom;
    Object.assign(camera.style,{left:r.left-bounds.left+'px',top:r.top-bounds.top+'px',
      width:r.width+'px',height:Math.max(0,Math.min(bounds.bottom,bottom)-r.top)+'px'});
  }
  const cameraSizes=window.ResizeObserver&&new ResizeObserver(placeCamera);
  function showCamera(){
    page.dataset.pairing='';
    camera.hidden=false;
    for(const node of [page,stage,header,sheetStack])cameraSizes?.observe(node);
    addEventListener('resize',placeCamera);
    placeCamera();
  }
  function hideCamera(){
    cameraSizes?.disconnect();
    removeEventListener('resize',placeCamera);
    camera.hidden=true;
    mountCamera(false);
    delete page.dataset.pairing;
    pair.dispatchEvent(new Event('pairhidden'));
  }
  // Share the sheet's spring samples. The header owns the home seam, never the remote stage.
  function cameraPose(p){
    return {opacity:p,height:'calc(var(--home-height) * '+p+' + var(--camera-height) * '+(1-p)+')'};
  }
  function clipSheets(...sheets){
    if(fullscreen()||homePanel.contains(sheetStack))return;
    const shown=sheets.filter(sheet=>!sheet.hidden);
    // Use layout offsets so the silhouette stays fixed while both sheets slide.
    const top=Math.min(...shown.map(sheet=>sheet.offsetTop));
    const left=Math.min(...shown.map(sheet=>sheet.offsetLeft));
    const right=sheetStack.clientWidth-Math.max(...shown.map(sheet=>sheet.offsetLeft+sheet.offsetWidth));
    const bottom=sheetStack.clientHeight-Math.max(...shown.map(sheet=>sheet.offsetTop+sheet.offsetHeight));
    sheetStack.style.setProperty('--sheet-clip',`inset(${top}px ${right}px ${bottom}px ${left}px round var(--sheet-corners))`);
  }
  const reduced=matchMedia('(prefers-reduced-motion: reduce)');
  let activeMotion,releaseGesture;
  const childPose=(p,axis)=>`translate${axis}(${100*p}%)`;
  const parentPose=p=>fullscreen()?childPose(-.28*(1-p),'X'):
    `translateX(${-28*(1-p)}%) scale(${.975+.025*p})`;
  function shadeOf(sheet){
    let shade=sheet.querySelector('.sheet-shade');
    if(!shade){
      shade=document.createElement('div');
      shade.className='sheet-shade';shade.ariaHidden='true';sheet.append(shade);
    }
    return shade;
  }
  function finishMotion(continuing=false){
    if(!activeMotion)return;
    const {animations,child,parent,unlock}=activeMotion;
    activeMotion=null;
    for(const animation of animations)animation.cancel();
    for(const node of [child,parent])if(node){
      node.style.removeProperty('z-index');
      node.hidden=!node.classList.contains('is-shown');
    }
    sheetStack.style.removeProperty('--sheet-clip');
    if(child===pair&&continuing!==true&&!pair.classList.contains('is-shown'))hideCamera();
    unlock?.();
    queueMicrotask(()=>{
      if(!activeMotion){
        syncStack();
        actor.patch({subpage:!!dialog&&dialog.id!=='filmstripTray'&&!page.classList.contains('landing')});
      }
    });
  }
  reduced.addEventListener('change',finishMotion);
  // Vertical travel belongs to the shell, independent of horizontal page changes.
  let drawer;
  function finishDrawer(){
    if(!drawer)return;
    const {animations,done}=drawer;
    drawer=null;
    for(const a of animations)a.cancel();
    done?.();
  }
  reduced.addEventListener('change',finishDrawer);
  function drawerProgress(){
    if(drawer)return 1-Number(getComputedStyle(backdrop).opacity);
  }
  function moveDrawer(exiting,gesture,done,leaving){
    const start=gesture?.progress??drawerProgress()??(exiting?0:1);
    if(drawer){
      if(drawer.done&&drawer.leaving!==dialog){
        drawer.leaving.hidden=true;
        if(drawer.leaving===pair)hideCamera();
      }
      drawer.done=null;
      finishDrawer();
    }
    if(reduced.matches||!sheetStack.animate){done?.();return}
    const end=exiting?1:0,duration=Math.max(100,(exiting?260:330)*Math.sqrt(Math.abs(end-start)));
    const samples=spring(start,end,gesture?.velocity||0,duration).map(p=>clamp(p,1));
    const timing={duration,fill:'both'};
    const animations=[
      sheetStack.animate(samples.map(p=>({transform:childPose(p,'Y')})),timing),
      backdrop.animate(samples.map(p=>({opacity:1-p})),timing)
    ];
    if((leaving||dialog)===pair)
      animations.push(camera.animate(samples.map(p=>({opacity:1-p})),timing));
    const run=drawer={animations,done,leaving};
    Promise.allSettled(animations.map(a=>a.finished)).then(()=>{if(drawer===run)finishDrawer()});
  }
  function slide(child,parent,exiting,gesture){
    const same=activeMotion?.child===child&&activeMotion.parent===parent;
    const resume=same?(child===pair?1-Number(getComputedStyle(camera).opacity):
      parent?new DOMMatrixReadOnly(getComputedStyle(child).transform).m41/Math.max(1,child.offsetWidth):null):null;
    finishMotion(child===pair);
    if(child===pair&&!exiting)showCamera();
    if(!parent&&fullscreen())return moveDrawer(exiting,gesture);
    child.hidden=false;
    if(parent)parent.hidden=false;
    const axis=parent||gesture?.axis==='x'?'X':'Y';
    const start=gesture?.progress??resume??(exiting?0:1),end=exiting?1:0;
    const duration=gesture?Math.max(160,Math.round(300*Math.sqrt(Math.abs(end-start))))
      :parent?exiting?290:340:exiting?260:330;
    const animations=[];
    const run=activeMotion={child,parent,animations};
    if(reduced.matches||!child.animate){finishMotion();return}
    // A single vertical sheet keeps its own rounded silhouette while moving.
    // Stack clipping is only needed for nested/horizontal choreography.
    if(parent||axis==='X')clipSheets(...(parent?[parent,child]:[child]));
    child.style.zIndex='23';
    const pull=gesture?.axis==='y';
    const samples=spring(start,end,gesture?.velocity||0,duration,pull?520:420,pull?42:38);
    const animate=(node,pose)=>animations.push(node.animate(samples.map(p=>pose(clamp(p,1))),
      {duration,fill:'both'}));
    animate(child,p=>({transform:childPose(p,axis)}));
    if(child===pair){
      animate(camera,p=>({opacity:1-p}));
      if(page.classList.contains('landing'))animate(header,cameraPose);
    }
    if(parent){
      animate(parent,p=>({transform:parentPose(p)}));
      animate(shadeOf(parent),p=>({opacity:.12*(1-p)}));
    }
    Promise.allSettled(animations.map(a=>a.finished)).then(()=>{if(activeMotion===run)finishMotion()});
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
      // Hold both pages and their shade at the last painted position while
      // the fullscreen shell leaves. A pending pause alone can advance a frame.
      if(!replacing&&fullscreen()&&activeMotion?.parent){
        for(const animation of activeMotion.animations){
          const time=animation.currentTime;
          animation.pause();
          animation.currentTime=time;
        }
      }else if(!replacing&&dialog!==pair)finishMotion();
      dialog.classList.remove('is-shown');dialog.inert=true;
      const leaving=dialog,focus=workspaceOpener;
      if(!replacing&&!fullscreen())slide(dialog,null,true,releaseGesture);
      dialog.dispatchEvent(new Event('sheetclose'));
      opener?.setAttribute('aria-expanded','false');
      dialog=null;
      if(!replacing){
        syncStack();
        parents.length=0;
        const unlock=()=>{
          presence(backdrop,false);
          header.inert=deck.inert=false;
          if(restore===true)(focus?.id==='extras'?grip:focus)?.focus({preventScroll:true});
        };
        if(fullscreen()){
          moveDrawer(true,releaseGesture,()=>{
            finishMotion();
            leaving.hidden=true;
            if(leaving===pair&&!camera.hidden)hideCamera();
            actor.patch({subpage:false});
            unlock();
          },leaving);
        }else if(leaving===pair&&activeMotion?.child===pair)activeMotion.unlock=unlock;
        else unlock();
      }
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
    if(id!=='filmstripTray'&&!page.classList.contains('landing'))actor.patch({subpage:true});
    const outgoing=dialog,root=workspaceOpener||from,nested=!!outgoing;
    if(nested&&!back)parents.push({id:dialog.id,from:opener,returnFocus:from});
    if(nested&&dialog)dialog.dataset.exit=back?'right':'left';
    close(false,true);
    dialog=$('#'+id);opener=from;workspaceOpener=root;
    dialog.style.removeProperty('--exit-travel');
    delete dialog.dataset.exit;
    if(nested)dialog.dataset.step=back?'back':'forward';
    else delete dialog.dataset.step;
    syncStack();
    measureDeck();
    presence(backdrop,true);
    dialog.hidden=false;dialog.inert=false;dialog.classList.add('is-shown');
    if(nested&&back)slide(outgoing,dialog,true,releaseGesture);
    else slide(dialog,outgoing,false);
    opener?.setAttribute('aria-expanded','true');
    header.inert=deck.inert=true;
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
    if(!dialog)return;
    const action=!fullscreen()&&dialog?.id==='filmstripTray'&&['#keyboard','#more'].find(id=>{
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
    if(!dialog||page.hidden||e.defaultPrevented||e.isComposing||e.keyCode===229)return;
    if(e.key==='Escape'){e.preventDefault();goBack()}
    if(e.key!=='Tab')return;
    const stops=[...(dialog===pair&&!pair.contains(camera)?[$('#startScan')]:[]),...dialog.querySelectorAll('button, input, a[href]')]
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
    if(dialog.matches('#filmstripTray.searching')&&target.closest('.win-index'))return;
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
      if(dx>Math.abs(dy)*1.35&&(parents.length||homePanel.contains(dialog)))d.axis='x';
      else if(dy>Math.abs(dx)*1.35&&d.atTop)d.axis='y';
      else if(Math.abs(dx)>Math.abs(dy)*1.35||Math.abs(dy)>Math.abs(dx)*1.35){endDrag();return}
      else return;
      if(d.sheet===pair)d.origin=1-Number(getComputedStyle(camera).opacity);
      finishMotion();
      d.surface=d.axis==='y'&&fullscreen()?sheetStack:d.sheet;
      if(d.surface===sheetStack){
        d.origin=drawerProgress()||0;
        finishDrawer();
      }
      d.sheet.dataset.dragging='';
      if(d.axis==='y')d.sheet.dataset.pulling='';
      if(d.axis==='x'&&parents.length){
        d.parent=$('#'+parents.at(-1).id);
        d.parent.hidden=false;d.parent.inert=true;d.parent.dataset.preview='';
        clipSheets(d.parent,d.sheet);d.sheet.style.zIndex='23';
      }
    }
    if(event.cancelable)event.preventDefault();
    d.travel=Math.max(0,d.axis==='x'?dx:dy);
    d.samples.push([time,x,y]);
    d.samples=d.samples.filter(([at])=>time-at<=85);
    if(!d.paint)d.paint=actor.queue(()=>{
      if(d!==drag)return;
      d.paint=0;
      const L=Math.min(168,.45*d.height);
      const distance=d.axis==='x'?d.travel:L?L*(1-Math.exp(-.68*d.travel/L)):0;
      d.progress=clamp((d.origin||0)+distance/Math.max(1,d.axis==='x'?d.width:d.height),1);
      if(d.sheet.id==='filmstripTray'&&d.axis==='y')d.owner=actor.send({type:'sheet_drag',value:d.progress});
      d.surface.style.transform=childPose(d.progress,d.axis.toUpperCase());
      if(d.sheet===pair){
        camera.style.opacity=1-d.progress;
        if(page.classList.contains('landing'))Object.assign(header.style,cameraPose(d.progress));
      }
      if(d.axis==='y')d.sheet.style.setProperty('--bar-stretch',Math.min(1,d.travel/72));
      if(d.parent){
        d.parent.style.transform=parentPose(d.progress);
        shadeOf(d.parent).style.opacity=.12*(1-d.progress);
      }else backdrop.style.opacity=String(1-d.progress);
    });
  }
  function endDrag(commit=false){
    if(!drag)return;
    const d=drag;drag=null;
    actor.drop(d.paint);actor.cancel(d.owner);
    if(!d.axis)return;
    d.progress??=0;
    delete d.sheet.dataset.dragging;
    delete d.sheet.dataset.pulling;
    d.sheet.style.removeProperty('--bar-stretch');
    d.surface.style.removeProperty('transform');
    if(d.sheet===pair){
      camera.style.removeProperty('opacity');
      header.style.removeProperty('opacity');
      header.style.removeProperty('height');
    }
    backdrop.style.removeProperty('opacity');
    if(d.parent){
      d.parent.style.removeProperty('transform');
      shadeOf(d.parent).style.removeProperty('opacity');
      delete d.parent.dataset.preview;
    }
    if(!commit)return slide(d.sheet,d.parent,false,d);
    releaseGesture=d;
    if(d.axis==='x')goBack();
    else close(true);
    releaseGesture=null;
  }
  function releaseDrag(x,y,time){
    if(!drag?.axis){endDrag();return}
    const d=drag,[at,px,py]=d.samples[0],horizontal=d.axis==='x';
    const travel=horizontal?x-d.x:y-d.y;
    const speed=(horizontal?x-px:y-py)/Math.max(1,time-at);
    const threshold=horizontal?.30*d.width:Math.min(128,.32*d.height);
    const L=Math.min(168,.45*d.height);
    d.travel=Math.max(0,travel);
    const distance=horizontal?d.travel:L?L*(1-Math.exp(-.68*d.travel/L)):0;
    d.progress=clamp((d.origin||0)+distance/Math.max(1,horizontal?d.width:d.height),1);
    const slope=horizontal?1:L?.68*Math.exp(-d.travel/L):0;
    d.velocity=time-at>100?0:Math.max(-5,Math.min(5,speed*1000*slope/(horizontal?d.width:d.height)));
    suppressClick=d.sheet;
    endDrag(travel>=threshold||(travel>=(horizontal?24:36)&&time-at<=100&&speed>=(horizontal?.55:.75)));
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
    }
  };
  const fullscreen=()=>page.matches(':fullscreen,.immersive');
  let restoreScale,flight,press;
  reduced.addEventListener('change',()=>{if(reduced.matches)flight?.finish()});
  addEventListener('orientationchange',()=>flight?.finish());
  const island=$('#island'),menu=$('#islandMenu');
  function expand(open){
    if(open&&(!fullscreen()||island.hasAttribute('data-kind')))return;
    if(open===island.hasAttribute('data-menu'))return;
    island.toggleAttribute('data-menu',open);
    grip.setAttribute('aria-expanded',String(open));
    island.dispatchEvent(new Event('dockchange'));
  }
  function transition(enter){
    flight?.cancel();
    if(!enter){
      page.classList.remove('immersive');
      restoreScale?.();restoreScale=null;
    }
    const finish=()=>{
      if(enter&&!page.matches('.landing,[hidden]'))page.classList.add('immersive');
      deck.removeAttribute('data-flight');
      flight?.cancel();flight=null;
      measureDeck();
    };
    if(reduced.matches){finish();return}
    const timing={duration:340,easing:'cubic-bezier(.22,.72,.18,1)',
      direction:enter?'normal':'reverse',fill:'both'};
    if(!isHorizontalSplit(deck)){
      const stage=$('#stage'),style=getComputedStyle(stage);
      const start={width:style.width,height:style.height,marginTop:'0px',borderRadius:style.borderRadius};
      const end={width:deck.clientWidth+'px',height:deck.clientHeight+'px',
        marginTop:'-'+getComputedStyle(deck).paddingTop,borderRadius:'0px'};
      deck.setAttribute('data-flight','');
      flight=stage.animate([start,end],timing);
      flight.onfinish=finish;
      return;
    }
    // Keep the right column at its natural width as it leaves the viewport.
    // The video is fitted by the same ResizeObserver as a live divider drag.
    const style=getComputedStyle(deck),right=bar.offsetWidth;
    const start={gridTemplateColumns:style.gridTemplateColumns,paddingLeft:style.paddingLeft,
      paddingTop:style.paddingTop,paddingRight:style.paddingRight};
    const end={gridTemplateColumns:deck.clientWidth+'px '+right+'px',paddingLeft:'0px',
      paddingRight:'0px',paddingTop:'0px'};
    deck.setAttribute('data-flight','');
    flight=deck.animate([start,end],timing);
    flight.onfinish=finish;
  }
  deck.addEventListener('expandview',e=>{
    restoreScale=e.detail;
    transition(true);
  });
  $('#fullscreenEnter').onclick=()=>{
    if(page.matches('.landing,:fullscreen,.immersive')||flight)return;
    deck.dispatchEvent(new CustomEvent('expandview',{detail:()=>{}}));
  };
  $('#exitFull').onclick=()=>{
    expand(false);
    if(!editor.inert)keyboard.toggle(false);
    if(document.fullscreenElement===page)document.exitFullscreen().catch(()=>{});
    else transition(false);
  };
  let wasFull=fullscreen();
  function syncDock(){
    if(page.matches('.landing,[hidden]')&&flight){
      flight.cancel();flight=null;deck.removeAttribute('data-flight');
      restoreScale?.();restoreScale=null;
    }
    if(wasFull===fullscreen())return;
    finishDrawer();
    wasFull=fullscreen();expand(false);
    if(!wasFull){
      if(!editor.inert)keyboard.toggle(false);
      if(restoreScale&&!flight)transition(false);
      measureDeck();
    }
  }
  document.addEventListener('fullscreenchange',syncDock);
  new MutationObserver(syncDock).observe(page,{attributeFilter:['class','hidden']});
  grip.onclick=()=>expand(!island.hasAttribute('data-menu'));
  island.addEventListener('dockback',()=>expand(true));
  function suppress(evt){evt.stopImmediatePropagation()}
  for(const target of [grip,island]){
    target.addEventListener('pointerdown',e=>{
      target.removeEventListener('click',suppress,true);
      if(!fullscreen()||!e.isPrimary||e.button!==0||island.hasAttribute('data-kind'))return;
      press={id:e.pointerId,y:e.clientY};
      e.target.setPointerCapture(e.pointerId);
    });
    target.addEventListener('pointerup',e=>{
      if(press?.id!==e.pointerId)return;
      const dy=e.clientY-press.y;
      press=null;
      if(Math.abs(dy)<9)return;
      island.dispatchEvent(new Event('ratioclose'));
      expand(dy>0);
      target.addEventListener('click',suppress,{capture:true,once:true});
      setTimeout(()=>target.removeEventListener('click',suppress,true),350);
    });
    target.addEventListener('pointercancel',()=>press=null);
  }
  menu.addEventListener('click',e=>{
    if(e.target.closest('button')&&!e.target.closest('#fullRatio'))expand(false);
  });
  page.addEventListener('pointerdown',e=>{
    if(!fullscreen()||!island.hasAttribute('data-menu')||island.contains(e.target)||grip.contains(e.target))return;
    expand(false);
    e.stopPropagation();
  },true);
  document.addEventListener('keydown',e=>{if(e.key==='Escape')expand(false)});
  island.addEventListener('ratiochange',()=>{if(island.dataset.ratio)expand(false)});
  new MutationObserver(()=>{if(island.dataset.kind)expand(false)}).observe(island,{attributeFilter:['data-kind']});
  return {close};
}
