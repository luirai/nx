import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createCharacter,updateCharacter,sampleCharacter,handPoints,handSide,mouthCurve,eyePair}
  from '../src/ui/remote-mobile/hand-rig.js';

const context={width:390,height:844,center:195,radius:74.1,seam:320};
const frame={left:12,top:12,width:366,height:284};
const initial=patch=>createCharacter(0,{...context,...patch});
function select(x,origin='picker',state=initial(),extra={}){
  const app={left:x-24,top:origin==='picker'?486:345,width:48,height:48};
  return updateCharacter(state,{type:'select',origin,frame,app,...extra},0);
}
const patch=(state,patch,t=1)=>updateCharacter(state,{type:'context',patch},t);

test('home picker completes the full swing within the first paint proof',()=>{
  const home=select(195,'picker',initial(),{home:true});
  assert.equal(sampleCharacter(home,770).release,false);
  assert.equal(sampleCharacter(home,771).release,true);
  assert.ok(sampleCharacter(home,660).icon);
  assert.equal(sampleCharacter(home,960).done,true);
});

test('picker locks its side at the splitter including equality and ±1px',()=>{
  for(const width of [304,390,430]){
    const center=width/2;
    for(const delta of [-100,-1,0,1,100]){
      const state=select(center+delta,'picker',initial({width,center}));
      const side=delta<0?'left':'right';
      assert.equal(handSide(center+delta,center),side);
      for(let t=0;t<=1280;t++){
        const p=sampleCharacter(state,t);
        if(p.hands.length)assert.equal(p.hands[0].side,side);
        assert.equal(p.release,t>=1028);
        assert.equal(p.done,t===1280);
        assert.equal(!!p.icon,t>=844&&t<1280);
        if(t>=844&&t<=1028){
          assert.ok(Math.abs(p.icon.x-p.hands[0].x)<1e-6);
          assert.ok(Math.abs(p.icon.y-p.hands[0].y)<1e-6);
        }
      }
      assert.equal(sampleCharacter(state,916).hands[0].pinch,1);
      const joy=sampleCharacter(state,1120);
      assert.equal(joy.eyes.smile,1);
      assert.equal(mouthCurve(joy.mouth),'M8 6 Q14 11 20 6');
    }
  }
});

const unit=396.68/172.6;
test('the entire shaft follows its chord without reverse bends at any reach',()=>{
  for(const anchor of [-100,0,100,251,400,550])for(const extension of [0,400,800,1600,4500]){
    for(const pinch of [0,.5,1]){
      const options={anchor,extension,pinch};
      const left=handPoints(options),right=handPoints({...options,side:'right'});
      // Every pair of cubic handles is symmetric about the chord, so
      // the full centreline is straight, including between samples.
      for(let i=0;i<=24;i++){
        const [x,y]=left[i],[u,v]=left.at(-1-i);
        const t=(y-left[0][1])/(left[24][1]-left[0][1]);
        assert.equal(y,v);
        assert.ok(Math.abs((x+u)/2-anchor-(251-anchor)*t)<1e-8);
        assert.ok(Math.abs(x+right[i][0]-1024)<1e-8);
      }
    }
  }
});

test('reference shaft widths, inward thumb and three open fingertip gaps',()=>{
  for(const [height,root,waist,wrist] of [[378,53,49,95],[521,57,47.4,101],[686,57,45,114]]){
    for(const pinch of [0,.5,1]){
      const p=handPoints({extension:(height-378)*unit,pinch});
      const width=i=>(p.at(-1-i)[0]-p[i][0])/unit;
      const widths=Array.from({length:9},(_,i)=>width(i*3));
      for(const [a,b] of [[widths[0],root],[Math.min(...widths),waist],[widths[8],wrist]])
        assert.ok(Math.abs(a-b)<.01);
      assert.ok(p[66][0]>p[51][0]&&p[66][1]<p[51][1]);
      for(const i of [33,45,57]){
        const gap=(p[i+3][0]-p[i][0])/unit;
        assert.ok(gap>3&&gap<5,gap);
      }
    }
  }
});

