import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';

const source=readFileSync(new URL('../src/ui/remote-mobile/surface.js',import.meta.url),'utf8');
const sweep=runInNewContext(source.slice(source.indexOf('const FAR_SHARE'),source.indexOf('export function createSkyEngine'))+';sweepRoundedRect');
test('rounded wall sweep rejects tangency and finds the earliest incoming contact',()=>{
  const hit=(...points)=>sweep(...points,{x:10,y:10,w:50,h:90,r:5},1);
  assert.equal(hit(0,30,100,40).x,9);
  assert.equal(hit(100,40,0,60).x,61);
  assert.equal(hit(0,9,100,9),null);
  assert.equal(hit(30,40,30,120),null);
  assert.equal(hit(30,120,30,0).y,101);
  const corner=hit(0,0,20,20);
  assert.ok(Math.abs(corner.x-(15-6/Math.sqrt(2)))<1e-8);
  assert.ok(Math.abs(corner.angle+Math.PI/4)<1e-8);
});

test('top-only weather sweep rejects side walls but keeps upward arcs',()=>{
  const rect={x:10,y:10,w:50,h:90,r:5};
  const hit=(...points)=>sweep(...points,rect,1,true);
  assert.equal(hit(0,30,100,40),null);
  assert.equal(hit(100,40,0,60),null);
  assert.equal(hit(30,120,30,0),null);
  assert.equal(hit(30,0,30,120).y,9);
  const corner=hit(0,0,20,20);
  assert.ok(corner&&corner.ny<0);
});

test('weather rebuild carries the normalized phase into the new period',()=>{
  const carry=source.slice(source.indexOf('  function carryWeatherPhase'),source.indexOf('  function setWorld'));
  const apply=runInNewContext('const min=Math.min;'+carry+';carryWeatherPhase');
  const previous={near:[{period:10,offset:3},{period:8,offset:7}]};
  const next={near:[{period:20,offset:99},{period:4,offset:0},{period:12,offset:5}]};
  apply(previous,next,4);
  for(let i=0;i<previous.near.length;i++){
    const a=previous.near[i],b=next.near[i];
    assert.ok(Math.abs(((b.offset+4)%b.period)/b.period-((a.offset+4)%a.period)/a.period)<1e-12);
  }
  assert.equal(next.near[2].offset,5);
});
