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

function fixture(sceneProtocol=false){
  const sent=[],updates=[],opened=[],prompts=[];
  const handlers={};
  const button=name=>({dataset:{},addEventListener(type,fn){handlers[name+type]=fn}});
  const back=button('back'),pick=button('pick');
  const element={getBoundingClientRect(){return {}},classList:{contains:()=>false},click(){prompts.push('pick')}};
  return runInNewContext(`
    let active='a',activeTitle='A',selected='a',selection,selectionTimer,
      mediaEpoch=1,nextMediaEpoch=1,captureEpoch=11,frames={},activation,
      requested=false,frame={},attempt,control,rendered,fragments,viewportReport,
      draftSession='',writable=true,privateMode=false,suspended=false,restoring=false,
      lease,target,claimSerial=0,renderedAt=0,now=100,targetGeneration,background=false,
      continuity=false,viewOnly=false,resumePending=false,abandonedMediaEpoch=0,lastSelection,
      pendingVisibility,hostInputReady=true,inputReason='',retryInputAt=0,hostLocked=false,localTakeover=false,targetBlocked,exit,retiring=false,
      staleRebindUsed=false;
    let targetState="",proofExpired=false,viewportKey,viewportTimer,hostInstance,sessionRev,selectionRevision,statusSeq=-1,sceneRev,
      wirePaused,hostPaused,leaseClaim,activeClaim;
    const scope=()=>({windowId:active,media_epoch:mediaEpoch,generation:captureEpoch});
    let watch,framePing,retaining,transportGeneration=0;
    const mediaState=()=>{},scheduleMedia=open,driveMedia=open;
    frames.close=()=>{};
    ${cut('  function retireMedia(', '  function protectionScope(')}
    function invalidateInput(){attempt=rendered=null}
    function inputStatus(reason){inputReason=reason}
    const retireInput=invalidateInput;
    const ratioV1=false,trayApps=[],switcher={playing:false,cancel(){},play(){}},updateHostInput=()=>{};
    ${cut('  const focusPause=', '  let presentedFrameId,')}
    const unavailable=()=>false,targetNotice=()=>{};
    const bound=true,performance={now:()=>now},player={mask(){},send:m=>sent.push(m)};
    const mediaVersion=()=>({media_epoch:mediaEpoch});
    const syncCapsules=()=>{};
    const versioned=true;let choices=[{id:'a',label:'A'},{id:'b',label:'B'},{id:'c',label:'C'}];
    function resetBinding(){captureEpoch=0;frame=null}
    function leave(){
      active=activeTitle=selected='';
      activation=frames=selection=null;
      resetBinding();updateCatalog();
    }
    if(sceneProtocol){continuity=true;hostInstance='host';sessionRev=7}
    function open(){opened.push(selected)}
    function disconnectFrames(){
      const ws=frames;
      ${cut('    const lost=event=>{','      const id=active,count=failures+1')}
      };
      lost();
    }
    function transport(ready){
      ${cut('    if(!versioned){if(!ready)leave(true);return}', '  },bind(session){')}
    }
    ${cut('  function sameAttempt(', '  // Only a rendered frame')}
    ${cut('  function endControl(', '  function requestForeground(')}
    ${cut('  function claimControl(', '  function accepts(')}
    ${cut('  function maySelect(', '  function cancelTrayWake(')}
    ${cut('  let jumpStack=', '  function present(')}
    ${cut('  function select(id,', '  refresh.onclick=requestList;')}
    ${cut("  function protectionScope(", "  function scheduleMedia(")}
    ${cut("  function sameSession(", "  const api=")}
    function reply(m){
      ${cut("    const protection=protectionScope(m);", "    if(['acquired','focus','rejected','released'].includes(m.type))")}
      ${cut("    if(['mediaPause','mediaResume'].includes(m.type))", '    if(!status&&versioned&&m.targetGone')}
    }
    ({select,reply,sent,updates,opened,prompts,maySelect,stack:()=>jumpStack.map(s=>s.id),
      disconnectFrames,transport,pending:()=>!!(selection||pendingJump),
      back(){handlers.backclick({stopPropagation(){}})},
      swipe(){recent=['a','b','c'];handlers.pickpointerdown({isPrimary:true,button:0,pointerId:1,clientX:10,clientY:20,timeStamp:1});
        handlers.pickpointerup({pointerId:1,clientX:84,clientY:20,timeStamp:210})},blocked:()=>targetBlocked?.windowId,state:()=>[active,mediaEpoch,captureEpoch,frame===null],
      expire(){now+=10000},
      paint(epoch=captureEpoch){
        renderedAt=now;
        rendered=frame={media_epoch:mediaEpoch,epoch,frameId:1,generation:epoch,protection:epoch};
        claimControl();
      },
      removeFromCatalog(){choices.splice(1,1)}})
  `, {
    sent,updates,opened,prompts,document:{hidden:false,addEventListener(){},removeEventListener(){}},masked:false,
    sceneProtocol,handlers,driveMedia(){},checkInterrupted(){},requestWindows(){},sceneWait:null,diagReset:0,numeric:v=>v,transientProof:()=>false,
    $:selector=>selector==='#jumpBack'?back:selector==='#pick'?pick:selector==='#hint'?{}:element,page:element,crypto:{randomUUID:()=>String(sent.length)},command:m=>sent.push(m),
    catalog:{clear(){},jumpBack(){},identity:w=>w.id,update:(_,id,title)=>updates.push([id,title])},
    keyboardUI:{targetDraft(){}},
    setTimeout(){},clearTimeout(){},setLease(){},takeMove(){},
    clearPill(){},stablePaint:()=>false,record(){},frameReady:()=>true,note(){},requestList(){},stopRecovery(){},cancelFirstPaint(){},close(){},
    cancelResume(){},clearInterval(){},diagnose(){},syncCharacter(){},badge(){},resetRatios(){}
  });
}

