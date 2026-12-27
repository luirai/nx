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
    const trayApps=[],switcher={playing:false},updateHostInput=()=>{};
    ${cut('  const focusPause=', '  let lastIntent,')}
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
    function open(){opened.push(selected)}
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
    sent,updates,opened,prompts,document:{hidden:false},
    $:()=>element,page:element,crypto:{randomUUID:()=>String(sent.length)},command:m=>sent.push(m),
    catalog:{clear(){},update:(_,id,title)=>updates.push([id,title])},
    keyboardUI:{targetDraft(){}},
    setTimeout(){},clearTimeout(){},setLease(){},takeMove(){},
    frameReady:()=>true,note(){},requestList(){},stopRecovery(){},cancelFirstPaint(){},close(){},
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