test('round mirrored fingertip contours contract by 11.9 percent',()=>{
  function width(pinch){
    const pts=handPoints({pinch}),right=handPoints({pinch,side:'right'});
    let min=Infinity,max=-Infinity;
    for(let i=0;i<pts.length;i++){
      assert.equal(right[i][0]+pts[i][0],1024);
      assert.equal(right[i][1],pts[i][1]);
    }
    for(let i=0;i+3<pts.length;i+=3){
      const [a,b,c,d]=pts.slice(i,i+4).map(q=>q[0]);
      for(let n=0;n<=4096;n++){
        const t=n/4096,u=1-t,x=a*u**3+3*b*t*u*u+3*c*t*t*u+d*t**3;
        min=Math.min(min,x);max=Math.max(max,x);
      }
    }
    return max-min;
  }
  const contraction=1-width(1)/width(0);
  assert.ok(Math.abs(contraction-.119)<.001,contraction);
});

test('thumb pad and its Bézier handles stay rigid throughout the pinch',()=>{
  const rest=handPoints();
  for(const pinch of [.25,.5,.75,1]){
    const curled=handPoints({pinch});
    for(let i=57;i<=68;i++)for(let j=i+1;j<=68;j++){
      const distance=p=>Math.hypot(p[i][0]-p[j][0],p[i][1]-p[j][1]);
      assert.ok(Math.abs(distance(rest)-distance(curled))<1e-9);
    }
  }
});

test('picker, notification and dock mirror both shoulders and wrists throughout',()=>{
  for(const origin of ['picker','notification','dock'])for(const x of [24,42,95,177,194]){
    const left=select(x,origin),right=select(context.width-x,origin);
    for(let ms=0;ms<left.action.duration;ms++){
      const a=sampleCharacter(left,ms).hands[0],b=sampleCharacter(right,ms).hands[0];
      assert.equal(a.side,'left');
      assert.equal(b.side,'right');
      assert.ok(Math.abs(a.x+b.x-context.width)<.01);
      assert.ok(Math.abs(a.rootX+b.rootX-context.width)<.01);
      assert.ok(Math.abs(a.y-b.y)<.01);
      assert.ok(Math.abs(a.angle+b.angle)<1e-9);
      assert.equal(a.pinch,b.pinch);
      assert.equal(a.size,b.size);
    }
  }
});

test('one palm size and safe mirrored shoulder for every source',()=>{
  for(const width of [304,390,430]){
    const center=width/2,sizes=new Set();
    for(const origin of ['picker','notification','dock'])for(const x of [24,center-1,center,width-24]){
      for(const size of [24,48,80]){
        const s=select(x,origin,initial({width,center}),{app:{width:size,height:size,left:x-size/2,top:486}});
        for(let ms=0;ms<s.action.duration;ms+=13){
          const p=sampleCharacter(s,ms),h=p.hands[0];
          sizes.add(h.size*h.sx);
          const offset=(h.rootX-center)*(x<center?-1:1);
          if(origin==='picker')assert.ok(offset>=18&&offset<=center-24);
          else assert.ok(offset>=28&&offset<=width/2-58+1e-6);
          if(origin==='picker'&&ms>=160&&ms<=1028)assert.equal(p.eyes.opacity,1);
        }
        if(origin==='picker'){
          const {opacity,dx,dy}=sampleCharacter(s,1120).eyes;
          assert.deepEqual([opacity,Math.abs(dx),dy],[1,0,0]);
        }
      }
    }
    assert.equal(sizes.size,1);
  }
});

test('short toss detaches before release and the 36ms offset is symmetric',()=>{
  for(const origin of ['dock','notification'])for(const x of [92,175,195,215,298]){
    const s=select(x,origin),lag=origin==='dock'||Math.abs(x-195)<=35?36:0;
    for(let t=0;t<=600;t++){
      const p=sampleCharacter(s,t);
      assert.equal(p.detached,t>=372+lag);
      assert.equal(p.release,t>=420+lag);
      assert.equal(p.done,t===600);
      if(!p.done)assert.equal(p.hands[0].side,x<195?'left':'right');
    }
  }
});

