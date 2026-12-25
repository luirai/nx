/* Roster windows come directly from returned data; no browser or account connection needed. */
'use strict';
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const vm=require('node:vm');
const ctx={window:{NX_CONFIG:require('./ui_config_fixture.cjs')}};vm.createContext(ctx);
vm.runInContext(fs.readFileSync(path.join(__dirname,'../src/ui/components.js'),'utf8'),ctx);
const C=ctx.window.NXComponents, results=[];
function windows(rows){return rows.map(w=>({resets_at:1900000000,...w}));}
function check(name,fn){fn();results.push({name,passed:true});}
function values(a){return [...C.quotaColumns(a).matchAll(/<strong class="mono">([^<]+)<\/strong>/g)].map(m=>m[1]);}
function account(windows){return {ok:true,windows:windows.map(w=>({resets_at:1900000000,...w}))};}
check('roster/preserves-returned-window-order',()=>{
 const h=C.quotaColumns(account([{label:'周',used:30,duration_mins:10080},{label:'5h',used:20,duration_mins:300}]));
 assert.ok(h.indexOf('<em>周</em>')<h.indexOf('<em>5h</em>'));
 assert.deepEqual(values(account([{label:'周',used:30},{label:'5h',used:20}])),['70%','80%']);
});
check('roster/preserves-returned-label',()=>{
 assert.deepEqual(values(account([{label:'localized',duration_mins:300,used:10},{label:'localized',duration_mins:10080,used:25}])),['90%','75%']);
});
check('roster/weekly-only-has-no-five-hour-slot',()=>assert.deepEqual(values(account([{label:'周',used:1}])),['99%']));
check('roster/five-only-has-no-week-slot',()=>assert.deepEqual(values(account([{label:'5h',used:0}])),['100%']));
check('roster/exhausted-is-real-zero',()=>assert.deepEqual(values(account([{label:'5h',used:100},{label:'周',used:100}])),['0%','0%']));
check('roster/decimal-rounding-is-bounded',()=>assert.deepEqual(values(account([{label:'5h',used:66.6666667},{label:'周',used:99.96}])),['33.3%','0%']));
check('roster/auth-failure-does-not-render-stale-cache',()=>assert.deepEqual(values({ok:false,error_code:'reauth_required',windows:[{label:'5h',used:25},{label:'周',used:25}]}),[]));
check('roster/transient-refresh-failure-keeps-known-quota',()=>assert.deepEqual(values({ok:false,error_code:'network',windows:windows([{label:'5h',used:100},{label:'周',used:25}])}),['0%','75%']));
check('expired and retained windows keep the same short labels',()=>{
 const a={ok:false,error_code:'network',quota_retained:true,windows:[
   {label:'5h',used:0,resets_at:1},{label:'周',used:25,resets_at:1}
 ]};
 for(const html of [C.quotaColumns(a),C.quotaSummary(a)]){
   assert.deepEqual([...html.matchAll(/<em>([^<]+)<\/em>/g)].map(match=>match[1]),['5h','周']);
 }
 assert.deepEqual(values(a),['100%','75%']);
});
check('roster/temporary-failures-share-quota-and-credit-behavior',()=>{
 for(const error_code of ['network','timeout','cancelled','schema',429,500,503]){
   const a={ok:false,error_code,credits:'12.50',windows:windows([{label:'5h',used:100},{label:'周',used:25}])};
   assert.deepEqual(values(a),['0%','75%']);assert.equal(C.creditValue(a),'12.50');
 }
});
check('roster/hard-errors-never-become-available-from-old-quota',()=>{
 for(const error_code of ['reauth_required',403,'identity_mismatch','missing_snapshot']){
   const a={ok:false,error_code,credits:'12.50',windows:windows([{label:'5h',used:25}])};
   assert.deepEqual(values(a),[]);assert.equal(C.creditValue(a),'暂不可用');
 }
});
check('roster/invalid-values-never-become-zero',()=>{
 for(const used of [null,undefined,NaN,Infinity,-1,101,true,'33'])assert.deepEqual(values(account([{label:'5h',used}])),[]);
});
check('roster/unknown-window-is-not-relabeled-weekly',()=>assert.deepEqual(values(account([{label:'day',duration_mins:1440,used:12}])),['88%']));
check('roster/api-label-cannot-inject-markup',()=>{
 const h=C.quotaColumns(account([{label:'<img src=x onerror=alert(1)>',duration_mins:300,used:30}]));
 assert.ok(!h.includes('<img'));assert.ok(h.includes('70%'));
});
check('roster/unavailable-has-no-invented-window',()=>{
 const h=C.quotaColumns(null);assert.equal((h.match(/class="roster-quotas"/g)||[]).length,1);
 assert.equal(values(null).length,0);assert.ok(!h.includes('chevron'));
});
check('roster/low-balance-color-does-not-remove-label',()=>{
 const h=C.quotaColumns(account([{label:'周',used:95}]));
 assert.ok(h.includes('roster-quota danger'));assert.ok(h.includes('<em>周</em>'));
});
check('roster/weekly-only-never-invents-five-hour-label',()=>{
 const h=C.quotaColumns({...account([{label:'周',used:12}]),plan:'pro'});
 assert.ok(!h.includes('5h'));assert.ok(h.includes('<em>周</em>'));assert.ok(!h.includes('—'));
});
check('roster/plan-name-does-not-suppress-real-five-hour-window',()=>{
 const h=C.quotaColumns({...account([{label:'5h',used:12}]),plan:'pro'});
 assert.ok(h.includes('<em>5h</em>'));assert.deepEqual(values({...account([{label:'5h',used:12}]),plan:'pro'}),['88%']);
});

