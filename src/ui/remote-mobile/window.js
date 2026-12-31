import {mountIcons,icon} from './icons.js?v=__NXV__';
import {shortcuts} from './shortcuts.js?v=__NXV__';
import {files} from './files.js?v=__NXV__';
import {announcePill,clearPill,directory,motion,windowSwitch,character,viewportOrientation} from './surface.js?v=__NXV__';
import {keyboard} from './keyboard.js?v=__NXV__';
const $=s=>document.querySelector(s);
import {viewport,tools} from './viewport.js?v=__NXV__';
import {playback} from './rtc.js?v=__NXV__';
import {relay,directLabel} from './relay.js?v=__NXV__';
import {frameFragments,fragmentsProtocol,physicalPicture} from './media.js?v=__NXV__';

const frameDuration=Math.round(1e6/30);
const protocol='annexb-v1',frameBinding='protection-v1';
const config={codec:'avc1.42401F',codedWidth:1056,codedHeight:704,
  hardwareAcceleration:'prefer-hardware',optimizeForLatency:true};
const baselineProtocol='annexb-v2',hdCodec='avc1.42C01F',fullHdCodec='avc1.42C028';
// Permission feedback must be visible even when a connection notice is waiting.
function notifyNotice(text){
  announcePill({text,priority:3});
}
async function supported(videoConfig){
  try{
    if((await VideoDecoder.isConfigSupported(videoConfig)).supported)return true;
    videoConfig.hardwareAcceleration='no-preference';
    return (await VideoDecoder.isConfigSupported(videoConfig)).supported;
  }catch{return false}
}
async function capability(){
  if(!isSecureContext||typeof window.VideoDecoder?.isConfigSupported!=='function'||
    typeof window.EncodedVideoChunk!=='function')return;
  const full={...config,codec:fullHdCodec,codedWidth:1920,codedHeight:1080};
  const hd={...config,codec:hdCodec,codedWidth:1280,codedHeight:720};
  const [v1,vhd,vfull]=await Promise.all([supported({...config}),supported(hd),supported(full)]);
  if(vfull)return {annexFullHD:fullHdCodec,annexHD:hdCodec,...(v1?{video:protocol,codec:config.codec}:{})};
  if(vhd)return {annexHD:hdCodec};
  if(v1&&relay)return {video:protocol,codec:config.codec};
}

function baselineConfig(meta,offer){
  const hd=meta.codec===hdCodec&&offer?.annexHD===hdCodec;
  const full=meta.codec===fullHdCodec&&offer?.annexFullHD===fullHdCodec;
  if((!hd&&!full)||meta.version!==2||
    !Array.isArray(meta.encoded)||meta.encoded.length!==2||
    !Number.isSafeInteger(meta.configRev)||meta.configRev<1)return;
  const [w,h]=meta.encoded;
  if(![w,h].every(n=>Number.isInteger(n)&&n>=16&&n<=(full?1920:1280)&&n%2===0)||
    Math.ceil(w/16)*Math.ceil(h/16)>(full?8192:3600))return;
  return {...config,codec:meta.codec,codedWidth:w,codedHeight:h,hardwareAcceleration:'no-preference'};
}

// ACK in decode order after painting. Cancel both decoder and queued animation
// callbacks when an authority boundary changes, even on a stalled background tab.
export function annexPlayer(ack,valid,draw,offer){
  let decoder,last,epoch,protection,format,revision,width,height,disabled=false,timer;
  let stalls=0;
  const pending=new Map();
  function reset(action){
    clearTimeout(timer);
    const old=decoder;decoder=null;
    if(old&&old.state!=='closed')old.close();
    if(action==='jpeg')disabled=true;
    for(const [id,row] of pending){
      cancelAnimationFrame(row.raf);row.image?.close();
      if(action)ack(id,action,row.meta);
    }
    pending.clear();last=null;
  }
  function watchdog(){
    clearTimeout(timer);
    if(!pending.size)return;
    const versioned=Number.isSafeInteger(pending.values().next().value.meta.media_epoch);
    timer=setTimeout(()=>reset(versioned&&++stalls<2?'idr':'jpeg'),versioned?1000:750);
  }
  function init(meta,videoConfig){
    const current=new VideoDecoder({
      error(){if(decoder===current)reset(last==null?undefined:'jpeg')},
      output(image){
        if(decoder!==current){image.close();return}
        if(format===baselineProtocol&&(image.displayWidth!==width||image.displayHeight!==height)){
          image.close();reset('jpeg');return;
        }
        const id=Math.round(image.timestamp/frameDuration),row=pending.get(id);
        if(!row||row.image){image.close();reset('jpeg');return}
        row.image=image;
        row.raf=requestAnimationFrame(()=>{
          if(decoder!==current)return;
          if(!valid(row.meta)){reset('idr');return}
          if(pending.keys().next().value!==id){reset('jpeg');return}
          try{draw(row.meta,image)}
          catch{reset('jpeg');return}
          image.close();pending.delete(id);stalls=0;ack(id,undefined,row.meta);watchdog();
        });
      }
    });
    decoder=current;epoch=meta.epoch;protection=meta.protection;
    format=meta.video;
    revision=meta.configRev;
    width=videoConfig.codedWidth;height=videoConfig.codedHeight;
    current.configure(videoConfig);
  }
  function prepare(meta){
    // Configure an empty decoder during the capture fence. It has no pixel
    // history and still needs a key frame from this exact epoch and boundary.
    if(disabled||decoder||!epoch||epoch!==meta.epoch)return;
    if(format===protocol)try{init({...meta,video:protocol},config)}catch{reset()}
  }
  function push(meta,bytes){
    const id=meta.frameId;
    if(disabled){ack(id,'jpeg',meta);return}
    if(!valid(meta)){reset('idr');ack(id,'idr',meta);return}
    const videoConfig=meta.video===baselineProtocol?baselineConfig(meta,offer):
      meta.video===protocol&&meta.codec===config.codec&&offer?.video===protocol?config:null;
    if(!videoConfig){reset('jpeg');ack(id,'jpeg',meta);return}
    if(decoder&&(epoch!==meta.epoch||protection!==meta.protection||format!==meta.video||
      revision!==meta.configRev||width!==videoConfig.codedWidth||height!==videoConfig.codedHeight||
      (last!=null&&id!==last+1)))reset('idr');
    if((!decoder||last==null)&&!meta.key){ack(id,'idr',meta);return}
    pending.set(id,{meta});last=id;
    try{
      if(pending.size>3)throw Error();
      if(!decoder)init(meta,videoConfig);
      if(pending.size===1)watchdog();
      decoder.decode(new EncodedVideoChunk({type:meta.key?'key':'delta',
        timestamp:id*frameDuration,duration:frameDuration,data:bytes}));
    }catch{reset('jpeg')}
  }
  return {push,reset,prepare};
}

const standards=[[1,1],[3,4],[4,3],[9,14],[14,9],[9,16],[16,9],[2,3],[3,2],[4,5],[5,4],[5,8],[16,10],[3,5],[5,3]];
export function ratioLabel({w,h}){
  const x=w/h;
  const common=standards.filter(([a,b])=>Math.abs(x*b/a-1)<=.02000001)
    .sort(([a,b],[c,d])=>Math.abs(x*b/a-1)-Math.abs(x*d/c-1))[0];
  if(common)return common.join(':');
  let best,error=Infinity;
  for(let d=1;d<=24;d++){
    const n=Math.round(x*d),e=Math.abs(n/d-x);
    if(n>0&&n<=99&&e<error){best=[n,d];error=e}
  }
  return best&&error<=.015*x?best.join(':'):decimalRatio(x);
}
function decimalRatio(x){
  return x>=1?x.toFixed(2)+':1':'1:'+(1/x).toFixed(2);
}
export function ratioChoices(favorite,[w,h],wide){
  const out=[],apart=(a,b)=>Math.abs(a-b)>=.05*Math.max(a,b);
  for(const ratio of [favorite,{w,h},...(wide?[[16,9],[4,3],[1,1]]:[[4,3],[3,4],[1,1]]).map(([w,h])=>({w,h}))]){
    if(!ratio||!(ratio.w>0&&ratio.h>0))continue;
    const value=ratio.w/ratio.h;
    if(out.some(a=>!apart(a.value,value)))continue;
    let label=ratioLabel(ratio),shown=()=>{const [a,b]=label.split(':');return a/b};
    if(out.some(a=>!apart(a.shown,shown())))label=decimalRatio(value);
    if(out.some(a=>!apart(a.shown,shown())))continue;
    out.push({ratio,label,shown:shown(),value});
    if(out.length===3)break;
  }
  return out;
}

