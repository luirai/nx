'use strict';
window.NXRemote = (() => {
  const {esc, icon, tool, actionButton, segmented} = window.NXComponents;
  const desktopLabels = {
    connecting:['正在读取设备',''],
    switching:['正在切换账号',''],
    package:['远程组件缺失','重新安装 nx。']
  };
  const routeLabels = {
    relay_empty:['配置中继地址','请先在自有服务器上部署自托管 HTTPS 中继服务。'],
    relay_idle:['正在连接中继',''],
    relay_connecting:['正在连接中继',''],
    relay_offline:['电脑与中继已断开','请检查网络和服务状态。'],
    relay_denied:['中继未接受此电脑','请核对服务器登记信息。'],
    relay_certificate:['无法验证中继证书','请检查中继地址与证书。'],
    relay_identity:['请重新保存中继地址','本地登记凭据不可用。'],
    tailscale_disabled:['Tailscale 未启用','手机和电脑需加入同一私网。'],
    private_offline:['私网未就绪','请检查网卡、地址与端口。'],
    tailscale_missing:['电脑未安装 Tailscale',''],
    tailscale_offline:['Tailscale 私网未就绪','确认两端已加入同一私网，且 10000 端口空闲。'],
    route_busy:['远程端口被占用','请关闭 10000 端口的其他服务或公网访问。'],
    network:['正在检查线路',''],
    wifi_unavailable:['局域网未就绪','手机与电脑需在同一局域网。'],
    wifi_busy:['端口 8767 已被占用','请关闭占用该端口的程序再重试。'],
    wifi_error:['无法连接局域网','请检查网络和防火墙后重试。']
  };
  const laneNames = {relay:'云中继', tailscale:'私网', wifi:'局域网'};
  let state = {enabled:false, reason:'starting', devices:[], pair:null};
  let loaded = false, entering = false;
  let expiredPair = null, pendingImage = null;
  let editing = null, removing = null, running = null, polling = false, generation = 0;
  let error = '', mode = '', waitingForRoute = false;
  let freshDevice = '', freshTimer = 0;
  let trayDiscovered = null, preferences=false, picker=false;
  const routeNames={cloud:'云中继',private:'私网',lan:'局域网'};
  const routeKeys={relay:'cloud',tailscale:'private',wifi:'lan'};
  let manage='', target='', confirm=null;
  const methods = Object.entries(laneNames);
  const routeActions = {tailscale_disabled:['启用','enable-tailscale']};

  function command(label, action, attrs='', options={}) {
    return actionButton({content:label, action:'remote-'+action, attrs, size:'small', ...options});
  }
  function desktopStatus() {
    return state.desktop || (state.reason==='ready'?'connected':'connecting');
  }
  const privateConfigured = () => Boolean(state.private);
  const issuing = () => mode==='relay' && state.issuing;
  function pendingRequest() {
    if (!canPair()) return null;
    return state.pending?.find(row=>(row.mode || state.pair?.mode)===mode);
  }
  function canPair() {
    return state.enabled && state.pairingReady && state.routes?.[mode]==='ready'
      && (mode!=='tailscale' || privateConfigured());
  }
  function currentPair() {
    if (state.enabled && mode==='relay' && state.routes?.relay==='relay_idle' && expiredPair?.mode===mode)
      return expiredPair;
    if (!canPair()) return null;
    if (state.pair?.mode===mode) return state.pair;
    // Keep the expired code on screen until it is refreshed: the overlay is
    // the affordance, so the card must not disappear on its own.
    return expiredPair?.mode===mode ? expiredPair : null;
  }
  async function enter(ctx) {
    entering = true;
    waitingForRoute = !preferences;
    await perform(ctx,preferences?'status':'recheck');

  }
  function remainingSeconds() {
    const pair = currentPair();
    if (!pair?.expiresAt) return 0;
    return Math.max(0, Math.ceil(pair.expiresAt - Date.now()/1000));
  }
  function secondsText(remaining) {
    const min=String(Math.floor(remaining/60)).padStart(2,'0');
    const sec=String(remaining%60).padStart(2,'0');
    return min+':'+sec;
  }
  // Only the explicit pairing copy may include the ticket.
  function siteAddress(value, pairing = false) {
    if (!value) return '';
    try {
      const url = new URL(value);
      if (url.protocol !== 'http:' && url.protocol !== 'https:') return '';
      if (url.username || url.password) return '';
      url.search = '';
      if (!pairing) url.hash = '';
      else if (!/^#pair=[\w-]+(?:&k=[\w-]+)?$/.test(url.hash)) return '';
      return url.href;
    } catch { return ''; }
  }
  function pairingLink() {
    const pair = state.pair;
    if (!canPair() || pendingRequest() || pair?.mode!==mode ||
        !(pair.expiresAt>Date.now()/1000) || (mode==='relay' && state.relayDeviceLimit)) return '';
    return siteAddress(pair.url,true);
  }
  // One dot state per route: green ready, amber checking, gray not ready.
  function routeDot(id) {
    const reason = state.routes?.[id];
    if (!loaded) return 'checking';
    if (!state.enabled) return 'off';
    if (entering && id===mode) return 'checking';
    if (id==='tailscale' && !privateConfigured()) return 'off';
    if (id==='relay' && state.issuing) return 'checking';
    if (['connecting','switching'].includes(desktopStatus())) return 'checking';
    if (reason==='ready') return state.pairingReady ? 'ready' : 'off';
    if (reason==='network'||reason==='relay_connecting'||reason==='relay_idle') return 'checking';
    return 'off';
  }
  function routeChoices(locked) {
    const options = methods.map(([id,label])=>[id,id==='wifi'&&mode===id?'局域网 · 明文':id==='tailscale'&&state.private?'私网 · 明文':label,routeDot(id)]);
    const disabled = state.enabled ? locked : 'disabled';
    return segmented({label:'选择连接方式', action:'remote-mode', options,
      value: mode || 'relay', className:'remote-routes', attrs:`data-disabled="${!state.enabled}"`, disabled});
  }
  const pairedDevices=()=>state.devices.filter(d=>!d.retry);
  function shortName(device) {
    const same=pairedDevices().filter(d=>d.name===device.name);
    return esc(device.name)+(same.length>1?' · '+esc(device.id.slice(-6)):'');
  }
  function deviceMeta(device) {
    if(device.retry)return '<small class="remote-retry">保存失败，请再次移除</small>';
    const routes=device.bound_routes||[routeKeys[device.mode]];
    const labels=routes.map(key=>routeNames[key]).filter(Boolean).join('、');
    const active=routeNames[device.active_route];
    const path=active?active+(device.active_transport==='webrtc'?'直连':''):labels;
    const line=[device.browser,path].filter(Boolean).join(' · ');
    const dot=active||device.live?'<i class="remote-live" aria-label="在线"></i>':'';
    return line?`<small title="${esc(line)}">${dot}${esc(line)}</small>`:'';
  }
  function inlineConfirm(label,action,attrs='',note=''){
    return `<div class="inline-confirm">${note?`<span>${esc(note)}</span>`:''}
      ${command('取消','cancel')}${command('确认'+label,action,attrs,{tone:'danger'})}</div>`;
  }
  function deviceDetails(device,attr,usable){
    if(manage!==device.id)return '';
    const other=pairedDevices().filter(d=>d.id!==device.id);
    const add=methods.filter(([key])=>!device.bound_routes?.includes(routeKeys[key])).map(([key,label])=>
      command(label,'add-route',attr+` data-value="${key}"${usable&&state.enabled&&state.routes?.[key]==='ready'?'':' disabled'}`)).join('');
    const grants=(device.grants||[]).map(g=>{
      const name=[g.browser,routeNames[g.route],g.write?'':g.ledger?'只读账本':'仅查看额度'].filter(Boolean).join(' · ');
      const same=device.grants.filter(r=>r.route===g.route).length>1;
      const attrs=attr+` data-grant="${esc(g.id)}"`;
      const label=esc(name)+(same?' · '+esc(g.id.slice(-6)):'');
      const action=confirm?.grant===g.id?inlineConfirm('解绑','unbind',attrs):command('解绑','ask-unbind',attrs);
      return `<div class="device-detail" data-key="${esc(g.id)}"><span>${label}</span>${action}</div>`;
    }).join('');
    const merge=other.map(d=>command(shortName(d),'ask-merge',attr+` data-source="${esc(d.id)}"`)).join('');
    const source=other.find(d=>d.id===confirm?.source);
    return `<div class="device-details">
      ${add?`<div class="device-detail"><span>添加线路</span>${add}</div>`:''}
      ${grants}
      ${source?inlineConfirm('合并','merge',attr+` data-source="${esc(source.id)}"`,'将「'+source.name+'」并入「'+device.name+'」')
        :merge?`<div class="device-detail"><span>合并其他设备</span>${merge}</div>`:''}
    </div>`;
  }
  function deviceRow(device, usable, sharing=null) {
    const id=esc(device.id),attr=`data-device="${id}"`,disabled=usable?'':' disabled';
    const stateName=editing===device.id?'rename':removing===device.id?'remove':'idle';
    const buttons=editing===device.id
      ? tool('check','remote-save','保存设备名称',attr,'save-check')+tool('close','remote-cancel','取消')
      : removing===device.id ? inlineConfirm('移除','confirm',attr)
      : (device.retry?'':tool('edit','remote-rename','重命名 '+device.name,attr+disabled))
        +tool('trash','remote-revoke','移除 '+device.name,attr+disabled);
    const toggle=!device.retry && stateName==='idle';
    const tag=toggle?'button':'div';
    const attrs=toggle?`type="button" data-action="remote-manage" ${attr}${disabled} title="管理线路" aria-expanded="${manage===device.id}"`:'';
    const copy=editing===device.id
      ? `<input class="field" id="remote-name" maxlength="64" aria-label="设备名称" value="${esc(device.name)}">`
      : `<span class="remote-identity"><strong title="${esc(device.name)}">${esc(device.name)}</strong>${deviceMeta(device)}</span>`;
    return `<li class="remote-device" data-key="${id}" ${freshDevice===device.id?'data-new="true"':''} ${sharing?'data-sharing="true"':''}>
      <${tag} class="remote-device-copy" ${attrs}><span class="remote-device-icon">${icon('phone')}</span>${copy}</${tag}>
      <div class="remote-device-actions" data-motion-identity="remote-actions:${id}:${stateName}">${buttons}</div>
      ${deviceDetails(device,attr,usable)}</li>`;
  }
  function view(globalSettings=false) {
    const {enabled, devices, sharing} = state;
    const locked = running || !loaded || desktopStatus()==='switching' ? 'disabled' : '';
    const powerLabel = !loaded ? '正在读取远程连接状态'
      : enabled ? '远程连接已开启，点击暂停' : '远程连接已暂停，点击开启';
    const powerIcon = !loaded ? 'statusDotMuted' : enabled ? 'statusDot' : 'statusTriangle';
    const power = tool(powerIcon,'remote-toggle',powerLabel,
      `title="${powerLabel}" data-enabled="${enabled}" aria-pressed="${enabled}" ${locked}`,'','remote-power');
    const headActions = power+tool('sliders','remote-preferences','远控设置',`title="远控设置" ${locked}`);
    if(preferences)return {title:'远控设置',cls:'settings-body',headActions:'',backAction:globalSettings?'back':'remote-overview',
      body:continuitySettings(locked)};
    const base = {headActions, cls:'remote-body'};
    const active = sharing?.id && devices.find(d=>d.id===sharing.id||d.grants?.some(g=>g.id===sharing.id));
    const first = active ? deviceRow(active,state.deviceManagementReady&&!locked,sharing) : '';
    const rows = first + devices.filter(d=>d!==active).map(d=>deviceRow(d,state.deviceManagementReady&&!locked)).join('');
    const list = `<section class="remote-devices" aria-labelledby="remote-devices-title">
      <div class="remote-devices-head">
        <h3 id="remote-devices-title" class="section-heading" tabindex="-1">已配对设备<span>${devices.length} 台</span></h3>
        ${sharing?`<div class="remote-sharing-text" data-sharing="true"><span>${esc(active?.name||sharing.name)} 正在${sharing.control?'操控':'查看'} ${esc(sharing.window)}</span><button type="button" class="remote-sharing-stop" data-action="remote-stop">停止</button></div>`:''}
      </div>
      ${state.stopSave==='pending'?'<p class="section-note remote-stop-save" role="status">共享已停止，状态尚未保存。重试期间请勿重启。</p>':''}
      <ul class="remote-device-list surface-card">${rows||'<li class="remote-device remote-empty">暂无已配对设备</li>'}</ul>
    </section>`;
    const assigned=devices.find(d=>d.id===target);
    const context=confirm?.disconnect?`<div class="surface-card remote-inline">${inlineConfirm(confirm.disconnect==='stop'?'停止':'暂停','disconnect','','手机已连接，继续将断开远控。')}</div>`
      :assigned?`<div class="surface-card remote-inline">为「${shortName(assigned)}」添加${laneNames[mode]}${command('取消','untarget')}</div>`:'';
    return {...base, title:'远程连接', body:routeChoices(locked)+context+pairingPanel(locked)+list};
  }

  function continuitySettings(locked) {
    const settings = state.continuitySettings;
    if (!settings) return '<p class="section-note" role="status">'+esc(error||'正在读取远控设置…')+'</p>';
    const {settingsGroup,selectionButton,switchButton}=window.NXComponents;
    const toggle=(label,key)=>`<div class="toggle-line surface-card"><span>${label}</span>${switchButton({
      label,key,checked:settings[key],action:'remote-feature-toggle',attrs:`data-feature="${key}" ${locked}`
    })}</div>`;
    const names=[...new Set([...settings.notificationApps,...(trayDiscovered||[])])];
    const choices=names.map(name=>{
      const checked=settings.notificationApps.includes(name);
      const button=selectionButton({label:name,checked,action:'remote-notice-select',email:name,
        disabled:!!locked||(!checked&&settings.notificationApps.length>=16)});
      return `<div class="relay-account-row collection-row"><span class="relay-account-name">${esc(name)}</span>${button}</div>`;
    }).join('');
    const apps=`<div class="surface-card remote-app-picker">
      <button type="button" class="link-row" data-action="remote-picker" aria-expanded="${picker}" ${locked}>
        <span>通知应用</span><span class="disclosure-meta">${settings.notificationApps.length} 个应用 ${icon('chevron')}</span>
      </button>${picker?`<div class="relay-account-list remote-app-choices">${choices}</div>`:''}</div>`;
    const row=(route,name,summary)=>`<div class="connection-lane"><button class="remote-config-link" data-action="connection-${route}">
      <strong>${name}</strong><small>${summary}</small>${icon('chevron')}</button></div>`;
    const path=`<div class="toggle-line surface-card"><span>自动切换线路<small>局域网优先，其次私网，最后云中继</small></span>
      ${switchButton({label:'自动切换线路',checked:state.auto_path!==false,action:'remote-auto-path',attrs:locked})}</div>`;
    return settingsGroup('连接',path+`<article class="connection-lanes surface-card">
      ${row('relay','云中继',state.routes?.relay==='ready'?'已连接':state.relay_url?'已配置':'未配置')}
      ${row('private','私网',state.private?'手动扫码监听':state.auto_path===false?'未开启':'自动直连')}
      ${row('wifi','局域网',state.routes?.wifi==='ready'?'可直连':'未就绪')}</article>`)+
      settingsGroup('通知',toggle('电脑通知同步到手机','notifications')+apps);
  }

  function panel(symbol,title,content,actions='') {
    return `<div class="remote-stage"><div class="remote-qr-wrap">
      <div class="remote-qr-card surface-card remote-glass-panel" role="status">
        <span class="remote-state-icon ${symbol==='refresh'?'spinner':''}" data-tone="${symbol==='warning'?'warn':''}">${icon(symbol)}</span>
        <h3>${esc(title)}</h3>${content}
      </div>
    </div></div>
    ${actions?`<div class="remote-bar remote-actions-row remote-qr-meta">${actions}</div>`:''}`;
  }

  function confirmation(locked) {
    const pending = pendingRequest();
    if (!pending) return '';
    const attr = 'data-device="'+esc(pending.id)+'" '+locked;
    const permission = '允许手机读取额度和用量账本、查看并操控窗口和整个屏幕。';
    const assigned=pairedDevices().find(d=>d.id===pending.device_id);
    if(pending.approved)return '<strong>等待手机完成配对…</strong>';
    const targets=pending.device_id?'':pairedDevices().map(d=>
      `<button type="button" data-action="remote-allow" data-target="${esc(d.id)}" aria-describedby="remote-permissions" ${attr}>${shortName(d)}</button>`).join('');
    return `<section class="remote-confirmation" role="group" aria-labelledby="remote-confirm-title">
      <h3 id="remote-confirm-title">${state.alert?'多次请求，请核对 · ':''}${esc(pending.ua||'未知设备')}</h3>
      ${pending.browser?`<small>${esc(pending.browser)} · ${laneNames[mode]}</small>`:''}
      <span class="sr-only" id="remote-permissions">${permission}</span>
      <div class="remote-decisions">
        <button type="button" data-action="remote-deny" ${attr}>拒绝</button>
        <button type="button" data-action="remote-allow" aria-describedby="remote-permissions" title="${permission}" ${attr}
          data-target="${esc(pending.device_id||'')}">${assigned?'批准添加':'批准为新设备'}</button>
      </div>
      ${assigned?`<small>添加至「${shortName(assigned)}」</small>`:targets?`<small>归并到已有设备</small><div class="remote-targets">${targets}</div>`:''}
    </section>`;
  }

  // Keep the outgoing controls visible only for the opacity transition.
  function fadeOut(layer,content) {
    const fade = layer.getAnimations().find(a=>a.transitionProperty==='opacity');
    if (!fade) return;
    layer.replaceChildren(...content);
    for (const button of layer.querySelectorAll('button')) button.disabled=true;
    fade.finished.then(()=>{
      if (layer.dataset.active==='false') layer.replaceChildren();
    },()=>{}); // Reversing the transition cancels this fade.
  }

  function pairingPanel(locked) {
    if (!loaded) return panel('refresh','正在读取远程连接','');
    if (!state.enabled) return scan(null,locked);
    if (entering) return panel('refresh','正在检查线路','');
    const primary = {tone:'primary'};
    if (mode==='tailscale' && !privateConfigured()) {
      const hint = state.private_direct
        ? '云中继配对后，可自动切换到私网直连。'
        : state.auto_path===false?'在远控设置中开启自动切换线路，或设置手动扫码。':'手动扫码需要选择并保存私网网卡。';
      return panel('desktop','手动扫码未开启','<p>'+hint+'</p>',
        actionButton({content:'配置私网',action:'connection-private',attrs:locked,size:'small',...primary}));
    }
    if (mode==='relay' && state.relayDeviceLimit) return scan(null,locked,state.relayDeviceLimit);
    if (pendingRequest()) return scan(currentPair(),locked);
    const desktop = desktopStatus();
    if (['connecting','switching','package'].includes(desktop)) {
      const [title,hint] = desktopLabels[desktop];
      return panel('desktop',title,esc(hint));
    }
    const relay = mode==='relay';
    const settings = '<button type="button" class="remote-qr-overlay-btn" data-action="'+
      (relay?'connection-relay':'connection-private')+'" '+locked+'>'+ (relay?'配置云中继':'配置私网')+'</button>';
    if (relay && !state.relay_url) {
      const restore = state.default_relay;
      const description = restore ? '这台电脑已登记，可恢复原有连接。' : '配置中继地址后即可扫码。';
      const action = restore ? command('恢复中继连接','restore',locked,primary)
        : actionButton({content:'配置云中继',action:'connection-relay',attrs:locked,size:'small',...primary});
      return panel('globe','云中继未开启','<p>'+description+'</p>',action);
    }
    const pair = currentPair();
    const reason = state.routes?.[mode];
    if (pair || issuing() || (relay && ['relay_connecting','relay_idle'].includes(reason)) || (locked && canPair()))
      return scan(pair,locked);
    if (canPair()) return scan(null,locked,0,true);
    if(reason==='unavailable')return panel(relay?'globe':'desktop',mode==='wifi'?'局域网未就绪':'私网未就绪',mode==='wifi'?'<p>请检查本机网络连接</p>':settings);
    if(reason==='network'||!reason)return panel('refresh','正在检查线路','');
    const [title,hint] = reason==='ready' ? ['配对服务暂不可用','']
      : routeLabels[reason] || (relay?routeLabels.relay_offline:mode==='wifi'?routeLabels.wifi_unavailable:routeLabels.private_offline);
    let actions;
    if (relay) {
      actions = (state.registration?command('复制登记信息','registration',locked):'')
        +command('重新连接','pair',locked,primary);
    } else actions = (routeActions[reason]?command(...routeActions[reason],locked):'')+command('重新检测','check',locked,primary);
    return panel(relay?'globe':'desktop',title,'<p>'+esc(hint)+'</p>'+(mode!=='wifi' && reason!=='ready'?settings:''),actions);
  }

  function scan(pair,locked,limit=0,ready=false) {
    const qr = state.enabled && !limit ? pair?.qr || (pendingImage?.mode===mode && pendingImage.qr) : null;
    const left = remainingSeconds();
    const expired = Boolean(pair && (pair.paired || left<=0));
    const failed = !!pair && !qr;
    const warn = !!pair && !expired && left<=30;
    const address = siteAddress(pair?.url);
    const copyReady = Boolean(pairingLink());
    const hint = {relay:'加密中继',wifi:'HTTP 明文',tailscale:state.private?'HTTP 明文':'Tailscale'}[mode];
    let overlay = confirmation(locked);
    if (!state.enabled) overlay = `
      ${icon('pause')}<strong>远程连接已暂停</strong>
      <button type="button" class="remote-qr-overlay-btn" data-action="remote-toggle" ${locked}>恢复远程连接</button>`;
    else if (limit) overlay = `
      <strong>已达中继设备上限</strong>
      <small>最多连接 ${limit} 台设备。移除一台后可继续配对。</small>
      <button type="button" class="remote-qr-overlay-btn" data-action="remote-devices">管理设备</button>`;
    else if (!overlay && ready) overlay = `
      <button type="button" class="remote-qr-overlay-btn" data-action="remote-pair" ${locked}>生成二维码</button>`;
    else if (!overlay && !pair) overlay = `<div class="remote-issuing">${mode==='relay'?'正在连接中继…':'正在生成二维码…'}</div>`;
    else if (!overlay && (expired || failed)) overlay = `
      <strong>${expired?(pair.paired?'已配对':'二维码已过期'):'二维码生成失败'}</strong>
      ${failed?'<small>请刷新后重新扫码</small>':''}
      <button type="button" class="remote-qr-overlay-btn" data-action="remote-pair" ${locked}>
        ${icon('refresh')}${failed?'重新生成':'刷新二维码'}</button>`;
    return `<div class="remote-stage"><div class="remote-qr-wrap">
      <div class="remote-qr-card surface-card" data-motion-identity="remote-qr:${mode}" data-paused="${!state.enabled}" data-expired="${expired}" data-issuing="${state.enabled&&!pair&&!limit&&!ready}">
        <div class="remote-qr-slot">${qr?`<img class="remote-qr-image" alt="配对二维码" src="${esc(qr)}">`:''}</div>
        <div class="remote-qr-overlay floating-surface" role="status" data-active="${!!overlay}" aria-hidden="${!overlay}">${overlay}</div>
      </div>
    </div></div>
      ${limit?'':`<div class="remote-bar remote-qr-meta"><div class="remote-pair-tools surface-card">
        <button type="button" class="remote-address" data-action="remote-copy" data-key="${expired?'expired':address||'empty'}"
          aria-label="${address?'复制配对链接 '+esc(address):'复制配对链接'}"${address?` title="${esc(address)}"`:''} ${address&&copyReady&&!expired&&!failed?locked:'disabled'}${address?'':' data-empty'}>
          <span class="remote-address-copy" aria-hidden="true">${icon('copy')}复制链接</span>
          <span class="remote-qr-hint sr-only">${hint}</span>
        </button>
        <span class="remote-qr-timer" data-warn="${warn}">
          ${failed?'<span>不可用</span>':expired?'<span class="remote-time-left" data-remote-seconds>00:00</span>':`
          <button type="button" class="remote-refresh-btn" data-action="remote-pair" aria-label="刷新二维码" title="刷新二维码" ${pair&&!pendingRequest()?locked:'disabled'}>
            <span class="remote-time-left"><span data-remote-seconds${!pair?' hidden':''}>${secondsText(left)}</span>${icon('refresh')}</span>
          </button>`}
        </span>
      </div></div>`}`;
  }

  function newlyPaired(previous, next) {
    if (!previous.pair || next.pair) return null;
    const known = new Map(previous.devices.map(d=>[d.id,d.grants?.length||0]));
    return next.devices.find(d=>!known.has(d.id)||(d.grants?.length||0)>known.get(d.id)) || null;
  }

  function setState(next, ctx) {
    const fresh = newlyPaired(state, next);
    const previousPair = state.pair;
    if (next.pair || !next.enabled) expiredPair = null;
    else if (state.pair?.expiresAt && state.pair.expiresAt<=Date.now()/1000) expiredPair = state.pair;
    loaded=true;
    if(!mode)mode=Object.hasOwn(laneNames,next.preferred_mode)?next.preferred_mode:'relay';
    state = next;
    if(target&&(!pairedDevices().some(d=>d.id===target)||!next.enabled||fresh))target='';
    if(manage&&!pairedDevices().some(d=>d.id===manage)){manage='';confirm=null;}
    // Only retain a same-line image under its own confirmation or issuing overlay.
    const image = previousPair?.mode===mode ? previousPair : pendingImage;
    pendingImage = canPair() && !next.pair && (pendingRequest() || issuing()) && image?.mode===mode
      ? image : null;
    if (!next.deviceManagementReady || !next.devices.some(d=>d.id===editing||d.id===removing)) {
      editing=removing=null;
    }
    if (!fresh) return;
    expiredPair = {...previousPair,expiresAt:0,paired:true};
    freshDevice = fresh.id;
    editing = removing = null;
    if (ctx) ctx.notify('已配对：' + fresh.name, {tone:'success'});
    clearTimeout(freshTimer);
    freshTimer = setTimeout(()=>{
      freshDevice = '';
      if (ctx?.active()) ctx.render();
    }, 2000);
  }

  let pollTimer;
  function checkIssuance(ctx) {
    clearTimeout(pollTimer);
    if (ctx.active() && issuing() && !state.pair && !error)
      pollTimer=setTimeout(()=>tick(ctx, document.getElementById('sheet')),150);
  }

  async function tick(ctx, root) {
    const counter = root?.querySelector('[data-remote-seconds]');
    if (counter) {
      const pair = currentPair();
      const left = remainingSeconds();
      counter.textContent = secondsText(left);
      const card = root.querySelector('.remote-qr-card');
      const expired = Boolean(pair) && left<=0;
      const warn = Boolean(pair) && !expired && left<=30;
      if (card && card.dataset.expired!==String(expired)) ctx.render();
      const timer = root.querySelector('.remote-qr-timer');
      if (timer) timer.dataset.warn = String(warn);
    }
    if (running || polling) return;
    const epoch = generation;
    polling = true;
    try {
      const result = await ctx.api('remote_connection','status');
      if (epoch !== generation || !ctx.active()) return;
      if (typeof result.enabled!=='boolean') throw Error();
      const recovered = error==='无法读取远程连接状态';
      if (recovered) error='';
      // A background tunnel can recover after losing its pairing ticket.
      // Only issue once on that transition, never while a bind is in flight.
      if (mode==='relay' && ['relay_offline','relay_connecting','relay_idle'].includes(state.routes?.relay)
          && result.routes?.relay==='ready' && !result.issuing && !result.pair && !error)
        waitingForRoute=true;
      if (recovered || JSON.stringify(state)!==JSON.stringify(result)) {setState(result, ctx);ctx.render();}
      if (shouldPair()) await perform(ctx,'pair',pairPayload(true));
    } catch {
      if (epoch===generation && ctx.active() && !error) {error='无法读取远程连接状态';ctx.notify(error,{tone:'error'});ctx.render();}
    } finally {polling=false;checkIssuance(ctx);}
  }

  function leave(api) {
    preferences=picker=false;manage=target='';confirm=null;
    clearTimeout(pollTimer);
    ++generation;
    const close = state.pair || state.pending?.length || state.issuing || running;
    state={...state,pair:null};
    waitingForRoute=false;
    entering=false;
    pendingImage=null;
    expiredPair=null;
    editing=removing=null;
    error='';
    freshDevice = '';
    clearTimeout(freshTimer);
    document.querySelector('.remote-qr-image')?.remove();
    if (close) {
      running = Promise.resolve(running).catch(()=>{}).then(()=>api('remote_connection','close')).catch(()=>{});
      const closing = running;
      closing.then(()=>{ if (running===closing) running=null; });
    }
  }

  async function discoverTray(ctx) {
    if (running) return;
    const epoch = generation, request = ctx.api('remote_connection','discover-tray');
    running = request;
    ctx.render();
    try {
      const result = await request;
      if (!Array.isArray(result.apps)) throw Error();
      if (epoch===generation && ctx.active()) trayDiscovered = result.apps;
    } catch {
      if (epoch===generation && ctx.active()) ctx.notify('无法读取托盘应用',{tone:'error'});
    } finally {
      if (running===request) running=null;
      if (epoch===generation && ctx.active()) ctx.render();
    }
  }

  function focusCancel(ctx,root){
    ctx.render();
    root.querySelector('.inline-confirm [data-action="remote-cancel"]')?.focus();
  }
  function pairPayload(automatic=false){
    return {mode,...(automatic?{automatic}:{}),...(target?{deviceId:target}:{})};
  }
  function settings(open){preferences=open;picker=false;}
  function inSettings(){return preferences;}

  async function handle(button, ctx, root) {
    const action = button.dataset.action.slice(7), id = button.dataset.device;
    if (running) return;
    error = '';
    if(action==='manage'||action==='ask-unbind'||action==='ask-merge'){
      const rows=action==='manage'&&!matchMedia('(prefers-reduced-motion: reduce)').matches
        ? [...root.querySelectorAll('.remote-device')]
          .filter(row=>row.dataset.key===id||row.dataset.key===manage)
          .map(row=>[row,row.offsetHeight]) : [];
      for(const [row] of rows){
        for(const animation of row.getAnimations())if(animation.id==='device-routes')animation.cancel();
      }
      editing=removing=null;
      manage=action==='manage'&&manage===id?'':id;
      confirm=action==='manage'?null:{grant:button.dataset.grant,source:button.dataset.source};
      if(confirm)focusCancel(ctx,root);else ctx.render();
      for(const [row,height] of rows){
        if(!row.isConnected||height===row.offsetHeight)continue;
        row.animate([{height:height+'px'},{height:row.offsetHeight+'px'}],
          {id:'device-routes',duration:190,easing:'ease-out'});
      }
      return;
    }
    if(action==='unbind'||action==='merge'){
      if(manage!==id||!confirm)return;
      const {grant,source}=confirm;
      if(action==='unbind'?!grant||grant!==button.dataset.grant:!source||source!==button.dataset.source)return;
      return perform(ctx,action,{deviceId:id,...(grant?{grantId:grant}:{sourceId:source})});
    }
    if(action==='auto-path')return perform(ctx,'auto-path',{enabled:state.auto_path===false});
    if(action==='preferences'||action==='overview'||action==='picker'){
      if(action==='picker')picker=!picker;
      else {settings(action==='preferences');confirm=null;manage='';}
      ctx.render();
      const body=root.querySelector('.sheet-body');
      body?.scrollTo(0,0);
      const destination=action==='picker'?'picker':preferences?'overview':'preferences';
      root.querySelector('[data-action="remote-'+destination+'"]')?.focus({preventScroll:true});
      if(body&&!matchMedia('(prefers-reduced-motion: reduce)').matches&&action!=='picker')
        body.animate([{opacity:0,transform:'translateX('+(preferences?16:-16)+'px)'},{opacity:1,transform:'none'}],
          {duration:200,easing:'cubic-bezier(.22,.72,.3,1)'});
      if(picker)await discoverTray(ctx);
      return;
    }
    if(action==='feature-toggle'||action==='notice-select'){
      const settings={...state.continuitySettings};
      const {email:name,feature}=button.dataset;
      if(action==='feature-toggle'){
        if(feature!=='notifications')return;
        settings[feature]=!settings[feature];
      }else{
        const selected=settings.notificationApps;
        settings.notificationApps=selected.includes(name)?selected.filter(app=>app!==name):[...selected,name];
      }
      return perform(ctx,'configure-continuity',settings);
    }
    if (action==='allow'||action==='deny') return perform(ctx,action,{id,...(button.dataset.target?{deviceId:button.dataset.target}:{})});
    if(action==='registration')return ctx.copy(button,state.registration);
    if (action==='stop'||action==='toggle'||action==='disconnect') {
      const verb=action==='disconnect'?confirm?.disconnect:action;
      if(!verb)return;
      if(action!=='disconnect'&&state.enabled&&(state.sharing||state.devices.some(d=>d.live))){
        editing=removing=null;manage='';confirm={disconnect:verb};focusCancel(ctx,root);return;
      }
      if(verb==='toggle'){expiredPair=null;waitingForRoute=!state.enabled;target='';}
      return perform(ctx,verb,action==='disconnect'?{confirmedDisconnect:true}:null);
    }
    if (action==='mode'||action==='add-route'||action==='untarget') {
      const nextMode = action==='untarget'?mode:button.dataset.value;
      if (!state.enabled || !methods.some(([id])=>id===nextMode)) return;
      if (nextMode===mode&&action==='mode'&&!target)return;
      target=action==='add-route'?id:'';
      if(target)root.querySelector('.sheet-body')?.scrollTo(0,0);
      manage='';confirm=null;
      mode=nextMode;
      expiredPair=null;
      pendingImage=null;
      waitingForRoute=mode!=='tailscale' || privateConfigured();
      if (canPair() || (mode==='relay' && state.relay_url && !state.relayDeviceLimit)) return perform(ctx,'pair',pairPayload());
      return perform(ctx,'clear',{mode});
    }
    if (action==='pair') {
      expiredPair=null;
      if (canPair()||mode==='relay') return perform(ctx,'pair',pairPayload());
      return;
    }
    if (action==='restore') return perform(ctx,'configure-relay',{profile:'default'});
    if (action==='check' || action==='enable-tailscale') {
      waitingForRoute=true;
      return perform(ctx,'recheck');
    }
    if (action==='devices') {
      root.querySelector('#remote-devices-title')?.focus();
      return;
    }
    if (action==='copy') {
      const link = pairingLink();
      if (link) await ctx.copy(button,link);
      return;
    }
    if (action==='rename' || action==='revoke' || action==='cancel') {
      if(action!=='cancel'||!confirm)manage='';
      confirm=null;
      editing = action==='rename'?id:null;
      removing = action==='revoke'?id:null;
      ctx.render();
      if (editing) {
        const field=root.querySelector('#remote-name');
        field?.focus();
        field?.select();
      } else if (removing) root.querySelector('[data-action="remote-confirm"]')?.focus();
      return;
    }
    const name = root.querySelector('#remote-name')?.value.trim();
    if (action==='save' && !name) {ctx.notify('请输入设备名称',{tone:'error'});return;}
    const operation = action==='save'?'rename':action==='confirm'?'revoke':action;
    const payload = ({save:{deviceId:id,name},confirm:{deviceId:id}})[action] ?? null;
    await perform(ctx,operation,payload);
  }

  function shouldPair() {
    return !preferences && waitingForRoute && canPair() && !issuing() && !currentPair() && !pendingRequest()
      && !(mode==='relay' && state.relayDeviceLimit);
  }
  async function perform(ctx, action, payload=null) {
    const epoch = ++generation;
    const request = running
      ? running.then(()=>epoch===generation && ctx.active() ? ctx.api('remote_connection',action,payload) : null)
      : ctx.api('remote_connection',action,payload);
    running = request;
    if (action==='pair') waitingForRoute=false;
    ctx.render();
    try {
      const result = await request;
      if (epoch!==generation || !ctx.active()) return;
      if(result?.confirmDisconnect && (action==='toggle'||action==='stop')){
        running=null;editing=removing=null;manage='';confirm={disconnect:action};focusCancel(ctx,document);return;
      }
      const {error:message,...next} = result;
      if(typeof next.enabled!=='boolean')throw Error(message);
      if(action==='configure-relay'||(action==='deny'&&!next.pair))waitingForRoute=true;
      setState(next, ctx);
      // The device list keeps this warning visible across polls until a save succeeds.
      const inline = action==='stop' && next.stopSave==='pending' ||
        action==='pair' && mode==='relay' && next.relayDeviceLimit;
      error=inline || !message ? '' : window.NXNotifications.failure(result,'远程操作失败');
      if (!error) {
        editing=removing=null;confirm=null;
        if(action==='merge'||action==='unbind')ctx.notify(action==='merge'?'设备已合并':'线路已解绑',{tone:'success'});
        if (action==='revoke'||action==='rename')
          ctx.notify(action==='revoke'?'已解除设备配对':'设备名称已更新',{tone:'success'});
      }
    } catch (failure) {
      if (epoch===generation) error=window.NXNotifications.failure(failure,entering?'无法读取远程连接状态':'远程操作失败');
      if (failure?.code==='bridge_result_unknown'&&epoch===generation&&ctx.active()) {
        try {
          const next=await ctx.api('remote_connection','status');
          if(epoch===generation&&ctx.active()&&next)setState(next,ctx);
        } catch (_) {}
      }
    } finally {
      if (running===request) running=null;
      if(epoch===generation)entering=false;
    }
    if (epoch!==generation || !ctx.active()) return;
    if (error) ctx.notify(error,{tone:window.NXNotifications.tone(error)});
    if (!error && shouldPair()) return perform(ctx,'pair',pairPayload(true));
    ctx.render();
    checkIssuance(ctx);
    return !error;
  }

  return {view, settings, inSettings, selectWifi:()=>{mode="wifi";}, fadeOut, enter, tick, leave, handle};
})();
