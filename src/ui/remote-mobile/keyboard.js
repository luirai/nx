import {icon} from './icons.js?v=__NXV__';
import {button} from './control.js?v=__NXV__';
// The mobile relay serves a pinned Vosk worker and a Chinese model. The worker
// receives mono PCM via postMessage; neither audio nor partial text leaves the page.
const speechRoot='/assets/speech/cn-022-v1/';
const audioEngine=()=>window.AudioContext||window.webkitAudioContext;
let decoder,idleTimeout,nextRecognizer=0;

function releaseDecoder(){
  clearTimeout(idleTimeout);
  decoder?.worker.terminate();
  decoder=null;
}
addEventListener('pagehide',releaseDecoder);

function acquireDecoder(owner){
  clearTimeout(idleTimeout);
  if(!decoder){
    const worker=new Worker(speechRoot+'recognizer-v2.js');
    const engine=decoder={worker,ready:false};
    const failed=()=>{
      if(decoder!==engine)return;
      const client=engine.client;
      releaseDecoder();
      client?.fail('speech-model');
    };
    worker.onerror=worker.onmessageerror=failed;
    worker.onmessage=({data})=>{
      if(decoder!==engine||!data)return;
      const client=engine.client;
      if(data.recognizerId!=null&&data.recognizerId!==client?.id)return;
      if(data.event==='error')return failed();
      if(data.event==='progress'){
        engine.progress=data.progress;
        client?.onprogress?.();
        return;
      }
      if(data.event==='load'){
        if(!data.result)return failed();
        engine.ready=true;
        client?.decode();
        client?.onprogress?.();
      }else client?.receive(data);
    };
    worker.postMessage({action:'load',modelUrl:speechRoot+'model.tar.gz'});
  }
  decoder.client=owner;
  return decoder;
}

class LocalSpeech {
  onstart=null;
  constructor(){
    this.id=++nextRecognizer;
    this.samples=[];
    this.words='';
  }
  async start(){
    let stream;
    try{
      const Engine=audioEngine();
      try{this.context=new Engine({sampleRate:16000})}catch{this.context=new Engine()}
      const resumed=this.context.resume();
      resumed.catch(()=>{});
      stream=await navigator.mediaDevices.getUserMedia({
        audio:{channelCount:1,echoCancellation:true,noiseSuppression:true,autoGainControl:true},
        video:false
      });
      if(this.closed){stream.getTracks().forEach(t=>t.stop());return}
      this.stream=stream;
      const ctx=this.context;
      await resumed;
      if(this.closed)return;
      this.source=ctx.createMediaStreamSource(stream);
      // Use the input device's actual rate. Vosk resamples internally.
      this.rate=ctx.sampleRate;
      this.capture=ctx.createScriptProcessor(4096,1,1);
      this.capture.onaudioprocess=e=>{
        if(this.closed||this.stopped)return;
        const data=e.inputBuffer.getChannelData(0).map(v=>Math.max(-32768,Math.min(32767,v*32768)));
        if(this.created)this.chunk(data);
        else this.samples.push(data);
        // Leave the output buffer silent. Never play the microphone back.
      };
      this.source.connect(this.capture);
      this.capture.connect(ctx.destination);
      stream.getAudioTracks()[0].onended=()=>this.fail('audio-capture');
      this.engine=acquireDecoder(this);
      this.onstart?.();
      if(this.engine.ready)this.decode();
    }catch(error){
      if(this.closed)return;
      this.fail(error.name==='NotAllowedError'?'mic-blocked':stream?'speech-model':'audio-capture');
    }
  }
  post(action,extra={},transfer=[]){
    this.engine.worker.postMessage({action,recognizerId:this.id,sampleRate:this.rate,...extra},transfer);
  }
  chunk(data){this.post('audioChunk',{data},[data.buffer])}
  decode(){
    if(this.closed||this.created)return;
    this.created=true;
    this.post('create');
    this.samples.forEach(data=>this.chunk(data));
    this.samples.length=0;
    if(this.stopped)this.post('remove');
  }
  receive({event,result}){
    if(this.closed||!['result','finalresult'].includes(event))return;
    this.words+=(result?.text||'').replace(/\s+(?=[\u3400-\u9fff])/g,'');
    if(event==='finalresult'){
      const text=this.words.trim();
      this.cleanup();
      if(text)this.onresult?.({results:[Object.assign([{transcript:text}],{isFinal:true})]});
      this.onend?.();
    }
  }
  stopCapture(){
    this.stream?.getTracks().forEach(track=>{track.onended=null;track.stop()});
    if(this.capture)this.capture.onaudioprocess=null;
    this.source?.disconnect();
    this.capture?.disconnect();
    this.context?.close().catch(()=>{});
    this.stream=this.context=this.capture=this.source=null;
  }
  stop(){
    if(this.closed||this.stopped)return;
    if(!this.stream||!this.engine)return this.fail('mic-pending');
    this.stopped=true;
    this.stopCapture();
    if(this.created)this.post('remove');
  }
  cleanup(){
    this.closed=true;
    this.stopCapture();
    this.samples.length=0;
    if(decoder?.client===this){
      decoder.client=null;
      idleTimeout=setTimeout(releaseDecoder,120000);
    }
  }
  abort(){
    if(this.closed)return;
    if(this.created&&!this.stopped)this.post('remove');
    this.cleanup();
  }
  fail(error){
    if(this.closed)return;
    this.abort();
    this.onerror?.({error});
  }
}

