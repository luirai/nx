import test from 'node:test';
import assert from 'node:assert/strict';
import {splitAxis,scrubZoom,taskActivity} from '../src/ui/remote-mobile/surface.js';

import {pointerDelta} from '../src/ui/remote-mobile/viewport.js';

test('equal finger travel moves equal desktop pixels on tall and flat pads',()=>{
  function stroke(padWidth,padHeight,ms){
    const x=padWidth/2,y=padHeight/2;
    const delta=pointerDelta(x+40-x,y+40-y,ms,1920,1200,1,1);
    return [delta.x*1920,delta.y*1200];
  }
  const phone=stroke(360,380,50),tablet=stroke(540,180,50);
  assert.deepEqual(phone,tablet);
  assert.ok(Math.abs(phone[0]-phone[1])<1e-9);
  assert.ok(stroke(360,380,150)[0]<phone[0]&&phone[0]<stroke(360,380,15)[0]);
});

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