function jumpStatus(seq,sourceId='a',targetId='b',back=false,reason='focus_lost'){
  const epoch=10+seq;
  return {type:'targetStatus',targetState:reason,hostInstanceId:'host',sessionRev:7,targetRev:seq,
    windowId:back?targetId:sourceId,media_epoch:seq,epoch,generation:epoch,statusSeq:seq,
    inputReady:false,[back?'sourceReady':'autoFollow']:{seq,sourceId,targetId,epoch}};
}
function commit(f,epoch){
  const request=f.sent.at(-1);
  assert.equal(request.type,'selectTarget');
  f.reply({...request,type:'targetSelected',epoch,activationHandled:true});
}
for(const channel of ['frames','control']){
  test('unconfirmed autoFollow reconnects only to the confirmed window on '+channel+' loss',()=>{
    const f=fixture(true);
    f.reply(jumpStatus(1));
    assert.equal(f.sent[0].followSeq,1);
    assert.equal(f.sent[0].windowId,'b');
    if(channel==='frames')f.disconnectFrames();
    else{f.transport(false);f.transport(true)}
    assert.deepEqual(f.opened,['a']);
    assert.equal(f.pending(),false);
    assert.deepEqual([...f.stack()],[]);
  });
}
test('autoFollow commits once per session and fresh epoch, jumpBack raises only on click',()=>{
  const f=fixture(true),status=jumpStatus(1);
  for(const stale of [{sessionRev:5},{hostInstanceId:'other'},{epoch:10},{media_epoch:99},
    {inputPaused:'local_input'},{autoFollow:{...status.autoFollow,epoch:12}}]){
    const g=fixture(true);
    g.reply({...status,...stale,targetState:stale.inputPaused||status.targetState});
    assert.equal(g.sent.length,0);
  }
  f.reply(status);f.reply(status);
  assert.equal(f.sent.length,1);
  assert.deepEqual([...f.stack()],[]);
  assert.equal(f.sent[0].activate,undefined);
  assert.equal(f.sent[0].followSeq,1);
  assert.equal(f.sent[0].sessionRev,status.sessionRev);
  assert.equal(f.sent[0].targetRev,status.targetRev);
  commit(f,12);
  assert.deepEqual([...f.stack()],['a']);
  f.reply(jumpStatus(2,'b','c'));commit(f,13);
  assert.deepEqual([...f.stack()],['a','b']);
  f.back();
  assert.equal(f.sent.at(-1).windowId,'b');
  assert.equal(f.sent.at(-1).activate,true);
  commit(f,14);
  assert.deepEqual([...f.stack()],['a']);
});
for(const reason of ['destroyed','focus_lost']){
  test('only verified stack top returns passively on '+reason,()=>{
    const f=fixture(true);
    f.reply(jumpStatus(1));commit(f,12);
    const back=jumpStatus(2,'a','b',true,reason);
    f.reply({...back,sourceReady:{...back.sourceReady,sourceId:'c',seq:5}});
    assert.equal(f.sent.length,1);
    f.reply({...back,sourceReady:{...back.sourceReady,seq:6}});
    assert.equal(f.sent.at(-1).activate,undefined);
    assert.equal(f.sent.at(-1).windowId,'a');
    commit(f,13);
    assert.deepEqual([...f.stack()],[]);
  });
}
test('a new app outside the cached list and a cycle keep only connected return edges',()=>{
  const f=fixture(true);
  for(const [i,from,to] of [[1,'a','b'],[2,'b','c'],[3,'c','d'],[4,'d','b']]){
    f.reply(jumpStatus(i,from,to));commit(f,i+11);
  }
  assert.deepEqual([...f.stack()],['c','d']);
  f.back();commit(f,16);
  assert.deepEqual([...f.stack()],['c']);
  f.back();commit(f,17);
  assert.deepEqual([...f.stack()],[]);
});
test('picker and dock flick both discard jump history',()=>{
  for(const action of [f=>f.select('c'),f=>f.swipe()]){
    const f=fixture(true);
    f.reply(jumpStatus(1));commit(f,12);
    action(f);
    assert.deepEqual([...f.stack()],[]);
    assert.equal(f.sent.at(-1).activate,true);
  }
});

