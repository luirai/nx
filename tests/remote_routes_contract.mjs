import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {createCipheriv,hkdfSync,webcrypto} from 'node:crypto';

const read=path=>readFileSync(new URL(path,import.meta.url),'utf8').replaceAll('\r\n','\n');
const routes=JSON.parse(read('../contracts/routes.json'));
const [relay,win,app]=['relay','window','app'].map(name=>read('../src/ui/remote-mobile/'+name+'.js'));
function part(source,from,to){
  const start=source.indexOf(from),end=source.indexOf(to,start+1);
  assert.ok(start>=0&&end>start,from);
  return source.slice(start,end);
}
test('15 routes, distinct method, carrier and envelope contracts',()=>{
  assert.equal(new Set([...routes.http,...routes.ws].map(r=>r.path)).size,15);
  assert.equal(routes.http.length,13);
  for(const action of ['query','resolve']){
    const path='v2/notifications/'+action;
    assert.deepEqual(routes.http.find(r=>r.path===path),{
      path,method:'POST',carriers:['lan','relay'],clients:['nx-hm'],auth:'write',
      csrf:true,challenge:false,maxLanBodyBytes:8192,maxRelayEnvelopeBytes:8232,
      maxRelayHttpBytes:8232,allowedStatus:[200,400,403,409,503]
    });
  }
  for(const r of routes.http){
    assert.equal(r.maxRelayEnvelopeBytes,r.path==='v2/files/upload'?34816:8232);
    assert.equal(r.challenge,r.method==='POST'&&!['v2/pair','v2/ledger/query','v2/notifications/query','v2/notifications/resolve'].includes(r.path));
  }
  const direct=routes.http.filter(r=>r.carriers.includes('direct')&&r.directPath!=='windows').map(r=>r.directPath);
  const api=Function('relay','session','generation','online','directRequest','request',
    part(app,'async function fetchApi','let requestedAccount')+';return fetchApi')(true,{write:true},1,true,()=>1,()=>0);
  return Promise.all(routes.http.map(async r=>assert.equal(await api(r.path.slice(3)),+direct.includes(r.path.slice(3)),r.path)));
});

