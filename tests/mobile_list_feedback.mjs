import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {runInNewContext} from 'node:vm';
import {test} from 'node:test';
import assert from 'node:assert/strict';

// Evaluate only the list event handler, with local view spies. No startup,
// transport, credentials, browser, real timers or application actions.
const source=readFileSync(new URL('../src/ui/remote-mobile/app.js',import.meta.url),'utf8').replaceAll('\r\n','\n');
const permission=source.slice(source.indexOf('let controllable='),source.indexOf('let generation='));
const start=source.indexOf('  let overflow='),end=source.indexOf('  const opened=',start);
assert.ok(start>0&&end>start);
console.log('app.js LF SHA-256',createHash('sha256').update(source).digest('hex'));
const large={type:'list',note:'error',stopped:true,windows:[]};
const ready={type:'list',supported:true,status:{},windows:[{id:'example',control:true}]};
const stop={type:'list',note:'stopped',stopped:true,windows:[]};
function view(write=true,initial=null){
  let now=0;
  const state={renders:0,opens:0,rows:0,hint:'',clears:0};
  const elements=new Map();
  const $=name=>{
    if(!elements.has(name))elements.set(name,{hidden:false,classList:{add(){},contains(){return false}},hasAttribute:key=>key==='aria-busy'&&state.refreshing});
    return elements.get(name);
  };
  const s={};
  const env={s,ws:s,probe:null,$,showWorkspace(){},announcePill(){},clearPill(){},scheduleLifecycle(){},current:()=>true,listRequests:{failed(){},reset(){}},document:{hidden:false},ownership:null,Date:{now:()=>now},received:0,online:false,last:initial,lastGeneration:1,generation:1,checking:false,
    stoppedSession:null,session:{write,csrf:'local-view'},route:()=>'',showRoute(){},status(row){state.panel=env.last=row;env.lastGeneration=env.generation;return true},
    refreshStatus(){state.refetch=true},
    note(text){if(text){state.hint=text;state.renders++}},
    win:{forgetArt(){state.artCleared=true},forgetDrafts(){},leave(){state.rows=0;state.clears++},bind(){},open(){state.opens++},
         message(m){state.renders++;state.hint=m.note||'';state.rows=m.windows.length}}};
  runInNewContext(permission+source.slice(start,end),env,{timeout:500});
  if(initial)$('#accountSheet').classList.contains=()=>true;
  return {state,reconnect:()=>env.generation++,emit:m=>s.onmessage({data:JSON.stringify(m)}),advance:ms=>now+=ms,
    access:()=>$('#permission').textContent,
    disabled:()=>$('#permission').textContent!=='可控制'&&state.rows===0};
}
test('device permission follows the approved session and available windows',()=>{
  for(const [write,label] of [[true,'可控制'],[false,'只读'],[null,'暂不可控']]){
    const v=view(write);v.emit(ready);assert.equal(v.access(),label);
    v.emit(large);assert.notEqual(v.access(),'可控制');
  }
});
test('first overflow recovers when a normal list arrives at the same revision',()=>{
  const v=view();v.emit(large);assert.ok(v.disabled());
  v.emit({...ready,status:undefined});assert.ok(v.disabled());
  v.emit(ready);assert.equal(v.state.rows,1);assert.equal(v.state.hint,'');
});
test('a minute of repeated failures has bounded redraws and no refresh loop',()=>{
  const v=view();
  for(let i=0;i<600;i++){v.emit(large);v.advance(100)}
  assert.equal(v.state.opens,0);assert.ok(v.state.renders<=12,String(v.state.renders));
  assert.equal(v.state.clears,1);v.emit(ready);assert.equal(v.state.rows,1);
});
test('stop survives late errors and lists',()=>{
  const v=view();v.emit(large);v.emit(stop);v.advance(10000);v.emit(ready);v.emit(large);
  assert.ok(v.disabled());assert.equal(v.state.hint,'stopped');assert.equal(v.state.artCleared,true);
});
test('read-only failure preserves read-only feedback',()=>{
  const v=view(false);v.emit(ready);assert.equal(v.state.hint,'readonly');
  v.emit(large);assert.equal(v.state.hint,'readonly');assert.ok(v.disabled());
});
test('unknown permission remains unavailable without claiming read-only',()=>{
  const v=view(null);v.emit(large);v.emit(ready);assert.ok(v.disabled());assert.notEqual(v.state.hint,'readonly');
});
test('second error after recovery clears the displayed list immediately',()=>{
  const v=view();v.emit(ready);v.emit(large);v.emit(ready);v.emit(large);
  assert.ok(v.disabled());assert.equal(v.state.clears,2);
});

