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
      this.analyser=ctx.createAnalyser();
      this.analyser.fftSize=1024;
      this.source.connect(this.analyser);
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
      if(this.engine.ready)this.decode();
      this.onstart?.();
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
    if(this.closed)return;
    const text=(result?.partial||result?.text||'').replace(/\s+(?=[\u3400-\u9fff])/g,'');
    if(event==='partialresult')return this.onpartial?.(this.words+text);
    if(event!=='result'&&event!=='finalresult')return;
    this.words+=text;
    if(event==='result')this.onpartial?.(this.words);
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
    this.analyser=null;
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

// Draw the voice meter only during a recording. The analyser shares the same
// stream as the recognizer. The native Speech API exposes sound events only.
function voiceMeter(canvas){
  const c=canvas.getContext('2d'),{min,max,sin,cos,exp,PI}=Math;
  const buffer=new Uint8Array(1024),reduced=matchMedia('(prefers-reduced-motion: reduce)');
  let source,frame,width,height,ink,cancelling,volume=0,last=0;
  function draw(now){
    frame=0;
    if(!source||document.hidden)return;
    frame=requestAnimationFrame(draw);
    if(now-last<(reduced.matches?120:30))return;
    last=now;
    const w=canvas.clientWidth,h=canvas.clientHeight;
    if(!w||!h)return;
    if(w!==width||h!==height){
      const scale=min(3,max(2,devicePixelRatio||1));
      canvas.width=(width=w)*scale;
      canvas.height=(height=h)*scale;
      c.setTransform(scale,0,0,scale,0,0);
      ink=c.createLinearGradient(0,0,w,0);
      for(const [at,color] of [[0,'#faf9f6'],[.315,'#faf9f6'],[.46,'#ff8654'],[.5,'#ff662e'],
        [.56,'#ff7e47'],[.69,'#faf9f6'],[1,'#faf9f6']])ink.addColorStop(at,color);
    }
    let energy=source.sound?1:0;
    const analyser=source.api?.analyser;
    if(analyser){
      analyser.getByteTimeDomainData(buffer);
      let sum=0;
      for(const v of buffer)sum+=(v-128)**2;
      energy=min(1,Math.sqrt(sum/buffer.length)/12);
    }
    if(source.ended||source.stopping)energy=0;
    volume+=(energy-volume)*(energy>volume ? .78 : .22);
    const t=reduced.matches?0:now/1000;
    const count=max(21,Math.round(w/8)*2+1),step=(w-3)/(count-1);
    const amplitude=min(20,h*.4)*Math.sqrt(volume);
    c.clearRect(0,0,w,h);
    c.strokeStyle=cancelling?'#ff684f':ink;
    c.lineWidth=min(1.55,step*.41);
    c.lineCap='round';
    c.beginPath();
    for(let i=0;i<count;i++){
      const pos=i/(count-1),column=1.5+step*i;
      const a=pos+.013*sin(t*2.6+pos*13);
      const envelope=.11+.54*exp(-(((a-.15)/.064)**2))+.39*exp(-(((a-.34)/.047)**2))
        +.99*exp(-(((a-.498)/.067)**2))+.41*exp(-(((a-.661)/.049)**2))+.49*exp(-(((a-.825)/.055)**2));
      const variation=.71+.19*sin(2.8*i-t*14)+.1*cos(i*1.48+t*8);
      const radius=.36+amplitude*min(1,envelope*variation*1.31)*sin(PI*pos)**.37*(cancelling ? .52 : 1);
      c.moveTo(column,h/2-radius);
      c.lineTo(column,h/2+radius);
    }
    c.stroke();
  }
  return (current,cancel)=>{
    source=current;
    cancelling=cancel;
    if(source){
      if(!frame)frame=requestAnimationFrame(draw);
    }else if(frame){
      cancelAnimationFrame(frame);
      frame=volume=0;
      c.clearRect(0,0,width,height);
    }
  };
}

