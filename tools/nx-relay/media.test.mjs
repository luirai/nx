import assert from 'node:assert/strict';
import { get, request } from 'node:http';
import { spawn, execFileSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { createConnection } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { once } from 'node:events';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import WebSocket from 'ws';

async function fixture(t, options = {}) {
  const root = await mkdtemp(join(tmpdir(), 'nx-media-test-'));
  const origin = 'https://fixture.invalid';
  const host = Buffer.alloc(16, 1).toString('base64url');
  const slot = Buffer.alloc(16, 2).toString('base64url');
  const secret = Buffer.alloc(32, 3);
  const hosts = join(root, 'hosts.json');
  await writeFile(hosts, JSON.stringify({ [host]: createHash('sha256').update(secret).digest('base64url') }));
  const child = spawn(process.execPath, [fileURLToPath(new URL('./server.mjs', import.meta.url))], {
    env: { ...process.env, ...options, NX_RELAY_INVITES_PATH:join(root,"invites.json"), NX_HOSTS: hosts, NX_ORIGIN: origin, NX_PORT: '0', NX_BIND: '127.0.0.1', NX_PUBLIC: root },
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  const sockets = [];
  t.after(async () => {
    for (const socket of sockets) socket.terminate();
    if (child.exitCode === null) {
      const exited = once(child, 'exit');
      child.kill();
      await exited;
    }
    await rm(root, { recursive: true, force: true });
  });
  const lines = createInterface({ input: child.stdout });
  const [line] = await once(lines, 'line');
  const port = /port (\d+)/.exec(line)[1];
  async function connect(path, protocol, headers, autoPong=true) {
    const socket = new WebSocket(`ws://127.0.0.1:${port}${path}`, protocol, {
      autoPong, headers: { Host: 'fixture.invalid', ...headers },
    });
    sockets.push(socket);
    const closed = once(socket, 'close');
    const inbox = [];
    let waiter;
    socket.on('message', data => {
      if (waiter) { const resolve = waiter; waiter = undefined; resolve(data); }
      else inbox.push(data);
    });
    await once(socket, 'open');
    return { socket, closed, send: data => socket.send(data, { binary: true }),
      receive: () => inbox.length ? Promise.resolve(inbox.shift()) : new Promise(resolve => { waiter = resolve; }) };
  }
  return {connect,host,secret,slot,port,origin,root,hosts,child};
}

for (const [delay, echo] of [[900,true],[900,false],[2200,false],[0,false]]) {
  test('heartbeat ping delay '+delay+' ms, echo '+echo, {timeout:26000}, async t=>{
    const {connect,host,secret}=await fixture(t);
    const open=()=>connect('/_relay/host','nx.relay.v1',{},false);
    const auth=s=>s.send(JSON.stringify(['auth',host,secret.toString('base64url'),'echo-v1']));
    const old=await open();
    let pings=0;
    old.socket.on('ping',data=>{
      pings++;
      if(delay)setTimeout(()=>{if(old.socket.readyState===1)old.socket.pong(data)},delay).unref();
    });
    auth(old);
    assert.equal(JSON.parse(await old.receive())[0],'ready');
    await old.receive();
    if(delay===900){
      const other=await open();
      auth(other);
      const start=performance.now();
      if(echo)setTimeout(()=>{if(old.socket.readyState===1)old.send(JSON.stringify(['echo',randomBytes(16).toString('base64url')]))},400);
      assert.equal(await Promise.race([other.closed.then(([code])=>code),old.closed.then(()=>0)]),1013);
      if(echo)assert.ok(performance.now()-start<850,'valid echo should settle duplicate before pong');
      else assert.ok(performance.now()-start>=850,'wait for the delayed pong');
      assert.equal(old.socket.readyState,1);
    }else if(delay){
      await new Promise(resolve=>setTimeout(resolve,10600));
      assert.equal(old.socket.readyState,1);
      assert.ok(pings>=2);
    }else{
      const start=performance.now();
      await old.closed;
      assert.ok(performance.now()-start>=14500 && performance.now()-start<21000);
      const next=await open();auth(next);
      assert.equal(JSON.parse(await next.receive())[0],'ready');
    }
  });
}

test('relay forwards a 1.5 MiB fragmented frame without holding up control', { timeout: 15000 }, async t => {
  const {connect,host,secret,slot,port,origin}=await fixture(t);
  const relayHost = await connect('/_relay/host', 'nx.relay.v1');
  const record = (...args) => relayHost.send(JSON.stringify(args));
  const read = async () => JSON.parse(await relayHost.receive());
  record('auth', host, secret.toString('base64url'), 'echo-v1');
  assert.equal((await read())[0], 'ready');
  assert.deepEqual(await read(), ['echo-v1']);
  const challenge=randomBytes(16).toString('base64url');
  record('echo',challenge);
  assert.deepEqual(await read(),['echoed',challenge]);
  const duplicate=await connect('/_relay/host','nx.relay.v1');
  duplicate.send(JSON.stringify(['auth',host,secret.toString('base64url')]));
  assert.equal((await duplicate.closed)[0],1013);
  record('bind', slot, 60);
  assert.equal((await read())[0], 'bound');
  const base = `/h/${host}/${slot}/v2/`;
  const headers = { Origin: origin, Cookie: `__Host-nx_${host}=${Buffer.alloc(71, 4).toString('base64url')}` };
  const control = await connect(base + 'control', undefined, headers);
  const [, id] = await read();
  const context = Buffer.alloc(16, 5);
  record('data', id, context.toString('base64url'));
  assert.deepEqual(await control.receive(), context);
  const challenger = await connect(base + 'control', undefined, headers);
  const [, challengerId] = await read();
  assert.notEqual(challengerId, id);
  const third = await connect(base + 'control', undefined, headers);
  const [busy, busyReason] = await third.closed;
  assert.equal(busy, 4009);
  assert.equal(busyReason.toString(), 'busy');
  challenger.socket.close();
  assert.deepEqual(await read(), ['close', challengerId]);
  const prior=await connect(base+'frames',undefined,headers);
  const [,oldStream]=await read();
  const phone = await connect(base + 'frames', undefined, headers);
  assert.deepEqual(await read(),['close',oldStream]);
  await prior.closed;
  assert.equal(phone.socket.readyState,WebSocket.OPEN);
  const [, , , , , attachment] = await read();
  const desktop = await connect('/_relay/frames', 'nx.relay.v1');
  desktop.send(JSON.stringify(['attach', attachment]));
  desktop.send(context);
  assert.deepEqual(await phone.receive(), context);

  const chunks = [];
  const budget = 1536 * 1024, chunkBytes = 48 * 1024;
  for (let offset = 0; offset < budget; offset += chunkBytes) {
    const chunk = Buffer.alloc(Math.min(chunkBytes, budget - offset) + 50, chunks.length);
    chunks.push(chunk);
    desktop.send(chunk);
  }
  control.send(Buffer.from('input'));
  assert.deepEqual(await read(), ['data', id, Buffer.from('input').toString('base64url')]);
  for (const chunk of chunks) assert.deepEqual(await phone.receive(), chunk);
  assert.equal(phone.socket.readyState, WebSocket.OPEN);

  const closed = once(desktop.socket, 'close');
  desktop.send(Buffer.alloc(262145));
  await closed;
  assert.equal(control.socket.readyState, WebSocket.OPEN);
  relayHost.socket.terminate();
  const [reconnecting, renewing] = await control.closed;
  assert.equal(reconnecting, 1013);
  assert.equal(renewing.toString(), 'host_reconnecting');
  const status = cookie => new Promise((resolve,reject)=>{
    get({hostname:'127.0.0.1',port,path:base+'session',headers:{
      Host:'fixture.invalid',Cookie:cookie,'X-NX-Box':Buffer.alloc(40).toString('base64url')
    }},response=>{
      response.resume();
      resolve([response.statusCode,response.headers['x-nx-status']]);
    }).on('error',reject);
  });
  assert.deepEqual(await status(headers.Cookie),[503,'host_offline']);
  assert.deepEqual(await status(''),[503,undefined]);
  const offline = await connect(base + 'control', undefined, headers);
  const [offlineCode, offlineReason] = await offline.closed;
  assert.equal(offlineCode, 1013);
  assert.equal(offlineReason.toString(), 'host_offline');
  const next=await connect('/_relay/host','nx.relay.v1');
  next.send(JSON.stringify(['auth',host,secret.toString('base64url')]));
  assert.equal(JSON.parse(await next.receive())[0],'ready');
  assert.deepEqual(await status(headers.Cookie),[503,'host_reconnecting']);
  assert.deepEqual(await status(''),[503,undefined]);
  next.socket.pause();
  const successor=await connect('/_relay/host','nx.relay.v1');
  successor.send(JSON.stringify(['auth',host,secret.toString('base64url')]));
  assert.equal(JSON.parse(await successor.receive())[0],'ready');
  next.socket.resume();
  successor.send(JSON.stringify(['bind',slot,60]));
  assert.deepEqual(JSON.parse(await successor.receive()),['bound',slot]);

});

import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
const serverSource = readFileSync(new URL('./server.mjs', import.meta.url), 'utf8');
test('protocol pong tolerates six seconds, expires silent peers and classifies limits', () => {
  let now = 0, tick, terminated = 0;
  const ws = { role:'control', alive:0, started:0, readyState:1, ping(){}, terminate(){terminated++} };
  const env = { Buffer, randomBytes, performance, peers:[ws], pools:{vip:{rates:new Map()},guest:{rates:new Map()}}, failures:new Map(), rates:new Map(), hosts:new Map(), Date:{now:()=>now},
    setInterval(fn,ms){assert.equal(ms,5000);tick=fn;return {unref(){}}} };
  const slice = (a,b) => serverSource.slice(serverSource.indexOf(a),serverSource.indexOf(b,serverSource.indexOf(a)));
  runInNewContext(slice('class RateLimit','const slotEntry')+slice('const mediaQueueBytes','function send(')+
    slice('setInterval(() => {','server.listen(')+'this.rate=rate;',env);
  for(let i=0;i<144;i++)env.rate('test',96,144);
  assert.throws(()=>env.rate('test',96,144));
  for(now=2000;now<=6000;now+=2000)tick();
  assert.equal(terminated,0);
  ws.alive=8000;
  for(now=13000;now<=23000;now+=5000)tick();
  assert.equal(terminated,1);
  assert.equal(runInNewContext("events.at(-1).reason",env),'heartbeat');
});

test('delayed legal control burst decrypts in order and excess fails explicitly', async () => {
  const source = readFileSync(new URL('../../src/ui/remote-mobile/relay.js', import.meta.url), 'utf8');
  let wire;
  const env = { crypto, atob, btoa, TextEncoder, TextDecoder, URLSearchParams,
    location:{origin:'https://fixture.invalid',pathname:'/h/'+'a'.repeat(22)+'/'+'b'.repeat(22)+'/',hash:'#k='+'c'.repeat(43)},
    WebSocket:class {constructor(){wire=this} close(){}},addEventListener(){},setTimeout,clearTimeout };
  runInNewContext(source.replace(/^import .*$/m,'').replaceAll('export ','')+
    '\nthis.make=i=>crypt("down|/v2/control|"+pack(new Uint8Array(16)),i,utf.encode(JSON.stringify({i})),"encrypt");',env);
  const channel = env.channel('control'), received=[], closes=[];
  const payloads=await Promise.all(Array.from({length:32},(_,i)=>env.make(i)));
  channel.onmessage=e=>received.push(JSON.parse(e.data).i);
  channel.onclose=e=>closes.push(e.reason);
  const burst=()=>wire.onmessage({data:new ArrayBuffer(16)});
  burst();
  for(const data of payloads)wire.onmessage({data});
  for(let i=0;i<100 && received.length<32 && !closes.length;i++)await new Promise(resolve=>setTimeout(resolve,5));
  assert.deepEqual(closes,[]);
  assert.deepEqual(received,Array.from({length:32},(_,i)=>i));
  for(let i=0;i<200;i++)burst();
  assert.deepEqual(closes,['receive_overload']);

  const next=env.channel('control'), terminal=[];
  next.onmessage=e=>terminal.push(JSON.parse(e.data).type);
  next.onclose=()=>terminal.push('close');
  const final=await env.make(0);
  runInNewContext('this.revocation=crypt("down|/v2/control|"+pack(new Uint8Array(16)),1,utf.encode(JSON.stringify({type:"revoked"})),"encrypt")',env);
  const revocation=await env.revocation;
  burst();
  await new Promise(resolve=>setTimeout(resolve,0));
  wire.onmessage({data:final});
  wire.onmessage({data:revocation});
  wire.onclose({code:1013});
  for(let i=0;i<100&&!terminal.includes('close');i++)await new Promise(resolve=>setTimeout(resolve,5));
  assert.deepEqual(terminal,['revoked','close']);
});

test('isolated control and frame rate failures preserve the host and classify closes',()=>{
  for(const frames of [false,true]){
    const sent=[],closed=[],events=[];
    const host={pool:{videos:0,controls:0,videoLimit:4,controlLimit:32,perHost:4},ws:{readyState:1},seq:0,streams:new Map(),delivery:null};
    if(frames)host.streams.set(0,{p:'test',cookie:true,phone:{},ready:true});
    const handlers={};
    const ws={once(){},on(k,fn){handlers[k]=fn},close:(...args)=>closed.push(args)};
    const env={sessionTag:()=>1,Date:{now:()=>10},rates:new Map(),videos:0,controls:0,attachments:new Map(),
      check(ok){assert.ok(ok)},send(){},observe:(ws,action,reason)=>events.push([action,reason]),
      record:(ws,...args)=>sent.push(args),setTimeout(){},clearTimeout(){},random:()=>1};
    const part=(a,b)=>serverSource.slice(serverSource.indexOf(a),serverSource.indexOf(b,serverSource.indexOf(a)));
    runInNewContext(part('class RateLimit','const slotEntry')+part('function finish(','async function request(')+
      part('function mobile(','const server ='),env);
    env.mobile(ws,{hst:host,p:'test',path:frames?'v2/frames':'v2/control',cookie:true});
    host.streams.get(1).ready=true;
    for(let i=0;i<(frames?120:144);i++)handlers.message(Buffer.alloc(1),true);
    assert.equal(closed.length,0);
    handlers.message(Buffer.alloc(1),true);
    const reason=frames?'rate_frames':'rate_control';
    assert.deepEqual(closed,[[1013,reason]]);
    assert.deepEqual(events,[['finish',reason]]);
    assert.equal(host.ws.readyState,1);
    assert.equal(host.streams.size,frames?1:0);
  }
});

test('ledger query crosses only a bound relay slot and preserves desktop authorization', {timeout:8000}, async t=>{
  const {connect,host,secret,slot,port,origin}=await fixture(t);
  const desktop=await connect('/_relay/host','nx.relay.v1');
  const send=(...args)=>desktop.send(JSON.stringify(args));
  const read=async()=>JSON.parse(await desktop.receive());
  send('auth',host,secret.toString('base64url'),'echo-v1');
  assert.equal((await read())[0],'ready');
  assert.deepEqual(await read(),['echo-v1']);
  send('bind',slot,60);
  assert.equal((await read())[0],'bound');
  const body=randomBytes(80),cookie=Buffer.alloc(71,4).toString('base64url');
  const query=(id,method='POST',payload=body)=>new Promise((resolve,reject)=>{
    const req=request({host:'127.0.0.1',port,method,path:'/h/'+host+'/'+id+'/v2/ledger/query',
      headers:{Host:'fixture.invalid',Origin:origin,Cookie:'__Host-nx_'+host+'='+cookie,
        'Content-Type':'application/octet-stream','Content-Length':payload.length,'User-Agent':'Android ArkWeb/5.0 Unrelated/1.0',
        'Sec-CH-UA':'"Chromium";v="134", "Huawei Browser";v="5"','Sec-CH-UA-Model':'"Mate 80"'}},res=>{
      assert.equal(res.headers['accept-ch'], 'Sec-CH-UA, Sec-CH-UA-Model');
      const chunks=[];
      res.on('data',part=>chunks.push(part));
      res.on('end',()=>resolve({status:res.statusCode,body:Buffer.concat(chunks)}));
    });
    req.on('error',reject);
    req.end(payload);
  });
  assert.equal((await query(slot,'POST',Buffer.alloc(8233))).status,413);
  assert.equal((await query(Buffer.alloc(16,9).toString('base64url'))).status,503);
  assert.equal((await query(slot,'GET')).status,403);
  for(const code of [200,401,403]){
    const response=query(slot);
    const record=await Promise.race([read(),response]);
    assert.ok(Array.isArray(record),'relay rejected ledger before desktop: '+record.status);
    const [op,id,...fields]=record;
    assert.equal(op,'http');
    assert.deepEqual(fields,[slot,'v2/ledger/query',cookie,body.toString('base64url'),'android arkweb chromium huawei browser\n"Mate 80"']);
    const answer=randomBytes(96);
    send('result',id,code,answer.toString('base64url'));
    assert.deepEqual(await response,{status:code,body:answer});
  }
  send('unbind',slot);
  const barrier=randomBytes(16).toString('base64url');
  send('echo',barrier);
  assert.deepEqual(await read(),['echoed',barrier]);
  assert.equal((await query(slot)).status,403);
});

async function invited(t, options) {
  const f = await fixture(t, options);
  const invites = join(f.root, 'invites.json');
  function cli(...args) {
    return execFileSync(process.execPath, [fileURLToPath(new URL('./invite.mjs', import.meta.url)), ...args],
      {env:{...process.env,NX_HOSTS:f.hosts,NX_RELAY_INVITES_PATH:invites}, encoding:'utf8'}).trim();
  }
  function redeem(code) {
    return new Promise((resolve,reject) => {
      const req = request({host:'127.0.0.1', port:f.port, method:'POST', path:'/v2/invite/redeem',
        headers:{Host:'fixture.invalid','Content-Type':'application/json'}}, res => {
        let raw = '';
        res.on('data', chunk => raw += chunk);
        res.on('end', () => resolve({status:res.statusCode, ...raw && JSON.parse(raw)}));
      });
      req.on('error',reject);
      req.end(JSON.stringify({code}));
    });
  }
  async function login({hostId,secret}) {
    const socket = await f.connect('/_relay/host','nx.relay.v1');
    socket.send(JSON.stringify(['auth',hostId,secret]));
    return socket;
  }
  return {...f,invites,cli,redeem,login};
}

test('single use is serialized, hashed, live and revoked by host ID', {timeout:10000}, async t => {
  const f = await invited(t);
  const [id,code] = f.cli('create','--label','visitor').split(' ');
  const results = await Promise.all([f.redeem(code),f.redeem(code)]);
  assert.deepEqual(results.map(r=>r.status).sort(),[200,403]);
  const guest = results.find(r=>r.status===200);
  assert.equal(guest.tier,'guest');
  const listed = f.cli('list');
  assert.equal(JSON.parse(listed).usedCount,1);
  assert.ok(listed.includes(id) && listed.includes(guest.hostId));
  const disk = await readFile(f.invites,'utf8') + await readFile(f.hosts,'utf8');
  assert.ok(![code,guest.secret].some(v => (disk+listed).includes(v)));
  const wrong = await f.login({...guest,hostId:f.host});
  assert.equal((await wrong.closed)[0],1008);
  const ws = await f.login(guest);
  assert.equal(JSON.parse(await ws.receive())[0],'ready');
  f.cli('revoke',guest.hostId,...process.platform==='win32'?[]:['--pid',String(f.child.pid)]);
  await ws.closed;
  assert.equal(JSON.parse(f.cli('list')).revoked,true);
  assert.deepEqual(Object.keys(JSON.parse(await readFile(f.hosts))),[f.host]);
  assert.equal((await (await f.login(guest)).closed)[0],1008);
});

test('expired, revoked, malformed and wrong codes share a rolling failure budget', async t => {
  const f = await invited(t);
  const [id,code] = f.cli('create').split(' ');
  const rows = JSON.parse(await readFile(f.invites));
  rows[0].expiresAt = new Date(0).toISOString();
  await writeFile(f.invites, JSON.stringify(rows));
  assert.equal((await f.redeem(code)).status,403);
  const [other,revoked] = f.cli('create').split(' ');
  f.cli('revoke',other);
  for (const value of [revoked, id, null, 'NX-AAAA-AAAA-AAAA-AAAA'])
    assert.equal((await f.redeem(value)).status,403);
  assert.equal((await f.redeem(f.cli('create').split(' ')[1])).status,429);
});

test('redeem and revoke recover dead and expired owners but respect a live lease', {timeout:10000}, async t => {
  const f = await invited(t);
  const lock = f.hosts + '.lock';
  const dead = Number(execFileSync(process.execPath, ['-p','process.pid']));
  assert.throws(() => process.kill(dead, 0), {code:'ESRCH'});
  for (const [pid, age] of [[dead,0],[process.pid,20000]]) {
    const [id,code] = f.cli('create').split(' ');
    const owner = JSON.stringify({pid:process.pid, createdAt:Date.now(), nonce:'live'});
    await writeFile(lock, owner);
    assert.equal((await f.redeem(code)).status,503);
    assert.equal(await readFile(lock,'utf8'),owner);
    const stale = () => writeFile(lock, JSON.stringify({pid,createdAt:Date.now()-age,nonce:'old'}));
    await stale();
    const guest = await f.redeem(code);
    assert.equal(guest.status,200);
    await assert.rejects(readFile(lock), {code:'ENOENT'});
    await stale();
    f.cli('revoke', id);
    assert.equal(JSON.parse(await readFile(f.hosts))[guest.hostId],undefined);
    await assert.rejects(readFile(lock), {code:'ENOENT'});
  }
});

test('a writer losing its nonce cannot publish or remove the replacement lock', async t => {
  const f = await invited(t);
  const code = f.cli('create').split(' ')[1];
  const before = await readFile(f.invites);
  // Simulate a paused process resuming just after its temp file was flushed.
  const script = `
    import fs from 'node:fs';
    import { syncBuiltinESMExports } from 'node:module';
    import assert from 'node:assert/strict';
    const write = fs.writeFileSync;
    fs.writeFileSync = (path, ...args) => {
      write(path, ...args);
      if (path.endsWith('.tmp')) write(process.env.NX_HOSTS+'.lock',
        JSON.stringify({pid:process.pid,createdAt:Date.now(),nonce:'replacement'}));
    };
    syncBuiltinESMExports();
    const {redeem} = await import(process.env.INVITE_MODULE);
    assert.throws(() => redeem(process.env.FIXTURE_CODE), /lease lost/);
  `;
  execFileSync(process.execPath, ['--input-type=module','-e',script], {env:{
    ...process.env, NX_HOSTS:f.hosts, NX_RELAY_INVITES_PATH:f.invites, FIXTURE_CODE:code,
    INVITE_MODULE:new URL('./invite.mjs',import.meta.url).href,
  }});
  assert.deepEqual(await readFile(f.invites),before);
  assert.deepEqual(Object.keys(JSON.parse(await readFile(f.hosts))),[f.host]);
  assert.equal(JSON.parse(await readFile(f.hosts+'.lock')).nonce,'replacement');
});

test('full guest registry, host, control and video pools leave VIP lanes available', {timeout:10000}, async t => {
  const f = await invited(t,{NX_RELAY_GUEST_MAX_HOSTS:'3',NX_RELAY_GUEST_ONLINE:'2',
    NX_RELAY_GUEST_FRAME_RATE:'1',NX_RELAY_GUEST_FRAME_BURST:'2',
    NX_RELAY_GUEST_CONTROLS:'2',NX_RELAY_GUEST_HOST_CONTROLS:'1',NX_RELAY_GUEST_VIDEOS:'1'});
  const code = f.cli('create','--uses','4').split(' ')[1];
  const guest = await f.redeem(code);
  const second = await f.redeem(code);
  const third = await f.redeem(code);
  assert.equal((await f.redeem(code)).status,403);
  async function video(identity) {
    const ws = await f.login(identity);
    const send = (...args) => ws.send(JSON.stringify(args));
    const read = async () => JSON.parse(await ws.receive());
    assert.equal((await read())[0],'ready');
    send('bind',f.slot,60);
    assert.equal((await read())[0],'bound');
    const base = '/h/'+identity.hostId+'/'+f.slot+'/v2/';
    const headers = {Origin:f.origin,Cookie:'__Host-nx_'+identity.hostId+'='+Buffer.alloc(71,4).toString('base64url')};
    const control = await f.connect(base+'control',undefined,headers);
    const [,id] = await read();
    const context = Buffer.alloc(16,5);
    send('data',id,context.toString('base64url'));
    assert.deepEqual(await control.receive(),context);
    if (identity === guest) assert.equal((await (await f.connect(base+'control',undefined,headers)).closed)[0],4009);
    const phone = await f.connect(base+'frames',undefined,headers);
    if (identity === second) {
      assert.equal((await phone.closed)[0],4009);
      return;
    }
    const [, , , , , token] = await read();
    const frames = await f.connect('/_relay/frames','nx.relay.v1');
    frames.send(JSON.stringify(['attach',token]));
    frames.send(context);
    assert.deepEqual(await phone.receive(),context);
    return {phone,frames,control,read,id,base};
  }
  const stream = await video(guest);
  await video(second);
  assert.equal((await (await f.login(third)).closed)[0],1013);
  // Same source IP, all pre-auth slots occupied and guest IP bucket exhausted.
  const statuses = await Promise.all(Array.from({length:96}, () => new Promise((resolve,reject) => {
    get({host:'127.0.0.1',port:f.port,path:stream.base+'unknown',
      headers:{Host:'fixture.invalid',Origin:f.origin}}, res => {
      res.resume();
      resolve(res.statusCode);
    }).on('error',reject);
  })));
  assert.ok(statuses.includes(429));
  const slow = [];
  t.after(() => slow.forEach(socket => socket.destroy()));
  for (let i=0; i<320; i++) {
    const socket = createConnection(f.port,'127.0.0.1');
    slow.push(socket);
    socket.on('error', () => {});
    await once(socket,'connect');
  }
  const waiting = [];
  for (let i=0; i<20; i++) waiting.push(await f.connect('/_relay/frames','nx.relay.v1'));
  assert.ok(slow[0].destroyed);
  assert.ok(waiting.every(w => w.socket.readyState === WebSocket.OPEN));
  assert.equal((await (await f.login(third)).closed)[0],1008);
  const vip = await video({hostId:f.host,secret:f.secret.toString('base64url')});
  assert.equal(waiting[0].socket.readyState,WebSocket.OPEN);
  for (const lane of [stream,vip]) {
    for (let i=0; i<4; i++) lane.frames.send(Buffer.of(i));
    for (let i=0; i<(lane===vip?4:2); i++) assert.deepEqual(await lane.phone.receive(),Buffer.of(i));
    if (lane === stream) {
      const [code,reason] = await lane.phone.closed;
      assert.equal(code,1013);
      assert.equal(reason.toString(),'rate_down');
      assert.equal((await lane.read())[0],'close');
    }
    lane.control.send(Buffer.of(7));
    assert.deepEqual(await lane.read(),['data',lane.id,Buffer.of(7).toString('base64url')]);
  }
  assert.equal((await f.redeem(f.cli('create','--tier','vip').split(' ')[1])).tier,'vip');
});

test('legacy object hashes default to VIP and unrelated reloads preserve connections', {timeout:8000}, async t => {
  const f = await invited(t, {NX_RELAY_GUEST_ONLINE:'0'});
  const rows = JSON.parse(await readFile(f.hosts));
  rows[f.host] = {hash:rows[f.host],label:'owner'};
  await writeFile(f.hosts,JSON.stringify(rows));
  const code = f.cli('create','--uses','2').split(' ')[1];
  assert.equal((await f.redeem(code)).status,200);
  const ws = await f.login({hostId:f.host,secret:f.secret.toString('base64url')});
  assert.equal(JSON.parse(await ws.receive())[0],'ready');
  const guest = await f.redeem(code);
  assert.equal((await (await f.login(guest)).closed)[0],1013);
  f.cli('revoke',guest.hostId);
  assert.deepEqual(Object.keys(JSON.parse(await readFile(f.hosts))),[f.host]);
  ws.send(JSON.stringify(['bind',f.slot,60]));
  assert.equal(JSON.parse(await ws.receive())[0],'bound');
});
