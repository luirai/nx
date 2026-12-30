import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import {test} from 'node:test';
import assert from 'node:assert/strict';

const source=readFileSync(new URL('../src/ui/remote-mobile/relay.js',import.meta.url),'utf8')
  .replace(/^import .*$/m,'').replaceAll('export ','');
const host='a'.repeat(22);
function fixture(storage=new Map(),computer=host){
  let now=10000,seq=0,api;
  const jobs=new Map(),peers=[],offers=[],errors=[];
  const later=(run,delay=0)=>{jobs.set(++seq,{run,at:now+delay});return seq};
  const deliver=(ch,m)=>later(()=>ch.onmessage?.({data:new TextEncoder().encode(JSON.stringify(m)).buffer}));
  class Peer{
    constructor(){peers.push(this);this.respond=true;this.sent=[]}
    createDataChannel(label){
      const ch={readyState:'connecting',bufferedAmount:0,send:raw=>{
        const m=JSON.parse(raw);
        this.sent.push(m);
        if(m.op==='beat'&&this.respond)deliver(ch,m);
        if(m.op==='take'){
          assert.ok(m.ack>0);
          deliver(ch,{op:peers[0]===this||!this.standby?'ready':'switched'});
        }
        if(m.op==='standby')deliver(ch,{op:'standby',id:m.id,sdp:'backup'});
      }};
      if(label==='nx-control-v2')this.control=ch;
      else this.media=ch;
      return ch;
    }
    createOffer(){return {sdp:'local'}}
    setLocalDescription(){}
    async setRemoteDescription({sdp}){
      this.standby=sdp==='backup';
      for(const ch of [this.control,this.media]){ch.readyState='open';ch.onopen()}
    }
    close(){this.closed=true}
  }
  let wire;
  const env={TextEncoder,TextDecoder,URLSearchParams,btoa,Date:{now:()=>now},setTimeout:later,
    WebSocket:class {constructor(){wire=this;this.readyState=1} close(){this.readyState=3} send(){}},
    clearTimeout:id=>jobs.delete(id),document:{hidden:false},addEventListener(){},
    location:{pathname:'/h/'+computer+'/'+'b'.repeat(22)+'/',hash:'',origin:'https://localhost'},
    localStorage:{getItem:key=>storage.get(key),setItem:(key,v)=>storage.set(key,v)},
    window:{RTCPeerConnection:Peer},RTCPeerConnection:Peer};
  runInNewContext(source+'\nthis.transport={channel,negotiate,routeMode,setRouteMode,routeStatus,routeExit,directLabel}',env);
  const transport=env.transport;
  const connect=()=>api=transport.negotiate({readyState:1,routeChanged(){},send(raw){
    const m=JSON.parse(raw);
    if(m.type==='direct-offer'){
      offers.push(m.lane);
      api.answer({lane:m.lane,sdp:'main'});
    }
    return true;
  }},'test',()=>{},reason=>errors.push(reason));
  async function tick(ms){
    const end=now+ms;
    for(let i=0;i<5000;i++){
      const entry=[...jobs].sort((a,b)=>a[1].at-b[1].at)[0];
      if(!entry||entry[1].at>end){now=end;return}
      jobs.delete(entry[0]);now=entry[1].at;
      await entry[1].run();
      await Promise.resolve();
    }
    assert.fail('timer loop');
  }
  async function beginOffer(){
    // Use the actual channel and retirement logic with plaintext test records.
    runInNewContext('crypt=async (purpose,seq,data)=>data',env);
    const client=transport.channel('control');
    client.onopen=()=>client.send(JSON.stringify({csrf:'fixture'}));
    wire.onmessage({data:new ArrayBuffer(16)});
    wire.onmessage({data:new TextEncoder().encode(JSON.stringify({directControl:true})).buffer});
    await new Promise(resolve=>setImmediate(resolve));
    await tick(0);
    return {client,wire};
  }
  return {...transport,peers,offers,tick,connect,errors,beginOffer};
}

test('timeouts retire the active lane once, with 30s, 120s and 600s relay protection',async()=>{
  const f=fixture();
  f.setRouteMode('wifi');
  let api=f.connect();
  for(const [i,delay] of [30000,120000,600000].entries()){
    await f.tick(301);
    assert.equal(f.directLabel(),'局域网直连');
    assert.ok(api.recover());
    api.close('disconnect');
    assert.equal(f.routeExit().count,i+1);
    assert.equal(f.routeExit().reason,'timeout');
    assert.equal(f.directLabel(),'');
    api=f.connect();
    await f.tick(5000);
    assert.equal(f.routeExit().count,i+1);
    await f.tick(delay-5001);
    assert.equal(f.offers.length,i+1);
    await f.tick(1);
    assert.equal(f.offers.length,i+2);
  }
  await f.tick(2400);
  assert.equal(f.directLabel(),'');
  await f.tick(301);
  api.recover();
  assert.equal(f.routeExit().until-f.routeExit().at,600000);
  api=f.connect();
  await f.tick(600000+2701+61000);
  api.recover();
  assert.equal(f.routeExit().count,1);
});

