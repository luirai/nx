// Screen-local CSS pixels. All pose samplers use elapsed milliseconds.
const contour=[
  [156.457,0],
  [149.277,67.646], [149.085,134.872], [149.109,140.5],
  [149.603,253.761], [159.121,325.216], [163.47,366.3],
  [161.831,369.499], [138.01,395.881], [122.5,446.293],
  [115.131,470.245], [109.046,503.644], [108.94,544.5],
  [100.928,574.599], [92.36,607.485], [92.596,637.5],
  [92.664,646.056], [93.113,665.78], [102.5,680.853],
  [112.374,696.706], [126.6,698.819], [133.5,698.822],
  [154.983,698.83], [162.046,681.518], [163.108,679.5],
  [171.299,663.934], [168.4,643.675], [179.2,621],
  [177.077,647.884], [177.959,671.404], [178.099,673.5],
  [179.182,689.663], [181.853,719.75], [194.231,738.5],
  [198.6,745.119], [210.031,758.689], [230.5,758.998],
  [245.857,759.229], [258.48,751.722], [265.447,740.5],
  [275.077,724.987], [274.09,705.9], [274.121,702.5],
  [274.281,684.881], [270.87,663.211], [277.95,626.45],
  [281.272,635.586], [284.609,677.125], [299.959,709.5],
  [307.938,726.331], [320.586,739.786], [340.5,739.42],
  [352.384,739.201], [369.649,733.865], [377.955,713.5],
  [385.134,695.896], [381.995,674.623], [381.024,665.5],
  [379.73,653.334], [373.318,619.652], [372.859,591.5],
  [372.477,568.084], [377.337,557.894], [377.72,555],
  [384.939,562.151], [408.265,594.15], [442.5,594.916],
  [453.057,595.153], [467.258,591.786], [478.129,580.5],
  [483.888,574.522], [489.658,565.468], [489.276,553.5],
  [488.873,540.888], [483.087,533.463], [473.211,523.5],
  [448.085,498.153], [441.738,479.119], [436.5,463.964],
  [426.466,434.936], [416.561,420.214], [408.093,408.5],
  [389.933,383.38], [367.406,363.796], [364.92,363.65],
  [364.707,356.323], [360.035,325.568], [362.004,261.5],
  [363.493,213.047], [368.403,169.442], [374.087,129.5],
  [381.852,74.939], [393.065,28.546], [398.991,0]
];
const clamp=x=>Math.max(0,Math.min(1,x));
const mix=(a,b,t)=>a+(b-a)*t;
const smooth=t=>(t=clamp(t),t*t*(3-2*t));
const step=(t,a,b)=>smooth((t-a)/(b-a));
const pulse=(t,a,b,c,d)=>step(t,a,b)*(1-step(t,c,d));
const deg=Math.PI/180;
export const timings=Object.freeze({picker:1520,notification:600,dock:600});

// Joint offsets in the 1024-unit view box. Both control handles move
// with their knot, preserving the tangent and fingertip roundness.
const joints=contour.map(([x,y],i)=>{
  const [u,v] = contour[3*Math.round(i/3)];
  const curl = step(v,435,675);
  // Rotate the thumb pad and its tangent handles together about the basal joint.
  const thumb = i>=62&&i<=79;
  return [x,y,.105*(255-u)*curl,curl*(5-17*Math.exp(-(((u-241)/70)**2))),thumb];
});
// Cut only the two wrist transition cubics at y = 380 using de Casteljau.
// Preserve the palm and every fingertip below the cut.
const wristY=380;
function cut(q){
  const layer=(p,t)=>p.slice(1).map(([x,y],i)=>[mix(p[i][0],x,t),mix(p[i][1],y,t)]);
  let t=.4,a,b,c;
  for(let i=0;i<9;i++){
    a=layer(q,t);b=layer(a,t);c=layer(b,t)[0];
    if(Math.abs(c[1]-wristY)<1e-11)break;
    t=clamp(t-(c[1]-wristY)/(3*(b[1][1]-b[0][1])));
  }
  return [c,b[1],a[2],q[3]];
}

// The parameter z is height above the wrist. Derivatives of x(z) come
// directly from the retained palm edge, independent of its Bézier speed.
function boundary([[x,y],[u,v],[a,b]]){
  const dx=3*(u-x),dy=3*(v-y);
  return {x,y,m:-dx/dy,k:6*((x-2*u+a)*dy-(y-2*v+b)*dx)/(dy**3)};
}