test('selection requests foreground immediately, then only claims passively after paint',()=>{
  const f=fixture();
  f.select('b');
  assert.equal(f.sent[0].type,'selectTarget');
  assert.equal(f.sent[0].activate,true);
  f.reply({...f.sent[0],type:'targetSelected',epoch:12,activationHandled:true,targetRev:7});
  assert.equal(f.sent.length,1);
  f.paint();
  assert.equal(f.sent[1].type,'acquire');
  assert.equal(f.sent[1].automatic,true);
  assert.equal(f.sent[1].activate,undefined);
  f.select('c');
  assert.equal(f.sent.at(-1).targetRev,7);
});

test('a legacy host still receives one explicit activation on its fresh capture only',()=>{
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

test('foreground denial retries from the pill while target protection opens the picker',()=>{
  let pill,action;
  const env={sceneProtocol:false,frame:{},localTakeover:false,shownNotice:'',viewOnly:false,
    targetBlocked:null,restoreRequest:null,clearRestore(){},syncCharacter(){},
    $:()=>({click(){action='pick'}}),announcePill:p=>pill=p,requestForeground:()=>action='retry'};
  runInNewContext(cut('  function targetNotice(', '  const video='),env);
  for(const code of ['foreground_locked','activate_failed']){
    env.targetNotice(code);
    assert.equal(pill.text,'未能激活窗口 · 点此重试');
    assert.equal(pill.onActivate,env.requestForeground);
  }
  env.targetBlocked={reason:'elevated_window'};
  env.targetNotice('protected','elevated_window');
  assert.equal(pill.text,'管理员窗口受系统保护 · 换个窗口');
  pill.onActivate();
  assert.equal(action,'pick');
});

test('leave carries only the currently held claim identity',()=>{
  const departure=cut('  function departure(){','  function leave(');
  const env={
    lease:'lease-7',leaseClaim:7,attempt:null,activeClaim:undefined,selection:null,targetBlocked:null,
    sessionRev:3,hostInstance:'host-1',scope:()=>({windowId:'editor',media_epoch:2,generation:9})
  };
  const owner=runInNewContext(`${departure};departure()`,env);
  assert.equal(owner.claim_id,7);
  assert.equal(owner.leaseId,'lease-7');
  env.lease=undefined;
  env.leaseClaim=7;
  const unheld=runInNewContext(`${departure};departure()`,env);
  assert.equal('claim_id' in unheld,false);
  assert.equal('leaseId' in unheld,false);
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
  const sent=[],raf=[],timers=[],notices=[];
  return runInNewContext(`
    const active='a',selected=active,mediaEpoch=1,captureEpoch=1,versioned=true,
      player={send:m=>sent.push(m)},frames={},frameBinding=1,frameLifetime=2000,
      performance={now:()=>now},page={},document={},switcher={},writable=true,
      maySelect=()=>true,command=player.send;
    let now=0,claimSerial=0,activation,privateMode=false,suspended=false,
      lease,selection,frame,masked=false,control,hostLocked,fragments,annex,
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
    ${cut('  function sameSession(', '  const api=')}
    const view={cancel(){}},exit=null;
    const api={heartbeat:()=>({type:'ping'})};
    function setLease(id,receipt){
      ${cut('    if(receipt?.claim_id!==undefined)activeClaim=',"    if(id)record('grant'")}
    }
    function depart(endRemote=false){
      const scope=()=>({windowId:active,media_epoch:mediaEpoch,generation:captureEpoch});
      ${cut('  function departure(){','    closeRatio();resizePending=preference=null;geometry={}')}
      }
      if(!endRemote)return leave();
      let exit;
      const stop={},ratioV1=true,crypto={getRandomValues:v=>v},finishExit=()=>{};
      ${cut('  stop.onclick=()=>{','  setLease(null);')}
      stop.onclick();
    }
    function deny(){deferInput('stale_frame')}
    function denial(m){
      ${cut("    if(sceneProtocol&&attempt&&!lease&&m.seq===undefined", "    if(ratioV1&&ratioReply(m))")}
    }
    function setTimeout(cb,ms){const t={cb,at:now+ms};timers.push(t);return t}
    const scope={windowId:'a',epoch:1,media_epoch:1,generation:1,protection:1};
    bound=true;
    ({sent,deny,depart,notices,reason:()=>inputReason,reconnect(){hostInstance=sceneRev=undefined;statusSeq=-1},hostStatus(hostInstanceId,statusSeq,sceneRev){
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
      grant(receipt={claim_id:attempt.claimId}){setLease('test',receipt);attempt=null;requested=false;activation=null}})
  `,{
    sent,raf,timers,notices,scene,initialScene,window:{},route:()=>'wifi',clearTimeout(t){if(t)t.done=true},requestAnimationFrame:fn=>raf.push(fn),
    takeMove(){},targetNotice(state){notices.push(state)},clearPill(){notices.push('clear')},expectFirstPaint(){},mediaVersion:()=>({media_epoch:1})
  });
}

for(const state of ['granted','pending','released','missing-claim','end_remote']){
  test('acquire releases input before leave without a stale lease: '+state,()=>{
    const f=staticWindow();
    f.paint(1);f.status(true,1);f.flush();
    if(state!=='pending')f.grant(state==='missing-claim'?{}:undefined);
    if(state==='released')f.stop();
    f.depart(state==='end_remote');
    assert.deepEqual(f.sent.map(m=>m.type),['acquire','releaseTargetInput',state==='end_remote'?state:'leave']);
    const [acquire,release,leave]=f.sent;
    assert.equal(acquire.claim_id,1);
    assert.equal(release.claim_id,acquire.claim_id);
    assert.equal(leave.claim_id,acquire.claim_id);
    assert.equal('leaseId' in leave,false);
    assert.deepEqual([leave.windowId,leave.media_epoch,leave.generation],['a',1,1]);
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
    assert.deepEqual(f.sent.slice(1).map(x=>[x.type,x.refresh,x.activate]),[['releaseTargetInput',undefined,undefined],['acquire',true,undefined]]);
  });
}
test('2 s idle pongs and late denials keep focus loss silent until one trusted recovery',()=>{
  for(const quick of [true,false]){
    const f=staticWindow(true);
    f.status(false,undefined,'focus_lost');f.paint(1);f.flush();
    for(let i=0;i<6;i++){f.tick(2000);f.status(false);f.deny();f.paint(2+i);f.flush()}
    assert.equal(f.reason(),'focus_lost');
    assert.equal(f.sent.length,0);
    const hints=()=>f.notices.filter(x=>x==='input_unavailable').length;
    assert.equal(hints(),0);
    f.touch();f.touch();f.tick(399);assert.equal(hints(),0);
    assert.equal(f.sent.at(-1).activate,true);
    if(!quick){f.tick(2);f.status(false);f.tick(2000);assert.equal(hints(),1)}
    f.status(true,7);f.tick(2000);
    assert.equal(hints(),quick?0:1);
    if(!quick)assert.ok(f.notices.includes('clear'));
  }
});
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
  assert.deepEqual(f.sent.map(m=>m.type),['acquire','releaseTargetInput']);
  f.status(true,2);f.paint(2);f.flush();
  assert.deepEqual(f.sent.filter(m=>m.type==='acquire').map(m=>m.frameId),[1,2]);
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
    let selected='a',lastSelection,selection,frame,hostLocked,restoring,suspended,background,resumePending,masked;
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
    visibilityCommand:()=>true,cancelFirstPaint(){},retireInput(){},switcher:{cancel(){}},
    command:m=>sent.push(m),retireMedia(){env.frames=null},open:()=>opened.push(env.selected),
    setTimeout(fn,ms){jobs.push({fn,ms})},clearTimeout(){}};
  runInNewContext(cut('  function selectVersioned(', '  function restoreSwitchTarget(')+
    cut('  function cancelResume()', '  function resumeMedia()')+
    cut('  function requestResume()', '  function sameSession('),env);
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
    assert.deepEqual(f.sent.slice(before).map(m=>m.type),denied?[]:['releaseTargetInput']);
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
  assert.equal(f.hostStatus('second',1,0),false);
  f.reconnect();
  assert.equal(f.hostStatus('second',1,0),true);
  assert.equal(f.hostStatus('second',2,1),true);
  assert.equal(f.hostStatus('second',3,0),false);
});

