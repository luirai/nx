/* Shared data-management views and native bridge coordination. */
'use strict';
window.NXDataTransfer = (() => {
  const pages=new Set(['data-transfer','data-export','data-import','credential-import','credential-done','credential-fill','uninstall','account-transfer','account-fill']);
  const accountPages=new Set(['account-transfer','account-fill']);
  let state=null,context=null,ticket=0;
  let credentialClear=Promise.resolve();
  const authenticatorKey='authenticator-import';
  let authenticator=null;
  const filename=()=>`nx-${new Date().toLocaleDateString('sv-SE')}.nxbackup`;
  const {failure}=window.NXNotifications;
  function reset(c){
    ticket++;
    resetAuthenticator(c);
    state={mode:'encrypted',selected:new Set(c.data.accounts.map(selectionKey)),usage:true,preferences:true,archivedAccounts:null,exportScope:'all',
      password:'',confirm:'',exportStage:'edit',importStage:'choose',file:'',unlock:'',error:'',
      merge:'merge',importSelected:new Set(),keep:true,uninstallStage:'confirm',blocked:false,
      imported:false,openAccounts:false,loadedAccounts:null,attachments:{usage:true,preferences:true},exportFilename:'',exportCount:0,result:null,pending:false,credential:null,fill:null,
      account:blankAccount()};
  }
  function init(params,c){reset(c);window.NXDataDemo?.init(params,c,state);}
  function button(c,text,action,options={}){
    return c.actionButton({content:c.esc(text),action,size:options.small?'small':'large',
      tone:options.danger?'danger':options.secondary?'neutral':'primary',
      confirmation:!!options.confirm,className:options.secondary?'secondary':'',
      attrs:options.disabled?'disabled':''});
  }
  function cancelAuthenticator(c,review){
    if(review?.token)c.api('authenticator_cancel',review.token).catch(()=>{});
  }
  function resetAuthenticator(c){
    cancelAuthenticator(c,authenticator?.review);
    authenticator={review:null,selected:new Set(),working:'',error:'',saved:0};
  }
  const matched=row=>!!row.email&&!row.problem;
  function authenticatorView(c){
    const {review,selected,working,error,saved}=authenticator;
    const picker=button(c,working==='read'?'正在读取…':review?'重选二维码图片':'选择二维码图片',
      'authenticator-choose',{secondary:!!review,disabled:!!working});
    let confirmation='';
    if(review){
      const rows=window.NXComponents.pagedList(c,authenticatorKey,review.rows,row=>{
        const match=matched(row),account=match&&c.data.accounts.find(item=>item.email===row.email);
        const title=match?(account?c.name(account):row.email):row.source;
        const subtitle=match?row.email:row.problem;
        const selectedRow=selected.has(row.id);
        const status=match&&(saved?(selectedRow?'已保存':'已跳过'):row.replaces?'更新':'');
        const checkbox=match&&!saved?c.selectionButton({label:`导入 ${row.email}`,checked:selectedRow,
          action:'authenticator-toggle',email:row.id}):'';
        return `<div class="transfer-account"><span class="transfer-copy"><strong title="${c.esc(title)}">${c.esc(title)}</strong>
          <small title="${c.esc(subtitle)}">${c.esc(subtitle)}</small></span>
          ${status?`<span class="transfer-state">${c.esc(status)}</span>`:''}${checkbox}</div>`;
      },{label:'验证器账号'});
      const outcome=saved
        ? `<div class="authenticator-outcome" role="status">${c.icon('check')}已保存 ${saved} 个验证器</div>`
        : button(c,working==='save'?'正在保存…':selected.size?`保存 ${selected.size} 个验证器`:'保存验证器',
          'authenticator-save',{disabled:!!working||!selected.size});
      confirmation=`<div class="authenticator-review"><div class="authenticator-review-head"><strong>核对账号</strong>
        ${saved?'':`<span class="transfer-state">已选 ${selected.size} / ${review.rows.length} 项</span>`}</div>${rows}${outcome}</div>`;
    }
    const content=`<div class="vault-import authenticator-import" aria-busy="${!!working}">
      <p class="credential-hint">从 Google Authenticator 导出账号后，选齐二维码图片。</p>${picker}
      ${error?`<p class="transfer-error" role="alert">${c.esc(error)}</p>`:''}${confirmation}</div>`;
    return window.NXSettingsContent.disclosure(c,authenticatorKey,'导入手机 2FA',content);
  }
  function setAuthenticatorReview(c,flow,review){
    cancelAuthenticator(c,flow.review);
    flow.review=review;
    flow.saved=0;
    flow.selected=new Set((review?.rows||[]).filter(matched).map(row=>row.id));
    c.ui.collectionPages[authenticatorKey]=1;
  }
  function revealAuthenticatorReview(c,flow){
    const reveal=()=>{
      if(flow!==authenticator||!c.ui.disclosures.has(authenticatorKey))return;
      const card=document.querySelector('#sheet [data-disclosure="authenticator-import"]');
      const review=card?.querySelector('.authenticator-review'),viewport=card?.closest('.sheet-body');
      if(!review||!viewport)return;
      if(card.__nxDisclosureOwned){requestAnimationFrame(reveal);return;}
      const bounds=review.getBoundingClientRect(),visible=viewport.getBoundingClientRect();
      const overflow=Math.min(bounds.bottom-visible.bottom+8,bounds.top-visible.top-8);
      if(overflow>0)viewport.scrollBy({top:overflow,behavior:window.NXMotion?.enabled()?'smooth':'instant'});
    };
    requestAnimationFrame(reveal);
  }
  async function readAuthenticator(c){
    const flow=authenticator;
    let reviewed=false;
    flow.working='read';flow.error='';c.render();
    try{
      const result=await c.browserDialog(()=>c.api('authenticator_choose'));
      if(flow!==authenticator){cancelAuthenticator(c,result);return;}
      if(result?.cancelled)return;
      if(!result?.ok)throw result;
      setAuthenticatorReview(c,flow,result);
      reviewed=true;
    }catch(error){
      if(flow!==authenticator)return;
      setAuthenticatorReview(c,flow,null);
      flow.error=failure(error,'二维码读取失败');
    }finally{
      if(flow===authenticator){
        flow.working='';c.disclose(c.render);
        if(reviewed)revealAuthenticatorReview(c,flow);
      }
    }
  }
  async function saveAuthenticator(c){
    const flow=authenticator;
    flow.working='save';flow.error='';c.render();
    try{
      const selections=flow.review.rows.filter(row=>flow.selected.has(row.id)).map(({id,email})=>({id,email}));
      const result=await c.api('authenticator_commit',{token:flow.review.token,selections});
      if(flow!==authenticator)return;
      if(!result?.ok)throw result;
      flow.saved=result.imported;flow.review.token=null;
      await c.refresh();
    }catch(error){if(flow===authenticator)flow.error=failure(error,'保存失败');}
    finally{if(flow===authenticator){flow.working='';c.disclose(c.render);}}
  }
  function option(c,title,note,key,checked,row=false,disabled=false){
    const toggle=window.NXComponents.switchButton({label:title,checked:checked===true,key,action:'transfer-toggle',
      attrs:`data-email="${key}" ${disabled?'disabled':''}`});
    return `<div class="transfer-option"><span class="transfer-copy"><strong>${c.esc(title)}</strong></span>
      ${note?`<small>${c.esc(note)}</small>`:''}${toggle}</div>`;
  }
  const field=(c,id,label,value,autocomplete='new-password')=>window.NXComponents.secretField(id,label,value,autocomplete);
  function drawer(open,html){
    return `<div class="transfer-drawer" ${open?'':'inert'}><div>${html}</div></div>`;
  }
  function error(){return `<p id="transfer-error" class="transfer-error" role="alert" ${state.error?'':'hidden'}>${window.NXComponents.esc(state.error)}</p>`;}
  const selectionKey=a=>a.selection_key||a.email;
  function exportAccounts(c){
    return c.data.accounts.concat(state.archivedAccounts||[]);
  }
  function visibleExportAccounts(rows){
    return state.exportScope==='archived'?rows.filter(a=>a.archived):rows;
  }
  function selectedAccounts(c){return exportAccounts(c).filter(a=>state.selected.has(selectionKey(a)));}
  function toggleRows(rows){
    const keys=rows.map(selectionKey);
    const clear=keys.every(key=>state.selected.has(key));
    for(const key of keys)clear?state.selected.delete(key):state.selected.add(key);
  }
  function validPassword(){const size=[...state.password].length;return size>=8&&size<=128&&state.password===state.confirm;}
  function packageRows(c){
    return `<div class="transfer-facts surface-card"><div><span>账号资料</span><strong>${state.exportCount} 个账号</strong></div><div><span>用量与额度</span><strong>${state.usage?'已包含':'未包含'}</strong></div><div><span>通用设置</span><strong>${state.preferences?'已包含':'未包含'}</strong></div></div>`;
  }
  function outcome(c,heading,description,details='',working=false){
    return `<div class="transfer-outcome"><div class="confirm-mark">${c.icon(working?'refresh':'check',working?'spinner':'')}</div><h3>${c.esc(heading)}</h3><p>${c.esc(description)}</p></div>${details}`;
  }
  function exportConfirm(c,single){
    return `<div class="inline-confirm export-confirm surface-card"><span>明文 JSON 含登录令牌，持有文件的人可能登录这些账号。请仅存于可信位置。</span>
      ${button(c,'取消','export-cancel',{secondary:true,small:true})}
      ${button(c,single?'确认导出凭据':'确认导出明文',single?'account-transfer-confirm':'export-confirm',{danger:true,small:true})}</div>`;
  }
  function exportView(c){
    let body='',foot='';
    if(state.exportStage==='working'){
      body=outcome(c,'正在导出',state.mode==='plaintext'?'正在保存明文 JSON…':'正在加密账号与所选记录…','',true);
      foot=button(c,'正在导出…','export-save',{disabled:true});
    }else if(state.exportStage==='done'){
      body=outcome(c,'备份已导出','在另一台电脑的 nx 中选择“导入备份”。',`<div class="transfer-file-note surface-card">${c.icon('archive')}<span>${c.esc(state.exportFilename||filename())}</span></div>${packageRows(c)}`);
      foot=button(c,'完成','transfer-finish');
    }else{
      const rows=exportAccounts(c),chosen=rows.filter(a=>state.selected.has(selectionKey(a)));
      const archived=rows.filter(a=>a.archived),archivedSelected=chosen.filter(a=>a.archived).length;
      const archiveCheck=archivedSelected===archived.length?!!archived.length:archivedSelected?'mixed':false;
      const visible=visibleExportAccounts(rows);
      const allVisibleSelected=visible.length&&visible.every(a=>state.selected.has(selectionKey(a)));
      const archiveNote=state.archivedAccounts===null?'正在读取…':archived.length?`${archived.length} 个账号`:'暂无归档账号';
      const accounts=window.NXComponents.pagedList(c,'transfer-accounts',visible,a=>`<div class="transfer-account collection-row">
        <span class="transfer-copy"><strong title="${c.esc(c.name(a))}">${c.esc(c.name(a))}</strong><small title="${c.esc(a.email)}">${c.esc(a.email)}</small></span>
        ${a.archived?'<span class="transfer-state">已归档</span>':''}
        ${c.selectionButton({label:'导出 '+c.name(a),checked:state.selected.has(selectionKey(a)),action:'export-account',email:selectionKey(a)})}</div>`,{label:'导出账号',empty:'暂无账号'});
      const scope=archived.length?c.segmented({label:'账号范围',action:'export-scope',options:[['all','全部'],['archived','已归档']],value:state.exportScope,className:'compact'}):'<span>昵称、会员信息与登录状态</span>';
      const chooser=`<div class="transfer-select-head">${scope}${button(c,allVisibleSelected?'取消全选':'全选','export-all',{small:true,secondary:true,disabled:!visible.length})}</div>${accounts}`;
      const plain=state.mode==='plaintext', picking=state.openAccounts;
      body=`<div class="transfer-stack">
        ${c.segmented({label:'导出格式',action:'export-mode',options:[['encrypted','加密备份'],['plaintext','无密码导出']],value:state.mode,className:'transfer-mode'})}
        <section class="surface-card transfer-group">
          <button class="transfer-line" data-action="export-pick" aria-expanded="${picking}">已选 ${chosen.length} 个账号<span>调整 ${c.icon('chevron')}</span></button>
          ${drawer(picking,`<div class="transfer-picklist">${chooser}</div>`)}
        </section>
        ${drawer(!picking,`<section class="surface-card transfer-group">
          ${option(c,'已归档账号',archiveCheck==='mixed'?`已选 ${archivedSelected} 个`:archiveNote,'archived',archiveCheck,true,!archived.length)}
          ${option(c,'用量与额度','','usage',state.usage)}
          ${option(c,'通用设置','','preferences',state.preferences)}
        </section>
        ${drawer(!plain,`<div class="transfer-passwords">${field(c,'backup-password','备份密码',state.password)}${field(c,'backup-confirm','确认密码',state.confirm)}</div>`)}
        <p class="transfer-tip">${c.icon(plain?'info':'shield')}${plain?'明文 JSON 含登录令牌，请仅存于可信位置。':'密码需 8–128 位，导入备份时使用。'}</p>`)}
      </div>${error()}`;
      foot=plain&&state.confirmExport?exportConfirm(c,false):picking?button(c,'完成选择','export-pick'):button(c,plain?'导出明文 JSON':'导出加密备份','export-save',{disabled:!chosen.length||(!plain&&!validPassword())});
    }
    return {title:'导出数据',body,foot,cls:'transfer-body',footClass:'transfer-footer'};
  }
  function importCounts(c){
    const rows=(state.loadedAccounts||[]).filter(a=>state.importSelected.has(selectionKey(a)));
    return {rows,added:rows.filter(a=>!a.duplicate).length,merged:rows.filter(a=>a.duplicate).length};
  }
  function importView(c){
    let body='',foot='';
    if(state.importStage==='choose'){
      body=`<section class="surface-card transfer-group transfer-file-types">
        <div>${c.icon('shield')}<span>加密备份<small>.nxbackup · 输入密码后预览</small></span></div>
        <div>${c.icon('archive')}<span>明文备份或登录凭据<small>.json · 直接预览</small></span></div>
      </section><p class="transfer-tip">确认导入前，不会更改本机账号。</p>${error()}`;
      foot=button(c,'导入已有凭据','import-credential-open',{secondary:true})+button(c,'选择文件','import-file');
    }else if(state.importStage==='unlock'){
      body=`<p class="section-note">输入密码以查看备份内容。</p><div class="transfer-file-note surface-card">${c.icon('archive')}<span>${c.esc(state.file)}</span></div><button class="control secondary control--small" data-action="import-file">重新选择</button><div class="transfer-passwords">${field(c,'backup-unlock','备份密码',state.unlock,'current-password')}</div><p id="transfer-password-help" class="section-note">使用导出这份备份时设置的密码。</p>${error()}`;
      foot=button(c,'解锁预览','import-unlock',{disabled:!state.unlock});
    }else if(state.importStage==='review'){
      const f=(state.loadedAccounts||[]),totals=importCounts(c);
      const chooser=window.NXComponents.pagedList(c,'import-accounts',f,a=>`<div class="transfer-account collection-row"><span class="transfer-copy"><strong title="${c.esc(c.name(a))}">${c.esc(c.name(a))}</strong><small title="${c.esc(a.email)}">${c.esc(a.email)}</small></span><span class="transfer-state">${a.archived?'已归档':c.esc(a.plan||'')} ${a.duplicate?'已存在':'新增'}</span>${c.selectionButton({label:'导入 '+c.name(a),checked:state.importSelected.has(selectionKey(a)),action:'import-account',email:selectionKey(a)})}</div>`,{label:'导入账号'});
      body=`<div class="transfer-stack"><div class="transfer-select-head">已选 ${state.importSelected.size} / ${f.length} 个账号${button(c,'重新选择','import-file',{small:true,secondary:true})}</div>
        <div class="surface-card transfer-group transfer-picklist">${chooser}</div>
        ${(state.issues||[]).map(issue=>`<p class="section-note">${c.esc(issue.problem||issue.message||'无法识别的记录已跳过')}</p>`).join('')}</div>
        <section class="transfer-merge"><h3 class="section-heading">重复账号</h3>${c.segmented({label:'重复账号处理',action:'import-merge',options:[['merge','合并更新'],['skip','跳过已有']],value:state.merge,className:'compact'})}<p class="section-note">${state.merge==='merge'?'保留现有昵称，补充缺失资料；用量按日期合并，重复记录保留较新的一份。':'仅导入此设备尚未保存的账号。'}</p></section>
        ${state.attachments.usage||state.attachments.preferences?`<div class="transfer-card surface-card">${state.attachments.usage?option(c,'用量与额度','历史统计与最近一次额度记录','usage',state.usage):''}${state.attachments.preferences?option(c,'通用设置','外观、通知与接续消息','preferences',state.preferences):''}</div>`:''}${error()}`;
      const n=totals.added+(state.merge==='merge'?totals.merged:0);
      foot=button(c,`确认导入 ${n} 个账号`,'import-start',{confirm:true,disabled:!n});
    }else if(state.importStage==='working'){
      body=outcome(c,'正在导入','正在保存账号与记录…','',true);
      foot=button(c,'正在导入…','import-start',{disabled:true});
    }else{
      const n=state.result||importCounts(c),needs=state.result?.needs_login??n.rows.filter(a=>a.needsLogin).length;
      body=outcome(c,'导入完成',`新增 ${n.added} 个账号${state.merge==='merge'&&n.merged?`，合并 ${n.merged} 个账号资料`:''}。`,
        `<div class="transfer-facts surface-card"><div><span>用量与额度</span><strong>${state.result?.usage_count!=null?(state.result.usage_count?`${state.result.usage_count} 个账号`:'未变更'):(state.usage?'已恢复':'未导入')}</strong></div><div><span>通用设置</span><strong>${(state.result?.preferences_applied??state.preferences)?'已恢复':'未导入'}</strong></div></div>${needs?`<p class="section-note">${needs} 个账号需要重新登录，可在账号详情中继续。</p>`:''}`);
      foot=button(c,'查看账号','import-finish');
    }
    return {title:'导入备份',body,foot,cls:'transfer-body',footClass:'transfer-footer'};
  }
  function credentialView(c){
    const {accounts,issues,working,error,added}=state.credential;
    const chooser=button(c,working==='read'?'正在读取…':accounts?'重选 JSON 文件':'选择 JSON 文件','import-credential-choose',
      {secondary:!!accounts,disabled:!!working});
    let body,foot;
    if(added!==null){
      body=`<div class="transfer-card surface-card credential-status">${outcome(c,'凭据导入完成',`新增 ${added} 个账号。`)}</div>`;
      foot=button(c,'查看账号','import-finish');
    }else if(working==='read'){
      body=`<div class="transfer-card surface-card credential-status">${outcome(c,'选择登录凭据','可同时选择多个 JSON 文件。','',true)}</div>`;
      foot=chooser;
    }else if(accounts){
      const rows=window.NXComponents.pagedList(c,'credential-accounts',accounts,row=>
        `<div class="transfer-account collection-row"><span class="transfer-copy"><strong title="${c.esc(row.email)}">${c.esc(row.email)}</strong><small title="${c.esc(row.source)}">${c.esc(row.source)}</small></span></div>`,
        {label:'识别成功的账号',empty:'没有可导入的凭据'});
      body=`<section><h3 class="section-heading">识别成功 ${accounts.length} 个账号</h3><div class="transfer-card surface-card credential-list">${rows}</div></section>`;
      foot=chooser+button(c,working==='save'?'正在导入…':'全部导入','import-credential-save',
        {disabled:!!working||!accounts.length});
    }else{
      body=error?'':'<div class="transfer-card surface-card credential-status"><p class="section-note">可同时选择多个 JSON 文件。</p></div>';
      foot=chooser;
    }
    if(issues.length){
      const rows=window.NXComponents.pagedList(c,'credential-issues',issues,row=>{
        const title=row.email?`${row.email} · ${row.source}`:row.source;
        return `<div class="transfer-account collection-row"><span class="transfer-copy"><strong title="${c.esc(title)}">${c.esc(title)}</strong><small title="${c.esc(row.problem)}">${c.esc(row.problem)}</small></span></div>`;
      },{label:'跳过的凭据'});
      body+=`<section><h3 class="section-heading">跳过 ${issues.length} 项</h3><div class="transfer-card surface-card credential-list">${rows}</div></section>`;
    }
    if(error)body+=`<div class="transfer-card surface-card credential-status"><p class="transfer-error" role="alert">${c.esc(error)}</p></div>`;
    return {title:'导入已有凭据',body,foot,cls:'transfer-body credential-body',footClass:'transfer-footer'};
  }
  async function chooseCredentials(c){
    const flow=state.credential;
    flow.working='read';flow.error='';c.render();
    let cancelled=false;
    try{
      await credentialClear;
      const result=await c.api('credential_import_choose');
      if(flow!==state.credential)return;
      if(!result?.ok)throw result;
      if(result.cancelled){cancelled=!flow.accounts;return;}
      flow.accounts=result.accounts;flow.issues=result.issues;
      c.ui.collectionPages['credential-accounts']=c.ui.collectionPages['credential-issues']=1;
    }catch(error){
      if(flow===state.credential){
        flow.accounts=null;flow.issues=[];
        const formatError=error?.error;
        flow.error=['JSON 格式无效','登录凭据 JSON 格式无效'].includes(formatError)
          ?formatError:failure(error,'凭据读取失败');
      }
    }
    finally{
      if(flow===state.credential){
        flow.working='';
        if(cancelled)c.back();
        else c.render();
      }
    }
  }
  async function saveCredentials(c){
    const flow=state.credential;
    flow.working='save';flow.error='';c.render();
    let saved=false;
    try{
      const result=await c.api('credential_import_save');
      if(flow!==state.credential)return;
      if(!result?.ok)throw result;
      flow.added=result.added;flow.emails=result.emails||[];
      flow.issues=flow.issues.concat(result.issues);
      c.ui.collectionPages['credential-issues']=1;
      await c.refresh();
      saved=true;
    }catch(error){if(flow===state.credential)flow.error=failure(error,'导入失败');}
    finally{
      if(flow===state.credential){
        flow.working='';
        if(saved&&c.ui.page==='credential-import')c.show('credential-done',null,false);
        else c.render();
      }
    }
  }
  async function readFillClipboard(c){
    const fill=state.fill;
    if(!fill||fill.working)return;
    fill.error='';fill.working='clipboard';c.render();
    try{
      const text=await c.api('read_account_clipboard');
      if(fill!==state.fill)return;
      if(!text)throw new Error('剪贴板里没有文字');
      fill.text=String(text).slice(0,65536);
    }catch(error){if(fill===state.fill)fill.error=failure(error,'剪贴板读取失败');}
    finally{if(fill===state.fill){fill.working='';c.render();}}
  }
  async function previewFill(c){
    const fill=state.fill;
    if(!fill||fill.working)return;
    fill.working='preview';fill.error='';c.render();
    try{
      const result=await c.api('vault_fill_preview',{text:fill.text,replace:!!fill.replace});
      if(fill!==state.fill)return;
      if(!result?.ok)throw result;
      fill.rows=result.rows||[];fill.errors=result.errors||[];fill.totals=result;fill.stage='review';
      for(const id of ['credential-fill-rows','credential-fill-invalid','credential-fill-skipped'])c.ui.collectionPages[id]=1;
    }catch(error){if(fill===state.fill)fill.error=failure(error,'匹配未完成');}
    finally{if(fill===state.fill){fill.working='';c.render();}}
  }
  async function applyFill(c){
    const fill=state.fill;
    if(!fill||fill.working)return;
    fill.working='apply';fill.error='';c.render();
    try{
      const result=await c.api('vault_fill_apply',{text:fill.text,replace:!!fill.replace});
      if(fill!==state.fill)return;
      if(!result?.ok)throw result;
      fill.result=result;fill.stage='done';
      await c.refresh();
    }catch(error){if(fill===state.fill)fill.error=failure(error,'补全未完成');}
    finally{if(fill===state.fill){fill.working='';c.render();}}
  }
  function credentialEntry(c,email){
    return (c.data.vault||[]).find(item=>item&&String(item.email||'').toLowerCase()===String(email||'').toLowerCase())||null;
  }
  // Credentials imported as JSON never carry the login password or a 2FA seed.
  function pendingFillAccounts(c,emails){
    return (emails||[]).filter(email=>{
      const entry=credentialEntry(c,email);
      return !entry||!entry.has_password||!entry.has_secret;
    });
  }
  function formCard(c,label,content,cardClass='credential-status'){
    return `<section><h3 class="section-heading">${c.esc(label)}</h3><div class="transfer-card surface-card ${cardClass}">${content}</div></section>`;
  }
  function credentialDoneView(c){
    const flow=state.credential||{added:0,emails:[]};
    const pending=pendingFillAccounts(c,flow.emails);
    const body=`<div class="transfer-card surface-card credential-status">${outcome(c,'凭据导入完成',`新增 ${flow.added||0} 个账号。`)}</div>`+
      (pending.length?`<p class="section-note">有 ${pending.length} 个账号待补全账密与 2FA。</p>`:'');
    const foot=button(c,'查看账号','import-finish',{secondary:!!pending.length})+
      (pending.length?button(c,'导入账密 2FA','credential-fill-open'):'');
    return {title:'凭据导入完成',body,foot,cls:'transfer-body credential-body',footClass:'transfer-footer'};
  }
  function fillDraft(){
    return state.fill??(state.fill={stage:'input',text:'',rows:[],errors:[],totals:null,replace:false,working:'',error:'',result:null});
  }
  function fillStatus(row){
    if(!row.account)return row.problem||'没有这个账号';
    const name=field=>field==='password'?'密码':'2FA';
    const kept=row.kept.length?`保留已有${row.kept.map(name).join('、')}`:'';
    if(!row.fills.length)return kept?`已完整，${kept}`:'已完整，无需补全';
    const filled=`补全${row.fills.map(name).join('、')}`;
    return kept?`${filled} · ${kept}`:filled;
  }
  function fillRows(c,rows,key,label,empty){
    return window.NXComponents.pagedList(c,key,rows,row=>
      `<div class="transfer-account collection-row"><span class="transfer-copy"><strong title="${c.esc(row.email||`第 ${row.line} 行`)}">${c.esc(row.email||`第 ${row.line} 行`)}</strong><small>${c.esc(fillStatus(row))}</small></span></div>`,
      {label,empty});
  }
  function credentialFillView(c){
    const fill=fillDraft();
    const working=!!fill.working;
    const input=fill.stage!=='review'&&fill.stage!=='done';
    let body,foot;
    if(fill.stage==='done'){
      const result=fill.result||{};
      body=`<div class="transfer-card surface-card credential-status">${outcome(c,'补全完成',`已补全 ${result.written||0} 个账号。`,
        `<div class="transfer-facts surface-card"><div><span>密码</span><strong>${result.password||0} 项</strong></div><div><span>2FA 密钥</span><strong>${result.secret||0} 项</strong></div></div>`)}</div>`;
      foot=button(c,'完成','transfer-finish');
    }else if(fill.stage==='review'){
      const totals=fill.totals||{matched:0,unmatched:0,filling:0,complete:0};
      const accountRows=fill.rows.filter(row=>row.account),skipped=fill.rows.filter(row=>!row.account);
      const replaceRow=`<div class="transfer-option"><span class="transfer-copy"><strong>覆盖已有密码与 2FA</strong>
        <small>默认保留已有资料</small></span>${c.selectionButton({
          label:'覆盖已有密码与 2FA',checked:!!fill.replace,action:'credential-fill-replace',email:'replace'})}</div>`;
      body=formCard(c,`匹配成功 ${totals.matched} 个账号 · 未匹配 ${totals.unmatched} 行`,
        fillRows(c,accountRows,'credential-fill-rows','匹配结果','没有匹配到已有账号'),'credential-list')+
        (fill.errors.length?formCard(c,`${fill.errors.length} 行无法识别`,
          fillRows(c,fill.errors,'credential-fill-invalid','无法识别的行',''),'credential-list'):'')+
        (skipped.length?formCard(c,`${skipped.length} 行未匹配`,
          fillRows(c,skipped,'credential-fill-skipped','未匹配的行',''),'credential-list'):'')+
        `<div class="transfer-card surface-card">${replaceRow}</div>`+
        (fill.error?`<div class="transfer-card surface-card credential-status"><p class="transfer-error" role="alert">${c.esc(fill.error)}</p></div>`:'');
      foot=button(c,'返回修改','credential-fill-back',{secondary:true})+
        button(c,working?'正在补全…':`确认补全 ${totals.filling} 个账号`,'credential-fill-save',
          {disabled:working||!totals.filling});
    }else{
      // The rounded card is the input surface itself: one field, no nested panels.
      body=`<div class="transfer-card surface-card credential-fill-draft">
        <textarea class="field" id="fill-text" spellcheck="false" aria-label="账号资料"
          aria-describedby="fill-error" placeholder="邮箱----密码----2FA，每行一个账号">${c.esc(fill.text)}</textarea>
        <p id="fill-error" class="transfer-error" role="alert"${fill.error?'':' hidden'}>${c.esc(fill.error||'')}</p>
      </div>`;
      foot=button(c,'读取剪贴板','credential-fill-clipboard',{secondary:true,disabled:working})+
        button(c,working?'正在匹配…':'匹配账号','credential-fill-preview',{disabled:working||!fill.text.trim()});
    }
    return {title:'导入账密 2FA',body,foot,
      cls:`transfer-body credential-body${input?' credential-fill-body':''}`,footClass:'transfer-footer'};
  }
  // One account, entered from its own detail page: the page always names the
  // account it works on and only ever touches that one.
  function blankAccount(){
    return {stage:'input',text:'',working:'',error:'',notice:'',password:false,secret:false,exportEmail:null};
  }
  function accountDraft(c){
    if(!state)reset(c);
    return state.account??(state.account=blankAccount());
  }
  function targetAccount(c){
    return (c.data.accounts||[]).find(item=>item.email===c.ui.email)||null;
  }
  function accountTarget(c,a){
    return `<section class="card transfer-card account-target">${c.accountIdentity(a)}${a.email===c.data.current?'<span class="current-chip">当前</span>':''}</section>`;
  }
  function accountRow(c,action,label,symbol,disabled=false,open){
    return `<button class="transfer-line" data-action="${action}" ${disabled?'disabled':''}
      ${open===undefined?'':`aria-expanded="${open}"`}>
      ${c.icon(symbol)}${label}<span>${disabled?'未录入':c.icon('chevron')}</span></button>`;
  }
  function accountNotice(c){
    const draft=accountDraft(c);
    if(draft.error)return `<p class="transfer-error account-notice" role="alert">${c.esc(draft.error)}</p>`;
    return draft.notice?`<p class="account-notice" role="status">${c.esc(draft.notice)}</p>`:'';
  }
  function accountTransferView(c){
    const a=targetAccount(c);
    if(!a)return {title:'导入与导出',cls:'transfer-body',body:'<p class="section-note">这个账号已不在列表中。</p>'};
    const entry=window.NXVault.find(c.data,a.email);
    const material=!!(entry&&(entry.has_password||entry.has_secret));
    const draft=accountDraft(c),update=draft.drawer==='update',edit=draft.drawer==='edit';
    const ready=a.credential_ready===true;
    const status=ready?'已保存':a.credential_ready===false?'未保存':'';
    const cancel=button(c,'取消','account-transfer-cancel',{secondary:true,small:true});
    const body=`<div class="transfer-stack ${draft.drawer?'is-editing':''}">
      ${accountTarget(c,a)}
      <section class="surface-card transfer-group">
        <h3>登录凭据<span>${status}</span></h3>
        ${ready?state.confirmExport?exportConfirm(c,true):accountRow(c,'account-transfer-credential','导出凭据 JSON','download'):''}
        ${accountRow(c,'account-transfer-update','更新登录凭据','refresh',false,update)}
        ${drawer(update,`<div class="transfer-form">
          <textarea id="account-json" class="field" aria-label="登录凭据 JSON" placeholder="粘贴登录凭据 JSON" spellcheck="false">${c.esc(draft.json||'')}</textarea>
          <div>${button(c,'选择文件','account-transfer-import',{small:true,secondary:true})}${cancel}
          ${button(c,'更新','account-transfer-apply',{small:true,disabled:!draft.json?.trim()})}</div></div>`)}
      </section>
      <section class="surface-card transfer-group">
        <h3>账密与 2FA</h3>
        ${accountRow(c,'account-transfer-copy','复制账密与 2FA','copy',!material)}
        ${accountRow(c,'account-transfer-save','导出文本','download',!material)}
        ${accountRow(c,'account-fill-open',material?'编辑账密':'导入账密','edit',false,edit)}
        ${drawer(edit,`<div class="transfer-form">
          ${field(c,'account-password','登录密码',draft.pwd)}
          ${field(c,'account-secret','2FA 密钥',draft.seed,'off')}
          <div>${button(c,'粘贴识别','account-fill-clipboard',{small:true,secondary:true})}${cancel}
          ${button(c,'保存','account-fill-save',{small:true,disabled:!draft.pwd&&!draft.seed})}</div></div>`)}
      </section>${accountNotice(c)}</div>`;
    return {title:'导入与导出',body,cls:'transfer-body account-transfer-body'};
  }
  function accountFillView(c){
    const a=targetAccount(c);
    if(!a)return {title:'导入账密 2FA',cls:'transfer-body',body:'<p class="section-note">这个账号已不在列表中。</p>'};
    const draft=accountDraft(c),working=!!draft.working;
    if(draft.stage==='done'){
      const fields=[draft.password?'密码':'',draft.secret?'2FA':''].filter(Boolean).join(' 与 ');
      return {title:'导入账密 2FA',cls:'transfer-body credential-body',
        body:`<div class="transfer-card surface-card credential-status">${outcome(c,'已保存',fields||'密码与 2FA')}</div>`,
        foot:button(c,'完成','account-fill-finish')};
    }
    const body=`${accountTarget(c,a)}<div class="transfer-card surface-card credential-fill-draft">
        <textarea class="field" id="account-fill-text" spellcheck="false" aria-label="账号资料"
          aria-describedby="account-fill-error" placeholder="邮箱----密码----2FA">${c.esc(draft.text)}</textarea>
        <p id="account-fill-error" class="transfer-error" role="alert"${draft.error?'':' hidden'}>${c.esc(draft.error||'')}</p>
      </div>`;
    const foot=button(c,'读取剪贴板','account-fill-clipboard',{secondary:true,disabled:working})+
      button(c,working?'正在保存…':'保存到账号','account-fill-save',{disabled:working||!draft.text.trim()});
    return {title:'导入账密 2FA',body,foot,cls:'transfer-body account-fill-body',footClass:'transfer-footer'};
  }
  async function accountRun(c,method,payload,done){
    const draft=accountDraft(c);
    if(draft.working)return;
    draft.working=method;draft.error='';draft.notice='';c.render();
    try{
      const result=await c.api(method,payload);
      if(accountDraft(c)!==draft)return;
      if(result?.cancelled)return;
      if(!result?.ok)throw result;
      await done(result);
    }catch(error){if(accountDraft(c)===draft)draft.error=failure(error,'操作失败');}
    finally{
      if(accountDraft(c)===draft){
        draft.working='';
        if(accountPages.has(c.ui.page))c.render();
      }
    }
  }
  async function readAccountClipboard(c){
    const draft=accountDraft(c);
    if(draft.working)return;
    draft.error='';draft.notice='';draft.working='clipboard';c.render();
    try{
      const text=await c.api('read_account_clipboard');
      if(accountDraft(c)!==draft)return;
      if(!text)throw new Error('剪贴板里没有文字');
      if(draft.drawer==='edit'){
        const line=String(text).trim();
        const named=/^[^|\t]*@[^|\t]*(?:----|\||\t)|^(邮箱|账号|email)[:：]/i.test(line);
        const {fields,problem}=window.NXVault.readDelivery(named?line:c.ui.email+'|'+line.replace(/----/g,'|'));
        if(fields.email.toLowerCase()!==c.ui.email.toLowerCase())throw Error('邮箱与当前账号不一致');
        if(problem&&!(problem==='缺少密码'&&fields.material))throw Error(problem);
        draft.pwd=fields.password;draft.seed=fields.material;
        document.getElementById('account-password').value=draft.pwd;
        document.getElementById('account-secret').value=draft.seed;
      }else draft.text=String(text).slice(0,8192);
    }catch(error){if(accountDraft(c)===draft)draft.error=failure(error,'剪贴板读取失败');}
    finally{if(accountDraft(c)===draft){draft.working='';c.render();}}
  }
  function uninstallView(c){
    let body='',foot='';
    if(state.uninstallStage==='working'){
      body=outcome(c,'正在卸载','正在退出程序并清理应用文件…','',true);
      foot=button(c,'正在卸载…','uninstall-start',{disabled:true});
    }else if(state.uninstallStage==='done'){
      body=outcome(c,'卸载完成',state.keep?'账号与数据已保留。重新安装到原位置后可继续使用。':'程序及此设备上的 nx 数据已移除。');
      foot=button(c,'关闭','uninstall-finish');
    }else{
      const blocked=state.blocked||!!(c.data.operation||c.data.adding||c.data.reauth||['switching','resuming'].includes(c.data.resume?.phase));
      body=`<section class="update-identity uninstall-identity">${c.brandMark('update-mark')}<h3 class="update-brand">nx</h3><p class="update-version">当前版本 ${c.esc(c.config.version)}</p></section><p class="section-note">卸载后将退出程序，清理应用文件、旧版本与开机启动项。</p><div class="transfer-card surface-card">${option(c,'保留账号与数据','再次安装时可继续使用','keep',state.keep)}</div><p class="section-note ${state.keep?'':'transfer-danger'}">${state.keep?'保留账号、用量记录及设置。':`将删除此设备保存的${c.ui.uninstallOnly?'全部':' '+c.data.accounts.length+' 个'}账号、用量记录及设置。`}</p>${error()}${blocked?'<p class="transfer-error" role="status">请先完成当前的切号、登录或更新。</p>':''}`;
      foot=button(c,'取消','back',{secondary:true})+button(c,state.keep?'确认卸载':'卸载并删除数据','uninstall-start',{confirm:true,danger:!state.keep,disabled:blocked});
    }
    return {title:'卸载 nx',body,foot,cls:'transfer-body uninstall-body',footClass:'transfer-footer'};
  }
  function view(page,c){
    if(!pages.has(page))return null;
    context=c;if(!state)reset(c);
    if(page==='data-export')return exportView(c);
    if(page==='data-import')return importView(c);
    if(page==='credential-import')return credentialView(c);
    if(page==='credential-done')return credentialDoneView(c);
    if(page==='credential-fill')return credentialFillView(c);
    if(page==='account-transfer')return accountTransferView(c);
    if(page==='account-fill')return accountFillView(c);
    if(page==='uninstall')return uninstallView(c);
    return {title:'导入与导出',cls:'transfer-body',body:`<div class="settings-content">
      ${c.settingsGroup('备份',c.link('导出备份','transfer-export')+c.link('导入备份','transfer-import'))}
      ${c.settingsGroup('账号资料',window.NXVault.imports(c)+authenticatorView(c))}
      ${c.settingsGroup('诊断',c.link('导出脱敏体检报告','diagnostics-export',{symbol:'exportTray'}))}
      ${c.ui.diagnosticsPath?`<p class="transfer-file-note surface-card" role="status">${c.icon('check')}<span>已导出到 ${c.esc(c.ui.diagnosticsPath)}</span></p>`:''}
    </div>`};
  }
  function busy(page){return pages.has(page)&&!!(state?.pending||page==='credential-import'&&state?.credential?.working||page==='credential-fill'&&state?.fill?.working||page==='data-export'&&state?.exportStage==='working'||page==='data-import'&&state?.importStage==='working'||page==='uninstall'&&state?.uninstallStage==='working'||accountPages.has(page)&&state?.account?.working);}
  function clearPasswords(){
    if(!state)return;
    state.password=state.confirm=state.unlock='';
    for(const id of ['backup-password','backup-confirm','backup-unlock']){
      const input=document.getElementById(id);
      if(input){input.type='password';input.value='';input.removeAttribute('value');}
    }
  }
  function clearFill(){
    if(!state)return;
    state.fill=null;
    const field=document.getElementById('fill-text');
    if(field)field.value='';
  }
  function clearAccountDraft(){
    if(!state?.account)return;
    state.account=blankAccount();
    for(const input of document.querySelectorAll('#account-json,#account-password,#account-secret')){
      if(input.tagName==='INPUT')input.type='password';
      input.value='';input.removeAttribute('value');input.textContent='';
    }
    const field=document.getElementById('account-fill-text');
    if(field)field.value='';
  }
  function leave(page,next,c){
    if(!pages.has(page)||page===next||!state)return;
    state.confirmExport=null;
    clearPasswords();
    if(page==='data-transfer')resetAuthenticator(c);
    if(page==='credential-import')credentialClear=c.api('credential_import_clear').catch(()=>{});
    if(page==='credential-fill')clearFill();
    if(accountPages.has(page))clearAccountDraft();
    if(page==='data-import'){
      ticket++;state.loadedAccounts=null;state.file='';state.importSelected.clear();state.importStage='choose';
      c.api('backup_clear').catch(()=>{});
    }
  }
  function hidden(page,c){if(busy(page)){clearPasswords();clearFill();clearAccountDraft();}else leave(page,null,c);}
  async function perform(c,key,page,method,args=[],done=null){
    const previous=state[key],current=++ticket;
    state[key]='working';state.error='';c.render();
    try{
      const result=await c.api(method,...args).catch(async error=>{
        if(error?.code==='bridge_result_unknown'&&error.requestId&&['backup_import','backup_export'].includes(method)){
          const receipt=await c.api('get_request_status',error.requestId).catch(()=>null);
          if(receipt?.ok)return receipt;
        }
        throw error;
      });
      if(current!==ticket)return;
      if(!result?.ok)throw result;
      if(result.cancelled){state[key]=previous;c.render();return;}
      done?.(result);state[key]='done';
      await c.refresh();
    }catch(error){
      if(error?.code==='bridge_result_unknown')await c.refresh();
      if(current!==ticket)return;
      state[key]=previous;state.error=failure(error,'操作失败');
    }
    if(c.ui.page===page)c.render();
  }
  function review(result){
    state.loadedAccounts=result.accounts;
    state.importSelected=new Set(result.accounts.map(selectionKey));
    state.issues=result.issues||[];
    state.attachments={usage:!!result.usage,preferences:!!result.preferences};
    state.usage=!!result.usage;state.preferences=!!result.preferences;
    state.importStage='review';state.unlock='';
  }
  async function choose(c){
    const current=++ticket;state.error='';state.pending=true;c.render();
    try{
      if(state.importStage!=='choose'){
        clearPasswords();state.loadedAccounts=null;state.importSelected.clear();state.importStage='choose';state.file='';
        await c.api('backup_clear');
        if(current!==ticket)return;
      }
      const result=await c.api('backup_choose');
      if(current!==ticket)return;
      if(!result?.ok)throw result;
      if(result.cancelled)return;
      state.file=result.filename;state.unlock='';state.importStage='unlock';state.loadedAccounts=null;
      if(['plaintext','credential_json'].includes(result.mode)&&Array.isArray(result.accounts))review(result);
    }catch(error){if(current===ticket)state.error=failure(error,'备份选择失败');}
    finally{if(current===ticket){state.pending=false;c.render();}}
  }
  async function unlock(c){
    const current=++ticket;state.error='';state.pending=true;c.render();
    try{
      const result=await c.api('backup_unlock',state.unlock);
      if(current!==ticket)return;
      if(!result?.ok)throw result;
      review(result);
    }catch(error){if(current===ticket)state.error=failure(error,'备份解锁失败');}
    finally{if(current===ticket){state.pending=false;c.render();}}
  }
  async function loadExportArchives(c){
    const current=++ticket;
    try{
      const result=await c.api('backup_info');
      if(current!==ticket||c.ui.page!=='data-export')return;
      if(!result?.ok)throw result;
      state.archivedAccounts=result.archived_accounts||[];
      if(!state.archivedAccounts.length)state.exportScope='all';
    }catch(error){
      if(current!==ticket||c.ui.page!=='data-export')return;
      state.archivedAccounts=[];state.exportScope='all';
      state.error=failure(error,'归档读取失败');
    }
    c.render();
  }
  function handle(b,c){
    const action=b.dataset.action;
    if(!/^(transfer-|export-|import-|uninstall-|authenticator-|credential-|account-transfer-|account-fill-)/.test(action))return false;
    if(busy(c.ui.page))return true;
    if(action==='transfer-eye'){
      const input=document.getElementById(b.dataset.target);
      if(!input||input.parentElement!==b.parentElement)return true;
      input.type=input.type==='password'?'text':'password';
      syncEyes();
      return true;
    }
    context=c;if(!state)reset(c);
    const confirmed=state.confirmExport;
    state.confirmExport=null;
    if(action==='export-cancel'){c.render();return true;}
    if((action.startsWith('account-transfer-')||action.startsWith('account-fill-'))&&action!=='account-transfer-open'){
      if(!accountPages.has(c.ui.page)||!targetAccount(c))return true;
    }
    if(action.startsWith('authenticator-')&&
      (c.ui.page!=='data-transfer'||!c.ui.disclosures.has(authenticatorKey)||authenticator.working))return true;
    const key=b.dataset.email;
    switch(action){
      case 'import-credential-open':
        state.credential={accounts:null,issues:[],working:'',error:'',added:null};
        c.show('credential-import');chooseCredentials(c);break;
      case 'import-credential-choose':chooseCredentials(c);break;
      case 'import-credential-save':
        if(state.credential?.accounts?.length&&state.credential.added===null)saveCredentials(c);
        break;
      case 'credential-fill-open':
        state.fill={stage:'input',text:'',rows:[],errors:[],totals:null,replace:false,working:'',error:'',result:null};
        for(const id of ['credential-fill-rows','credential-fill-invalid','credential-fill-skipped'])c.ui.collectionPages[id]=1;
        c.show('credential-fill');break;
      case 'credential-fill-clipboard':readFillClipboard(c);break;
      case 'credential-fill-preview':if(state.fill?.text.trim())previewFill(c);break;
      case 'credential-fill-replace':
        if(state.fill&&!state.fill.working){state.fill.replace=!state.fill.replace;previewFill(c);}
        break;
      case 'credential-fill-back':
        if(state.fill&&!state.fill.working){state.fill.stage='input';state.fill.error='';c.render();}
        break;
      case 'credential-fill-save':
        if(state.fill&&!state.fill.working&&(state.fill.totals?.filling||0)>0)applyFill(c);
        break;
      case 'transfer-open':reset(c);c.ui.diagnosticsPath=null;c.show('data-transfer');break;
      case 'account-transfer-open':{
        state.account=blankAccount();
        c.show('account-transfer',c.ui.email);break;
      }
      case 'account-transfer-credential':
        if(targetAccount(c)?.credential_ready){state.confirmExport=c.ui.email;c.render();}
        break;
      case 'account-transfer-confirm':{
        const draft=accountDraft(c),email=c.ui.email;
        if(confirmed===email&&targetAccount(c)?.credential_ready)
          accountRun(c,'account_export_credential',{email,confirm_plaintext:true},
            async result=>{draft.notice=`已保存 ${result.filename||'登录凭据'}`;});
        break;
      }
      case 'account-transfer-copy':
        accountRun(c,'account_copy_login',{email:c.ui.email},
          async()=>{accountDraft(c).notice='已复制账密与 2FA';});
        break;
      case 'account-transfer-save':
        accountRun(c,'account_save_login',{email:c.ui.email},
          async result=>{accountDraft(c).notice=`已保存 ${result.filename||'文本文件'}`;});
        break;
      case 'account-transfer-cancel':
      case 'account-fill-open':
      case 'account-transfer-update':{
        const next=action==='account-fill-open'?'edit':action==='account-transfer-update'?'update':'';
        const close=accountDraft(c).drawer===next;
        clearAccountDraft();state.account.drawer=close?'':next;c.render();
        if(state.account.drawer)document.querySelector('.transfer-drawer:not([inert])')?.scrollIntoView({block:'nearest'});
        break;
      }
      case 'account-transfer-apply':
      case 'account-transfer-import':{
        const payload={email:c.ui.email};
        if(action==='account-transfer-apply'){
          payload.text=accountDraft(c).json?.trim();
          if(!payload.text)break;
          try{JSON.parse(payload.text);}catch{state.account.error='请检查 JSON 格式';c.render();break;}
        }
        accountRun(c,'account_import_credential',payload,
          async result=>{clearAccountDraft();state.account.notice=result.archived?'不同工作区已单独归档，原账号保持不变':'登录凭据已更新';await c.refresh();c.render();});
        break;
      }
      case 'account-fill-clipboard':readAccountClipboard(c);break;
      case 'account-fill-save':{
        const draft=accountDraft(c);
        if(draft.drawer==='edit'){
          if(!draft.pwd&&!draft.seed)break;
          if(/[|\t\r\n]|----/.test((draft.pwd||'')+(draft.seed||''))){
            draft.error='资料包含不支持的分隔符';c.render();break;
          }
          draft.text=[c.ui.email,draft.pwd||'',draft.seed||''].join('|');
        }
        if(!draft.working&&draft.text.trim())accountRun(c,'account_import_login',{email:c.ui.email,text:draft.text},async result=>{
          const flow=accountDraft(c);
          if(flow.drawer==='edit'){
            clearAccountDraft();state.account.notice='账密已保存';await c.refresh();c.render();return;
          }
          flow.stage='done';flow.password=!!result.password;flow.secret=!!result.secret;flow.text='';
          await c.refresh();
        });
        break;
      }
      case 'account-fill-finish':c.show('account-transfer',c.ui.email,false);break;
      case 'transfer-export':
        state.mode='encrypted';state.openAccounts=false;state.exportStage='edit';state.error='';c.show('data-export');loadExportArchives(c);break;
      case 'transfer-import':reset(c);state.importStage='choose';c.show('data-import');break;
      case 'authenticator-choose':readAuthenticator(c);break;
      case 'authenticator-toggle':
        if(!authenticator.saved&&authenticator.review?.rows.some(row=>row.id===key&&matched(row))){
          authenticator.selected.has(key)?authenticator.selected.delete(key):authenticator.selected.add(key);
          c.render();
        }
        break;
      case 'authenticator-save':
        if(authenticator.review?.token&&authenticator.selected.size)saveAuthenticator(c);
        break;
      case 'transfer-finish':c.back();break;
      case 'transfer-toggle':
        if(key==='archived'){
          const archived=exportAccounts(c).filter(a=>a.archived);
          toggleRows(archived);
        }else state[key]=!state[key];
        c.render();break;
      case 'export-account':state.selected.has(key)?state.selected.delete(key):state.selected.add(key);c.render();break;
      case 'export-scope':
        state.exportScope=b.dataset.value;c.ui.collectionPages['transfer-accounts']=1;c.disclose(c.render);break;
      case 'export-all':{
        const rows=visibleExportAccounts(exportAccounts(c));
        toggleRows(rows);
        c.render();break;
      }
      case 'export-pick':state.openAccounts=!state.openAccounts;c.render();break;
      case 'export-mode':
        state.mode=b.dataset.value;state.error='';
        if(state.mode==='plaintext')clearPasswords();
        c.render();break;
      case 'export-confirm':
      case 'export-save':{
        const rows=selectedAccounts(c);
        const plain=state.mode==='plaintext';
        if(!rows.length||state.openAccounts||(!plain&&!validPassword()))break;
        const selection=JSON.stringify([rows.map(selectionKey),state.usage,state.preferences]);
        if(plain&&(action!=='export-confirm'||confirmed!==selection)){
          state.confirmExport=selection;c.render();break;
        }
        const save=()=>perform(c,'exportStage','data-export','backup_export',[{
          ...(plain?{format:'plaintext',confirm_plaintext:true}:{}),
          accounts:rows.filter(a=>!a.archived).map(a=>a.email),archived:rows.filter(a=>a.archived).map(selectionKey),
          usage:state.usage,preferences:state.preferences
        },plain?'':state.password],result=>{state.exportFilename=result.filename;state.exportCount=result.count;clearPasswords();});
        save();
        break;
      }
      case 'import-file':choose(c);break;
      case 'import-unlock':unlock(c);break;
      case 'import-account':state.importSelected.has(key)?state.importSelected.delete(key):state.importSelected.add(key);c.render();break;
      case 'import-merge':state.merge=b.dataset.value;c.render();break;
      case 'import-start':perform(c,'importStage','data-import','backup_import',[{accounts:[...state.importSelected],merge:state.merge,usage:state.usage,preferences:state.preferences}],result=>{state.result=result;});break;
      case 'import-finish':c.show('quota-overview');break;
      case 'uninstall-open':reset(c);c.show('uninstall');break;
      case 'uninstall-start':if(!state.blocked)perform(c,'uninstallStage','uninstall','uninstall_app',[state.keep]);break;
      case 'uninstall-finish':c.back();break;
    }
    return true;
  }
  document.addEventListener('input',event=>{
    if(!state||!context)return;
    const accountKey={'account-json':'json','account-password':'pwd','account-secret':'seed'}[event.target.id];
    if(accountKey&&state.account){
      const draft=state.account;
      draft[accountKey]=event.target.value;draft.error='';
      const json=accountKey==='json';
      const save=document.querySelector(json?'[data-action="account-transfer-apply"]':'[data-action="account-fill-save"]');
      if(save)save.disabled=json?!draft.json.trim():!draft.pwd&&!draft.seed;
      return;
    }
    if(event.target.id==='account-fill-text'&&state.account){
      state.account.text=event.target.value;state.account.error='';
      const save=document.querySelector('[data-action="account-fill-save"]');
      if(save)save.disabled=!state.account.text.trim();
      const errorNode=document.getElementById('account-fill-error');
      if(errorNode){errorNode.hidden=true;errorNode.textContent='';}
      return;
    }
    if(event.target.id==='fill-text'&&state.fill){
      state.fill.text=event.target.value;state.fill.error='';
      const preview=document.querySelector('[data-action="credential-fill-preview"]');
      if(preview)preview.disabled=!state.fill.text.trim();
      return;
    }
    const keys={'backup-password':'password','backup-confirm':'confirm','backup-unlock':'unlock'};
    const key=keys[event.target.id];if(!key)return;
    state[key]=event.target.value;state.error='';
    const mismatch=key!=='unlock'&&!!state.confirm&&state.password!==state.confirm;
    const errorNode=document.getElementById('transfer-error');
    if(errorNode){errorNode.hidden=!mismatch;errorNode.textContent=mismatch?'两次输入的密码不一致。':'';}
    const button=document.querySelector('[data-action="export-save"]');
    if(button)button.disabled=!selectedAccounts(context).length||!validPassword();
    const unlock=document.querySelector('[data-action="import-unlock"]');if(unlock)unlock.disabled=!state.unlock;
  });
  function syncEyes(){
    for(const b of document.querySelectorAll('.transfer-eye')){
      const input=document.getElementById(b.dataset.target);
      if(!input)continue;
      const open=input.type==='text';
      if(b.getAttribute('aria-pressed')===String(open))continue;
      b.innerHTML=window.NXComponents.icon(open?'eyeOff':'eye');
      b.setAttribute('aria-pressed',String(open));
      b.setAttribute('aria-label',(open?'遮盖':'查看')+input.placeholder);
    }
  }
  return {init,view,handle,busy,leave,hidden,syncEyes};
})();