function speechAPI(){
  if(!window.isSecureContext)return;
  const builtin=window.SpeechRecognition||window.webkitSpeechRecognition;
  if(location.pathname.startsWith('/h/')||!builtin){
    if(navigator.mediaDevices?.getUserMedia&&audioEngine()&&window.Worker&&window.WebAssembly)return LocalSpeech;
    return;
  }
  return builtin;
}

export function keyboard(send,can,note){
  const $=id=>document.getElementById(id);
  const talk=$('talkBar'),hold=$('talkHold'),review=$('talkReview');
  const draft=$('talkDraft'),discard=$('talkDiscard'),submit=$('talkSend');
  const holdDelay=260;
  hold.style.setProperty('--talk-hold-delay',holdDelay+'ms');
  const history=[];
  let mic,gesture,dictated=false,editing=false,sending=false;
  const ready=()=>available()&&!uncertain&&!!draftSession&&!!draftTarget;
  function remember(text,voice){
    history.unshift({text,time:Date.now(),voice});
    if(history.length>20)history.pop();
  }
  function talkState(){
    if(gesture?.cancel)return 'cancel';
    if(mic?.ended)return 'ended';
    if(mic?.stopping)return 'finishing';
    if(mic)return mic.starting?'starting':'listening';
    if(!review.hidden)return 'review';
    return gesture&&ready()&&speechAPI()?'pressing':'idle';
  }
  function syncTalk(){
    const state=talkState(),active=state==='listening';
    talk.dataset.state=state;
    const loading=state==='finishing'&&mic?.api instanceof LocalSpeech;
    hold.disabled=!ready()||sending||(state==='finishing'&&!loading);
    const progress=decoder?.progress;
    const preparing=progress==null?'加载语音 · 46 MB':progress===100?'准备识别':'加载语音 '+progress+'%';
    hold.hidden=!review.hidden;
    hold.querySelector('span').textContent={
      cancel:'松开取消',starting:'正在启动…',finishing:loading&&!mic.api.created?preparing+' · 取消':'正在识别…',
      ended:mic?.text.trim()?'松开查看草稿':'松开输入文字',
      listening:gesture?'松开结束 · 上滑取消':'正在聆听'
    }[state]||'按住说话';
    hold.setAttribute('aria-pressed',String(active));
    if(loading)hold.setAttribute('aria-label',hold.querySelector('span').textContent+'，点按取消');
    else hold.removeAttribute('aria-label');
    draft.readOnly=discard.disabled=sending;
    submit.disabled=review.hidden||!ready()||sending||editing||(!draft.value.trim()&&!attachments.length);
  }
  // Attachments are per-window, local draft state. The host resolves the actual
  // filename after collision handling. Never derive a path from a phone filename.
  const tray=$('attachments');
  let attachments=[];
  function renderAttachments(){
    tray.replaceChildren();
    tray.hidden=!attachments.length;
    for(const item of attachments){
      const row=document.createElement('div');
      row.className='attachment';
      const name=document.createElement('span');
      name.textContent=item.name;
      name.title=item.name;
      const remove=document.createElement('button');
      remove.type='button';
      remove.setAttribute('aria-label','移除附件 '+item.name);
      remove.append(icon('close'));
      remove.onclick=()=>{
        if(sending||submitting)return;
        attachments=attachments.filter(a=>a!==item);
        renderAttachments();
        syncField();
      };
      row.append(item.preview||icon('file'),name,remove);
      tray.append(row);
    }
  }
  function attachmentBatch(){
    if(!ready())return;
    const target=draftTarget,session=draftSession,list=attachments;
    return ({name,reference,file})=>{
      if(!ready()||session!==draftSession||target!==draftTarget||attachments!==list||
          submitting||sending||list.length>=10||!reference||list.some(a=>a.reference===reference))return false;
      const item={name,reference};
      list.push(item);
      renderAttachments();
      syncField();
      if(file.size<=6*1024*1024&&/^image\/(jpeg|png|webp)$/.test(file.type)&&window.createImageBitmap){
        createImageBitmap(file,{resizeWidth:88,resizeQuality:'medium'}).then(bitmap=>{
          const canvas=document.createElement('canvas');
          canvas.width=canvas.height=80;
          const side=Math.min(bitmap.width,bitmap.height);
          canvas.getContext('2d')?.drawImage(bitmap,(bitmap.width-side)/2,(bitmap.height-side)/2,side,side,0,0,80,80);
          bitmap.close();
          item.preview=canvas;
          if(list===attachments&&list.includes(item))renderAttachments();
        }).catch(()=>{});
      }
      return true;
    };
  }
  // Each path is one ordinary, checked text input. Await the host receipt
  // before advancing, and retain every unacknowledged item on interruption.
  function submitDraft(value,voice){
    if(submitting||sending||!ready()||(!value&&!attachments.length))return;
    if(flight||pending.length)return note('请等待上一条输入确认');
    const queue=attachments.map(item=>({item,text:'"'+item.reference+'" '}));
    if(value)queue.push({text:value});
    if(queue.some(part=>!validText(part.text)))return note('文字和每个文件路径需为单行，最长 256 字');
    const target=draftTarget,session=draftSession;
    if(voice)sending=true;else submitting=true;
    const stop=()=>{sending=submitting=false;syncField()};
    function next(){
      if(target!==draftTarget||session!==draftSession||!(voice?sending:submitting))return;
      const part=queue.shift();
      if(!part){
        if(value)remember(value,voice&&dictated);
        if(voice)clearTalk();
        else if(!composing&&field.value===value){field.value='';fitField()}
        stop();
        return;
      }
      if(!input('text',part.text,voice,()=>{
        if(target!==draftTarget||session!==draftSession)return;
        if(part.item){
          attachments=attachments.filter(item=>item!==part.item);
          renderAttachments();
        }
        next();
      }))stop();
    }
    syncField();
    next();
  }
  function abortMic(){
    const old=mic;
    mic=null;
    if(!old)return;
    clearTimeout(old.timer);
    try{old.api?.abort()}catch{}
  }
  function cancelVoice(){
    clearTimeout(gesture?.timer);
    gesture=null;
    abortMic();
    syncTalk();
  }
  function clearTalk(){
    draft.blur();
    draft.value='';
    review.hidden=true;
    sending=editing=dictated=false;
    syncTalk();
  }
  function canDraft(){
    if(!ready()||sending)return false;
    if(composing||field.value){note('请先输入或清空文字');return false}
    return true;
  }
  function editTalk(text='',speech=false){
    if(!canDraft())return false;
    if(!review.hidden&&draft.value&&draft.value!==text){
      note('请先处理当前草稿');
      return false;
    }
    toggle(false);
    draft.value=text;
    dictated=speech;
    review.hidden=false;
    syncTalk();
    if(!speech)draft.focus({preventScroll:true});
    return true;
  }
  // Speech never enters the remote input queue. Wait for both release and
  // recognition completion, then detach the recognizer before editing.
  function finishVoice(current,error){
    if(mic!==current)return;
    current.ended=true;
    current.error=error;
    clearTimeout(current.timer);
    if(gesture)return syncTalk();
    mic=null;
    if(!ready())return syncTalk();
    const text=current.text.trim();
    if(!text||error)note(error||'未听到语音，请重试');
    if(!editTalk(text,!!text))syncTalk();
  }
  function waitForVoice(current){
    // Allow slow first-use downloads as long as they make progress.
    clearTimeout(current.timer);
    current.timer=setTimeout(()=>{
      if(mic!==current)return;
      finishVoice(current,'语音识别超时，请重试');
      try{current.api.abort()}catch{}
    },current.api instanceof LocalSpeech?(current.api.created?30000:210000):4200);
  }
  function stopVoice(){
    const current=mic;
    if(!current)return;
    if(current.ended)return finishVoice(current,current.error);
    if(current.stopping)return;
    current.stopping=true;
    syncTalk();
    waitForVoice(current);
    try{current.api.stop()}catch{cancelVoice();editTalk();note('语音中断，请直接输入文字')}
  }
  function dictate(){
    if(!gesture||!canDraft()||!review.hidden||mic)return;
    const current=mic={text:'',committed:0};
    const SR=speechAPI();
    if(!SR)return finishVoice(current,window.isSecureContext?'此浏览器暂不支持语音，请用输入法听写':'请在 HTTPS 页面使用麦克风');
    try{
      const api=current.api=new SR();
      api.lang='zh-CN';
      if(api instanceof LocalSpeech)api.onprogress=()=>{
        if(mic!==current||!current.stopping)return;
        waitForVoice(current);
        syncTalk();
      };
      api.interimResults=false;
      api.continuous=!(api instanceof LocalSpeech);
      // A permission prompt may keep the recognizer pending after the hold.
      if('onstart' in api){
        current.starting=true;
        api.onstart=()=>{
          if(mic!==current||current.ended||current.stopping)return;
          if(!ready())return cancelVoice();
          current.starting=false;
          syncTalk();
        };
      }
      api.onresult=e=>{
        if(mic!==current||current.ended)return;
        if(!ready())return cancelVoice();
        while(current.committed<e.results.length&&e.results[current.committed].isFinal){
          current.text+=e.results[current.committed++][0].transcript;
        }
      };
      api.onerror=e=>{
        if(mic!==current||current.ended)return;
        finishVoice(current,globalThis.NXNotifications.failure(e.error,'语音中断，请重试'));
      };
      api.onend=()=>{if(!current.ended)finishVoice(current)};
      current.timer=setTimeout(()=>{if(mic===current)stopVoice()},60000);
      syncTalk();
      api.start();
    }catch{finishVoice(current,'无法启动语音，请直接输入文字')}
  }
  hold.oncontextmenu=e=>e.preventDefault();
  hold.onpointerdown=e=>{
    if(e.isPrimary&&e.button===0&&mic?.stopping&&mic.api instanceof LocalSpeech){
      e.preventDefault();
      cancelVoice();
      if(decoder&&!decoder.ready)releaseDecoder();
      return;
    }
    if(!e.isPrimary||e.button!==0||gesture||mic||!canDraft())return;
    e.preventDefault();
    hold.setPointerCapture(e.pointerId);
    const token=gesture={id:e.pointerId,y:e.clientY};
    syncTalk();
    token.timer=setTimeout(()=>{
      if(gesture!==token||token.cancel)return;
      dictate();
      if(!mic&&gesture===token)cancelVoice();
    },holdDelay);
  };
  function checkSlide(e){
    if(gesture?.id!==e.pointerId||gesture.cancel||gesture.y-e.clientY<48)return;
    gesture.cancel=true;
    clearTimeout(gesture.timer);
    abortMic();
    syncTalk();
  }
  hold.onpointermove=checkSlide;
  hold.onpointerup=e=>{
    if(gesture?.id!==e.pointerId)return;
    checkSlide(e);
    const token=gesture;
    clearTimeout(token.timer);
    gesture=null;
    if(token.cancel||!ready())return cancelVoice();
    if(mic)stopVoice();
    else if(!editTalk())syncTalk();
  };
  hold.onpointercancel=hold.onlostpointercapture=e=>{if(gesture?.id===e.pointerId)cancelVoice()};
  hold.onclick=e=>{
    if(e.detail||gesture||!review.hidden)return;
    if(mic?.stopping&&mic.api instanceof LocalSpeech){cancelVoice();return}
    if(!mic)editTalk();
  };
  draft.oncompositionstart=()=>{editing=true;syncTalk()};
  draft.oncompositionend=()=>{editing=false;syncTalk()};
  draft.oninput=syncTalk;
  draft.onkeydown=e=>{
    if(e.isComposing||editing)return;
    if(e.key==='Enter')e.preventDefault();
    if(e.key==='Escape'&&!sending)clearTalk();
  };
  discard.onclick=()=>{if(!sending)clearTalk()};
  submit.onpointerdown=e=>e.preventDefault();
  submit.onclick=()=>{
    if(submit.disabled||review.hidden||editing||!canDraft())return;
    submitDraft(draft.value,true);
  };
  // Composition and drafts stay on the phone until explicitly submitted.
  const sheet=$('kbdSheet');
  let press,holdGuard,blocked=false,revision=0;
  const available=()=>can()&&!document.hidden&&navigator.onLine!==false;
  const enabled=()=>available()&&!uncertain&&!sheet.inert;
  // This local guard never grants control or sends a pointer command.
  let uncertain=false,confirmButton;
  const pending=[];
  let flight;
  function pump(){
    if(flight||!pending.length)return;
    const item=flight=pending.shift();
    if(!available()||performance.now()-item.at>1500)return failed();
    if(!send(item.kind,item.value,{receipt(ok){
      if(flight!==item)return;
      if(!ok||!available())return failed();
      flight=null;
      item.accepted?.();
      if(item.kind==='text'&&item.value==='继续')note(continued);
      pump();
    }}))failed();
  }
  function failed(){
    // Dropping the overflowing key alone would let the tail start another command.
    interrupt();
  }
  const validText=value=>value&&!/(?![ \u200d])[\p{C}\p{Z}]/u.test(value)&&Array.from(value).length<=256;
  function input(kind,value,shortcut=false,accepted){
    if(uncertain||!(shortcut?available():enabled()))return false;
    if(shortcut&&(composing||field.value)){note('请先输入或清空文字');return false}
    if(kind==='text'&&!validText(value)){
      note('仅支持单行文字，每次最多 256 字');return false;
    }
    if(pending.length>=32){failed();return false}
    pending.push({kind,value,accepted,at:performance.now()});
    pump();
    return true;
  }
  function runShortcut(item,e){
    if(!available()||uncertain||blocked&&e.detail&&e.target.closest('#keys'))return;
    cancelVoice();
    return input(item.kind==='keys'?'key':'text',item.value,true);
  }
  async function paste(){
    if(!ready())return;
    if(composing||field.value)return note('请先输入或清空文字');
    const token=revision;
    try{
      const text=await navigator.clipboard.readText();
      if(token===revision&&ready()&&text)input('text',text,true);
    }catch{if(token===revision&&ready())note('当前浏览器无法读取剪贴板')}
  }
  function stopLocal(){
    if(press)blocked=true;
    revision++;clearTimeout(holdGuard);press=null;
    cancelVoice();
  }
  const field=$('systemText'),commit=$('commitText');
  let composing=false,draftTarget='',draftSession='',submitting=false;
  const drafts=new Map();
  function targetDraft(target,session=draftSession){
    if(target===draftTarget&&session===draftSession)return;
    cancelVoice();
    clearTalk();
    if(session!==draftSession){drafts.clear();history.length=0}
    else if(draftTarget){
      if(drafts.size>=16)drafts.delete(drafts.keys().next().value);
      drafts.set(draftTarget,{value:field.value,attachments});
    }
    draftSession=session;
    draftTarget=target;
    field.blur();
    composing=false;
    submitting=false;
    const saved=drafts.get(target);
    field.value=saved?.value||'';
    attachments=saved?.attachments||[];
    renderAttachments();
    fitField();
    syncField();
  }
  function syncField(){
    commit.disabled=submitting||composing||(!field.value&&!attachments.length)||!enabled();
    for(const remove of tray.querySelectorAll('button'))remove.disabled=submitting||sending;
    syncTalk();
  }
  field.addEventListener('compositionstart',()=>{composing=true;syncField()});
  field.addEventListener('compositionend',()=>{composing=false;syncField()});
  function fitField(){
    if(sheet.inert)return;
    field.style.height='auto';
    field.style.height=Math.min(92,field.scrollHeight)+'px';
  }
  field.oninput=()=>{fitField();syncField()};
  field.onkeydown=e=>{
    if(composing||e.isComposing||e.keyCode===229)return;
    if(e.key==='Enter'){e.preventDefault();field.blur()}
    if(e.key==='Escape'){e.preventDefault();toggle(false)}
  };
  // Only explicit confirmation sends a complete phrase. IME Enter
  // selects a candidate locally and never presses Enter on the PC.
  commit.onpointerdown=e=>e.preventDefault();
  commit.onclick=()=>{
    if(submitting||composing||!enabled())return;
    submitDraft(field.value,false);
  };
  function interrupt(){
    draft.blur();editing=sending=false;
    field.blur();composing=false;submitting=false;syncField();
    stopLocal();
    const interrupted=flight||pending.length;
    if(interrupted){
      pending.length=0;flight=null;
      uncertain=true;syncField();
    }
    refreshGuard();
  }
  const continued='已输入「继续」，未提交。可点 Enter 提交';
  function refreshGuard(){
    syncField();
    confirmButton?.remove();
    confirmButton=null;
    if(!uncertain||!available())return;
    const local=confirmButton=button('current','输入中断 · 核对后恢复',e=>{
      if(local!==confirmButton||!available()||flight||pending.length||blocked&&e.detail)return;
      uncertain=false;
      clearWarning();syncField();
      refreshGuard();
    });
    local.id='resumeInput';
    // The Fn rail lives inside the inert keyboard when collapsed.
    // Recovery must remain operable even while direct input is suspended.
    talk.before(local);
  }
  function clearWarning(){
    const toast=$('notice');
    if(toast.textContent===continued)toast.textContent='';
  }
  function clear(){
    interrupt();
    clearTalk();
    clearWarning();
  }
  addEventListener('online',refreshGuard);
  addEventListener('focus',refreshGuard);
  function toggle(open,focus=true){
    stopLocal();
    if(open&&!review.hidden){
      if(sending||draft.value){
        note(sending?'正在等待电脑确认':'请先输入或清除草稿');
        if(!sending)draft.focus({preventScroll:true});
        return;
      }
      clearTalk();
    }
    // Keep the same guarded keyboard control when the layout changes.
    const key=$('keyboard'),dock=open?$('systemBar'):talk;
    if(key.parentElement!==dock)dock.append(key);
    key.setAttribute('aria-label',open?'收起键盘':'键盘');
    const container=open?sheet:talk;
    if(tray.parentElement!==container)container.prepend(tray);
    sheet.inert=!open;
    syncField();
    if(!open){
      field.blur();
      composing=false;
      $('quickBar').hidden=true;
      $('fnKey').setAttribute('aria-expanded','false');
    }else if(enabled()){
      fitField();
      if(focus)field.focus({preventScroll:true});
    }
    $('keyboard').setAttribute('aria-expanded',String(open));
    $('keyboard').classList.toggle('active',open);
  }
  $('fnKey').onpointerdown=e=>e.preventDefault();
  document.addEventListener('pointerdown',e=>{
    if(gesture&&gesture.id!==e.pointerId){
      cancelVoice();e.preventDefault();e.stopPropagation();return;
    }
    if(e.target===field)return;
    if(press&&press.id!==e.pointerId){
      blocked=true;interrupt();e.preventDefault();e.stopPropagation();return;
    }
    if(talk.contains(e.target))return;
    const shortcut=e.target.closest('#keys button,#resumeInput');
    if(e.target.closest('#shortcutSheet,[data-open]'))return;
    if(!sheet.contains(e.target)&&!shortcut){
      if(e.target.closest('#keyboard,#floatKeys,#keys'))return;
      interrupt();
      return;
    }
    blocked=!e.isPrimary||!(shortcut?available():enabled());
    if(blocked)return;
    revision++;
    cancelVoice();
    const token=press={id:e.pointerId,x:e.clientX,y:e.clientY};
    holdGuard=setTimeout(()=>{if(press===token)blocked=true},550);
  },true);
  sheet.onpointermove=e=>{
    if(press?.id===e.pointerId&&Math.hypot(e.clientX-press.x,e.clientY-press.y)>16){
      blocked=true;clearTimeout(holdGuard);press=null;
    }
  };
  for(const name of ['pointerup','pointercancel','lostpointercapture']){
    document.addEventListener(name,e=>{
      if(press?.id!==e.pointerId)return;
      if(name!=='pointerup')blocked=true;
      clearTimeout(holdGuard);press=null;
    },true);
  }
  sheet.oncontextmenu=e=>{if(e.target!==field)e.preventDefault()};
  sheet.addEventListener('click',e=>{
    if(e.target===field)return;
    if(!enabled()||blocked&&e.detail){e.stopImmediatePropagation();return}
    revision++;
    cancelVoice();
  },true);
  addEventListener('blur',interrupt);
  addEventListener('offline',interrupt);
  addEventListener('pagehide',clear);
  document.addEventListener('visibilitychange',()=>{if(document.hidden)interrupt();else refreshGuard()});
  return {cancelVoice,toggle,refreshGuard,clear,runShortcut,targetDraft,paste,attachmentBatch,
    editTalk,history:()=>history.map(entry=>({...entry})),clearHistory:()=>{history.length=0}};
}
