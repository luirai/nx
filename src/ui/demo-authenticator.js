/* Offline fixtures never read local authenticator images or provision real secrets. */
'use strict';
window.NXDemoQR = (() => {
  let queued, pending;
  const hasExample = key => Object.hasOwn(window.NX_DEMO_IMAGES || {}, key);
  const reset = () => { queued = pending = null; };
  function example(key) {
    queued = hasExample(key) ? key : null;
    return !!queued;
  }
  function choose({accounts, vault}, email) {
    const key = queued;
    reset();
    if (!key) return {ok:false, error:'离线预览请使用示例二维码'};
    if (key === 'batch:phone' && !email) {
      const rows = accounts.slice(0,3).map(({email},i) => ({
        id:String(i), source:email, email, replaces:vault.some(v=>v.email===email&&v.has_secret)
      }));
      pending = {ok:true, token:'example-batch', rows};
    } else if (email && key.endsWith(':'+email) && accounts.some(a=>a.email===email)) {
      const now = Math.floor(Date.now()/1000);
      pending = {ok:true, token:'example-single', email, source:'imported', account_matched:true,
        code:'482913', remain:30-now%30, code_expires_at:now+30-now%30, expires_at:now+900};
    }
    return pending || {ok:false,error:'请选择此账号的示例二维码'};
  }
  function commit(state, payload) {
    const selected = pending?.rows ? payload.selections : payload.confirmed && [payload];
    if (!pending || pending.token !== payload.token || !selected?.length ||
        !selected.every(({id,email}) => pending.rows ? pending.rows.some(r=>r.id===id&&r.email===email) : pending.email===email))
      return {ok:false,error:'请重新核对所选账号'};
    for (const {email} of selected) {
      const entry = state.vault.find(v=>v.email===email) || {email};
      if (!state.vault.includes(entry)) state.vault.push(entry);
      Object.assign(entry,{has_secret:true,secret_source:'imported',code:'482913',remain:30});
    }
    reset();
    state.mfa_pending=[];
    return {ok:true,imported:selected.length};
  }
  return {choose, commit, example, hasExample, reset};
})();
