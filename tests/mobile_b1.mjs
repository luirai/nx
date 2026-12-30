import {readFileSync} from 'node:fs';
import test from 'node:test';
import assert from 'node:assert/strict';
const src=name=>readFileSync(new URL('../src/ui/remote-mobile/'+name,import.meta.url),'utf8');
function section(file,start,end){
  const text=src(file),i=text.indexOf(start),j=text.indexOf(end,i+1);
  assert(i>=0&&j>i,start);
  return text.slice(i,j);
}
test('upload failure stops later paths until retry',async()=>{
  const attachments=[{name:'A',file:{}},{name:'B',file:{}}],paths=[];
  let fail=true;
  const drain=Function('attachments','transfer','insert',`
    let sending,selection,waitingForFrame;
    const actor={react(){}},note=()=>{},renderAttachments=note,syncField=note,update=note;
    ${section('keyboard.js','async function drain()', 'const picker=')}
    return drain;`)(attachments,{enabled:()=>true,send:async a=>{
      if(fail&&a.name==='A')return false;
      a.reference=a.name;return true;
    }},a=>{paths.push(a.name);a.accepted=true;return true});
  await drain();await new Promise(setImmediate);assert.deepEqual(paths,[]);
  attachments[0].failed=fail=false;
  await drain();await new Promise(setImmediate);assert.deepEqual(paths,['A','B']);
});
test('paint confirmations survive encrypted queue pressure',async()=>{
  const channel=section('relay.js','export function channel(path)', 'ws.onclose = event');
  for(const depth of [4,24,32]){
    const sent=[];
    const client=Function('ws','crypt','const path="control";'+section('relay.js','const lowPriority=', 'const input=')+
      'const input=()=>false,lifecycle=()=>false,utf=new TextEncoder();'+
      channel.slice(channel.indexOf('let context,'))+'client.readyState=1;return client;')
      ({bufferedAmount:65537,send:x=>sent.push(JSON.parse(new TextDecoder().decode(x))),close(){}},async (c,n,b)=>b);
    for(let i=0;i<depth;i++)assert.equal(client.send(JSON.stringify({type:'move',seq:i})),true);
    assert.equal(client.send(JSON.stringify({type:'wheel',signedTotal:120})),false);
    assert.equal(client.send(JSON.stringify({type:'painted',ack:41})),true);
    assert.equal(client.send(JSON.stringify({type:'presented',baseFrame:41})),true);
    await new Promise(setImmediate);
    assert.equal(sent[1].ack,41);
    assert.equal(sent[2].baseFrame,41);
    assert.deepEqual(sent.filter(m=>m.type==='move').map(m=>m.seq),Array.from({length:depth},(_,i)=>i));
  }
});
test('two resize corners and one display authority',()=>{
  assert.match(src('index.html'),/id="resizeArcLeft"/);
  const arcs=section('mobile.css','#stage :is(#resizeArc,','#stage[data-resizing] #plane');
  assert.doesNotMatch(arcs,/data-ratio/);
  assert.match(arcs,/data-magnified/);
  assert.match(arcs,/:fullscreen,.immersive/);
  assert.match(arcs,/data-resizing=left.*data-resizing=right.*pointer-events:none/);
  const press=section('window.js','arc.onpointerdown=', 'arc.onpointermove=');
  assert.doesNotMatch(press,/menu/);
  assert.match(press,/arc.hidden.*view.lens.zoomed.*inputLease/);
  assert.doesNotMatch(src('window.js'),/proofExpired|proofGrace|proofFloor/);
});
test('scroll direction, cadence, rebound and endpoint',()=>{
  const kernel=Function(section('viewport.js','function scrollKernel(', 'export function edgeSpeed')+';return scrollKernel')();
  for(const dir of [-1,1]){
    const totals=[];
    for(const hz of [60,90,120]){
      const packets=[],dt=1000/hz;
      const k=kernel(0,v=>packets.push(v));
      for(let i=1;i<=hz;i++)k.move(dir*dt,i*dt);
      k.lift(1000);
      for(let i=1;i<=hz;i++)k.tick(1000+i*dt);
      assert(packets.every(v=>v*dir>0));
      totals.push(packets.reduce((a,b)=>a+b,0)*dir);
      const bounce=kernel(0,v=>assert(v*dir>0));
      bounce.move(dir*24,20);bounce.move(-dir*3,28);bounce.lift(29);assert(!bounce.tick(42));
      const reversed=[];
      const intentional=kernel(0,v=>reversed.push(v));
      intentional.move(dir*12,10);intentional.move(-dir*3,20);
      assert.deepEqual(reversed,[60*dir]);
      intentional.move(-dir*4,30);
      assert.deepEqual(reversed,[60*dir,-35*dir]);
      const edge=kernel(0,v=>assert(v*dir>0));
      edge.move(dir*24,20);edge.hold(dir,20);assert.equal(edge.tick(100),true);
      for(let i=1;i<=hz;i++)edge.tick(100+i*dt);
    }
    assert(Math.min(...totals)>5300&&Math.max(...totals)/Math.min(...totals)<1.05);
  }
});

test('legacy Win chords are removed once without turning into executable keys',()=>{
  const items=['Win+D','Ctrl+Win+F1','Ctrl+D'].map(value=>({id:value,kind:'keys',value,name:''}));
  items.push({id:'phrase',kind:'text',value:'Win+D',name:''});
  let data=JSON.stringify({version:2,items}), writes=0;
  const load=Function('localStorage',section('shortcuts.js','const keyGroups', 'function mainKeyPicker')+
    'return load')({getItem:()=>data,setItem(_,value){data=value;writes++}});
  assert.deepEqual(load(),items.slice(2));
  assert.deepEqual(load(true),items.slice(2));
  assert.deepEqual(JSON.parse(data).items,items.slice(2));
  assert.deepEqual(load(true),items.slice(2));
  assert.equal(writes,1);
  assert.doesNotMatch(src('index.html'),/>Win<\/button>/);
});

test('blocked wheel coalesces before sequencing and retires old direction',()=>{
  let time=0,blocked=true;
  const sent=[];
  const advance=Function('performance','send',
    'const capabilities=()=>({}),positioned=true,px=0,py=0;let lastTick=0;'+
    section('viewport.js','function advance(s,amount)', 'function flushScroll(')+
    'return (s,d)=>{advance(s,d);dispatchScroll(s)};')(
      {now:()=>time},(_,__,packet)=>{if(blocked)return false;sent.push(packet);return true});
  const s={id:1,rev:1,seq:0,total:0,sent:0,cumulative:true,fine:true};
  for(time=1;time<100;time+=20)advance(s,30);
  blocked=false;advance(s,30);advance(s,-15);advance(s,-5);
  assert.deepEqual(sent.map(p=>[p.directionRev,p.signedTotal]),[[1,180],[2,-15],[2,-20]]);
  blocked=true;
  for(;time<300;time+=20)advance(s,-10);
  blocked=false;advance(s,5);
  assert.equal(sent.at(-1).directionRev,3);
  assert.equal(sent.at(-1).signedTotal,5);
});