const base='https://fixture.invalid/h/'+'A'.repeat(22)+'/'+'B'.repeat(22)+'/';
const seq=1735488000001;
const vectors=JSON.parse(read('./fixtures/remote_cut2_vectors.json'));
for(const [name,path,status,headers,value,flags] of vectors.auth_403_vectors){
  test(name,async()=>{
    const calls=[];
    const key='A'.repeat(43),storage=new Map([['nx-key:'+base,key]]);
    const storageApi={getItem:k=>storage.get(k),setItem:(k,v)=>storage.set(k,v),removeItem:k=>storage.delete(k)};
    async function fetch(url,options){
      calls.push(url);
      const request=options.body||Buffer.from(options.headers['X-NX-Box'],'base64url');
      const nonce=Buffer.from(request.slice(8,24)).toString('base64url');
      assert.equal(Buffer.from(request).readBigUInt64BE(),BigInt(seq));
      let data='';
      if(value){
        const iv=Buffer.alloc(12,2);
        const aad=Buffer.from(['nx1',base,'res',status,'/v2/'+path,nonce,seq,iv.toString('base64url')].join('|'));
        const k=hkdfSync('sha256',Buffer.alloc(32),Buffer.from('B'.repeat(22),'base64url'),aad,32);
        const cipher=createCipheriv('aes-256-gcm',k,iv);
        cipher.setAAD(aad);
        data=Buffer.concat([iv,cipher.update(JSON.stringify(value)),cipher.final(),cipher.getAuthTag()]);
      }
      return new Response(data,{status,headers});
    }
    const api=Function('location','localStorage','fetch','addEventListener','Date','crypto','navigator',
      part(relay,'const route =','// The relay authenticates').replaceAll('export ','')+';return request')(
      new URL(base),storageApi,fetch,()=>{},{now:()=>seq-1},{subtle:webcrypto.subtle,getRandomValues:a=>a.fill(1)},{});
    await assert.rejects(api(path,path==='ledger/query'?{}:undefined,{csrf:'csrf'}),e=>{
      for(const [key,value] of Object.entries(flags))assert.equal(e[key]??false,value,key);
      return true;
    });
    assert.deepEqual(calls,[base+'v2/'+path]);
    assert.equal(storage.has('nx-key:'+base),!(flags.terminal||flags.unpaired));
  });
}
test('direct replies preserve 403 and 503',async()=>{
  const send=Function(part(relay,'function authorizationError','function forgetGrant')+
    'let serial=0,pending=new Map();function send({id,body}){pending.get(id).finish(body)};return ({'+
    part(relay,'    request(path,body,csrf){','    frames(){')+'}).request')();
  for(const code of [403,503])await assert.rejects(send('providers/refresh',{code}),{status:code});
});
test('v2_restart_scene_rev_and_gen_reset',()=>{
  const {initial,message}=vectors.restart_cursor_vectors;
  const consume=Function('initial',`
    let {hostInstance,statusSeq,sceneRev,targetGeneration}=initial;
    let sessionRev,hostLocked=false,pendingVisibility;
    const active='w1',mediaEpoch=1,continuity=true,selection=null,sceneProtocol=true,background=false,invalidateInput=()=>{};
    ${part(win,'  function sameSession','    if(m.type===\'mediaResume\'&&currentResume')}
    return {hostInstance,statusSeq,sceneRev,targetGeneration};}
    return Object.assign(consumeStatus,{reconnect(){hostInstance=sceneRev=targetGeneration=undefined;statusSeq=-1}});`)(initial);
  assert.equal(consume({...message,hostInstanceId:initial.hostInstance}),false);
  assert.equal(consume({...message,windowId:'w2'}),false);
  assert.equal(consume(message),false);
  consume.reconnect();
  assert.deepEqual(consume(message),{hostInstance:message.hostInstanceId,statusSeq:1,sceneRev:0,targetGeneration:1});
});
test('v2_restart_same_revision_no_deferred_reuse',()=>{
  const run=Function('m','last','status','refreshStatus',`
    const generation=1,lastGeneration=1,session={write:true};
    ${part(app,'      if(session.write&&m.status.accountsDeferred','    }\n    if(stopped)')}`);
  for(const id of ['a','b']){
    let result,requests=0;
    run({status:{revision:9,hostInstanceId:id,accountsDeferred:true,accounts:[1]}},
      {revision:9,hostInstanceId:'a',accounts:[1,2]},s=>(result=s),()=>requests++);
    assert.equal(result.accounts.length,id==='a'?2:1);
    assert.equal(requests,id==='a'?0:1);
  }
});
test('pending tray artwork backs off, stops at five and cancels stale timers',()=>{
  const jobs=new Map(),tray=[{id:'one'}],windows=[];
  const update=Function('trayApps','choices','setTimeout','clearTimeout',`
    const document={},page={},writable=true,suspended=false,requestWindows=()=>true;
    ${part(win,'  let iconTimer','  let moving=')}
    return refreshArtwork;`)(tray,windows,(fn,ms)=>{jobs.set(fn,ms);return fn},fn=>jobs.delete(fn));
  const refresh=(iconsPending,windowIconsPending)=>update({supported:true,iconsPending,windowIconsPending});
  for(const delay of [650,1300,2600,5200,10400]){
    refresh(true);refresh(true);
    assert.deepEqual([...jobs.values()],[delay]);
    const [run]=jobs.keys();jobs.delete(run);run();
  }
  refresh(true);assert.equal(jobs.size,0);
  tray[0].id='two';refresh(true);assert.deepEqual([...jobs.values()],[650]);
  refresh(false);assert.equal(jobs.size,0);
  refresh(true);tray[0].iconDataUrl='done';refresh(true);assert.equal(jobs.size,0);
  windows.push({id:'window'});
  delete tray[0].iconDataUrl;
  refresh(true,false);assert.equal(jobs.size,0);
  refresh(true,true);assert.deepEqual([...jobs.values()],[650]);
  refresh(true,false);assert.equal(jobs.size,0);
});
test('near fireflies drift through all four edges without reversing',()=>{
  const surface=read('../src/ui/remote-mobile/surface.js');
  const step=Function('list',`
    const {min,max,sin,cos,hypot,exp}=Math,geom={w:300,h:500},fireflyState={list};
    const landingSDF=()=>null;
    ${part(surface,'  function stepFireflies','  function drawFireflies')}
    stepFireflies(0,.05);`);
  for(const [axis,extent] of [['x',300],['y',500]])for(const sign of [-1,1]){
    const f={isNear:true,x:150,y:250,vx:0,vy:0,spd:20,wanderFreq:1,phase:0};
    f[axis]=sign<0?-11.9:extent+11.9;
    f['v'+axis]=sign*15;
    step([f]);
    assert.ok(sign<0?f[axis]>extent+11:f[axis]<-11);
    assert.ok(sign*f['v'+axis]>13);
  }
});
test('v3_logical_dpi_and_10pct_boundary',()=>{
  const {saved,sizes}=vectors.resize_logical_pixel_vectors;
  const {matchesSaved,dimensions}=Function(part(win,'  const sameShape=','  function readRatio')+
    part(win,'  function dimensions','  function discardResize')+';return {matchesSaved,dimensions}')();
  for(const [logicalWidth,logicalHeight,expected] of sizes)
    assert.equal(matchesSaved({w:9,h:14,logicalWidth,logicalHeight},saved),expected);
  for(const [w,h,dpi] of [[1215,1890,144],[1013,1575,120]])
    assert.deepEqual([w,h].map(v=>Math.round(v*96/dpi)),[810,1260]);
  for(const row of [{logicalWidth:810},{logicalWidth:0,logicalHeight:1},{logicalWidth:16385,logicalHeight:1}])
    assert.deepEqual(dimensions(row),{});
});
test('v3_limits_clamp',()=>{
  const drag=Function('m',`
    let resizeSize,resizeReceipt;
    const ratioV1=false,arcs=[];
    ${part(win,'  function sizeReport','  function cancelResize')}
    sizeReport(m,'1-1');
    return (dx,dy)=>{
      const d={...resizeSize,sx:1,sy:1};
      ${part(win,'      d.width=Math.max(d.minW','      const now=performance.now()')}
      return [d.width,d.height];
    };`)(vectors.resize_logical_pixel_vectors.limits);
  assert.deepEqual(drag(-700,-500),[640,480]);assert.deepEqual(drag(5000,5000),[2560,1440]);
});
for(const ackFirst of [true,false])test('v3_ack_lease_revoked_star_order '+ackFirst,()=>{
  const run=Function('ack','ackFirst','stop',`
    let active='w1',mediaEpoch=1,lease='1-1',seq=5,preference,ratioRevision=0,saved={},
      geometry={id:active,geometryRev:1,appKey:'a',ratioSavable:true},
      resizePending={window:active,mediaEpoch,seq,lease,action:'resize_window',appKey:'a',wanted:true};
    const sent=[],frame={epoch:1,protection:1},control={generation:1},inputLease=()=>lease,
      send=(action,_,body)=>sent.push({lease,action,body}),invalidateInput=()=>lease=null,
      setTimeout=()=>{},closeRatio=()=>{},syncFullRatio=()=>{};
    ${part(win,'  const sameShape=','  function closeRatio(')}
    ${part(win,'  function prefer(','  function quick(')}
    ${part(win,'  function dimensions',"  island.addEventListener('ratio-menu'")}
    if(!ackFirst)invalidateInput();
    ratioReply(ack);
    if(stop==='window')active='w2';
    if(stop==='local_input'){${part(win,"      preference=resizePending=null;closeRatio();","      if(!localTakeover)")}}
    lease='1-2';submitPreference();submitPreference();
    return sent;`);
  for(const stop of ['','window','local_input']){
    const sent=run(vectors.resize_logical_pixel_vectors.ack,ackFirst,stop);
    assert.equal(sent.length,stop?0:1);
    if(!stop){
      assert.equal(sent[0].lease,'1-2');assert.equal(sent[0].action,'save_app_ratio');
      assert.equal(sent[0].body.logicalWidth,600);assert.equal(sent[0].body.logicalHeight,933);
      assert.equal(sent[0].body.w/sent[0].body.h,9/14);
    }
  }
});
