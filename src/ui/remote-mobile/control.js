import './vendor.js?v=__NXV__';
import {icon as glyph} from './icons.js?v=__NXV__';

export function el(cls,text='',tag='div'){
  const node=document.createElement(tag);
  node.className=cls;
  node.textContent=text;
  return node;
}
export function button(cls,text,click){
  const node=el(cls,text,'button');
  node.type='button';
  node.onclick=click;
  return node;
}
const $=s=>document.querySelector(s);
const percent=w=>Number.isFinite(w?.remaining)?w.remaining+'%':'—';
// Keep a stable NumberFlow across status refreshes, but never animate between
// two independent accounts or transfers. The light DOM is the plain-text fallback.
export function showPercent(node,value,reset=false){
  let flow=node.firstElementChild;
  if(reset||!flow){
    flow=document.createElement('number-flow');
    flow.locales='zh-CN';
    flow.numberSuffix='%';
    flow.transformTiming={duration:260,easing:'cubic-bezier(.22,.75,.25,1)'};
    flow.opacityTiming={duration:160,easing:'ease-out'};
    node.replaceChildren(flow);
  }
  if(flow.value===value)return;
  flow.textContent=value+'%';
  flow.update?.(value);
}
function quota(w,mini,account){
  if(account.stale){
    const line=el(mini?'m-bar':'q-reset',w.label+' · 上次记录 '+percent(w));
    const time=stamp(account.collectedAt||account.updatedAt);
    if(time)line.title=time+' 采集';
    return line;
  }
  const track=el(mini?'m-track':'q-track'),fill=el(mini?'m-fill':'q-fill');
  fill.style.width=Number.isFinite(w.remaining)?percent(w):'0';

  track.append(fill);
  if(mini){
    const line=el('m-bar',w.label);
    line.append(track,percent(w));return line;
  }
  const head=el('q-head'),box=el('');
  head.append(el('q-lbl',w.label),el('q-pct',percent(w)));
  box.append(head,track);
  const reset=stamp(w.resetsAt);
  if(reset)box.append(el('q-reset',reset+' 重置'));
  return box;
}
function billingMoney(value){
  if(!value)return '—';
  const raw=String(value.amount),negative=raw.startsWith('-');
  const [whole,fraction='']=(negative?raw.slice(1):raw).split('.');
  return (negative?'−':'')+(value.currency==='USD'?'$':'¥')+whole+'.'+fraction.padEnd(2,'0');
}
function providerAccounts(rows,write,post){
  const list=el('card pool-list'),section=el('');
  const labels={deepseek:'DeepSeek',moonshot:'Moonshot',copilot:'GitHub Copilot'};
  const statuses={pending:'待刷新',reauthorize:'需要重新绑定',forbidden:'权限不足',
    identity_mismatch:'账号不匹配',rate_limited:'请求受限',unavailable:'刷新失败',vault:'凭据不可用'};
  for(const item of rows){
    const row=el('pool-main'),copy=el(''),itemCard=el('pool-item'),s=item.snapshot;
    const billing=s?.billing,amounts=(billing?[billing.net_amount]:s?.wallets?.map(w=>w.available)||[]).map(billingMoney);
    if(billing?.net_credits!=null)amounts.push(billing.net_credits+' credits');
    const captured=s?.captured_at?new Date(s.captured_at*1000):null;
    const time=captured?.toLocaleTimeString('zh-CN',{hour:'2-digit',minute:'2-digit'});
    const prior=billing&&billing.current_period!==true?(billing.start?billing.start.slice(0,7)+' 账单':'上次账单'):'';
    const state=item.refreshing?'正在刷新':statuses[item.status];
    const hint=[prior,state].filter(Boolean).join(' · ')||(s?.available_for_api===false?'API 不可用':s?.stale?'上次记录':time?time+' 更新':'');
    const values=el('pool-bars billing-values');
    (amounts.length?amounts:['—']).forEach((amount,i)=>{
      if(i)values.append(' · ');
      values.append(el('',amount,'span'));
    });
    const info=el('target-sub',hint);
    info.title=[billing?.start&&billing?.end?billing.start+'–'+billing.end+'（不含）':'',
      captured?.toLocaleString('zh-CN'),s?.delayed?'账务延迟':'',state].filter(Boolean).join(' · ');
    copy.append(el('pool-name',labels[item.provider]||item.provider),
      el('target-sub',item.account+(item.provider==='moonshot'?(item.region==='cn'?' · 中国':' · 国际'):'')),
      values,info);
    const refresh=button('btn-soft','刷新',()=>post('providers/refresh',{providerId:item.id}));
    refresh.disabled=!write||item.refreshing;
    row.append(copy,refresh);itemCard.append(row);list.append(itemCard);
  }
  section.append(el('sec-title','厂商账号'),list);
  return section;
}
function subscriptionCard(summary){
  const section=el(''),card=el('card usage-summary billing-summary');
  const minimum=summary.minimum_savings;
  const net=minimum?'':summary.difference?.amount??'',negative=net.startsWith('-');
  const difference=negative?{...summary.difference,amount:net.slice(1)}:summary.difference;
  for(const [label,value] of [['API 等价折算',billingMoney(summary.api_equivalent)],
    [(negative?'订阅多支出':'相当于省了多少')+(!minimum&&summary.difference_scope==='covered'?'（已覆盖部分）':''),
      minimum?'至少省 '+billingMoney(minimum):billingMoney(difference)],
    ...(summary.paid?[['订阅实付',billingMoney(summary.paid)]]:[])]){
    const line=el('');
    line.append(el('',label,'span'),el('',value,'strong'));
    card.append(line);
  }
  const short=date=>date.slice(5).replace('-','/');
  const range=short(summary.start)+'–'+short(summary.end);
  const observed=BigInt(summary.observed_tokens??'0');
  const share=summary.unattributed_tokens!=null&&observed>0n?BigInt(summary.priced_tokens)*100n/observed:null;
  const coverage=share===null?'部分估值':share===100n?'100% 已知量定价':share+'% 已定价估值';
  const unattributed=BigInt(summary.unattributed_tokens??'0');
  const compact=new Intl.NumberFormat('zh-CN',{notation:'compact',maximumFractionDigits:1});
  const unknown=unattributed>0n?' · '+compact.format(unattributed)+' 归属未知':summary.unattributed_records?' · 归属待确认':'';
  const caption=el('target-sub billing-coverage',range+(summary.status==='partial'?' · '+coverage+unknown:
    summary.status==='unavailable'?' · 暂无可定价用量'+unknown:''),'small');
  caption.title=[summary.start+'–'+summary.end+'（不含）',
    summary.status==='partial'&&summary.unattributed_tokens!=null?'分母含订阅覆盖及归属未知的已知 Token':'',
    summary.sampled?'账期样本':'',summary.unknown_token_fields?'有 Token 计数缺失':'',
    summary.unmatched_records?summary.unmatched_records+' 条未匹配单价':''].filter(Boolean).join(' · ');
  card.append(caption);
  section.append(el('sec-title','订阅成本'),card);
  return section;
}
function usageCard(usage){
  const card=el('card usage-summary'),number=n=>n?.toLocaleString('zh-CN')??'—';
  const costs=usage?.costs?.map(c=>(c.currency==='USD'?'$':'¥')+c.min+
    (c.min===c.max?'':'–'+c.max)+(c.partial?'（部分）':'')).join(' · ');
  for(const [label,value] of [['今日 Token',number(usage?.today)],['近 7 日',number(usage?.week)],['估算费用',costs||'—']]){
    const line=el('');
    line.append(el('',label,'span'),el('',value,'strong'));
    card.append(line);
  }
  return card;
}
function stamp(seconds){
  if(!Number.isFinite(seconds)||seconds<=0)return '';
  const time=new Date(seconds*1000);
  return Number.isNaN(time.getTime())?'':time.toLocaleString('zh-CN',
    {month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit'});
}
let badgeOwner;
function badge(account){
  const node=$('#quotaBadge');
  if(!node)return;
  const low=(account?.stale?[]:account?.windows||[]).filter(w=>Number.isFinite(w.remaining)&&w.remaining<=15)
    .sort((a,b)=>a.remaining-b.remaining)[0];
  node.hidden=!low;
  const owner=low&&JSON.stringify([account.id,low.label]);
  if(low)showPercent(node,low.remaining,owner!==badgeOwner);
  else node.replaceChildren();
  badgeOwner=owner;
  node.title=low?low.label+' 剩余 '+percent(low):'';
}
function description(title,hint){
  const box=el('');
  box.append(el('pool-name',title));
  if(hint)box.append(el('target-sub',hint));
  return box;
}
function relayOptions({resume,desktopControls},write,post){
  const section=el('card relay-options','','section'),connection=$('#connectionControls');
  connection.replaceChildren();
  function option(parent,id,title,path,enabled,symbol){
    // Older hosts can report automatic selection without accepting writes.
    if(typeof enabled!=='boolean')return;
    const row=button('settings-row account-switch',title,()=>{
      if(path==='resume/toggle'&&enabled&&(resume.active||resume.latest?.waiting)
        &&!confirm('关闭将取消等待中的接续，确定关闭？'))return;
      post(path,{enabled:!enabled});
    });
    if(symbol)row.prepend(glyph(symbol));
    row.id=id;
    row.disabled=!write;
    row.setAttribute('role','switch');
    row.setAttribute('aria-label',title);
    row.setAttribute('aria-checked',String(enabled));
    const knob=el('settings-switch','','span');
    knob.setAttribute('aria-hidden','true');
    row.append(knob);
    parent.append(row);
  }
  option(section,'settingsAutoRelay','自动接力','auto-relay/toggle',desktopControls?.autoRelay);
  option(section,'settingsResume','任务接续','resume/toggle',resume.enabled);
  option(connection,'settingsNotifications','电脑通知同步到手机','notifications/toggle',desktopControls?.notifications,'bell');
  return section;
}
function activity(s){
  const body=el('relay-body'),last=s.lastSwitch;
  if(last){
    const target=s.accounts.find(o=>o.id===last.target);
    const label=last.ok?'最近切换成功':'最近切换未完成';
    body.append(description(label,[target?.name,stamp(last.at)].filter(Boolean).join(' · ')));
  }
  const r=s.resume;
  for(const [title,group] of [['最近接续',r.latest],['此前待接续',r.active]]){
    if(!group)continue;
    const summary=[['unresolved','待核实'],['waiting','等待'],['failed','失败'],['blocked','未发送'],
      ['done','完成'],['skipped','跳过'],['superseded','被取代'],['delegated','已委派']]
      .filter(([key])=>Number.isSafeInteger(group[key])&&group[key]>0)
      .map(([key,label])=>label+' '+group[key]);
    body.append(description(title+' · '+group.label,[stamp(group.updatedAt),...summary].filter(Boolean).join(' · ')));
  }
  if(r.unavailable||!body.childElementCount)body.append(el('target-sub',r.unavailable?'暂时无法读取接续状态':'暂无接续记录'));
  return body;
}
function candidate(other,next,write,revision,pending,post){
  const item=el(next?'pool-item relay-next':'pool-item'),row=el('pool-main'),bars=el('pool-bars');
  const box=description((next?'下一棒 · ':'')+other.name);
  if(other.plan)box.firstElementChild.append(el('tag',other.plan,'span'));
  for(const w of other.windows||[])bars.append(quota(w,true,other));
  if(!bars.childElementCount)bars.textContent='额度暂不可用';
  box.append(bars);
  const bar=el('confirm-bar'),actions=el('confirm-btns');
  bar.dataset.account=other.id;
  bar.hidden=pending!==String(other.id);
  const accept=button('btn-cfm-ok','确认切换',()=>{
    if(!bar.hidden&&bar.isConnected&&write){
      bar.hidden=true;
      post('accounts/switch',{id:other.id,revision});
    }
  });
  const change=button('btn-sw'+(next?'':' alt'),'切换',()=>{
    for(const b of document.querySelectorAll('#panel .confirm-bar'))b.hidden=true;
    bar.hidden=false;
    bar.scrollIntoView({block:'nearest'});
  });
  change.setAttribute('aria-label',next?'切换下一棒':'切换至'+other.name);
  change.disabled=!write;
  actions.append(button('btn-cfm-cancel','取消',()=>{bar.hidden=true;change.focus()}),accept);
  bar.append(el('confirm-msg','确认切换至「'+other.name+'」？'),actions);
  row.append(box,change);
  item.append(row,bar);
  return item;
}
export function render(s,write,post,connection=0){
  const panel=$('#panel'),a=s.current;
  badge(a);
  $('#accountBadge').textContent=a?.name||'暂无主用账号';
  if(panel.dataset.revision===undefined)$('#accountSheet').addEventListener('sheetclose',()=>{
    for(const bar of panel.querySelectorAll('.confirm-bar'))bar.hidden=true;
  });
  // A status refresh may arrive between pressing Switch and confirming. Never
  // carry approval across revisions, lost write access, or a switch in progress.
  const canSwitch=write&&!s.switching.active&&s.revision!=null;
  const scope=JSON.stringify([connection,s.hostInstanceId]);
  const pending=canSwitch&&panel.dataset.scope===scope&&panel.dataset.revision===String(s.revision)
    &&panel.querySelector('.confirm-bar:not([hidden])')?.dataset.account;
  const previous=new Map(Array.from(panel.querySelectorAll('details[data-section]'),d=>[d.dataset.section,d.open]));
  function detail(key,label,body){
    const box=el('card relay-detail','','details');
    box.dataset.section=key;
    box.open=previous.get(key)??false;
    const summary=el('',label,'summary');
    summary.append(glyph('next'));
    box.append(summary,body);
    return box;
  }
  const hero=el('card','','article'),top=el('acct-top'),name=el(''),tags=el('acct-tags');
  if(a&&a.plan)tags.append(el('tag',a.plan));
  name.append(el('acct-title',a?.name||'暂无主用账号'),tags);
  top.append(name);
  const stack=el('q-stack');
  for(const w of a?.windows||[])stack.append(quota(w,false,a));
  if(!stack.childElementCount)stack.append(el('q-reset','额度暂不可用'));
  hero.append(top,stack);
  const others=s.accounts.filter(o=>!o.current&&o.id!==a?.id);
  const next=others.find(o=>o.id===s.nextId),pool=el('relay-body pool-list');
  for(const other of others){
    const item=candidate(other,other===next,canSwitch,s.revision,pending,post);
    if(other===next)hero.append(item);
    else pool.append(item);
  }
  if(!next)hero.append(el('target-sub',others.length?'暂无推荐的下一棒':'暂无其他账号'));
  const accounts=el('account-group'),relay=el('account-group');
  accounts.append(hero);
  const count=pool.childElementCount;
  if(s.usage){
    const body=el('relay-body');
    body.append(el('target-sub','电脑端各工具合计'),usageCard(s.usage));
    pool.append(count||s.provider_accounts?.length?detail('usage','用量详情',body):body);
  }
  if(s.provider_accounts?.length)pool.append(providerAccounts(s.provider_accounts,write,post));
  if(s.provider_savings?.ok)pool.append(subscriptionCard(s.provider_savings));
  if(pool.childElementCount)accounts.append(detail('accounts',count?'更多账号（'+count+'）':s.provider_accounts?.length?'更多账号':'用量详情',pool));
  relay.append(relayOptions(s,write&&!s.switching.active,post),detail('resume','接续记录',activity(s)));
  panel.dataset.scope=scope;
  panel.dataset.revision=String(s.revision);
  panel.replaceChildren(accounts,relay);
}
