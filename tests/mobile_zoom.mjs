import test from 'node:test';
import assert from 'node:assert/strict';
import {splitAxis,scrubZoom,taskActivity} from '../src/ui/remote-mobile/surface.js';

test('divider ignores jitter and diagonals, then locks the dominant axis',()=>{
  assert.equal(splitAxis(8,0),null);
  assert.equal(splitAxis(11,10),null);
  assert.equal(splitAxis(-15,10),'zoom');
  assert.equal(splitAxis(8,-12),'resize');
});

test('scrubbing is monotone, reversible and bounded',()=>{
  let previous=1;
  for(let dx=-300;dx<=300;dx++){
    const z=scrubZoom(1,dx);
    assert.ok(z>=previous&&z<=3);
    previous=z;
  }
  const z=scrubZoom(1,140);
  assert.ok(z>=2.5&&z<=3);
  assert.equal(scrubZoom(z,-140),1);
  assert.equal(scrubZoom(3,200),3);
});

test('switch takes precedence and settings or completed history never pulse',()=>{
  const resume={enabled:true,autoRelay:true,latest:{phase:'done'}};
  assert.equal(taskActivity({resume}),'');
  resume.active={phase:'resuming'};
  assert.equal(taskActivity({resume}),'正在接续任务');
  assert.equal(taskActivity({resume,switching:{active:true}}),'正在切换账号');
});