// On each interval x'' varies linearly. Its two integrals give an exact
// cubic. Carry position, slope and second derivative to the next interval.
// There are no line segments or independently rotated pieces at the wrist.
function integrate(edge,h,next){
  const {x,y,m,k,points}=edge;
  const v=m+h*(k+next)/2;
  const u=x+m*h+h*h*(2*k+next)/6;
  points.push([x+h*m/3,y-h/3],[u-h*v/3,y-2*h/3],[u,y-h]);
  edge.x=u;edge.y=y-h;edge.m=v;edge.k=next;
}
function transition(q,slope=0){
  const edge={...boundary(q),points:[q[0]]};
  const h=15.5;
  // Smoothly relax the two unequal palm slopes to a common tangent.
  const k=-((edge.m-slope)/h+edge.k/2)/1.85;
  for(const weight of [1,.6,.25,0])integrate(edge,h,k*weight);
  return edge;
}
function forearm(left,right,length,bow,anchor){
  // Start along the chord minus the outward tangent of a shallow arch.
  const chord=anchor==null?0:anchor-(transition(left).x+transition(right).x)/2;
  const tangent=anchor==null?0:chord/length-.16;
  const a=transition(left,tangent),b=transition(right,tangent);
  const radius=(b.x-a.x)/2;
  const n=24,h=length/n;
  // A single centreline, with curvature eased in at the wrist and out
  // behind the seam. The two envelopes compensate for the projected width.
  const slope=Math.max(-.49,Math.min(.49,2*bow/length));
  const profile=Array.from({length:n+1},(_,i)=>smooth(Math.min(i,n-i)/5));
  // In local coordinates the outside is always left. Interpolate the
  // shoulder independently of the elbow, then mirror the whole silhouette.
  const offset=anchor==null?0:anchor-(a.x+b.x)/2;
  // Symmetric curvature contributes half the total slope change to
  // the mean slope. Solve for the anchor without reversing curvature.
  const turn=anchor==null?slope:2*(offset/length-tangent);
  const gain=turn/(h*profile.reduce((s,v)=>s+v,0));
  // The root is wider than the wrist. Spread the growth across the
  // visible length, keeping both derivatives continuous at the transition.
  const width=radius*(1.32*Math.sqrt(1+slope*slope)-1);
  // Compensate for foreshortening at the steepest part of the reach.
  // The width bump and its first two derivatives vanish at both ends.
  const bulge=radius*Math.min(.94,Math.hypot(1,1.55*offset/length)-1);
  for(let i=1;i<=n;i++){
    const bend=profile[i]*gain;
    const u=i/n;
    const widen=u*(1-u)*(width*60*(1-2*u)+bulge*384*(1-5*u*(1-u)))/(length*length);
    integrate(a,h,bend-widen);
    integrate(b,h,bend+widen);
  }
  return [a.points.reverse(),b.points];
}

// Use trace for a fixed arm. Extension and bow use view box units.
export function handPoints({side='left',pinch=0,extension=0,bow=0,anchor,trace=false}={}){
  const k=clamp(pinch),a=k*13*deg,ca=Math.cos(a),sa=Math.sin(a);
  let pts=joints.map(([x,y,dx,dy,thumb])=>thumb
    ?[391+ca*(x-391)-sa*(y-421),421+sa*(x-391)+ca*(y-421)]
    :[x+k*dx,y+k*dy]);
  if(!trace){
    const left=cut(pts.slice(6,10)),right=cut(pts.slice(81,85).reverse());
    const [outer,inner]=forearm(left,right,wristY-62+Math.max(0,extension),bow,anchor);
    pts=[...outer,...left.slice(1),...pts.slice(10,81),...right.slice(1).reverse(),...inner];
  }
  return side==='right'?pts.map(([x,y])=>[1024-x,y]):pts;
}
export function handPath(options){
  const points=handPoints(options);
  return 'M'+points[0].join(' ')+'C'+points.slice(1).map(q=>q.join(' ')).join(' ')+'Z';
}
export function canvasPath(options){
  const points=handPoints(options), path=new Path2D();
  path.moveTo(...points[0]);
  for(let i=1;i<points.length;i+=3)path.bezierCurveTo(...points[i],...points[i+1],...points[i+2]);
  path.closePath();
  return path;
}

function bezierTime(t,x1,y1,x2,y2){
  if(t<=0||t>=1)return clamp(t);
  const cubic=(u,a,b)=>3*u*(1-u)*((1-u)*a+u*b)+u**3;
  let lo=0,hi=1;
  for(let i=0;i<17;i++){
    const mid=(lo+hi)/2;
    if(cubic(mid,x1,x2)<t)lo=mid;else hi=mid;
  }
  return cubic((lo+hi)/2,y1,y2);
}
function ease(t,whip){
  return whip?bezierTime(t,.22,.71,.48,1):bezierTime(t,.32,0,.2,1);
}
function keyPose(list,t){
  let i=1;
  while(i<list.length-1 && t>list[i][0])i++;
  const a=list[i-1],b=list[i];
  const f=ease((t-a[0])/(b[0]-a[0]),a[0]>=.68&&a[0]<.90);
  const [,x,y,angle,opacity,sx,sy]=a.map((v,j)=>mix(v,b[j],f));
  return {x,y,angle,opacity,sx,sy};
}
function hermite(track,t){
  const i=track.findIndex(([end])=>t<=end);
  if(i<0)return track.at(-1)[1];
  if(!i)return track[0][1];
  const [a,x,v=0]=track[i-1],[b,y,w=0]=track[i],q=(t-a)/(b-a);
  return mix(x,y,smooth(q))+(b-a)*q*(1-q)*(v*(1-q)-w*q);
}
const pose=(t,x,y,angle=0,opacity=1,sx=1,sy=1)=>[t,x,y,angle,opacity,sx,sy];
const aim=(x,c)=>Math.max(-4.5,Math.min(4.5,(x-c)/28));

