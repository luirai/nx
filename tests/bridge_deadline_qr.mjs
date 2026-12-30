import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import vm from 'node:vm';

const read = path => readFileSync(new URL('../' + path, import.meta.url), 'utf8');
const rust = read('rust/crates/nx-desktop/src/bridge.rs');
const qr = read('rust/crates/nx-desktop/src/qr_input.js');
const adapter = rust.match(/r#"\/\* \{marker\} \*\/[\s\S]*?"#,\s*qr_input/)[0]
  .slice(3).split('"#,')[0].replaceAll('{{','{').replaceAll('}}','}')
  .replace('{marker}','fixture').replace('{max_request_bytes}','1000000')
  .replace('{names}',JSON.stringify(['get_data','get_resume_details','get_request_status','switch','authenticator_choose','authenticator_preview','mfa_choose','mfa_clipboard']).slice(1,-1))
  .replace('{reads}', '"get_data","get_resume_details","get_request_status"')
  .replace('{dialogs}', '"authenticator_choose","mfa_choose"')
  .replace('{qr_input}',()=>qr);

function fixture(){
  const messages=[],timers=new Map(),events=new Map();
  let next=0,hostMessage;
  const window={
    addEventListener:(name,fn)=>events.set(name,fn),
    chrome:{webview:{
      postMessage:payload=>messages.push(JSON.parse(payload)),
      addEventListener:(_name,fn)=>{hostMessage=fn;},
    }},
    jsQR:()=>null,
  };
  const createElement=tag=>tag==='canvas'?{
    getContext:()=>({drawImage(){},getImageData:()=>({data:[]})}),
  }:{
    files:[],
    click(){this.oncancel();},
  };
  const context=vm.createContext({
    window,console,queueMicrotask,document:{createElement},navigator:{clipboard:{read:async()=>[]}},
    createImageBitmap:async blob=>({width:blob.width||1,height:blob.height||1,close(){}}),
    setTimeout:(callback,delay)=>{timers.set(++next,{callback,delay});return next;},
    clearTimeout:id=>timers.delete(id),
  });
  vm.runInContext(adapter,context);
  vm.runInContext(read('src/ui/remote-mobile/notifications.js'),context);
  return {api:window.pywebview.api,messages,timers,events,context,
    reply:(id,result)=>hostMessage({data:{id,result}}),
    expire:()=>{const [id,{callback}]=timers.entries().next().value;timers.delete(id);callback();}};
}

test('lost and late read replies leave concurrent and later requests usable',async()=>{
  const {api,messages,timers,reply,expire}=fixture();
  const lost=api.get_data(),live=api.get_data();
  reply(messages[1].id,{ok:true});
  assert.equal((await live).ok,true);
  assert.equal([...timers.values()][0].delay,12000);
  const expired=assert.rejects(lost,{code:'bridge_timeout',requestId:messages[0].id});
  expire();
  await expired;
  reply(messages[0].id,{ok:false});
  const next=api.get_data();
  reply(messages[2].id,{ok:true});
  assert.equal((await next).ok,true);
  assert.equal(timers.size,0);
});

test('a lost mutation reports a request ID, can read its receipt and never resends it',async()=>{
  const {api,messages,timers,events,reply,expire}=fixture();
  const mutation=api.switch('fixture');
  assert.equal([...timers.values()][0].delay,90000);
  const rejected=assert.rejects(mutation,{code:'bridge_result_unknown',requestId:messages[0].id});
  expire();
  await rejected;
  const receipt=api.get_request_status(messages[0].id);
  assert.equal(messages[1].method,'get_request_status');
  reply(messages[0].id,{ok:true});
  reply(messages[1].id,{ok:true,operation_id:'switch-1'});
  assert.equal((await receipt).operation_id,'switch-1');
  const abandoned=assert.rejects(api.get_data(),{message:'bridge_destroyed'});
  events.get('pagehide')();
  await abandoned;
  assert.equal(timers.size,0);
});

test('local QR adapter preserves cancellation and actionable image and clipboard errors',async()=>{
  const {api,context,messages}=fixture();
  assert.equal((await api.authenticator_choose()).cancelled,true);
  const failure=context.NXNotifications.failure;
  const rejects=async (request,code,phrase)=>assert.rejects(request,error=>{
    assert.equal(error.code,code);
    assert.match(failure(error),phrase);
    return true;
  });
  await rejects(api.mfa_clipboard(),'qr_clipboard_empty',/Ctrl\+V/);
  context.navigator.clipboard.read=async()=>{throw Error('private diagnostic');};
  await rejects(api.mfa_clipboard(),'qr_clipboard_denied',/无法读取剪贴板/);
  await rejects(api.mfa_clipboard({image:{size:13*1024*1024}}),'qr_image_too_large',/裁剪/);
  await rejects(api.mfa_clipboard({image:{size:5,width:5000,height:5000}}),'qr_image_too_large',/裁剪/);
  await rejects(api.mfa_clipboard({image:{size:5}}),'qr_not_recognized',/清晰图片/);
  context.document.createElement=()=>({click(){throw Error('private path');}});
  await rejects(api.mfa_choose(),'qr_picker_failed',/无法读取图片/);
  context.document.createElement=()=>({files:Array(51).fill({}),click(){this.onchange();}});
  await rejects(api.authenticator_choose(),'qr_too_many',/50 张/);
  assert.deepEqual(messages,[]);
});

// Exercise the production poll and action closures with the real bridge deadlines.
function panelClock(){
  const f=fixture(), source=read('src/ui/app.js');
  const block=(a,b)=>source.slice(source.indexOf(a),source.indexOf(b,source.indexOf(a)));
  let now=0;
  const schedule=f.context.setTimeout;
  f.context.setTimeout=(fn,ms)=>schedule(fn,now+ms);
  f.context.Date={now:()=>now};
  f.context.api=(m,...args)=>f.api[m==='relay'?'switch':m](...args);
  vm.runInContext(read('src/ui/runtime.js'),f.context);
  vm.runInContext([
    'const {readEpoch,coalescedRefresh}=window.NXRuntime;',
    block('  const navigation = readEpoch();','  function homeContent()'),
    'let bridgeId=0,bridgeError="",acting=false,switchNotice=null,switchNoticeTimer=null,switchInProgress=false,sequence=0,pollTimer=null,controlOperation=null;',
    'const pendingSwitchNotices=[],switchResults=new Set(),dismissed=new Set(),config={},panelVisible=true,defaults={},actionLabels={},actionResults={};',
    'let data={accounts:[]},ui={vaultExpanded:new Set(),inlineLoading:{},inlineRequests:{},disclosures:new Set(),resumeExpanded:new Set(),resumeCollapsed:new Set()},quotaFailureKeys=new Map(),refreshId=null,workflowResume=false,connected=true,backgroundRefreshing=false,resetSubmission=null;',
    'const app={},preferences={readTicket(){},reconcile(){}},feedback={finish(){}},isRefresh=()=>false,busy=()=>acting,applyAppearance=()=>{},failure=e=>e.message,notifyFailure=()=>{},$=()=>null;',
    'const frames=[],paintNotifications=()=>frames.push(bridgeError),renderHome=paintNotifications,render=()=>{if(window.breakRender)throw Error("view failed");paintNotifications()};',
    block('  let switchGate=', '  window.chrome?.webview'),
    block('  async function actionFrom(', '  const agentUsageReads='),
    block('  function schedulePoll(', '  applyAppearance(data.settings.appearance);'),
    'const renderSheet=paintNotifications;',
    block('  async function loadInline(', '  const settingDisclosureKeys='),
    'Object.assign(window,{poll,action,loadInline,presentSwitchNotice,frames,ui,pollDiagnostics,view:()=>[bridgeError,data.current,readHint]});'
  ].join('\n'),f.context);
  const tick=async ms=>{
    const end=now+ms;
    for(;;){
      await new Promise(resolve=>setImmediate(resolve));
      const next=[...f.timers].sort((a,b)=>a[1].delay-b[1].delay)[0];
      if(!next||next[1].delay>end)break;
      now=next[1].delay; f.timers.delete(next[0]);next[1].callback();
    }
    now=end;
  };
  return {...f,...f.context.window,tick,reads:()=>f.messages.filter(m=>m.method==='get_data')};
}

for(const manual of [true,false])test('22s switch shields a 12s in-flight read and refreshes once, manual='+manual,async()=>{
  const f=panelClock();
  void f.poll();await f.tick(0);
  if(manual)void f.action('relay','fixture');
  f.presentSwitchNotice({start:true,active:true,text:'切换中'});
  await f.tick(5000);void f.poll();
  await f.tick(12000);
  assert.equal(f.frames.some(Boolean),false);
  assert.equal(f.reads().length,1);
  await f.tick(5000);
  f.presentSwitchNotice({result:true,operation_id:'switch-1',text:'完成'});
  if(manual)f.reply(f.messages.find(m=>m.method==='switch').id,{committed:true,operation_id:'switch-1'});
  await f.tick(0);assert.equal(f.reads().length,2);
  f.reply(f.reads()[1].id,{accounts:[],current:'new'});
  f.reply(f.reads()[0].id,{accounts:[],current:'stale'});
  await f.tick(0);assert.equal(f.view()[1],'new');assert.equal(f.reads().length,2);
  assert.equal(f.frames.some(Boolean),false);
});

test('late inline history cannot overwrite fresh details or leave a stale loading state',async()=>{
  for(const switching of [true,false])for(const timeout of [false,true]){
    const f=panelClock(), key='resume-history';
    f.ui.page='settings';f.ui.disclosures.add(key);
    const old=f.loadInline(key);
    await f.tick(0);
    const details=()=>f.messages.filter(m=>m.method==='get_resume_details');
    assert.equal(f.ui.inlineLoading[key],'loading');
    if(switching){
      f.presentSwitchNotice({start:true,active:true,text:'切换中'});
      f.presentSwitchNotice({result:true,operation_id:'switch-1',text:'完成'});
    }else void f.poll(true);
    await f.tick(0);
    assert.equal(f.ui.inlineLoading[key],'idle');
    assert.equal(f.ui.inlineRequests[key],undefined);
    f.reply(f.reads()[0].id,{accounts:[],current:'new'});
    await f.tick(0);
    f.reply(details()[1].id,[{id:'new',items:[]}]);
    await f.tick(0);
    assert.equal(f.ui.resumeDetails[0].id,'new');
    if(timeout)await f.tick(12000);
    else f.reply(details()[0].id,[{id:'old',items:[]}]);
    await old;
    assert.equal(f.ui.resumeDetails[0].id,'new');
    assert.equal(f.ui.inlineLoading[key],'ready');
    assert.equal(f.ui.inlineRequests[key],undefined);
  }
});

test('a lost switch looks up the receipt once before refreshing',async()=>{
  const f=panelClock(), result=f.action('switch','fixture');
  await f.tick(90000);
  assert.deepEqual(f.messages.map(m=>m.method),['switch','get_request_status']);
  f.reply(f.messages[1].id,{ok:true,operation_id:'committed'});
  await f.tick(0);
  assert.equal(f.reads().length,1);
  f.reply(f.reads()[0].id,{accounts:[]});
  assert.equal((await result).operation_id,'committed');
  assert.equal(f.ui.submitted,'committed');
  assert.equal(f.reads().length,1);
});

test('an early stale read cannot replace the panel even before the bridge deadline',async()=>{
  const f=panelClock();
  void f.poll();await f.tick(0);
  const switching=f.action('switch','fixture');
  await f.tick(5000);
  f.reply(f.reads()[0].id,{accounts:[],current:'old'});
  await f.tick(0);
  assert.equal(f.view()[1],undefined);
  f.reply(f.messages[1].id,{ok:false});
  await f.tick(0);assert.equal(f.reads().length,2);
  f.reply(f.reads()[1].id,{accounts:[],current:'restored'});
  assert.equal(await switching,null);
  assert.equal(f.view()[1],'restored');
});

test('missing native result releases the watchdog and resumes scheduled reads',async()=>{
  const f=panelClock();
  f.presentSwitchNotice({start:true,active:true,text:'切换中'});
  await f.tick(104999);
  assert.equal(f.reads().length,0);
  await f.tick(1);
  assert.equal(f.reads().length,1);
  f.reply(f.reads()[0].id,{accounts:[]});
  await f.tick(5000);
  assert.equal(f.reads().length,2);
});

test('details timeout and view errors preserve core data and diagnostics contain no payload',async()=>{
  const f=panelClock();
  f.ui.page='resume';
  void f.poll();await f.tick(0);
  f.reply(f.reads()[0].id,{accounts:[],current:'fixture-only'});
  await f.tick(0);assert.equal(f.messages[1].method,'get_resume_details');
  await f.tick(12000);
  assert.equal(f.view()[1],'fixture-only');
  assert.match(f.view()[2],/读取较慢/);
  assert.equal(f.pollDiagnostics.at(-1).elapsedMs,12000);
  f.ui.page=null;
  f.context.window.breakRender=true;
  void f.poll();await f.tick(0);
  f.reply(f.reads().at(-1).id,{accounts:[],current:'fixture-only'});
  await f.tick(0);
  assert.equal(f.pollDiagnostics.at(-1).kind,'view');
  assert.equal(f.frames.some(Boolean),false);
  assert.doesNotMatch(JSON.stringify(f.pollDiagnostics),/fixture-only|view failed/);
});
