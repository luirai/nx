import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import {test} from 'node:test';
import assert from 'node:assert/strict';

const source=readFileSync(new URL('../src/ui/remote-mobile/window.js',import.meta.url),'utf8');
function cut(start,end){
  const a=source.indexOf(start),b=source.indexOf(end,a);
  assert.ok(a>=0&&b>a);
  return source.slice(a,b);
}

function fixture(){
  const sent=[],updates=[],opened=[],prompts=[];
  const element={classList:{contains:()=>false},click(){prompts.push('pick')}};
  return runInNewContext(`
    let active='a',activeTitle='A',selected='a',selection,selectionTimer,
      mediaEpoch=1,nextMediaEpoch=1,captureEpoch=11,frames={},activation,
      requested=false,frame={},attempt,control,rendered,fragments,viewportReport,
      draftSession='',writable=true,privateMode=false,suspended=false,restoring=false,
      lease,target,claimSerial=0,renderedAt=0,now=100,targetGeneration,background=false,
      continuity=false,viewOnly=false,resumePending=false,abandonedMediaEpoch=0,lastSelection,
      pendingVisibility,hostInputReady=true,inputReason='',retryInputAt=0,protectedMedia=false,
      staleRebindUsed=false,focusRebindUsed=false;
    let proofExpired=false,viewportKey,viewportTimer;
    function invalidateInput(){attempt=rendered=null}
    const trayApps=[],switcher={playing:false},updateHostInput=()=>{};
    ${cut('  const focusPause=', '  let presentedFrameId,')}
    const unavailable=()=>false,targetNotice=()=>{},rememberTarget=()=>{};
    const bound=true,performance={now:()=>now},player={send:m=>sent.push(m)};
    const mediaVersion=()=>({media_epoch:mediaEpoch});
    const syncCapsules=()=>{};
    const versioned=true,choices=[{id:'a',label:'A'},{id:'b',label:'B'},{id:'c',label:'C'}];
    function resetBinding(){captureEpoch=0;frame=null}
    function leave(){
      active=activeTitle=selected='';
      activation=frames=selection=null;
      resetBinding();updateCatalog();
    }
    const sceneProtocol=false; function open(){opened.push(selected)}
    ${cut('  function sameAttempt(', '  // Only a rendered frame')}
    ${cut('  function endControl(', '  function requestForeground(')}
    ${cut('  function claimControl(', '  function accepts(')}
    ${cut('  function maySelect(', '  function cancelTrayWake(')}
    ${cut('  function selectVersioned(', '  function present(')}
    ${cut('  function select(id,', '  let recent=')}
    function reply(m){
      ${cut("    const protection=m.mediaProtected||", '    if(!status&&versioned&&m.targetGone')}
    }
    ({select,reply,sent,updates,opened,prompts,state:()=>[active,mediaEpoch,captureEpoch,frame===null],
      expire(){now+=10000},
      paint(epoch=captureEpoch){
        renderedAt=now;
        rendered=frame={media_epoch:mediaEpoch,epoch,frameId:1,generation:epoch,protection:epoch};
        claimControl();
      },
      removeFromCatalog(){choices.splice(1,1)}})
  `, {
    sent,updates,opened,prompts,document:{hidden:false,addEventListener(){},removeEventListener(){}},page:{},masked:false,
    $:()=>element,page:element,crypto:{randomUUID:()=>String(sent.length)},command:m=>sent.push(m),
    catalog:{clear(){},update:(_,id,title)=>updates.push([id,title])},
    keyboardUI:{targetDraft(){}},
    setTimeout(){},clearTimeout(){},setLease(){},takeMove(){},
    clearPill(){},stablePaint:()=>false,record(){},frameReady:()=>true,note(){},requestList(){},stopRecovery(){},cancelFirstPaint(){},close(){},
    consumeStatus:()=>false,protectMedia(){}
  });
}

