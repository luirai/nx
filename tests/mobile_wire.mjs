import assert from 'node:assert/strict';
import test from 'node:test';
import {readFileSync} from 'node:fs';

const source=readFileSync(new URL('../src/ui/remote-mobile/window.js',import.meta.url),'utf8');
const helpers=source.slice(source.indexOf('const standards='),source.indexOf('export function windows('));
const {ratioLabel,ratioChoices,matchesSaved}=Function(helpers.replaceAll('export function','function')+
  source.slice(source.indexOf('  const sameShape='),source.indexOf('  function readRatio('))+
  ';return {ratioLabel,ratioChoices,matchesSaved}')();
test('classic ratios and numeric labels remain distinct in both directions',()=>{
  assert.equal(ratioLabel({w:901,h:1400}),'9 : 14');
  assert.equal(ratioLabel({w:1490,h:1000}),'3 : 2');
  for(const favorite of [undefined,{w:9,h:14},{w:16,h:9},{w:4,h:3},{w:1381,h:1000}]){
    for(const w of [90,126,139,145,191,201,220,550,1000,16381]){
      const choices=ratioChoices(favorite,[w,150],w>150);
      assert.ok(choices.length>=2&&choices.length<=3);
      if(favorite)assert.equal(choices[0].ratio,favorite);
      for(const [i,a] of choices.entries()){
        assert.match(a.label,/^[0-9.]+ : [0-9.]+$/);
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
