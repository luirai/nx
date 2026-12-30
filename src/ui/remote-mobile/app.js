import {icon} from './icons.js?v=__NXV__';
import './notifications.js?v=__NXV__';
import {character,announcePill,clearPill,surface,scanPairing,motion,segmentedChoice} from './surface.js?v=__NXV__';
import {render,el,button} from './control.js?v=__NXV__';
import {windows} from './window.js?v=__NXV__';
import {relay,request,channel,directLabel,directRequest,savedRoute,recoverSavedRoute,useScanGrant,authorizationError,
  pairedComputers,computerPath,forgetComputer,routeMode,setRouteMode,routeStatus} from './relay.js?v=__NXV__';
const boot=window.NXBoot;
let scan=readScan(),pairing=false;
function readScan(){
  const hash=location.hash,params=new URLSearchParams(hash.slice(1));
  return {hash,ticket:params.get('pair'),key:params.get('k')};
}
function updateScan(){
  if(location.hash===scan.hash)return false;
  scan=readScan();
  return true;
}
function currentScan(attempt){
  return scan===attempt&&location.hash===attempt.hash;
}
function showWorkspace(){
  if(!$('#startup').hidden)boot.mounted();
}
let unavailableSince;
function connectionState(error){
  if(error.status===503){
    unavailableSince??=performance.now();
    if(performance.now()-unavailableSince<8000)return;
  }else unavailableSince=undefined;
  const state=error.terminal?'ended':error.unpaired?'missing':error.status===503?(error.offline?'waiting':'recovering'):
    error.status===409?'assets':'network';
  boot.show(state,error.status||'session');
}
function clearScan(attempt){
  if(!currentScan(attempt))return;
  if(attempt.proof)updatePairingProof(attempt.proof).catch(()=>{});
  if(attempt.hash)history.replaceState(history.state,'',location.pathname+location.search);
  scan=readScan();
}
const $=s=>document.querySelector(s);
const {failure}=globalThis.NXNotifications;
function note(text,persistent=false){
  if(!text){clearPill('status');return}
  announcePill({text,...(persistent?{kind:'connection',key:'control',persistent:true,feel:'search'}:{})});
}
const themeKey='nx-mobile-appearance';
const theme=matchMedia('(prefers-color-scheme: dark)');
const themeChoice=segmentedChoice($('#theme'),applyTheme);
function applyTheme(choice){
  try{localStorage.setItem(themeKey,choice)}catch{}
  syncTheme();
}
function syncTheme(){
  $('#themeName').textContent=$('#theme [aria-checked=true]').textContent;
  const root=document.documentElement;
  const next=themeChoice.value==='system'?(theme.matches?'dark':'light'):themeChoice.value;
  if(root.dataset.appearance===next)return;
  root.dataset.appearance=next;
  // Keep the live picture at its original brightness during a theme change.
  const settings=$('#overlaySheet.is-shown .sh-body');
  if(settings)motion(settings,[{opacity:.74},{opacity:1}],'--dur-ui');
}
function restoreTheme(){
  let saved;
  try{saved=localStorage.getItem(themeKey)}catch{}
  themeChoice.set(saved==='light'||saved==='dark'?saved:'system');
  syncTheme();
}
if(theme.addEventListener)theme.addEventListener('change',syncTheme);
else theme.addListener?.(syncTheme);
addEventListener('storage',event=>{if(event.key===themeKey||event.key===null)restoreTheme()});
restoreTheme();
let session,ws,online=false,writing=false,switching=false,retry,ping,last,lastGeneration,billingTimer;
async function api(path,data,signal){
  const epoch=generation;
  try{return await fetchApi(path,data,signal)}
  catch(e){
    // A 403 can arrive before the control channel closes. Never let an
    // old request tear down a newer authenticated connection.
    if(e.terminal&&epoch===generation&&online){
      win.forgetArt();disconnect(ws,false);
      session=null;sessionWanted=false;
      connectionState(e);
    }
    throw e;
  }
}
async function fetchApi(path,data,signal){
  if(relay){
    const epoch=generation, bound=session;
    if(bound&&online&&['status','resume/toggle','auto-relay/toggle','notifications/toggle','providers/refresh'].includes(path)){
      const local=directRequest(path,data,bound.csrf);
      if(local)return local;
    }
    return request(path,data,{csrf:bound?.csrf,signal,validate:()=>{
      if(epoch!==generation||session!==bound||!online||!bound?.write)throw Error('已断开连接');
    }});
  }
  const r=await fetch('/v2/'+path,{redirect:'error',cache:'no-store',method:data?'POST':'GET',signal,
    headers:data?{'Content-Type':'application/json','X-NX-CSRF':session?.csrf||''}:{},body:data?JSON.stringify(data):undefined});
  if(r.status===503)throw Object.assign(Error('连接暂未恢复'),{status:503});
  if(r.status===403)throw authorizationError(await r.json().catch(()=>null),path);
  if(r.headers.get('X-NX')!=='2')throw Error('network');
  if(!r.ok)throw Object.assign(Error('请求未完成'),{status:r.status});
  return r.json();
}
let requestedAccount,statusRequest=0;
function status(s,fromHttp=false){
  // Only a live list can announce a different Mobile instance. Its revision
  // is independent of the media host and starts over after a restart.
  if(s!==last&&last&&lastGeneration===generation){
    if(s.hostInstanceId!==last.hostInstanceId){
      if(fromHttp)return false;
      ++statusRequest;
    }else if(last.revision!=null&&(s.revision==null||s.revision<last.revision)){
      // A stale list can still narrow permissions for the current panel.
      if(!fromHttp&&!session.write)status(last);
      return false;
    }
  }
  if(requestedAccount&&requestedAccount.epoch===generation&&s.current?.id===requestedAccount.id){
    requestedAccount=null;character($('#screen')).react('wink');
  }
  win.suspend(switching||s.switching.active);
  activity(s);
  // Repainting the offline panel must not adopt its roster into a new connection.
  if(s!==last)lastGeneration=generation;
  last=s;
  $('#computerName').textContent=session.hostName||'电脑';
  showRoute();
  render(s,online&&session.write&&!writing,post,generation);
  clearTimeout(billingTimer);
  if(online&&s.provider_accounts?.some(row=>row.refreshing))
    billingTimer=setTimeout(refreshStatus,1500);
  return true;
}
function route(){return directLabel()||{relay:'云中继',tailscale:'私网',wifi:'局域网'}[session?.route]}
function showRoute(){
  $('#accountRefresh').disabled=!online||$('#accountRefresh').classList.contains('spin');
  const label=online?(route()||'已连接'):'离线';
  const badge=$('#routeBadge');
  $('#link span:last-child').textContent=label;
  $('#routeStatus').textContent=routeStatus(label);
  badge.textContent=label.replace(/直连$/,'');
  badge.hidden=false;
  $('#hubTitle').textContent=$('#computerName').textContent;
  $('#deviceName').textContent=$('#computerName').textContent;
  $('#deviceRoute').textContent=label;
  $('#home').classList.toggle('live',online);
  $('#home').setAttribute('aria-label',['电脑与连接',$('#computerName').textContent,label].join(' '));
}
async function refreshStatus(afterWrite=false){
  if(!online)return;
  const epoch=generation,request=++statusRequest;
  const current=()=>online&&epoch===generation&&request===statusRequest;
  try{
    const next=await api('status');
    if(current()&&status(next,true))return;
  }catch(e){
    if(current()&&afterWrite!==true)note(failure(e));
  }
  if(afterWrite===true&&epoch===generation)status(last);
}
async function post(path,data){
  if(writing||!online||!session.write)return;
  const sync=path==='notifications/toggle'?$('#syncHint'):null;
  if(sync)sync.hidden=true;
  function failed(message){
    if(!sync)return note(message);
    sync.hidden=false;sync.textContent=message;
  }
  switching=!!data.id;
  const epoch=generation;
  writing=true;status(last);
  if(data.id)data.requestId=crypto.getRandomValues(new Uint32Array(4)).join('-');
  try{
    const r=await api(path,data);
    if(epoch!==generation)throw Error('操作结果待核实');
    if(path==='providers/refresh'){
      if(!r.ok)note(failure(r,'刷新失败'));
    }else if(r.error||!r.ok)failed(failure(r,sync?'电脑未能保存通知设置，请重试':'操作失败'));
    else if(data.id){
      if(!r.alreadyCurrent)requestedAccount={id:data.id,epoch};
      note(r.alreadyCurrent?'已是当前账号':'已受理切换');
    }
  }catch(e){
    if(epoch===generation)failed(sync?(e.status===409?'电脑未能保存通知设置，请重试':'无法确认通知设置，请检查电脑连接'):failure(e,relay?'请确认操作结果':'操作失败'));
  }
  switching=writing=false;
  if(epoch!==generation){if(last&&session)status(last);return}
  await refreshStatus(true);
  if(sync&&sync.hidden&&epoch===generation&&last?.desktopControls?.notifications!==data.enabled)
    failed('未能确认电脑的通知设置，请重新连接后再试');
}
function socket(path,hello={}){
  const s=relay?channel(path):new WebSocket((location.protocol==='https:'?'wss':'ws')+'://'+location.host+'/v2/'+path);
  s.onopen=()=>s.send(JSON.stringify({...(typeof hello==='function'?hello():hello),csrf:session.csrf}));
  return s;
}
function command(data){return ws?.readyState===1&&ws.send(JSON.stringify(data))!==false}
function requestWindows(){
  if(ws?.readyState!==1||!listRequests?.begin())return false;
  command({type:'windows',...(win.ratioV1?{ratioV1:true}:{})});
  return true;
}
const win=windows(socket,command,note,requestWindows,()=>disconnect(ws,true),
  (body,signal,owner)=>{
    if(!online||!session?.write||session.csrf!==owner)throw Error('电脑连接已中断');
    return api('files/upload',body,signal);
  },()=>directLabel()?'direct':session?.route);