export const handSide=(targetX,centerX)=>targetX<centerX?'left':'right';

const palmSize=width=>Math.max(46,Math.min(50,width/8));
function shoulder(width,x){
  return Math.max(42,Math.min(width-42,x));
}

function picker(ms,{width,center:c,seam,frame:f,app,delay=160}){
  const t=clamp((ms-delay)/1360);
  const x=app.left+app.width/2,y=app.top+8,side=handSide(x,c);
  const d=side==='left'?-1:1;
  const size=palmSize(width),rootX=shoulder(width,x);
  // Choose the hand once, before the glance. The search stays on its side.
  const locate=delta=>c+d*Math.min(width/2-size*.43,Math.max(0,Math.abs(x-c)+delta));
  const feel=Math.min(app.top-6,seam+size*1.48);
  const tx=rootX,ty=Math.min(seam-11,f.top+f.height-5);
  const lx=f.left+f.width*.53,ly=f.top+f.height*.5-app.height/2+8;
  const hold=pose(.61,x,y,3*d);
  const charge=at=>pose(at,x,y+8,d*10,1,1.035,.975);
  const cross=pose(.775,tx,ty,-6*d,1,.99,1.02);
  const hand=keyPose([pose(0,locate(-10),seam-8,d*3),pose(.14,locate(-10),seam+29,d*4),
    pose(.29,locate(-7),feel-13,d*9),pose(.41,locate(6),feel+4,-d*3),
    pose(.49,locate(4),feel+2,-d*2),hold,charge(.663),charge(.68),cross,
    pose(.85,tx,seam-34,-7*d,0),pose(1,x,seam-8,0,0)],t);
  const icon=keyPose([pose(0,x,y),pose(.59,x,y),hold,charge(.663),charge(.68),cross,
    pose(.835,(tx+lx)/2+13*d,(ty+ly)/2-20,-7*d,1,.94,1.08),
    pose(.90,lx,ly,0,1,1.07,1.04),pose(1,lx,ly,0,0,1.78,1.64)],t);
  const pinch=pulse(t,.605,.663,.691,.75);
  // Unfold from the shoulder before reaching sideways. Reverse on lift.
  const reach=step(hand.y-seam,Math.min(size*1.08,(y-seam)*.5),Math.min(size*2.1,y-seam));
  Object.assign(hand,{size,side,pinch,rootX,clip:seam,sx:1,sy:1,
    x:mix(rootX,hand.x,reach),angle:0});
  if(t>=.61&&t<=.775)icon.x=hand.x;
  const target=mix(x,hand.x,step(t,.14,.23));
  const smile=pulse(t,.775,.845,.90,1),release=delay+1360*.775;
  const eyes={opacity:1-pulse(ms,95,delay,release,release+96),dx:aim(target,c)*step(ms,0,95)*(1-step(t,.65,.775)),
    dy:2*pulse(ms,0,95,delay+850,release),
    lid:1-.41*pulse(ms,45,122,delay+15,delay+150)-.17*pinch,smile,
    light:smile,blink:0};
  return {hands:[hand],icon,eyes,mouth:smile,detached:t>=.775,done:t===1};
}

function airborne({origin,center,seam,app}){
  return origin==='dock'||Math.abs(app.left+app.width/2-center)<=35||app.top+8>seam+68;
}