export function windows(socket,command,note,requestWindows,reconnectControl,upload,route=()=>undefined){
  mountIcons();
  let activation,draftSession='',writable=false;
  const page=$('#screen'),canvas=$('#plane canvas'),stop=$('#control'),refresh=$('#refresh');
  const actor=character(page);
  const picture=physicalPicture(canvas);
  let viewportRevision=0,viewportKey,viewportReport,viewportTimer,fragments,hdPicture=false;
  const isRefinement=image=>image?.kind==='png'||(image?.kind==='jpeg'&&image.still===true);
  function viewportChanged(layout){
    if(!layout)return;
    const {cssWidth,cssHeight,dpr,zoom,orientation,roi}=layout;
    const report={cssWidth,cssHeight,dpr,zoom,orientation,roi,physical:layout.physical,preset:'auto',stillJpeg:true};
    const key=JSON.stringify(report),changed=key!==viewportKey;
    if(changed){
      viewportKey=key;
      viewportReport={...report,revision:++viewportRevision};
      clearTimeout(viewportTimer);
      if(versioned&&frames)viewportTimer=setTimeout(()=>{
        if(frames&&!selection)command({type:'viewport',...mediaVersion(),viewport:viewportReport});
      },40);
    }
    if(hdPicture&&changed)picture.viewport(layout,true);
  }
  let closing,leaving=false,frames,frame,lease,seq=0,choices=[],active='',watch;
  let activeTitle='';
  let versioned=false,activateSelection=false,mediaEpoch=0,nextMediaEpoch=0,captureEpoch=0,selection,selectionTimer,framePing,restoring=false;
  let abandonedMediaEpoch=0,lastSelection;
  let claimSerial=0,staleRebindUsed=false;
  let reconnectTimer,recoverTarget='',failures=0,stableSince=0;
  function stopRecovery(){
    clearTimeout(reconnectTimer);recoverTarget='';failures=0;stableSince=0;
    page.classList.remove('media-reconnecting');
    actor.recovery('media',false,false);
  }
  let suspended=false,selected='',caps={},permitted=false;
  let continuity=false,localTakeover=false,visibilitySeq=0,viewOnly=false,background=false,wirePaused=false,hostPaused=false,hostInputReady=true;
  let resumePending,transportGeneration=0,inputFence=0,inputReason='',retryInputAt=0;
  let sceneProtocol=false,sceneRev,repairHint,retaining=false,latestPaint,sceneWait;
  const transientProof=reason=>['stale_frame','capture_wait','scene_changed','stale_claim','foreground_busy','claim_pending'].includes(reason);
  function mediaState(recovering){
    clearTimeout(repairHint);
    const render=()=>{
      actor.recovery('media',recovering);
      page.classList.toggle('media-reconnecting',recovering);
      if(!recovering)clearPill('media');
    };
    if(recovering)repairHint=setTimeout(render,400);else render();
  }
  let hostInstance,sessionRev,selectionRevision,targetBlocked,retiring=false,earlyCursor,statusSeq=-1,targetState='',targetGeneration,lastInputRefresh=-Infinity;
  const focusPause=reason=>['focus_lost','occluded','local_input','foreground_locked','activate_failed'].includes(reason);
  const refreshPause=reason=>['input_unavailable','stale_frame'].includes(reason);
  let presentedFrameId,proofTimer,legacyRevoked;
  let lastIntent,waitingForPaint,leaseClaim,activeClaim;
  // Store only numeric fields and locally enumerated codes. Never retain a
  // message, a binding string, a lease ID or application content.
  const events=new Array(512),origin=performance.now();
  let nextEvent=0,diagReset=0;
  const codes=new Set(['ready','capture_wait','local_input','focus_lost','foreground_locked','activate_failed',
    'elevated_window','protected','locked','occluded','minimized','hidden','destroyed','display_changed','window_too_large',
    'view_only','read_only','media_paused','stale_frame','input_unavailable','disconnected','lease_revoked',
    'foreground_busy','observer_unavailable','scene_changed','claim_pending','stale_claim','invalid_binding','invalid_request','ack_failed','rejected',
    'proof_wait','paint_wait','reply_wait','send_failed','acquired','focus','released','idr','jpeg','targetStatus','pong']);
  const numeric=value=>Number.isSafeInteger(value)?value:undefined;
  function record(stage,reason,m={},kind){
    const lane=route();
    events[nextEvent++%events.length]=Object.freeze({
      ms:Math.floor(performance.now()-origin),stage,reason:codes.has(reason)?reason:undefined,
      target:active?mediaEpoch:0,route:['direct','wifi','relay','tailscale','private'].includes(lane)?lane:undefined,
      media_epoch:mediaEpoch,captureEpoch,capture_reset:diagReset,statusSeq:numeric(statusSeq),
      claim_id:numeric(m.claim_id??attempt?.claimId??leaseClaim),frame:numeric(m.frameId??frame?.frameId),
      sceneRev:numeric(sceneRev),presented:numeric(presentedFrameId),ack:numeric(m.ack),kind,inputReady:hostInputReady,
      inputPaused:codes.has(inputReason)?inputReason:undefined,lease:!!lease});
  }
  function diagnose(role,reason,generation,rtt=0,late=0,code){
    const known=['direct_media','direct_control','transport','receive_overload','send_overload','response',
      'probe_retry','probe_timeout','busy','host_reconnecting','rate_control','rate_frames','route_change'];
    events[nextEvent++%events.length]=Object.freeze({ms:Math.floor(performance.now()-origin),
      role,reason:known.includes(reason)?reason:'close',generation:numeric(generation),
      rtt:numeric(Math.max(0,rtt)),late:numeric(Math.max(0,late)),code:numeric(code)});
  }
  Object.defineProperty(window,'__nxRemoteDiag',{value:Object.freeze({snapshot(){
    const cutoff=performance.now()-origin-60000,start=nextEvent%events.length;
    return Object.freeze(events.slice(start).concat(events.slice(0,start)).filter(e=>e.ms>=cutoff));
  }})});
  const unavailable=()=>!!targetBlocked||['destroyed','display_changed','window_too_large','minimized','hidden','protected'].includes(targetState);
  const scope=()=>({windowId:active,...mediaVersion(),generation:targetGeneration??(captureEpoch||undefined)});
  let shownNotice='',restoreRequest,pendingVisibility;
  function clearRestore(){
    clearTimeout(restoreRequest?.timer);
    restoreRequest=null;
  }
  function canRestore(){
    return continuity&&versioned&&maySelect()&&!viewOnly&&!wirePaused&&!hostPaused&&!selection&&
      active&&active===selected&&targetState==='minimized'&&Number.isSafeInteger(scope().generation);
  }
  function restoreFailed(){
    if(!restoreRequest||restoreRequest.failed)return;
    restoreRequest.failed=true;
    clearTimeout(restoreRequest.timer);
    if(canRestore())targetNotice('minimized');
  }
  function restoreWindow(){
    if(!canRestore()||restoreRequest&&!restoreRequest.failed)return;
    const binding=scope(),request=restoreRequest={generation:binding.generation};
    // ShowWindowAsync can acknowledge before the window is visible again.
    request.timer=setTimeout(()=>{if(restoreRequest===request)restoreFailed()},3000);
    if(!command({type:'restoreWindow',...binding}))restoreFailed();
  }
  function syncCharacter(){
    const localInput=!!(localTakeover&&active&&selected===active&&!selection&&writable&&!viewOnly&&
      !hostLocked&&!masked&&!suspended&&!restoring&&!background&&!unavailable()&&frames);
    actor.patch({localInput,resuming:localInput&&!!attempt?.intent});
  }
  function targetNotice(state,elevation,pending,record=true){
    if(sceneProtocol&&state==='stale_frame'||state==='input_unavailable'&&!recoveryHint?.shown)return;
    if(!frame&&['stale_frame','paint_wait','reply_wait','input_unavailable'].includes(state))return;
    if(localTakeover&&active&&['','ready','capture_wait','focus_lost'].includes(state))state='local_input';
    const before=shownNotice;
    shownNotice=state;
    if(record)targetState=state;
    syncCharacter();
    if(record&&state!=='minimized')clearRestore();
    if(state==='minimized'){
      $('#hint').hidden=true;
      if(restoreRequest&&restoreRequest.generation!==scope().generation)clearRestore();
      if(canRestore()&&activation?.id===active&&activation.mediaEpoch===mediaEpoch&&
         !activation.painted&&!activation.restoreSent&&performance.now()<activation.until){
        activation.restoreSent=true;
        restoreWindow();
      }
      if(restoreRequest&&!restoreRequest.failed){clearPill('target');return}
    }
    const gone=state==='window_too_large'||state==='destroyed'||state==='display_changed'||state==='hidden';
    const elevated=elevation==='elevated_window';
    const protectionText=elevated?'管理员窗口受系统保护 · 换个窗口':targetBlocked?'此窗口暂不可控 · 换个窗口':'电脑已锁定';
    const text={window_too_large:'窗口尺寸过大，请在电脑端缩小后重试',local_input:'电脑正在操作 · 点击恢复',destroyed:'窗口已关闭',display_changed:'屏幕布局已更改',minimized:restoreRequest?.failed?'恢复窗口失败 · 点此重试':
      viewOnly?'窗口已最小化':'窗口已最小化 · 点此恢复',
      hidden:'窗口暂不可见',protected:protectionText,
      input_unavailable:'正在恢复窗口操控',
      paint_wait:'等待新画面 · 点此重试',reply_wait:'电脑未响应 · 点此重试',
      send_failed:'操控未恢复 · 点此重试',rejected:'操控被拒 · 点此重试',
      observer_unavailable:'电脑输入监测不可用，已暂停操控',stale_frame:'操控暂不可用 · 点此重试',foreground_locked:'未能激活窗口 · 点此重试',
      activate_failed:'未能激活窗口 · 点此重试',read_only:'当前仅可观看',input_blocked:'窗口暂未就绪'}[state];
    if(!text){clearPill('target');return}
    const retry=['local_input','paint_wait','reply_wait','send_failed','rejected','stale_frame',
      'foreground_locked','activate_failed'].includes(state);
    const onActivate=gone||targetBlocked?()=>$('#pick').click():
      state==='minimized'&&canRestore()?restoreWindow:retry?requestForeground:undefined;
    announcePill({text,kind:'connection',key:'target',persistent:true,
      icon:state==='protected'?'desktop':'window',feel:state==='protected'?'lock':undefined,onActivate});
    $('#hint').hidden=true;
  }
  const video=$('#videoStage video'),catalog=directory(select,command,actor,requestWindows),receipts=new Map();
  let trayApps=[],trayWake;
  const unresolved=new Map();
  function badge(){
    syncCapsules();
  }
  let iconTimer,iconPass=0,iconSet='';
  function refreshArtwork({supported,iconsPending,windowIconsPending}){
    // Modern tray batches resolve through artVersions. Re-enumerating them
    // would rotate the handles while their transfers are still in flight.
    const ids=supported&&(windowIconsPending??iconsPending)?
      choices.filter(w=>w.kind!=='display').map(w=>'window:'+w.id):[];
    if(supported&&iconsPending&&windowIconsPending===undefined)
      for(const app of trayApps)if(!app.iconDataUrl)ids.push('tray:'+app.id);
    const key=ids.length?JSON.stringify(ids.sort()):'';
    if(key!==iconSet){
      clearTimeout(iconTimer);iconTimer=undefined;iconPass=0;iconSet=key;
    }
    if(!key||iconPass>=5||iconTimer)return;
    iconTimer=setTimeout(()=>{
      iconTimer=undefined;
      if(!document.hidden&&!page.hidden&&!suspended&&writable&&requestWindows())iconPass++;
    },650*2**iconPass);
  }
  let moving=0,rtcLive=false,annex,offer;
  const videoCapability=capability().then(value=>offer=value);
  const player=playback(video,command,(m,image)=>present(m,true,image),m=>api.message(m),()=>{
    if(rtcLive){frame=null;setLease(null)}
    rtcLive=false;
    note('已切换到兼容画面');
  });
  // Why the list is empty has to be visible: the phone cannot inspect the PC.
  const reasons={console_only:'此电脑缺少窗口采集组件，仅支持控台',
    readonly:'这台手机没有控制权限，请在电脑上重新允许',
    locked:'电脑已锁屏，解锁后会自动恢复',
    busy:'电脑切号中',
    stopped:'电脑已停止共享，请重新配对',
    empty:'电脑当前没有可控制的窗口',
    error:'读取窗口失败，点刷新重试',
    unknown:'正在读取电脑窗口…'};
  function listHint(text){
    refresh.hidden=false;
    refresh.classList.toggle('spin',refresh.hasAttribute('aria-busy'));
    if(text===reasons.unknown||!text||['请选择窗口',reasons.empty,reasons.locked].includes(text)){
      clearPill('catalog');return;
    }
    const retry=text===reasons.error||text.includes('超时');
    announcePill({kind:'status',key:'catalog',text,persistent:retry||text===reasons.stopped||text===reasons.readonly,
      onActivate:retry?requestList:undefined});
  }
  function finishList(text){
    refresh.removeAttribute('aria-busy');
    refresh.setAttribute('aria-label','刷新窗口列表');
    listHint(text);
  }
  function requestList(){
    if(page.hidden||!requestWindows())return;
    refresh.setAttribute('aria-busy','true');
    refresh.setAttribute('aria-label','读取中');
    listHint(reasons.unknown);
  }
  // Keep pointer events below the relay rate even on 120 Hz phones.
  let movement,moveTimer,sampled=-1,lastMove=-Infinity;
  function takeMove(){
    clearTimeout(moveTimer);
    const batch=movement;movement=null;
    return batch;
  }
  function flushMove(){
    const batch=takeMove();
    if(batch){lastMove=performance.now();transmit('move',null,batch)}
  }
  function inputLease(){
    return !retiring&&!exit&&!hostLocked&&!sceneWait&&!waitingForPaint&&!selection&&!suspended&&!viewOnly&&hostInputReady&&!resumePending&&!inputReason&&!unavailable()&&lease&&frameReady(frame)&&!screenLease?.paused?lease:null;
  }
  // Count unique browser paint opportunities, not received packets, decoder
  // outputs or animation callbacks for multiple pictures in one refresh.
  let scrollRun;
  function scrolling(now){
    if(!scrollRun||now-scrollRun.last>400)scrollRun={start:now,frames:0};
    scrollRun.last=now;
  }
  function scrollPaint(meta){
    const run=scrollRun;
    if(!run||meta.image?.kind==='repeat'||run.queued||performance.now()-run.last>400)return;
    run.queued=true;
    requestAnimationFrame(time=>{
      run.queued=false;
      if(run!==scrollRun||document.hidden||time<run.start)return;
      run.frames++;
      const elapsed=time-run.start;
      if(elapsed>=1000){
        $('#scrollRate').textContent=(1000*run.frames/elapsed).toFixed(1)+' 帧/秒';
        $('#recentScroll').hidden=false;
        run.start=time;run.frames=0;
      }
    });
  }
  function send(type,value,extras={}){
    if(!inputLease())return;
    if(type==='move'){
      if(!movement){
        movement=extras;
        // Keep room for paint receipts on the ordered socket. Keep the
        // leading sample immediate and coalesce intermediate absolute
        // positions instead of queuing stale moves ahead of taps.
        // An HTTPS relay page may already be sending over the direct data channel.
        const cadence=relay&&!rtcLive&&!directLabel()&&bound?1000/18:1000/60;
        const delay=cadence-(performance.now()-lastMove);
        if(delay<=0)flushMove();
        else moveTimer=setTimeout(flushMove,delay);
      }else movement=extras;
      return true;
    }
    flushMove();return transmit(type,value,extras);
  }
  function transmit(type,value,extras){
    if(!inputLease())return;
    if((type==='text'||type==='key')&&!canType())return;
    const {follow,receipt,operation:requestedOperation,...args}=extras;
    const operation=continuity&&receipt&&requestedOperation!==false&&(type==='text'||type==='key')?
      {...(requestedOperation||{operationId:crypto.getRandomValues(new Uint32Array(4)).join('-')}),
        ...scope(),generation:control?.generation??frame.epoch}:null;
    const nextSeq=rtcLive&&type==='move'?undefined:seq+1;
    const moveId=moving+Number(type==='move');
    if(player.send({type,value,...args,operationId:operation?.operationId,segmentIndex:operation?.segmentIndex,
      leaseId:lease,moveId,seq:nextSeq,generation:control?.generation,protection:frame.protection,
      windowId:active,epoch:frame.epoch,frameId:sceneProtocol&&!target?presentedFrameId??frame.frameId:frame.frameId,
      ...(sceneProtocol?{sceneRev}:{}),...binding(frame),...mediaVersion()})===false)return;
    if(type==='mouse_down'&&sceneProtocol){
      clearInterval(holdRenewal);
      const owner=lease;
      holdRenewal=setInterval(()=>{
        if(inputLease()!==owner){clearInterval(holdRenewal);return}
        command({type:'hold',leaseId:owner,gestureId:args.gestureId});
      },500);
    }
    if(type==='wheel')scrolling(performance.now());
    moving=moveId;
    if(nextSeq!==undefined)seq=nextSeq;
    if(receipt&&nextSeq!==undefined){
      const pending={receipt,operation,token:args.gestureId,input:type==='key'||type==='text'};
      pending.timer=setTimeout(()=>{
        if(operation&&command({type:'operationStatus',...operation}))
          pending.timer=setTimeout(()=>settle(nextSeq,false),1500);
        else settle(nextSeq,false);
      },3000);
      receipts.set(nextSeq,pending);
    }
    return type==='tap'?nextSeq:true;
  }
  function settle(n,ok){
    const pending=receipts.get(n);
    if(!pending)return;
    receipts.delete(n);clearTimeout(pending.timer);pending.receipt(ok);
  }
  function interruptReceipts(){
    for(const [n,p] of receipts){
      if(p.operation){
        if(unresolved.size>=32)unresolved.delete(unresolved.keys().next().value);
        unresolved.set(p.operation.operationId,{...p.operation,at:performance.now()});
      }
      settle(n,false);
    }
  }
  function checkInterrupted({windowId,media_epoch,generation}){
    for(const [id,p] of unresolved){
      if(performance.now()-p.at>30000){unresolved.delete(id);continue}
      if(p.queried||p.windowId!==windowId||p.media_epoch!==media_epoch||p.generation!==generation)continue;
      const {at,...operation}=p;
      if(command({type:'operationStatus',...operation}))p.queried=true;
    }
  }
  let holdRenewal;
  function release(gestureId,finished){
    clearInterval(holdRenewal);
    if(finished&&inputLease()&&movement?.gestureId===gestureId)flushMove();
    if(lease)player.send({type:'mouse_up',leaseId:lease,gestureId,moveId:moving,
      ...(versioned?{windowId:active,epoch:captureEpoch}:{}),...mediaVersion()});
  }
  // The static page can outlive the host connection. Require proof on each new lease.
  let inputAck=false;
  const frameLifetime=2000;
  // A continuity host verifies its scene on every input and revokes on
  // boundary changes. Keep the legacy draw deadline for other carriers.
  const stablePaint=()=>continuity&&versioned&&bound&&!target&&hostInputReady&&presentedFrameId!==undefined&&
    !!frame&&frame.epoch===captureEpoch&&frame.media_epoch===mediaEpoch;
  // A scoped presentation remains eligible while its reply is in flight.
  // Only a desktop lease can authorize input, regardless of this predicate.
  const submittedPaint=meta=>sceneProtocol&&bound&&!target&&latestPaint&&
    latestPaint.epoch===meta.epoch&&latestPaint.media_epoch===mediaEpoch&&latestPaint.ack===meta.frameId;
  const canEdit=()=>permitted&&inputAck;
  const canType=()=>canEdit()&&!!inputLease();
  // A still window may stop painting. Recheck at expiry, without creating a
  // timer per frame or revoking the lease and the local editor on a stall.
  let typingTimer;
  function watchTyping(){
    if(typingTimer||!canEdit())return;
    keyboardUI.syncSubmit();
    if(canType()&&!stablePaint())typingTimer=setTimeout(()=>{
      typingTimer=0;
      watchTyping();
    },Math.max(1,Math.ceil(frameLifetime-(performance.now()-drawnAt))));
  }
  let lastDraftRefresh=-Infinity;
  function requestDraftFrame(){
    const now=performance.now();
    if(stablePaint()||!versioned||!frames||!viewportReport||!canEdit()||!lease||!maySelect()||
       selection||!frame||!accepts(frame)||masked||hostPaused||wirePaused||
       now-drawnAt<frameLifetime||now-lastDraftRefresh<400)return;
    // Reassert the same geometry with a newer revision. The host schedules
    // an immediate capture without changing target, media epoch or lease.
    lastDraftRefresh=now;
    clearTimeout(viewportTimer);
    viewportReport={...viewportReport,revision:++viewportRevision};
    command({type:'viewport',...mediaVersion(),viewport:viewportReport});
  }
  function capabilities(){
    shortcutUI.capabilities(caps,canEdit());
  }
  let screenLease;
  const fileUI=files(upload);
  const keyboardUI=keyboard(send,canEdit,note,fileUI,open=>view.typing(open),canType,requestDraftFrame,actor);
  const shortcutUI=shortcuts(keyboardUI.runShortcut);
  const view=viewport(send,takeMove,release,inputLease,viewportChanged,()=>caps),reset=view.reset;
  let previousTarget='';
  const {close}=tools(()=>view.cancel(),()=>{catalog.film();requestWindows()},keyboardUI,catalog.showSearch,
    ()=>{previousTarget=selected;stop.click()},()=>{if(previousTarget)select(previousTarget)},actor);
  const switcher=windowSwitch(close,restoreSwitchTarget,updateCatalog);
  const fn=$('#fnKey'),seamKeys=$('#seamKeys'),rail=$('#quickBar');
  let railMotion;
  function keys(open,inEditor){
    railMotion?.cancel();railMotion=null;
    const barRail=open&&!inEditor;
    if(open)$('#bar').toggleAttribute('data-rail',barRail);
    fn.setAttribute('aria-expanded',String(open&&inEditor));
    seamKeys.setAttribute('aria-expanded',String(open&&!inEditor));
    if(open){
      if(inEditor)$('#pasteComputer').after(rail);
      else $('#bar').append(rail);
    }
    $('#pasteComputer').inert=open&&inEditor;
    rail.inert=!open;
    if(!open&&rail.hidden){$('#bar').removeAttribute('data-rail');return}
    if(!rail.animate||matchMedia('(prefers-reduced-motion: reduce)').matches){
      rail.hidden=!open;if(!open)$('#bar').removeAttribute('data-rail');return;
    }
    rail.hidden=false;
    const frames=inEditor
      ?[{clipPath:'inset(0 100% 0 0)'},{clipPath:'inset(0)'}]
      :[{clipPath:'inset(0 0 0 100%)',transform:'translateX(18px)'},{clipPath:'inset(0)',transform:'none'}];
    const animation=railMotion=rail.animate(frames,
      {duration:open?(inEditor?230:250):(inEditor?170:190),direction:open?'normal':'reverse',
       easing:'cubic-bezier(.22,.76,.2,1)'});
    animation.finished.then(()=>{
      if(railMotion!==animation)return;
      railMotion=null;
      if(!open){rail.hidden=true;$('#bar').removeAttribute('data-rail')}
    },()=>{});
  }
  $('#island').addEventListener('pillannounce',()=>{
    if($('#bar').hasAttribute('data-rail'))keys(false,false);
  });
  fn.onclick=()=>keys(fn.getAttribute('aria-expanded')!=='true',true);
  seamKeys.onclick=()=>keys(seamKeys.getAttribute('aria-expanded')!=='true',false);
  document.addEventListener('pointerdown',e=>{
    if(rail.hidden||rail.inert||e.target.closest('#quickBar,#fnKey,#seamKeys,#fullscreenEnter'))return;
    const outside=rail.parentElement===$('#bar')&&e.target.closest('#trackpad,#pad');
    keys(false,false);
    if(outside){e.preventDefault();e.stopImmediatePropagation()}
  },true);
  new MutationObserver(()=>{
    if(rail.parentNode===$('#bar'))keys(false,false);
  }).observe($('#kbdSheet'),{attributeFilter:['inert']});
  $('#reconnectStage').onclick=()=>{close(true);reconnectControl()};
  function enableInput(enabled){
    permitted=enabled=enabled&&!waitingForPaint&&!selection&&!suspended&&!viewOnly&&hostInputReady&&!resumePending&&!inputReason&&!unavailable();
    view.control(enabled);badge();capabilities();
    $('#keyboard').disabled=$('#floatKeys').disabled=!canEdit();
    $('#fullRatio').disabled=!enabled;
    $('#seamFiles').disabled=!canEdit()||!fileUI.enabled();
    seamKeys.disabled=!canEdit();
    if(!canEdit()&&!$('#kbdSheet').inert&&!continuity&&!keyboardUI.keepingEditor&&!localTakeover)keyboardUI.toggle(false);
    if(enabled&&!inputAck)announcePill({key:'input-update',text:'直输停用，请更新电脑端',persistent:true});
    else clearPill('input-update');
    if(!enabled)interruptReceipts();
    if(!enabled)keyboardUI.clear();
    else {keyboardUI.refreshGuard();watchTyping();queueMicrotask(submitPreference)}
  }
  // The host may keep the same lease during a transient display check.
  // Only a negotiated non-picker stream can prove that continuity.
  function syncScreenLease(){
    if(!screenLease)return;
    const {ws,windowId,epoch,generation}=screenLease;
    if(ws!==frames&&!retaining||windowId!==active||target||control?.state!=='CONTROLLING'||
       control.epoch!==epoch||control.generation!==generation||control.confirm||
       (frame&&frame.epoch!==epoch)){
      setLease(null);
      return;
    }
    const paused=!frameReady(frame)||frame.confirm===true;
    if(paused===screenLease.paused)return;
    screenLease.paused=paused;
    if(paused){
      view.cancel();sampled=seq;
    }
    enableInput(!paused);
  }
  function resumeForeground(intent){
    if(intent?.openKeyboard&&canType()&&$('#kbdSheet').inert)keyboardUI.toggle(true);
  }
  function setLease(id,receipt){
    earlyCursor=null;clearInterval(holdRenewal);
    if(sceneProtocol&&Number.isSafeInteger(receipt?.sceneRev))sceneRev=receipt.sceneRev;
    keyboardUI.clear();
    view.cancel();
    interruptReceipts();
    // Authority and the first fresh foreground paint can arrive in either order.
    const intent=id&&lastIntent?.claimId&&lastIntent.claimId===receipt?.claim_id?lastIntent:null;
    waitingForPaint=intent&&!(rendered?.epoch===receipt.epoch&&rendered.frameId>intent.frameId)?intent:null;
    if(id){
      clearRecoveryHint();cancelSceneWait();clearClaimTimers();
      keyboardUI.targetDraft(selected,draftSession);
      localTakeover=false;
      if(Number.isSafeInteger(receipt?.presentedFrameId)&&receipt.presentedFrameId>0)
        presentedFrameId=sceneProtocol&&Number.isSafeInteger(receipt.baseFrame)?receipt.baseFrame:receipt.presentedFrameId;
      clearProofWait();
      hostInputReady=true;
      activation=attempt=null;
      if(inputReason){inputReason='';targetNotice('',undefined,undefined,false)}
      if(waitingForPaint)waitForProof();
    }
    inputAck=!!id&&receipt?.inputAck==='lease-v1';
    cancelResize();
    sizeReport(receipt,id);
    clipboardSequence=clipboardRequest=undefined;
    if(receipt?.claim_id!==undefined)activeClaim=receipt.claim_id;
    lease=id;leaseClaim=id?receipt?.claim_id:undefined;
    if(id)record('grant','acquired',receipt);
    seq=moving=0;sampled=-1;lastMove=-Infinity;
    screenLease=null;
    if(id&&bound&&!target&&receipt?.state==='CONTROLLING'&&receipt.windowId===active&&
       receipt.epoch===frame?.epoch&&Number.isSafeInteger(receipt.generation)){
      screenLease={ws:frames,windowId:active,epoch:receipt.epoch,generation:receipt.generation,paused:false};
      syncScreenLease();
    }
    enableInput(!!lease&&!masked&&!screenLease?.paused);
    syncCharacter();
    if(!waitingForPaint)resumeForeground(intent);
  }
  function releaseTargetInput(){
    if(!versioned||!active||!captureEpoch)return;
    command({type:'releaseTargetInput',sessionRev,claim_id:attempt?.claimId??leaseClaim??activeClaim,
      windowId:active,epoch:captureEpoch,...mediaVersion()});
  }
  let recoveryHint,routeQuietUntil=0;
  function clearRecoveryHint(){
    if(!recoveryHint)return;
    clearTimeout(recoveryHint.timer);
    if(recoveryHint.shown)clearPill('target');
    recoveryHint=null;
  }
  function scheduleRecoveryHint(){
    if(recoveryHint)return;
    const hint=recoveryHint={active,mediaEpoch,captureEpoch};
    hint.timer=setTimeout(()=>{
      if(hint!==recoveryHint||hint.active!==active||hint.mediaEpoch!==mediaEpoch||hint.captureEpoch!==captureEpoch||
         lease||localTakeover||!attempt?.intent||!maySelect()||unavailable())return;
      hint.shown=true;
      targetNotice('input_unavailable',undefined,undefined,false);
    },Math.max(400,routeQuietUntil-performance.now()));
  }
  function clearProofWait(){
    clearTimeout(proofTimer);proofTimer=null;
  }
  function clearClaimTimers(){
    clearTimeout(attempt?.deadline);
    clearTimeout(attempt?.resend);
  }
  function cancelSceneWait(){
    clearTimeout(sceneWait?.timer);sceneWait=null;
  }
  // Keep the pixels and ordered paint ACK. Neither a heartbeat nor that
  // same ACK can reinstate a retired proof. Only a new grant can open input.
  function awaitScene(reason,unknown=false){
    if(!sceneProtocol||target||!frame||focusPause(inputReason)||!canWaitForProof(true))return false;
    const floor=attempt?.frameId??frame.frameId;
    if(sceneWait&&!attempt&&!lease&&sceneWait.scene===sceneRev)return true;
    retireInput('scene',reason,false,unknown);
    record('pause',reason);
    inputReason='stale_frame';retryInputAt=0;
    targetNotice('',undefined,undefined,false);
    const wait=sceneWait={floor,window:active,mediaEpoch,epoch:captureEpoch,protection:frame.protection,
      session:transportGeneration,scene:sceneRev,serial:claimSerial};
    // Probe at 0, 125 and 300 ms. Ask for a new sample at 900 ms,
    // reopen once at 3 s and offer manual recovery only after that grace.
    const delays=[0,125,175,600,2100,2400];
    let step=0;
    function advance(){
      if(sceneWait!==wait)return;
      if(!canWaitForProof()||document.hidden||page.hidden||!sceneProtocol||!frame||wait.window!==active||
         wait.session!==transportGeneration||wait.epoch!==captureEpoch||wait.mediaEpoch!==mediaEpoch||
         wait.protection!==frame.protection||wait.serial!==claimSerial||lease||attempt)return cancelSceneWait();
      claimControl();
      if(sceneWait!==wait||attempt)return;
      if(step<3)command(api.heartbeat());
      else if(step<5)command({type:'recoverCapture',windowId:active,epoch:captureEpoch,media_epoch:mediaEpoch,
        sceneRev,capture_reset:diagReset,proofWait:true,reopen:step===4});
      else {wait.timer=null;return targetNotice('paint_wait',undefined,undefined,false)}
      wait.timer=setTimeout(advance,delays[++step]);
    }
    advance();
    return true;
  }
  function retryProof(reason){
    record('failed',reason);
    // A slow initial status has no claim to retire. Preserve its actual
    // paint and pending RAF so that a late acknowledgement can still join.
    if(lease||attempt)invalidateInput();
    if(!focusPause(inputReason))inputReason='input_unavailable';
    targetNotice(reason,undefined,undefined,false);
  }
  function canWaitForProof(recovering=false){
    return !localTakeover&&continuity&&versioned&&active&&writable&&!viewOnly&&!background&&!selection&&!switcher.blocking&&
      !document.hidden&&!page.hidden&&!suspended&&!hostLocked&&
      !unavailable()&&!masked&&!wirePaused&&!hostPaused&&!resumePending&&
      (!inputReason||refreshPause(inputReason)||recovering&&attempt?.intent&&focusPause(inputReason));
  }
  function waitForProof(){
    if(sceneWait||proofTimer||!canWaitForProof())return;
    proofTimer=setTimeout(()=>{
      proofTimer=null;
      if(lease&&waitingForPaint&&canWaitForProof()){
        if(!sceneProtocol||!awaitScene('paint_wait',true))retryProof('paint_wait');
        return;
      }
      if(attempt||lease&&!waitingForPaint||!canWaitForProof())return;
      record('wait','proof_wait');
      if(latestPaint&&latestPaint.epoch===captureEpoch&&latestPaint.media_epoch===mediaEpoch)
        command(latestPaint);
      claimControl();
      if(!attempt)waitForProof();
    },900);
  }
  function invalidateInput(keepActivation=false){
    retireInput('binding',inputReason,keepActivation);
  }
  function retireInput(scope,reason,keepActivation=false,releaseClaim=true){
    if(retiring)return;
    retiring=true;
    ++inputFence;
    // Cancel while the old gesture still owns its lease. Only up and release
    // bypass inputLease(), which is closed until the binding is gone.
    view.cancel();
    if(lease||releaseClaim&&attempt)releaseTargetInput();
    earlyCursor=waitingForPaint=null;
    if(!keepActivation){lastIntent=null;clearRecoveryHint()}
    if(scope!=='binding'&&scope!=='scene'){
      inputReason='';retryInputAt=0;pendingVisibility=null;
      if(!hostLocked&&!targetBlocked)targetNotice('');
    }
    if(reason)record('retire',reason);
    cancelSceneWait();clearClaimTimers();
    clearProofWait();presentedFrameId=undefined;

    if(!sceneProtocol&&frame)legacyRevoked=frame;
    // A scene rejection may arrive after a newer frame was already drawn.
    // Only a frame above sceneWait.floor can be presented again.
    if(scope!=='scene')latestPaint=rendered=null;
    if(!keepActivation||lease||attempt)activation=null;
    requested=false;attempt=null;
    if(control&&!masked&&control.state!=='TERMINATED')
      control={...control,state:'VIEWING',confirm:false};
    setLease(null);takeMove();
    if(scope!=='scene'){fragments?.clear();annex?.reset('idr')}
    retiring=false;
  }
  function updateHostInput(ready,reason){
    if(ready===true)clearRecoveryHint();
    if(typeof ready!=='boolean'||ready===hostInputReady)return;
    hostInputReady=ready;
    // Only a falling host authority fences the existing grant.
    if(!ready&&sceneProtocol&&!target&&transientProof(reason)&&frame){
      if(attempt||awaitScene(reason))return;
    }
    if(!ready&&!attempt?.intent&&(lease||attempt||presentedFrameId!==undefined||focusPause(reason)))invalidateInput(true);
  }
  function inputStatus(reason,retryable=true,denied=false){
    // A heartbeat without a usable paint says nothing about foreground ownership.
    if(focusPause(inputReason)&&refreshPause(reason)&&retryable){
      if(denied&&attempt)invalidateInput();
      return;
    }
    if(sceneProtocol&&!target&&retryable&&transientProof(reason)&&(!attempt||denied)&&awaitScene(reason))return;
    if(sceneWait&&(!reason||reason==='input_unavailable'&&retryable))return;
    if(reason==='local_input'){
      preference=resizePending=null;closeRatio();
      if(!localTakeover){activation=null;keyboardUI.localPause()}
      localTakeover=true;
    }else if(localTakeover&&!denied)return;
    const next=reason==='input_unavailable'&&!retryable?'input_blocked':reason;
    // The host may report VIEWING / stale_frame while waiting for its first
    // foreground sample. Only a matching denial may end that pending claim.
    if(!denied&&(next===inputReason||attempt?.intent&&next!=='local_input'||
        next==='focus_lost'&&['foreground_locked','activate_failed'].includes(inputReason)))return;
    inputReason=next;record('pause',next);
    retryInputAt=0;
    if(denied||lease||next&&!refreshPause(next))invalidateInput(focusPause(next));
    if(refreshPause(next)&&frame)waitForProof();
    if(refreshPause(next))return;
    if(next)clearRecoveryHint();
    targetNotice(next,undefined,undefined,false);
  }
  function deferInput(reason){
    inputStatus(reason,true,!!attempt);
    if(sceneWait)return;
    if(reason==='input_unavailable')retryInputAt=performance.now()+1500;
    else if(reason==='stale_frame')retryInputAt=performance.now()+125;
  }
  let control,masked=false,hostLocked=false;
  const mediaVersion=()=>versioned?{media_epoch:mediaEpoch}:{};
  function clearCanvas(){
    scrollRun=null;$('#recentScroll').hidden=true;
    fragments?.clear();
    picture.reset();hdPicture=false;
    canvas.hidden=true;
    canvas.getContext('2d').clearRect(0,0,canvas.width,canvas.height);
  }
  let target,rendered,followId,requested=false,drawnAt,renderedAt,bound=false;
  // A rejected claim and the following authority snapshot may have the
  // same revision. Keep only the scope of the attempt, never replay input.
  let attempt;
  function sameAttempt(m){
    return attempt&&attempt.epoch===m.epoch&&attempt.targetId===m.targetId&&
      (attempt.generation===undefined||attempt.generation===m.generation);
  }
  // Status pushes can carry the current owner's claim_id. Only replies to
  // an acquire belong to the pending attempt, never to an established lease.
  function acceptsClaimReply(m){
    if(!requested||!attempt||lease||m.claim_id!==attempt.claimId||!active||
       m.media_epoch!==mediaEpoch||m.epoch!==captureEpoch||m.epoch!==attempt.epoch||
       m.generation!==attempt.generation||!accepts(m))return false;
    if(m.windowId!==undefined&&m.windowId!==active)return false;
    return m.protection===frame?.protection||
      m.type!=='acquired'&&['locked','elevated_window'].includes(m.protection);
  }
  // Only a rendered frame can opt a non-picker stream into the new contract.
  // Older hosts must see their original acquire/resume message shape.
  function frameReady(meta,identifyOnly=false){
    return meta&&meta===frame&&!switcher.blocking&&!background&&!resumePending&&!unavailable()&&!masked&&!page.hidden&&!document.hidden&&
      (identifyOnly&&bound&&!target||!meta.visual_only&&(stablePaint()||submittedPaint(meta)||performance.now()-drawnAt<frameLifetime))&&
      (!bound||(meta.frameBinding===frameBinding&&Number.isSafeInteger(meta.frameId)&&meta.frameId>0&&
        Number.isSafeInteger(meta.protection)&&meta.protection>=0&&(!control||control.protection===meta.protection)));
  }
  function syncCapsules(){
    $('#fullSlot').hidden=!selected;
    $('#extras').disabled=!active;
  }
  function endControl(reason){
    catalog.clear();
    leave();
    if(!document.hidden&&!page.hidden){
      requestList();
      note(reason);
    }
  }
  // A gesture can request foreground once. It never becomes a deferred
  // click, wheel tick or keystroke when the new lease arrives.
  function requestForeground(event){
    if(sceneWait?.timer)return;
    if(localTakeover)inputReason='local_input';
    if(inputReason)record('gesture',inputReason);
    if(!event?.isTrusted||!continuity||!versioned||!(focusPause(inputReason)||refreshPause(inputReason))||
       !maySelect()||viewOnly||selection||!frames||!active||selected!==active||!frame||
       unavailable()||masked||wirePaused||hostPaused||resumePending||lease||attempt||
       control?.confirm||frame.confirm||control?.state==='TERMINATED')return;
    const now=performance.now();
    if(!event.target.closest('#dynamicPill')&&lastIntent?.mediaEpoch===mediaEpoch&&lastIntent.epoch===captureEpoch&&now-lastIntent.at<300)return;
    clearProofWait();record('intent',inputReason);
    if(!localTakeover)scheduleRecoveryHint();
    lastIntent={mediaEpoch,epoch:captureEpoch,at:now,
      openKeyboard:!!event.target.closest('#keyboard,#floatKeys,#openEditor')};
    activation={id:active,mediaEpoch,epoch:captureEpoch,until:now+1200,intent:true,painted:true};
    claimControl();
    if(!attempt&&!lease)waitForProof();
  }
  const work=$('#work');
  const inputSurface='#pad,#trackpad';
  const typingSurface='#keyboard,#floatKeys,#openEditor,#systemText,#commitText,#files,#fnKey,#arrowKeys button,#keys button,#selectAll';
  work.addEventListener('pointerdown',e=>{
    if(e.isPrimary&&(e.button===0||e.button===2)&&e.target.closest(inputSurface+','+typingSurface)){
      if(localTakeover){e.stopImmediatePropagation();e.preventDefault()}
      requestForeground(e);
    }
  },true);
  work.addEventListener('pointermove',e=>{
    if(e.isPrimary&&e.buttons&&e.target.closest(inputSurface))requestForeground(e);
  },{capture:true,passive:true});
  work.addEventListener('wheel',e=>{
    if(!e.ctrlKey&&(e.deltaX||e.deltaY)&&e.target.closest(inputSurface))requestForeground(e);
  },{capture:true,passive:true});
  work.addEventListener('keydown',e=>{
    if(!e.repeat&&!['Escape','Tab','Shift','Control','Alt','Meta'].includes(e.key)&&
       e.target.closest(typingSurface))requestForeground(e);
  },true);
  $('#systemText').addEventListener('beforeinput',requestForeground);

  function claimControl(){
    if(retiring||exit||hostLocked||selection||lease||suspended||viewOnly||resumePending||unavailable()||!writable||!frame)return;
    if(activation?.intent&&performance.now()>=activation.until)activation=null;
    const intent=activation?.intent&&activation.id===active&&activation.mediaEpoch===mediaEpoch&&
      activation.epoch===frame.epoch&&(focusPause(inputReason)||refreshPause(inputReason));
    if(localTakeover&&!intent)return;
    const refresh=intent&&!localTakeover&&refreshPause(inputReason);
    // Occlusion can stop capture entirely. Identify the window by the last
    // displayed frame, including a static repeat. Input still requires a
    // newer, non-repeat paint and the host's matching grant.
    const displayed=intent&&bound&&!target&&accepts(frame);
    if(!frameReady(frame,displayed))return;
    const proof=displayed?frame:target||versioned?rendered:frame;
    if(!proof||!displayed&&proof.visual_only||(target&&(proof.targetId!==target.targetId||proof.epoch!==frame.epoch||
       proof.protection!==frame.protection||performance.now()-renderedAt>=2000)))return;
    if(sceneProtocol&&sceneWait&&!refresh&&
       (proof.frameId<=sceneWait.floor||!submittedPaint(proof)||proof.image?.kind==='repeat'))return;
    if(versioned&&(proof.media_epoch!==mediaEpoch||proof.epoch!==frame.epoch))return;
    const m=control;
    if(m&&(m.epoch!==proof.epoch||m.protection!==proof.protection))return;
    if(target&&m&&proof.generation!==m.generation)return;
    // A legacy host may require a new choice after a protected pause.
    // Do not leave a passive stream on screen or replay the original tap.
    if(m?.confirm||proof.confirm){
      if(continuity){targetNotice('focus_lost');return}
      return endControl('操控已中断，请重新选择窗口');
    }
    if(m&&m.state!=='VIEWING'&&!(m.state==='LOCAL_READY'&&m.autoResume))return;
    const generation=m?.generation??proof.generation;
    const previous=sameAttempt({...proof,generation});
    if(previous&&(!attempt.retry||attempt.frameId===proof.frameId))return;
    const resume=m?.state==='LOCAL_READY';
    // Only a selection or a new local gesture can request activation.
    const explicit=activation?.id===active&&selected===active&&(!activation.intent||intent)&&
      (!versioned||activation.mediaEpoch===mediaEpoch&&activation.epoch===proof.epoch)&&
      performance.now()<activation.until&&!resume;
    const allowExplicitFocus=explicit&&intent&&focusPause(inputReason);
    const presentClaim=sceneProtocol&&!target&&!intent&&!resume&&latestPaint?.ack===proof.frameId;
    if(!refresh&&!allowExplicitFocus&&(!hostInputReady&&!presentClaim||
       inputReason&&(!['input_unavailable','stale_frame'].includes(inputReason)||performance.now()<retryInputAt)))return;
    if(continuity)clearProofWait();
    if(sceneProtocol)cancelSceneWait();
    activation=null;
    const automatic=!explicit||!!refresh;
    // Pin the last desktop-confirmed paint. A newer draw need not wait for
    // another round trip, and the host checks the exact ACK against its history.
    const confirmed=continuity&&!target&&!displayed&&!presentClaim?presentedFrameId:undefined;
    const evidence=target||bound?{protection:proof.protection,frameId:confirmed??proof.frameId}:{};
    attempt={epoch:proof.epoch,targetId:proof.targetId,generation,frameId:proof.frameId,
      retry:false,retried:!!(previous&&attempt.retry),claimId:++claimSerial,automatic,refresh:!!refresh,intent:!!intent};
    if(intent&&localTakeover)syncCharacter();
    if(intent)Object.assign(lastIntent,{claimId:attempt.claimId,frameId:proof.frameId});
    requested=true;record(intent&&!refresh?'activate':refresh?'refresh':'acquire',undefined,evidence);
    const pending=attempt,socket=frames;
    if(presentClaim)Object.assign(pending,{presented:true,scene:sceneRev});
    pending.deadline=setTimeout(()=>{
      if((socket===frames||presentClaim)&&attempt===pending&&!lease&&active){
        if(presentClaim){
          if(!awaitScene('reply_wait',true))invalidateInput();
          return;
        }
        if(continuity){
          retryProof('reply_wait');
          if(intent&&!refresh)inputReason='focus_lost';
        }
        else endControl('未收到操控确认，请重新选择窗口');
      }
    },presentClaim?4500:continuity?intent?5000:3500:versioned||target?8000:2500);
    const request={type:presentClaim?'presented':resume?'resume':'acquire',windowId:active,epoch:proof.epoch,generation,
       ...(presentClaim?{sceneRev,baseFrame:proof.frameId}:{}),
       ...(versioned||automatic?{automatic}:{}),...(refresh?{refresh:true}:intent?{activate:true}:{}),...evidence,...binding(proof),...mediaVersion(),
       ...(versioned?{claim_id:attempt.claimId}:{}),shown:proof.shown};
    const sent=player.send(request);
    if(versioned&&sent!==false)activeClaim=request.claim_id;
    if(presentClaim)pending.resend=setTimeout(()=>{
      if(attempt===pending&&socket===frames&&!lease&&!background&&!document.hidden&&!viewOnly&&!masked&&!wirePaused&&!hostPaused)
        player.send(request);
    },1000);
    if(sent===false){
      if(presentClaim&&awaitScene('send_failed'))return;
      if(continuity)retryProof('send_failed');
      else endControl('未能激活窗口，请重新选择');
    }
  }
  function binding(m){
    return m?.targetId?{followId,targetId:m.targetId,targetRev:m.targetRev}:{};
  }
  function accepts(m){
    if(versioned&&(m.media_epoch<=abandonedMediaEpoch||m.media_epoch!==mediaEpoch||m.epoch<Math.max(captureEpoch,targetGeneration??0)))return false;
    if(m.targetId&&m.followId!==followId)return false;
    return !target||m.targetRev>target.targetRev||
      (m.targetRev===target.targetRev&&m.targetId===target.targetId&&m.epoch===target.epoch);
  }
  function boundary(m){
    if(!m.targetId||target?.targetId===m.targetId)return;
    view.remember();setLease(null);clearCanvas();video.hidden=true;
    frame=rendered=attempt=null;requested=false;target=m;
    annex?.reset('idr');
  }
  function painted(m){
    if(!frame||masked||!accepts(m)||document.hidden||page.hidden||m.visual_only)return;
    if(!sceneProtocol&&legacyRevoked?.media_epoch===m.media_epoch&&legacyRevoked?.epoch===m.epoch&&legacyRevoked?.frameId===m.frameId)return;
    if(m.epoch!==frame.epoch||m.protection!==frame.protection||m.inputFence!==undefined&&m.inputFence!==inputFence)return;
    if(rendered?.epoch===m.epoch&&rendered.media_epoch===m.media_epoch&&rendered.frameId>m.frameId)return;
    rendered=m;renderedAt=drawnAt;record('displayed',undefined,m);
      if(waitingForPaint&&m.frameId>waitingForPaint.frameId){
        const intent=waitingForPaint;
        waitingForPaint=null;clearProofWait();
        enableInput(!!lease&&!masked&&!screenLease?.paused);
        if(earlyCursor){const sample=earlyCursor;earlyCursor=null;correct(sample)}
        resumeForeground(intent);
      }
    if(!versioned||!sceneProtocol||latestPaint?.ack===m.frameId)claimControl();
  }
  function authority(m){
    if(!active||m.windowId!==active||!m.state||m.revision<control?.revision)return;
    if(!accepts(m))return;
    if(!Number.isSafeInteger(m.statusSeq)){
      const pause=focusPause(m.inputPaused)?m.inputPaused:m.targetState;
      if(pause==='local_input'&&continuity&&!viewOnly&&!localTakeover)inputStatus(pause);
      updateHostInput(m.inputReady,pause);
      if(continuity&&m.inputReady===false&&focusPause(pause)&&!viewOnly&&!unavailable())inputStatus(pause);
      else if(m.inputReady===false&&!inputReason&&!viewOnly&&!unavailable())inputStatus('input_unavailable');
      else if(m.inputReady===true&&!attempt?.intent&&
              (inputReason==='input_unavailable'||focusPause(inputReason)))inputStatus('');
    }
    if(versioned&&(background||resumePending||!lease)&&m.state==='CONTROLLING'&&m.type!=='acquired')return;
    if(versioned&&lease&&m.state!=='CONTROLLING')invalidateInput();
    boundary(m);
    if(m.masked||m.state==='TERMINATED'||
       (control&&m.protection!==control.protection))annex?.reset('idr');
    if(!['VIEWING','LOCAL_READY'].includes(m.state)||!sameAttempt(m)){attempt=null;if(m.type!=='acquired')requested=false}
    else if(m.type==='rejected'&&m.error){
      attempt.generation=m.generation;
      attempt.retry=true;
    }
    if(m.masked||m.state==='TERMINATED'||(lease&&m.state!=='CONTROLLING')||control&&m.protection!==control.protection){
      catalog.clear();view.cancel();
    }
    control=m;
    const checking=m.masked&&m.checking&&!m.confirm&&!target&&m.state!=='TERMINATED';
    if(masked!==m.masked||m.masked&&!checking)player.mask(m.masked,!checking);
    masked=m.masked;
    if(masked){
      rendered=frame=null;
      if(target){
        view.remember();setLease(null);requested=false;
        player.close();rtcLive=false;
      }
      enableInput(false);
      view.cancel();keyboardUI.clear();
      clearTimeout(watch);
      if(!checking){switcher.cancel();clearCanvas()}
    }
    if(m.state!=='CONTROLLING')setLease(null);
    else{
      syncScreenLease();
      // The host can coalesce a quick focus check into one safe update.
      // Prepare only after the continuing screen lease has paused input.
      if(screenLease?.paused&&!masked)annex?.prepare(m);
    }
    claimControl();
    badge();
  }
  function departure(){
    const owner=selection||targetBlocked||scope();
    const claim=selection?undefined:attempt?.claimId??(lease?leaseClaim:undefined)??activeClaim;
    return {windowId:owner.windowId,media_epoch:owner.media_epoch,request_id:owner.request_id,
      generation:owner.generation,sessionRev,hostInstanceId:hostInstance,
      ...(lease?{leaseId:lease}:{}),
      ...(claim!==undefined?{claim_id:claim}:{})};
  }
  function leave(disconnected=false,switching=false,keepVisual=false){
    // retireInput releases the lease before leave reaches the host.
    const {leaseId,...owner}=departure();
    retireInput('exit','released');
    if(versioned&&!disconnected&&owner.windowId)command({type:'leave',...owner});
    closeRatio();resizePending=preference=null;geometry={};fullRatio.hidden=true;
    clearJumps();
    if(disconnected){jumpSeq=0;resetRatios();clearTimeout(exit?.timer);exit=null}
    cancelTrayWake();cancelSceneWait();clearClaimTimers();clearProofWait();presentedFrameId=undefined;
    targetNotice(hostLocked?'protected':'');targetGeneration=undefined;cancelResume();wirePaused=hostPaused=false;hostInputReady=true;inputReason='';
    stopRecovery();cancelFirstPaint();
    clearInterval(framePing);clearTimeout(selectionTimer);selection=lastSelection=null;
    activation=null;
    targetBlocked=null;restoring=false;
    const keepPicker=keepVisual&&(switcher.playing||page.matches(':fullscreen,.immersive'));
    if(!keepVisual){switcher.cancel();close()}
    if(!switching)keyboardUI.toggle(false);
    view.remember();
    if(!switching){selected='';actor.recovery('restored',false,false)}
    if(disconnected){
      refreshArtwork({});
      catalog.clear();choices=[];keyboardUI.targetDraft('','');
    }
    annex?.reset();annex=null;
    player.close();rtcLive=false;
    if(!keepPicker){
      page.classList.remove('immersive','choosing');
      if(document.fullscreenElement===page)document.exitFullscreen().catch(()=>{});
    }
    control=target=rendered=followId=attempt=null;bound=false;requested=false;masked=false;
    if(page.hidden&&!disconnected){
      choices=[];catalog.clear();
      command({type:'hideWindows'});
    }
    if(disconnected){hostInstance=sessionRev=selectionRevision=undefined;statusSeq=-1}
    syncCharacter();
    if(disconnected){closing?.close();closing=null;frames?.close();frames=null;leaving=false;choices=[];catalog.clear()}
    if(page.hidden||disconnected)finishList('请选择窗口');
    clearTimeout(watch);
    if(frames){
      if(versioned){
        const previous=frames;frames=null;
        previous.onclose=previous.onerror=null;previous.close();
      }else{
        // A legacy relay permits one video socket. Wait for its two close events.
        const previous=closing=frames;
        if(previous.readyState===3)closing=null;
        previous.onclose=()=>{
          if(closing!==previous)return;
          closing=null;open();
        };
        leaving=previous;command({type:'leave'});
        setTimeout(()=>{
          if(leaving!==previous&&closing!==previous)return;
          const id=!document.hidden&&!page.hidden&&!suspended&&selected;
          reconnectControl();
          if(id)recoverTarget=id;
        },3500);
      }
    }
    frames=frame=null;captureEpoch=0;active=activeTitle='';activeClaim=undefined;setLease(null);
    if(!switching)reset(disconnected);
    updateCatalog();
    clearCanvas();fragments=undefined;$('#hint').hidden=!switching;
  }
  function resetBinding(keepActivation=false){
    const tap=keepActivation?activation:null;
    sceneRev=latestPaint=undefined;
    invalidateInput();view.remember();
    activation=tap;
    annex?.reset();player.close();rtcLive=false;
    control=target=rendered=frame=attempt=null;requested=false;
    masked=bound=false;captureEpoch=0;targetGeneration=undefined;stableSince=0;
    catalog.clear();clearCanvas();video.hidden=true;
    $('#hint').hidden=false;
    badge();
  }
  function retireMedia(keep=false){
    cancelResume();
    clearTimeout(watch);clearTimeout(selectionTimer);clearInterval(framePing);
    // A plain frame attach cannot revalidate an unacknowledged followSeq.
    if(selection?.followSeq){
      selected=active;
      selection=pendingJump=pendingVisibility=null;
      switcher.cancel();updateCatalog();
    }
    retaining=keep;
    if(!keep){
      mediaState(false);
      activation=null;
      selection=lastSelection=null;
    }
    const previous=frames;frames=null;
    if(keep)retireInput('binding','disconnected');
    else resetBinding();
    fragments=undefined;
    if(previous){previous.onerror=previous.onclose=null;previous.close()}
  }
  function protectionScope(m){
    const reasons=[m.protection,m.blockReason,m.targetState,m.inputPaused,m.error];
    if(m.mediaProtected===true||m.locked===true||m.hostLocked===true||m.protectionScope==='host'||
       reasons.some(r=>['locked','desktop_unavailable','desktop_inaccessible','access_revoked'].includes(r)))return 'host';
    if(m.protectionScope==='target'||reasons.some(r=>r==='elevated_window'||r==='elevated'))return 'target';
    return m.targetState==='protected'||m.protection==='protected'||m.error==='protected'?'host':null;
  }
  function protectMedia(kind='host',m={}){
    if(kind==='target'){
      if(hostLocked||targetBlocked)return;
      targetBlocked={...scope(),reason:m.blockReason??m.protection};
    }else{
      if(hostLocked)return;
      hostLocked=true;targetBlocked=null;
    }
    retireInput(kind,'protected');
    cancelResume();wirePaused=hostPaused=false;
    switcher.cancel();cancelFirstPaint();player.mask(true);retireMedia();
    const admin=[m.blockReason,m.protection,m.error,m.targetState,m.inputPaused].some(r=>['elevated_window','elevated'].includes(r));
    targetNotice('protected',targetBlocked&&admin?'elevated_window':undefined);
    $('#hint').hidden=true;
  }
  function scheduleMedia(){
    clearTimeout(reconnectTimer);
    if(!selected||restoring||hostLocked||suspended||background||unavailable()||document.hidden||page.hidden)return;
    mediaState(true);
    const delay=Math.min(8000,500*2**Math.min(failures++,4));
    reconnectTimer=setTimeout(open,Math.max(500,Math.min(8000,delay*(.8+Math.random()*.4))));
  }
  function recoverInput(reason){
    if(!versioned||!writable||!active||selected!==active||selection||target||masked||
       restoring||hostLocked||suspended||document.hidden||page.hidden)return false;
    if(reason==='focus_lost'){
      inputStatus(reason);
      return true;
    }else if(reason==='stale_frame'){
      if(staleRebindUsed)return false;
      staleRebindUsed=true;
    }else return false;
    retireMedia();
    expectFirstPaint();
    scheduleMedia();
    return true;
  }
  let jumpStack=[],pendingJump,jumpSeq=0;
  function clearJumps(){
    jumpStack=[];pendingJump=null;
    catalog.jumpBack(null);
  }
  function completeJump(binding){
    const jump=pendingJump;
    pendingJump=null;
    if(!jump||jump.id!==binding.windowId||jump.mediaEpoch!==binding.media_epoch||
       jump.sessionRev!==sessionRev||jump.host!==hostInstance)return;
    if(jump.back)jumpStack.pop();
    else{
      // Keep a contiguous path if a link opens an earlier ancestor.
      const repeated=jumpStack.findIndex(item=>item.id===jump.id);
      if(repeated>=0)jumpStack.splice(0,repeated+1);
      jumpStack.push(jump.source);
    }
    catalog.jumpBack(jumpStack.at(-1));
  }
  function jumpTo(id,back,signal){
    const top=jumpStack.at(-1);
    if(!maySelect()||!active||selected!==active||!frames||selection||switcher.blocking||
       !versioned||viewOnly||targetBlocked||wirePaused||hostPaused||resumePending||masked||
       typeof id!=='string'||!id||id===active||id.startsWith('display-')||
       trayApps.some(w=>w.id===id)||back&&(!top||top.id!==id||top.child!==active||
         top.sessionRev!==sessionRev||top.host!==hostInstance))return false;
    const row=choices.find(w=>w.id===id);
    if(row&&(row.control===false||row.kind==='display'))return false;
    const from=choices.find(w=>w.id===active)??{id:active,label:activeTitle,kind:'window'};
    if(from.kind==='display'||active.startsWith('display-'))return false;
    const title=from.app||from.title||from.label||activeTitle||'上一应用';
    const source={id:active,title,icon:back?null:catalog.identity(from),child:id,sessionRev,host:hostInstance};
    if(!row){
      choices=[...choices,{id,kind:'window',label:back?top.title:signal.title||'应用窗口'}];
      requestWindows();
    }
    select(id,null,'jump',undefined,undefined,{back,id,source,seq:signal?.seq,host:hostInstance,sessionRev});
    return true;
  }
  function followStatus(m){
    const back=!!m.sourceReady,signal=m.sourceReady||m.autoFollow;
    if(!sceneProtocol||!['targetStatus','pong'].includes(m.type)||m.hostInstanceId!==hostInstance||
       !hostInstance||!Number.isSafeInteger(sessionRev)||m.sessionRev!==sessionRev||
       !Number.isSafeInteger(signal.seq)||signal.seq<=jumpSeq||signal.epoch!==captureEpoch||
       m.epoch!==captureEpoch||m.generation!==captureEpoch||m.windowId!==active||m.media_epoch!==mediaEpoch||
       m.inputReady!==false||m.inputPaused==='local_input'||localTakeover||m.viewOnly||m.mediaPaused||
       (m.targetState!=='focus_lost'&&!(back&&m.targetState==='destroyed'))||
       (back?signal.targetId:signal.sourceId)!==active)return false;
    if(!jumpTo(back?signal.sourceId:signal.targetId,back,signal))return false;
    jumpSeq=signal.seq;
    return true;
  }
  function selectVersioned(id,jump){
    const raise=activation?.id===id&&activation.mediaEpoch===nextMediaEpoch+1&&performance.now()<activation.until;
    const request={type:'selectTarget',windowId:id,
      ...(jump?.seq?{followSeq:jump.seq,sessionRev,targetRev:selectionRevision}:
        raise?{activate:true,sessionRev,targetRev:selection?undefined:selectionRevision}:{}),
      ...(jump?.back&&!jump.seq?{jumpBack:true}:{}),
      request_id:crypto.randomUUID?.()??
      crypto.getRandomValues(new Uint32Array(4)).join('-'),media_epoch:++nextMediaEpoch};
    clearTimeout(selectionTimer);cancelFirstPaint();clearPill('target');
    pendingJump=jump&&{...jump,mediaEpoch:request.media_epoch};
    selection=request;pendingVisibility=null;$('#hint').hidden=false;
    const choice=activation;
    retireInput('switch','released');
    activeClaim=undefined;
    activation=choice;
    let tries=0;
    function retry(){
      if(selection!==request)return;
      if(++tries>4){
        // An expired suggestion cannot become an ordinary unverified attach.
        switcher.cancel();retireMedia();open();return;
      }
      command(request);
      selectionTimer=setTimeout(retry,Math.min(4000,500*2**(tries-1)));
    }
    retry();
  }
  function restoreSwitchTarget(id){
    stopRecovery();cancelFirstPaint();
    activation=null;inputReason='';
    selected=id;
    targetNotice('');targetGeneration=undefined;
    if(versioned){
      abandonedMediaEpoch=nextMediaEpoch;
      if(frames){
        resetBinding();
        selectVersioned(id);
        updateCatalog();
        return;
      }
      clearTimeout(selectionTimer);selection=null;
    }else if(frames)leave(false,true,true);
    updateCatalog();
    open();
  }
  // A switch receipt binds the target, not a usable picture. Bound the wait
  // across reattachments of the same stream, including repeated early closes.
  let firstPaint;
  function cancelFirstPaint(){
    firstPaint?.cancel();
    firstPaint=undefined;
    clearPill('media');
  }
  function expectFirstPaint(){
    if(firstPaint)return;
    const id=selected,wait=firstPaint={};
    const binding=lastSelection;
    const recover=reopen=>binding?.captureRecovery&&firstPaint===wait&&id===active&&command({
      type:'recoverCapture',windowId:id,epoch:captureEpoch||undefined,media_epoch:mediaEpoch,
      capture_reset:diagReset,reopen
    });
    const waiting=()=>firstPaint===wait&&id===selected&&!selection&&!frame&&!hostLocked&&
      !restoring&&!suspended&&!background&&!resumePending&&!unavailable()&&!masked&&!document.hidden&&!page.hidden;
    const stages=[1500,3500,7000,12000];
    let stage=0,elapsed=0,timer,since;
    const clock=()=>performance.now();
    function pause(){
      clearTimeout(timer);
      if(since!==undefined)elapsed+=clock()-since;
      since=undefined;
    }
    function schedule(){
      pause();
      if(stage===stages.length||firstPaint!==wait||document.hidden)return;
      if(!waiting()){timer=setTimeout(schedule,125);return}
      since=clock();
      timer=setTimeout(advance,Math.max(0,stages[stage]-elapsed));
    }
    function advance(){
      pause();
      if(!waiting())return schedule();
      stage++;
      if(stage===1){annex?.reset('idr');recover(false)}
      else if(stage<4){
        fragments?.clear();annex?.reset('idr');
        if(stage===2||!recover(true)){retireMedia();open()}
      }else{
        announcePill({kind:'connection',key:'media',persistent:true,text:'画面未更新 · 点此重试',
          onActivate:()=>{
            if(!waiting())return;
            cancelFirstPaint();retireMedia();open();
          }});
      }
      schedule();
    }
    wait.cancel=()=>{pause();document.removeEventListener('visibilitychange',schedule)};
    document.addEventListener('visibilitychange',schedule);
    schedule();
  }
  function updateCatalog(){
    // Retain the previous target's caret until its frozen picture is replaced.
    if(!switcher.blocking||!keyboardUI.keepingEditor)keyboardUI.targetDraft(selected,draftSession);
    if(switcher.entering)return;
    catalog.update([...choices,...trayApps],selected,selected===active?activeTitle:undefined);
    syncCapsules();
  }
  function commitSelection(binding){
    if(!binding.error&&!protectionScope(binding))completeJump(binding);
    else clearJumps();
    selection=null;clearTimeout(selectionTimer);
    resetBinding(true);
    lastSelection=binding;
    if(binding.captureRecovery)diagReset=binding.capture_reset??0;
    if(active!==binding.windowId||mediaEpoch!==binding.media_epoch)activeClaim=undefined;
    active=selected=binding.windowId;
    activeTitle=binding.title??choices.find(w=>w.id===active)?.label??'';
    mediaEpoch=binding.media_epoch;
    captureEpoch=binding.epoch;
    targetGeneration=captureEpoch;inputReason='';targetNotice('');
    hostInputReady=true;
    updateHostInput(binding.inputReady,binding.targetState);
    selectionRevision=binding.targetRev;
    if(binding.activationHandled)activation=null;
    else if(activation)activation.epoch=captureEpoch;
    expectFirstPaint();
    viewportKey=undefined;clearTimeout(viewportTimer);
    updateCatalog();
    const report=pendingVisibility;
    pendingVisibility=null;
    if(report&&(!binding.targetState||report.statusSeq>binding.statusSeq))consumeStatus(report,false);
  }
  function present(meta,rtc,image){
    if(!active||background||unavailable()||masked||!accepts(meta)||meta.protection<control?.protection)return;
    if(rtc){
      if(!control||control.state==='TERMINATED'||meta.protection!==control.protection||
          meta.mediaReset!==control.mediaReset)return;
      boundary(meta);
      clearTimeout(watch);
      const [l,t,w,h]=meta.contentRect;
      if(canvas.width!==w||canvas.height!==h){canvas.width=w;canvas.height=h}
      canvas.getContext('2d').drawImage(image,l,t,w,h,0,0,w,h);
    }
    rtcLive=rtc;
    canvas.hidden=false;video.hidden=true;
    if(!selection)$('#hint').hidden=true;
    if(retaining){retaining=false;mediaState(false);failures=0;if(screenLease)screenLease.ws=frames}
    const continuing=screenLease&&screenLease.ws===frames&&screenLease.epoch===meta.epoch;
    const first=!continuing&&(!frame||frame.epoch!==meta.epoch);
    if(first){
      if(!selection){actor.recovery('media',false);actor.recovery('restored',false)}
      if(!switcher.blocking)rememberTarget(active);
      if(!selection&&(failures||page.classList.contains('media-reconnecting'))){
        page.classList.remove('media-reconnecting');
        clearPill('media');
      }
      if(attempt&&attempt.epoch!==meta.epoch)attempt=null;
      setLease(null);
      if(!versioned&&!switcher.playing)page.classList.remove('choosing');
    }
    if(frame&&(frame.depth!==meta.depth||frame.viewId!==meta.viewId))keyboardUI.clear();
    if(versioned&&!selection)cancelFirstPaint();
    if(activation?.id===active){activation.painted=true;activation.firstPaintAt??=performance.now()}
    frame=meta;drawnAt=performance.now();
    scrollPaint(meta);
    if(meta.frameBinding===frameBinding)bound=true;
    syncScreenLease();
    if(!meta.fragmented||rtc)layoutFrame({...meta,viewId:meta.depth?meta.viewId:active,depth:meta.depth||0});
    if(!selection)switcher.present(active,()=>{
      keyboardUI.targetDraft(selected,draftSession);
      rememberTarget(active);
      if(!lease&&!attempt&&canWaitForProof())waitForProof();
      if(meta.targetId||versioned)painted(meta);
      else claimControl();
    });
    // The first packet may have advanced the capture epoch and cleared
    // a timer started by an earlier not-ready snapshot.
    if(!lease&&!attempt)waitForProof();
    view.control(permitted);
    watchTyping();
    if(first)badge();
    if(meta.targetId||versioned){
      if(!lease||waitingForPaint)painted(meta);
      return;
    }
    claimControl();
  }
  let probingVideo=false,videoReady=false;
  function layoutFrame(meta){
    if(selection)return;
    return switcher.layout(active,()=>view.frame(meta,switcher.holding||ratioV1),()=>view.preview(meta));
  }
  function open(){
    if(closing||leaving||page.hidden||document.hidden||!selected||frames||restoring||hostLocked||suspended||background||unavailable())return;
    if(versioned&&!videoReady){
      if(!probingVideo){
        probingVideo=true;
        Promise.race([videoCapability,new Promise(resolve=>setTimeout(resolve,200))]).then(()=>{
          videoReady=true;open();
        });
      }
      return;
    }
    if(active!==selected){activeTitle='';activeClaim=undefined}
    active=selected;updateCatalog();if(!retaining)$('#hint').hidden=false;
    if(versioned){
      clearTimeout(selectionTimer);selection=null;
      if(!retaining){mediaEpoch=++nextMediaEpoch;diagReset=0;hostInputReady=true;selectionRevision=undefined}
    }
    // A first choice has no existing frame carrier for selectTarget. Only a
    // desktop advertising immediate selection may consume the tap on attach.
    const raise=activateSelection&&!retaining&&activation?.id===active&&
      activation.mediaEpoch===mediaEpoch&&performance.now()<activation.until;
    if(raise)activation=null;
    const selectedOffer=offer;
    viewportChanged(view.geometry());
    // A hidden or just-mounted stage can have a zero layout until the next paint.
    const initialViewport=viewportReport??{cssWidth:Math.max(1,innerWidth),cssHeight:Math.max(1,innerHeight),
      dpr:Math.round(Math.max(1,Math.min(8,devicePixelRatio||1))*100),zoom:100,orientation:viewportOrientation(),preset:'auto',stillJpeg:true,revision:++viewportRevision};
    followId=Array.from(crypto.getRandomValues(new Uint8Array(16)),b=>b.toString(16).padStart(2,'0')).join('');
    const ws=frames=socket('frames',{...selectedOffer,...(raise?{activate:true,sessionRev}:{}),paintOrder:relay||versioned?'control-v1':undefined,frameBinding,follow:'picker-v1',followId,pointer:'overlay-v1',cursor:relay||versioned?'cursor-v1':undefined,windowId:active,rtc:!versioned&&window.RTCPeerConnection?'rtc-v1':undefined,...mediaVersion(),
      ...(versioned?{mediaFragments:fragmentsProtocol,paintWindow:'ordered-v1',viewport:initialViewport}:{})});
    ws.binaryType='arraybuffer';
    const lost=event=>{
      if(ws!==frames||event?.reason==='route_change')return;
      diagnose('frames',event?.reason,mediaEpoch,0,0,event?.code);
      if(versioned){
        const switching=selection;
        clearJumps();
        retireMedia(!!(sceneProtocol&&!switching&&!target&&!masked&&frame&&stablePaint()));
        if(switching&&!switching.followSeq){selection=switching;selected=switching.windowId}
        scheduleMedia();
        return;
      }
      const id=active,count=failures+1,hadFrame=!!frame;
      const retry=id&&!document.hidden&&!page.hidden&&!masked&&!suspended&&!target&&
        !leaving&&count<=2&&control?.state!=='TERMINATED';
      selected='';catalog.clear();leave();
      if(!retry){note(hadFrame?'画面连接已断开，请重新选择窗口':'未收到画面，请检查电脑端窗口和捕获权限');return}
      failures=count;
      actor.recovery('media',true);
      page.classList.add('media-reconnecting');
      reconnectTimer=setTimeout(()=>{
        if(selected||active||document.hidden||page.hidden||suspended)return;
        recoverTarget=id;
        requestList();
      },count*450);
    };
    if(versioned){
      framePing=setInterval(()=>{
        if(ws===frames&&ws.readyState===1)ws.send(JSON.stringify({type:'framePing'}));
      },2000);
    }
    if(versioned)expectFirstPaint();
    else watch=setTimeout(lost,18000);
    ws.onclose=lost;
    const valid=meta=>ws===frames&&meta.inputFence===inputFence&&accepts(meta)&&!background&&!unavailable()&&!masked&&!rtcLive&&control?.state!=='TERMINATED'&&
      !(meta.protection<control?.protection)&&(!meta.fragmented||assembler.current(meta.media_epoch,meta.epoch,meta.frameId,true));
    let orderedEpoch,lastPing=-Infinity;
    const ackFrame=(ack,video,meta)=>{
      if(ws!==frames)return;
      if(versioned){
        if(meta&&accepts(meta)){
          const confirmation={type:'painted',windowId:active,epoch:meta.epoch,ack,video,...mediaVersion()};
          const sent=command(confirmation);
          if(!video&&!meta.visual_only){
            latestPaint=confirmation;
            if(sceneProtocol&&sent!==false&&!lease)claimControl();
          }
          if(sent===false&&ws===frames)lost({reason:'ack_failed'});
          record('ack',sent===false?'ack_failed':video,{ack},meta.visual_only?'retained':
            meta.image?.kind==='repeat'?'repeat':isRefinement(meta.image)?'still':'fresh');
        }
        return;
      }
      if(orderedEpoch===undefined){ws.send(JSON.stringify({ack,video}));return}
      // The ordered control socket carries paint fences and inputs in
      // the exact order the browser observed them, even under jitter.
      command({type:'painted',windowId:active,epoch:orderedEpoch,ack,video});
      if(performance.now()-lastPing>1500){
        ws.send(JSON.stringify({type:'framePing'}));lastPing=performance.now();
      }
    };
    function paint(meta,image){
      if(versioned&&(!valid(meta)||meta.epoch!==captureEpoch||
         (frame?.epoch===meta.epoch&&frame.frameId>=meta.frameId)))return;
      if(!stableSince)stableSince=performance.now();
      if(failures&&performance.now()-stableSince>5000){failures=0;note('')}
      if(meta.fragmented){
        hdPicture=true;
        // Keep the original window zoom while a chooser or an overflowing
        // menu gets a fresh, fully fitted view. Restore it on the return frame.
        const depth=meta.sceneDepth===2?2:meta.sceneDepth===1?1:0;
        if(depth){
          meta.depth=depth;
          meta.viewId=active+'#dialog-'+depth;
        }
        if(frame&&(frame.depth||0)!==depth)
          motion(canvas,[{opacity:.64},{opacity:1}],'--dur-ui');
        const prepared=layoutFrame({...meta,viewId:depth?meta.viewId:active,depth});
        picture.viewport(prepared||view.geometry(),false);
        picture.draw(meta,image);
      }else{
        const [l,t,w,h]=meta.contentRect||[0,0,image.width,image.height];
        if(canvas.width!==w||canvas.height!==h){canvas.width=w;canvas.height=h}
        canvas.getContext('2d').drawImage(image,l,t,w,h,0,0,w,h);
      }
      present({...meta,size:meta.size||meta.encoded},false);
      clearTimeout(watch);
      if(!versioned)watch=setTimeout(lost,10000);
    }
    const decoder=annex=annexPlayer(ackFrame,valid,paint,selectedOffer);
    const assembler=fragments=frameFragments((media,epoch)=>ws===frames&&versioned&&!masked&&media>abandonedMediaEpoch&&
      (selection?media===selection.media_epoch:media===mediaEpoch&&epoch>=captureEpoch));
    // ImageBitmap decoding may resolve out of order. Serialize bitmap paints
    // and acknowledgements, never carrying the queue across a capture fence.
    let bitmapQueue=Promise.resolve(),bitmapEpoch,queuedImages=0;
    function resetImages(){
      bitmapEpoch=undefined;bitmapQueue=Promise.resolve();queuedImages=0;
    }
    async function paintBitmap(meta,buffer,len,queue){
      const kind=meta.image?.kind;
      if(kind==='repeat'){
        const shown=frame?.fragmented&&frame.frameId===meta.image.base&&frame.epoch===meta.epoch&&
          frame.media_epoch===meta.media_epoch&&meta.image.revision===viewportReport?.revision;
        if(shown)paint(meta,null);
        ackFrame(meta.frameId,shown?undefined:'idr',meta);
        return;
      }
      const bytes=new Uint8Array(buffer,4+len);
      const image=await createImageBitmap(new Blob([bytes],{type:kind==='png'?'image/png':'image/jpeg'}));
      try{
        if(ws!==frames||queue!==bitmapEpoch)return;
        if(!valid(meta)||(isRefinement(meta.image)&&meta.image.revision!==viewportReport?.revision)){
          ackFrame(meta.frameId,versioned||orderedEpoch!==undefined?'idr':undefined,meta);return;
        }
        paint(meta,image);
        ackFrame(meta.frameId,undefined,meta);
      }finally{image.close()}
    }
    ws.onmessage=async e=>{
      if(ws!==frames)return;
      let receivedFrame;
      try{
        const record=assembler.push(e.data);
        if(!record)return;
        const {buffer,frameId,epoch,mediaEpoch:logicalEpoch}=record;
        const len=new DataView(buffer).getUint32(0);
        if(len<2||len>4096||len+4>buffer.byteLength)return;
        const meta=JSON.parse(new TextDecoder().decode(new Uint8Array(buffer,4,len)));
        meta.inputFence=inputFence;
        if(frameId!==undefined){
          if(meta.frameId!==frameId||meta.epoch!==epoch||meta.media_epoch!==logicalEpoch)return;
          if(!Array.isArray(meta.size)||meta.size.length!==2||!meta.size.every(n=>Number.isInteger(n)&&n>=1&&n<=3840))return;
          const roi=meta.image?.roi;
          if(roi){
            if(!isRefinement(meta.image)||!Array.isArray(roi)||roi.length!==4||!roi.every(Number.isSafeInteger))return;
            const [x,y,w,h]=roi;
            if(x<0||y<0||w<1||h<1||x+w>meta.size[0]||y+h>meta.size[1])return;
          }
          meta.fragmented=true;
        }
        if(versioned){
          if(!Number.isSafeInteger(meta.epoch)||meta.epoch<1)return;
          // The new capture and its receipt can arrive on different carriers.
          if(selection&&meta.media_epoch===selection.media_epoch)
            commitSelection({...selection,epoch:meta.epoch});
          if(!valid(meta)){
            if(accepts(meta)&&!masked)ackFrame(meta.frameId,'idr',meta);
            return;
          }
          if(meta.epoch>captureEpoch){
            if(activation)activation.epoch??=meta.epoch;
            // Status may precede the first paint on a different carrier.
            const initialScene=!captureEpoch&&targetGeneration===meta.epoch?sceneRev:undefined;
            resetBinding(true);captureEpoch=meta.epoch;meta.inputFence=inputFence;
            sceneRev=initialScene;
            if(!selection)expectFirstPaint();
            annex=decoder;
          }
        }
        if(relay&&meta.paintOrder==='control-v1')orderedEpoch=meta.epoch;
        if(valid(meta)){receivedFrame=meta;boundary(meta)}
        if(meta.video){
          if(!selectedOffer){ackFrame(meta.frameId,'jpeg',meta);return}
          if(bitmapEpoch)resetImages();
          decoder.push(meta,new Uint8Array(buffer,4+len));return;
        }
        decoder.reset('idr');
        if(!bitmapEpoch||bitmapEpoch.media!==meta.media_epoch||bitmapEpoch.epoch!==meta.epoch||
            bitmapEpoch.protection!==meta.protection||bitmapEpoch.target!==meta.targetId||bitmapEpoch.fence!==inputFence){
          resetImages();
          bitmapEpoch={media:meta.media_epoch,epoch:meta.epoch,protection:meta.protection,target:meta.targetId,fence:inputFence};
        }
        const queue=bitmapEpoch;
        if(++queuedImages>3)throw Error('bitmap backlog');
        bitmapQueue=bitmapQueue.then(async()=>{
          if(queue!==bitmapEpoch||ws!==frames)return;
          try{await paintBitmap(meta,buffer,len,queue)}
          finally{if(queue===bitmapEpoch)queuedImages--}
        });
        await bitmapQueue;
      }catch{
        if(ws!==frames)return;
        if(!versioned){lost();return}
        resetImages();assembler.clear();decoder.reset('idr');
        if(receivedFrame&&Number.isSafeInteger(receivedFrame.frameId))ackFrame(receivedFrame.frameId,'idr',receivedFrame);
      }
    };
  }
  function maySelect(){
    return writable&&!exit&&!hostLocked&&!suspended&&!background&&!restoring&&!document.hidden&&!page.hidden;
  }
  function cancelTrayWake(){
    clearTimeout(trayWake?.timer);
    trayWake=null;
  }
  function wakeTray(id,badge,details,origin='notification',rect=badge?.getBoundingClientRect()){
    if(!maySelect()||typeof id!=='string'||!id.trim()||trayWake?.id===id)return;
    cancelTrayWake();
    const app=trayApps.find(item=>item.id===id)||details;
    if(!app)return;
    const wake={id,app,badge,origin,rect,capture:switcher.snapshot(badge),existing:new Set(choices.map(w=>w.id))};
    trayWake=wake;
    if(!command({type:'wakeTrayApp',id})){cancelTrayWake();note('无法唤醒托盘应用');return}
    wake.timer=setTimeout(()=>{
      if(trayWake!==wake)return;
      cancelTrayWake();note('等待托盘应用窗口超时');
    },6500);
  }
  function selectAnnounced(id,badge,details,origin='notification',rect,capture){
    if(!maySelect()||typeof id!=='string'||!id.trim()||trayApps.some(w=>w.id===id))return;
    if(!choices.some(w=>w.id===id))choices=[...choices,{id,kind:'window',label:details.label,app:details.app}];
    select(id,badge,origin,rect,capture);
  }
  function trayWakeResult(m){
    if(trayWake?.id!==m.id)return;
    if(m.ok===true&&!m.windowId){requestWindows();return}
    const wake=trayWake;
    cancelTrayWake();
    if(m.ok===true)selectAnnounced(m.windowId,wake.badge,wake.app,wake.origin,wake.rect,wake.capture);
    else note(typeof m.reason==='string'&&m.reason.trim()?m.reason:'无法唤醒托盘应用');
  }
  function finishTrayWakeFromList(){
    if(!trayWake||!maySelect())return;
    const wake=trayWake;
    const normalize=s=>typeof s==='string'?s.trim().toLocaleLowerCase():'';
    const names=[wake.app.app,wake.app.label].map(normalize).filter(Boolean);
    const matches=choices.filter(w=>!wake.existing.has(w.id)&&w.kind!=='display'&&
      (w.trayAppId===wake.id||[w.app,w.name,w.label,w.title].some(name=>names.includes(normalize(name)))));
    if(matches.length!==1)return;
    cancelTrayWake();
    select(matches[0].id,wake.badge,wake.origin,wake.rect,wake.capture);
  }
  let resizeSize,clipboardSequence,resizeDrag,clipboardRequest,resizeReceipt;
  const arcs=[$('#resizeArcLeft'),$('#resizeArc')],outline=$('#resizePreview'),resizeStage=$('#stage');
  const island=$('#island'),ratioTools=$('#ratioTools');
  let ratioV1=false,geometry={},ratioRevision=-1,saved={},quickTimer,resizePending,preference,exit;
  const fullRatio=$('#fullRatio'),fullscreen=()=>page.matches(':fullscreen,.immersive');
  const resizable=()=>ratioV1&&geometry.id===active&&geometry.ratioResizable;
  const blockedIsland=()=>island.matches('[data-kind],[data-folding],.is-search')||
    page.matches('.landing,.choosing')||!$('#kbdSheet').inert||document.hidden;
  const sameShape=(a,b)=>a&&b&&Math.abs(a.w*b.h-b.w*a.h)<.02*Math.max(a.w*b.h,b.w*a.h);
  function matchesSaved(a,b){
    if(!sameShape(a,b))return false;
    if(!a.logicalWidth||!b.logicalWidth)return true;
    const x=a.logicalWidth/b.logicalWidth,y=a.logicalHeight/b.logicalHeight;
    return [x,y,x*y].every(k=>Math.abs(k-1)<.1-1e-10);
  }
  function readRatio(row,m=row){
    if(!row)return;
    if(Number.isSafeInteger(row.geometryRev)&&(geometry.id!==active||row.geometryRev>=geometry.geometryRev)){
      geometry={...row,id:active};
      syncFullRatio();
    }
    if(row.appKey&&Number.isSafeInteger(m.ratioRevision)&&m.ratioRevision>=ratioRevision&&m.ratioPrefs){
      ratioRevision=m.ratioRevision;
      saved[row.appKey]=m.ratioPrefs[row.appKey];
    }
  }
  function closeRatio(){
    clearTimeout(quickTimer);
    if(!island.dataset.ratio)return;
    delete island.dataset.ratio;
    ratioTools.inert=true;
    island.dispatchEvent(new Event('ratiochange'));
    $('#bar').dispatchEvent(new Event('seamlayout'));
  }
  function resetRatios(){
    ratioV1=false;geometry={};ratioRevision=-1;saved={};preference=resizePending=null;closeRatio();
    fullRatio.hidden=true;
  }
  function showRatio(mode,nodes){
    if(blockedIsland()||fullscreen()&&mode!=='menu')return closeRatio();
    clearTimeout(quickTimer);
    island.dispatchEvent(new Event('ratiolayout'));
    ratioTools.inert=mode==='drag'||!island.dataset.ratio;
    ratioTools.hidden=false;
    ratioTools.classList.remove('tight');
    const back=fullscreen()?controlButton('‹','back',()=>{
      closeRatio();island.dispatchEvent(new Event('dockback'));
    }):null;
    back?.setAttribute('aria-label','返回全屏菜单');
    ratioTools.replaceChildren(...nodes);
    if(back)ratioTools.prepend(back);
    island.dataset.ratio=mode;
    const max=parseFloat(island.style.getPropertyValue('--ratio-max'));
    if(mode==='menu'&&ratioTools.offsetWidth+16>max){
      ratioTools.classList.add('tight');
      // Keep every saved action reachable without overlapping touch targets.
      if(ratioTools.offsetWidth+12>max&&nodes.length>1){
        const star=nodes.at(-1).dataset?.action==='save'?nodes.pop():null;
        let start=0;
        const more=controlButton('…','more',page);
        more.setAttribute('aria-label','下一组比例');
        function page(){
          ratioTools.replaceChildren(more);
          if(back)ratioTools.prepend(back);
          if(star)ratioTools.append(star);
          for(let i=0;i<nodes.length;i++){
            const node=nodes[start];
            more.before(node);
            if(i&&ratioTools.offsetWidth+12>max){node.remove();break}
            start=(start+1)%nodes.length;
          }
          size();
        }
        page();return;
      }
    }
    size();
    function size(){
      const width=mode==='menu'?Math.max(148,ratioTools.offsetWidth+12):
        Math.max(112,ratioTools.offsetWidth+20);
      island.style.setProperty('--ratio-width',width+'px');
      island.dispatchEvent(new Event('ratiochange'));
    }
  }
  function controlButton(text,action,fn){
    const b=document.createElement('button');
    b.type='button';b.textContent=text;b.dataset.action=action;
    b.onclick=e=>{e.stopPropagation();if(!ratioTools.inert)fn()};
    return b;
  }
  function prefer(r){
    if(preference||!geometry.appKey||!geometry.ratioSavable||ratioRevision<0||geometry.id!==active)return;
    const action=r?'save_app_ratio':'delete_app_ratio';
    const {appKey}=geometry;
    preference={action,appKey,window:active,mediaEpoch,r,ratioRevision};
    submitPreference();
  }
  function submitPreference(){
    const job=preference;
    if(!job||job.seq||job.window!==active||job.mediaEpoch!==mediaEpoch||!inputLease()||
       job.appKey!==geometry.appKey||geometry.id!==active||job.retired===lease)return;
    if(send(job.action,null,{appKey:job.appKey,ratioRevision:job.ratioRevision,...job.r})){
      job.seq=seq;job.lease=lease;
      job.epoch=frame.epoch;job.protection=frame.protection;job.generation=control?.generation;
      // Only time out an actual submission. A suspended capture can take
      // longer than six seconds to yield a fresh frame and input lease.
      const sent=lease;
      setTimeout(()=>{
        if(preference===job&&job.lease===sent){preference=null;requestList()}
      },6000);
    }
  }
  function quick(r,filled=false,pending=null,until=performance.now()+3000){
    const label=document.createElement('span');label.textContent=ratioLabel(r);
    const star=controlButton(filled?'★':'☆','save',()=>{
      if(filled)return prefer(null);
      // A tap before the resize receipt reserves this exact transaction.
      // Dismissing the pill never cancels a requested write.
      if(pending){pending.wanted=true;star.disabled=true}
      else prefer(r);
    });
    star.setAttribute('aria-label',filled?'取消收藏':'收藏比例和尺寸');
    showRatio('quick',[label,star]);
    quickTimer=setTimeout(closeRatio,filled?650:Math.max(0,until-performance.now()));
  }
  function menu(){
    if(resizePending||!inputLease()||blockedIsland())return;
    if(!resizable()){
      if(!fullscreen()&&!arcs[0].hidden)showRatio('menu',[document.createTextNode('拖动底角调整大小')]);
      return;
    }
    const current={w:geometry.visibleWidth,h:geometry.visibleHeight,...dimensions(geometry)};
    const favorite=saved[geometry.appKey];
    const nodes=[];
    if(geometry.resizedByRemote){
      const restore=controlButton('','restore',()=>{
        send('restore_window',null,{geometryRev:geometry.geometryRev});closeRatio();
      });
      restore.setAttribute('aria-label','还原窗口');
      const back=icon('refresh');back.style.transform='scaleX(-1)';restore.append(back);
      nodes.push(restore);
    }
    const work=$('#work'),full=fullscreen();
    const wide=full?resizeStage.clientWidth>resizeStage.clientHeight:getComputedStyle(work).getPropertyValue('--split-horizontal').trim()==='1';
    const fit=full||wide?[resizeStage.clientWidth,resizeStage.clientHeight]:
      [work.clientWidth-24,Math.round(Math.max(40,work.clientHeight-(parseFloat(getComputedStyle(resizeStage).getPropertyValue('--controls-min'))||235)-
        (parseFloat(getComputedStyle(page).getPropertyValue('--safe-bottom'))||0))*(parseFloat(getComputedStyle(work).getPropertyValue('--frame-scale'))||1))];
    for(const {ratio,label} of ratioChoices(favorite,fit,wide)){
      const chosen=matchesSaved(current,ratio);
      const b=controlButton(label,'apply',()=>{
        const {w,h}=ratio;
        send('apply_ratio',null,{w,h,geometryRev:geometry.geometryRev});closeRatio();
      });
      b.setAttribute('aria-pressed',String(!!chosen));
      b.toggleAttribute('data-favorite',favorite===ratio);
      nodes.push(b);
    }
    if(geometry.ratioSavable&&geometry.appKey&&ratioRevision>=0){
      const filled=matchesSaved(current,favorite);
      const star=controlButton(filled?'★':'☆','save',()=>prefer(filled?null:current));
      star.setAttribute('aria-label',filled?'取消收藏':'收藏比例和尺寸');
      nodes.push(star);
    }
    showRatio('menu',nodes);
  }
  function dimensions(row){
    return [row.logicalWidth,row.logicalHeight].every(n=>Number.isSafeInteger(n)&&n>0&&n<=16384)?{logicalWidth:row.logicalWidth,logicalHeight:row.logicalHeight}:{};
  }
  function discardResize(pending){
    if(resizePending!==pending)return;
    resizePending=null;
    if(pending.show&&island.dataset.ratio==='quick')closeRatio();
  }
  function ratioReply(m){
    // Older peers omit the lease and action. Require the full capture scope
    // and request sequence, and never invalidate a grant acquired since then.
    const revoked=p=>m.type==='rejected'&&m.error==='lease_revoked'&&p?.seq&&m.seq===p.seq&&
      p.window===active&&p.mediaEpoch===mediaEpoch&&m.media_epoch===mediaEpoch&&
      m.epoch===p.epoch&&m.protection===p.protection&&m.generation===p.generation&&
      (!m.action||m.action===p.action)&&(m.leaseId?m.leaseId===p.lease:!p.retired);
    // A rejected or unconfirmed preview can never become a preference.
    // Old hosts may echo just the sequence. Respect any scope they do send.
    const failed=m.type==='rejected'||m.type==='error'||m.type==='ack'&&m.ok===false;
    const pending=resizePending;
    if(failed&&pending&&m.seq===pending.seq&&pending.window===active&&pending.mediaEpoch===mediaEpoch&&
       (m.windowId===undefined||m.windowId===pending.window)&&(m.media_epoch===undefined||m.media_epoch===pending.mediaEpoch)&&
       (m.leaseId===undefined||m.leaseId===pending.lease)&&(m.action===undefined||m.action===pending.action)){
      discardResize(pending);
      if(lease===pending.lease&&(m.leaseRevoked===true||revoked(pending)))invalidateInput();
    }
    if(m.windowId!==active||m.media_epoch!==undefined&&m.media_epoch!==mediaEpoch)return;
    const job=preference;
    if(revoked(job)){
      job.retired=job.lease;job.lease=job.seq=undefined;
      if(lease===job.retired)invalidateInput();
      else submitPreference();
      return true;
    }
    // A command denial (including duplicates) alone does not suspend input.
    // Let explicit host state changes continue through the authority handlers.
    if(failed&&m.action==='resize_window'&&!m.state&&!m.inputPaused&&!m.targetState&&!m.mediaProtected)return true;
    if(m.generation<control?.generation)return;
    const matches=p=>p?.seq&&p.window===active&&p.mediaEpoch===mediaEpoch&&m.seq===p.seq&&
      m.leaseId===p.lease&&(!m.action||p.action===m.action);
    if(m.leaseId&&m.leaseId!==lease&&!matches(preference)&&!matches(resizePending))return;
    if(m.type==='ack'&&m.leaseRevoked===true&&lease&&m.leaseId===lease&&
       ['resize_window','apply_ratio','restore_window'].includes(m.action))invalidateInput();
    if(m.type==='targetStatus'||m.type==='pong'||m.type==='ack'||m.type==='rejected')readRatio(m);
    if(!['ack','rejected'].includes(m.type))return;
    if(matches(job)){
      preference=null;
      if(m.type!=='ack')return closeRatio();
      if(island.dataset.ratio==='menu')menu();
      else if(job.r&&island.dataset.ratio==='quick')quick(job.r,true);
    }
    if(!failed&&matches(pending)){
      resizePending=null;
      if(!geometry.ratioSavable||geometry.appKey!==pending.appKey||
         m.geometryRev<geometry.geometryRev||ratioRevision<0){
        if(pending.show)closeRatio();
        return;
      }
      const r={w:m.visibleWidth||m.resizeWidth,h:m.visibleHeight||m.resizeHeight,...dimensions(m)};
      if(!r.w||!r.h)return closeRatio();
      const filled=matchesSaved(r,saved[geometry.appKey]);
      if(pending.wanted&&!filled)prefer(r);
      if(pending.show&&island.dataset.ratio==='quick'&&performance.now()<pending.until)
        quick(r,filled,null,pending.until);
    }
  }
  island.addEventListener('ratio-menu',()=>{if(!fullscreen())menu()});
  let wasFull=fullscreen();
  function syncFullRatio(){
    const full=fullscreen();
    fullRatio.hidden=!full||!resizable();
    if(full!==wasFull||full&&fullRatio.hidden)closeRatio();
    wasFull=full;
  }
  island.addEventListener('ratioclose',closeRatio);
  fullRatio.onclick=()=>{
    if(!fullscreen()||!resizable())return;
    if(island.dataset.ratio)closeRatio();
    else menu();
  };
  document.addEventListener('fullscreenchange',syncFullRatio);
  new MutationObserver(()=>{if(blockedIsland())closeRatio()}).observe(island,{attributes:true,attributeFilter:['data-kind','class']});
  const blockRatio=new MutationObserver(()=>{syncFullRatio();if(blockedIsland())closeRatio()});
  blockRatio.observe(page,{attributeFilter:['class']});
  blockRatio.observe($('#kbdSheet'),{attributeFilter:['inert']});
  document.addEventListener('pointerdown',e=>{
    if(island.contains(e.target)||arcs.includes(e.target))return;
    if(fullscreen()&&island.dataset.ratio&&resizeStage.contains(e.target))e.stopPropagation();
    if(resizePending)resizePending.show=false;
    closeRatio();
  },true);
  document.addEventListener('keydown',e=>{if(e.key==='Escape')closeRatio()});
  addEventListener('resize',closeRatio);
  addEventListener('blur',closeRatio);
  document.addEventListener('visibilitychange',()=>{if(document.hidden)closeRatio()});
  function sizeReport(m,owner){
    if(owner&&m?.leaseId&&m.leaseId!==owner)return;
    if(owner&&m?.seq&&resizeReceipt&&m.seq<resizeReceipt)return;
    if(!owner)resizeSize=null;
    else if(ratioV1)readRatio(m);
    resizeSize={width:m?.resizeWidth,height:m?.resizeHeight,
      minW:m?.minWidth||m?.resizeMinWidth||resizeSize?.minW||100,minH:m?.minHeight||m?.resizeMinHeight||resizeSize?.minH||80,
      maxW:m?.maxWidth||m?.resizeMaxWidth||resizeSize?.maxW||3840,maxH:m?.maxHeight||m?.resizeMaxHeight||resizeSize?.maxH||2160};
    for(const arc of arcs)arc.hidden=!(owner&&resizeSize.width>0&&resizeSize.height>0);
    if(!owner){
      resizeReceipt=0;
      if(island.dataset.ratio==='menu')closeRatio();
    }
  }
  function cancelResize(){
    if(!resizeDrag)return;
    cancelAnimationFrame(resizeDrag.raf);
    resizeDrag=null;outline.hidden=true;
    delete resizeStage.dataset.resizing;
    resizeStage.style.removeProperty('--preview-w');resizeStage.style.removeProperty('--preview-h');
    if(island.dataset.ratio==='drag')closeRatio();
  }
  function resizeValid(d){
    return d&&d===resizeDrag&&inputLease()===d.owner&&active===d.window&&
      !view.lens.zoomed&&!document.hidden&&captureEpoch===d.epoch;
  }
  function previewSize(d){
    const width=Math.round(d.width),height=Math.round(d.height);
    const k=Math.min(d.box.width/width,d.box.height/height);
    outline.hidden=false;outline.dataset.width=width;outline.dataset.height=height;
    const px=n=>Math.round(n*devicePixelRatio)/devicePixelRatio+'px';
    resizeStage.style.setProperty('--preview-w',px(width*k));
    resizeStage.style.setProperty('--preview-h',px(height*k));
    const text=ratioLabel({w:width,h:height});
    if(island.dataset.ratio!=='drag'||ratioTools.textContent!==text){
      const label=document.createElement('span');label.textContent=text;showRatio('drag',[label]);
    }
    d.size={width,height};
  }
  function extendSize(now){
    const d=resizeDrag;
    if(!resizeValid(d))return cancelResize();
    d.raf=0;
    const dt=Math.min(40,Math.max(0,now-d.at));d.at=now;
    for(const [key,max,rate] of [['width',d.maxW,d.sx],['height',d.maxH,d.sy]]){
      const edge=d[key+'Edge'];
      if(!edge||now<edge.start)continue;
      const speed=.55*edge.strength*Math.min(1,(now-edge.start)/240);
      d[key]=Math.min(max,d[key]+speed*dt*rate);
      previewSize(d);
      if(d[key]>=max)d[key+'Edge']=null;
    }
    if(d.widthEdge||d.heightEdge)d.raf=requestAnimationFrame(extendSize);
  }
  for(const [index,arc] of arcs.entries()){
    const sign=index?1:-1;
    arc.onpointerdown=e=>{
      if(arc.hidden||page.matches(':fullscreen,.immersive')||!e.isPrimary||e.button!==0||view.lens.zoomed||!inputLease()||resizeDrag)return;
      if(resizePending?.wanted)return;
      resizePending=null;
      arc.setPointerCapture(e.pointerId);
      const box=resizeStage.getBoundingClientRect();
      resizeDrag={...resizeSize,id:e.pointerId,x:e.clientX,y:e.clientY,box,owner:lease,epoch:captureEpoch,
        window:active,screenW:innerWidth,screenH:innerHeight,at:performance.now(),
        sx:resizeSize.width/box.width,sy:resizeSize.height/box.height};
      resizeStage.dataset.resizing=index?'right':'left';
    };
    arc.onpointermove=e=>{
      const d=resizeDrag;
      if(d?.id!==e.pointerId)return;
      if(!resizeValid(d))return cancelResize();
      const dx=(e.clientX-d.x)*sign,dy=e.clientY-d.y;
      d.x=e.clientX;d.y=e.clientY;
      d.width=Math.max(d.minW,Math.min(d.maxW,d.width+dx*d.sx));
      d.height=Math.max(d.minH,Math.min(d.maxH,d.height+dy*d.sy));
      const now=performance.now();
      function edge(old,delta,dist){
        if(delta<0||dist>20)return null;
        if(!delta)return old;
        return {start:old?.start??now+150,strength:.32+.68*Math.max(0,Math.min(1,1-dist/20))};
      }
      d.widthEdge=edge(d.widthEdge,dx,index?d.screenW-d.x:d.x);
      d.heightEdge=edge(d.heightEdge,dy,d.screenH-d.y);
      if(!d.raf&&(d.widthEdge||d.heightEdge)){d.at=now;d.raf=requestAnimationFrame(extendSize)}
      if(dx||dy)previewSize(d);
    };
    arc.onpointerup=arc.onpointercancel=arc.onlostpointercapture=e=>{
      const d=resizeDrag;
      if(d?.id!==e.pointerId)return;
      const submit=e.type==='pointerup'&&resizeValid(d)&&d.size;
      cancelResize();
      if(submit&&send('resize_window',null,d.size)){
        resizeReceipt=seq;
        if(ratioV1&&geometry.id===active&&geometry.ratioSavable&&ratioRevision>=0){
          const pending=resizePending={action:'resize_window',seq,lease,window:active,mediaEpoch,
            epoch:frame.epoch,protection:frame.protection,generation:control?.generation,
            appKey:geometry.appKey,show:true,until:performance.now()+3000};
          quick({w:d.size.width,h:d.size.height},false,pending,pending.until);
          setTimeout(()=>{
            if(resizePending!==pending)return;
            // Even a starred preview expires without confirmation. Accepted
            // saves waiting for a fresh lease live separately in preference.
            discardResize(pending);
            requestList();
          },6000);
        }
      }
    };
  }
  addEventListener('blur',cancelResize);
  addEventListener('resize',cancelResize);
  document.addEventListener('visibilitychange',cancelResize);
  $('#pasteComputer').onclick=async()=>{
    const owner=inputLease();
    if(!owner)return;
    try{
      const text=await navigator.clipboard.readText();
      if(owner!==inputLease()||!text)return;
      if(new TextEncoder().encode(text).length>1024)return note('文字过长');
      send('text',text);
    }catch{note('无法访问剪贴板')}
  };
  const notifyButton=$('#systemNotify');
  let supportsNotify=window.isSecureContext&&typeof window.Notification==='function'&&
    typeof Notification.requestPermission==='function';
  function notifyEnabled(){
    if(!supportsNotify||Notification.permission!=='granted')return false;
    try{return localStorage.getItem('nx.notify')==='1'}
    catch{return false}
  }
  function showNotify(){
    const enabled=notifyEnabled();
    notifyButton.hidden=!supportsNotify;
    notifyButton.setAttribute('aria-checked',String(enabled));
  }
  showNotify();
  $('#overlaySheet').addEventListener('sheetopen',showNotify);
  notifyButton.onclick=async()=>{
    notifyButton.disabled=true;
    try{
      const on=!notifyEnabled();
      if(on&&await Notification.requestPermission()!=='granted'){
        notifyNotice('浏览器未允许通知，请在网站设置中开启');
        return;
      }
      localStorage.setItem('nx.notify',on?'1':'0');
    }catch{notifyNotice('无法设置系统通知，请检查通知权限和网站存储设置')}
    finally{notifyButton.disabled=false;showNotify()}
  };
  function hostNotification(m){
    if(!writable)return;
    const app=[m.app,m.title].find(text=>typeof text==='string'&&text.trim())?.trim()||'电脑应用';
    const text=[m.body,m.title].find(text=>typeof text==='string'&&text.trim())?.trim()||app;
    const owner=draftSession,details={app,label:app};
    if((document.hidden||!document.hasFocus())&&notifyEnabled()){
      try{
        const popup=new Notification(app,{body:text,tag:app});
        popup.onclick=()=>{
          popup.close();window.focus();
          if(owner!==draftSession||!writable)return;
          if(m.windowId)selectAnnounced(m.windowId,null,details);
          else wakeTray(m.trayAppId,null,details);
        };
      }catch{supportsNotify=false;notifyButton.hidden=true}
    }
    announcePill({kind:'host',app,text,iconDataUrl:m.iconDataUrl,artwork:()=>catalog.notificationArt(m,app),onActivate:badge=>{
      if(owner!==draftSession)return;
      if(typeof m.windowId==='string'&&m.windowId.trim())selectAnnounced(m.windowId,badge,details);
      else wakeTray(m.trayAppId,badge,details);

    }});
  }
  function select(id,badge,origin='picker',rect=badge?.getBoundingClientRect(),capture,jump){
    if(!maySelect())return;

    if(trayApps.some(w=>w.id===id)){wakeTray(id,badge,null,origin,rect);return}
    const choice=choices.find(w=>w.id===id&&w.control!==false);
    if(!choice)return;
    stopRecovery();
    if(id===selected&&switcher.playing)return;
    if(id===active&&frames&&!selection&&(!versioned||frame)){if(origin!=='notification')close();return}
    cancelFirstPaint();
    if(targetBlocked)abandonedMediaEpoch=Math.max(abandonedMediaEpoch,targetBlocked.media_epoch);
    targetBlocked=null;
    targetNotice('');targetGeneration=undefined;
    const switching=!!badge&&(!!selected||page.classList.contains('landing'));
    // Capture the chosen icon before the catalogue can replace it. Starting
    // the animation is synchronous and never waits before requesting media.
    if(switching){
      if(origin==='notification'&&!$('#kbdSheet').inert)keyboardUI.keepEditor();
      if(versioned&&(selection||switcher.playing))abandonedMediaEpoch=nextMediaEpoch;
      // A dock flick supplies the launch position, not the destination artwork.
      switcher.play(id,badge,active||selected,origin==='dock'?catalog.identity(choice):null,origin,rect,capture);
    }
    else close();
    if(!jump)clearJumps();
    if(!versioned&&active)leave(false,true,switching);
    selected=id;inputReason='';staleRebindUsed=false;
    activation=jump?.seq?null:{id,mediaEpoch:nextMediaEpoch+1,until:performance.now()+5000};
    updateCatalog();
    if(versioned){
      if(frames)selectVersioned(id,jump);
      else open();
      return;
    }
    open();
  }
  let recent=[],flick;
  function rememberTarget(id){recent=[id,...recent.filter(item=>item!==id)].slice(0,3)}
  const backButton=$('#jumpBack');
  for(const type of ['pointerdown','pointerup','click'])backButton.addEventListener(type,e=>{
    e.stopPropagation();
    if(type==='click')jumpTo(jumpStack.at(-1)?.id,true);
  });
  const pick=$('#pick');
  pick.addEventListener('pointerdown',e=>{
    if(!e.isPrimary||e.button!==0||!active)return;
    flick={id:e.pointerId,x:e.clientX,y:e.clientY,at:e.timeStamp};
  });
  pick.addEventListener('pointerup',e=>{
    if(flick?.id!==e.pointerId)return;
    const dx=e.clientX-flick.x,dy=e.clientY-flick.y,duration=e.timeStamp-flick.at;
    flick=null;
    if(Math.abs(dx)<24||Math.abs(dx)<1.5*Math.abs(dy)||duration>600)return;
    const history=recent.filter(id=>id!==selected&&choices.some(row=>row.id===id&&row.control!==false));
    const next=history[dx>0?0:history.length-1];
    if(!next)return;
    pick.dataset.flick='';
    select(next,$('#activeIcon .win-icon')||pick.querySelector('.target-face'),'dock');
    setTimeout(()=>delete pick.dataset.flick,300);
  });
  pick.addEventListener('pointercancel',()=>{flick=null});
  pick.addEventListener('click',e=>{
    if(e.detail&&Object.hasOwn(pick.dataset,'flick')){e.preventDefault();e.stopImmediatePropagation()}
  },true);
  refresh.onclick=requestList;
  function finishExit(){
    if(!exit)return;
    clearTimeout(exit.timer);exit=null;selected='';leave();listHint('请选择窗口');reconnectControl();
  }
  stop.onclick=()=>{
    if(exit)return;
    if(ratioV1&&writable&&!viewOnly){
      const {leaseId,...owner}=departure();
      retireInput('exit','released');
      const requestId=crypto.getRandomValues(new Uint32Array(2)).join('-');
      if(command({type:'end_remote',requestId,...owner})){
        exit={requestId,timer:setTimeout(finishExit,500)};return;
      }
    }
    selected='';leave();listHint('请选择窗口');requestList();
  };
  setLease(null);
  function correct(m){
    const c=m.cursor;
    if((!relay&&!versioned)||rtcLive||!lease||screenLease?.paused||!frame||!c||c.protocol!=='cursor-v1'||
       control?.state!=='CONTROLLING'||masked||control.masked||
       c.windowId!==active||c.epoch!==frame.epoch||c.leaseId!==lease||
       c.media_epoch!==undefined&&c.media_epoch!==mediaEpoch||!sameSession(c)||
       c.generation!==control.generation||c.protection!==control.protection||c.protection!==frame.protection||
       (target?c.followId!==followId||c.targetId!==target.targetId||c.targetRev!==target.targetRev:
          c.targetId!==undefined||c.followId!==undefined||c.targetRev!==undefined))return;
    if(m.type==='acquired'?c.seq!==0||m.leaseId!==lease:
       m.type!=='ack'||m.leaseId!==lease||m.seq!==c.seq||c.seq<=0)return;
    if(c.seq!==seq||c.seq<=sampled||![c.x,c.y].every(n=>Number.isFinite(n)&&n>=0&&n<=1))return;
    if(waitingForPaint&&c.seq===0){
      if(!earlyCursor&&!movement&&!document.hidden&&!page.hidden)earlyCursor=m;
      return;
    }
    if(!inputLease())return;
    // Discard rather than defer a sample received during a local gesture.
    sampled=c.seq;
    if(!movement&&!document.hidden&&!page.hidden)view.correct(c.x,c.y);
  }
  function visibilityCommand(type,seq){
    return continuity&&active&&mediaEpoch&&command({type,windowId:active,...mediaVersion(),visibilitySeq:seq});
  }
  function pauseMedia(sendPause=false){
    if(!background){
      background=true;
      cancelResume();cancelFirstPaint();stopRecovery();switcher.cancel();
      retireInput('binding','media_paused');
      if(masked||hostLocked)clearCanvas();
      else if(!video.hidden&&video.readyState>=2){
        try{
          canvas.width=video.videoWidth;canvas.height=video.videoHeight;
          canvas.getContext('2d').drawImage(video,0,0);canvas.hidden=false;
        }catch{}
      }
      video.hidden=true;frame=null;
    }
    if(sendPause&&!wirePaused&&visibilityCommand('mediaPause',visibilitySeq+1)){
      ++visibilitySeq;
      wirePaused=true;
    }
  }
  function cancelResume(){
    clearTimeout(resumePending?.timer);
    resumePending=null;
  }
  function resumeMedia(){
    const returning=background;
    background=false;syncCharacter();
    if(returning&&!continuity&&versioned&&frames){retireMedia();open();return}
    driveMedia();
  }
  function driveMedia(){
    if(background||document.hidden||page.hidden||restoring||hostLocked||suspended||unavailable())return;
    if(!frames){open();return}
    if(wirePaused||hostPaused){
      if(!resumePending)requestResume();
      return;
    }
    if(!frame&&!selection&&versioned)expectFirstPaint();
    if(frame&&!lease&&!attempt)waitForProof();
    claimControl();
  }
  function requestResume(){
    const request={seq:visibilitySeq+1,frames,transportGeneration,mediaEpoch,windowId:active};
    if(!visibilityCommand('mediaResume',request.seq))return;
    visibilitySeq=request.seq;
    wirePaused=false;resumePending=request;
    request.timer=setTimeout(()=>{
      if(!currentResume(request))return;
      cancelResume();
      if(!background&&!document.hidden&&!unavailable()){retireMedia();open()}
    },1500);
  }
  function currentResume(request){
    return request&&resumePending===request&&request.frames===frames&&request.transportGeneration===transportGeneration&&
      request.mediaEpoch===mediaEpoch&&request.windowId===active;
  }
  function sameSession(m){
    return (!m.hostInstanceId||!hostInstance||m.hostInstanceId===hostInstance)&&
      (m.sessionRev===undefined||sessionRev===undefined||m.sessionRev===sessionRev);
  }
  function consumeStatus(m,protection){
    if(!Number.isSafeInteger(m.statusSeq)||(!protection&&(!continuity||!m.targetState)))return false;
    if(selection&&m.windowId){
      // Status and selection receipts may be delivered on different carriers.
      if(m.windowId===selection.windowId&&m.media_epoch===selection.media_epoch&&
         (!pendingVisibility||m.statusSeq>=pendingVisibility.statusSeq))pendingVisibility=m;
      return false;
    }
    if(m.windowId&&(m.windowId!==active||m.media_epoch!==mediaEpoch))return false;
    if(!sameSession(m))return false;
    if(m.windowId&&m.generation<targetGeneration)return false;
    if(!protection&&!hostLocked&&m.inputReady===true&&m.presentedFrameId!==undefined&&
       (!Number.isSafeInteger(m.presentedFrameId)||m.presentedFrameId<1||
        m.epoch!==captureEpoch||m.generation!==captureEpoch||m.protection!==captureEpoch))return false;
    if(hostLocked&&m.statusSeq<=statusSeq)return false;
    if(m.statusSeq<statusSeq||sceneProtocol&&m.sceneRev<sceneRev)return false;
    hostInstance??=m.hostInstanceId;
    sessionRev??=m.sessionRev;
    if(m.windowId===active&&Number.isSafeInteger(m.targetRev))selectionRevision=m.targetRev;
    statusSeq=m.statusSeq;
    if(sceneProtocol&&Number.isSafeInteger(m.sceneRev))sceneRev=m.sceneRev;
    if(typeof m.viewOnly==='boolean'&&viewOnly!==m.viewOnly){
      viewOnly=m.viewOnly;invalidateInput();
    }
    if(protection){protectMedia(protection,m);return true}
    if(!background&&m.type==='pong')checkInterrupted(m);
    if(Number.isSafeInteger(m.generation)&&m.windowId===active)
      targetGeneration=Math.max(m.generation,targetGeneration??0);
    if(m.type==='mediaResume'&&currentResume(resumePending)&&!m.mediaPaused){
      cancelResume();wirePaused=hostPaused=false;
    }else if(typeof m.mediaPaused==='boolean'){
      if(m.mediaPaused&&!hostPaused&&!background&&!resumePending)invalidateInput();
      hostPaused=m.mediaPaused;
    }
    if(targetBlocked)return true;
    if((m.autoFollow||m.sourceReady)&&!hostLocked&&followStatus(m))return true;
    const wasProtected=hostLocked;
    if(wasProtected){
      hostLocked=false;targetNotice('');driveMedia();
    }else if(m.windowId===active&&active){
      const before=targetState;
      const waiting=m.inputReady!==true&&['ready','capture_wait','input_unavailable'].includes(m.targetState);
      let reason=m.targetState;
      if(waiting&&focusPause(m.inputPaused))reason=m.inputPaused;
      else if(waiting&&focusPause(inputReason)&&m.retryable!==false)reason=inputReason;
      if(reason==='local_input'&&!viewOnly&&!localTakeover)inputStatus(reason);
      const blocked=focusPause(reason)||viewOnly||hostPaused||['hidden','minimized','protected','destroyed','display_changed','window_too_large'].includes(reason);
      if(sceneProtocol&&!blocked&&m.retryable!==false){
        const pause=m.inputPaused??reason;
        if(attempt?.presented&&attempt.scene===undefined&&m.epoch===attempt.epoch&&
           m.generation===captureEpoch&&m.protection===captureEpoch&&Number.isSafeInteger(m.sceneRev))
          attempt.scene=m.sceneRev;
        if(attempt?.presented&&Number.isSafeInteger(attempt.scene)&&sceneRev>attempt.scene){
          // Only retire our own uncertain grant. The host compares claim_id
          // atomically, including if a grant crossed this status in flight.
          awaitScene('scene_changed',m.ownerClaim===undefined||m.ownerClaim===attempt.claimId);
        }else if(sceneWait&&sceneWait.scene!==sceneRev){
          // Keep the original deadline across repeated status updates.
          sceneWait.scene=sceneRev;
          command(api.heartbeat());
        }else if(!attempt&&m.inputReady===false&&transientProof(pause))awaitScene(pause);
      }
      updateHostInput(m.inputReady,m.inputPaused??reason);
      if(m.inputReady===false&&attempt?.intent&&m.claim_id===attempt.claimId&&(reason===m.targetState||reason===m.inputPaused)&&
         (focusPause(reason)||['minimized','hidden','protected','destroyed'].includes(reason)))deferInput(reason);
      if(m.inputReady===true){
        presentedFrameId=sceneProtocol&&Number.isSafeInteger(m.baseFrame)?m.baseFrame:m.presentedFrameId;
        if(presentedFrameId&&!(sceneProtocol&&waitingForPaint))clearProofWait();
      }
      diagReset=numeric(m.capture_reset)??diagReset;
      record('status',m.inputPaused??reason,m);
      if(sceneProtocol&&[reason,m.inputPaused].includes('observer_unavailable')){
        inputStatus('observer_unavailable',false);
      }else if(reason==='window_too_large'){
        inputReason='';
        clearPill('media');
      }else if(focusPause(reason)||reason==='input_unavailable'||reason!=='minimized'&&m.inputPaused==='stale_frame'){
        if(!viewOnly)inputStatus(focusPause(reason)?reason:m.inputPaused==='stale_frame'?'stale_frame':reason,m.retryable);
      }else if(reason==='ready'||unavailable()||['hidden','minimized','destroyed','display_changed','window_too_large'].includes(reason)){
        if(reason==='ready'&&!hostInputReady&&!viewOnly)inputStatus('input_unavailable');
        else if(inputReason&&(!sceneWait||reason!=='ready')&&(!localTakeover||reason!=='ready')&&!(reason==='ready'&&attempt?.intent)){
          inputReason='';
          if(reason!=='ready')invalidateInput();
        }
      }
      if(!inputReason)targetNotice(viewOnly&&reason==='input_unavailable'?'':reason);
      else targetState=reason;
      if(unavailable()&&before!==targetState){
        const resuming=targetState==='minimized'&&!!restoreRequest;
        invalidateInput(resuming);
        if(!resuming)switcher.cancel();
        cancelFirstPaint();
        frame=null;
        if(targetState!=='minimized')clearCanvas();
        video.hidden=true;
        if(['destroyed','display_changed','window_too_large'].includes(targetState))requestList();
      }
      if(!unavailable()&&before!==targetState&&['minimized','hidden'].includes(before)){
        invalidateInput(before==='minimized'&&activation?.restoreSent);frame=null;
      }
    }else if(!m.windowId&&['hidden','minimized'].includes(targetState)&&m.targetState==='capture_wait'){
      targetNotice('');
      if(!background&&!document.hidden&&frames){retireMedia();open();return true}
    }
    driveMedia();
    return true;
  }
  const api={lens:view.lens,diagnose,connection(waiting){
    if(waiting&&active)actor.recovery('restored',true);
    actor.recovery('connection',waiting);
  },preloadArt:catalog.bind,forgetArt:catalog.forgetArt,stopFiles:fileUI.stop,forgetDrafts(){unresolved.clear();keyboardUI.forgetDrafts()},
    resetNotifications(){cancelTrayWake();clearPill('host');clearPill('catalog')},
    get watching(){return !!active&&(viewOnly||localTakeover||hostLocked||!!targetBlocked)},
    get ratioV1(){return ratioV1},get continuity(){return continuity},get needsResume(){return background||wirePaused||hostPaused},
    get staleMedia(){return !!(!stablePaint()&&active&&frames&&frame&&performance.now()-drawnAt>3500)},pauseMedia,resumeMedia,
    interruptGesture(){
      if(versioned&&(lease||attempt||sceneWait)){
        retireInput('binding','focus_lost');
        if(!localTakeover)inputReason='focus_lost';
      }else{view.cancel();takeMove()}
    },
    protectRoute(){clearRecoveryHint();routeQuietUntil=performance.now()+2400},
    hello:()=>({continuity:'v1',authority:'scene-v1',viewOnly,visibilitySeq,visible:!background}),
    heartbeat:()=>({type:'ping',visibilitySeq,visible:!background&&!document.hidden}),
    get transferring(){return fileUI.transferring},get choosingFile(){return keyboardUI.choosingFile},get mediaSessions(){return versioned},transport(ready){
    if(!versioned){if(!ready)leave(true);return}
    if(restoring===!ready)return;
    restoring=!ready;syncCharacter();badge();
    if(!ready){
      clearJumps();jumpSeq=0;
      retireInput('transport','disconnected');
      resetRatios();clearTimeout(exit?.timer);exit=null;
      ++transportGeneration;hostInstance=sessionRev=selectionRevision=undefined;statusSeq=-1;wirePaused=hostPaused=false;hostInputReady=true;inputReason='';
      if(!hostLocked&&!targetBlocked)targetNotice('');
      stopRecovery();cancelFirstPaint();retireMedia();return;
    }
    driveMedia();
  },bind(session){
    if(session.csrf!==draftSession){unresolved.clear();recent=[];trayApps=[];api.resetNotifications();$('#island').dispatchEvent(new Event('forget-host'))}
    writable=session.write===true;syncCharacter();
    if(!writable||session.csrf!==draftSession){
      clearJumps();jumpSeq=0;
      activation=null;
      if(lease||attempt||sceneWait)retireInput('session','disconnected');
    }
    catalog.bind(session);fileUI.bind(session);
    draftSession=session.csrf;
    keyboardUI.targetDraft(selected,draftSession,writable?session.draftScope||'':'');
    caps=session.capabilities||{};capabilities();badge();
  },suspend(value){
    const wasSuspended=suspended;
    suspended=value;syncCharacter();
    if(value&&!wasSuspended){
      activation=null;stopRecovery();cancelFirstPaint();switcher.cancel();view.cancel();
      if(versioned&&active)retireMedia();
      else if(active)leave(true);
      $('#hint').hidden=true;
    }
    enableInput(!!lease&&!masked&&!screenLease?.paused);
    if(wasSuspended&&!value&&versioned&&selected&&!frames&&!document.hidden)open();
    if(wasSuspended&&!value&&versioned&&selected&&frames&&!selection&&!frame)expectFirstPaint();
    if(!value)claimControl();
  },refresh:requestList,listTimeout(){stopRecovery();finishList('读取超时，请刷新重试')},
  open(){requestList();open()},leave,message(m){
    if(!sameSession(m))return;
    if(m.type==='remote_ended'&&exit&&exit.requestId===m.requestId){finishExit();return}
    if(m.type==='art'||m.type==='artVersions'){catalog.receive(m);return}
    // Fence late replies before even interpreting attached protection/status
    // fields. Independent host revocations and input ACKs use their own scope.
    if(versioned){
      const failure=m.type==='rejected'||m.type==='error';
      if(m.type==='acquired'||m.type==='focus'||failure&&m.claim_id!==undefined){
        if(!acceptsClaimReply(m))return;
        if(m.type==='error')m={...m,type:'rejected'};
      }else if(failure&&m.seq===undefined&&!m.leaseId&&!m.operationId&&
               !m.targetState&&!m.inputPaused&&!m.mediaProtected&&
               !(sceneProtocol&&transientProof(m.error)&&sameAttempt(m)&&m.windowId===active&&
                 m.media_epoch===mediaEpoch&&m.protection===frame?.protection)){
        // A legacy bare denial can finish a wait, but carries no authority.
        if(continuity&&attempt&&requested&&!lease&&m.type==='rejected'&&
           Object.keys(m).length===1)retryProof('rejected');
        return;
      }
    }
    const protection=protectionScope(m);
    if(protection==='host'){
      if(Number.isSafeInteger(m.statusSeq)){
        if(m.statusSeq<statusSeq)return;
        statusSeq=m.statusSeq;
      }
      hostInstance??=m.hostInstanceId;sessionRev??=m.sessionRev;
      protectMedia();return;
    }
    if(exit||versioned&&m.media_epoch>0&&m.media_epoch<=abandonedMediaEpoch)return;
    if(m.type==='pong'||m.type==='targetStatus'){
      if(m.windowId&&(m.windowId!==(selection?.windowId??active)||
          m.media_epoch!==(selection?.media_epoch??mediaEpoch)))return;
      if(m.statusSeq<statusSeq)return;
    }
    if(m.type==='targetSelected'){
      const request=selection||(protection==='target'&&lastSelection);
      if(!request||m.request_id!==request.request_id||m.media_epoch!==request.media_epoch||m.windowId!==request.windowId)return;
    }
    if(protection==='target'){
      if(hostLocked||targetBlocked||m.statusSeq<statusSeq||m.sceneRev<sceneRev||
         m.statusSeq!==undefined&&!Number.isSafeInteger(m.statusSeq)||
         m.claim_id!==undefined&&m.claim_id!==(attempt?.claimId??leaseClaim)||
         m.leaseId!==undefined&&m.leaseId!==lease)return;
      if(selection){
        if(m.request_id!==selection.request_id||m.windowId!==selection.windowId||
           m.media_epoch!==selection.media_epoch||m.generation!==undefined&&m.generation!==m.epoch)return;
        commitSelection(m);
      }
      if(!active||m.windowId!==active||m.media_epoch!==mediaEpoch||
         captureEpoch&&m.epoch!==undefined&&m.epoch!==captureEpoch||
         m.generation!==undefined&&m.generation!==(targetGeneration??(captureEpoch||m.epoch)))return;
      if(m.statusSeq===undefined){
        hostInstance??=m.hostInstanceId;sessionRev??=m.sessionRev;
        protectMedia('target',m);
      }
      else consumeStatus(m,'target');
      return;
    }
    if(['acquired','focus','rejected','released'].includes(m.type))record('reply',m.error??m.type,m);
    if(sceneProtocol&&attempt&&!lease&&m.seq===undefined&&['focus','rejected','error'].includes(m.type)&&
       (m.claim_id===attempt.claimId||m.claim_id===undefined&&sameAttempt(m)&&m.windowId===active&&
        m.media_epoch===mediaEpoch&&m.protection===frame?.protection)&&!m.mediaProtected&&
       !m.viewOnly&&!m.mediaPaused&&m.inputPaused!=='local_input'&&
       !['protected','destroyed','hidden','minimized','local_input'].includes(m.targetState)&&
       !['locked','elevated_window'].includes(m.protection)){
      if(m.error==='observer_unavailable'){inputStatus(m.error,false,true);return}
      if(transientProof(m.error)&&m.retryable!==false){
        if(Number.isSafeInteger(m.sceneRev)&&!(m.sceneRev<sceneRev))sceneRev=m.sceneRev;
        const uncertain=m.ownerClaim===attempt.claimId||m.error==='claim_pending'&&m.ownerClaim===undefined;
        if(awaitScene(m.error,uncertain))return;
      }
    }
    if(ratioV1&&ratioReply(m))return;
    if(lease&&m.windowId===active&&Number.isSafeInteger(m.resizeWidth)&&Number.isSafeInteger(m.resizeHeight)){
        sizeReport(m,lease);
    }
    if(lease&&Number.isSafeInteger(m.clipboardSequence)){
      const previous=clipboardSequence,owner=lease;
      clipboardSequence=m.clipboardSequence;
      if(previous!==undefined&&clipboardSequence&&previous!==clipboardSequence)
        announcePill({key:'clipboard',text:'复制到手机',onActivate:()=>{
          if(owner===lease&&clipboardSequence===m.clipboardSequence&&send('clipboard_read',null,{clipboardSequence}))
            clipboardRequest={seq,owner,until:performance.now()+3000};
        }});
    }
    if(m.type==='ack'&&lease&&m.leaseId===lease&&m.windowId===active&&clipboardRequest?.owner===lease&&
       clipboardRequest.seq===m.seq&&performance.now()<clipboardRequest.until&&typeof m.clipboardText==='string'&&m.clipboardText.length<=16384){
      clipboardRequest=null;
      navigator.clipboard?.writeText(m.clipboardText).catch(()=>note('无法访问剪贴板'));
    }
    if(m.type==='hostNotification'){hostNotification(m);return}
    if(m.type==='trayWakeResult'){trayWakeResult(m);return}

    if(m.type==='operationReceipt'){
      for(const [n,p] of receipts)if(p.operation?.operationId===m.operationId&&
        m.windowId===p.operation.windowId&&m.segmentIndex===p.operation.segmentIndex){
        settle(n,m.operationStatus==='recorded'&&m.receipt?.type==='ack');break;
      }
      const previous=unresolved.get(m.operationId);
      if(previous?.windowId===m.windowId&&previous.segmentIndex===m.segmentIndex){
        unresolved.delete(m.operationId);
        if(m.operationStatus==='recorded'&&m.receipt?.type==='ack')
          note('电脑已确认上次输入 · 请核对草稿');
      }
      return;
    }
    if(continuity&&m.state==='VIEWING'&&m.inputReady===false&&!m.targetState&&focusPause(m.inputPaused))
      m={...m,targetState:m.inputPaused};
    if(['mediaPause','mediaResume'].includes(m.type)){
      if(m.visibilitySeq!==visibilitySeq||m.windowId!==active||m.media_epoch!==mediaEpoch||
         (m.type==='mediaResume'&&!currentResume(resumePending)))return;
    }
    // Bind the chosen window before interpreting its first visibility report.
    if(m.type==='targetSelected'&&!m.error){
      commitSelection(m);
      if(!consumeStatus(m,false)&&continuity&&m.targetState==='minimized'&&m.statusSeq===undefined&&
         !m.viewOnly&&!m.mediaPaused){
        targetNotice('minimized');
        cancelFirstPaint();
      }
      return;
    }
    if(m.type==='restoreWindow'){
      if(!restoreRequest||m.windowId!==active||m.media_epoch!==mediaEpoch||
         m.generation!==restoreRequest.generation)return;
      if(m.error||m.restoreState==='failed'){restoreFailed();return}
    }
    const status=consumeStatus(m,protection);
    if(!status&&Number.isSafeInteger(m.statusSeq)&&['targetStatus','pong','mediaResume','mediaPause'].includes(m.type))return;
    if(m.type==='targetSelected'){
      if(m.error==='target_pending'){
        return;
      }
      if(m.error==='follow_cancelled'&&pendingJump&&m.binding?.windowId===active&&m.binding.media_epoch===mediaEpoch){
        clearTimeout(selectionTimer);selection=pendingJump=pendingVisibility=null;
        selected=active;activation=null;inputStatus('focus_lost');updateCatalog();command(api.heartbeat());
        return;
      }
      // A failed switch can include an earlier committed target. Retire the
      // connection rather than requesting control of that other window.
      return endControl(m.error==='target_gone'?'所选窗口已关闭，请重新选择':'无法连接该窗口，请重新选择');
    }
    if(!status&&versioned&&m.targetGone===mediaEpoch){
      const pending=selection?.followSeq?null:selection?.windowId;
      cancelFirstPaint();retireMedia();selected=active=activeTitle='';activeClaim=undefined;
      if(pending){selected=pending;scheduleMedia();return}
      $('#hint').hidden=true;
      note('共享目标已关闭或屏幕布局已更改，请重新选择');
      close();updateCatalog();
      requestList();
      return;
    }
    if(!continuity&&versioned&&m.type==='pong'&&hostLocked&&m.mediaProtected===false){
      hostLocked=false;targetNotice('');open();
    }
    if(versioned&&m.media_epoch!==undefined&&(!accepts(m)||m.epoch!==captureEpoch))return;
    if(versioned&&m.type==='pong'&&m.inputPaused&&lease&&m.media_epoch===mediaEpoch){
      // Drop the old lease, gestures and activation. Only a new paint of the
      // same foreground window may reclaim input, once per explicit selection.
      if(!continuity&&recoverInput(m.inputPaused))return;
      if(continuity){
        if(focusPause(m.inputPaused)||['input_unavailable','stale_frame'].includes(m.inputPaused))deferInput(m.inputPaused);
        return;
      }
      return endControl(m.inputPaused==='focus_lost'?'窗口已失去焦点，请重新选择':'操控已中断，请重新选择窗口');
    }
    if(versioned&&['released','rtc-v1'].includes(m.type)&&m.media_epoch===undefined)return;
    if(versioned&&m.type==='acquired'&&(sceneProtocol&&(m.sceneRev<sceneRev||m.inputReady===false||!m.leaseId)||!attempt||!frameReady(frame,attempt.intent)||
       !hostInputReady&&attempt.automatic&&!attempt.refresh&&!(sceneProtocol&&m.inputReady===true&&submittedPaint(frame)))){
      if(continuity){
        if(m.leaseId)command({type:'release',...scope(),epoch:m.epoch,leaseId:m.leaseId});
        deferInput('stale_frame');
      }
      return;
    }
    if(m.type==='rtc-v1'){
      if(active&&m.windowId===active){
        player.signal(m);
        if(masked&&m.op==='ready')player.mask(true);
      }
      return;
    }
    if(m.type==='focus'){
      // Only a failed ordinary-window acquire emits focus. Older hosts omit its scope.
      const legacy=m.windowId===undefined&&m.epoch===undefined&&m.generation===undefined;
      if(active&&!target&&!lease&&attempt&&!attempt.retry&&attempt.epoch===frame?.epoch&&
         (legacy||m.windowId===active&&sameAttempt(m))){
        if(continuity&&['view_only','read_only'].includes(m.error)){
          deferInput('read_only');return;
        }
        if(continuity&&['minimized','hidden','destroyed','display_changed','window_too_large'].includes(m.error)){
          invalidateInput();targetNotice(m.error);return;
        }
        if(continuity&&m.error==='disconnected'){retryProof('send_failed');return}
        if(continuity&&['foreground_locked','activate_failed'].includes(m.error)){
          deferInput(m.error);return;
        }
        if(continuity&&attempt.intent){
          if(m.error==='stale_frame')retryProof('stale_frame');
          else if(focusPause(m.error))deferInput(m.error);
          else retryProof('rejected');
          return;
        }
        // A newer paint acknowledgement can overtake the original claim.
        // Retry once with a different fresh proof, never with foreground rights.
        if(versioned&&m.error==='stale_frame'&&!attempt.retried&&m.windowId===active&&sameAttempt(m)){
          const denied=attempt;
          attempt.retry=true;
          claimControl();
          if(continuity&&attempt===denied)retryProof('stale_frame');
          return;
        }
        if(continuity){
          deferInput(m.error==='stale_frame'||focusPause(m.error)?m.error:'focus_lost');return;
        }
        return endControl(m.error==='stale_frame'?'画面已过期，请重新选择窗口':'未能激活窗口，请重新选择');
      }
      return;
    }
    if(m.targetId&&(!active||m.windowId!==active||!accepts(m)))return;
    if(target&&['ack','obscured'].includes(m.type)&&
        (m.targetId!==target.targetId||m.targetRev!==target.targetRev||!lease||m.leaseId!==lease||m.generation!==control?.generation))return;
    if(m.type==='rejected'&&m.requestGeneration<control?.generation)return;
    if(['ack','rejected','obscured'].includes(m.type)&&m.leaseId&&m.leaseId!==lease)return;
    if(m.generation<control?.generation&&['ack','rejected','obscured','acquired'].includes(m.type))return;
    if(m.type==='rejected'&&continuity&&lease&&m.windowId===active&&
       m.epoch===frame?.epoch&&m.protection===frame.protection&&
       ['focus_lost','local_input','input_unavailable','stale_frame','lease_revoked','occluded','view_only'].includes(m.error)){
      const operation=m.operationId&&[...receipts.values()].some(p=>
        p.operation?.operationId===m.operationId&&p.operation.segmentIndex===m.segmentIndex);
      if(!m.leaseId&&!operation){
        // Older hosts omit the lease on a denied sample. Ask for current
        // authority rather than unseating a newer lease on the same capture.
        if(performance.now()-lastInputRefresh>=400){
          lastInputRefresh=performance.now();
          command(api.heartbeat());
        }
        return;
      }
      if(m.error==='view_only'){
        viewOnly=true;invalidateInput();
      }else deferInput(m.error==='lease_revoked'?'input_unavailable':m.error);
      return;
    }
    if(m.type==='rejected'&&m.error==='focus_lost'&&lease){
      if(target||m.leaseId!==lease||m.windowId!==active||
         m.epoch!==frame?.epoch||m.generation!==control?.generation||m.protection!==frame.protection)return;
      if(recoverInput(m.error))return;
      return endControl('窗口已失去焦点，请重新选择');
    }
    if(m.type==='rejected'&&active&&!lease&&attempt&&requested&&
       (!versioned||m.media_epoch===undefined||m.media_epoch===mediaEpoch)&&
       (m.windowId===undefined||m.windowId===active)&&
       (m.epoch===undefined||m.epoch===attempt.epoch)&&
       (m.protection===undefined||m.protection===frame?.protection)&&m.seq===undefined){
      if(!continuity)return endControl('未获操控权限，请重新选择窗口');
      if(m.claim_id===undefined)retryProof('rejected');
      else if(focusPause(m.error))deferInput(m.error);
      else if(['minimized','hidden','destroyed','display_changed','window_too_large'].includes(m.error)){
        invalidateInput();targetNotice(m.error);
      }
      else if(['view_only','read_only'].includes(m.error))deferInput('read_only');
      else retryProof(m.error==='stale_frame'?'stale_frame':m.error==='disconnected'?'send_failed':'rejected');
      return;
    }
    if(['ack','rejected','obscured'].includes(m.type)&&receipts.has(m.seq)){
      const p=receipts.get(m.seq);
      if(p.input&&m.type==='ack'&&m.leaseId!==lease)return;
      if(m.type!=='ack'||p.token===m.gestureId)settle(m.seq,m.type==='ack');
    }
    if(m.type==='rejected'){
      if(m.error==='move_skipped'&&lease&&m.leaseId===lease&&m.windowId===active&&m.epoch===frame?.epoch)return;
      if(m.error==='display_target_blocked'&&lease&&m.leaseId===lease&&m.windowId===active&&m.epoch===frame?.epoch)
        note('此位置暂时无法操作');
      if(m.error==='display_panel_blocked'&&lease&&m.leaseId===lease&&m.windowId===active&&m.epoch===frame?.epoch)
        note('此操作需在电脑上完成');
      if(m.error==='cleanup_pending'){
        retireInput('binding','cleanup_pending');
        inputReason='cleanup_pending';note('电脑正在释放按键，请稍候');
      }
      view.cancel();
    }
    if(continuity&&m.type==='released'&&!m.left){
      if(lease&&m.leaseId===lease)invalidateInput();
      return;
    }
    if(m.state&&m.windowId===active){
      // An old rejection cannot claim the new stream's revision.
      if(m.type==='rejected'&&m.state==='VIEWING'&&
         (m.epoch!==(frame?.epoch??attempt?.epoch??target?.epoch)||m.generation<control?.generation))return;
      if(m.targetId){
        if(!(m.revision<control?.revision))authority(m);
        if(m.type==='acquired'&&control?.state==='CONTROLLING'&&control.generation===m.generation&&
           !masked&&rendered?.targetId===m.targetId&&frame?.epoch===m.epoch&&requested&&!lease)
          setLease(m.leaseId,m);
        if(m.type==='acquired')correct(m);
        return;
      }
      if(m.type==='acquired'&&m.generation===control?.generation&&control?.state==='CONTROLLING'
         &&m.epoch===frame?.epoch&&!lease)setLease(m.leaseId,m);
      if(m.revision<control?.revision)return;
      authority(m);
    }
    if(m.type==='list'){
      // The control handshake announces an unrequested list. It cannot
      // complete a refresh or replace a concrete result after a timeout.
      if(page.hidden||m.note==='unknown')return;
      if(!Array.isArray(m.windows))return finishList(reasons.error);
      if(m.mediaSessions===true)versioned=true;
      activateSelection=versioned&&m.activateSelection===true;
      if(m.continuity==='v1')continuity=true;
      const negotiated=versioned&&continuity&&m.authority==='scene-v1';
      if(sceneProtocol&&!negotiated)invalidateInput();
      sceneProtocol=negotiated;
      if(versioned&&active&&['hidden','minimized'].includes(targetState)&&!frames&&m.windows.some(w=>w.id===active)){targetNotice('');driveMedia()}
      if(!versioned&&active&&!m.windows.some(w=>w.id===active)){catalog.clear();leave()}
      choices=m.windows;
      if(m.ratioV1&&writable&&m.supported){
        if(!ratioV1&&m.ratioRevision===undefined)queueMicrotask(requestList);
        ratioV1=true;
        readRatio(choices.find(w=>w.id===active),m);
      }
      const seen=new Set(choices.map(w=>w.id));
      const names=new Set(choices.filter(w=>w.kind!=='display').map(w=>w.app?.trim().toLowerCase()).filter(Boolean));
      trayApps=writable&&m.supported&&!m.stopped&&Array.isArray(m.trayApps)?m.trayApps.flatMap(row=>{
        if(!row||typeof row.id!=='string'||!row.id.trim()||seen.has(row.id))return [];
        const label=[row.label,row.name].find(text=>typeof text==='string'&&text.trim())?.trim();
        if(!label||names.has(label.toLowerCase()))return [];
        names.add(label.toLowerCase());seen.add(row.id);
        return [{id:row.id,label,app:label,kind:'tray',iconDataUrl:row.iconDataUrl,artId:row.artId,artSource:row.artSource,artRevision:row.artRevision}];
      }):[];
      if(m.note==='locked'){
        if(versioned)protectMedia();
        else {if(active)leave(true);targetNotice('protected')}
      }
      else if(!hostLocked&&!targetBlocked&&targetState==='protected')targetNotice('');
      refreshArtwork(m);
      if(active&&(!writable||m.note==='readonly'||m.supported===false))
        return endControl(reasons.readonly);
      if(m.stopped||!m.supported||['readonly','stopped','locked','busy','error'].includes(m.note))stopRecovery();
      if(recoverTarget){
        const id=recoverTarget;recoverTarget='';
        if(!selected&&!active&&!document.hidden&&!suspended&&choices.some(w=>w.id===id&&w.control!==false)){
          selected=id;open();
        }else stopRecovery();
      }
      if(!versioned&&!choices.some(w=>w.id===selected))selected='';
      updateCatalog();
      finishList(!(choices.length||trayApps.length)?(Object.hasOwn(reasons,m.note)?reasons[m.note]:reasons.empty):m.stopped?reasons.stopped:m.supported
        ?m.truncated?'列表过长，仅显示部分内容':'请选择窗口'
        :reasons.console_only);
      if(!lease)setLease(null);
      finishTrayWakeFromList();
    }
    if(m.type==='released'&&!m.left){catalog.clear();setLease(null)}
    if(m.type==='released'&&m.left){leaving=false;closing?.close();open()}
    if(!target&&!lease&&m.type==='acquired'&&active&&(!m.windowId||m.windowId===active)&&(!m.epoch||m.epoch===frame?.epoch))setLease(m.leaseId,m);
    if(m.cursor)correct(m);
    if(m.type==='obscured')note('此处被其他窗口遮挡，请移动光标');
  }};
  return api;
}