export function keyboard(send,can,note){
  const $=id=>document.getElementById(id);
  const talk=$('talkBar'),hold=$('talkHold'),moreMic=$('editorMic'),voice=$('voiceSheet');
  const sheet=$('kbdSheet'),field=$('systemText'),commit=$('commitText');
  const meter=voiceMeter($('voiceWave')),holdDelay=165;
  hold.style.setProperty('--talk-hold-delay',holdDelay+'ms');
  const history=[];
  let mic,gesture,dictated=false;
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
    return gesture&&ready()&&speechAPI()?'pressing':'idle';
  }
  function syncTalk(){
    const state=talkState(),active=state==='listening';
    const progress=decoder?.progress;
    const preparing=progress==null?'加载语音 · 46 MB':progress===100?'准备识别':'加载语音 '+progress+'%';
    const loading=mic?.api instanceof LocalSpeech&&!mic.api.created&&!mic.starting&&!mic.ended;
    const hint={
      cancel:'松开取消',starting:'正在启动麦克风…',finishing:loading?'轻点 × 取消':'正在识别…',
      ended:mic?.text.trim()?'松开查看草稿':'松开输入文字',
      listening:gesture?'上滑取消':'轻点麦克风结束'
    }[state];
    talk.dataset.state=state;
    hold.disabled=moreMic.disabled=!ready()||submitting||composing;
    hold.querySelector('span').textContent=hint||'按住说话';
    hold.setAttribute('aria-pressed',String(active));
    moreMic.setAttribute('aria-pressed',String(active));
    document.body.classList.toggle('voice-active',!!mic);
    voice.inert=!mic;
    voice.classList.toggle('cancelling',state==='cancel');
    $('voiceStatus').hidden=!loading;
    $('voiceStatus').textContent=loading?preparing:'';
    $('voiceInstruction').textContent=hint||'';
    $('voiceFinish').disabled=!!mic?.stopping;
    $('voiceAbort').style.visibility=gesture?'hidden':'';
    $('resumeDraft').hidden=!sheet.inert||(!field.value&&!attachments.length)||!ready();
    if(!mic)$('spoken').textContent='';
    meter(mic,state==='cancel');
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
        if(submitting)return;
        attachments=attachments.filter(a=>a!==item);
        renderAttachments();
        syncField();
      };
      const thumb=document.createElement('div');
      thumb.className='thumb';
      thumb.title=item.name;
      if(item.preview){
        thumb.append(item.preview);
        name.className='sr-only';
      }else thumb.append(icon('file'));
      thumb.append(name);
      row.append(thumb,remove);
      tray.append(row);
    }
  }
  function attachmentBatch(){
    if(!ready())return;
    const target=draftTarget,session=draftSession,list=attachments;
    return ({name,reference,file})=>{
      if(!ready()||session!==draftSession||target!==draftTarget||attachments!==list||
          submitting||list.length>=10||!reference||list.some(a=>a.reference===reference))return false;
      const item={name,reference};
      list.push(item);
      renderAttachments();
      syncField();
      if(file.size<=6*1024*1024&&/^image\/(jpeg|png|webp)$/.test(file.type)&&window.createImageBitmap){
        createImageBitmap(file,{resizeWidth:164,resizeQuality:'medium'}).then(bitmap=>{
          const canvas=document.createElement('canvas');
          canvas.width=164;
          canvas.height=120;
          const scale=Math.max(canvas.width/bitmap.width,canvas.height/bitmap.height);
          const w=canvas.width/scale,h=canvas.height/scale;
          canvas.getContext('2d')?.drawImage(bitmap,(bitmap.width-w)/2,(bitmap.height-h)/2,w,h,0,0,canvas.width,canvas.height);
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
  function submitDraft(value){
    if(submitting||mic||!ready()||(!value&&!attachments.length))return;
    // A confirmed text draft may follow a shortcut on the same ordered
    // channel. Keep multi-part file batches separate from queued commands.
    if(attachments.length&&(flight||pending.length))return note('请等待上一条输入确认');
    const queue=attachments.map(item=>({item,text:'"'+item.reference+'" '}));
    if(value)queue.push({text:value});
    if(queue.some(part=>!validText(part.text)))return note('文字和每个文件路径需为单行，最长 256 字');
    const target=draftTarget,session=draftSession;
    const fromSpeech=dictated;
    submitting=true;
    const stop=()=>{submitting=false;syncField()};
    function next(){
      if(target!==draftTarget||session!==draftSession||!submitting)return;
      const part=queue.shift();
      if(!part){
        if(value)remember(value,fromSpeech);
        if(!composing&&field.value===value){
          field.value='';
          dictated=false;
          fitField();
          if(fromSpeech)toggle(false);
        }
        stop();
        return;
      }
      if(!input('text',part.text,false,()=>{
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
  function editTalk(text=''){
    if(!ready()||submitting||composing)return false;
    if(text&&field.value&&field.value!==text){note('请先处理当前草稿');return false}
    if(text)field.value=text;
    toggle(true);
    return true;
  }
  function updateTranscript(current,text){
    if(mic!==current||current.ended||current.partial===text)return;
    current.partial=text;
    $('spoken').textContent=text;
    const box=$('voiceTranscript');
    box.scrollTop=box.scrollHeight;
  }
  function reviewVoice(text,focus=false){
    if(text){
      field.value+=(field.value?' ':'')+text;
      dictated=true;
    }
    toggle(true,focus);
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
    reviewVoice(text,!text);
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
    if(!ready()||submitting||composing||mic)return;
    field.blur();
    const current=mic={text:'',committed:0};
    const SR=speechAPI();
    if(!SR)return finishVoice(current,window.isSecureContext?'此浏览器暂不支持语音，请用输入法听写':'请在 HTTPS 页面使用麦克风');
    try{
      const api=current.api=new SR();
      api.lang='zh-CN';
      if(api instanceof LocalSpeech){
        api.onprogress=()=>{
          if(mic!==current)return;
          if(current.stopping)waitForVoice(current);
          syncTalk();
        };
        api.onpartial=text=>updateTranscript(current,text);
      }else{
        api.onsoundstart=()=>{current.sound=true};
        api.onsoundend=()=>{current.sound=false};
      }
      api.interimResults=true;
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
        let live=current.text;
        for(let i=current.committed;i<e.results.length;i++)live+=e.results[i][0].transcript;
        updateTranscript(current,live);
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
  function connectMic(el){
    el.oncontextmenu=e=>e.preventDefault();
    el.onpointerdown=e=>{
      if(!e.isPrimary||e.button!==0||gesture||mic||el.disabled)return;
      e.preventDefault();
      el.setPointerCapture(e.pointerId);
      const token=gesture={id:e.pointerId,y:e.clientY};
      syncTalk();
      token.timer=setTimeout(()=>{
        if(gesture!==token||token.cancel)return;
        dictate();
        if(!mic&&gesture===token)cancelVoice();
      },holdDelay);
    };
    function checkSlide(e){
      if(gesture?.id!==e.pointerId)return;
      const cancel=gesture.y-e.clientY>(gesture.cancel?36:52);
      if(gesture.cancel===cancel)return;
      gesture.cancel=cancel;
      if(cancel&&!mic)clearTimeout(gesture.timer);
      syncTalk();
    }
    el.onpointermove=checkSlide;
    el.onpointerup=e=>{
      if(gesture?.id!==e.pointerId)return;
      checkSlide(e);
      const token=gesture;
      clearTimeout(token.timer);
      gesture=null;
      if(token.cancel||!ready())return cancelVoice();
      if(mic)stopVoice();
      else if(el===moreMic)dictate();
      else editTalk();
    };
    el.onpointercancel=el.onlostpointercapture=e=>{if(gesture?.id===e.pointerId)cancelVoice()};
    el.onclick=e=>{
      if(e.detail||gesture||mic)return;
      if(el===moreMic)dictate();
      else editTalk();
    };
  }
  connectMic(hold);
  connectMic(moreMic);
  $('resumeDraft').onclick=()=>editTalk();
  $('voiceAbort').onclick=cancelVoice;
  $('voiceFinish').onclick=stopVoice;
  $('voiceEdit').onclick=()=>{
    if(!mic||!ready())return;
    const text=(mic.partial||mic.text).trim();
    cancelVoice();
    reviewVoice(text,true);
  };
  document.addEventListener('keydown',e=>{
    if(mic&&e.key==='Escape'){e.preventDefault();cancelVoice()}
  });
  // Composition and drafts stay on the phone until explicitly submitted.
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
    if(shortcut&&(submitting||composing||field.value)){note('请先输入或清空文字');return false}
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
  let composing=false,draftTarget='',draftSession='',submitting=false;
  const drafts=new Map();
  function targetDraft(target,session=draftSession){
    if(target===draftTarget&&session===draftSession)return;
    cancelVoice();
    if(session!==draftSession){drafts.clear();history.length=0}
    else if(draftTarget){
      if(drafts.size>=16)drafts.delete(drafts.keys().next().value);
      drafts.set(draftTarget,{value:field.value,attachments,dictated});
    }
    draftSession=session;
    draftTarget=target;
    field.blur();
    composing=false;
    submitting=false;
    const saved=drafts.get(target);
    field.value=saved?.value||'';
    dictated=!!saved?.dictated;
    attachments=saved?.attachments||[];
    renderAttachments();
    fitField();
    syncField();
  }
  function syncField(){
    commit.disabled=submitting||composing||(!field.value&&!attachments.length)||!enabled();
    for(const remove of tray.querySelectorAll('button'))remove.disabled=submitting;
    syncTalk();
  }
  field.addEventListener('compositionstart',()=>{composing=true;syncField()});
  field.addEventListener('compositionend',()=>{composing=false;syncField()});
  function fitField(){
    if(sheet.inert)return;
    field.style.height='auto';
    field.style.height=Math.min(92,field.scrollHeight)+'px';
  }
  field.oninput=()=>{if(!field.value)dictated=false;fitField();syncField()};
  // Some IMEs emit a line break before compositionend. Keep the candidate
  // untouched while preventing that newline from entering a single-line draft.
  field.onbeforeinput=e=>{
    if(e.inputType==='insertLineBreak'||e.inputType==='insertParagraph')e.preventDefault();
  };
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
    submitDraft(field.value);
  };
  function interrupt(){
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
    clearWarning();
  }
  addEventListener('online',refreshGuard);
  addEventListener('focus',refreshGuard);
  function toggle(open,focus=true){
    stopLocal();
    // Keep the original controls (including callbacks and ARIA state) when
    // the dock expands. Opening the keyboard stays inside the user gesture.
    const key=$('keyboard'),clip=$('files');
    if(open===sheet.inert){
      if(open){
        $('systemBar').prepend(clip);
        commit.before(key);
      }else{
        talk.prepend(clip);
        talk.append(key);
      }
      key.replaceChildren(icon(open?'down':'keyboard'));
      key.setAttribute('aria-label',open?'收起草稿':'键盘');
    }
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
    if(talk.contains(e.target)||moreMic.contains(e.target)||voice.contains(e.target))return;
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
    // Folding the local editor is always safe, even while input is suspended.
    if(e.target===field||moreMic.contains(e.target)||$('keyboard').contains(e.target))return;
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