function shortArm(ms,o){
  const {center:c,app,frame}=o;
  const right=handSide(app.left+app.width/2,c)==='right';
  if(!right)return leftShoulder(ms,o);
  const mirror=r=>({...r,left:2*c-r.left-r.width});
  const state=leftShoulder(ms,{...o,app:mirror(app),frame:mirror(frame)});
  const hand=state.hands[0];
  hand.side='right';hand.rootX=2*c-hand.rootX;
  for(const node of [hand,state.icon]){
    node.x=2*c-node.x;node.angle=-node.angle;
  }
  state.eyes.dx=-state.eyes.dx;
  return state;
}
function leftShoulder(ms,o){
  const {origin,center:c,seam,app,frame:f}=o;
  const dock=origin==='dock',ix=app.left+app.width/2,iy=app.top+8;
  const lifted=airborne(o),lag=lifted?36:0;
  const reachSize=Math.min(36,c*.24),size=palmSize(o.width),shoulder=Math.max(58,Math.min(c-28,ix));
  const beat=m=>!lifted||m===600?m:m<180?120+m*96/180:m+lag;
  const contact=beat(180),detach=beat(372),flight=132;
  const rx=lifted?-19:ix-shoulder,ry=lifted?reachSize+14:iy-seam-2;
  const radius=Math.hypot(rx,ry),full=radius+2;
  const angle=-Math.atan2(rx,ry)/deg,rate=(-18-angle)/174;
  const track=values=>values.map(([m,...v])=>[beat(m),...v]);
  const turn=track([[0,angle*.78],[180,angle],[222,angle+21*rate,rate],
    [354,-18-21*rate,rate],[396,-18],[498,-9],[600,-9]]);
  const reach=track([[0,0],[180,radius],[216,full],[390,full*.49,-full*.00175],[498,0],[600,0]]);
  const grip=track([[0,1],[180,1],[216,.95],[240,1.02],[300,1],[372,1],[444,.94],[600,.94]]);
  const tip=t=>{
    const a=hermite(turn,t)*deg,r=hermite(reach,t);
    return [shoulder-r*Math.sin(a),seam+r*Math.cos(a)];
  };
  const [x,y]=tip(ms),[cx,cy]=tip(contact),[sx,sy]=tip(detach);
  const scale=hermite(grip,ms),pinch=pulse(ms,beat(147),beat(216),beat(318),detach);
  const hand={x,y,angle:hermite(turn,ms),sx:1,sy:1,side:'left',size,pinch,rootX:shoulder,
    bow:18*pinch-30,clip:seam,opacity:pulse(ms,beat(26),beat(80),beat(414),beat(498))};
  let icon;
  if(ms<contact){
    const q=clamp(ms/contact),u=dock?1-(1-q)**2.2:smooth(q),arc=4*u*(1-u);
    const lift=lifted?Math.max(0,Math.min(20,Math.min(iy,cy)-seam-12)):1;
    const s=dock ? .85+.19*u:1;
    icon={x:mix(ix,cx,u)-(dock?24*arc:0),y:mix(iy+(dock ? .15*(app.height/2-8):0),cy,u)-(dock?0:lift*arc),
      angle:-2*u-(dock?6*arc:0),sx:s,sy:s,opacity:1};
  }else if(ms<=detach){
    const s=scale+(dock ? .04*Math.max(0,1-(ms-contact)/36):0);
    icon={x,y,angle:hermite([[contact,-2],[beat(216),-7],[detach,4]],ms),sx:s,sy:s,opacity:1};
  }else{
    const t=clamp((ms-detach)/flight),k=smooth(t),u=1-t;
    const [px,py]=tip(detach-1),lx=f.left+f.width/2,ly=f.top+f.height/2-(app.height/2-8)*.56;
    icon={x:mix(sx,lx,t**3*(4-3*t))+(sx-px)*flight*t*u*u,
      y:mix(sy,ly,k)+(sy-py)*flight*t*u*u,angle:4*(1-k),sx:1-.44*k,sy:1-.44*k,opacity:Math.min(1,u*3)};
  }
  const smile=pulse(ms,beat(225),beat(300),beat(396),600);
  const eyes={dx:hermite([[0,0],[64,aim(c+.6*(ix-c),c)],[contact,aim(cx,c)],
      [360+lag,aim(sx,c)],[414+lag,aim(c+.65*(sx-c),c)],[460+lag,0]],ms),
    dy:hermite([[0,0],[64,lag?2.8:1.5],[contact,2],[360+lag,1.6],[414+lag,-1.6],[460+lag,-2],[600,0]],ms),
    lid:1,blink:pulse(ms,detach-26,detach+5,detach+11,detach+54),smile:.2*smile,
    light:pulse(ms,contact-40,contact+15,detach+55,600)};
  return {hands:[hand],icon,eyes,mouth:smile,detached:ms>=detach,done:ms>=600};
}

// Reuse the same polar contact track for a return to the dock, with a
// soft landing in the last 64 ms. The default dock action still opens a window.
function returnToDock(ms,o){
  const remaining=Math.max(0,600-ms);
  const t=remaining<64?remaining*smooth(remaining/64):remaining;
  const state=shortArm(t,o);
  const k=step(ms,384,600);
  const {icon,eyes}=state;
  icon.sx=icon.sy=icon.sx+.15*k;
  icon.y-=.15*(o.app.height/2-8)*k;
  eyes.dx=mix(eyes.dx,aim(icon.x,o.center),step(ms,320,410))*(1-step(ms,548,600));
  eyes.dy=mix(eyes.dy,2.5,step(ms,340,422))*(1-step(ms,548,600));
  eyes.blink=pulse(ms,470,496,508,546);
  eyes.smile=pulse(ms,310,382,450,552);
  state.mouth=pulse(ms,280,405,488,600);
  state.detached=ms>=384;state.done=ms>=600;
  return state;
}

// The icon pivot is its horizontal center, 8 CSS pixels below its top.
export function sampleRig(ms,options){
  const o={center:options.width/2,...options};
  if(o.reducedMotion)return {...neutral(),done:true,detached:true};
  if(!['picker','notification','dock'].includes(o.origin))throw new RangeError('Unknown origin');
  if(!o.app?.width||!o.frame?.width||o.width<200||
     (o.origin==='picker'?o.app.top-o.seam<20:o.center*.24<32||o.seam<=0||o.seam+Math.min(36,o.center*.24)*1.6>(o.height??Infinity))){
    return {...neutral(),done:true,detached:true};
  }
  if(o.origin==='dock'&&o.toDock)return returnToDock(Math.max(0,ms),o);
  return (o.origin==='picker'?picker:shortArm)(Math.max(0,ms),o);
}