test('181 seconds offline cannot reset a lane that drops again after 301 ms',async()=>{
  const f=fixture();
  f.setRouteMode('wifi');
  const api=f.connect();
  await f.tick(301);
  api.close('disconnect');
  assert.equal(f.routeExit().count,1);
  await f.tick(181000);
  f.connect();
  await f.tick(301);
  assert.equal(f.directLabel(),'局域网直连');
  f.peers.at(-1).control.onerror();
  assert.equal(f.routeExit().count,2);
  assert.equal(f.routeExit().until-f.routeExit().at,120000);
});

test('an early disconnect cannot erase previous failure history',async()=>{
  const f=fixture();
  f.setRouteMode('private');
  const api=f.connect();
  await f.tick(301);
  api.close('disconnect');
  f.connect();
  await f.tick(30000+301+59900);
  f.peers.at(-1).control.onerror();
  assert.equal(f.routeExit().count,2);
  assert.equal(f.routeExit().lane,'private');
});

test('automatic validates standby and fails over only to a responding lane',async()=>{
  const f=fixture();
  f.connect();await f.tick(700);
  f.peers[0].iceConnectionState='failed';
  f.peers[0].oniceconnectionstatechange();
  await f.tick(2);
  assert.equal(f.directLabel(),'私网直连');
  assert.equal(f.routeExit().lane,'wifi');
  await f.tick(29990);
  assert.equal(f.peers.length,2);
  await f.tick(400);
  assert.equal(f.directLabel(),'局域网直连');
  assert.equal(f.errors.length,0);
});

test('stale standby cannot take over and missing main beats force relay',async()=>{
  const f=fixture();
  f.connect();await f.tick(700);
  f.peers[1].respond=false;
  await f.tick(3000);
  assert.ok(f.peers[1].closed);
  f.peers[0].respond=false;
  await f.tick(3000);
  assert.equal(f.directLabel(),'');
  assert.equal(f.errors.length,1);
  assert.equal(f.routeExit().reason,'beat_timeout');
  assert.equal(f.peers[1].sent.some(m=>m.op==='take'),false);
});

test('four modes are per host, cloud cancels probes and preferences fall back honestly',async()=>{
  const storage=new Map(),f=fixture(storage);
  assert.equal(f.routeMode(),'auto');
  const api=f.connect();
  for(const mode of ['wifi','private','cloud','auto']){
    assert.ok(f.setRouteMode(mode));
    api.restart();
    assert.equal(fixture(storage).routeMode(),mode);
    assert.equal(fixture(storage,'c'.repeat(22)).routeMode(),'auto');
    if(mode==='cloud'){
      const count=f.peers.length;
      await f.tick(700000);
      assert.equal(f.peers.length,count);
      assert.equal(f.routeStatus('云中继'),'当前：云中继');
      continue;
    }
    await f.tick(1);
    assert.equal(f.offers.at(-1),mode==='private'?'private':'wifi');
    if(mode!=='auto')assert.equal(f.routeStatus('云中继'),(mode==='private'?'私网':'局域网')+'不可用，暂走云中继');
  }
  await f.tick(310);
  assert.equal(f.routeStatus(f.directLabel()),'当前：局域网直连');
});

test('relay overload during negotiation retires the offer without a duplicate failure',async()=>{
  const f=fixture();
  f.setRouteMode('wifi');
  const {client,wire}=await f.beginOffer();
  assert.equal(f.peers.length,1);
  wire.bufferedAmount=2**21;
  client.send(JSON.stringify({type:'ping',nonce:4}));
  assert.equal(client.readyState,3);
  assert.equal(f.routeExit().reason,'send_overload');
  client.markFailure();
  assert.equal(f.routeExit().count,1);
  f.connect();
  await f.tick(29999);
  assert.equal(f.peers.length,1);
});

test('an application disconnect marks the current offer before closing the socket',async()=>{
  const f=fixture();
  f.setRouteMode('private');
  const {client}=await f.beginOffer();
  const app=readFileSync(new URL('../src/ui/remote-mobile/app.js',import.meta.url),'utf8');
  const start=app.indexOf('function disconnect(');
  const env={ws:client,generation:1,online:true,win:{stopFiles(){},resetNotifications(){},transport(){}},
    cancelProbe(){},cancelRecovery(){},listRequests:null,clearInterval(){},ping:0,clearTimeout(){},retry:0,
    showPermission(){},showRoute(){},$:()=>({classList:{remove(){}}}),last:null,lifecycleHidden:()=>true};
  runInNewContext(app.slice(start,app.indexOf('function connect()',start))+'disconnect(ws,true)',env);
  assert.equal(client.readyState,3);
  assert.equal(f.routeExit().lane,'private');
  assert.equal(f.routeExit().count,1);
  f.connect();
  await f.tick(29999);
  assert.equal(f.peers.length,1);
  await f.tick(1);
  assert.equal(f.peers.length,2);
});