test('the selected window receives one explicit activation on its fresh capture only',()=>{
  const f=fixture();
  f.select('b');
  f.paint();
  assert.equal(f.sent.length,1);
  f.reply({...f.sent[0],type:'targetSelected',epoch:12});
  f.paint();
  f.paint();
  f.paint(13);
  const claims=f.sent.filter(m=>m.type==='acquire');
  assert.deepEqual(claims.map(m=>[m.windowId,m.media_epoch,m.epoch,m.automatic]),[
    ['b',2,12,false],['b',2,13,true]
  ]);
  f.select('c');
  f.reply({...f.sent.at(-1),type:'targetSelected',epoch:14});
  f.expire();
  f.paint();
  assert.equal(f.sent.at(-1).automatic,true);
});

test('a failed selection returns to the window list without activating an older committed target',()=>{
  const f=fixture();
  f.select('b');f.select('c');
  const [b,c]=f.sent;
  const late={...b,type:'targetSelected',epoch:12};
  f.reply(late);
  assert.equal(f.state()[0],'a');
  f.removeFromCatalog();
  f.reply({...c,type:'targetSelected',error:'target_gone',binding:{
    windowId:'b',title:'Authoritative B',media_epoch:b.media_epoch,epoch:12
  }});
  f.reply(late);
  assert.deepEqual([...f.state()],['',1,0,true]);
  assert.deepEqual([...f.updates.at(-1)],['','']);
  assert.deepEqual(f.prompts,[]);
  f.select('a');
  assert.deepEqual(f.sent.map(m=>m.windowId),['b','c']);
  assert.deepEqual(f.opened,['a']);
});

test('an empty authoritative binding clears the stale target so it can be opened again',()=>{
  const f=fixture();
  f.select('c');
  f.reply({...f.sent[0],type:'targetSelected',error:'capture_unavailable',binding:null});
  assert.equal(f.state()[0],'');
  assert.deepEqual(f.prompts,[]);
  f.select('a');
  assert.deepEqual(f.opened,['a']);
});

// Run the production status and render callbacks with independently ordered RAFs.
function staticWindow(scene=false,initialScene=1){
  const sent=[],raf=[],timers=[];
  return runInNewContext(`
    const active='a',selected=active,mediaEpoch=1,captureEpoch=1,versioned=true,
      player={send:m=>sent.push(m)},frames={},frameBinding=1,frameLifetime=2000,
      performance={now:()=>now},page={},document={},switcher={},writable=true,
      maySelect=()=>true,command=player.send;
    let now=0,claimSerial=0,activation,privateMode=false,suspended=false,
      lease,selection,frame,masked=false,control,protectedMedia,fragments,annex,
      pendingVisibility,abandonedMediaEpoch=0,restoring=false;
    ${cut('  const isRefinement=', '  function viewportChanged(')}
    ${cut('  let continuity=', '  const scope=')}
    continuity=true;sceneProtocol=scene;sceneRev=initialScene??undefined;
    ${cut('  const stablePaint=', '  const canEdit=')}
    ${cut('  function releaseTargetInput(', '  let control,masked=')}
    ${cut('  let target,rendered,', '  function syncCapsules(')}
    ${cut('  function requestForeground(', "  const work=$(")}
    ${cut('  function claimControl(', '  function boundary(')}
    ${cut('  function painted(', '  function authority(')}
    ${cut('  function driveMedia(', '  function requestResume(')}
    ${cut('  function consumeStatus(', '  const api=')}
    const api={heartbeat:()=>({type:'ping'})};
    function setLease(id){lease=id}
    function deny(){deferInput('stale_frame')}
    function denial(m){
      ${cut("    if(sceneProtocol&&attempt&&!lease&&m.seq===undefined", "    if(ratioV1&&ratioReply(m))")}
    }
    function setTimeout(cb,ms){const t={cb,at:now+ms};timers.push(t);return t}
    const scope={windowId:'a',epoch:1,media_epoch:1,generation:1,protection:1};
    bound=true;
    ({sent,deny,hostStatus(hostInstanceId,statusSeq,sceneRev){
        return consumeStatus({...scope,hostInstanceId,statusSeq,sceneRev,targetState:'ready',inputReady:true});
      },refuse(type,error){
        denial({...scope,type,error,claim_id:attempt.claimId});
      },stop(){background=true;invalidateInput()},status(ready,frameId,paused,targetState='ready',retryable=true,sceneRev=1){
        consumeStatus({...scope,sceneRev,statusSeq:++now,targetState,inputReady:ready,
          presentedFrameId:frameId,inputPaused:paused,retryable});
      },
      paint(frameId,kind='jpeg'){
        drawnAt=now;frame={...scope,frameId,frameBinding,image:{kind}};
        if(scene)latestPaint={type:"painted",ack:frameId,epoch:1,media_epoch:1};
        painted(frame);
      },
      flush(){while(raf.length)raf.shift()()},
      tick(ms){now+=ms;for(const t of timers)if(!t.done&&t.at<=now){t.done=true;t.cb()}},
      touch(){requestForeground({isTrusted:true,target:{closest:()=>null}})},
      grant(){lease='test';attempt=null;requested=false;activation=null}})
  `,{
    sent,raf,timers,scene,initialScene,window:{},route:()=>'wifi',clearTimeout(t){if(t)t.done=true},requestAnimationFrame:fn=>raf.push(fn),
    takeMove(){},targetNotice(){},expectFirstPaint(){},mediaVersion:()=>({media_epoch:1})
  });
}