test('active and captured editing both bypass the hand even after folding',()=>{
  for(const composer of [false,true]){
    const s=select(70,'notification',initial({composer}),{composing:true});
    for(let t=0;t<=360;t++){
      const p=sampleCharacter(s,t);
      assert.equal(p.mode,'notify_tap_composer');
      assert.equal(p.hands.length,0);
      assert.equal(p.release,t===360);
    }
  }
  const writing=initial({composer:true});
  for(const type of ['sheet_drag','carousel_drag'])assert.equal(updateCharacter(writing,{type},0),writing);
  assert.equal(select(200,'picker',writing),writing);
  const sent=updateCharacter(writing,{type:'composer_send'},200);
  assert.ok(sampleCharacter(sent,360).eyes.dy<0);
  assert.equal(sampleCharacter(sent,452).eyes.blink,1);
});

test('local takeover has no hands, 10 irregular blinks and no automatic release',()=>{
  for(const radius of [58,74.1,80]){
    let s=initial({localInput:true,radius});
    assert.deepEqual(sampleCharacter(s,680).hands,[]);
    let last=0;
    for(let i=0;i<10;i++){
      const at=s.blinkAt;
      assert.ok(at-last>=3500&&at-last<=6000);
      assert.equal(sampleCharacter(s,at+65).eyes.blink,1);
      last=at;s=updateCharacter(s,{type:'tick'},at+170,i/9);
    }
    assert.equal(sampleCharacter(s,60000).mode,'local_input');
    for(const flag of ['resuming','composer','hidden','subpage','wide','invalid','reduced','reconnecting'])
      assert.deepEqual(sampleCharacter(patch(s,{[flag]:true}),300).hands,[]);
  }
});

test('priority, identity, cancellation and late callbacks only affect their owner',()=>{
  const drag=updateCharacter(initial(),{type:'carousel_drag',value:.4},10);
  assert.equal(updateCharacter(drag,{type:'carousel_drag',value:-.8},12).serial,drag.serial);
  const pull=updateCharacter(drag,{type:'sheet_drag',value:.5},20);
  assert.equal(updateCharacter(pull,{type:'cancel',serial:drag.serial},21),pull);
  const a=select(94,'picker',pull),b=select(243,'notification',a);
  assert.equal(updateCharacter(b,{type:'cancel',serial:a.serial},100),b);
  assert.ok(sampleCharacter(b,2200).done&&sampleCharacter(b,2200).release);
  for(const fact of ['invalid','composer','hidden','reduced','wide','subpage','localInput','reconnecting','layoutKey']){
    const stop=patch(a,{[fact]:true});
    assert.equal(stop.action,null);
    assert.equal(patch(stop,{[fact]:false}).action,null);
  }
  assert.equal(sampleCharacter(initial(),0).animate,false);
  assert.equal(sampleCharacter(initial({reduced:true}),0).wakeAt,Infinity);
  assert.equal(sampleCharacter(patch(a,{pill:true}),1120).mouth,0);
});

test('each eye pose is finite, distinct and stays inside the seam',()=>{
  const names=['neutral','blink','double_blink','curious_peek','sleepy','perk_up','focus_zoom',
    'wink','happy_arc','look_down','look_up_send','track_gaze','pc_busy_watch','confused',
    'reconnecting_search','locked_rest'];
  const signatures=new Set();
  for(const name of names){
    const gaze=name==='track_gaze'?{dx:11,dy:4.2}:{};
    signatures.add(JSON.stringify([62,250,780].map(ms=>eyePair(name,ms,gaze))));
    for(const gap of [14,18,24,28])for(let t=0;t<=3200;t+=17){
      for(const p of eyePair(name,t,gaze,gap)){
        assert.ok(Object.values(p).every(Number.isFinite));
        const height=Math.min(5,gap/4)*p.scaleY+3.75*p.scaleX*Math.abs(Math.sin(p.tilt*Math.PI/180));
        assert.ok(Math.abs(p.dy)+height<gap/2,name);
        assert.ok(p.scaleX>0&&p.scaleY>0&&p.upperLid+p.lowerLid<1);
      }
    }
  }
  assert.equal(signatures.size,names.length);
  const [far,near]=eyePair('track_gaze',0,{dx:11,dy:4.2});
  assert.equal(far.scaleX,.95);assert.equal(near.scaleX,1.07);
});