test('protection scope keeps host evidence dominant over target flags',()=>{
  const classify=runInNewContext(cut('  function protectionScope(', '  function protectMedia(')+'protectionScope');
  for(const payload of [{protection:'elevated_window'},{protectionScope:'target',blockReason:'elevated_window'}]){
    assert.equal(classify(payload),'target');
    for(const host of [{mediaProtected:true},{locked:true},{protectionScope:'host'},{inputPaused:'locked'}])
      assert.equal(classify({...payload,...host}),'host');
  }
  assert.equal(classify({targetState:'protected'}),'host');
  assert.equal(classify({error:'foreground_locked'}),null);
});

test('pill chord excludes both buttons only within their vertical band',()=>{
  const surface=readFileSync(new URL('../src/ui/remote-mobile/surface.js',import.meta.url),'utf8');
  const measure=runInNewContext(surface.slice(surface.indexOf('function pillInterval('),surface.indexOf('function dynamicPill('))+'pillInterval');
  const panel={left:0,right:390,top:0,bottom:500,start:74,end:74};
  const buttons=[{left:33.15,right:77.15,top:16,bottom:60},{left:312.85,right:356.85,top:16,bottom:60}];
  const band={left:0,right:390,center:195,height:31,panel,buttons};
  assert.equal(measure({...band,top:15}).maxWidth,219);
  assert.equal(measure({...band,top:69}).maxWidth,292);
  assert.equal(measure({...band,buttons:[],top:0}).left,82);
});