vm.runInContext(fs.readFileSync(path.join(__dirname,'../src/ui/views/accounts.js'),'utf8'),ctx);
const quotaSummaryCard=vm.runInContext('quotaSummaryCard',ctx);
const summaryContext={esc:C.esc,duration:w=>w.duration_mins,ui:{},icon:()=>''};
const antigravity={platform:'antigravity',quota:{groups:[{name:'Gemini',buckets:[
 {window:'5h',remaining_fraction:.84},{window:'weekly',remaining_fraction:.07}
]}]}};
const zcode={platform:'zcode',quota:{groups:[{name:'',buckets:[{window:'5h',remaining_fraction:.73}]}]}};
const codexWindow={label:'5h',duration_mins:300,used:40};
check('all accounts keep Codex and each local platform quota separate',()=>{
 const html=quotaSummaryCard(summaryContext,'all',[account([codexWindow])],[],[antigravity,zcode]);
 assert.match(html,/共 3 个账号/);
 assert.match(html,/data-summary-platform="codex"[^>]*>[\s\S]*?\b60%/);
 assert.match(html,/data-summary-platform="antigravity"[^>]*>[\s\S]*?Gemini[\s\S]*?\b84%[\s\S]*?\b7%/);
 assert.match(html,/data-summary-platform="zcode"[^>]*>[\s\S]*?\b73%/);
});
check('all accounts retain valid local windows when Codex has expired',()=>{
 const expired=account([{...codexWindow,resets_at:1}]);
 const html=quotaSummaryCard(summaryContext,'all',[expired],[],[antigravity,{...antigravity,stale:true}]);
 assert.match(html,/共 1 个账号/);
 assert.equal((html.match(/data-summary-platform="antigravity"/g)||[]).length,1);
 assert.match(html,/\b84%[\s\S]*?\b7%/);
 assert.doesNotMatch(html,/data-summary-platform="codex"|暂无可汇总额度/);
});
check('local ISO and native millisecond resets agree at the expiry boundary',()=>{
 const now=Date.UTC(2026,11,26);
 const localQuotaSources=vm.runInContext('localQuotaSources',ctx);
 const buckets=[
  {window:'5h',remaining_fraction:.42,reset_time:now+2000},
  {window:'weekly',remaining_fraction:.19,reset_time:new Date(now+1000).toISOString()}
 ];
 const row={platform:'antigravity',quota:{groups:[{name:'Gemini',buckets}]}};
 const windowsAt=time=>localQuotaSources([row],time)[0].groups[0].windows;
 assert.deepEqual(Array.from(windowsAt(now),w=>w.reset),[(now+2000)/1000,(now+1000)/1000]);
 assert.deepEqual(Array.from(windowsAt(now+1000),w=>w.historical),[false,true]);
 assert.deepEqual(Array.from(windowsAt(now+2000),w=>w.historical),[true,true]);
 assert.match(quotaSummaryCard(summaryContext,'all',[],[],[row],now+1000),/\b42%/);
 assert.doesNotMatch(quotaSummaryCard(summaryContext,'all',[],[],[row],now+1000),/\b19%/);
 assert.match(quotaSummaryCard(summaryContext,'all',[],[],[row],now+2000),/暂无可汇总额度/);
 assert.deepEqual([now,now+1000,now+2000].map(t=>ctx.window.NXViews.localQuotaFreshness([row],t)),[2,1,0]);
});
check('summary exposes named progress bars and describes missing windows',()=>{
 const html=quotaSummaryCard(summaryContext,'codex',[account([codexWindow])],[],[]);
 assert.match(html,/role="progressbar" aria-label="Codex 5h 剩余" aria-valuenow="60"/);
 assert.match(html,/class="sr-only">Codex 周 剩余未提供<\/span><span aria-hidden="true">—/);
 assert.equal((html.match(/role="progressbar"/g)||[]).length,1);
});
check('wallet rows and summary round the original decimal amount to cents',()=>{
 const wallet=amount=>({currency:'CNY',amount});
 const formatWalletMoney=vm.runInContext('formatWalletMoney',ctx);
 const moneyTotals=vm.runInContext('moneyTotals',ctx);
 const parseWalletMoney=vm.runInContext('parseWalletMoney',ctx);
 assert.equal(formatWalletMoney(wallet('8.3637357600000000')),'¥8.36');
 assert.equal(formatWalletMoney(wallet('9007199254740993.995')),'¥9007199254740994.00');
 assert.equal(formatWalletMoney(wallet('-0.004')),'¥0.00');
 assert.deepEqual(Array.from(moneyTotals(['8.3637357600000000','0.004'].map(amount=>parseWalletMoney(wallet(amount))))),['¥8.37']);
});
const wallet=amount=>({currency:'CNY',amount});
const providerWallet=(status,amount)=>({provider:'deepseek',status,
 snapshot:{wallets:[{available:wallet(amount)}]}});
