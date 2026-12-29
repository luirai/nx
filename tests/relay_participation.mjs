import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import {test} from 'node:test';
import assert from 'node:assert/strict';

test('only supported non-excluded accounts participate, excluded Plus can opt back in',()=>{
  const window={NXViews:{},NX_CONFIG:{list_page_size:20}};
  for(const file of ['components','views/settings'])
    runInNewContext(readFileSync(new URL('../src/ui/'+file+'.js',import.meta.url),'utf8'),{window});
  const accounts=['team','free','plus','pro','prolite','pro_lite','Plus'].map(plan=>({email:plan,plan}));
  const settings={auto_relay:true,auto_relay_excluded:['plus']};
  const rows=[];
  window.NXSettingsContent.relay({data:{accounts,settings},ui:{},esc:String,plan:String,name:a=>a.email,
    selectionButton:row=>{rows.push(row);return ''}});
  assert.deepEqual(rows.filter(r=>r.checked).map(r=>r.email),['pro','prolite','pro_lite','Plus']);
  assert.deepEqual(rows.filter(r=>r.disabled).map(r=>r.email),['team','free']);
  assert.deepEqual(accounts.filter(a=>window.NXComponents.relayEligible(a,settings)).map(a=>a.email),
    rows.filter(r=>r.checked).map(r=>r.email));
});
