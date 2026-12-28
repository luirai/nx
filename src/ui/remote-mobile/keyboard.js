import {clearPill} from './surface.js?v=__NXV__';
import {icon} from './icons.js?v=__NXV__';
import {button} from './control.js?v=__NXV__';

export function keyboard(send,can,note,transfer,typing,canType,requestDraftFrame){
  const $=id=>document.getElementById(id);
  const bar=$('inputBar'),openEditor=$('openEditor'),preview=$('draftPreview');
  const sheet=$('kbdSheet'),field=$('systemText'),commit=$('commitText');
  const screen=$('screen'),reduced=matchMedia('(prefers-reduced-motion: reduce)');
  const docked=()=>!screen.matches(':fullscreen,.immersive,.landing');
  const ready=()=>available()&&!uncertain&&!!draftSession&&!!draftTarget;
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
      remove.disabled=!!submitting;
      remove.type='button';
      remove.setAttribute('aria-label','移除附件 '+item.name);
      remove.append(icon('close'));
      remove.onclick=()=>{
        if(submitting)return;
        const hadFocus=document.activeElement===remove;
        const index=attachments.indexOf(item);
        transfer.remove(item);
        transfer.message();
        attachments=attachments.filter(a=>a!==item);
        renderAttachments();
        syncField();
        if(hadFocus)(tray.children[Math.min(index,attachments.length-1)]?.querySelector('button')||clipButton)
          .focus({preventScroll:true});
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
  const picker=$('fileInput'),clipButton=$('files');
  let picking,reopenDraft=false;
  function pickerReturned(){
    const token=picking;
    if(!token)return;
    setTimeout(()=>{
      if(picking===token&&!document.hidden&&document.hasFocus()&&!picker.files.length&&finishPicking())
        restoreDraft();
    },300);
  }
  addEventListener('focus',pickerReturned);
  document.addEventListener('visibilitychange',()=>{if(!document.hidden)pickerReturned()});
  clipButton.onclick=()=>{
    if(!ready()||submitting)return;
    if(!transfer.enabled())return transfer.message('当前连接无法发送附件',true);
    // This call must stay synchronous with the trusted tap on mobile browsers.
    picking={target:draftTarget,session:draftSession,list:attachments};
    // Blur after the tap lands. Blurring on pointerdown can move the button
    // as the visual viewport expands, and keeping focus can reopen the IME.
    field.blur();
    picker.value='';
    document.dispatchEvent(new Event('nx-picker-pause'));
    picker.click();
  };
  function restoreDraft(){
    reopenDraft=true;
    if(sheet.inert&&ready()){toggle(true,false);reopenDraft=false}
    else if(!sheet.inert)reopenDraft=false;
  }
  function finishPicking(){
    const pending=picking;
    picking=null;
    document.dispatchEvent(new Event('nx-picker-resume'));
    return pending&&pending.target===draftTarget&&pending.session===draftSession&&
      pending.list===attachments&&!submitting;
  }
  picker.oncancel=()=>{if(finishPicking())restoreDraft()};
  picker.onchange=()=>{
    const current=finishPicking();
    const picked=Array.from(picker.files);
    picker.value='';
    if(!current)return;
    restoreDraft();
    if(!picked.length)return;
    const list=attachments;
    const reason=transfer.validate(picked,list.length);
    if(reason)return transfer.message(reason,true);
    transfer.message();
    for(const file of picked){
      const item={name:file.name,file};
      list.push(item);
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
          if(list===attachments){
            const thumb=tray.children[list.indexOf(item)]?.querySelector('.thumb');
            if(thumb){
              thumb.firstElementChild.replaceWith(canvas);
              thumb.lastElementChild.className='sr-only';
            }
          }
        }).catch(()=>{});
      }
    }
    renderAttachments();
    syncField();
    tray.scrollLeft=tray.scrollWidth;
  };
  // Each path is one ordinary, checked text input. Await the host receipt
  // before advancing, and retain every unacknowledged item on interruption.
  async function submitDraft(value){
    if(submitting||!ready()||(!value&&!attachments.length))return;
    if(!canType()){syncSubmit(true);requestDraftFrame();return}
    // A confirmed text draft may follow a shortcut on the same ordered
    // channel. Keep multi-part file batches separate from queued commands.
    if(attachments.length&&(flight||pending.length))return note('请等待上一条输入确认');
    if(invalid.test(value))return note('文字中包含无法输入的控制字符');
    const target=draftTarget,session=draftSession,token={};
    const operationId=crypto.getRandomValues(new Uint32Array(4)).join('-');
    let segmentIndex=0;
    submitting=token;
    const current=()=>submitting===token&&target===draftTarget&&session===draftSession;
    const stop=()=>{if(current()){submitting=false;syncField()}};
    syncField();
    if(attachments.length){
      // A frame expiry must not discard a successful upload receipt. Keep
      // its reference and check freshness separately before inserting text.
      const sent=await transfer.send(attachments,()=>current()&&enabled());
      if(!sent||!current()||!enabled()){stop();return}
      transfer.message('已存到电脑 · 手机收件箱');
    }
    const queue=attachments.map(item=>({item,text:'"'+item.reference+'" '}));
    if(queue.some(part=>!validText(part.text))){
      stop();
      return transfer.message('附件路径过长，请缩短文件名后重试。',true);
    }
    // Keep transport limits out of the editor. One acknowledged packet at
    // a time preserves order, including a line break at a packet boundary.
    let remaining=value;
    function next(){
      if(!current())return;
      if(!canType())return stop();
      const part=queue.shift();
      if(!part&&!remaining)return stop();
      let segment=part?.text;
      if(!part){
        let end=0,count=0;
        for(const ch of remaining){
          end+=ch.length;
          if(++count===256)break;
        }
        segment=remaining.slice(0,end);
      }
      if(!input('text',segment,false,()=>{
        if(!current())return;
        if(part){
          attachments=attachments.filter(item=>item!==part.item);
          renderAttachments();
          if(!queue.length)transfer.message('路径已输入窗口');
        }else{
          if(field.value!==remaining)return stop();
          remaining=remaining.slice(segment.length);
          field.value=remaining;
          remember();
          fitField();
        }
        syncField();
        next();
      },{operationId,segmentIndex:segmentIndex++}))stop();
    }
    syncField();
    next();
  }
  function editDraft(text=''){
    if(!ready()||submitting||composing)return false;
    if(text&&field.value&&field.value!==text){note('请先处理当前草稿');return false}
    if(text){field.value=text;remember()}
    toggle(true);
    return true;
  }
  openEditor.onclick=()=>editDraft();
  // Composition and drafts stay on the phone until explicitly submitted.
  let press,holdGuard,blocked=false,revision=0;
  const available=()=>can()&&!document.hidden&&navigator.onLine!==false;
  const enabled=()=>available()&&!uncertain&&!sheet.inert;
  // This local guard never grants control or sends a pointer command.
  let uncertain=false,confirmButton;
  let pending=[];
  let flight;
  function pump(){
    if(flight||!pending.length)return;
    const item=flight=pending.shift();
    if(!available()||performance.now()-item.at>1500)return failed();
    if(!send(item.kind,item.value,{operation:item.operation,receipt(ok){
      if(flight!==item)return;
      if(!ok||!available())return failed();
      flight=null;
      item.accepted?.();
      if(item.kind==='text'&&item.value==='继续')note(continued);
      pump();
    }})){
      // No packet left the phone. Do not require an uncertain-input
      // acknowledgement or replay the pending tail on the next paint.
      if(available()&&!canType()){
        flight=null;pending.length=0;submitting=false;syncField();
        if(!waitingForFrame)note(waitForFrame);
      }else failed();
    }
  }
  function failed(){
    // Dropping the overflowing key alone would let the tail start another command.
    if(submitting&&attachments.some(item=>item.reference))
      transfer.message('已存到电脑 · 手机收件箱。请核对窗口中的路径。',true);
    interrupt();
  }
  const invalid=/[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u2028\u2029\ud800-\udfff]/u;
  const validText=value=>value&&!invalid.test(value)&&Array.from(value).length<=256;
  function input(kind,value,shortcut=false,accepted,operation,repeatPress){
    if(uncertain||!(shortcut?available():enabled()))return false;
    if(kind==='text'&&!validText(value)){
      note('这段文字无法输入');return false;
    }
    if(pending.length>=32){failed();return false}
    pending.push({kind,value,accepted,operation,repeatPress,at:performance.now()});
    pump();
    return true;
  }
  function runShortcut(item,e){
    if(!available()||uncertain||blocked&&e.detail&&e.target.closest('#keys,#arrowKeys,#selectAll'))return;
    // Only these fixed desktop keys can operate beside an unsent phone draft.
    // Keep the composition, submission and ordered receipt guards intact.
    const editKey=item.kind==='keys'&&e.currentTarget.matches('#arrowKeys button,#selectAll');
    if(submitting||composing||field.value&&!editKey){note('请先输入或清空文字');return false}
    return input(item.kind==='keys'?'key':'text',item.value,true);
  }
  function stopLocal(){
    if(press)blocked=true;
    revision++;clearTimeout(holdGuard);press=null;
    stopArrow();
  }
  let arrow,arrowClick;
  function stopArrow(){
    const hold=arrow;
    if(!hold)return;
    arrow=null;
    clearTimeout(hold.timer);
    pending=pending.filter(item=>item.repeatPress!==hold);
    if(hold.repeating)arrowClick={key:hold.key,until:performance.now()+350};
  }
  const arrows=$('arrowKeys');
  arrows.addEventListener('pointerdown',e=>{
    const key=e.target.closest('button[data-key^="Arrow"]');
    if(!key||key.disabled||!e.isPrimary||e.button!==0||!available()||uncertain||submitting||composing)return;
    stopArrow();
    if(arrowClick?.key===key)arrowClick=null;
    key.setPointerCapture(e.pointerId);
    const hold=arrow={key,id:e.pointerId};
    function repeat(){
      if(arrow!==hold)return;
      if(!available()||submitting||composing||key.disabled){stopArrow();return}
      hold.repeating=true;
      if(!input('key',key.dataset.key,true,()=>{
        if(arrow===hold)hold.timer=setTimeout(repeat,45);
      },false,hold))stopArrow();
    }
    hold.timer=setTimeout(repeat,400);
  });
  for(const type of ['pointerup','pointercancel','lostpointercapture'])arrows.addEventListener(type,e=>{
    if(arrow?.id===e.pointerId)stopArrow();
  });
  arrows.addEventListener('click',e=>{
    if(!e.detail||!arrowClick?.key.contains(e.target)||performance.now()>=arrowClick.until)return;
    arrowClick=null;
    e.preventDefault();
    e.stopImmediatePropagation();
  },true);
  let composing=false,draftTarget='',draftSession='',submitting=false;
  const drafts=new Map();
  const storageKey='nx.mobile.text.v1';
  let scope='',texts=new Map();
  // Persist only text for this tab and approval. No CSRF, files or paths.
  function remember(){
    if(!scope||!draftTarget||composing)return;
    texts.delete(draftTarget);
    if(field.value)texts.set(draftTarget,field.value);
    if(texts.size>16)texts.delete(texts.keys().next().value);
    try{
      if(texts.size)sessionStorage.setItem(storageKey,JSON.stringify([scope,[...texts]]));
      else sessionStorage.removeItem(storageKey);
    }catch{
      // A full/disabled storage area must not resurrect an older sent draft.
      try{sessionStorage.removeItem(storageKey)}catch{}
    }
  }
  function restore(next){
    texts=new Map();
    scope=next;
    if(!scope)return;
    try{
      const [id,values]=JSON.parse(sessionStorage.getItem(storageKey)||'[]');
      if(id===scope&&Array.isArray(values))texts=new Map(values.filter(pair=>Array.isArray(pair)&&pair.length===2&&pair.every(v=>typeof v==='string')));
      else sessionStorage.removeItem(storageKey);
    }catch{}
  }
  function forgetDrafts(){
    scope='';
    texts.clear();
    drafts.clear();
    try{sessionStorage.removeItem(storageKey)}catch{}
    targetDraft('','','');
  }
  function targetDraft(target,session=draftSession,next=session?scope:''){
    if(target===draftTarget&&session===draftSession&&scope===next)return;
    transfer.stop();transfer.message();picking=null;reopenDraft=false;
    if(session!==draftSession||scope!==next){drafts.clear();restore(next)}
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
    field.value=saved?.value??texts.get(target)??'';
    attachments=saved?.attachments||[];
    renderAttachments();
    fitField();
    syncField();
  }
  const waitForFrame='等待画面刷新后再提交';
  let waitingForFrame=false;
  function syncSubmit(remind=false){
    const draft=!submitting&&!composing&&!!(field.value||attachments.length)&&enabled();
    const stalled=draft&&!canType();
    commit.disabled=!draft||stalled;
    commit.setAttribute('aria-label',submitting?'正在发送':stalled?waitForFrame:'输入到电脑');
    commit.toggleAttribute('data-waiting',stalled);
    if(stalled===waitingForFrame&&!(stalled&&remind))return;
    waitingForFrame=stalled;
    if(stalled)note(waitForFrame);
    else clearPill('status',waitForFrame);
  }
  function syncField(){
    field.readOnly=!!submitting;
    clipButton.disabled=!!submitting||!ready();
    syncSubmit();
    commit.setAttribute('aria-busy',String(!!submitting));
    for(const remove of tray.querySelectorAll('button'))remove.disabled=!!submitting;
    openEditor.disabled=!ready()||submitting;
    const files=attachments.length ? attachments.length+' 个附件' : '';
    const summary=[files,field.value].filter(Boolean).join(' · ');
    openEditor.classList.toggle('has-draft',!!summary);
    const label=summary||'输入文字…';
    if(preview.textContent!==label)preview.textContent=label;
  }
  field.addEventListener('compositionstart',()=>{composing=true;syncField()});
  field.addEventListener('compositionend',()=>{composing=false;remember();syncField()});
  let growth,fieldWidth;
  function fitField(animate=false){
    if(sheet.inert)return;
    const before=field.offsetHeight,scroll=field.scrollTop;
    growth?.cancel();
    field.style.height='auto';
    field.style.height=Math.min(92,field.scrollHeight)+'px';
    const height=field.offsetHeight;
    fieldWidth=field.clientWidth;
    if(animate&&docked()&&before!==height&&!reduced.matches){
      growth=field.animate([{height:before+'px'},{height:height+'px'}],{
        duration:180,easing:'cubic-bezier(.22,.7,.18,1)'
      });
    }
    field.scrollTop=scroll;
  }
  // A new line can also wrap when a notification takes the rightmost 48px.
  if(window.ResizeObserver)new ResizeObserver(()=>{
    if(!sheet.inert&&field.clientWidth!==fieldWidth)fitField(true);
  }).observe(field);
  field.oninput=()=>{remember();fitField(true);syncField()};
  field.onkeydown=e=>{
    if(composing||e.isComposing||e.keyCode===229)return;
    if(e.key==='Escape'){e.preventDefault();dismiss()}
  };
  // Only explicit confirmation sends a complete phrase. IME Enter
  // selects a candidate locally and never presses Enter on the PC.
  let refreshOnly=false;
  commit.onpointerdown=e=>{
    e.preventDefault();
    if(!e.isTrusted||!e.isPrimary||e.button!==0)return;
    syncSubmit(true);
    refreshOnly=waitingForFrame;
    if(refreshOnly)requestDraftFrame();
  };
  commit.onclick=e=>{
    // A new paint can re-enable the button before the finger lifts. That
    // first tap only requested the picture, never permission to send.
    if((refreshOnly&&e.detail)||submitting||composing||!enabled())return;
    submitDraft(field.value);
  };
  let interrupting=false;
  function interrupt(){
    if(submitting)transfer.stop();
    interrupting=true;
    field.blur();
    interrupting=false;
    composing=false;submitting=false;syncField();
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
    if(reopenDraft&&ready())restoreDraft();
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
    bar.before(local);
  }
  function clearWarning(){
    clearPill('status',continued);
  }
  function clear(){
    interrupt();
    clearWarning();
  }
  addEventListener('online',refreshGuard);
  addEventListener('focus',refreshGuard);
  // The actual editor is the moving surface. Keep it inert during its return
  // so a second tap cannot submit or reach the remote window.
  let morph,content=[],imeVisible=false,imeTimer;
  function morphEditor(open){
    const split=$('split'),grip=split.getBoundingClientRect();
    if(!docked()||reduced.matches||!grip.height||!sheet.offsetWidth){
      sheet.removeAttribute('data-folding');
      return;
    }
    if(morph?.playState==='running'){
      for(const a of [morph,...content])a.reverse();
      return;
    }
    const box=sheet.getBoundingClientRect(),wide=split.getAttribute('aria-orientation')==='vertical';
    const dx=grip.left+grip.width/2-box.left-box.width/2;
    const dy=wide?grip.top+grip.height/2-14-box.top:3;
    const start=`translate(${dx}px,${dy}px) scale(${(wide?4:28)/box.width},${(wide?28:4)/box.height})`;
    const timing={duration:open?330:260,fill:'both',direction:open?'normal':'reverse',
      easing:open?'cubic-bezier(.22,.76,.2,1)':'cubic-bezier(.32,0,.42,1)'};
    const transition=morph=sheet.animate([{transform:start},{transform:'none'}],timing);
    content=[field,tray.parentElement,$('systemBar'),$('quickBar')].map(child=>
      child.animate([{opacity:0},{opacity:0,offset:.42},{opacity:1}],timing));
    transition.finished.then(()=>{
      if(morph!==transition)return;
      sheet.removeAttribute('data-folding');
      for(const a of [morph,...content])a.cancel();
    },()=>{});
  }
  // Only dismiss after an observed IME occlusion returns to full height.
  // Ignore browser chrome, rotation, and the temporary blur of a file picker.
  window.visualViewport?.addEventListener('resize',()=>{
    clearTimeout(imeTimer);
    if(sheet.inert||!docked()||picking||document.hidden||visualViewport.scale!==1)return;
    const covered=innerHeight-visualViewport.height;
    if(covered>100&&document.activeElement===field)imeVisible=true;
    if(imeVisible&&covered<48){
      imeTimer=setTimeout(()=>{
        imeVisible=false;
        if(!picking&&!document.hidden&&document.activeElement===field)dismiss();
      },100);
    }
  });
  function toggle(open,focus=true){
    stopLocal();
    const changed=open===sheet.inert,key=$('keyboard');
    if(changed){
      clearTimeout(imeTimer);
      imeVisible=false;
      sheet.toggleAttribute('data-folding',!open&&docked()&&!reduced.matches);
    }
    sheet.inert=!open;
    syncField();
    if(!open){
      if(submitting)interrupt();
      field.blur();
      composing=false;
      $('quickBar').hidden=true;
      $('fnKey').setAttribute('aria-expanded','false');
    }else if(enabled()){
      fitField();
      if(focus)field.focus({preventScroll:true});
    }
    openEditor.setAttribute('aria-expanded',String(open));
    key.setAttribute('aria-expanded',String(open));
    if(changed){morphEditor(open);typing(open)}
  }
  // Leaving a draft is a local action. The tap that closes the IME must
  // not click the PC or land on a newly exposed button after reflow.
  function dismiss(){
    if(sheet.inert)return;
    if(submitting){field.blur();return}
    toggle(false);
  }
  sheet.addEventListener('focusout',e=>{
    if(interrupting||picking||sheet.contains(e.relatedTarget))return;
    // Opening the system IME can temporarily move focus to the browser.
    // An explicit tap outside is handled synchronously below. For an
    // unassigned focus change, let the next paint restore the input first.
    const check=()=>{
      if(!picking&&!sheet.contains(document.activeElement)&&document.hasFocus()&&!submitting)dismiss();
    };
    if(e.relatedTarget)queueMicrotask(check);
    else requestAnimationFrame(()=>requestAnimationFrame(check));
  });
  let consumed;
  document.addEventListener('pointerdown',e=>{
    if(e.isPrimary)consumed=undefined;
    if(sheet.inert||sheet.contains(e.target)||e.target.closest('#floatKeys,#resumeInput,#island[data-bubble],#composerStatus'))return;
    if(e.target.closest('#work')&&!e.target.closest('button,[data-open]')){
      consumed=e.pointerId;
      e.preventDefault();
      e.stopImmediatePropagation();
    }
    dismiss();
  },true);
  document.addEventListener('click',e=>{
    if(consumed===undefined||!e.detail||e.pointerId!==undefined&&e.pointerId!==consumed)return;
    consumed=undefined;
    e.preventDefault();e.stopImmediatePropagation();
  },true);
  // Keep the IME in place until the tap is committed. Otherwise the visual
  // viewport can resize between pointerdown and click, moving the gear away.
  for(const id of ['fnKey','manageShortcuts','files','quickBar','attachments','cancelFiles'])
    $(id).addEventListener('pointerdown',e=>{if(e.isPrimary)e.preventDefault()});
  // Pointer guards keep the active element in place. Hide any button ring
  // left by keyboard navigation until a new key press restores it.
  sheet.addEventListener('pointerdown',e=>{
    if(e.isPrimary)sheet.toggleAttribute('data-touch',e.pointerType==='touch');
  },true);
  document.addEventListener('keydown',()=>sheet.removeAttribute('data-touch'),true);
  document.addEventListener('pointerdown',e=>{
    if(e.target===field)return;
    if(press&&press.id!==e.pointerId){
      blocked=true;interrupt();e.preventDefault();e.stopPropagation();return;
    }
    if(bar.contains(e.target)||e.target.closest('#island[data-bubble],#composerStatus'))return;
    const shortcut=e.target.closest('#keys button,#arrowKeys button,#selectAll,#resumeInput');
    if(e.target.closest('#shortcutSheet,[data-open],#files,#cancelFiles'))return;
    if(!sheet.contains(e.target)&&!shortcut){
      if(e.target.closest('#keyboard,#floatKeys,#keys,#arrowKeys'))return;
      interrupt();
      return;
    }
    blocked=!e.isPrimary||!(shortcut?available():enabled());
    if(blocked)return;
    revision++;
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
    // A previous swipe can suppress remote input, never local navigation.
    if(e.target.closest('[data-open],#files,#cancelFiles'))return;
    if(e.target===field)return;
    if(!enabled()||blocked&&e.detail){e.stopImmediatePropagation();return}
    revision++;
  },true);
  addEventListener('blur',interrupt);
  addEventListener('offline',interrupt);
  addEventListener('pagehide',clear);
  document.addEventListener('visibilitychange',()=>{if(document.hidden)interrupt();else refreshGuard()});
  return {toggle,refreshGuard,syncSubmit,clear,runShortcut,targetDraft,forgetDrafts,get choosingFile(){return !!picking}};
}
