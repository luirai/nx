import {localFile} from './files.js?v=__NXV__';
import {announcePill,clearPill} from './surface.js?v=__NXV__';
import {fileIcon,icon} from './icons.js?v=__NXV__';

export function keyboard(send,can,note,transfer,typing,canType,requestDraftFrame,actor){
  const $=id=>document.getElementById(id);
  const bar=$('inputBar'),openEditor=$('openEditor'),preview=$('draftPreview');
  const sheet=$('kbdSheet'),field=$('systemText'),commit=$('commitText');
  const screen=$('screen'),reduced=matchMedia('(prefers-reduced-motion: reduce)');
  const docked=()=>!screen.matches(':fullscreen,.immersive,.landing');
  const ready=()=>available()&&!uncertain&&!!draftSession&&!!draftTarget;
  const tray=$('attachments'),history=$('transferList'),filesSheet=$('filesSheet');
  // Keep live transfers visible across window changes. An upload receipt can
  // only auto-insert once, into the same uninterrupted target selection.
  let attachments=[],sending,preserveFocus=false,selection=0;
  function action(label,glyph,fn){
    const b=document.createElement('button');
    b.type='button';b.setAttribute('aria-label',label);
    b.append(icon(glyph));b.onclick=fn;
    return b;
  }
  function dismissReceipt(item){
    item.dismissed=true;
    item.awaiting=false;
    pending=pending.filter(entry=>entry.attachment!==item);drain();
    renderAttachments();syncField();
  }
  function progress(item){
    const b=action('取消 '+item.name,'close',()=>{
      attachments=attachments.filter(a=>a!==item);
      transfer.remove(item);
      renderAttachments();syncField();drain();
    });
    b.className='cancel-upload';
    const ns='http://www.w3.org/2000/svg';
    const svg=document.createElementNS(ns,'svg');
    svg.setAttribute('viewBox','0 0 32 32');
    svg.setAttribute('aria-hidden','true');
    for(const part of ['base','received']){
      const ring=document.createElementNS(ns,'circle');
      for(const [name,value] of Object.entries({cx:16,cy:16,r:14,pathLength:100,class:part}))
        ring.setAttribute(name,value);
      svg.append(ring);
    }
    b.append(svg);item.rings.push(svg.lastChild);
    return b;
  }
  function update(item){
    for(const ring of item.rings)ring.style.strokeDashoffset=100-Math.max(3,item.percent);
  }
  const historyKey=()=> 'nx.history.'+scope;
  function pruneHistory(){
    const now=Date.now();
    for(const a of attachments)if(a.reference&&!a.uploaded)a.uploaded=now;
    const keep=attachments.filter(a=>a.reference&&!a.forgotten&&now>=a.uploaded&&now-a.uploaded<259200000).slice(-5);
    attachments=attachments.filter(a=>!a.reference||keep.includes(a)||!a.dismissed);
    if(scope)try{
      localStorage.setItem(historyKey(),JSON.stringify(keep.map(({name,reference,uploaded})=>({name,reference,uploaded}))));
    }catch{}
    return keep;
  }
  new MutationObserver(()=>{if(!filesSheet.hidden)renderAttachments()})
    .observe(filesSheet,{attributes:true,attributeFilter:['hidden']});
  function renderAttachments(){
    const recent=pruneHistory();
    tray.replaceChildren();history.replaceChildren();
    for(const item of attachments){
      item.rings=[];
      for(const parent of [tray,history]){
        if(parent===history&&item.reference&&!recent.includes(item))continue;
        if(parent===tray&&item.reference&&(item.dismissed||item.target!==draftTarget))continue;
        const row=document.createElement('div'),thumb=document.createElement('div');
        row.className=parent===tray?'attachment':'file-entry';
        thumb.className='thumb';
        if(item.preview){
          const copy=item.preview.cloneNode();
          copy.getContext('2d').drawImage(item.preview,0,0);thumb.append(copy);
        }else{
          const symbol=fileIcon(item.name);
          thumb.dataset.kind=symbol.dataset.kind;
          thumb.append(symbol);
        }
        const name=document.createElement('span');
        name.title=item.name;
        name.textContent=item.name;
        if(parent===history)row.append(thumb,name);
        else{
          if(item.preview)name.className='sr-only';
          thumb.append(name);row.append(thumb);
        }
        if(item.reference&&parent===tray){
          row.classList.add('complete');
          const remove=action('移除 '+item.name,'close',()=>dismissReceipt(item));
          remove.className='remove-receipt';
          row.append(remove);
          if(item.trayRing&&!reduced.matches){
            const ring=item.trayRing;
            ring.disabled=true;
            ring.inert=true;
            row.append(ring);
            ring.animate([{opacity:1},{opacity:0,transform:'scale(.8)'}],{duration:150,fill:'forwards'})
              .onfinish=()=>ring.remove();
          }
          item.trayRing=null;
        }else if(item.reference){
          name.setAttribute('role','button');name.tabIndex=0;
          name.onclick=()=>{
            if(item.inserting)return;
            item.accepted=false;item.operationId=null;
            if(insert(item))actor.react('wink');
            else note('请先选择可输入的窗口');
          };
          name.onkeydown=e=>{if(e.key==='Enter'||e.key===' '){e.preventDefault();name.click()}};
          row.append(action('删除 '+item.name,'close',()=>{
            item.forgotten=true;renderAttachments();
          }));
        }else{
          if(item.failed){
            row.classList.add('failed');
            row.append(action('重试 '+item.name,'refresh',()=>{
              item.failed=false;transfer.message();renderAttachments();drain();
            }));
          }
          const ring=progress(item);
          if(parent===tray)item.trayRing=ring;
          row.append(ring);
        }
        if(parent===history&&item.reference)parent.prepend(row);else parent.append(row);
      }
      update(item);
    }
    tray.hidden=!tray.childElementCount;
  }
  function insert(item){
    const text='"'+item.reference+'" ';
    if(!ready()||!canType()||!validText(text))return false;
    if(item.inserting||item.accepted)return true;
    const same=attachments.find(a=>a!==item&&a.selection===item.selection&&
      a.reference===item.reference&&!a.dismissed&&(a.accepted||a.inserting));
    if(same){item.accepted=true;return true}
    item.operationId??=crypto.getRandomValues(new Uint32Array(4)).join('-');
    item.inserting=true;
    const queued=input('text',text,true,()=>{
      item.inserting=false;
      item.accepted=true;
      renderAttachments();syncField();drain();
    },{operationId:item.operationId,segmentIndex:0},null,item);
    if(!queued)item.inserting=false;
    return queued;
  }
  async function drain(){
    if(sending)return;
    const item=attachments.find(a=>!a.dismissed&&(!a.reference||a.selection===selection&&!a.accepted));
    if(item?.failed||item?.reference)return;
    if(!item||!transfer.enabled())return;
    sending=item;
    const size=item.file.size||1;
    const current=()=>attachments.includes(item);
    const ok=await transfer.send(item,current,n=>{item.percent=100*n/size;update(item)});
    sending=null;
    if(current()){
      item.failed=!ok;
      if(ok){
        actor.react('happy_arc');
        // A late upload receipt must not replace the draft's recovery action.
        if(!waitingForFrame)note('文件已上传');
      }
      if(ok&&item.selection===selection&&!insert(item))item.awaiting=true;
      renderAttachments();syncField();
    }
    drain();
  }
  const picker=$('fileInput'),clipButton=$('files');
  let picking;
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
  $('choosePhoto').onclick=()=>choose('image/*');
  $('chooseFile').onclick=()=>choose('');
  function choose(accept){
    picker.accept=accept;
    if(!ready()||submitting)return;
    if(!transfer.enabled())return transfer.message('当前连接无法发送附件',true);
    // This call must stay synchronous with the trusted tap on mobile browsers.
    picking={target:draftTarget,session:draftSession};
    // Blur after the tap lands. Blurring on pointerdown can move the button
    // as the visual viewport expands, and keeping focus can reopen the IME.
    field.blur();
    picker.value='';
    document.dispatchEvent(new Event('nx-picker-pause'));
    picker.click();
  };
  function restoreDraft(){
    if(sheet.inert)return;
    filesSheet.querySelector('[data-close]').click();
  }
  function finishPicking(){
    const pending=picking;
    picking=null;
    document.dispatchEvent(new Event('nx-picker-resume'));
    return pending&&pending.target===draftTarget&&pending.session===draftSession;
  }
  picker.oncancel=()=>{if(finishPicking())restoreDraft()};
  picker.onchange=()=>{
    const current=finishPicking();
    const picked=Array.from(picker.files);
    picker.value='';
    if(!current)return;
    restoreDraft();
    enqueue(picked);
  };
  document.addEventListener('paste',e=>{
    const picked=Array.from(e.clipboardData?.files||[]);
    if(!picked.length||!ready()||sheet.inert&&!filesSheet.classList.contains('is-shown'))return;
    e.preventDefault();enqueue(picked);
  });
  function enqueue(picked){
    if(!picked.length)return;
    const reason=transfer.validate(picked,attachments.filter(a=>!a.reference).length);
    if(reason){transfer.message(reason,true);return}
    transfer.message();
    const recent=attachments.filter(a=>a.reference).slice(-20);
    attachments=attachments.filter(a=>!a.dismissed||recent.includes(a));
    for(const file of picked){
      const item={name:file.name,file,selection,target:draftTarget,percent:0};
      attachments.push(item);
      if(file.size<=6*1024*1024&&/^image\/(jpeg|png|webp)$/.test(file.type)&&window.createImageBitmap){
        createImageBitmap(file,{resizeWidth:164,resizeQuality:'medium'}).then(bitmap=>{
          const canvas=document.createElement('canvas');
          canvas.width=164;
          canvas.height=164;
          const scale=Math.max(canvas.width/bitmap.width,canvas.height/bitmap.height);
          const w=canvas.width/scale,h=canvas.height/scale;
          canvas.getContext('2d')?.drawImage(bitmap,(bitmap.width-w)/2,(bitmap.height-h)/2,w,h,0,0,canvas.width,canvas.height);
          bitmap.close();
          item.preview=canvas;
          if(attachments.includes(item))renderAttachments();
        }).catch(()=>{});
      }
    }
    renderAttachments();
    syncField();
    tray.scrollLeft=tray.scrollWidth;
    drain();
  }
  function submitDraft(value){
    if(submitting||!ready()||!value)return;
    if(attachments.some(a=>a.selection===selection&&!a.dismissed&&a.failed))return note('请重试或移除失败的附件');
    if(attachments.some(a=>a.selection===selection&&!a.dismissed&&!a.accepted))
      return note('等待附件输入完成');
    if(!canType()){syncSubmit(true);requestDraftFrame();return}
    if(invalid.test(value))return note('文字中包含无法输入的控制字符');
    const target=draftTarget,session=draftSession,token={};
    const operationId=crypto.getRandomValues(new Uint32Array(4)).join('-');
    let segmentIndex=0;
    submitting=token;
    const current=()=>submitting===token&&target===draftTarget&&session===draftSession;
    const stop=()=>{if(current()){submitting=false;syncField()}};
    syncField();
    // Keep transport limits out of the editor. One acknowledged packet at
    // a time preserves order, including a line break at a packet boundary.
    let remaining=value;
    function next(){
      if(!current())return;
      if(!canType())return stop();
      if(!remaining)return stop();
      let end=0,count=0;
      for(const ch of remaining){
        end+=ch.length;
        if(++count===256)break;
      }
      const segment=remaining.slice(0,end);
      if(!input('text',segment,false,()=>{
        if(!current())return;
        if(field.value!==remaining)return stop();
        remaining=remaining.slice(segment.length);
        if(!remaining&&!composing){
          actor.send({type:'composer_send'});
          for(const item of attachments)if(item.target===target&&item.accepted)item.dismissed=true;
          renderAttachments();
        }
        field.value=remaining;
        remember();
        fitField();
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
  let uncertain=false;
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
      pump();
    }})){
      // No packet left the phone. Do not require an uncertain-input
      // acknowledgement or replay the pending tail on the next paint.
      if(available()&&!canType()){
        for(const {attachment} of [item,...pending])if(attachment){
          attachment.inserting=false;attachment.awaiting=!attachment.dismissed;
        }
        flight=null;pending.length=0;submitting=false;syncField();
        if(!waitingForFrame)note(waitForFrame);
      }else failed();
    }
  }
  function failed(){
    // Dropping the overflowing key alone would let the tail start another command.
    interrupt();
  }
  const invalid=/[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u2028\u2029\ud800-\udfff]/u;
  const validText=value=>value&&!invalid.test(value)&&Array.from(value).length<=256;
  function input(kind,value,shortcut=false,accepted,operation,repeatPress,attachment){
    if(uncertain||!(shortcut?available():enabled()))return false;
    if(kind==='text'&&!validText(value)){
      note('这段文字无法输入');return false;
    }
    if(pending.length>=32){failed();return false}
    pending.push({kind,value,accepted,operation,repeatPress,attachment,at:performance.now()});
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
    stopRepeat();
  }
  let heldKey,suppressClick;
  function stopRepeat(){
    const hold=heldKey;
    if(!hold)return;
    heldKey=null;
    clearTimeout(hold.timer);
    pending=pending.filter(item=>item.repeatPress!==hold);
  }
  const repeatable=/^(?:[A-Z0-9]|Backspace|Delete|Tab|Space|Enter|Shift\+Tab|Ctrl\+(?:Z|Y|Backspace|Delete)|(?:Ctrl\+)?(?:Shift\+)?(?:Arrow(?:Up|Down|Left|Right)|PageUp|PageDown))$/;
  const quick=$('quickBar');
  for(const button of [quick,$('fnKey')]){
    button.addEventListener('pointerdown',event=>{
      if(!sheet.inert&&event.target.closest('button'))event.preventDefault();
    });
  }
  quick.addEventListener('pointerdown',e=>{
    const key=e.target.closest('button[data-key]');
    if(!key||key.disabled||!e.isPrimary||e.button!==0)return;
    suppressClick=null;
    const value=key.dataset.key;
    if(!repeatable.test(value)||!available()||uncertain||submitting||composing)return;
    const fixed=key.closest('#arrowKeys');
    if(field.value&&!fixed)return;
    stopRepeat();
    key.setPointerCapture(e.pointerId);
    suppressClick=key;
    const hold=heldKey={id:e.pointerId,x:e.clientX,y:e.clientY,fire};
    function fire(tap=false){
      if(heldKey!==hold)return;
      if(!available()||submitting||composing||key.disabled||!key.getClientRects().length||
          key.closest('[inert]')||field.value&&!fixed)return stopRepeat();
      // A tap survives a pending ACK. A released repeat must never do so.
      if(tap){stopRepeat();input('key',value,true);return}
      hold.repeating=true;
      const due=performance.now()+80;
      if(!input('key',value,true,()=>{
        if(heldKey===hold)hold.timer=setTimeout(fire,Math.max(0,due-performance.now()));
      },null,hold))stopRepeat();
    }
    hold.timer=setTimeout(fire,370);
  });
  for(const type of ['pointermove','pointerup'])quick.addEventListener(type,e=>{
    const hold=heldKey;
    if(hold?.id!==e.pointerId)return;
    const moved=p=>Math.hypot(p.clientX-hold.x,p.clientY-hold.y)>8;
    if(moved(e)||e.getCoalescedEvents?.().some(moved)||
        !suppressClick.contains(document.elementFromPoint(e.clientX,e.clientY)))return stopRepeat();
    if(type==='pointerup')hold.repeating?stopRepeat():hold.fire(true);
  });
  for(const type of ['pointercancel','lostpointercapture'])quick.addEventListener(type,e=>{
    if(heldKey?.id===e.pointerId)stopRepeat();
  });
  quick.addEventListener('click',e=>{
    if(!e.detail||!suppressClick?.contains(e.target))return;
    suppressClick=null;
    e.preventDefault();e.stopImmediatePropagation();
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
    selection++;
    picking=null;
    if(session!==draftSession||scope!==next){
      transfer.stop();transfer.message();attachments=[];preserveFocus=false;
    }
    if(session!==draftSession||scope!==next){drafts.clear();restore(next);
      if(scope)try{
        const saved=JSON.parse(localStorage.getItem(historyKey())||'[]');
        attachments=saved.filter(a=>a&&typeof a.name==='string'&&localFile(a)&&Number.isFinite(a.uploaded)&&a.uploaded>0)
          .map(a=>({name:a.name,reference:a.reference,uploaded:a.uploaded,dismissed:true}));
      }catch{}}
    else if(draftTarget){
      if(drafts.size>=16)drafts.delete(drafts.keys().next().value);
      drafts.set(draftTarget,{value:field.value,start:field.selectionStart,end:field.selectionEnd,
        direction:field.selectionDirection});
    }
    draftSession=session;
    draftTarget=target;
    if(!preserveFocus)field.blur();
    composing=false;
    submitting=false;
    const saved=drafts.get(target);
    field.value=saved?.value??texts.get(target)??'';
    if(saved)field.setSelectionRange(saved.start,saved.end,saved.direction);
    renderAttachments();
    if(!preserveFocus)fitField();
    syncField();
  }
  const waitForFrame='等待画面刷新后再提交';
  let waitingForFrame=false;
  function syncSubmit(remind=false){
    if(ready()&&canType())for(const item of attachments){
      if(!item.awaiting||item.selection!==selection)continue;
      item.awaiting=false;insert(item);
    }
    const draft=!submitting&&!composing&&!!field.value&&enabled();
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
    openEditor.disabled=!ready()||submitting;
    const files=tray.childElementCount ? tray.childElementCount+' 个附件' : '';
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
    const natural=Math.min(92,field.scrollHeight),style=getComputedStyle(field);
    const height=Math.max(parseFloat(style.minHeight)||0,Math.min(natural,parseFloat(style.maxHeight)||Infinity));
    fieldWidth=field.clientWidth;
    field.style.height=natural+'px';
    if(animate&&docked()&&before!==height&&!reduced.matches){
      growth=field.animate([{height:before+'px'},{height:height+'px'}],{
        duration:180,easing:'cubic-bezier(.22,.7,.18,1)'
      });
    }
    field.scrollTop=scroll;
  }
  // Reflow when rotation changes the usable text width.
  if(window.ResizeObserver)new ResizeObserver(()=>{
    if(!sheet.inert&&field.clientWidth!==fieldWidth)fitField();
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
    interrupting=true;
    if(!preserveFocus)field.blur();
    interrupting=false;
    composing=false;submitting=false;syncField();
    stopLocal();
    const interrupted=flight||pending.length;
    if(interrupted){
      for(const packet of [flight,...pending])if(packet?.attachment)packet.attachment.inserting=false;
      pending.length=0;flight=null;
      uncertain=true;syncField();
    }
    refreshGuard();
  }
  function refreshGuard(){
    syncField();
    if(!uncertain||!available()){clearPill('input-review');return}
    announcePill({kind:'connection',key:'input-review',persistent:true,text:'输入中断 · 核对后恢复',
      onActivate(event){
        if(!uncertain||!available()||flight||pending.length||blocked&&event.detail)return;
        uncertain=false;
        refreshGuard();
      }});
  }
  function clear(){
    interrupt();
  }
  addEventListener('online',refreshGuard);
  addEventListener('focus',refreshGuard);
  // The actual editor is the moving surface. Keep it inert during its return
  // so a second tap cannot submit or reach the remote window.
  let morph,content=[],imeVisible=false,imeTimer;
  function finishFolding(){
    sheet.removeAttribute('data-folding');
    actor.patch({composer:!sheet.inert});
  }
  reduced.addEventListener('change',()=>{
    if(!reduced.matches)return;
    for(const a of [morph,...content])a?.cancel();
    morph=null;finishFolding();
  });
  function morphEditor(open){
    const split=$('split'),grip=split.getBoundingClientRect();
    const floating=screen.matches(':fullscreen,.immersive');
    if(reduced.matches||!sheet.offsetWidth||(!floating&&(!docked()||!grip.height))){
      finishFolding();
      return;
    }
    if(morph?.playState==='running'){
      for(const a of [morph,...content])a.reverse();
      return;
    }
    const box=sheet.getBoundingClientRect(),wide=split.getAttribute('aria-orientation')==='vertical';
    const dx=grip.left+grip.width/2-box.left-box.width/2;
    const dy=wide?grip.top+grip.height/2-11.5-box.top:3;
    const start=`translate(${dx}px,${dy}px) scale(${(wide?5:23)/box.width},${(wide?23:5)/box.height})`;
    const timing={duration:open?330:260,fill:'both',direction:open?'normal':'reverse',
      easing:open?'cubic-bezier(.22,.76,.2,1)':'cubic-bezier(.32,0,.42,1)'};
    const transition=morph=sheet.animate(floating?
      [{transform:'translateY(14px)',opacity:0},{transform:'none',opacity:1}]:
      [{transform:start},{transform:'none'}],timing);
    content=floating?[]:[field,tray.parentElement,$('systemBar')].map(child=>
      child.animate([{opacity:0},{opacity:0,offset:.42},{opacity:1}],timing));
    transition.finished.then(()=>{
      if(morph!==transition)return;
      finishFolding();
      for(const a of [morph,...content])a.cancel();
    },()=>{});
  }
  // Only dismiss after an observed IME occlusion returns to full height.
  // Ignore browser chrome, rotation, and the temporary blur of a file picker.
  window.visualViewport?.addEventListener('resize',()=>{
    growth?.cancel();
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
      actor.patch({composer:true});
      sheet.toggleAttribute('data-folding',!open&&!screen.matches('.landing')&&!reduced.matches);
    }
    sheet.inert=!open;
    syncField();
    if(!open){
      preserveFocus=false;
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
      if(!filesSheet.classList.contains('is-shown')&&!picking&&!sheet.contains(document.activeElement)&&document.hasFocus()&&!submitting)dismiss();
    };
    if(e.relatedTarget)queueMicrotask(check);
    else requestAnimationFrame(()=>requestAnimationFrame(check));
  });
  let consumed;
  document.addEventListener('pointerdown',e=>{
    if(e.isPrimary)consumed=undefined;
    // An inert editor is skipped by hit testing. Shield its moving bounds
    // until finishFolding hides it, without re-enabling the IME or buttons.
    if(sheet.hasAttribute('data-folding')&&screen.matches(':fullscreen,.immersive')&&
        e.target.closest('#work')){
      const r=sheet.getBoundingClientRect();
      if(e.clientX>=r.left&&e.clientX<r.right&&e.clientY>=r.top&&e.clientY<r.bottom){
        consumed=e.pointerId;
        e.preventDefault();
        e.stopImmediatePropagation();
        return;
      }
    }
    if(sheet.inert||sheet.contains(e.target)||e.target.closest('#floatKeys,#resumeInput,#island[data-peel],#filesSheet'))return;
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
  for(const id of ['fnKey','manageShortcuts','files','quickBar','attachments'])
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
    if(bar.contains(e.target)||e.target.closest('#island[data-peel],#filesSheet'))return;
    const shortcut=e.target.closest('#keys button,#arrowKeys button,#selectAll,#resumeInput');
    if(e.target.closest('#shortcutSheet,[data-open],#files,#attachments'))return;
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
    if(e.target.closest('[data-open],#files,#attachments'))return;
    if(e.target===field)return;
    if(!enabled()||blocked&&e.detail){e.stopImmediatePropagation();return}
    revision++;
  },true);
  addEventListener('blur',interrupt);
  addEventListener('offline',interrupt);
  addEventListener('pagehide',clear);
  document.addEventListener('visibilitychange',()=>{if(document.hidden)interrupt();else refreshGuard()});
  function localPause(){
    selection++;
    preserveFocus=!sheet.inert;
  }
  return {localPause,keepEditor(){preserveFocus=true},get keepingEditor(){return preserveFocus},toggle,refreshGuard,syncSubmit,clear,runShortcut,targetDraft,forgetDrafts,get choosingFile(){return !!picking}};
}
