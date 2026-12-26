import {button} from './control.js?v=__NXV__';
export function keyboard(send,can,note){
  const $=id=>document.getElementById(id);
  const talk=$('talkBar'),hold=$('talkHold'),review=$('talkReview');
  const draft=$('talkDraft'),discard=$('talkDiscard'),submit=$('talkSend');
  const holdDelay=260;
  hold.style.setProperty('--talk-hold-delay',holdDelay+'ms');
  const speechAPI=()=>window.isSecureContext&&(window.SpeechRecognition||window.webkitSpeechRecognition);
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
    hold.disabled=!ready()||sending||state==='finishing';
    hold.hidden=!review.hidden;
    hold.querySelector('span').textContent={
      cancel:'松开取消',starting:'正在启动…',finishing:'正在识别…',
      ended:mic?.text.trim()?'松开查看草稿':'松开输入文字',
      listening:gesture?'松开结束 · 上滑取消':'正在聆听'
    }[state]||'按住说话';
    hold.setAttribute('aria-pressed',String(active));
    draft.readOnly=discard.disabled=sending;
    submit.disabled=review.hidden||!ready()||sending||editing||!draft.value.trim();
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
    if(!text||error)note(error||'未听到语音，可直接输入文字');
    if(!editTalk(text,!!text))syncTalk();
  }
  function stopVoice(){
    const current=mic;
    if(!current)return;
    if(current.ended)return finishVoice(current,current.error);
    if(current.stopping)return;
    current.stopping=true;
    syncTalk();
    // Some engines never call onend after stop(). Keep final text only.
    clearTimeout(current.timer);
    current.timer=setTimeout(()=>{
      if(mic!==current)return;
      finishVoice(current);
      try{current.api.abort()}catch{}
    },1800);
    try{current.api.stop()}catch{cancelVoice();editTalk();note('语音中断，请直接输入文字')}
  }
  function dictate(){
    if(!gesture||!canDraft()||!review.hidden||mic)return;
    const current=mic={text:'',committed:0};
    const SR=speechAPI();
    if(!SR)return finishVoice(current,'当前浏览器不支持语音，请直接输入文字');
    try{
      const api=current.api=new SR();
      api.lang='zh-CN';
      api.interimResults=false;
      api.continuous=true;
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
        finishVoice(current,globalThis.NXNotifications.failure(e.error,'语音中断')+'，可直接输入文字');
      };
      api.onend=()=>{if(!current.ended)finishVoice(current)};
      current.timer=setTimeout(()=>{if(mic===current)stopVoice()},60000);
      syncTalk();
      api.start();
    }catch{finishVoice(current,'无法启动语音，请直接输入文字')}
  }
  hold.oncontextmenu=e=>e.preventDefault();
  hold.onpointerdown=e=>{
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
  hold.onclick=e=>{if(!e.detail&&!gesture&&!mic&&review.hidden)editTalk()};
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
    if(flight||pending.length)return note('请等待上一条输入确认');
    const value=draft.value,session=draftSession,target=draftTarget;
    sending=true;
    if(!input('text',value,true,()=>{
      if(session!==draftSession||target!==draftTarget)return;
      remember(value,dictated);
      clearTalk();
    }))sending=false;
    syncTalk();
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
  function input(kind,value,shortcut=false,accepted){
    if(uncertain||!(shortcut?available():enabled()))return false;
    if(shortcut&&(composing||field.value)){note('请先输入或清空文字');return false}
    if(kind==='text'&&(!value||/(?![ \u200d])[\p{C}\p{Z}]/u.test(value)||Array.from(value).length>256)){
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
      drafts.set(draftTarget,field.value);
    }
    draftSession=session;
    draftTarget=target;
    field.blur();
    composing=false;
    submitting=false;
    field.value=drafts.get(target)||'';
    syncField();
  }
  function syncField(){
    commit.disabled=submitting||composing||!field.value||!enabled();
    syncTalk();
  }
  field.addEventListener('compositionstart',()=>{composing=true;syncField()});
  field.addEventListener('compositionend',()=>{composing=false;syncField()});
  field.oninput=syncField;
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
    const value=field.value,target=draftTarget,session=draftSession;
    submitting=true;
    if(!input('text',value,false,()=>{
      if(target!==draftTarget||session!==draftSession)return;
      if(session&&target)remember(value,false);
      if(!composing&&field.value===value)field.value='';
      submitting=false;syncField();
    }))submitting=false;
    syncField();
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
  function toggle(open){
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
    sheet.inert=!open;
    syncField();
    if(!open){
      field.blur();
      composing=false;
      $('quickBar').hidden=true;
      $('fnKey').setAttribute('aria-expanded','false');
    }else if(enabled())field.focus({preventScroll:true});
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
  return {cancelVoice,toggle,refreshGuard,clear,runShortcut,targetDraft,paste,
    editTalk,history:()=>history.map(entry=>({...entry})),clearHistory:()=>{history.length=0}};
}