for(const order of ['early','late','not-ready','refinement','overtaken','png42']){
  test('first static paint joins ready once: '+order,()=>{
    const f=staticWindow();
    f.status(false,undefined,undefined,'capture_wait');
    if(order==='not-ready')f.status(false);
    f.paint(1);
    if(order==='late')f.flush();
    if(order==='refinement')f.paint(2,'png');
    if(order==='overtaken')f.paint(2);
    if(order==='png42'){f.paint(41);f.paint(42,'png');}
    const id=order==='png42'?42:order==='overtaken'?2:1;
    f.status(true,id);f.flush();f.status(true,id);
    assert.deepEqual(f.sent.map(x=>[x.type,x.frameId]),[['acquire',id]]);
    f.grant();f.tick(1250);f.status(false,undefined,'stale_frame');f.tick(60000);
    f.touch();f.touch();
    assert.deepEqual(f.sent.slice(1).map(x=>[x.type,x.refresh,x.activate]),[['acquire',true,undefined]]);
  });
}
test('no usable sample stays passive until a gesture and expires without replay',()=>{
  const f=staticWindow();f.status(false);f.paint(1,'png');f.flush();f.tick(60000);
  assert.equal(f.sent.length,0);f.touch();f.tick(5100);
  assert.deepEqual(f.sent.map(x=>x.type),['acquire','releaseTargetInput']);
});

test('legacy readiness joins the first paint, but cannot reuse a revoked proof',()=>{
  const f=staticWindow();
  f.status(false);f.paint(1);f.flush();f.status(true);f.grant();
  f.status(false,undefined,'stale_frame');f.status(true,1);
  f.paint(1);f.flush();
  assert.equal(f.sent.length,1);
  f.status(true,2);f.paint(2);f.flush();
  assert.deepEqual(f.sent.map(m=>m.frameId),[1,2]);
});
test('non-retryable input does not turn into a refresh when waiting expires',()=>{
  const f=staticWindow();
  f.status(false,undefined,undefined,'input_unavailable',false);
  f.paint(1);f.flush();f.tick(60000);f.touch();
  assert.equal(f.sent.length,0);
});

