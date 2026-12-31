/* Shared history semantics survive the move from a separate page to settings. */
'use strict';
window.NXResumeDisplay=(()=>{
  const valid=id=>typeof id==='string'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(id);
  const target=item=>valid(item.open_target)?item.open_target:null;
  const item=({state,note})=>{
    switch(state){
      case 'queued':case 'waiting':case 'sending':case 'sent':case 'acting':case 'awaiting_start':case 'resuming':
        return ['waiting','进行中','接续中'];
      case 'done':return ['done','已完成','已接续'];
      case 'delegated':return ['done','已转交','交由 Orca'];
      case 'superseded':return ['skipped','已跳过','对话已继续'];
      case 'unresolved':case 'uncertain':return ['pending','待查看','结果未知'];
      case 'expired':return ['failed','未接续','等待超时'];
      case 'failed':return ['failed','未接续',note||'接续失败'];
      case 'blocked':return ['pending','未接续',note||'未发送'];
      case 'skipped':return ['skipped','已跳过',note||'未发送'];
      default:return ['skipped','已跳过','未发送'];
    }
  };
  const summary=({done=0,failed=0,blocked=0,unresolved=0,delegated=0,superseded=0,skipped=0,waiting=0})=>{
    const parts=[['已接续',done],['未接续',failed+blocked],['结果未知',unresolved],['交由 Orca',delegated],['已跳过',superseded+skipped],['接续中',waiting]].filter(([,n])=>n>0);
    if(!parts.length)return {text:'未发送'};
    if(parts.length===1){
      const [[label,n]]=parts;
      return {text:n===1?label:`${label} ${n} 个任务`};
    }
    const join=limit=>{
      const shown=parts.slice(0,limit).map(([label,n])=>`${label} ${n}`);
      const rest=parts.slice(limit).reduce((sum,[,n])=>sum+n,0);
      if(rest)shown.push(`另 ${rest} 项`);
      return shown.join(' · ');
    };
    return {text:join(parts.length>3?2:3),compact:join(1),detail:join(parts.length)};
  };
  const active=phase=>['switching','resuming','queued','waiting_account'].includes(phase);
  return {target,item,summary,active};
})();

/* Pure view: state in, HTML out. */
'use strict';
window.NXViews ??= {};
window.NXViews.resume = context => {
  const {data,ui,esc,icon,name,now} = context;
  function resumeContent() {
    const sessions=[...(ui.resumeDetails||[])].sort((a,b)=>b.updated_at-a.updated_at);
    if(!sessions.length)return '<div class="empty surface-card"><h3>暂无接续记录</h3></div>';
    const day=new Date();day.setHours(0,0,0,0);
    const {active}=window.NXResumeDisplay;
    const groups=[['进行中',sessions.filter(s=>active(s.phase))],
      ['今天',sessions.filter(s=>!active(s.phase)&&s.updated_at*1000>=day.getTime())],
      ['近 7 天',sessions.filter(s=>!active(s.phase)&&s.updated_at*1000<day.getTime())]];
    const row=s=>{
      const {done,failed,delegated=0}=s;
      const expanded=ui.resumeExpanded.has(s.id);
      const account=data.accounts.find(a=>a.email===(s.target||s.origin));
      const scheduled=Number.isFinite(s.scheduled_at)?new Date(s.scheduled_at*1000):null;
      const time=s.phase==='waiting_account'
        ? scheduled && s.scheduled_at>now()
          ? `预计 ${scheduled.toLocaleString('zh-CN',{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit'})}`
          : scheduled?'正在核验额度':'等待额度刷新'
        : new Date(s.updated_at*1000).toLocaleString('zh-CN',s.updated_at*1000<day.getTime()?{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit'}:{hour:'2-digit',minute:'2-digit'});
      const progressMarkup=(progress,failed=false)=>progress==='0/1'&&failed?'<span class="resume-zero">0</span>/1':esc(progress);
      const rows=expanded?window.NXComponents.pagedList(context,'resume:'+s.id,s.items,i=>window.NXSettingsContent.resumeRecord(context,s,i,true),{label:'接续任务'}):'';
      const progress=delegated===s.items.length?'交由 Orca':`${done}/${s.items.length-delegated}`;
      const summary=window.NXResumeDisplay.summary(s),counts=summary.detail||summary.text;
      const hint=`${account?name(account):'账号接力'} · ${time} · ${counts}`;
      const explanation=s.items.some(i=>i.is_subagent)?'<p class="resume-subagent-note">点击子任务可打开所属主任务。</p>':'';
      return `<section class="resume-session control-container" data-disclosure="resume:${esc(s.id)}"><button class="resume-summary control-header" data-action="resume-toggle" data-value="${esc(s.id)}" aria-expanded="${expanded}" title="${esc(counts)}" aria-label="${esc(hint)}"><span title="${esc(account?name(account):'账号接力')} · ${esc(time)}">${esc(account?name(account):'账号接力')} · ${esc(time)}</span><strong class="resume-progress mono">${progressMarkup(progress,failed>0)}</strong>${icon('chevron')}</button>${expanded?`<div class="resume-tasks">${explanation}${rows}</div>`:''}</section>`;
    };
    return groups.filter(([,items])=>items.length).map(([label,items])=>`<section class="resume-group"><div class="resume-group-head"><strong>${label}</strong><span>${items.length} 次</span></div>${items.map(row).join('')}</section>`).join('');
  }
  return resumeContent();
};