// The host supplies monotonic milliseconds, a uniform random draw when scheduling
// a blink, and a snapshot of the visible surface. No browser clock is read here.
const priority={
  subpage_hidden:100,reconnecting:90,local_input:80,resuming:80,
  notify_tap_composer:75,picker:70,notify_toss:70,dock_toss:70,
  sheet_drag:60,carousel_drag:55,composer_send:50,notify_peel:45,
  composer_focus:40,recovered:30,gaze:20,idle:0
};
const durations={composer_send:390,notify_peel:320,recovered:480,gaze:360};
const transfer=mode=>['picker','notify_toss','dock_toss','notify_tap_composer'].includes(mode);
const drag=mode=>mode==='sheet_drag'||mode==='carousel_drag';
const follow=value=>Math.sin(Math.max(-1,Math.min(1,value||0))*Math.PI/2);
const nextBlink=(now,random)=>now+3500+2500*clamp(random);
const neutral=()=>({hands:[],icon:null,eyes:{dx:0,dy:0,lid:1,blink:0,smile:0,light:0},
  mouth:0,detached:false,done:false});
const rect=r=>r&&[r.left,r.top,r.width,r.height].every(Number.isFinite)&&r.width>0&&r.height>0;
const box=({left,top,width,height})=>({left,top,width,height});

function baseMode(c){
  if(c.hidden||c.subpage||c.invalid)return 'subpage_hidden';
  if(c.reconnecting)return 'reconnecting';
  if(c.localInput)return c.resuming?'resuming':'local_input';
  return c.composer?'composer_focus':'idle';
}

function allowed(c,mode){
  if(c.reduced||priority[baseMode(c)]>priority[mode])return false;
  if((mode==='composer_send'&&!c.composer)||(c.composer&&drag(mode)))return false;
  if(transfer(mode)&&mode!=='notify_tap_composer'&&(c.composer||c.wide))return false;
  return true;
}

export function createCharacter(now=0,context={},random=.5){
  return {context:{...context},mode:baseMode(context),since:now,serial:0,action:null,
    blinkAt:nextBlink(now,random)};
}

function selection(c,event){
  const {origin,app,frame}=event;
  if(!rect(app)||!rect(frame)||!(c.width>=200)||!Number.isFinite(c.width))return null;
  const direct=origin==='notification'&&(c.composer||event.composing);
  const mode=direct?'notify_tap_composer':origin==='picker'?'picker':
    origin==='notification'?'notify_toss':origin==='dock'?'dock_toss':null;
  if(!mode||!allowed(c,mode))return null;
  const o={width:c.width,height:c.height,center:c.center??c.width/2,seam:c.seam,
    origin,app:box(app),frame:box(frame)};
  if(!Number.isFinite(o.center)||o.center<=0||o.center>=o.width)return null;
  if(direct)return {mode,o,duration:360,releaseAt:360};
  if(!Number.isFinite(o.seam)||o.seam<=0||sampleRig(0,o).done)return null;
  if(mode==='picker')return {mode,o,duration:timings.picker,releaseAt:160+1360*.775};
  const lag=airborne(o)?36:0;
  return {mode,o,duration:timings[origin],releaseAt:420+lag};
}

// A change of serial invalidates every completion from the previous owner.
// An unaccepted selection has no visual owner. Its media must proceed immediately.
export function updateCharacter(state,event,now,random=.5){
  let {context,action,serial,blinkAt}=state;
  const type=event.type;
  if(type==='context'){
    context={...context,...event.patch};
    if(action&&(!allowed(context,action.mode)||event.reset||
        context.wide!==state.context.wide||context.layoutKey!==state.context.layoutKey))action=null;
  }else if(type==='cancel'){
    if(!action||event.serial!==serial)return state;
    action=null;
  }else if(type==='tick'){
    if(now>=blinkAt+170){
      blinkAt=nextBlink(blinkAt,random);
      if(blinkAt<=now)blinkAt=nextBlink(now,random);
    }
  }else{
    const selected=type==='select'?selection(context,event):null;
    const mode=type==='select'?selected?.mode:type;
    if(!Object.hasOwn(priority,mode)||!allowed(context,mode))return state;
    if(action&&priority[action.mode]>priority[mode]&&!(transfer(action.mode)&&transfer(mode)))return state;
    if(type==='select')action=selected;
    else if(drag(mode)){
      const value=follow(event.value);
      if(action?.mode===mode)return {...state,action:{...action,value}};
      action={mode,value,duration:Infinity};
    }else if(Object.hasOwn(durations,mode)){
      action={mode,duration:durations[mode],value:Math.max(-1,Math.min(1,event.value||0))};
      if(mode==='gaze'&&Number.isFinite(event.vertical))action.vertical=follow(event.vertical);
    }else return state;
  }
  const mode=action?.mode??baseMode(context);
  const changed=mode!==state.mode||action!==state.action||context.reduced!==state.context.reduced||
    (!action&&context.composer!==state.context.composer)||
    context.layoutKey!==state.context.layoutKey||context.wide!==state.context.wide||event.reset;
  if(changed)blinkAt=nextBlink(now,random);
  const focused=mode==='composer_focus'&&state.context.composer;
  const since=changed?now-(focused?180:0):state.since;
  return {context,action,mode,serial:serial+(changed?1:0),since,blinkAt};
}