check('DSH counts the union of eligible window and wallet participants',()=>{
 const windows={...zcode,platform:'dsh'};
 const balance={platform:'dsh',wallet_status:'ready',wallets:[wallet('0.00'),wallet('3')]};
 assert.match(quotaSummaryCard(summaryContext,'dsh',[],[],[windows,balance]),/共 2 个账号/);
 assert.match(quotaSummaryCard(summaryContext,'dsh',[],[],[{...windows,...balance}]),/共 1 个账号/);
});
check('DeepSeek counts only accounts with balances that enter the sum',()=>{
 const html=quotaSummaryCard(summaryContext,'deepseek',[],[
  providerWallet('fresh','8.3637357600000000'),providerWallet('pending','7'),providerWallet('fresh','invalid')
 ],[]);
 assert.match(html,/共 1 个账号/);
 assert.match(html,/¥8\.36/);
});
check('all platforms include wallet-only contributors and deduplicate accounts with both',()=>{
 const withBoth={...antigravity,wallet_status:'ready',wallets:[wallet('2')]};
 const walletOnly={platform:'dsh',wallet_status:'ready',wallets:[wallet('4')]};
 const stale={...walletOnly,stale:true,wallets:[wallet('99')]};
 const html=quotaSummaryCard(summaryContext,'all',[account([codexWindow])],
  [providerWallet('fresh','8')],[withBoth,walletOnly,stale]);
 assert.match(html,/共 4 个账号/);
 assert.match(html,/¥14\.00/);
});
console.log(JSON.stringify(results,null,2));