const activity=surface(win.lens);
scanPairing();
$('#accountSheet').addEventListener('sheetopen',refreshStatus);
const accountRefresh=$('#accountRefresh');
accountRefresh.onclick=async()=>{
  if(accountRefresh.disabled||!online)return;
  accountRefresh.disabled=true;
  accountRefresh.classList.add('spin');
  try{await refreshStatus()}finally{
    accountRefresh.disabled=!online;
    accountRefresh.classList.remove('spin');
  }
};
function listComputers(){
  const list=$('#otherComputers');
  list.replaceChildren();
  for(const {id,name} of pairedComputers()){
    const row=el('paired-row'),open=button('connection-line','',async()=>{
      // Revalidate after a rescan or a removal in another tab. Navigate to
      // the approved slot without forwarding any of the current session.
      const path=computerPath(id);
      if(!path)return listComputers();
      if(win.transferring&&!confirm('切换电脑将中断当前上传，继续吗？'))return;
      // Closing the sheet would itself navigate through the sheet history
      // and could cancel the host switch. Retire input at document exit.
      addEventListener('pagehide',()=>{
        sessionWanted=false;cancelRecovery();cancelProbe();
        ++generation;
        win.stopFiles();
        win.forgetDrafts();
        ws?.close();
        ws=null;
        addEventListener('pageshow',()=>location.reload(),{once:true});
      },{once:true});
      await win.forgetArt();
      if(computerPath(id)===path)location.assign(path);
    });
    open.setAttribute('aria-label','切换至 '+name);
    open.append(icon('desktop'),el('',name,'strong'),el('','已配对','small'));
    const remove=button('icon-button','',()=>{
      if(!confirm('从此浏览器移除「'+name+'」？再次连接需要重新扫码。'))return;
      win.forgetArt(id);
      forgetComputer(id);
      listComputers();
    });
    remove.setAttribute('aria-label','移除 '+name);
    remove.append(icon('close'));
    row.append(open,remove);
    list.append(row);
  }
}
if(relay){
  $('#routeOptions').hidden=false;
  $('#link').hidden=true;
  const choice=segmentedChoice($('#routeMode'),value=>{
    if(!setRouteMode(value))return;
    if(ws&&!ws.applyRouteMode()){
      win.protectRoute();
      disconnect(ws,false,true);
      recover();
    }
    showRoute();
  });
  choice.set(routeMode());
}
$('#connectionSheet').addEventListener('sheetopen',()=>{
  showRoute();listComputers();showPermission();refreshStatus();
});
addEventListener('storage',event=>{
  if($('#connectionSheet').classList.contains('is-shown')&&
    (!event.key||event.key.startsWith('nx-desktop:')||event.key.startsWith('nx-computer-name:')))listComputers();
});
let controllable=false;
function showPermission(){
  const permission=$('#permission');
  permission.hidden=false;
  permission.textContent=!online?'离线':session?.write===false||win.watching?'只读':
    controllable&&session?.write?'可控制':'暂不可控';
}
let generation=0,received=0,checking=false,stoppedSession,sessionWanted=false,retryCount=0;
let busy=false,takeover=false,probe,probeSerial=0;
const ownership=typeof BroadcastChannel==='function'?new BroadcastChannel('nx-mobile-control'):null;
let recovery;
function cancelRecovery(){
  clearTimeout(retry);
  recovery?.abort();
  recovery=null;
}
function setBusy(value){
  busy=value;
  if(!value){
    clearPill('busy');delete $('#dynamicPill').dataset.peer;return;
  }
  takeover=false;
  announcePill({kind:'connection',key:'busy',persistent:true,text:'已在另一页面控制 · 点击接管',
    onActivate:event=>{
      if(!busy||!event?.isTrusted||lifecycleHidden())return;
      setBusy(false);takeover=true;recover();
    }});
}
if(ownership)ownership.onmessage=({data})=>{
  if(busy&&data==='controlling')$('#dynamicPill').dataset.peer='true';
};
function cancelProbe(){clearTimeout(probe?.timer);probe=null}
function retryControl(){
  clearTimeout(retry);
  if(busy||!sessionWanted||lifecycleHidden())return;
  const delay=Math.min(4000,500*2**Math.min(retryCount++,3));
  retry=setTimeout(recover,Math.max(500,Math.min(4000,delay*(.8+Math.random()*.4))));
}
// One deadline or one backoff per connection. Repeated unsolicited errors
// do not postpone the next request or multiply timers.
let listRequests;
function listRecovery(current){
  let timer,pending=false,recovering=false,delay=3000;
  function cancel(){
    clearTimeout(timer);
    timer=undefined;
    pending=false;
  }
  function schedule(ms,fn){
    const id=timer=setTimeout(()=>{
      if(timer!==id||!current())return;
      timer=undefined;
      fn();
    },ms);
  }
  function backoff(){
    if(timer!==undefined)return;
    schedule(delay,()=>{
      delay=Math.min(delay*2,60000);
      requestWindows();
    });
  }
  return {
    begin(){
      if(!current()||pending)return false;
      cancel();
      pending=true;
      schedule(6000,()=>{
        pending=false;
        if($('#refresh').hasAttribute('aria-busy'))win.listTimeout();
        if(recovering)backoff();
      });
      return true;
    },
    failed(){
      recovering=true;
      if(pending)cancel();
      backoff();
    },
    reset(){cancel();recovering=false;delay=3000}
  };
}
function disconnect(s,again,preserve=again){
  if(s!==ws)return;
  if(again)s?.markFailure?.();
  win.stopFiles();
  win.resetNotifications();
  cancelProbe();cancelRecovery();
  ++generation;
  listRequests?.reset();
  if(online&&preserve)win.connection?.(true);
  if(preserve&&win.transport)win.transport(false);
  else win.leave(true);
  ws=null;online=false;
  clearInterval(ping);clearTimeout(retry);
  s?.close();
  controllable=false;showPermission();
  showRoute();$('#link').classList.remove('live');
  if(last&&session)status(last);
  if(again&&!lifecycleHidden()){
    if($('#screen').hidden)boot.show('network');
    else note('正在重连电脑…',true);
    retryControl();
  }
}
function connect(){
  if(lifecycleHidden()||ws||busy)return;
  const takeoverRequested=takeover;
  const s=ws=socket('control',()=>({...win.hello(),...(takeoverRequested?{takeover:true}:{})}));
  takeover=false;
  const identity=session,epoch=generation;
  const current=()=>s===ws&&session===identity&&generation===epoch;
  listRequests=listRecovery(()=>current()&&!document.hidden&&stoppedSession!==identity.csrf);
  let overflow=false,lastErrorAt=0,stableAt=0;
  received=Date.now();
  s.onroutesuspend=()=>{
    if(!current())return;
    cancelProbe();
    win.transport(false);
  };
  s.onroutechange=event=>{
    if(!current()||event?.routeGeneration!==undefined&&event.routeGeneration!==s.routeGeneration)return;
    cancelProbe();
    received=Date.now();
    win.protectRoute?.();
    win.transport(false);win.transport(true);
    showRoute();
    scheduleLifecycle();
  };
  s.onmessage=e=>{
    if(!current()||e.routeGeneration!==undefined&&e.routeGeneration!==s.routeGeneration)return;
    const m=JSON.parse(e.data);
    const isProbe=m.type==='pong'&&m.nonce!==undefined;
    if(isProbe&&(!currentProbe(probe)||!probe.nonces.includes(m.nonce)))return;
    if(probe&&currentProbe(probe)&&m.type){
      win.diagnose?.('control','response',generation,Date.now()-probe.at);
      cancelProbe();
      // Apply protection/revocation before resuming any picture.
      queueMicrotask(()=>{if(current()&&!busy&&!lifecycleHidden()&&sessionWanted)win.resumeMedia()});
    }
    received=Date.now();
    if(online&&stableAt&&received-stableAt>=5000)retryCount=0;
    if(isProbe){win.message(m);return}
    if(document.hidden&&m.type==='list'&&!m.stopped&&!['stopped','readonly'].includes(m.note))return;
    // A failed catalog refresh does not change the active target.
    if(m.type==='list'&&m.note==='error'&&!m.status&&stoppedSession!==session.csrf){
      // Clear once per failure episode. A manual refresh still gets its
      // result immediately even if duplicate errors are being coalesced.
      listRequests.failed();
      const now=Date.now();
      if(overflow&&now-lastErrorAt<5000&&!$('#refresh').hasAttribute('aria-busy'))return;
      lastErrorAt=now;
      if(!overflow&&!win.mediaSessions)win.leave(true);
      controllable=false;showPermission();
      overflow=true;
      const readOnly=session.write===false;
      if(online||$('#refresh').hasAttribute('aria-busy')){
        if(online)note('');
        win.message({type:'list',windows:[],note:readOnly?'readonly':'error'});
      }else note(readOnly?'这台手机没有控制权限，请在电脑上重新允许':'读取窗口失败，等待电脑重新发送…',true);
      return;
    }
    if(m.status||m.stopped||m.note==='stopped')showWorkspace();
    if(m.stopped||m.note==='stopped'){
      session.write=false;
      win.forgetArt();
      listRequests.reset();
      win.forgetDrafts();
      stoppedSession=session.csrf;sessionWanted=false;takeover=false;
      checking=false;
      win.leave(true);
      clearPill('control');
      note('');
    }else if(m.type==='busy'){
      clearPill('control');
      disconnect(s,false,true);showWorkspace();setBusy(true);return;
    }else if(m.type==='revoked'&&stoppedSession!==session.csrf){
      // A closed channel can signal revocation during desktop reconnection.
      // Stop input immediately and let /session verify the durable grant.
      takeover=false;
      disconnect(s,true);
      return;
    }
    const stopped=stoppedSession===session.csrf;
    // Only /session can grant write access. A negative list can narrow it
    // immediately, including the account controls rendered below.
    if(m.type==='list'&&m.note==='readonly'){
      win.forgetDrafts();win.forgetArt();
      session.write=false;
      win.leave(true);
      if(!m.status&&last)status(last);
    }
    if(m.status){
      for(const key of ['hostName','route','capabilities'])if(m[key]!=null)session[key]=m[key];
      win.bind(session);
      const reconnected=!online&&last&&!checking&&!stopped;
      if(!online&&!stopped&&!$('#screen').hidden&&m.note==='unknown')win.refresh();
      online=true;
      win.connection?.(false);
      if(reconnected)announcePill({text:'连接已恢复',icon:'check',feel:'smile'});
      if(!stopped)clearPill('control');
      stableAt||=received;
      $('#link span:last-child').textContent=route()||'已连接';
      $('#link').classList.add('live');
      if(session.write&&m.status.accountsDeferred&&lastGeneration===generation&&
         m.status.revision!=null&&last?.revision===m.status.revision&&!last.accountsDeferred&&
         last.hostInstanceId===m.status.hostInstanceId&&Array.isArray(last.accounts)){
        status({...m.status,accounts:last.accounts,accountsDeferred:false});
      }else{
        const changed=last&&last.hostInstanceId!==m.status.hostInstanceId;
        const accepted=status(m.status);
        if(accepted&&m.status.accountsDeferred&&(changed||$('#accountSheet').classList.contains('is-shown')))refreshStatus();
      }
    }
    if(stopped){
      controllable=false;showPermission();
      if(m.type==='list'||m.stopped||m.note==='stopped')
        win.message({type:'list',windows:[],note:'stopped',stopped:true});
      return;
    }
    if(m.type==='list'){
      const ready=online&&m.note!=='unknown'&&Array.isArray(m.windows);
      if(!ready||(overflow&&!m.status))return;
      if(m.note==='error')listRequests.failed();
      else listRequests.reset();
      overflow=false;
      const allowed=session.write===true&&m.supported===true;
      if(!allowed){m.windows=[];m.trayApps=[]}
      else {
        // Earlier Rust desktops sent title only. Preserve the opaque target id.
        const rows=m.windows;
        m.windows=rows.filter(w=>w&&typeof w.id==='string'&&w.id.trim()&&w.control!==false)
          .map(w=>{
            const label=[w.label,w.title].find(s=>typeof s==='string'&&s.trim());
            return {...w,label:label?.trim()||'未命名窗口'};
          });
        if(rows.length&&!m.windows.length&&!m.trayApps?.length)m.note='error';
      }
      if(session.write===false)m.note='readonly';
      else if(session.write!==true)m.note='error';
      else if(m.supported===false)m.note='console_only';
      checking=false;
      win.message(m);
      if(allowed){win.transport?.(true);scheduleLifecycle()}
      if(allowed)ownership?.postMessage('controlling');
      controllable=allowed&&m.windows.length>0&&!['locked','busy','error'].includes(m.note);
      showPermission();
      return;
    }
    win.message(m);
    if($('#connectionSheet').classList.contains('is-shown'))showPermission();
  };
  // Heartbeats alone do not prove that the initial desktop list arrived.
  const opened=Date.now();
  let sent=0,requested=false;
  ping=setInterval(()=>{
    if(s!==ws||!sessionWanted||lifecycleHidden()||hideSince!==undefined||probe)return;
    const elapsed=Date.now()-opened;
    if(online&&Date.now()-received>=4000)return resumeLifecycle(true);
    if(!online&&elapsed>=11000)return disconnect(s,true);
    if(!online&&!requested&&elapsed>=3000&&s.readyState===1){
      requested=true;
      if(!$('#startup').hidden)boot.show('slow');
      requestWindows();
    }
    if(Date.now()-sent>=2000){sent=Date.now();command(win.heartbeat())}
  },250);
  // WebSocket error precedes close and carries no code. Wait for the real 4009.
  s.onclose=e=>{
    if(s!==ws)return;
    if(e?.routeGeneration!==undefined&&e.routeGeneration!==s.routeGeneration)return;
    win.diagnose?.('control',e?.reason,generation,0,0,e?.code);
    if(e?.code===4009&&e.side!=='frames'){disconnect(s,false,true);showWorkspace();setBusy(true);return}
    disconnect(s,sessionWanted);
  };
}
async function recover(){
  if(lifecycleHidden()||ws||pairing||!sessionWanted||busy||recovery)return;
  clearTimeout(retry);
  const epoch=++generation,attempt=scan;
  const controller=recovery=new AbortController();
  // Includes time waiting for both the challenge lock and the wire lock.
  retry=setTimeout(()=>controller.abort(),15000);
  const current=()=>recovery===controller&&epoch===generation&&!lifecycleHidden()&&currentScan(attempt);
  try{
    const previous=attempt.ticket&&await recoverSavedRoute(controller.signal);
    if(!current())return;
    if(previous){
      clearScan(attempt);
      location.replace(previous);
      return;
    }
    const next=await api('session',undefined,controller.signal);
    controller.signal.throwIfAborted();
    if(!current())return;
    clearScan(attempt);
    // Wait for the desktop response before revealing the window list.
    if(session&&session.csrf!==next.csrf){
      win.forgetDrafts();win.leave(true);takeover=false;
    }
    win.preloadArt(next);
    unavailableSince=undefined;session=next;connect();
  }catch(e){
    if(!current())return;
    if(recovery===controller){clearTimeout(retry);recovery=null}
    if(e.unpaired||e.terminal)win.forgetArt();
    if((e.unpaired||e.terminal) && attempt.ticket){
      sessionWanted=false;
      if(relay)useScanGrant(attempt.key);
      await startPairing(attempt);
    }else{
      if($('#screen').hidden||e.terminal||e.unpaired)connectionState(e);
      else note('正在重连电脑…',true);
      if(!e.terminal&&!e.unpaired)retryControl();
      else {
        if(e.terminal)clearScan(attempt);
        win.forgetDrafts();
        win.leave(true);
        session=null;sessionWanted=false;$('#link span:last-child').textContent='离线';
      }
    }
  }finally{
    if(recovery===controller){clearTimeout(retry);recovery=null}
  }
}
function retryConnection(){
  const changed=updateScan();
  if(changed){cancelRecovery();takeover=false}
  if(recovery)return;
  clearTimeout(retry);
  if(changed&&scan.ticket&&ws)disconnect(ws,false);
  if(changed||!pairing)sessionWanted=true;
  recover();
}
let pageAway=false,pickerOpen=false,lifecycleTimer,hideSince,lastProbe;
function lifecycleHidden(){
  return pageAway||pickerOpen||document.hidden||navigator.onLine===false;
}
function currentProbe(request){
  return request&&probe===request&&request.socket===ws&&request.generation===generation&&
    request.routeGeneration===ws?.routeGeneration&&!lifecycleHidden();
}
function resumeLifecycle(force=false){
  if(lifecycleHidden()||!sessionWanted||busy)return;
  if(!ws){if(!recovery){win.resumeMedia();recover()}return}
  if(!online||probe)return;
  const recent=lastProbe?.socket===ws&&lastProbe.generation===generation&&
    lastProbe.routeGeneration===ws.routeGeneration&&Date.now()-lastProbe.at<1000;
  if(!recent&&(force||Date.now()-received>=4000||win.staleMedia)){
    const socket=ws,at=Date.now();
    const request=probe=lastProbe={socket,nonces:[],generation,routeGeneration:socket.routeGeneration,at};
    function verify(second){
      const nonce=++probeSerial;
      request.nonces.push(nonce);
      const deadline=second?Math.max(at+3000,received+10000):at+1500;
      request.timer=setTimeout(()=>{
        if(!currentProbe(request))return;
        const now=Date.now();
        if(received>at){probe=null;win.resumeMedia();return}
        win.diagnose?.('control',second?'probe_timeout':'probe_retry',generation,0,now-deadline);
        if(!second){socket.prepareDirect?.();verify(true);return}
        probe=null;
        if(socket.recoverDirect?.()){received=now;return}
        disconnect(socket,true);
      },Math.max(0,deadline-Date.now()));
      command({...win.heartbeat(),nonce,transportGeneration:generation,routeGeneration:socket.routeGeneration??0});
    }
    verify(false);
    return;
  }
  win.resumeMedia();
}
function scheduleLifecycle(event){
  clearTimeout(lifecycleTimer);
  if(lifecycleHidden()){
    if(hideSince===undefined){
      hideSince=performance.now();
      cancelProbe();lastProbe=null;cancelRecovery();
      listRequests?.reset();
      $('#windowSearch').blur();
      win.pauseMedia();
    }
    lifecycleTimer=setTimeout(()=>{
      if(lifecycleHidden())win.pauseMedia(true);
    },Math.max(0,260-(performance.now()-hideSince)));
  }else{
    const returning=hideSince!==undefined;
    hideSince=undefined;
    if(busy){setBusy(true);return}
    if(returning||event)resumeLifecycle(true);
    else if(win.needsResume)resumeLifecycle();
  }
}
addEventListener('pagehide',()=>{pageAway=true;scheduleLifecycle()});
addEventListener('pageshow',event=>{
  // Fresh navigation (including a computer switch) already started a session.
  // Only resume a page that was actually suspended.
  const returning=pageAway||event.persisted;
  pageAway=false;syncTheme();
  if(returning)scheduleLifecycle(event);
});
document.addEventListener('visibilitychange',()=>{
  if(!document.hidden)syncTheme();
  scheduleLifecycle(true);
});
addEventListener('blur',()=>win.interruptGesture());
addEventListener('focus',scheduleLifecycle);
addEventListener('online',scheduleLifecycle);
navigator.connection?.addEventListener?.('change',scheduleLifecycle);
addEventListener('offline',()=>{
  scheduleLifecycle();
  if(ws){ws.markFailure?.();disconnect(ws,false,true)}
  if(sessionWanted&&!busy)note('正在重连电脑…',true);
});
document.addEventListener('nx-picker-pause',()=>{pickerOpen=true;scheduleLifecycle()});
document.addEventListener('nx-picker-resume',()=>{pickerOpen=false;scheduleLifecycle()});
// A read/write transaction serializes the first scan across tabs. A browser
// with disabled storage can still finish a single open pairing.
function createPairingProof(){
  return Array.from(crypto.getRandomValues(new Uint8Array(32)),byte=>byte.toString(16).padStart(2,'0')).join('');
}
function updatePairingProof(consumed){
  return new Promise((resolve,reject)=>{
    const open=indexedDB.open('nx-pairing',1);
    open.onupgradeneeded=()=>open.result.createObjectStore('pending');
    open.onerror=open.onblocked=reject;
    open.onsuccess=()=>{
      const db=open.result, transaction=db.transaction('pending','readwrite');
      const rows=transaction.objectStore('pending'), route=location.pathname;
      const lookup=rows.get(route);
      let proof;
      lookup.onsuccess=()=>{
        const row=lookup.result;
        if(consumed){
          if(row?.proof===consumed)rows.delete(route);
        }else{
          proof=row?.until>Date.now()?row.proof:createPairingProof();
          rows.put({proof,until:Date.now()+180000},route);
        }
      };
      transaction.oncomplete=()=>{db.close();resolve(proof)};
      transaction.onabort=()=>{db.close();reject()};
    };
  });
}
async function startPairing(attempt){
  if(pairing)return;
  pairing=true;
  try{
    if(!attempt.proof)attempt.proof=await updatePairingProof().catch(createPairingProof);
    if(!currentScan(attempt))return;
    const proof=await api('pair',{ticket:attempt.ticket,proof:attempt.proof});
    if(!currentScan(attempt))return;
    if(!proof.ok){
      boot.show('pairing');
      while(currentScan(attempt)){
        await new Promise(r=>setTimeout(r,900));
        if(!currentScan(attempt))return;
        if((await api('pair',proof)).ok)break;
      }
      if(!currentScan(attempt))return;
      boot.show('boot');
    }
    sessionWanted=true;
  }catch(e){
    if(!currentScan(attempt))return;
    connectionState(e);
    if(e.terminal)clearScan(attempt);
    else retry=setTimeout(retryConnection,1500);
  }finally{
    pairing=false;
    if(updateScan())sessionWanted=true;
    if(sessionWanted)recover();
  }
}
// A failed CSS response can still expose an empty sheet. Only start a
// session after the browser has applied this layout and the shared palette.
const styles=getComputedStyle(document.documentElement);
const revision='__NXV__';
function pinned(name){
  const url='./'+name+'?v='+revision;
  const asset=Array.from(document.querySelectorAll('[integrity]')).find(tag=>
    [url,'/assets/'+revision+url.slice(1)].includes(tag.getAttribute('src')||tag.getAttribute('href')));
  return /^sha256-[A-Za-z0-9+/]{43}=$/.test(asset?.integrity);
}
// Unexpanded markers compare equal and malformed integrity metadata can
// be ignored by the browser. Never start pairing on a raw template.
if(boot.ready && /^[0-9a-f]{12}$/.test(revision) && ['app.js','mobile.css','tokens.css'].every(pinned) &&
   styles.getPropertyValue('--nx-mobile-version').trim()===revision &&
   ['--bg','--ink'].every(key=>styles.getPropertyValue(key).trim())){
  boot.loaded();
  updateScan();
  const previous=!scan.ticket&&savedRoute();
  if(previous)location.replace(previous);
  else {
    addEventListener('hashchange',()=>{
      if(location.hash!==scan.hash)retryConnection();
    });
    boot.retry(()=>{
      if($('#startup').dataset.state==='assets'){location.reload();return}
      if(pairing||document.hidden)return;
      if(ws&&!online)disconnect(ws,false,true);
      boot.show('retrying');
      retryConnection();
    });
    retryConnection();
  }
}else if(boot.ready){
  boot.loaded();
  boot.show('assets','integrity');
}
