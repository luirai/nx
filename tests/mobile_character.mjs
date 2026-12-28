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

test('picker locks its side at the splitter including equality and ±1px',()=>{
  for(const width of [304,390,430]){
    const center=width/2;
    for(const delta of [-100,-1,0,1,100]){
      const state=select(center+delta,'picker',initial({width,center}));
      const side=delta<0?'left':'right';
      assert.equal(handSide(center+delta,center),side);
      for(let t=0;t<=1520;t++){
        const p=sampleCharacter(state,t);
        if(p.hands.length)assert.equal(p.hands[0].side,side);
        assert.equal(p.release,t>=1214);
        assert.equal(p.done,t===1520);
        assert.equal(!!p.icon,t>=990&&t<1520);
        if(t>=990&&t<=1214){
          assert.ok(Math.abs(p.icon.x-p.hands[0].x)<1e-6);
          assert.ok(Math.abs(p.icon.y-p.hands[0].y)<1e-6);
        }
      }
      assert.equal(sampleCharacter(state,1070).hands[0].pinch,1);
      const joy=sampleCharacter(state,1326);
      assert.equal(joy.eyes.smile,1);
      assert.equal(mouthCurve(joy.mouth),'M6.5 6 Q14 11 21.5 6');
    }
  }
});

test('forearms bow outwards between the fixed shoulder and wrist',()=>{
  for(const anchor of [-100,0,100,251,400,550])for(const extension of [0,400,800,1600]){
    for(const pinch of [0,.5,1]){
      const options={anchor,extension,pinch};
      const left=handPoints(options),right=handPoints({...options,side:'right'});
      // Each edge has 24 cubic segments before the wrist transition.
      const mid=(points,i)=>(points[i][0]+points.at(-1-i)[0])/2;
      const bow=points=>mid(points,36)-(mid(points,0)+mid(points,72))/2;
      assert.ok(Math.abs(mid(left,0)-anchor)<1e-8);
      // Uniform y spacing makes x'' linear on each cubic. Its endpoint
      // signs therefore certify the whole segment, including the joins.
      for(let i=0;i<=72;i++){
        assert.ok(Math.abs(mid(left,i)+mid(right,i)-1024)<1e-8);
        if(i>=71||i%3===2)continue;
        const second=p=>mid(p,i)-2*mid(p,i+1)+mid(p,i+2);
        assert.ok(second(left)>=-1e-9&&second(right)<=1e-9);
      }
      assert.ok(bow(left)<0&&bow(right)>0);
      assert.ok(Math.abs(bow(left)+bow(right))<1e-8);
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
  const rest=handPoints({trace:true});
  for(const pinch of [.25,.5,.75,1]){
    const curled=handPoints({trace:true,pinch});
    for(let i=62;i<=79;i++)for(let j=i+1;j<=79;j++){
      const distance=p=>Math.hypot(p[i][0]-p[j][0],p[i][1]-p[j][1]);
      assert.ok(Math.abs(distance(rest)-distance(curled))<1e-9);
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
          if(origin==='picker')assert.equal(offset,Math.min(Math.abs(x-center),center-42));
          else assert.ok(offset>=28&&offset<=width/2-58+1e-6);
          if(origin==='picker'&&ms>=160&&ms<=1214)assert.equal(p.eyes.opacity,0);
        }
        if(origin==='picker'){
          const {opacity,dx,dy}=sampleCharacter(s,1326).eyes;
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
  assert.equal(sampleCharacter(patch(a,{pill:true}),1326).mouth,0);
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
  for(let t=160;t<=1214;t++){
    const hand=sampleCharacter(left,t).hands[0];
    assert.equal(hand.size,sampleCharacter(right,t).hands[0].size);
    assert.equal(hand.rootX,42);
    sweep=Math.max(sweep,Math.abs(hand.x-hand.rootX));
  }
  assert.ok(sweep<26,sweep);
});
