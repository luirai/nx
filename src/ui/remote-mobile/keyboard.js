import {icon} from './icons.js?v=__NXV__';
import {button} from './control.js?v=__NXV__';

export function keyboard(send,can,note){
  const $=id=>document.getElementById(id);
  const bar=$('inputBar'),openEditor=$('openEditor'),preview=$('draftPreview');
  const sheet=$('kbdSheet'),field=$('systemText'),commit=$('commitText');
  const history=[];
  const ready=()=>available()&&!uncertain&&!!draftSession&&!!draftTarget;
  function remember(text){
    history.unshift({text,time:Date.now()});
    if(history.length>20)history.pop();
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
    if(submitting||!ready()||(!value&&!attachments.length))return;
    // A confirmed text draft may follow a shortcut on the same ordered
    // channel. Keep multi-part file batches separate from queued commands.
    if(attachments.length&&(flight||pending.length))return note('请等待上一条输入确认');
    const queue=attachments.map(item=>({item,text:'"'+item.reference+'" '}));
    if(value)queue.push({text:value});
    if(queue.some(part=>!validText(part.text)))return note('文字和每个文件路径需为单行，最长 256 字');
    const target=draftTarget,session=draftSession;
    submitting=true;
    const stop=()=>{submitting=false;syncField()};
    function next(){
      if(target!==draftTarget||session!==draftSession||!submitting)return;
      const part=queue.shift();
      if(!part){
        if(value)remember(value);
        if(!composing&&field.value===value){
          field.value='';
          fitField();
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
  function editDraft(text=''){
    if(!ready()||submitting||composing)return false;
    if(text&&field.value&&field.value!==text){note('请先处理当前草稿');return false}
    if(text)field.value=text;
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
  }
  let composing=false,draftTarget='',draftSession='',submitting=false;
  const drafts=new Map();
  function targetDraft(target,session=draftSession){
    if(target===draftTarget&&session===draftSession)return;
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
    for(const remove of tray.querySelectorAll('button'))remove.disabled=submitting;
    openEditor.disabled=!ready()||submitting;
    const files=attachments.length ? attachments.length+' 个附件' : '';
    const summary=[files,field.value].filter(Boolean).join(' · ');
    openEditor.classList.toggle('has-draft',!!summary);
    const label=summary||'输入文字…';
    if(preview.textContent!==label)preview.textContent=label;
  }
  field.addEventListener('compositionstart',()=>{composing=true;syncField()});
  field.addEventListener('compositionend',()=>{composing=false;syncField()});
  function fitField(){
    if(sheet.inert)return;
    field.style.height='auto';
    field.style.height=Math.min(92,field.scrollHeight)+'px';
  }
  field.oninput=()=>{fitField();syncField()};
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
    bar.before(local);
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
        bar.prepend(clip);
        bar.append(key);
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
    openEditor.setAttribute('aria-expanded',String(open));
    key.setAttribute('aria-expanded',String(open));
    key.classList.toggle('active',open);
  }
  $('fnKey').onpointerdown=e=>e.preventDefault();
  document.addEventListener('pointerdown',e=>{
    if(e.target===field)return;
    if(press&&press.id!==e.pointerId){
      blocked=true;interrupt();e.preventDefault();e.stopPropagation();return;
    }
    if(bar.contains(e.target))return;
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
    if(e.target===field||$('keyboard').contains(e.target))return;
    if(!enabled()||blocked&&e.detail){e.stopImmediatePropagation();return}
    revision++;
  },true);
  addEventListener('blur',interrupt);
  addEventListener('offline',interrupt);
  addEventListener('pagehide',clear);
  document.addEventListener('visibilitychange',()=>{if(document.hidden)interrupt();else refreshGuard()});
  return {toggle,refreshGuard,clear,runShortcut,targetDraft,paste,attachmentBatch,
    editDraft,history:()=>history.map(entry=>({...entry})),clearHistory:()=>{history.length=0}};
}