test('only the pending selection owns a target block, host lock overrides the retired window',()=>{
  const f=fixture();
  f.select('b');
  const request=f.sent[0];
  for(const type of ['pong','targetStatus'])for(const statusSeq of [1,5,100]){
    f.reply({type,statusSeq,windowId:'a',media_epoch:1,epoch:11,generation:11,protection:'elevated_window'});
  }
  assert.equal(f.blocked(),undefined);
  f.reply({...request,type:'targetSelected',epoch:12,generation:12,statusSeq:5,protectionScope:'target',blockReason:'elevated_window'});
  assert.equal(f.blocked(),'b');
  assert.equal(f.maySelect(),true);
  f.select('c');
  assert.deepEqual(f.opened,['c']);
  f.reply({type:'pong',windowId:'b',media_epoch:2,statusSeq:6,mediaProtected:true,protection:'elevated_window'});
  assert.equal(f.maySelect(),false);
});

test('retirement freezes first, drains the held gesture and cancels every queued input timer',()=>{
  const events=[],timers=new Set(['hold','move','deadline','resend','scene','proof']);
  const state=runInNewContext(`
    let inputFence=4,retiring=false,lease='old',moving=2,leaseClaim=19,mediaEpoch=7,captureEpoch=11,
      active='a',sessionRev=4,versioned=true,holdRenewal='hold',earlyCursor={},waitingForPaint={},
      lastIntent={},activation={},requested=true,attempt={claimId:19,deadline:'deadline',resend:'resend'},
      proofTimer='proof',sceneWait={timer:'scene'},presentedFrameId=1,latestPaint={},rendered={},control,
      sceneProtocol=true,frame={},fragments,annex,hostLocked=false,targetBlocked=null,
      inputReason='focus_lost',pendingVisibility={},retryInputAt=1;
    const mediaVersion=()=>({media_epoch:mediaEpoch}),command=m=>events.push(m),player={send:command},
      record=()=>{},targetNotice=()=>{},setLease=id=>lease=id;
    ${cut('  let movement,moveTimer,', '  function flushMove(')}
    ${cut('  function release(gestureId,','  // The static page')}
    ${cut('  function releaseTargetInput(', '  // Keep the pixels')}
    ${cut('  function retireInput(', '  function updateHostInput(')}
    movement={args:{gestureId:12}};moveTimer='move';
    const view={cancel(){events.push([retiring,inputFence]);release(12,false)}};
    retireInput('exit','released');
    [retiring,lease,movement,attempt,earlyCursor,waitingForPaint,latestPaint,rendered,inputReason]
  `,{events,clearTimeout:t=>timers.delete(t),clearInterval:t=>timers.delete(t)});
  assert.deepEqual([...events[0]],[true,5]);
  assert.deepEqual(events.slice(1).map(m=>[m.type,m.windowId,m.media_epoch]),[
    ['mouse_up','a',7],['releaseTargetInput','a',7]]);
  assert.equal(events[1].leaseId,'old');
  assert.equal(events[2].claim_id,19);
  assert.equal(timers.size,0);
  assert.deepEqual([...state],[false,null,null,null,null,null,null,null,'']);
});

test('desktop does not offer a switch or action for unavailable administrator control',()=>{
  const desktop=readFileSync(new URL('../src/ui/views/remote.js',import.meta.url),'utf8');
  assert.doesNotMatch(desktop,/管理员窗口控制|elevated|elevationConfirmed/);
  assert.doesNotMatch(desktop,/托盘常驻应用唤醒|trayConfigured/);
});