test('the search reach stays above the row icon and mirrors the same palm',()=>{
  const left=select(42,'picker',initial(),{app:{left:26,width:32,top:404,height:32}});
  const right=select(348);
  let sweep=0;
  for(let t=160;t<=1028;t++){
    const hand=sampleCharacter(left,t).hands[0];
    assert.equal(hand.size,sampleCharacter(right,t).hands[0].size);
    assert.ok(hand.rootX>42&&hand.rootX<70);
    sweep=Math.max(sweep,Math.abs(hand.x-hand.rootX));
  }
  assert.ok(sweep>19&&sweep<32,sweep);
});

test('picker follows a rigid tilted axis and looks down, squeezes and looks up',()=>{
  for(const x of [24,95,194,195,196,295,366]){
    const state=select(x);
    for(let ms=160;ms<=1028;ms+=3){
      const {hands:[h],eyes}=sampleCharacter(state,ms);
      assert.equal(eyes.opacity,1);
      assert.ok(Math.abs(h.rootX-context.center-eyes.dx)>13);
      assert.ok(Math.abs(h.angle)<=18);
      assert.equal(h.sx,1);
      assert.equal(h.sy,1);
      if(h.y>h.clip)assert.ok(Math.abs(h.x+(h.y-h.clip)*Math.tan(h.angle*Math.PI/180)-h.rootX)<.01);
    }
    const grip=sampleCharacter(state,916),lift=sampleCharacter(state,1015);
    assert.ok(grip.eyes.lid<.75&&grip.eyes.dy>2&&lift.eyes.dy<0);
    assert.equal(Math.sign(grip.eyes.dx),Math.sign(x-context.center));
    assert.ok(Math.abs(sampleCharacter(state,843.2).hands[0].y-486-16.8)<.1);
  }
});

test('picker probes both ways with continuous velocity through each turn',()=>{
  const state=select(295);
  const at=ms=>sampleCharacter(state,ms).hands[0];
  const a=at(429),b=at(642);
  assert.ok(a.x<a.rootX-12&&b.x>b.rootX+18);
  for(let ms=350;ms<843;ms++){
    const u=at(ms-1),v=at(ms),w=at(ms+1);
    assert.ok(Math.hypot(w.x-u.x,w.y-u.y)>.05,ms);
    assert.ok(Math.hypot(w.x-2*v.x+u.x,w.y-2*v.y+u.y)<.03,ms);
  }
});

test('landscape split picker restores the hand while other tosses stay quiet',()=>{
  const wide={width:844,height:390,center:489,seam:14,radius:62,wide:true};
  const event={origin:'picker',app:{left:646,top:90,width:50,height:50},
    frame:{left:7,top:14,width:473,height:376}};
  const state=updateCharacter(createCharacter(0,wide),{type:'select',...event},0);
  assert.equal(state.action?.mode,'picker');
  const pose=sampleCharacter(state,650);
  assert.equal(pose.hands.length,1);
  assert.equal(pose.hands[0].landscape,true);
  assert.equal(pose.hands[0].clip,14);
  const grip=sampleCharacter(state,160+1120*.61);
  assert.ok(Math.abs(grip.hands[0].x-671)<.1);
  assert.ok(Math.abs(grip.hands[0].y-107.5)<.1);
  assert.equal(pose.hands[0].side,'right');
  assert.ok(pose.hands[0].y>pose.hands[0].clip);
  assert.ok(pose.hands[0].opacity===1);
  const close=sampleCharacter(state,950);
  assert.equal(close.hands.length,1);
  assert.ok(close.icon);
  for(const origin of ['notification','dock']){
    const blocked=updateCharacter(createCharacter(0,wide),{type:'select',...event,origin},0);
    assert.equal(blocked.action,null);
    assert.equal(sampleCharacter(blocked,300).hands.length,0);
  }
});
