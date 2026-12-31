/* Settings and paginated task history expand in one flat settings panel. */
'use strict';
window.NXViews ??= {};
window.NXSettingsContent = (()=>{
  function disclosure(c,key,label,content,count='',{className='',summaryClass=''}={}) {
    const {ui,esc,icon}=c;
    return `<details class="settings-disclosure control-container ${className}" data-disclosure="${esc(key)}" ${ui.disclosures.has(key)?'open':''}><summary class="control-header row-standard ${summaryClass}" aria-expanded="${ui.disclosures.has(key)}"><span>${esc(label)}</span><span class="disclosure-meta">${esc(count)}</span>${icon('chevron')}</summary><div class="disclosure-body">${content}</div></details>`;
  }
  function collection(c,key,items,render) {
    return window.NXComponents.pagedList(c,key,items,render);
  }
  function relayNotice(c) {
    const text=c.data.terminal_relay?.notice;
    return text?`<p class="section-note relay-terminal-notice" role="status">${c.esc(text)}</p>`:'';
  }
  function relay(c) {
    const {data,esc,name,plan}=c,{relayEligible,relayPlan}=window.NXComponents;
    return `<div class="relay-account-list">${collection(c,'relay',data.accounts,a=>`<div class="relay-account-row collection-row"><span class="relay-account-identity"><span class="relay-account-name" title="${esc(a.email)}">${esc(name(a))}</span><span class="badge">${esc(plan(a.plan))}</span></span>${c.selectionButton({label:name(a)+'参与自动接力',checked:relayEligible(a,data.settings),disabled:!relayPlan(a),action:'auto-relay-account',email:a.email})}</div>`)}</div>`;
  }
  function hotkeys(c) {
    const {data,ui,esc,name,hotkeyLabel}=c;
    return `<div class="hotkey-list">${collection(c,'hotkeys',data.accounts,a=>{
      const h=(data.hotkeys||[]).find(x=>x.email===a.email)||{},recording=ui.recording===a.email;
      const conflict=!!h.shortcut&&h.registered===false&&!recording;
      const label=recording?'请按组合键':hotkeyLabel(h.shortcut);
      const hint=recording?'按组合键设置；Backspace 清除，Esc 取消':conflict?'快捷键已被占用，点击重新设置':'点击修改快捷键';
      return `<div class="hotkey-row collection-row"><strong class="collection-name" title="${esc(a.email)}">${esc(name(a))}</strong><button type="button" class="keycap control control--small control--field ${recording?'recording':conflict?'conflict':!h.shortcut?'unset':''}" data-action="record-hotkey" data-email="${esc(a.email)}" aria-label="${esc(name(a)+'，'+label+'，'+hint)}" aria-describedby="hotkey-instructions"${conflict?' title="快捷键已被占用"':''}>${esc(label)}</button></div>`;
    })}</div><p id="hotkey-instructions" class="section-note" aria-live="polite">${ui.recording?'按组合键 · Backspace 清除 · Esc 取消':'点击快捷键修改'}</p>`;
  }
  function earlyAnchor(c) {
    const {data,esc,name,plan,icon}=c,selected=new Set(data.settings.early_anchor_accounts||[]);
    const accounts=data.accounts.filter(a=>a.plan==='plus');
    return `<div class="toggle-line"><span>提前开始 5h 计时<span class="toggle-note">（消耗少许额度）</span></span>${c.switchButton({label:'提前开始 5h 计时（消耗少许额度）',checked:data.settings.early_anchor,key:'early_anchor'})}</div>`
      +`<div class="relay-account-list">${collection(c,'early-anchor',accounts,a=>`<div class="relay-account-row collection-row"><span class="relay-account-identity"><span class="relay-account-name" title="${esc(name(a))}">${esc(name(a))}</span><span class="badge">${esc(plan(a.plan))}</span></span>${c.selectionButton({label:name(a)+'接力预热',checked:selected.has(a.email),action:'early-anchor-account',email:a.email})}</div>`)}</div>`;
  }
  function archives(c) {
    const {ui,esc,dt}=c;
    if(ui.inlineLoading.archives==='loading')return '<div class="inline-empty" role="status">正在读取…</div>';
    if(ui.inlineLoading.archives==='error')return '<button class="control control--small collection-more" data-action="inline-reload" data-value="archives">读取未完成，点击重试</button>';
    return `<div class="archive-list">${collection(c,'archives',ui.archives||[],x=>`<div class="archive-row collection-row"><strong class="collection-name" title="${esc(x.email)} · ${dt(x.archived_at)}">${esc(x.email)}</strong><button class="control secondary small-action control--small" data-action="restore" data-value="${esc(x.key)}">恢复</button></div>`)}</div>`;
  }
  function message(c) {
    return '<p class="section-note resume-scope-note">支持桌面端、Codex 终端与 Orca 对话</p>'
      +window.NXEditors.row({id:'resume-message',label:'接续消息',value:String(c.ui.messageDraft??c.data.settings.resume_message).replace(/\r\n?|\n/g,' '),action:'save-resume-message',max:c.config.settings.message_max,visibleLabel:true})
      +'<span id="form-error" class="field-feedback" role="alert"></span>';
  }

  const activeResumePhases=new Set(['switching','resuming','queued','waiting_account']);
  function resumeClearControl(c) {
    const {ui,actionButton}=c;
    if(!(ui.resumeDetails||[]).some(s=>!activeResumePhases.has(s.phase)))return '';
    const confirming=ui.resumeClearConfirm||ui.resumeClearPending;
    return actionButton({content:confirming?'确认':'清理',action:'resume-clear',size:'small',
      tone:confirming?'danger':'neutral',confirmation:confirming,className:'resume-inline-clear',
      label:confirming?'确认清理已结束记录':'清理已结束记录',
      title:confirming?'':'清理已结束记录',
      attrs:`aria-busy="${!!ui.resumeClearPending}" ${ui.resumeClearPending?'disabled':''}`});
  }

  function resumeRecord(c,s,i,collection=false) {
    const {esc,actionButton}=c;
    const target=window.NXResumeDisplay.target(i),subagent=!!i.is_subagent;
    const suffix=/^[0-9a-f-]{36}$/i.test(i.thread_id||'')?i.thread_id.slice(-6):'';
    const rawTitle=i.title||(suffix?'历史任务 · '+suffix:'未命名任务');
    const title=subagent&&!rawTitle.startsWith('后台子任务：')?'后台子任务：'+rawTitle:rawTitle;
    const [stateClass,status,reason]=window.NXResumeDisplay.item(i);
    const navigation=subagent?(target?'打开所属主任务'+(i.parent_title?'：'+i.parent_title:''):'所属主任务未确认，不能独立打开'):target?'打开原任务':'任务编号未确认';
    const date=new Date((i.updated_at??s.updated_at)*1000),today=date.toDateString()===new Date().toDateString();
    const time=(today?'今天 ':'')+date.toLocaleString('zh-CN',today?{hour:'2-digit',minute:'2-digit'}:{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit'});
    const retry=!subagent&&i.retry_action==='retry'&&i.revision;
    const result=retry?actionButton({content:'重试',action:'retry-resume-task',size:'small',tone:'danger',className:'resume-inline-retry',label:'重试接续：'+title,attrs:`data-revision="${esc(i.revision)}" data-value="${esc(i.thread_id)}"`}):esc(status);
    const detail=`<small class="resume-inline-reason" title="${esc(reason)}">${esc(reason)}</small>`;
    const hint=[title,status,reason,time,navigation].join(' · ');
    return `<div class="resume-inline-row interaction-row${collection?' collection-row':''}${subagent?' is-subagent':''}"><button class="resume-inline-task control--embedded" ${target?`data-action="open-resume-task" data-value="${esc(target)}"`:'disabled'} aria-label="${esc(hint)}"${!target?` title="${subagent?'所属主任务未确认':'任务编号未确认'}"`:''}><i class="resume-inline-dot state-${stateClass}" aria-hidden="true"></i><span class="resume-inline-copy"><span class="resume-inline-title" title="${esc(title)}">${esc(title)}</span>${detail}</span><span class="resume-inline-time">${esc(time)}</span></button><span class="resume-inline-result ${stateClass==='failed'?'is-failed':stateClass==='pending'?'is-pending':''}">${result}</span></div>`;
  }

  function resumeHistory(c) {
    const {ui,esc,icon,name,data,actionButton}=c;
    if(ui.inlineLoading['resume-history']==='loading')return '<div class="inline-empty" role="status">正在读取…</div>';
    if(ui.inlineLoading['resume-history']==='error')return '<button class="control control--small collection-more" data-action="inline-reload" data-value="resume-history">读取未完成，点击重试</button>';
    const records=(ui.resumeDetails||[]).flatMap(s=>s.items.map(i=>({s,i})))
      .sort((a,b)=>Number(!!a.i.history_expired)-Number(!!b.i.history_expired)||
        (b.i.updated_at??b.s.updated_at)-(a.i.updated_at??a.s.updated_at));
    if(!records.length)return '<div class="inline-empty" role="status">暂无接续记录</div>';
    const pageSize=window.NXComponents.listPageSize,totalPages=Math.max(1,Math.ceil(records.length/pageSize));
    const page=Math.max(1,Math.min(totalPages,Number(ui.resumePage)||1));
    ui.resumePage=page;
    const rows=records.slice((page-1)*pageSize,page*pageSize).map(({s,i})=>resumeRecord(c,s,i)).join('');
    const pager=window.NXComponents.pagination({page,totalPages,action:'resume-page',label:'接续记录'})||'<span></span>';
    const clear=resumeClearControl(c);
    const tools=totalPages>1||clear?`<div class="resume-inline-tools">${pager}${clear?`<span class="resume-inline-clear-slot">${clear}</span>`:''}</div>`:'';
    return `<div class="resume-inline-list${totalPages>1?' has-pagination':''}" data-motion-pages="resume" data-page="${page}" data-page-count="${totalPages}"><div class="resume-page-content">${rows}</div></div>${tools}`;
  }

  return {disclosure,relay,relayNotice,hotkeys,archives,message,earlyAnchor,resumeHistory,resumeClearControl,resumeRecord};
})();
window.NXViews.settings = c => {
  const {data,ui,settingsGroup,systemSettings,autoRelaySetting,taskContinuationSetting,notificationSettings,segmented,link}=c;
  const x=window.NXSettingsContent,n=data.accounts.filter(a=>window.NXComponents.relayEligible(a,data.settings)).length;
  const {choices,preferences}=c.config.settings;
  const labels={system:'系统',light:'浅色',dark:'深色',glass:'磨砂玻璃',solid:'纯色'};
  const option=value=>[value,labels[value]];
  const appearance=x.disclosure(c,'appearance','外观',segmented({label:'外观',action:'pref',key:'appearance',options:choices.appearance.map(option),value:data.settings.appearance,className:'compact'})+segmented({label:'窗口材质',action:'pref',key:'window_material',options:choices.window_material.map(option),value:data.settings.window_material||preferences.window_material,className:'compact'}),labels[data.settings.appearance]||labels[preferences.appearance]);
  const body=settingsGroup('系统',systemSettings(data.settings)+appearance+link('远控设置','connection')+x.disclosure(c,'notifications','本机提醒',notificationSettings(data.settings)))
    +settingsGroup('接力与接续',x.disclosure(c,'relay','自动接力',autoRelaySetting(data.settings)+x.relayNotice(c)+x.relay(c),data.settings.auto_relay?`${n} 个账号`:'未开启')
      +x.disclosure(c,'early-anchor','接力预热',x.earlyAnchor(c),data.settings.early_anchor?`${data.accounts.filter(a=>a.plan==='plus'&&(data.settings.early_anchor_accounts||[]).includes(a.email)).length} 个账号`:'未开启')
      +x.disclosure(c,'message','任务接续',taskContinuationSetting(data.settings)+x.message(c),data.settings.task_continuation?'已开启':'未开启')
      +x.disclosure(c,'resume-history','任务接续记录',x.resumeHistory(c),(()=>{const count=(ui.resumeDetails||[]).reduce((n,s)=>n+(s.items?.length||0),0);return count?`${count} 条`:''})()))
    +settingsGroup(window.NXDataTransfer?'账号与数据':'账号',x.disclosure(c,'hotkeys','账号快捷键',x.hotkeys(c),`${(data.hotkeys||[]).filter(h=>h.shortcut).length} 个`)
      +x.disclosure(c,'archives','已归档账号',x.archives(c),ui.archives?`${ui.archives.length} 个`:'')
      +(window.NXDataTransfer?link('导入与导出','transfer-open'):''))
    +settingsGroup('关于',link('版本更新','open-update')
      +(window.NXDataTransfer?link('卸载 nx','uninstall-open'):''));
  return {title:'设置',body:`<div class="settings-content" style="min-height:${ui.settingsScrollFloor||0}px">${body}</div>`,cls:'settings-body'};
};
window.NXViews.update = c => {
  const {data,esc,icon}=c,u=data.update||{},status=u.status||'idle';
  const working=['checking','downloading','installing'].includes(status);
  const blocked=!!(data.adding||data.reauth||data.operation||['switching','resuming','queued'].includes(data.resume?.phase));
  const action=status==='ready'?'install-update':status==='available'||status==='error'&&u.failure_stage==='download'?'download-update':'check-update';
  const showPreserve=['available','downloading','ready','installing'].includes(status);
  const label={checking:'正在检查…',downloading:u.cancelling?'正在取消…':Number.isFinite(u.progress)?`下载中 ${u.progress}%`:'正在下载…',installing:'正在重启…',ready:'重启并更新',available:'下载更新'}[status]||(status==='error'?'重试':'检查更新');
  const disabled=working||status==='ready'&&blocked||action==='download-update'&&u.installable===false;
  const showVersion=!!u.version&&['available','downloading','ready'].includes(status);
  const hasNotes=showVersion&&!!u.notes,notesOpen=hasNotes&&c.ui.disclosures.has('update-notes');
  const message=status==='error'?window.NXNotifications.failure(u,
    u.failure_stage==='check'?'检查更新失败，请重试':u.failure_stage==='download'?'下载更新失败，请重试':'更新失败'):
    {checking:'正在检查更新…',current:'已是最新版本',available:'有新版本',downloading:'',ready:'更新已准备好',installing:'正在重启并更新…'}[status]??'检查是否有新版本';
  const versionLabel=u.current==='2.4.6'?`ChatGPTnx 2.4.6 → nx ${esc(u.version)}`:`新版本 ${esc(u.version)}`,versionClass='control control--large update-version-entry';
  const versionEntry=hasNotes?`<button id="update-notes-toggle" class="${versionClass} update-notes-toggle" data-action="toggle-update-notes" aria-controls="update-notes-body" aria-expanded="${notesOpen}" aria-label="${notesOpen?'收起':'查看'}${versionLabel}的更新说明">${versionLabel}${icon('chevron')}</button>`:
    `<span class="${versionClass}">${versionLabel}</span>`;
  const contextMessage=status==='ready'?(blocked?'请完成登录、切号或任务接续后更新。':'已通过校验'):
    status==='available'&&u.installable===false?'内置更新仅适用于独立 EXE':'';
  const currentVersion=esc(data.version||window.NX_CONFIG.version);
  return {title:'版本更新',cls:'update-body',
    body:`<div class="update-main"><section class="update-identity">${c.brandMark('update-mark')}<h3 class="update-brand">nx</h3>
      <div class="update-links"><button class="control update-link update-github" data-action="open-github" title="GitHub" aria-label="打开 nx GitHub 项目，当前版本 v${currentVersion}">${icon('github')}<span>GitHub · v${currentVersion}</span>${icon('external')}</button>
        <button class="control update-link" data-action="open-x" title="X" aria-label="在 X 上打开 @CaolaseX">${icon('xMark')}<span>@CaolaseX</span>${icon('external')}</button></div></section>
      <section class="update-state update-release" data-disclosure="update-notes" aria-live="polite">
      <div class="update-summary">
      <div id="update-description" class="update-description${showVersion?'':' update-message'}" ${showVersion||message?'':'hidden'}>${showVersion?versionEntry:esc(message)}</div>
      <div class="update-tools" ${status==='downloading'||contextMessage?'':'hidden'}>
      <p id="update-context" class="update-context" aria-live="polite" ${contextMessage?'':'hidden'}>${esc(contextMessage||'')}</p>
      ${status==='downloading'?window.NXComponents.progressTrack(u.progress,{className:'update-progress',label:'更新下载进度'}):''}</div></div>
      <div class="update-details"><div id="update-notes-body" class="update-notes-body" tabindex="0" role="region" aria-label="更新内容" ${notesOpen?'':'hidden'}>${esc(u.notes||'')}</div></div></section></div>`,
    foot:`${status==='downloading'&&!u.cancelling?'<button class="control control--large secondary update-cancel" data-action="cancel-update-download">取消下载</button>':''}
      <button id="update-primary" class="control control--large primary control--confirmation update-primary" data-action="${action}" aria-busy="${working}" aria-describedby="update-description update-context" ${disabled?'disabled':''}>${icon(!working&&action==='download-update'?'download':'refresh',working?'spinner':'')}<span>${esc(label)}</span></button>
      ${showPreserve?'<p class="update-preserve">更新后保留账号与设置</p>':''}`,
    footClass:'update-footer'};
};

window.NXConnection=(()=>{
  const {esc,icon}=window.NXComponents;
  const titles={'connection-wifi':'局域网','connection-relay':'云中继','connection-private':'私网'};
  const button=(value,label,style='secondary',attrs='')=>`<button class="control ${style}" data-action="connection-action" data-value="${value}" ${attrs}>${label}</button>`;
  const field=(d,key,label,placeholder)=>`<input id="connection-${key}" class="field field--inline field--regular" data-connection="${key}" aria-label="${label}" maxlength="267" value="${esc(String(d[key]))}" placeholder="${placeholder}">`;
  const option=(group,value,checked,title,detail)=>`<label class="connection-choice surface-card">
    <input type="radio" name="${group}" value="${esc(value)}" data-connection="${group}" ${checked?'checked':''}>
    <span><strong>${esc(title)}</strong><small>${esc(detail)}</small></span></label>`;
  const privatePayload=d=>d.manual?{id:d.id,port:String(d.port),host:d.host.trim(),cidr:d.cidr.trim()}:{};
  const needsRemoteSubnet=d=>!d.cidr.trim()&&d.rows.some(r=>r.id===d.id&&r.network.endsWith('/32'));
  const relayPayload=d=>({relay_url:d.url.trim()});
  function disclosure(d,id,label,content,note='') {
    return `<article class="connection-disclosure control-container">
      <button type="button" class="remote-config-link control-header" data-action="connection-action" data-value="disclosure" aria-expanded="${!!d.disclosureOpen}" aria-controls="${id}">
        <strong>${label}</strong>${note?`<small>${note}</small>`:''}${icon('chevron')}</button>
      <div id="${id}" class="connection-disclosure-body" ${d.disclosureOpen?'':'hidden'}>${content}</div>
    </article>`;
  }
  const commands=[
    'sudo sh tools/nx-relay/install.sh https://relay.example.com',
    'sudo systemctl kill --kill-whom=main --signal=HUP nx-relay',
    'curl -fsS http://127.0.0.1:18767/healthz'
  ];
  const copyButton=(value,label)=>window.NXComponents.copyTool('connection-action',label,`data-value="${value}"`);
  const commandLabels=['复制安装命令','复制重载命令','复制健康检查命令'];
  const snippet=i=>`<div class="relay-command"><code>${commands[i]}</code>${copyButton('command-'+i,commandLabels[i])}</div>`;
  const deploymentSteps=`<div class="connection-row"><strong>AI 部署提示词</strong>${copyButton('prompt','复制 AI 部署提示词')}</div>
    <ol class="relay-deployment">
    <li><strong class="section-heading">安装中继</strong><p class="section-note">在 Linux（systemd）准备 Node 22、npm、curl、ss 和 runuser。在源码根目录执行，替换示例域名。</p>${snippet(0)}</li>
    <li><strong class="section-heading">登记电脑</strong><p class="section-note">保存中继地址，将电脑登记信息合入 /opt/nx-relay/etc/hosts.json，保持 nx-relay:nx-relay、0600。</p>${snippet(1)}</li>
    <li><strong class="section-heading">配置入口</strong><p class="section-note">设置 DNS 和可信证书，按 nginx.example 配置 443 反代，仅开放 443。在中继主机运行下列命令，返回 ok 后扫码配对。</p>${snippet(2)}</li>
  </ol>`;
  function prompt(d){
    return `请在我授权的 Linux（systemd）主机上部署 nx 云中继，站点为 ${d.savedUrl}。先检查 DNS、证书、现有站点与端口，备份配置，不覆盖其他站点和已有登记。缺少权限或域名解析不符时停止并说明。
一、从 https://github.com/luirai/nx.git 获取与桌面版本兼容的完整源码，阅读 tools/nx-relay/README.md，准备受信的 Node 22、npm、curl、ss 和 runuser。在源码根目录运行：
sudo sh tools/nx-relay/install.sh ${d.savedUrl}
二、避开邀请码兑换写入，将以下本机登记条目合并到 /opt/nx-relay/etc/hosts.json 的顶层对象，校验 JSON，保持属主 nx-relay:nx-relay、权限 0600。不要索取登录令牌或私钥。
${d.registration}
向主进程发送 SIGHUP 重载：
${commands[1]}
三、按 tools/nx-relay/Caddyfile.example 或 nginx.example 配置 Caddy 或 Nginx，使用可信 TLS 证书，仅开放 443。反代至 127.0.0.1:18767，放行 /、/h/ 前缀、/_relay/host、/_relay/frames 和 POST /v2/invite/redeem，支持 WebSocket 升级。用实际客户端 IP 覆盖 X-NX-Client-IP，清除外部转发头，关闭缓存、访问日志和请求体落盘，禁止公网访问 /healthz。检查配置后平滑重载。
四、仅在我要求邀请其他电脑时，进入 /opt/nx-relay/current，运行以下命令创建一次性访客码，仅私密交付，避免写入日志：
sudo -u nx-relay env NX_HOSTS=/opt/nx-relay/etc/hosts.json ./node invite.mjs create --label visitor --uses 1 --expires 7d --tier guest
五、检查 systemctl is-active nx-relay，在主机运行以下命令，预期返回 ok：
${commands[2]}
验证公网 HTTPS、WSS、邀请码路由与本机登记，确认外网无法直连 18767 或健康页。报告每项结果和回滚步骤，最后提醒我在桌面扫码批准。`;
  }

  async function load(d,api,render){
    try{
      const [status,adapters]=await Promise.all([
        api('remote_connection','status'),
        d.page==='connection-private'?api('remote_connection','interfaces'):null
      ]);
      if(typeof status.enabled!=='boolean'||adapters?.error)throw Error();
      const savedPrivate=status.private;
      Object.assign(d,{loaded:true,autoPath:status.auto_path!==false,routes:status.routes||{},
        manual:!!savedPrivate,savedManual:!!savedPrivate,rows:adapters?.interfaces||[],url:status.relay_url||'',savedUrl:status.relay_url||'',
        registration:status.registration,
        id:savedPrivate?.id||'',port:savedPrivate?.port??8767,host:savedPrivate?.host||'',cidr:savedPrivate?.cidr||''});

    }catch{d.result='无法读取连接设置';}
    render();
  }

  function view(page,d){
    const title=titles[page];
    if(!d?.loaded)return {title,body:`<p class="section-note" role="status">${esc(d?.result||'正在读取连接设置…')}</p>`};
    const feedback=`<output class="connection-note surface-card" data-ok="${!!d.ok}" aria-live="polite">${esc(d.result||'')}</output>`;
    const attrs=d.saving?'disabled':'';
    if(page==='connection-wifi')return {title,body:`<section class="connection-page">
      <article class="surface-card"><div class="connection-row"><strong>局域网扫码</strong><small>${d.routes.wifi==='ready'?'已就绪':'未就绪'}</small></div>
      <p class="section-note">电脑和手机需在同一可信网络。使用端口 8767，HTTP 明文传输。</p>
      <div class="connection-row">${button('recheck','重新检测','secondary',attrs)}${button('wifi','前往扫码','primary',attrs)}</div></article>${feedback}</section>`};
    const cloud=page==='connection-relay';
    const clearAction=d.confirm==='reset'?`<div class="inline-confirm relay-confirm">
      ${button('cancel','取消','connection-reset control--small')}${button('confirm','确认清除','danger control--small')}</div>`:
      d.savedUrl&&!d.confirm?button('reset','清除','connection-reset control--small',attrs):'';
    const confirmation=d.confirm&&d.confirm!=='reset'?`<div class="inline-confirm relay-confirm">
      <span>${d.confirm==='redeem'?'接入将替换本机已有的中继身份。':'保存后将切换中继地址并断开现有连接。'}</span>
      ${button('cancel','取消','secondary control--small')}${button('confirm','确认替换','danger control--small')}</div>`:'';
    const content=cloud?`<article class="surface-card relay-main">
      <div class="connection-field">
        <div class="relay-heading"><label for="connection-url">中继地址</label>${clearAction}</div>
        ${field(d,'url','中继地址','https://relay.example.com')}
      </div>
      <div class="connection-invite">
        <input id="connection-code" type="password" class="field field--inline field--regular" aria-label="邀请码" autocomplete="off" maxlength="64" placeholder="邀请码">
        ${button('redeem','邀请码接入','secondary',attrs)}
      </div>
      ${confirmation}
    </article>
    <article class="connection-row connection-registration surface-card"><strong>电脑登记信息</strong>
      ${copyButton('copy','复制电脑登记信息')}</article>
    ${disclosure(d,'relay-deployment-steps','部署说明',deploymentSteps)}`:privateContent(d);
    return {title,body:`<section class="connection-page ${cloud?'':'private-settings'}" ${d.saving?'inert':''}>${content}</section>`,
      foot:`${feedback}${cloud||d.manual?button('test','测试连接','secondary',d.testing?'disabled':attrs):''}${button('save',d.saving?'正在保存…':'保存','primary',attrs)}`};
  }

  function privateContent(d){
    const detected=d.rows.find(r=>r.name.toLowerCase()==='tailscale')||d.rows.find(r=>r.id===d.id)||d.rows[0];
    const address=r=>`${r.ip}/${r.network.split('/')[1]}`;
    return `<article class="private-status surface-card"><div class="private-status-icon">${icon('desktop')}</div>
      <div><strong>${detected?'已检测到私网网卡':'未检测到私网网卡'}</strong>
      <small>${detected?esc(detected.name+' · '+address(detected)):'连接私网后重新打开此页。'}</small></div>
      <span class="private-status-mode">${d.savedManual!==d.manual?'已保存 · ':''}${d.savedManual?'手动监听':'自动直连'}</span></article>
    <fieldset class="private-choices"><legend class="section-heading">私网连接模式</legend>
      ${option('mode','auto',!d.manual,'自动直连',d.autoPath?'云中继配对后，自动切换到可用私网。':'在远控设置中开启自动切换线路后生效。')}
      ${option('mode','manual',d.manual,'手动扫码直连','在所选私网网卡上监听，通过二维码配对。')}
    </fieldset>
    ${d.manual?`<fieldset class="private-choices"><legend class="section-heading">私网网卡</legend>
      ${d.rows.map(r=>option('id',r.id,d.id===r.id,r.name,address(r))).join('')||'<p class="section-note">暂无可用网卡</p>'}
    </fieldset>
    ${disclosure(d,'private-advanced-fields','高级选项',`
      <label class="connection-field">端口${field(d,'port','端口','8767')}</label>
      <label class="connection-field">公布地址${field(d,'host','公布地址','默认使用所选 IP')}</label>
      <label class="connection-field">允许的远端 CIDR${field(d,'cidr','远端 CIDR','公网默认跨网段，/32 需指定')}</label>`,
      needsRemoteSubnet(d)?'需指定远端 CIDR':'')}
    <p class="section-note private-warning surface-card">${icon('info')}<span>HTTP 明文传输，仅限可信网络。公网地址默认允许跨网段连接，可填写远端 CIDR 限制来源。</span></p>`:''}`;
  }

  function edit(d,input,phase,root,render){
    const key=input.dataset.connection;
    if(input.id==='connection-code'&&phase==='input'&&d?.confirm){d.confirm=null;render();return;}
    if(!d?.loaded||d.saving||!key||(input.type==='radio')!==(phase==='change'))return;
    d.revision=(d.revision||0)+1;
    d.result='';d.ok=false;d.testing=false;
    d.confirm=null;
    if(key==='mode')d.manual=input.value==='manual';
    else if(key==='id'){
      if(input.value!==d.id){
        d.host=d.cidr='';
        for(const field of root.querySelectorAll('#connection-host,#connection-cidr'))field.value='';
      }
      d.id=input.value;
    }else d[key]=input.value;
    render();
  }

  async function act(d,value,{api,copy,render,saved},node){
    if(!d?.loaded||d.saving)return;
    if(value==='disclosure'){d.disclosureOpen=!d.disclosureOpen;render();return;}
    if(value.startsWith('command-'))return copy(node,commands[Number(value.slice(8))]);
    if(value==='copy'||value==='prompt'){
      if(d.registration&&d.url.trim().replace(/\/+$/,'')===d.savedUrl)return copy(node,value==='copy'?d.registration:prompt(d));
      d.result='请先保存中继地址，生成本机登记信息';d.ok=false;render();return;
    }
    if(value==='wifi'){saved('wifi');return;}
    if(value==='recheck'){
      d.saving=true;render();
      try{const state=await api('remote_connection','recheck');d.routes=state.routes||{};d.result=d.routes.wifi==='ready'?'局域网已就绪':'请检查网络和远程连接开关';d.ok=d.routes.wifi==='ready';}
      catch{d.result='无法检测局域网';d.ok=false;}
      finally{d.saving=false;render();}
      return;
    }
    const confirmed=value==='confirm'&&d.confirm;
    if(value==='confirm'&&!confirmed)return;
    if(confirmed)value=d.confirm;
    d.confirm=null;
    const rev=d.revision=(d.revision||0)+1;
    d.result='';d.ok=false;d.testing=false;
    if(value==='cancel'){render();return;}
    const cloud=d.page==='connection-relay',test=value==='test';
    const redeem=cloud&&value==='redeem';
    const input=redeem&&node.closest('.relay-main').querySelector('#connection-code');
    const code=input?input.value.trim():'';
    const reset=value==='reset';
    const payload=cloud?(reset?{relay_url:''}:relayPayload(d)):privatePayload(d);
    if(!reset&&cloud&&!payload.relay_url)d.result='请输入 HTTPS 来源';
    else if(redeem&&!code)d.result='请输入邀请码';
    else if(!confirmed&&cloud&&!test&&d.savedUrl&&(reset||redeem||payload.relay_url.replace(/\/+$/,'')!==d.savedUrl)){
      d.confirm=value;render();document.querySelector('.relay-confirm button')?.focus();return;
    }
    else if(!cloud&&d.manual&&!d.rows.some(r=>r.id===d.id))d.result='请选择私网网卡';
    else if(!cloud&&d.manual&&(!/^\d+$/.test(payload.port)||+payload.port<1||+payload.port>65535))
      d.result='端口须为 1–65535 的整数';
    else if(!cloud&&d.manual&&needsRemoteSubnet(d)){
      d.disclosureOpen=true;
      d.result='所选网卡为 /32，请填写允许的远端 CIDR';
    }
    if(input&&!d.result)input.value='';
    if(d.result){render();return;}
    d.saving=!test;d.testing=test;
    d.result=test?'正在测试…':'正在保存…';render();
    const action=(test?'test-':'configure-')+(cloud?'relay':'private');
    try{
      const state=redeem?await api('redeem_relay_invite',payload.relay_url,code):await api('remote_connection',action,payload);
      if(rev!==d.revision)return;
      if(redeem&&state.error)d.result=state.error;
      else if(state.error)d.result=state.error==='invalid_or_unavailable_private_route'||state.error==='private_route_unavailable'
        ?'请检查私网网卡、端口、公布地址与远端 CIDR'
        :window.NXNotifications.failure(state,'连接设置失败');
      else if(test){
        d.ok=true;
        d.result=cloud?'中继连接正常':'私网配置正常';
      }else if(typeof state.enabled==='boolean'){

        saved();
        return;
      }else d.result='连接设置暂不可用';
    }catch{if(rev===d.revision)d.result='连接设置暂不可用';}
    finally{if(!test)d.saving=false;else if(rev===d.revision)d.testing=false;}
    render();
  }
  return {titles,load,view,edit,act};
})();