function directFlight(ms,{app,frame,center}){
  const state=neutral(),t=clamp(ms/360);
  const u=bezierTime(t,.34,.04,.24,1);
  const a=clamp(u/.57),b=clamp((u-.57)/.43),p=.64*a+.36*b;
  const size=1+.08*a-.46*b;
  const x=app.left+app.width/2,y=app.top+app.height/2;
  state.icon={x:mix(x,frame.left+frame.width/2,p),
    y:mix(y,frame.top+frame.height*.42,p)-(app.height/2-8)*size,
    sx:size,sy:size,angle:0,opacity:1-b};
  state.eyes.dx=aim(x,center)*pulse(t,0,.16,.38,.84);
  state.eyes.dy=1.8-3.8*pulse(t,0,.4,.68,1);
  state.eyes.light=pulse(t,.47,.72,.8,1);
  state.detached=state.done=t===1;
  return state;
}

// Interpolate the resting grip and the smile in a 28 by 14 view box.
export function mouthCurve(value){
  const t=clamp(value);
  return 'M'+(2+4.5*t)+' '+(7-t)+' Q14 '+(7+4*t)+' '+(26-4.5*t)+' '+(7-t);
}

// Coordinates are CSS pixels relative to each pupil's resting centre.
export function eyePair(name,ms,{dx=0,dy=0,blink=0,smile=0,lid=1}={},gap=26,wide=false){
  const search=name==='reconnecting_search',peek=name==='curious_peek';
  if(search)dx=4*Math.sin(ms*Math.PI/1550);
  if(peek)dx=6*(pulse(ms,610,880,1100,1480)-pulse(ms,0,280,550,850));
  if(name==='blink'||name==='double_blink')
    blink=Math.max(blink,pulse(ms,0,52,74,156),name==='double_blink'?pulse(ms,195,245,268,356):0);
  const limit=wide?Math.min(2,Math.max(0,(gap-17)/2)):11.5;
  dx=Math.max(-limit,Math.min(limit,dx));
  return [-1,1].map(side=>{
    const depth=side*dx/(peek?6:11);
    const perspective=1+depth*(peek?.04:depth>0?.07:.05);
    let scaleX=perspective,scaleY=perspective*lid,upperLid=0,lowerLid=0,arcSmile=smile,tilt=0;
    let x=dx,y=dy;
    switch(name){
      case 'sleepy': upperLid=.49;tilt=-side*6;break;
      case 'perk_up': scaleX=1.15;scaleY=1.23;y=-.7;break;
      case 'focus_zoom': x=-side*1.45;upperLid=.25;lowerLid=.13;tilt=-side*9;break;
      case 'wink': arcSmile=side<0?1:0;scaleY=side>0?.83:1;break;
      case 'happy_arc': arcSmile=1;x=y=0;break;
      case 'look_down': y=2;break;
      case 'look_up_send': y=dy||-2.3;scaleX=.94;break;
      case 'pc_busy_watch': y=-1.55;lowerLid=.09;break;
      case 'confused': scaleX=scaleY=side<0?.72:1.2;tilt=side*13;y=-side*.8;break;
      case 'reconnecting_search': upperLid=.12;y=-.6;break;
      case 'locked_rest': scaleX=1.24;scaleY=.16;x=y=0;break;
    }
    scaleY=Math.max(.14,scaleY*(1-blink*(1-arcSmile)));
    const halfHeight=wide?3.6:Math.min(5,gap*.25);
    const room=Math.max(0,(wide?11:gap/2)-halfHeight*scaleY-4.8*Math.abs(Math.sin(tilt*deg))-.6);
    return {dx:x,dy:Math.min(room,Math.max(-room,y)),scaleX,scaleY,upperLid,lowerLid,arcSmile,tilt};
  });
}

// Sample before retiring an action. Handle release before done, even after a
// dropped frame. wakeAt is an absolute deadline, Infinity means no timer.
export function sampleCharacter(state,now){
  const {context:c,action,mode,since,blinkAt,serial}=state;
  const ms=Math.max(0,now-since),hidden=mode==='subpage_hidden';
  const moving=!hidden&&!c.reduced;
  let pose=neutral(),continuous=false,wakeAt=Infinity;
  if(moving&&action&&transfer(mode)){
    pose=mode==='notify_tap_composer'?directFlight(ms,action.o):sampleRig(ms,action.o);
    if(mode==='picker'&&ms<160+1360*.61)pose.icon=null;
    if(pose.done){pose.icon=null;pose.hands=[]}
  }else if(moving){
    const e=pose.eyes;
    if(mode==='composer_focus')e.dy=1.8*step(ms,0,180);
    if(mode==='composer_send'){
      e.dy=1.8-4*pulse(ms,0,120,220,390);
      e.blink=pulse(ms,203,248,260,326);
      e.light=pulse(ms,95,205,275,380);
    }
    if(mode==='notify_peel'||mode==='gaze'){
      const look=pulse(ms,0,85,145,action.duration);
      e.dx=4*action.value*look;
      e.dy=action.vertical==null?(c.composer?1.8:0)-1.5*look:2*action.vertical*look;
    }
    if(mode==='carousel_drag')e.dx=4.5*action.value;
    if(mode==='sheet_drag')e.dy=2.7*action.value;
    if(mode==='reconnecting'){e.dy=-.6;e.lid=.78}
    if(mode==='resuming'){e.light=1-step(ms,90,310);e.lid=1+.09*e.light}
    if(mode==='recovered')e.smile=pose.mouth=pulse(ms,0,134,263,480);
    continuous=mode==='composer_focus'&&ms<180||mode==='resuming'&&ms<310;
  }
  if(moving&&!action){
    pose.eyes.blink=pulse(now,blinkAt,blinkAt+58,blinkAt+77,blinkAt+170);
    if(now<blinkAt)wakeAt=blinkAt;
    else continuous=true;
  }
  if(c.pill||c.composer||c.localInput)pose.mouth=0;
  if(action)pose.done=ms>=action.duration;
  return {...pose,mode,serial,hidden,release:action?.releaseAt!=null&&ms>=action.releaseAt,
    animate:continuous||!!action&&!drag(mode)&&!pose.done,wakeAt};
}