for(const lag of [50,55,300,800,1600]){
  test('motion: two RAFs and a lagging presented ID, delay '+lag,()=>{
    const f=staticWindow();
    f.status(false);
    const timeline=[];
    for(let i=1;i<=54;i++){
      const at=(i-1)*70;
      timeline.push([at,()=>f.paint(i)],[at+32,()=>f.flush()]);
      if(i>1)timeline.push([at+lag,()=>f.status(true,i-1)]);
    }
    let elapsed=0;
    for(const [at,action] of timeline.sort((a,b)=>a[0]-b[0])){
      f.tick(at-elapsed);elapsed=at;action();
      if(f.sent.length)break;
    }
    assert.deepEqual(f.sent.map(m=>[m.type,m.frameId]),[['acquire',1]]);
    f.tick(lag);f.grant();f.tick(600000);
    assert.equal(f.sent.length,1);
  });
}

test('first paint escalates once without dropping the target or enabling input',()=>{
  let now=0;
  const jobs=[],notices=[],exits=[],opens=[];
  const f=runInNewContext(`
    let selected='a',lastSelection,selection,frame,protectedMedia,restoring,suspended,background,resumePending,masked;
    const unavailable=()=>false,page={},document={addEventListener(){},removeEventListener(){}},fragments={clear(){}},annex={reset(){}};
    const endControl=m=>exits.push(m),retireMedia=()=>{},open=()=>opens.push(selected);
    ${cut('  let firstPaint','  function updateCatalog(')}
    ({expectFirstPaint,cancelFirstPaint})
  `,{jobs,performance:{now:()=>now},exits,opens,announcePill:n=>notices.push(n),clearPill(){},clearTimeout(t){if(t)t.cancelled=true},
    setTimeout(fn,delay){const t={fn,at:now+delay};jobs.push(t);return t}});
  f.expectFirstPaint();f.expectFirstPaint();
  while(jobs.length){
    const t=jobs.sort((a,b)=>a.at-b.at).shift();
    if(t.cancelled)continue;
    now=t.at;if(now>12000)break;t.fn();if(now<12000)assert.equal(notices.length,0);
  }
  assert.deepEqual(exits,[]);
  assert.equal(notices.length,1);
  assert.deepEqual(opens,['a','a']);
  notices[0].onActivate();
  assert.deepEqual(opens,['a','a','a']);
});

test('resume and selection receipt deadlines reattach only the intended target',()=>{
  const jobs=[],sent=[],opened=[];
  const env={crypto:{randomUUID:()=>'only-request'},document:{},$:()=>({}),nextMediaEpoch:0,
    active:'old',selected:'next',mediaEpoch:3,transportGeneration:4,visibilitySeq:5,clearPill(){},
    frames:{},selectionTimer:null,selection:null,activation:null,pendingVisibility:null,
    background:false,wirePaused:true,resumePending:null,unavailable:()=>false,
    visibilityCommand:()=>true,cancelFirstPaint(){},invalidateInput(){},switcher:{cancel(){}},
    command:m=>sent.push(m),retireMedia(){env.frames=null},open:()=>opened.push(env.selected),
    setTimeout(fn,ms){jobs.push({fn,ms})},clearTimeout(){}};
  runInNewContext(cut('  function selectVersioned(', '  function restoreSwitchTarget(')+
    cut('  function cancelResume()', '  function resumeMedia()')+
    cut('  function requestResume()', '  function consumeStatus('),env);
  env.selectVersioned('next');
  for(let i=0;i<4;i++)jobs.shift().fn();
  assert.equal(sent.length,4);
  assert.ok(sent.every(m=>m===sent[0]&&m.type==='selectTarget'&&m.windowId==='next'));
  assert.deepEqual(opened,['next']);
  env.active='next';env.frames={};
  env.requestResume();
  const late=jobs.shift();
  env.frames={};late.fn();
  assert.deepEqual(opened,['next']);
  env.requestResume();
  jobs.shift().fn();
  assert.deepEqual(opened,['next','next']);
  assert.equal(sent.length,4);
});

