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
