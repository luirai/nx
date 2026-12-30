/* Offline demonstration only. This file is NEVER linked into production panel.html. */
'use strict';
window.NXDemo = (() => {
  const clone=v=>JSON.parse(JSON.stringify(v));
  const recordedPasswords=new Map();
  const privateAdapters=[
    {id:'tailscale',name:'Tailscale',ip:'100.78.140.18',network:'100.78.140.18/32'},
    {id:'private',name:'虚拟网卡',ip:'10.8.0.6',network:'10.8.0.0/24'}
  ];
  let remote = {enabled:true,reason:'ready',desktop:'connected',pairingReady:true,deviceManagementReady:true,
    preferred_mode:'wifi',auto_path:true,private:null,relay_url:'',registration:'',
    routes:{relay:'relay_empty',tailscale:'unavailable',wifi:'ready'},
    continuitySettings:{notifications:false,notificationApps:['ChatGPT','Orca'],trayApps:[]},
    devices:[{id:'pad',device_id:'pad',write:false,ledger:true,name:'90pro',browser:'华为浏览器',mode:'relay',
      bound_routes:['cloud','lan'],grants:[{id:'a',route:'cloud',browser:'华为浏览器',write:false,ledger:true},{id:'b',route:'lan',browser:'Chrome',write:true}]},
      {id:'phone',device_id:'phone',write:true,ledger:true,name:'iPad',browser:'Safari',mode:'tailscale',
      bound_routes:['private'],grants:[{id:'c',route:'private',browser:'Safari',write:true}]}],pair:null};
  let holdExpiredPair = false;
  const schema=window.NX_CONFIG.settings;
  let state, usages, archives, resumeDetails, serial=0, generation=0;
  const sec=()=>Math.floor(Date.now()/1000);
  function defaultMembershipExpiry(createdAt) {
    const day = new Date(createdAt * 1000);
    day.setDate(day.getDate() + 30);
    return [day.getFullYear(), day.getMonth() + 1, day.getDate()]
      .map((value, index) => String(value).padStart(index ? 2 : 4, '0')).join('-');
  }
  function memberDate(account, manual) {
    account.manual_subscription_date = manual || null;
    account.membership_expiry = account.manual_subscription_date || defaultMembershipExpiry(account.created_at);
  }
  function demoAgentUsage(){
    const rows=['dsh','zcode','opencode','copilot','gemini','claude'].map(platform=>({
      id:platform,platform,name:'本机用量',tokens:'24000',daily:[],models:[],costs:[]
    }));
    const bucket=(window,remaining_fraction)=>({window,remaining_fraction,reset_time:new Date(Date.now()+7200000).toISOString()});
    const quota={updated_at:sec(),groups:[{name:'Gemini',buckets:[bucket('5h',.84),bucket('weekly',.07)]}]};
    rows.push({platform:'antigravity',id:'antigravity:0',active:true,name:'river***@example.com',quota,daily:[],models:[],costs:[]});
    rows[1].quota=quota;
    return {rows,device_usage:{...rows[0],platform:'antigravity'},available:{codex:true,...Object.fromEntries(rows.map(r=>[r.platform,true]))},
      stats:{codex:{tokens:'180000',models:[],costs:[]},codex_accounts:{}},costs:[]};
  }
  const nextVersion=()=>{if(window.NX_CONFIG.version==="2.4.6")return "0.1.8";const parts=window.NX_CONFIG.version.split('.').map(Number);parts[2]=(parts[2]||0)+1;return parts.join('.');};
  function isolated(kind,email,phase='waiting',message='等待登录'){
    state.login={mode:'isolated',kind,email,phase};
    state.login_progress={status:phase,message};
  }
  function seed(){
    window.NXDemoQR.reset();
    recordedPasswords.clear();
    generation++;
    holdExpiredPair = false;
    const n=sec(), day=86400;
    const defs=[['work-01@example.com','工作 01','plus',58,92],['work-02@example.com','工作 02','plus',17,29],
      ['studio@example.com','长任务','prolite',null,36],['backup@example.com','备用','plus',44,77],['remote@example.com','远程','plus',23,48]];
    const accounts=defs.map(([email,alias,plan,h,w],i)=>({email,alias,plan,identity_key:'email:'+email,ok:i!==4,credential_ready:true,
      err:i===4?'Codex 查询服务暂时出错，请稍后重试':null,error_code:i===4?-32603:null,bucket:'codex',fetched_at:n-60,
      windows:[...(h===null?[]:[{label:'5h',duration_mins:300,used:h,resets_at:n+3600+i*1200}]),{label:'周',duration_mins:10080,used:w,resets_at:n+(2+i)*day+13200}],
      credits:i===2?'12.50':null,snapshot_at:n-day*(i+1),created_at:n-day*(i+1),
      membership_expiry:defaultMembershipExpiry(n-day*(i+1)),
      banked_resets:i===0?{available_count:2,items:[
        {id:'fixture-reset-1',title:'完整额度重置',description:'可重置 5 小时与周额度',status:'available',reset_type:'codexRateLimits',granted_at:n-day,expires_at:n+8*day,expires_known:true},
        {id:'fixture-reset-2',title:'完整额度重置',description:null,status:'available',reset_type:'codexRateLimits',granted_at:n-day,expires_at:n+20*day,expires_known:true}
      ]}:i===1?{available_count:0,items:[]}:null,
      membership:{status:i===0?'cached_hint':'not_provided',date:i===0?n+12*day:null,date_kind:i===0?'entitlement_hint':null,
        source:i===0?'credential_claim':'not_available',verified:false,checked_at:null,observed_at:n-day,account_checked_online:false}}));
    state={version:window.NX_CONFIG.version,accounts,current:accounts[0].email,updated:n-60,switching:null,operation:null,adding:false,reauth:null,resume:null,
      last_error:null,last_result:null,recent_results:[],chatgpt_running:true,pending:null,location:null,relay_wait:null,
      update:{status:'idle',current:window.NX_CONFIG.version,installable:true,message:'检查是否有新版本',progress:0},
      hotkeys:accounts.map((a,i)=>({email:a.email,shortcut:`ctrl+alt+${i+1}`,registered:true})),
      settings:{...clone(schema.preferences),...clone(schema.restricted),relay_pick:null},
      vault:[
        {email:accounts[0].email,has_password:true,has_secret:true,code:'482913',remain:23,last_result:'ok'},
        {email:accounts[1].email,has_password:true,has_secret:true,code:'731044',remain:11,last_result:'phone'},
        {email:accounts[3].email,has_password:false,has_secret:true,code:'265908',remain:27,last_result:'email_code'}
      ]};
    state.mfa_pending=[];state.vault_error='';
    usages={};const totals=[18420680,26480300,60241200,9421800,5483200];
    accounts.forEach((a,i)=>{
      if(i===4){usages[a.email]={ok:false,err:'该账号暂时无法查询用量',attempted_at:n,identity_key:a.identity_key};return;}
      const today=new Date(n*1000);
      const end=Date.UTC(today.getFullYear(),today.getMonth(),today.getDate());
      const buckets=Array.from({length:90},(_,j)=>({startDate:new Date(end-(89-j)*day*1000).toISOString().slice(0,10),tokens:Math.round((Math.sin(j*.41+i)+1.2)*(i+1)*55000+(j%8)*13000)})).filter((_,j)=>!(i===0&&j===72));
      usages[a.email]={ok:true,source:'account/usage/read',scope:'chatgpt_account_activity',fetched_at:n-60,identity_key:a.identity_key,
        summary:{lifetimeTokens:totals[i],peakDailyTokens:Math.max(...buckets.map(b=>b.tokens)),currentStreakDays:[8,12,6,3][i],longestStreakDays:[24,31,18,9][i],longestRunningTurnSec:[720,1080,2160,480][i]},dailyUsageBuckets:buckets};
    });
    archives=[];resumeDetails=[];
  }
  function operation(kind,target,job){
    if(state.operation)return {ok:false,error:'当前操作尚未完成'};
    if(state.adding&&!['add_cancel','add_finish'].includes(kind))return {ok:false,error:'请先完成或取消添加'};
    const ticket=generation, id='demo-'+(++serial);state.last_error=null;state.last_result=null;
    state.operation={id,kind,target,phase:kind==='switch'?'保存当前快照 · 正在接力':kind==='usage'?'读取用量…':kind==='refresh'?'准备中':'正在处理…',started_at:sec()};
    if(kind==='switch')state.switching=target;
    setTimeout(()=>{
      if(ticket!==generation)return;
      try{job();state.last_result={id,kind,target,ok:true,message:state.operation.message};}
      catch(e){state.last_result={id,kind,target,ok:false};state.last_error={id,kind,target,message:e.message};}
      state.recent_results=(state.recent_results.concat([state.last_result])).slice(-8);
      state.operation=null;state.switching=null;
    },kind==='switch'?1500:550);
    return {ok:true,accepted:true,operation_id:id};
  }
  function commitSwitch(email){
    state.current=email;
    if(state.settings.relay_pick===email)state.settings.relay_pick=null;
    if(state.relay_wait?.email===email)state.relay_wait=null;
    else if(state.relay_wait)state.relay_wait.origin=email;
  }

  const ok={ok:true}, unsupported={ok:false,error:'离线预览不执行此操作'};
  const account=email=>state.accounts.find(a=>a.email===email);
  function valid(key,value){
    if(!Object.hasOwn(schema.preferences,key))return false;
    if(Object.hasOwn(schema.choices,key))return schema.choices[key].includes(value);
    if(Object.hasOwn(schema.ranges,key))return Number.isInteger(value)&&value>=schema.ranges[key][0]&&value<=schema.ranges[key][1];
    if(key==='query_timeout')return Number.isInteger(value)&&value>=schema.timeout_min&&value<=schema.timeout_max;
    if(key==='resume_message')return typeof value==='string'&&value.length>0&&Array.from(value).length<=schema.message_max&&
      !/^[\p{White_Space}]|[\p{White_Space}]$|\p{Cc}/u.test(value);
    return typeof value==='boolean';
  }
  function preferences(patch){
    if(!patch||typeof patch!=='object'||Array.isArray(patch)||!Object.entries(patch).every(([k,v])=>valid(k,v)))
      return {ok:false,error:'设置项或值不合法'};
    if(state.demo_preference_error)return {ok:false,error:'设置写入失败，请重试'};
    if(state.demo_hold_preference)return new Promise(()=>{});
    Object.assign(state.settings,patch);
    return ok;
  }
  function membership(email,enabled,relay){
    const row=account(email),key=relay?'auto_relay_excluded':'early_anchor_accounts';
    if(!row||typeof enabled!=='boolean'||(relay?enabled&&!window.NXComponents.relayPlan(row):row.plan!=='plus'))return {ok:false,error:'账号设置不合法'};
    const list=new Set(state.settings[key]);
    if(enabled!==relay)list.add(email);else list.delete(email);
    state.settings[key]=[...list].sort();
    return ok;
  }
  function snapshot(includeUsage){
    if(state.demo_connection_error)throw new Error('演示：本地服务暂时不可用');
    const rows=state.accounts.filter(a=>window.NXComponents.relayEligible(a,state.settings)&&a.windows?.length&&a.windows.every(w=>w.used<100&&w.resets_at>sec()));
    const ordered=(state.demo_order||rows).slice(),s=state.settings;
    const source=rows.find(a=>a.email===state.current);
    state.relay_hint=s.relay_pick?'picked':'';
    if(!s.relay_pick&&s.auto_relay&&source&&source.plan!=='plus'&&(s.prefer_plus_over_pro||s.balance_quota)){
      const remaining=a=>Math.min(...a.windows.map(w=>100-w.used)),current=remaining(source);
      const eligible=ordered.filter(a=>a!==source&&rows.includes(a));
      const target=(s.prefer_plus_over_pro&&eligible.find(a=>a.plan==='plus'))||
        (s.balance_quota&&eligible.find(a=>remaining(a)>=current+s.balance_gap_percent||
          (a.plan==='plus'&&current<=s.pro_reserve_percent&&remaining(a)>current)));
      if(target)ordered.unshift(...ordered.splice(ordered.indexOf(target),1));
      state.relay_hint=target?'ready':'threshold';
    }
    state.relay_order=ordered.map(a=>a.email);
    const next=state.settings.relay_pick||state.relay_order.find(e=>e!==state.current&&!state.settings.auto_relay_excluded.includes(e));
    state.relay_email=next||null;
    state.auto_relay_email=state.settings.auto_relay_excluded.includes(state.current)?null:state.relay_email;
    const result=clone(state);
    for(const entry of result.vault)if(entry.has_secret)entry.code_expires_at=sec()+30-sec()%30;
    if(includeUsage)result.agent_usage=demoAgentUsage();
    return result;
  }
  function remoteFixture(email,force={}){
    if(email==='toggle'||(email==='enter'&&!remote.enabled)){
      remote.enabled=!remote.enabled;
      remote.pair=null;
    }
    if(email==='discover-tray')return {apps:['Orca','微信','Microsoft Teams']};
    if(email==='configure-continuity')remote.continuitySettings=clone(force);
    if(email==='auto-path')remote.auto_path=force.enabled;
    if(email==='interfaces')return {interfaces:clone(privateAdapters)};
    if(email==='test-relay')return force.relay_url?{steps:['公网连接正常','证书有效','WSS 正常','电脑待登记']}:{error:'请先配置中继地址'};
    if(email==='test-private'||email==='configure-private'){
      const valid=privateAdapters.some(row=>row.id===force.id)&&/^\d+$/.test(force.port)&&+force.port>0&&+force.port<=65535;
      if((email==='test-private'||force.id)&&!valid)return {error:'invalid_or_unavailable_private_route'};
      if(email==='test-private')return {steps:['网卡、端口与网段已验证']};
      remote.private=force.id?clone(force):null;
      if(remote.pair?.mode==='tailscale')remote.pair=null;
    }
    if(email==='configure-relay'){
      remote.relay_url=force.relay_url;
      remote.registration=remote.relay_url?JSON.stringify({'demo-host':'demo-registration'}):'';
      remote.pair=null;
    }
    Object.assign(remote,{pairingReady:remote.enabled,reason:remote.enabled?'ready':'paused',
      desktop:remote.enabled?'connected':'paused',private_direct:remote.enabled&&remote.auto_path&&!remote.private,
      routes:{relay:!remote.relay_url?'relay_empty':remote.enabled?'ready':'relay_offline',
        tailscale:remote.enabled&&remote.private?'ready':'unavailable',wifi:remote.enabled?'ready':'unavailable'}});
    if (email==='pair') {
      if(remote.routes[force.mode]!=='ready')return {...clone(remote),error:'线路未就绪'};
      holdExpiredPair=false;
      const relaySite=force.mode==='relay'?remote.relay_url.replace(/\/+$/,'')+'/h/demo-host/demo-slot/':'';
      const privateSite=force.mode==='tailscale'
        ? 'http://'+(remote.private.host||privateAdapters.find(row=>row.id===remote.private.id).ip)+':'+remote.private.port+'/' : '';
      const staticPrivate={'http://100.78.140.18:8767/':'remote:tailscale','http://10.8.0.6:8767/':'remote:private'};
      // The offline preview has QR images for its sample origins.
      const image=staticPrivate[privateSite]||(relaySite==='https://relay.example.com/h/demo-host/demo-slot/'?'remote:relay':'remote:pair');
      const site=staticPrivate[privateSite]?privateSite:relaySite||'https://remote.example.invalid/';
      remote.pair={url:site+'#pair=demo-pair-ticket&k=demo-slot-key',qr:window.NX_DEMO_IMAGES[image],expiresAt:sec()+120,mode:force.mode};
    }
    if((email==='clear'||email==='pair')&&!force.automatic)remote.preferred_mode=force.mode;
    if (email==='close' || email==='clear' || (!holdExpiredPair && remote.pair?.expiresAt<=sec())) remote.pair=null;
    if(email==='merge'||email==='unbind'){
      const row=remote.devices.find(d=>d.id===force.deviceId);
      if(email==='merge'){
        const source=remote.devices.find(d=>d.id===force.sourceId);
        row.grants.push(...source.grants);
        remote.devices=remote.devices.filter(d=>d!==source);
      }else row.grants=row.grants.filter(g=>g.id!==force.grantId);
      row.bound_routes=[...new Set(row.grants.map(g=>g.route))];
      if(!row.grants.length)remote.devices=remote.devices.filter(d=>d!==row);
      else row.browser=row.grants[0].browser;
    }
    if (email==='rename') remote.devices=remote.devices.map(device=>device.id===force.deviceId?{...device,name:force.name}:device);
    if (email==='revoke') remote.devices=remote.devices.filter(device=>device.id!==force.deviceId);
    return clone(remote);

  }
  function pick(email){
    const a=state.accounts.find(a=>a.email===email);
    if(email&&(!a||email===state.current||!window.NXComponents.relayEligible(a,state.settings)))return {ok:false,error:'这个账号不能设为下一棒'};
    if(email&&(state.operation||state.adding||state.reauth))return {ok:false,error:'请先完成当前操作'};
    const exhausted=a?.ok&&a.windows?.some(w=>Number.isFinite(w.used)&&w.used>=100);
    if(exhausted){
      state.relay_wait={id:(++serial).toString(16).padStart(32,'0'),email,origin:state.current};
      if(state.settings.relay_pick===email)state.settings.relay_pick=null;
    }else{
      state.settings.relay_pick=email||null;
      if(!email||state.relay_wait?.email===email)state.relay_wait=null;
    }
    const mode=exhausted?'waiting':email?'picked':'cancelled';
    return {ok:true,mode,message:{waiting:'已安排，额度恢复后自动接力',picked:'已设为下一棒',cancelled:'已取消'}[mode]};}

  function history(){return clone(resumeDetails).map(s=>{
    for(const i of s.items){
      i.revision=s.id+'-'+i.thread_id+'-'+i.state;
      i.open_target=i.is_subagent?i.parent_thread_id:i.thread_id;
      i.retry_action??=null;
    }
    s.done=s.items.filter(i=>i.state==='done').length;
    s.failed=s.items.filter(i=>i.state==='failed').length;
    s.blocked=s.items.filter(i=>i.state==='blocked').length;
    s.waiting=s.items.length-s.done-s.failed-s.blocked;
    return s;
  });

  }
  function startLogin(kind,email){
    if(state.codex_missing)return {ok:true,accepted:false,codex_missing:true};
    isolated(kind,email||null);
    return {ok:true,accepted:true};
  }
  const fixtures={
    add_start:email=>startLogin('add',email),reauth_start:email=>startLogin('reauth',email),
    mark_resume_seen(id){
      if(state.resume?.id===id&&!['switching','resuming','queued','waiting_account'].includes(state.resume.phase))state.resume=null;
      return ok;
    },
    retry_resume_task(revision,thread){
      const session=resumeDetails.find(s=>s.items.some(i=>s.id+'-'+i.thread_id+'-'+i.state===revision));
      const item=session?.items.find(i=>i.thread_id===thread);
      if(!item?.retry_action)return unsupported;
      Object.assign(item,{state:'queued',note:'等待接续',retry_action:null});
      session.phase='resuming';
      state.resume={id:session.id,phase:session.phase,done:0,failed:0,total:session.items.length};
      return ok;
    },
    get_data:snapshot, set_preferences:preferences, remote_connection:remoteFixture,
    redeem_relay_invite:(url,code)=>url.startsWith('https://')&&code?remoteFixture('configure-relay',{relay_url:url}):{error:'请检查中继地址和邀请码'},
    set_auto_relay_account:(e,v)=>membership(e,v,true), set_early_anchor_account:(e,v)=>membership(e,v,false),
    set_relay_pick:pick, cancel_relay_pick(email){
        if(state.settings.relay_pick===email)state.settings.relay_pick=null;
        if(state.relay_wait?.email===email)state.relay_wait=null;
        return {ok:true,message:'已取消'};

    },
    get_resume_details:history, get_archives:()=>clone(archives),
    read_agent_usage:demoAgentUsage,read_usage:e=>clone(usages[e]||null),
    read_usage_all:days=>state.demo_usage_loading?null:window.NXMath.aggregate([...state.accounts,...archives.map(x=>({...x.account,archived:true}))],usages,days||30),
    switch:email=>account(email)?operation('switch',email,()=>commitSwitch(email)):unsupported,
    consume_reset(email,id){
        const a=state.accounts.find(a=>a.email===email),credit=a?.banked_resets?.items?.find(r=>r.id===id&&r.status==='available');
        if(!credit)return {ok:false,error:'这次重置已不可用'};
        return operation('reset',email,()=>{
          a.banked_resets.items=a.banked_resets.items.filter(r=>r.id!==credit.id);
          a.banked_resets.available_count=Math.max(0,a.banked_resets.available_count-1);
          a.windows.forEach(w=>{w.used=0;});a.fetched_at=sec();
          state.operation.message='额度已重置';
        });},
    set_account_hotkey(email,shortcut){
        const item=state.hotkeys.find(item=>item.email===email);if(!item)return {ok:false,error:'账号不存在'};
        if(shortcut&&state.hotkeys.some(other=>other.email!==email&&other.shortcut===shortcut))return {ok:false,error:'这个快捷键已分配给其他账号'};
        item.shortcut=shortcut||null;item.registered=!!item.shortcut;return {ok:true};},
    update_account_meta(email,patch){
        if(state.demo_save_error)return {ok:false,error:'保存失败，文件暂时被占用'};
        if(state.demo_hold_save)return new Promise(()=>{});
        const a=state.accounts.find(a=>a.email===email),p=patch;
        if(!a)return {ok:false,error:'账号不存在'};
        if(Object.hasOwn(p,'alias'))a.alias=p.alias;
        if(Object.hasOwn(p,'subscription_date'))memberDate(a,p.subscription_date);
        return {ok:true,meta:{alias:a.alias,subscription_date:a.manual_subscription_date??null,membership_expiry:a.membership_expiry}};},
    codex_capability:()=>state.codex_missing?{state:'missing',source:null}:{state:'available',source:'system'},
    vault_secret(payload){
        const entry=state.vault.find(v=>v.email===payload.email);
        if(!entry)return {ok:false,error:'没有保存这项资料'};
        const password=entry.has_password?(recordedPasswords.get(entry.email.toLowerCase())??'demo-password'):'';
        const values={password,exchange_code:'demo-redemption',exchange_url:'https://example.com/redeem',recovery_codes:'DEMO-RECOVERY'};
        return values[payload.field]?{ok:true,value:values[payload.field]}:{ok:false,error:'没有保存这项资料'};

    },
    vault_save(p){
      if(!account(p?.email)||!p.password||p.material)return unsupported;
      recordedPasswords.set(p.email.toLowerCase(),p.password);
      window.NXDemo.importAccount({email:p.email},{has_password:true});
      return ok;
    },
    authenticator_choose:()=>window.NXDemoQR.choose(state),
    mfa_choose(p){const item=window.NXDemoQR.choose(state,p.email);if(item.ok)state.mfa_pending=[item];return item;},
    mfa_commit:p=>window.NXDemoQR.commit(state,p),authenticator_commit:p=>window.NXDemoQR.commit(state,p),
    mfa_cancel(){window.NXDemoQR.reset();state.mfa_pending=[];return ok;},
    authenticator_cancel(){window.NXDemoQR.reset();return ok;},
    dismiss_error(id){if(state.last_error?.id===id)state.last_error=null;return ok;},
    resize_panel:()=>ok,hide:()=>ok,quit:()=>ok
  };
  async function call(method,...args){
    if(window.NXDataDemo?.handles(method))return window.NXDataDemo.call(method,...args);
    if(method==='relay')method='switch';
    if(!Object.hasOwn(fixtures,method))return {...unsupported};
    return clone(await fixtures[method](...args));
  }
  function scenario(which){
    seed();
    if(which==='quota-platforms')state.accounts=state.accounts.slice(0,2);
    if(which==='provider-accounts')state.provider_accounts=[
      {id:'demo-deepseek',provider:'deepseek',account:'日常调用',region:'intl',status:'fresh',
        snapshot:{captured_at:sec(),wallets:[{available:{currency:'CNY',amount:'128.64'}}]}},
      {id:'demo-moonshot',provider:'moonshot',account:'研究工作区',region:'cn',status:'fresh',
        snapshot:{captured_at:sec(),wallets:[{available:{currency:'CNY',amount:'48.20'}}]}}
    ];
    if(which==='codex-missing')state.codex_missing=true;
    if(which==='codex-downloading'){
      state.login={mode:'isolated',kind:'add',email:null,phase:'downloading'};
      state.login_progress={status:'downloading',message:'正在下载官方登录组件…'};
    }
    if(which.startsWith('update-')){
      const updates={
        'update-checking':{status:'checking',message:'正在检查更新…'},
        'update-current':{status:'current',version:window.NX_CONFIG.version,message:'当前已是最新版本'},
        'update-available':{status:'available',available:true,version:nextVersion(),message:'发现新版本',notes:'改善账号保存与版本更新体验。'},
        'update-downloading':{status:'downloading',available:true,version:nextVersion(),progress:63,message:'正在下载更新…'},
        'update-ready':{status:'ready',available:true,version:nextVersion(),progress:100,message:'下载已校验，点击重启并更新'},
        'update-error':{status:'error',message:'连接 GitHub 失败或下载中断，请检查网络后重试。'},
        'update-blocked':{status:'ready',available:true,version:nextVersion(),progress:100,message:'下载已校验，点击重启并更新'},
        'update-source':{status:'available',available:true,version:nextVersion(),installable:false,message:'发现新版本'},
        'update-notes':{status:'available',available:true,version:nextVersion(),notes:'改善登录完成提示。\n优化版本更新页排版。\n支持内置版本更新。\n'.repeat(8),message:'发现新版本'}
      };
      if(updates[which])Object.assign(state.update,updates[which]);
      if(which==='update-blocked')state.reauth={email:state.accounts[4].email,previous:state.current,phase:'login'};
    }
    if(which==='launch-pending')state.demo_hold_launch=true;
    if(which==='launch-failed')state.demo_launch_error=true;
    if(which==='first-launch-pending'||which==='first-launch-failed'){
      state.accounts=[];state.current=null;state.pending=null;
      state.demo_hold_launch=which==='first-launch-pending';state.demo_launch_error=which==='first-launch-failed';
    }
    if(which==='save-failed')state.demo_save_error=true;
    if(which==='save-pending')state.demo_hold_save=true;
    if(which==='preference-failed')state.demo_preference_error=true;
    if(which==='preference-pending')state.demo_hold_preference=true;
    if(which==='week-exhausted-auto-off'){state.accounts[0].windows[0].used=90;state.accounts[0].windows[1].used=100;}
    if(['relay-exhausted','relay-waiting','relay-exhausted-both'].includes(which)){
      state.accounts[1].windows[0].used=100;
      if(which==='relay-exhausted-both')state.accounts[1].windows[1].used=100;
      if(which==='relay-waiting')state.relay_wait={id:'00000000000000000000000000000001',email:state.accounts[1].email,origin:state.current};
    }
    if(which==='resume-progress'||which==='resume-failed'){
      const failed=which==='resume-failed';
      state.resume={id:'demo-resume',phase:failed?'failed':'resuming',done:failed?1:1,failed:failed?1:0,total:3};
      resumeDetails=[{id:'demo-resume',target:state.accounts[1].email,phase:state.resume.phase,updated_at:sec(),items:[
        {thread_id:'67cc833f-6330-5bae-a638-9232b5ddfa21',title:'研究任务 A',state:'done',note:'已接续'},
        {thread_id:'ea10a953-d3a4-53b9-b010-6361794c2a22',title:'研究任务 B',state:failed?'failed':'acting',note:failed?'无法确认原任务页面':''},
        {thread_id:'c6145efd-1ac7-5980-869c-909481558def',title:'研究任务 C',state:'waiting',reason:''}
      ]}];
    }
    if(which==='resume-waiting'){
      const origin=state.accounts[0].email;
      state.settings.auto_relay=true;
      for(const account of state.accounts)for(const w of account.windows||[])w.used=100;
      state.resume={id:'waiting:'+origin,phase:'waiting_account',done:0,failed:0,total:2};
      resumeDetails=[{id:state.resume.id,origin,target:null,phase:'waiting_account',updated_at:sec(),scheduled_at:sec()+5*3600,items:[
        {thread_id:'67cc833f-6330-5bae-a638-9232b5ddfa21',title:'等待账号的任务 A',state:'waiting',reason:''},
        {thread_id:'ea10a953-d3a4-53b9-b010-6361794c2a22',title:'等待账号的任务 B',state:'waiting',reason:''}
      ]}];
    }
    if(which==='resume-history'||which==='resume-history-many'){
      const item=(thread_id,title,state,reason)=>({thread_id,title,state,note:reason});
      resumeDetails=[
        {id:'history-today',target:state.accounts[1].email,phase:'done',updated_at:sec(),items:[
          item('67cc833f-6330-5bae-a638-9232b5ddfa21','今天的任务','done','已接续'),
          item('10000000-0000-4000-8000-000000000001','继续整理资料','done','已接续')]},
        {id:'history-old',target:state.accounts[2].email,phase:'failed',updated_at:sec()-2*86400,items:[
          item('ea10a953-d3a4-53b9-b010-6361794c2a22','较早的任务','failed','账号切换未完成'),
          item('10000000-0000-4000-8000-000000000002','补充实验记录','done','已接续')]},
        {id:'history-draft',target:state.accounts[1].email,phase:'failed',updated_at:sec()-86400,items:[
          item('c6145efd-1ac7-5980-869c-909481558def','整理桌面资料','failed','桌面未就绪'),
          item('10000000-0000-4000-8000-000000000003','检查未完成部分','done','已接续'),
          item('10000000-0000-4000-8000-000000000004','归纳当前结果','done','已接续')]}
      ];
      if(which==='resume-history-many')resumeDetails=Array.from({length:57},(_,index)=>{
        const failed=index%8===2;
        return {id:`history-many-${index}`,target:state.accounts[1].email,phase:failed?'failed':'done',updated_at:sec()-index*1800,
          items:[item(`20000000-0000-4000-8000-${String(index+1).padStart(12,'0')}`,index%5===0?`核对实验数据并整理本周所有任务的接续结果 ${index+1}`:`任务记录 ${index+1}`,failed?'failed':'done',failed?'桌面未就绪':'已接续')]};
      });
    }
    if(which==='resume-terminal-channels'){
      const item=(thread_id,title,state,reason)=>({thread_id,title,state,note:reason});
      resumeDetails=[
        {id:'terminal-today',target:state.accounts[1].email,phase:'done',updated_at:sec(),items:[
          item('67cc833f-6330-5bae-a638-9232b5ddfa21','在终端里继续的任务','failed','已调用 CLI，请核对原任务'),
          item('10000000-0000-4000-8000-000000000021','外部工具自行选号的任务','skipped','外部工具正在自行选号，已避让'),
          item('10000000-0000-4000-8000-000000000022','系统凭据被占用时的任务','skipped','外部工具正在使用系统凭据，自动接续已暂缓')]},
        {id:'terminal-yesterday',target:state.accounts[1].email,phase:'done',updated_at:sec()-86400,items:[
          item('10000000-0000-4000-8000-000000000023','原生续跑接管的任务','skipped','此会话由 Orca 负责接续'),
          item('10000000-0000-4000-8000-000000000024','跨账号历史不可解的任务','failed','原会话含跨账号不可解密的历史，请回原账号继续')]}
      ];
    }
    if(which==='stale')state.accounts.forEach(a=>a.fetched_at=sec()-3600);
    if(which==='expired')state.accounts[0].windows[1].resets_at=sec()-1;

    if(which==='empty'){state.accounts=[];state.current=null;usages={};state.pending='fresh-login@example.com';}
    if(which==='adding-home')isolated('add',null);
    if(which==='adding-ready')isolated('add',null,'retry','验证未完成，请重试');
    if(which==='isolated-waiting')isolated('reauth',state.accounts[1].email);
    if(which==='add-complete-no-current')state.current=null;
    if(which==='relay-week-priority'){
      state.current=state.accounts[0].email;
      state.accounts[1]={...state.accounts[1],alias:'上方账号',ok:true,windows:[{label:'5h',duration_mins:300,used:0,resets_at:sec()+18000},{label:'周',duration_mins:10080,used:88,resets_at:sec()+604800}]};
      state.accounts[2]={...state.accounts[2],alias:'下方账号',ok:true,plan:'plus',windows:[{label:'5h',duration_mins:300,used:54,resets_at:sec()+18000},{label:'周',duration_mins:10080,used:8,resets_at:sec()+604800}]};
      state.accounts=state.accounts.slice(0,3);
      state.demo_order=state.accounts.slice().reverse();
    }
    if(which==='relay-continuity'){
      const n=sec(),window=(label,duration,remaining,reset)=>({label,duration_mins:duration,used:100-remaining,resets_at:n+reset});
      state.accounts=[
        {...state.accounts[2],email:'current@example.com',alias:'当前 Pro',plan:'prolite',ok:true,windows:[window('周',10080,47,360000)]},
        {...state.accounts[1],email:'ample@example.com',alias:'充足账号',plan:'plus',ok:true,windows:[window('5h',300,100,18000),window('周',10080,53,500000)]},
        {...state.accounts[1],email:'emergency@example.com',alias:'应急账号',plan:'plus',ok:true,windows:[window('5h',300,1,10000),window('周',10080,53,580000)]},
        {...state.accounts[1],email:'stable-49@example.com',alias:'稳定 49',plan:'plus',ok:true,windows:[window('5h',300,100,18000),window('周',10080,49,400000)]},
        {...state.accounts[1],email:'stable-37@example.com',alias:'稳定 37',plan:'plus',ok:true,windows:[window('5h',300,100,18000),window('周',10080,37,300000)]},
        {...state.accounts[1],email:'empty@example.com',alias:'不可用账号',plan:'plus',ok:true,windows:[window('5h',300,100,18000),window('周',10080,0,80000)]},
      ];
      state.current=state.accounts[0].email;
      state.demo_order=[1,3,0,4,2].map(i=>state.accounts[i]);
      state.hotkeys=[];
    }
    if(which==='error-home'){
      state.accounts.push({...clone(state.accounts[1]),email:'sixth@example.com',alias:'第六个账号',identity_key:'sixth'});
      state.last_error={id:'demo-error',kind:'refresh',target:null,message:'操作失败；原数据未被主动删除，请重试'};
    }
    if(which==='first-run'){state.accounts=[];state.current=null;state.pending=null;state.chatgpt_running=false;usages={};}
    if(which==='long-names')state.accounts.forEach((a,i)=>a.alias=`业务自动化研发与技术支持账号 ${i+1} · 很长的账号名称用于布局回归`);
    if(which==='no-relay')state.accounts.forEach(a=>a.windows.forEach(w=>w.used=100));
    if(which==='resume-transitioning'||which==='resume-auto-sending'){
      const waiting=which==='resume-transitioning',reason=waiting?'desktop_transitioning':'';
      state.resume={id:'auto-current',phase:'resuming',done:0,failed:0,total:1};
      resumeDetails=[{id:'auto-current',target:state.current,phase:'resuming',updated_at:sec(),items:[
        {thread_id:'67cc833f-6330-5bae-a638-9232b5ddfa21',title:'核对尚未完成的步骤',state:waiting?'queued':'sending',note:reason}]}];
    }
    if(which==='resume-auto-blocked'){
      state.resume={id:'automatic-blocked',phase:'failed',done:0,failed:1,attention:0,total:1};
      resumeDetails=[{id:'automatic-blocked',target:state.current,phase:'failed',updated_at:sec(),items:[
        {thread_id:'67cc833f-6330-5bae-a638-9232b5ddfa21',title:'等待自动接续的任务',state:'blocked',note:'桌面连接已恢复',retry_action:'retry'}]}];
    }
    if(which==='archived'||which==='archived-history'){
      const account={...clone(state.accounts[1]),email:'archived@example.com',identity_key:'archived-demo'};
      archives=[{key:'demo-archive',email:account.email,archived_at:sec()-86400,account}];
      usages[account.email]={...clone(usages[state.accounts[1].email]),identity_key:account.identity_key};
      if(which==='archived-history'){
        account.alias='旧工作账号';
        account.fetched_at=sec()-60*86400;
        const old=usages[account.email];
        old.fetched_at-=86400*60;
        old.dailyUsageBuckets=old.dailyUsageBuckets.map(b=>({...b,startDate:new Date(Date.parse(b.startDate)-86400000*60).toISOString().slice(0,10)}));
      }
    }
    if(which==='usage-empty')usages={};
    if(which==='usage-loading')state.demo_usage_loading=true;
    if(which==='usage-duplicate'){state.accounts[2].identity_key=state.accounts[1].identity_key;usages[state.accounts[2].email].identity_key=state.accounts[1].identity_key;}
    if(which==='usage-identity-changed')usages[state.accounts[0].email].identity_key='another-member';
    if(which==='chatgpt-off')state.chatgpt_running=false;
    if(which==='member-none')state.accounts.forEach(a=>a.membership={status:'not_provided',date:null,verified:false,account_checked_online:false});
    if(which==='banked-partial')state.accounts[0].banked_resets={available_count:2,items:state.accounts[0].banked_resets.items.slice(0,1)};
    if(which==='banked-unknown')state.accounts[0].banked_resets=null;
    if(which==='detail-dense')state.accounts[0].credits='12.50';
    if(which==='detail-dense-other'){state.accounts[0].credits='12.50';state.current=state.accounts[2].email;}
    if(which==='reauth'){const a=state.accounts.at(-1);a.ok=false;a.error_code='reauth_required';a.err='登录状态需要恢复';state.current=state.accounts[0].email;}
    // A re-login target whose password and 2FA are already saved.
    if(which==='reauth-saved'){const a=state.accounts[1];a.ok=false;a.error_code='reauth_required';a.err='登录状态需要恢复';state.current=state.accounts[0].email;}
    if(which==='complete'){
      const a=state.accounts[4];a.ok=true;a.err=null;
      usages[a.email]={...clone(usages[state.accounts[0].email]),identity_key:a.identity_key,summary:{lifetimeTokens:5483200,currentStreakDays:3,longestStreakDays:10,peakDailyTokens:210000},dailyUsageBuckets:usages[state.accounts[0].email].dailyUsageBuckets.map(b=>({...b,tokens:Math.round(b.tokens*.3)}))};
    }
    if(which==='first-location'||which==='first-location-single'){state.accounts=[];state.current=null;state.pending=null;state.location={current:'C:\\Users\\demo\\Downloads\\ChatGPTnx',recommended:'D:\\ChatGPTnx',can_relocate:which==='first-location'};usages={};}
    if(which==='first-waiting'){state.accounts=[];state.current=null;state.pending=null;state.chatgpt_running=true;usages={};}
    if(which==='first-saving'){state.accounts=[];state.current=null;state.pending='first-account@example.com';state.operation={kind:'adopt',phase:'正在保存账号快照'};usages={};}
    if(which==='first-failed'){state.accounts=[];state.current=null;state.pending='first-account@example.com';state.last_error={id:'first-save-error',message:'演示：保存失败。',code:(new URLSearchParams(window.NX_PREVIEW_QUERY??location.search).get('failure')||'write')};usages={};}
    if(which==='connection-error')state.demo_connection_error=true;
    if(which==='refreshing')state.operation={kind:'refresh',phase:'正在读取额度 2/5'};
    if(which==='switching'){state.operation={kind:'switch',target:state.accounts[1].email,phase:'正在恢复目标账号快照'};state.switching=state.accounts[1].email;}
    if(which==='credits-zero')state.accounts[0].credits='0.00';
    if(which==='credits-unlimited')state.accounts[0].credit_info={status:'unlimited',balance:null};
    if(which==='credits-invalid')state.accounts[0].credit_info={status:'invalid',balance:null};
    if(which==='credits-precise')state.accounts[0].credits='123456789012345.6789';
    if(which==='membership-manual')memberDate(state.accounts[0],'2027-01-18');
    if(which==='banked-zero')state.accounts[0].banked_resets={available_count:0,items:[]};
    if(['banked-three','banked-five','banked-six'].includes(which)){
      const count={'banked-three':3,'banked-five':5,'banked-six':6}[which],a=state.accounts[0];
      a.banked_resets={available_count:count,items:Array.from({length:count},(_,i)=>({...a.banked_resets.items[0],id:`fixture-reset-${i+1}`,expires_at:sec()+(i+1)*86400,status:'available'}))};
    }
    if(which==='banked-many'){const a=state.accounts[0];a.banked_resets={available_count:8,items:Array.from({length:8},(_,i)=>({...a.banked_resets.items[0],id:`fixture-reset-${i+1}`,expires_at:sec()+(i+1)*86400,status:i===1?'redeeming':'available'}))};}
    if(which==='single-account')state.accounts=state.accounts.slice(0,1);
    if(which==='three-accounts')state.accounts=state.accounts.slice(0,3);
    if(which==='four-accounts')state.accounts=state.accounts.slice(0,4);
    if(which==='plan-types'){const plans=['pro','plus','free','go','business','enterprise','edu','unknown'];state.accounts=plans.map((plan,i)=>({...clone(state.accounts[i%4]),email:`plan-${i}@example.com`,alias:`${plan} 账号`,plan}));state.current=state.accounts[0].email;}
    if(which==='excluded-some')state.settings.auto_relay_excluded=[state.accounts[1].email,state.accounts[3].email];
    if(which==='excluded-all')state.settings.auto_relay_excluded=state.accounts.map(a=>a.email);
    if(which==='automation-on'){state.settings.auto_relay=true;state.settings.task_continuation=true;}
    if(which==='automation-off'){state.settings.auto_relay=false;state.settings.task_continuation=false;}
    if(which==='terminal-avoided'){state.settings.auto_relay=true;state.terminal_relay={notice:'检测到外部工具正在自行选号，自动接力已避让'};}
    if(which==='notify-low')state.settings.notify_low=true;
    if(which==='hotkey-conflict')state.hotkeys[0].registered=false;
    if(which.startsWith('adding-')||which.startsWith('reauth-')&&['login','saving','cancelling'].includes(which.split('-')[1])){
      const kind=which.startsWith('adding-')?'add':'reauth';
      const step=which.split('-')[1];
      const message={opening:'正在打开登录窗口',saving:'正在验证…',cancelling:'正在取消…'}[step];
      if(message){
        isolated(kind,kind==='add'?null:'remote@example.com',step==='opening'?'starting':'checking',message);
        state.operation={kind:kind+'_'+({opening:'start',saving:'finish',cancelling:'cancel'}[step]),phase:message};
      }else if(step==='login')isolated(kind,'remote@example.com');
      else if(step==='existing')isolated(kind,'work-02@example.com');
      else if(step==='credentials'){
        const email='new@example.com';
        state.vault.push({email,has_password:true,has_secret:true,code:'482913',remain:23});
        isolated(kind,email);
      }
      else if(step==='unchanged')isolated(kind,null,'retry','验证未完成，请重试');
    }
    if(which==='detail-timeout'){state.accounts[0].ok=false;state.accounts[0].error_code='timeout';}
    if(which==='detail-timeout-empty'){state.accounts[0].ok=false;state.accounts[0].error_code='timeout';state.accounts[0].windows=[];}
    if(which==='query-forbidden'){state.accounts[0].ok=false;state.accounts[0].error_code=403;state.accounts[0].paused=true;}
    if(which==='reset-forbidden')state.accounts[0].query_warning={scope:'reset_credits',paused:true,error_code:403};
    if(which==='query-cooling'){state.accounts[0].ok=false;state.accounts[0].error_code=429;state.accounts[0].retry_at=sec()+600;}
    if(which==='monitor-degraded')state.monitor_health={state:'degraded',failures:3,retry_at:sec()+60};
    if(which==='detail-missing'){state.accounts[0].ok=false;state.accounts[0].error_code='missing_snapshot';}
    if(which==='detail-schema'){state.accounts[0].ok=false;state.accounts[0].error_code=-32601;}
    if(which==='usage-zero')Object.values(usages).forEach(u=>{if(u.ok){Object.keys(u.summary).forEach(k=>u.summary[k]=0);u.dailyUsageBuckets.forEach(b=>b.tokens=0);}});
    if(which==='usage-refreshing')state.operation={kind:'usage',phase:'正在更新个人用量'};
    const specialResume={
      'resume-unknown':['结果未知','unresolved'],
      'resume-bridge-unavailable':['桌面未就绪','failed'],
      'resume-bridge-ambiguous':['桌面未就绪','failed'],
      'resume-native-missing':['未发送','failed'],
      'resume-no-window':['桌面未就绪','failed'],
      'resume-ambiguous':['桌面未就绪','failed'],
      'resume-success':['已接续','done'],
      'resume-skipped':['对话已继续','skipped'],
      'resume-switching':['','waiting']
    };
    if(specialResume[which]){
      const [reason,status]=specialResume[which],phase=which==='resume-switching'?'switching':status==='skipped'?'done':status;
      resumeDetails=[{id:'single-resume',target:state.accounts[1].email,phase,updated_at:sec(),items:[{thread_id:'67cc833f-6330-5bae-a638-9232b5ddfa21',title:'继续处理项目中的任务',state:status,note:reason,can_ack:which==='resume-unknown'}]}];
      state.resume={id:'single-resume',phase,done:status==='done'?1:0,failed:status==='failed'?1:0,unresolved:status==='unresolved'?1:0,skipped:status==='skipped'?1:0,attention:0,total:1};
    }
    if(which==='resume-delegated'){
      state.resume={id:'mixed',phase:'done',done:1,delegated:1,failed:0,blocked:0,waiting:0,total:2};
      resumeDetails=[{...state.resume,total:2,target:state.current,updated_at:sec(),items:[
        {thread_id:'67cc833f-6330-5bae-a638-9232b5ddfa21',title:'后台资料核对',state:'delegated',note:'交由 Orca'},
        {thread_id:'67cc833f-6330-5bae-a638-9232b5ddfa22',title:'整理研究资料',state:'done',note:'已接续'}
      ]}];
    }
    if(which==='resume-subagent-history'){
      const parents=['67cc833f-6330-5bae-a638-9232b5ddfa21','ea10a953-d3a4-53b9-b010-6361794c2a22'];
      const child=(suffix,label,state,reason,parent=parents[0])=>({thread_id:`10000000-0000-4000-8000-0000${suffix}`,title:'后台子任务：'+label,is_subagent:true,parent_thread_id:parent,parent_title:parent?'整理研究资料':null,state,note:reason});
      resumeDetails=[{id:'subagent-history',target:state.accounts[1].email,phase:'unresolved',updated_at:sec(),items:[
        child('00000001','资料核对','skipped','对话已继续'),
        child('00000002','规则检查','skipped','对话已继续'),
        child('00000003','来源复核','skipped','对话已继续',null),
        child('00000004','历史检查','unresolved','结果未知'),
        {thread_id:parents[0],title:'整理研究资料',state:'done',note:'已接续'},
        {thread_id:parents[1],title:'检查桌面应用',state:'done',note:'已接续'}
      ]}];
      state.resume={id:'subagent-history',phase:'unresolved',done:2,unresolved:1,skipped:3,total:6};
    }
    if(which==='archives-many')archives=Array.from({length:12},(_,i)=>{const email=`archived-${i+1}@example.com`;return {key:`archived-demo-${i+1}`,email,archived_at:sec()-i*86400,account:{...clone(state.accounts[1]),email,alias:`归档账号 ${i+1}`,identity_key:`archived-${i+1}`}};});
    if(which==='account-no-credential')state.accounts[0].credential_ready=false;
    if(which==='many')for(let i=5;i<14;i++)state.accounts.push({...clone(state.accounts[1]),email:`extra-${i}@example.com`,alias:`账号 ${i+1}`,identity_key:`extra-${i}`});
  }
  function simulate(event) {
    if(event==='authenticator-example'){
      const batch=document.querySelector('#sheet [data-disclosure="authenticator-import"] > summary[aria-expanded="true"] + .disclosure-body [data-action="authenticator-choose"]:not(:disabled)');
      const button=batch||document.querySelector('#sheet [data-action="binding-file"]:not(:disabled)');
      if(!button||!NXDemoQR.example(batch?'batch:phone':'new:'+button.dataset.email))return;
      button.click();
    }else if(event==='login'){
      state.chatgpt_running=true;
      if(state.login){
        const {kind,email}=state.login,who=email||'new@example.com';
        state.login_result={id:'demo-login-'+(++serial),kind,email:who,created:!account(who),updated:!!account(who),message:'登录已验证并保存',quota_ok:true};
        if(!account(who))window.NXDemo.importAccount({...clone(state.accounts[0]),email:who,alias:'新账号',identity_key:'email:'+who});
        state.login=state.login_progress=null;
      }
      else if(state.reauth)state.reauth=null;
      else if(!state.accounts.length)state.pending='first-account@example.com';
    }else if(event==='complete-resume'){
      for(const session of resumeDetails){session.phase='done';for(const item of session.items){item.state='done';item.note='已接续';item.retry_action=null;item.can_ack=false;}}
      if(state.resume)Object.assign(state.resume,{phase:'done',done:state.resume.total,failed:0,waiting_reason:null});
    }else if(event==='start-resume'){
      resumeDetails=[{id:'dynamic-resume',target:state.accounts[1]?.email,phase:'resuming',updated_at:sec(),items:[{thread_id:'67cc833f-6330-5bae-a638-9232b5ddfa21',title:'继续检查当前任务',state:'waiting',reason:''}]}];
      state.resume={id:'dynamic-resume',phase:'resuming',done:0,failed:0,total:1};
    }else if(event==='clear-status'){state.resume=null;state.last_error=null;}
    else if(event==='expire-pair'){
      // Hold the stale ticket so the phone shows its own expired state, the way
      // a real host answers until the countdown actually reaches zero.
      if(remote.pair){remote.pair={...remote.pair,expiresAt:sec()-1};holdExpiredPair=true;}
    }
    else if(event==='drop-pair'){holdExpiredPair=false;remote.pair=null;}
    else if(event==='recover-service')state.demo_connection_error=false;
    else if(event==='disconnect-service')state.demo_connection_error=true;
    else if(event==='restore-quota'){
      state.accounts.forEach(a=>{a.ok=true;a.err=null;a.error_code=null;a.fetched_at=sec();a.windows.forEach(w=>{w.used=20;w.resets_at=sec()+3600;});});
      const target=state.relay_wait?.email;
      if(target)operation('switch',target,()=>commitSwitch(target));
    }else throw new Error('未知演示事件');
  }
  seed();
  const params=new URLSearchParams(window.NX_PREVIEW_QUERY??location.search),requested=params.get('scenario');
  if(params.get('private')==='manual')
    remote.private={id:'tailscale',port:8767,host:'',cidr:'100.64.0.0/10'};
  if(requested)scenario(requested);
  if(['light','dark'].includes(params.get('appearance')))state.settings.appearance=params.get('appearance');
  if(['glass','solid'].includes(params.get('material')))state.settings.window_material=params.get('material');
  window.NX_SETUP=state.location||null;
  return {call,scenario,simulate,importAccount:(account,entry=null)=>{
    if(!state.accounts.some(a=>a.email===account.email))state.accounts.push(clone(account));
    // A JSON credential never carries the login password or a 2FA seed.
    let row=state.vault.find(v=>String(v.email||'').toLowerCase()===String(account.email||'').toLowerCase());
    if(!row){row={email:account.email,has_password:false,has_secret:false,last_result:''};state.vault.push(row);}
    if(entry)Object.assign(row,entry);
  },setCredential:(email,ready=true)=>{const a=state.accounts.find(item=>item.email===email);if(a)a.credential_ready=!!ready;},
  appearance:value=>{if(['light','dark'].includes(value))state.settings.appearance=value;},state:()=>clone(state)};
})();
