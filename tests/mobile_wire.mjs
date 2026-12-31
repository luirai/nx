import assert from 'node:assert/strict';
import test from 'node:test';
import {readFileSync} from 'node:fs';

const source=readFileSync(new URL('../src/ui/remote-mobile/window.js',import.meta.url),'utf8');
test('fullscreen ratio is an icon-only control with an accessible name and tooltip',()=>{
  const html=readFileSync(new URL('../src/ui/remote-mobile/index.html',import.meta.url),'utf8');
  const button=html.match(/<button id="fullRatio"[^>]*>[\s\S]*?<\/button>/)[0];
  assert.match(button,/aria-label="窗口比例"/);
  assert.match(button,/title="窗口比例"/);
  assert.match(button,/<svg [^>]*aria-hidden="true"/);
  assert.equal(button.replace(/<[^>]+>/g,'').trim(),'');
});
const helpers=source.slice(source.indexOf('const standards='),source.indexOf('export function windows('));
function ratioFixture(width,height){
  const element=()=>Object.assign(new EventTarget(),{
    dataset:{},style:{setProperty(){},getPropertyValue:()=> '360px'},classList:{remove(){},add(){}},
    matches:()=>false,contains(target){return this===target},setAttribute(){},toggleAttribute(){},append(){},
    prepend(node){this.nodes.unshift(node)},replaceChildren(...nodes){this.nodes=nodes}
  });
  const elements=new Map(),$=id=>{
    if(!elements.has(id))elements.set(id,element());
    return elements.get(id);
  };
  const page=$('#screen'),island=$('#island'),tools=$('#ratioTools'),button=$('#fullRatio');
  const document=Object.assign(element(),{createElement:element});
  $('#kbdSheet').inert=true;
  Object.assign($('#stage'),{clientWidth:width,clientHeight:height});
  Object.assign($('#work'),{clientWidth:340,clientHeight:635});
  let full=true;
  page.matches=selector=>full&&selector.includes(':fullscreen');
  const sent=[];
  const api=Function('$','page','document','sent',`
    const active='editor',mediaEpoch=2,frame={},control={},icon=()=>({style:{}}),
      inputLease=()=>lease,send=(action,_,body)=>{sent.push({action,...body});seq++;return true},
      getComputedStyle=()=>({getPropertyValue:()=>''}),setTimeout=()=>{},addEventListener=()=>{},
      MutationObserver=class {observe(){}};
    let lease='grant',seq=0;
    ${helpers.replaceAll('export function','function')}
    ${source.slice(source.indexOf("  const arcs=[$('#resizeArcLeft')"),source.indexOf('  function sizeReport('))}
    island.addEventListener('ratiochange',()=>{if(island.dataset.ratio)ratioTools.inert=false});
    ratioV1=true;
    return {update:(geometryRev,ratioResizable)=>readRatio({geometryRev,ratioResizable,ratioSavable:true,
      appKey:'app',ratioRevision:0,ratioPrefs:{},visibleWidth:900,visibleHeight:1400,resizedByRemote:true}),
      revoke:()=>lease=null};
  `)($,page,document,sent);
  api.update(3,true);
  const tap=action=>tools.nodes.find(b=>b.dataset.action===action).onclick({stopPropagation(){}});
  return {...api,button,sent,tap,mode:()=>island.dataset.ratio,open:()=>button.onclick(),
    outside:()=>document.dispatchEvent(new Event('pointerdown')),
    split:()=>island.dispatchEvent(new Event('ratio-menu')),
    exit(){full=false;document.dispatchEvent(new Event('fullscreenchange'))}};
}
for(const [w,h] of [[390,844],[844,390]])test('fullscreen ratio uses the stage and current revision '+w,()=>{
  const f=ratioFixture(w,h);
  assert.equal(f.button.hidden,false);
  f.split();assert.equal(f.mode(),undefined);
  f.open();assert.equal(f.mode(),'menu');
  f.tap('back');assert.equal(f.mode(),undefined);assert.deepEqual(f.sent,[]);
  f.open();f.tap('save');
  assert.deepEqual(f.sent.pop(),{action:'save_app_ratio',ratioRevision:0,appKey:'app',w:900,h:1400});
  f.tap('apply');
  assert.deepEqual(f.sent.pop(),{action:'apply_ratio',geometryRev:3,w,h});
  assert.equal(f.mode(),undefined);
  f.update(5,true);f.update(4,false);f.open();f.tap('restore');
  assert.deepEqual(f.sent.pop(),{action:'restore_window',geometryRev:5});
  assert.equal(f.mode(),undefined);
});
test('fullscreen ratio dismisses on toggle, outside press and exit, then the split owns the menu',()=>{
  const f=ratioFixture(390,844);
  f.open();f.open();assert.equal(f.mode(),undefined);
  f.open();f.outside();assert.equal(f.mode(),undefined);
  f.open();f.exit();assert.equal(f.mode(),undefined);assert.equal(f.button.hidden,true);
  f.open();assert.equal(f.mode(),undefined);
  f.split();assert.equal(f.mode(),'menu');
  f.tap('apply');assert.deepEqual(f.sent.pop(),{action:'apply_ratio',geometryRev:3,w:316,h:400});
});
test('fullscreen ratio closes on capability loss and requires a lease',()=>{
  const f=ratioFixture(390,844);
  f.open();f.update(4,false);assert.equal(f.button.hidden,true);
  f.open();assert.equal(f.mode(),undefined);
  f.update(5,true);f.revoke();f.open();assert.equal(f.mode(),undefined);
  assert.deepEqual(f.sent,[]);
});
const {ratioLabel,ratioChoices,matchesSaved}=Function(helpers.replaceAll('export function','function')+
  source.slice(source.indexOf('  const sameShape='),source.indexOf('  function readRatio('))+
  ';return {ratioLabel,ratioChoices,matchesSaved}')();
test('classic ratios and numeric labels remain distinct in both directions',()=>{
  assert.equal(ratioLabel({w:901,h:1400}),'9:14');
  assert.equal(ratioLabel({w:1490,h:1000}),'3:2');
  for(const favorite of [undefined,{w:9,h:14},{w:16,h:9},{w:4,h:3},{w:1381,h:1000}]){
    for(const w of [90,126,139,145,191,201,220,550,1000,16381]){
      const choices=ratioChoices(favorite,[w,150],w>150);
      assert.ok(choices.length>=2&&choices.length<=3);
      if(favorite)assert.equal(choices[0].ratio,favorite);
      for(const [i,a] of choices.entries()){
        assert.match(a.label,/^[0-9.]+:[0-9.]+$/);
        for(const b of choices.slice(i+1)){
          for(const field of ['value','shown'])assert.ok(Math.abs(a[field]-b[field])>=.05*Math.max(a[field],b[field]));
        }
      }
    }
  }
});
test('same ratio and ten percent area difference prompt a size update',()=>{
  const saved={w:9,h:14,logicalWidth:900,logicalHeight:1400};
  assert.equal(matchesSaved({...saved,logicalWidth:945,logicalHeight:1470},saved),false);
  assert.equal(matchesSaved({...saved,logicalWidth:810,logicalHeight:1260},saved),false);
  assert.equal(matchesSaved({...saved,logicalWidth:909,logicalHeight:1414},saved),true);
  assert.equal(matchesSaved(saved,{w:9,h:14}),true);
});