test('scene proof wait requests a fresh sample and one reset without replaying the rejected paint',()=>{
  const f=staticWindow(true);
  f.paint(41);f.deny();f.status(true,41);
  for(const ms of [125,175,600,2100,3000])f.tick(ms);
  assert.deepEqual(f.sent.filter(m=>m.type==='recoverCapture').map(m=>m.reopen),[false,true]);
  assert.equal(f.sent.filter(m=>m.type==='presented').length,1);
  assert.ok(!f.sent.some(m=>m.type==='releaseTargetInput'));
  f.paint(42);
  assert.equal(f.sent.at(-1).frameId,42);
  assert.equal(f.sent.at(-1).automatic,true);
});

test('scene change retires a lost presentation by claim id and ignores the old timer',()=>{
  const f=staticWindow(true);
  f.paint(41);f.tick(1000);
  assert.equal(f.sent.at(-1).claim_id,1);
  f.paint(42);f.status(true,42,undefined,'ready',true,2);f.tick(3500);
  assert.deepEqual(f.sent.filter(m=>m.type==='releaseTargetInput').map(m=>m.claim_id),[1]);
  const claims=f.sent.filter(m=>m.type==='presented');
  assert.equal(claims.at(-1).frameId,42);
  assert.equal(claims.at(-1).sceneRev,2);
  assert.equal(claims.at(-1).claim_id,2);
});

test('background cancels both a pending presentation and silent proof recovery',()=>{
  for(const denied of [true,false]){
    const f=staticWindow(true);
    f.paint(41);
    if(denied)f.deny();
    const before=f.sent.length;
    f.stop();f.tick(10000);
    assert.equal(f.sent.length,before);
  }
});

test('lost grant has a bounded resend and a scoped release before the next automatic request',()=>{
  const f=staticWindow(true);
  f.paint(41);f.tick(1000);f.paint(42);f.tick(3500);
  assert.deepEqual(f.sent.filter(m=>m.claim_id).map(m=>[m.type,m.claim_id]),[
    ['presented',1],['presented',1],['releaseTargetInput',1],['presented',2]]);
  assert.equal(f.sent.at(-1).automatic,true);
});

for(const [type,error] of [['focus','stale_frame'],['rejected','stale_frame'],['focus','foreground_busy']]){
  test('current '+type+' / '+error+' waits for a new proof without a redundant release',()=>{
    const f=staticWindow(true);
    f.paint(41);f.refuse(type,error);f.status(true,41);
    f.tick(125);f.tick(175);
    assert.equal(f.sent.filter(m=>m.type==='presented').length,1);
    assert.equal(f.sent.filter(m=>m.type==='ping').length,3);
    assert.ok(!f.sent.some(m=>m.type==='releaseTargetInput'));
    f.paint(42);
    assert.equal(f.sent.at(-1).frameId,42);
    assert.equal(f.sent.at(-1).automatic,true);
  });
}

test('first matching status binds an unnumbered presentation before the next scene',()=>{
  const f=staticWindow(true,null);
  f.paint(41);f.status(true,41);f.tick(1000);
  f.paint(42);f.status(true,42,undefined,'ready',true,2);f.tick(499);
  assert.deepEqual(f.sent.filter(m=>m.type==='releaseTargetInput').map(m=>m.claim_id),[1]);
  const next=f.sent.filter(m=>m.type==='presented').at(-1);
  assert.deepEqual([next.frameId,next.sceneRev,next.claim_id],[42,2,2]);
});

test('a restarted media host resets both status and scene ordering',()=>{
  const f=staticWindow(true);
  assert.equal(f.hostStatus('first',9,5),true);
  assert.equal(f.hostStatus('first',10,0),false);
  assert.equal(f.hostStatus('second',1,0),true);
  assert.equal(f.hostStatus('second',2,1),true);
  assert.equal(f.hostStatus('second',3,0),false);
});