// Upper boundary of the sheet, in screen coordinates. Return the tangent
// as well as the height so the two roots also blend on circular shoulders.
function rim(x,width,seam,r){
  const dx=x<r?x-r:x>width-r?x-width+r:0;
  if(!dx||!r)return {y:seam,tx:1,ty:0};
  const ty=Math.max(-1,Math.min(1,dx/r)),tx=Math.sqrt(1-ty*ty);
  return {y:seam+r*(1-tx),tx,ty};
}
const lerpPoint=(a,b,t)=>[mix(a[0],b[0],t),mix(a[1],b[1],t)];
function splitCurve([a,b,c,d],t){
  const e=lerpPoint(a,b,t),f=lerpPoint(b,c,t),g=lerpPoint(c,d,t);
  const j=lerpPoint(e,f,t),k=lerpPoint(f,g,t),m=lerpPoint(j,k,t);
  return [[a,e,j,m],[m,k,g,d]];
}
function pointAt([a,b,c,d],t){
  const u=1-t;
  return [0,1].map(i=>u*u*u*a[i]+3*u*t*(u*b[i]+t*c[i])+t*t*t*d[i]);
}
const distance=(a,b)=>Math.hypot(a[0]-b[0],a[1]-b[1]);

// Traverse from a hidden end to the first crossing, then trim a short
// length of the exposed edge. The new cubic leaves the sheet tangent
// and arrives tangent to the retained contour, including while retracting.
function root(curves,edge,direction,radius){
  let hit,prev=curves[0][0],travel=0;
  const height=p=>p[1]-edge(p[0]).y;
  for(let i=0;i<curves.length;i++){
    const q=curves[i];
    const count=Math.max(3,Math.ceil(distance(q[0],q[3])/.8));
    for(let j=1;j<=count;j++){
      let t=j/count;
      const p=pointAt(q,t);
      if(!hit&&height(p)>0){
        let lo=(j-1)/count,hi=t;
        for(let k=0;k<13;k++){
          const mid=(lo+hi)/2;
          if(height(pointAt(q,mid))>0)hi=mid;else lo=mid;
        }
        hit=pointAt(q,hi);prev=hit;
      }
      if(hit){
        const ds=distance(p,prev);
        if(travel+ds>=radius||height(p)<0){
          if(height(p)<0)return null;
          t=Math.max(0,t-(travel+ds-radius)/Math.max(.0001,ds)/count);
          const [,rest]=splitCurve(q,t);
          const [end,next]=rest;
          const len=Math.max(1e-9,distance(end,next));
          const offset=radius*edge(hit[0]).tx;
          const x=hit[0]-direction*offset;
          const {y,tx,ty}=edge(x);
          const start=[x,y];
          const handle=Math.min(radius*.58,distance(start,end)*.49);
          const ctrl1=[x+direction*tx*handle,y+direction*ty*handle];
          const ctrl2=end.map((v,k)=>v+(v-next[k])*handle/len);
          return {i,rest,join:[start,ctrl1,ctrl2,end]};
        }
        travel+=ds;
      }
      prev=p;
    }
  }
  return null;
}

/** Return a screen-space Path2D for the exposed silhouette. Clip it to the
 * same rounded paper used by drawHand. Use canvasPath for the uncut asset. */
