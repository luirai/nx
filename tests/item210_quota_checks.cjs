'use strict';
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const vm=require('node:vm');
const ctx=vm.createContext({window:{NX_CONFIG:require('./ui_config_fixture.cjs')}});
for(const file of ['components.js','views/accounts.js']){
  vm.runInContext(fs.readFileSync(path.join(__dirname,'../src/ui',file),'utf8'),ctx);
}
const {quotaPool,quotaPercentage,quotaPlanWeight,quotaSummaryCard}=vm.runInContext(
  '({quotaPool,quotaPercentage,quotaPlanWeight,quotaSummaryCard})',ctx);
const now=Date.now();
const windowOf=(duration_mins,used,resets_at=now/1000+3600)=>({duration_mins,used,resets_at});
const account=(plan,...windows)=>({ok:true,plan,windows});
const plus=account('plus',windowOf(300,80),windowOf(10080,40));
const pro=account('pro',windowOf(300,20),windowOf(10080,20));
const ignore=[
  {...account('pro',windowOf(300,100),windowOf(10080,100)),archived:true},
  {...account('pro',windowOf(300,100)),quota_legacy:true},
  {...account('pro',windowOf(300,100)),quota_retained:true},
  {...account('pro',windowOf(300,100)),ok:false,error_code:'reauth_required'},
  account('pro',windowOf(300,100,now/1000-1)),
  account('pro',windowOf(300,null)),
];
function pool(accounts){
  return quotaPool(accounts,[],w=>w.duration_mins,now);
}
for(const plan of ['prolite',' Pro Lite ','pRo-LiTe','PRO_LITE']){
  const lite=account(plan,windowOf(10080,90));
  const result=pool([lite,plus,pro,...ignore]);
  assert.equal(result.participants.size,3);
  const {windows}=result.groups[0];
  assert.equal(windows.get('5h').size,2);
  assert.equal(quotaPercentage(windows.get('5h')),74.5);
  assert.equal(quotaPercentage(windows.get('weekly')),56.9);
}
assert.equal(quotaPercentage(pool([plus,account('PLUS',windowOf(300,40))]).groups[0].windows.get('5h')),40);
for(const [plan,weight] of Object.entries({pro:10,plus:1,team:2,business:2,enterprise:2,free:.2,unknown:.2,constructor:.2})){
  assert.equal(quotaPlanWeight(plan),weight);
}
const context={esc:String,duration:w=>w.duration_mins,icon:()=>'',ui:{}};
const estimate='按套餐估算加权';
const summary=(...accounts)=>quotaSummaryCard(context,'all',accounts,[],[],now);
for(const plan of ['Team','Business','Enterprise','Pro Lite']){
  assert.ok(summary(plus,account(plan,windowOf(300,50))).includes(estimate),plan);
}
assert.ok(summary(account('plus',windowOf(300,20)),account('Pro Lite',windowOf(10080,90))).includes(estimate));
assert.ok(!summary(account('team',windowOf(300,10)),account('enterprise',windowOf(300,90))).includes(estimate));
assert.ok(!summary(plus,...ignore,account('Team',windowOf(60,20))).includes(estimate));
console.log('Item 210 quota weighting passed');