test('an explicit refresh receives its result without waiting for the cooldown',()=>{
  const v=view();v.emit(ready);v.emit(large);const n=v.state.renders;
  v.advance(100);v.state.refreshing=true;v.emit(large);
  assert.equal(v.state.renders,n+1);assert.equal(v.state.clears,1);
});
test('initial failure with a known read-only state keeps that explanation',()=>{
  const v=view(false);v.emit(large);assert.match(v.state.hint,/没有控制权限/);assert.ok(v.disabled());
});
test('previously populated view clears, waits for a complete list, and recovers',()=>{
  const v=view();v.emit(ready);v.emit(large);v.advance(10000);
  v.emit({...ready,status:undefined});assert.ok(v.disabled());
  v.emit(ready);assert.equal(v.state.rows,1);assert.equal(v.state.opens,0);
});

test('deferred account list needs the same connection, host and revision',()=>{
  const full={revision:1,hostInstanceId:'one',accounts:Array(200).fill({name:'x'.repeat(100)})};
  for(const change of ['none','connection','host','revision']){
    const v=view(true,full);
    if(change==='connection')v.reconnect();
    v.emit({...ready,status:{accountsDeferred:true,revision:change==='revision'?2:1,
      hostInstanceId:change==='host'?'two':'one'}});
    assert.equal(!!v.state.refetch,change!=='none',change);
    assert.equal(v.state.panel.accounts?.length,change==='none'?200:undefined,change);
  }
});

for(const race of ['host','revision','request','post','socket','wrong-host','lower-revision']){
  test('late mobile status cannot replace the latest roster: '+race,async()=>{
    const gets=[],paint=[];
    const row=(hostInstanceId,revision,name)=>({hostInstanceId,revision,accounts:[{name}],switching:{}});
    const env={online:true,generation:1,session:{write:true},last:null,lastGeneration:0,writing:false,switching:false,
      api:path=>path==='status'?new Promise(resolve=>gets.push(resolve)):Promise.resolve({ok:true}),
      win:{suspend(){}},activity(){},showRoute(){},$:()=>({}),clearTimeout(){},billingTimer:null,
      render:s=>paint.push(s.accounts[0].name),note(){},failure:e=>{throw e}};
    runInNewContext(source.slice(source.indexOf('let requestedAccount'),source.indexOf('function route()'))+
      source.slice(source.indexOf('async function refreshStatus'),source.indexOf('function socket(')),env);
    env.status(row('one',race==='lower-revision'?2:1,'initial'));
    const delayed=race==='post'?env.post('resume/toggle',{}):env.refreshStatus();
    await new Promise(resolve=>setImmediate(resolve));
    assert.equal(gets.length,1);
    if(race==='wrong-host'||race==='lower-revision'){
      gets[0](row(race==='wrong-host'?'other':'one',1,'late'));
      await delayed;
      assert.deepEqual(paint,['initial']);
      return;
    }
    const host=race==='host'?'two':'one',rev=race==='revision'||race==='socket'?2:1;
    if(race==='host'||race==='revision'||race==='socket')env.status(row(host,rev,'fresh'));
    else {
      const current=env.refreshStatus();
      gets[1](row(host,rev,'fresh'));
      await current;
    }
    if(race==='socket')env.status(row(host,1,'obsolete list'));
    gets[0](row('one',1,'late'));
    await delayed;
    assert.equal(env.last.accounts[0].name,'fresh');
    assert.ok(!paint.includes('late')&&!paint.includes('obsolete list'));
  });
}