export function joinedPath(h,{width=Infinity,radius=58}={}){
  const scale=h.size/396.68,mirror=h.side==='right'?-1:1;
  const ca=Math.cos(h.angle*deg),sa=Math.sin(h.angle*deg);
  const edge=x=>rim(x,width,h.clip,Math.min(radius,width/2));
  const depth=h.y-edge(h.x).y;
  const margin=(Math.abs(sa)*(155+Math.abs(h.bow||0))*scale+4);
  const extension=Math.max(0,(depth+margin)/(scale*h.sy*Math.max(.22,ca))-735);
  const anchor=h.rootX==null?undefined:251+((h.rootX-h.x)*ca-depth*sa)/(scale*mirror);
  const points=handPoints({...h,side:'left',extension,anchor}).map(([x,y])=>{
    const u=(x-251)*scale*mirror*h.sx,v=(y-750+10*h.pinch)*scale*h.sy;
    return [h.x+ca*u-sa*v,h.y+sa*u+ca*v];
  });
  if(mirror<0)points.reverse();
  const curves=[];
  for(let i=0;i<points.length-1;i+=3)curves.push(points.slice(i,i+4));
  // The first sliver of finger needs a smaller join than the full shoulder.
  const fillet=step(depth,-1.5,h.size*.7)*h.size*
    (.13+.16*step(depth,h.size*1.13,h.size*1.82));
  const reverse=curves.slice().reverse().map(q=>q.slice().reverse());
  let a,b;
  for(let r=fillet;r>.05;r*=.45){
    a=root(curves,edge,1,r);b=root(reverse,edge,-1,r);
    if(a&&b&&a.i+b.i+1<curves.length)break;
  }
  const path=new Path2D();
  const add=q=>path.bezierCurveTo(...q[1],...q[2],...q[3]);
  if(a&&b&&a.i+b.i+1<curves.length){
    path.moveTo(...a.join[0]);add(a.join);add(a.rest);
    for(let i=a.i+1;i<curves.length-1-b.i;i++)add(curves[i]);
    add(b.rest.reverse());add(b.join.reverse());
    // The closing edge must stay behind the paper, also on the R58 shoulder.
    path.lineTo(b.join[3][0]+4,h.clip-12);
    path.lineTo(a.join[0][0]-4,h.clip-12);
  }else{
    path.moveTo(...points[0]);curves.forEach(add);
  }
  path.closePath();
  return path;
}

/** Paint after the icon, in CSS pixels on a pointer-transparent overlay. */
export function drawHand(ctx,h,{dark=false,width=ctx.canvas.width/Math.abs(ctx.getTransform().a),radius=58}={}){
  if(h.opacity<=0||h.y<h.clip-4)return;
  const path=joinedPath(h,{width,radius});
  ctx.save();
  // Overlap the paper's antialiased edge by one device pixel. Using two
  // coincident masks otherwise leaves a pale hairline across the knuckles.
  const pad=1.4/Math.abs(ctx.getTransform().a);
  ctx.beginPath();
  ctx.roundRect(-pad,h.clip-pad,width+2*pad,10000,[radius+pad,radius+pad,0,0]);
  ctx.clip();
  ctx.globalAlpha*=h.opacity;
  ctx.fillStyle=dark?'#050507':'#000000';
  if(dark){
    const dpr=Math.abs(ctx.getTransform().a);
    ctx.shadowColor='rgba(0,0,0,.38)';ctx.shadowBlur=2*dpr;ctx.shadowOffsetY=1.3*dpr;
  }
  ctx.fill(path);
  if(dark){
    ctx.shadowColor='transparent';
    // Keep the closing segments and shadow outside the lit edge.
    ctx.beginPath();ctx.roundRect(0,h.clip,width,10000,[radius,radius,0,0]);ctx.clip();
    ctx.strokeStyle='rgba(146,146,158,.30)';ctx.lineJoin='round';
    ctx.lineWidth=.72;ctx.stroke(path);
  }
  ctx.restore();
}

/** Eye values can also be applied to .seam-eyes-gaze and .seam-eyes-lids. */
export function drawFace(ctx,state,{width,center=width/2,seam,gap=32,dark=false,barY=seam+12}){
  const e=state.eyes;
  const w=Math.max(5,Math.min(7.5,gap*.37)),h=Math.min(10,gap*.50);
  const spacing=w+Math.max(7,Math.min(gap*.5,10));
  ctx.save();
  ctx.globalAlpha*=e.opacity??1;
  ctx.lineCap='round';
  ctx.fillStyle=ctx.strokeStyle='#fafafa';
  ctx.shadowColor='rgba(255,255,255,'+(.18+.21*e.light)+')';
  ctx.shadowBlur=6*Math.abs(ctx.getTransform().a);
  for(const side of [-1,1]){
    const x=center+e.dx+side*spacing/2,y=seam-gap/2+e.dy;
    const height=Math.max(1.4,h*e.lid*(1-e.blink)*(1-.72*e.smile));
    const width=w+2.4*e.smile;
    ctx.beginPath();ctx.lineWidth=Math.min(height,width);
    if(height>width){
      ctx.moveTo(x,y-(height-width)/2);ctx.lineTo(x,y+(height-width)/2);
    }else{
      const r=Math.max(.01,(width-height)/2);
      ctx.moveTo(x-r,y+e.smile);ctx.quadraticCurveTo(x,y-3.5*e.smile,x+r,y+e.smile);
    }
    ctx.stroke();
  }
  ctx.restore();
  if(!state.status){
    ctx.save();ctx.globalAlpha*=e.opacity??1;ctx.beginPath();ctx.strokeStyle=dark?'#dadada':'#242424';ctx.lineCap='round';ctx.lineWidth=4;
    ctx.moveTo(center-12,barY-state.mouth);ctx.quadraticCurveTo(center,barY+5*state.mouth,center+12,barY-state.mouth);
    ctx.stroke();ctx.restore();
  }
}
