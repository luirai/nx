import {FRAME_BYTES} from './media.js?v=__NXV__';

// The scan delivers the slot key once. It is kept on this device so reopening
// the same address reconnects without a new code, even after the PC restarts.
const route = /^\/h\/([\w-]{22})\/([\w-]{22})\/$/.exec(location.pathname);
export const relay = Boolean(route);
const utf = relay && new TextEncoder(),
  text = relay && new TextDecoder();
const unpack = (s) =>
  Uint8Array.from(
    atob(s.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - (s.length % 4)) % 4)),
    (c) => c.charCodeAt(0),
  );
const pack = (b) =>
  btoa(String.fromCharCode(...b))
    .replace(/\+/g, '-')
    .replace(/\//g, '_')
    .replace(/=/g, '');
const base = location.origin + location.pathname;
const store = {
  get(k) {
    try {
      return localStorage.getItem(k);
    } catch {
      return null;
    }
  },
  remove(k) {
    try {
      localStorage.removeItem(k);
    } catch {
      /* storage may be unavailable */
    }
  },
  set(k, v) {
    try {
      if (localStorage.getItem(k) !== v) localStorage.setItem(k, v);
    } catch {
      /* private mode keeps working for this page only */
    }
  },
};
const keyName = 'nx-key:' + base;
const lastSlot = 'nx-last-slot';
const validKey = value => /^[\w-]{43}$/.test(value);
const desktopPrefix = 'nx-desktop:';
const desktopRoute = relay && desktopPrefix + route[1];
const hostLabel = id => 'nx-computer-name:' + id;
const cleanName = name => typeof name === 'string'
  ? name.replace(/[\x00-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]/g,'').trim().slice(0,80) : '';

// Reuse the per-host index written after desktop approval. The directory
// stores display names only. Never copy scan URLs, tickets or slot keys.
export function computerPath(id) {
  if (!/^[\w-]{22}$/.test(id) || id === route?.[1]) return null;
  const path = store.get(desktopPrefix + id);
  if (/^\/h\/[\w-]{22}\/[\w-]{22}\/$/.test(path) && path.split('/')[2] === id &&
      validKey(store.get('nx-key:' + location.origin + path))) return path;
  return null;
}
export function pairedComputers() {
  const rows = [];
  try {
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i);
      if (!key?.startsWith(desktopPrefix)) continue;
      const id = key.slice(desktopPrefix.length);
      if (computerPath(id)) rows.push({id, name:cleanName(store.get(hostLabel(id))) || '电脑 '+(rows.length+1)});
    }
  } catch { /* The current computer remains usable without local storage. */ }
  return rows;
}
export function forgetComputer(id) {
  const path = computerPath(id);
  if (!path) return;
  store.remove('nx-key:' + location.origin + path);
  store.remove(desktopPrefix + id);
  store.remove(hostLabel(id));
  store.remove('nx-route:'+id);
  if (store.get(lastSlot) === path) {
    if (relay && validKey(store.get(keyName))) store.set(lastSlot, location.pathname);
    else store.remove(lastSlot);
  }
}
export function savedRoute() {
  if (!relay || validKey(store.get(keyName))) return null;
  const previous = store.get(desktopRoute) || store.get(lastSlot);
  const match = /^\/h\/([\w-]{22})\/[\w-]{22}\/$/.exec(previous);
  if (match?.[1] === route[1] && previous !== location.pathname &&
      validKey(store.get('nx-key:' + location.origin + previous))) return previous;
  return null;
}
const scanKey = new URLSearchParams(location.hash.slice(1)).get('k');
function grant(path, key) {
  const base = location.origin + path;
  return {path, base, slot: path.split('/')[3], key, saved:store.get('nx-key:' + base) === key};
}
const scanGrant = validKey(scanKey) ? grant(location.pathname, scanKey) : null;
const savedKey = store.get(keyName);
let active = validKey(savedKey) ? grant(location.pathname, savedKey) : scanGrant;
// Forgetting a computer in a sibling tab must also close its live connection.
// A late session response must not recreate the removed grant.
if (relay) addEventListener('storage', event => {
  if ((event.key === keyName || event.key === null) && active?.saved && !store.get(keyName)) {
    active.revoked = true;
    location.reload();
  }
});
export function authorizationError(value, path) {
  const state = value?.authorization;
  if (path === 'session' && state === 'missing')
    return Object.assign(Error('等待配对'), { unpaired: true });
  if (['ended', 'revoked', 'expired'].includes(state) && (path === 'session' || path === 'pair'))
    return Object.assign(Error('授权过期或撤销'), { terminal: true });
  return Object.assign(Error('连接暂时不可用'), { status: 403 });
}
function forgetGrant(credentials) {
  credentials.revoked = true;
  const name = 'nx-key:' + credentials.base;
  if (store.get(name) === credentials.key) {
    store.remove(name);
    if (store.get(desktopRoute) === credentials.path) store.remove(hostLabel(route[1]));
    for (const index of [lastSlot, desktopRoute])
      if (store.get(index) === credentials.path) store.remove(index);
  }
}
export function useScanGrant(key) {
  active = validKey(key) ? grant(location.pathname, key) : null;
}
export async function recoverSavedRoute(signal) {
  const path = savedRoute();
  if (!path) return null;
  const previous = grant(path, store.get('nx-key:' + location.origin + path));
  try {
    await sessionRequest(previous, {replacement:route[2],signal});
    return path;
  } catch (error) {
    if (error.unpaired || error.terminal) return null;
    throw error;
  }
}
// Request numbers must never repeat, across reloads and PC restarts alike.
const counts = new Map();
// 64-bit big-endian, matching the desktop's raw[:8] field and AES-GCM nonce.
const bigEndian = (view, at, value) => {
  if (view.setBigUint64) return view.setBigUint64(at, BigInt(value));
  view.setUint32(at, Math.floor(value / 4294967296));
  view.setUint32(at + 4, value >>> 0);
};
async function crypt(purpose, seq, data, op, salt, credentials = active) {
  const fields = ['nx1', credentials.base, purpose, seq];
  if (salt) fields.push(salt);
  const additionalData = utf.encode(fields.join('|'));
  const k = await crypto.subtle.deriveKey(
    { name: 'HKDF', hash: 'SHA-256', salt: unpack(credentials.slot), info: additionalData },
    await (credentials.master ??= crypto.subtle.importKey('raw', unpack(credentials.key), 'HKDF', false, ['deriveKey'])),
    { name: 'AES-GCM', length: 256 },
    false,
    [op],
  );
  const iv = new Uint8Array(12);
  if (salt) iv.set(unpack(salt));
  // Same 96-bit big-endian nonce the desktop builds from `seq`; a 32-bit
  // write would truncate the monotonic request number.
  else bigEndian(new DataView(iv.buffer), 4, seq);
  return crypto.subtle[op]({ name: 'AES-GCM', iv, additionalData }, k, data);
}
const queues = new Map();
function withLock(name, signal, action) {
  const abortError = () => signal?.reason ?? new DOMException('Aborted','AbortError');
  const enter = () => {
    if (signal?.aborted) throw abortError();
    return action();
  };
  if (signal?.aborted) return Promise.reject(abortError());
  if (navigator.locks) return navigator.locks.request(name, signal ? {signal} : {}, enter);

  // Keep the same ordering within this page on browsers without Web Locks.
  let stopWaiting;
  const previous = queues.get(name) ?? Promise.resolve();
  const result = previous.then(() => {
    stopWaiting?.();
    return enter();
  });
  const tail = result.catch(() => {});
  queues.set(name, tail);
  tail.then(() => { if (queues.get(name) === tail) queues.delete(name); });
  if (!signal) return result;
  return new Promise((resolve,reject) => {
    const abort = () => reject(abortError());
    stopWaiting = () => signal.removeEventListener('abort', abort);
    signal.addEventListener('abort', abort, {once:true});
    result.then(resolve,reject);
  });
}
function withChallengeLock(credentials, signal, action) {
  return withLock('nx-write:'+credentials.path, signal, action);
}
function sessionRequest(credentials, options = {}) {
  // Session reads also replace the desktop's single pending write challenge.
  return withChallengeLock(credentials, options.signal, () =>
    lockedRequest(credentials, 'session', undefined, options));
}
export async function request(path, data, {csrf, signal, validate} = {}) {
  const credentials = active;
  if (!credentials) throw authorizationError({authorization:'missing'}, path);
  if (path === 'session') return sessionRequest(credentials, {signal});
  if (!data || path === 'pair' || path === 'ledger/query') return lockedRequest(credentials, path, data, {csrf, signal});

  const check = () => {
    if (credentials !== active) throw Error('已断开连接');
    validate?.();
  };
  return withChallengeLock(credentials, signal, async () => {
    check();
    const {challenge} = await lockedRequest(credentials, 'session', undefined, {signal});
    return lockedRequest(credentials, path, data, {csrf, challenge, signal, check});
  });
}
function lockedRequest(credentials, path, data, options) {
  // The wire lock orders sequence numbers per HTTP exchange. Status reads
  // may run between the two exchanges without taking the challenge lock.
  return withLock('nx-request:'+credentials.path, options.signal, () => {
    options.check?.();
    return sendRequest(credentials, path, data, options);
  });
}
async function sendRequest(credentials, path, data, {csrf, challenge, replacement, signal}) {
  if (signal?.aborted) throw new DOMException('Aborted','AbortError');
  if (credentials.revoked) throw authorizationError({authorization:'ended'}, path);
  const {base, key} = credentials;
  const seq = Math.max(counts.get(base) || 0, Number(store.get('nx-seq:' + base)) || 0,
    Math.floor(Date.now() / 1000) * 1000) + 1;
  counts.set(base, seq);
  store.set('nx-seq:' + base, String(seq));
  const head = crypto.getRandomValues(new Uint8Array(24));
  bigEndian(new DataView(head.buffer), 0, seq);
  const purpose = '/v2/' + path + '|' + pack(head.slice(8));
  const box = new Uint8Array(
    await crypt(
      'req|' + purpose,
      seq,
      utf.encode(JSON.stringify([data || {}, csrf, challenge])),
      'encrypt',
      undefined,
      credentials,
    ),
  );
  const body = new Uint8Array(head.length + box.length);
  body.set(head);
  body.set(box, head.length);
  const controller = new AbortController();
  const abort = () => controller.abort();
  signal?.addEventListener('abort', abort, {once:true});
  if (signal?.aborted) abort();
  const timer = setTimeout(() => controller.abort(), 13000);
  try {
    const headers = data ? { 'Content-Type': 'application/octet-stream' } : { 'X-NX-Box': pack(body) };
    if (replacement) headers['X-NX-Replacement-Slot'] = replacement;
    const r = await fetch(base + 'v2/' + path, {
      cache: 'no-store',
      redirect: 'error',
      signal: controller.signal,
      method: data ? 'POST' : 'GET',
      headers,
      body: data ? body : undefined,
    });
    signal?.throwIfAborted();
    if (r.status === 503) throw Object.assign(Error('连接暂未恢复'), { status: 503, offline:r.headers.get('X-NX-Status')==='host_offline' });
    const authorization = r.headers.get('X-NX-Authorization');
    if (r.status === 403 && ['revoked', 'expired'].includes(authorization)) {
      if (path === 'session') forgetGrant(credentials);
      throw authorizationError({authorization}, path);
    }
    if (r.status !== 403 && !r.ok)
      throw Object.assign(Error('连接暂时不可用'), { status: r.status });
    // Every answer carries its own random 96-bit nonce (and the key is bound
    // to it), so no response can ever reuse a previous key/IV pair.
    const reply = new Uint8Array(await r.arrayBuffer());
    if (r.status === 403 && reply.length < 28) throw authorizationError(null, path);
    const salt = pack(reply.slice(0, 12));
    const raw = await crypt(
      'res|' + r.status + '|' + purpose,
      seq,
      reply.slice(12),
      'decrypt',
      salt,
      credentials,
    );
    signal?.throwIfAborted();
    const value = JSON.parse(text.decode(raw));
    if (r.status === 403) {
      const error=authorizationError(value, path);
      if (path === 'session' && (error.terminal || error.unpaired)) forgetGrant(credentials);
      throw error;
    }
    // Save after approval sets the session cookie, before the next request.
    if (path === 'session') value.computerId=route[1];
    if (path === 'session' || (path === 'pair' && value.ok === true)) {
      if (credentials.revoked || (credentials.saved && store.get('nx-key:' + base) !== key))
        throw authorizationError({authorization:'ended'}, path);
      store.set('nx-key:' + base, key);
      credentials.saved = store.get('nx-key:' + base) === key;
      store.set(lastSlot, credentials.path);
      store.set(desktopRoute, credentials.path);
      if (cleanName(value.hostName)) store.set(hostLabel(route[1]), cleanName(value.hostName));
    }
    return value;
  } finally {
    signal?.removeEventListener('abort',abort);
    clearTimeout(timer);
  }
}
// The relay authenticates the SDP fingerprints. Move the control lease only
// after the desktop confirms the transfer on the ordered DTLS channel.
let live,cloudFrames;
const preference='nx-route:'+route?.[1];
const modes=['auto','wifi','private','cloud'];
const savedMode=relay&&store.get(preference);
let mode=modes.includes(savedMode)?savedMode:'auto';
const failures=new Map();
let cloudUntil=0,lastExit;
export const routeMode=()=>mode;
export const routeExit=()=>lastExit&&{...lastExit};
export function setRouteMode(value){
  if(!modes.includes(value)||value===mode)return false;
  mode=value;store.set(preference,value);
  failures.clear();cloudUntil=0;
  return true;
}
export function routeStatus(label){
  const preferred={wifi:'局域网',private:'私网'}[mode];
  if(preferred&&label==='云中继')return preferred+'不可用，暂走云中继';
  return '当前：'+label;
}
function cooldown(lane){
  return Math.max(cloudUntil,failures.get(lane)?.until||0)-Date.now();
}
function failedLane(lane,reason,active){
  const at=Date.now(),old=failures.get(lane);
  // An expired breaker admits one half-open attempt. A failed attempt
  // reopens it even after ten minutes on a perfectly healthy relay.
  const consecutive=old&&(old.count>=2||at-old.at<=180000);
  const count=consecutive?Math.min(3,old.count+1):1;
  const until=at+[0,30000,120000,600000][count];
  failures.set(lane,{count,at,until});
  // Failure of an unused standby must not displace a healthy primary.
  if(active&&count===3)cloudUntil=until;
  lastExit={lane,reason,count,at,until};
}
function candidates(){
  return mode==='cloud'?[]:mode==='auto'?['wifi','private']:[mode];
}
const lifecycle=body=>['mediaPause','mediaResume'].includes(body?.type)||body?.type==='ping'&&body.nonce!==undefined;
const lowPriority=type=>type==='framePing';
const releases=type=>['leave','release','releaseTargetInput','mouse_up'].includes(type);
const input=body=>body&&!releases(body.type)&&(body.leaseId||['acquire','resume'].includes(body.type));
export function directRequest(path,body,csrf){
  return live?.request(path,body,csrf);
}
export function directLabel(){
  return live?(live.lane==='wifi'?'局域网直连':'私网直连'):'';
}
function negotiate(control,csrf,retire,fail){
  const pending=new Map();
  let taking=false,peer,dc,timer,closed=false,lane,frame,serial=0,parts=[];
  let backup,probeTimer,changing=false,leaving,grace;
  // Probe before take: the desktop moves the single lease on receipt of take.
  // Both channels must stay open across two distinct ordered round trips.
  const health=new WeakMap(),mediaChannels=new WeakMap();
  const disconnected=pc=>[pc.connectionState,pc.iceConnectionState]
    .some(state=>['failed','disconnected','closed'].includes(state));
  function healthy(pc){
    const state=health.get(pc);
    return state?.confirmed===2&&Date.now()-state.last<2700&&
      mediaChannels.get(pc)?.readyState==='open'&&!disconnected(pc);
  }
  function qualify(pc,ch,media,ready){
    const target=pc===peer?lane:backup.lane;
    const halfOpen=failures.get(target)?.count===3;
    const state={confirmed:0};
    health.set(pc,state);
    const fail=reason=>{
      if(pc===peer)retry(reason);
      else if(pc===backup?.pc)later(reason);
    };
    function check(){
      if(health.get(pc)!==state||state.pending||ch.readyState!=='open'||
         mediaChannels.get(pc)?.readyState!=='open')return;
      state.pending=++serial;
      state.sent=Date.now();
      state.timer=setTimeout(()=>fail('beat_timeout'),state.confirmed===2?2000:1500);
      try{ch.send(JSON.stringify({op:'beat',probe:state.pending}))}catch{fail('beat_send')}
    }
    state.ack=m=>{
      if(!state.pending||m.probe!==state.pending||health.get(pc)!==state)return;
      const now=Date.now();
      if(now-state.sent>=2000)return fail('beat_stale');
      clearTimeout(state.timer);
      state.echo=state.pending;state.pending=0;
      if(now-state.last>=2700||disconnected(pc))state.since=null;
      state.last=now;
      // After a trip, insist on sustained replies before moving the lease.
      state.first??=now;
      if(state.confirmed<2&&(!halfOpen||now-state.first>=2400)){
        state.confirmed++;
        if(state.confirmed===2){
          if(!healthy(pc))return fail('unhealthy');
          ready();
        }
      }
      if(health.get(pc)!==state)return;
      if(pc===peer&&live===api&&!changing&&healthy(pc)){
        state.since??=now;
        if(now-state.since>=60000)failures.delete(lane);
      }
      state.timer=setTimeout(check,state.confirmed===2?900:300);
    };
    ch.onopen=media.onopen=check;
    state.check=check;
  }
  function discard(pc){
    if(!pc)return;
    clearTimeout(health.get(pc)?.timer);health.delete(pc);mediaChannels.delete(pc);
    pc.close();
  }
  function clearBackup(){
    clearTimeout(probeTimer);
    const old=backup;backup=null;
    if(old)discard(old.pc);
  }
  function later(reason){
    if(reason&&backup)failedLane(backup.lane,reason,changing);
    clearBackup();
    if(changing)return fallback();
    if(!closed&&live===api&&mode==='auto'){
      const other=lane==='wifi'?'private':'wifi';
      probeTimer=setTimeout(probe,Math.max(300,cooldown(other)));
    }
  }
  async function probe(){
    if(closed||live!==api||backup||changing||mode!=='auto')return;
    const other=lane==='wifi'?'private':'wifi';
    if(cooldown(other)>0)return later();
    clearTimeout(probeTimer);
    let b;
    try{
      const pc=new RTCPeerConnection({iceServers:[]});
      b=backup={pc,lane:other,id:++serial};
      const ch=b.ch=pc.createDataChannel('nx-control-v2');
      b.media=wireMedia(pc);
      ch.binaryType='arraybuffer';
      qualify(pc,ch,b.media,()=>{
        if(backup!==b)return;
        clearTimeout(probeTimer);
        if(b.lane==='wifi')retry('preferred',true);
      });
      ch.onclose=ch.onerror=()=>{if(backup===b)later('standby_dc')};
      pc.oniceconnectionstatechange=pc.onconnectionstatechange=()=>{
        if(backup===b&&disconnected(pc))later('standby_ice');
      };
      ch.onmessage=e=>{
        if(backup!==b)return;
        let m;
        try{m=JSON.parse(text.decode(e.data))}catch{return later('standby_data')}
        if(m.op==='beat')return health.get(pc)?.ack(m);
        if(m.op==='switch'&&!changing)return retry('switch');
        if(m.op==='switched'&&changing){
          if(!healthy(pc))return later('switch_stale');
          clearTimeout(timer);
          const old=peer;
          peer=pc;dc=ch;lane=b.lane;backup=null;changing=false;
          discard(old);
          wire(pc,ch);
          health.get(pc).since=Date.now();
          if(leaving)send({op:'control',body:leaving});
          frame?.close({reason:'route_change'});
          control.routeChanged();
          send({op:'control',body:{type:'windows'}});
          later();
        }
      };
      probeTimer=setTimeout(()=>later('standby_timeout'),6000);
      const offer=await pc.createOffer();
      await pc.setLocalDescription(offer);
      if(backup===b)send({op:'standby',lane:b.lane,id:b.id,sdp:offer.sdp});
    }catch{
      if(b&&backup===b)later('standby_offer');
      else if(!b&&!closed){failedLane(other,'standby_create',false);later()}
    }
  }
  function stop(){
    clearBackup();
    clearTimeout(timer);
    clearTimeout(grace);grace=null;
    const old=peer;peer=dc=null;discard(old);
    if(live===api)live=null;
    for(const item of pending.values())item.finish();
    pending.clear();
  }
  function schedule(){
    const lanes=candidates();
    if(closed||!lanes.length||!window.RTCPeerConnection)return;
    const delay=Math.min(...lanes.map(cooldown));
    timer=setTimeout(()=>{
      const next=candidates().find(name=>cooldown(name)<=0);
      if(next)start(next);else schedule();
    },Math.max(0,delay));
  }
  function fallback(){
    api.close();fail('direct_control');
  }
  function retry(reason='direct_error',planned=false){
    if(closed||changing)return;
    clearTimeout(grace);grace=null;
    if(!planned)failedLane(lane,reason,true);
    if(live===api&&backup?.ch.readyState==='open'&&healthy(backup.pc)&&cooldown(backup.lane)<=0){
      changing=true;
      control.onroutesuspend?.();
      clearTimeout(health.get(peer)?.timer);
      // Keep the frame facade until the replacement can acknowledge leave.
      // Discard incomplete bytes and never replay an input on the new route.
      parts=[];
      for(const item of pending.values())item.finish();
      pending.clear();
      timer=setTimeout(()=>later('switch_timeout'),2200);
      try{backup.ch.send(JSON.stringify({op:'take',csrf,ack:health.get(backup.pc).echo}))}
      catch{later('switch_send')}
      return;
    }
    if(live===api||taking)return fallback();
    stop();
    control.send(JSON.stringify({type:'direct-stop'}));
    if(planned)timer=setTimeout(schedule,3000);
    else schedule();
  }
  function send(msg){
    if(changing)return false;
    try{
      if(dc?.readyState!=='open')throw Error();
      if(dc.bufferedAmount>1024*1024)throw Error();
      if(dc.bufferedAmount>65536&&(lowPriority(msg.body?.type)||input(msg.body)))return false;
      dc.send(JSON.stringify(msg));
      return true;
    }catch{retry('send');return false}
  }
  function receive(bytes){
    if(bytes[0]!==0){
      const data=text.decode(bytes),m=JSON.parse(data);
      if(m.op==='beat')return health.get(peer)?.ack(m);
      if(m.op==='ready'){
        if(live||!taking||!healthy(peer)||control.readyState!==1)return retry('ready');
        clearTimeout(timer);
        taking=false;live=api;health.get(peer).since=Date.now();
        retire();probe();
        cloudFrames?.close();
        control.routeChanged();
        send({op:'control',body:{type:'windows'}});
      }else if(live===api){
        if(m.op==='standby'){
          const b=backup;
          if(b&&m.id===b.id){
            if(!m.sdp)return later('standby_missing');
            b.pc.setRemoteDescription({type:'answer',sdp:m.sdp}).catch(()=>{if(backup===b)later('standby_answer')});
          }
        }else if(m.op==='result'){pending.get(m.id)?.finish(m)}
        else if(m.op==='closed'){if(frame?.id===m.id)frame.close()}
        else {
          if(m.type==='released'&&m.left)leaving=null;
          control.onmessage?.({data,routeGeneration:control.routeGeneration});
        }
      }
      return;
    }
    if(bytes.length<8||bytes.length>14007||live!==api)throw Error();
    const id=new DataView(bytes.buffer).getUint32(3);
    if(!frame||id!==frame.id)return;
    if(bytes[1]!==parts.length||bytes[2]<1||bytes[2]>38)throw Error();
    parts.push(bytes.subarray(7));
    if(parts.length===bytes[2]){
      const data=new Uint8Array(parts.reduce((n,p)=>n+p.length,0));
      let at=0;
      for(const p of parts){data.set(p,at);at+=p.length}
      parts=[];
      frame.onmessage?.({data:data.buffer});
    }
  }
  function wire(pc,ch){
      ch.onmessage=e=>{
        if(pc!==peer||changing)return;
        const bytes=new Uint8Array(e.data);
        try{receive(bytes)}catch{if(bytes[0]===0)loseFrame();else retry()}
      };
      ch.onclose=ch.onerror=()=>{if(pc===peer)retry('control_dc')};
      pc.oniceconnectionstatechange=pc.onconnectionstatechange=()=>{
        if(pc!==peer||changing)return;
        if(disconnected(pc))health.get(pc).since=null;
        if([pc.connectionState,pc.iceConnectionState].some(s=>s==='failed'||s==='closed'))return retry('ice_failed');
        if(disconnected(pc)){
          if(grace)return;
          grace=setTimeout(()=>{
            grace=null;
            if(pc===peer&&disconnected(pc))retry('ice_disconnected');
          },1200);
        }else{
          clearTimeout(grace);grace=null;
        }
      };
  }
  function loseFrame(){
    parts=[];
    frame?.close({reason:'direct_media'});
  }
  function wireMedia(pc){
    const media=pc.createDataChannel('nx-media-v1');
    mediaChannels.set(pc,media);
    media.binaryType='arraybuffer';
    media.onmessage=e=>{
      if(pc!==peer||changing||mediaChannels.get(pc)!==media)return;
      const bytes=new Uint8Array(e.data);
      try{if(bytes[0]===0)receive(bytes)}catch{loseFrame()}
    };
    media.onclose=media.onerror=()=>{
      if(mediaChannels.get(pc)!==media)return;
      mediaChannels.delete(pc);
      try{media.close()}catch{}
      if(pc===backup?.pc)return later('standby_media');
      if(pc!==peer||changing)return;
      if(live!==api&&!taking){retry();return}
      // Rebind a lost media channel without routing video over control.
      // A failed rebind is a lane failure, even if control still works.
      const state=health.get(pc);
      state.since=null;
      clearTimeout(state.timer);state.pending=0;
      state.timer=setTimeout(()=>retry('media_timeout'),2500);
      loseFrame();
    };
    return media;
  }
  async function start(next){
    if(closed||peer||!window.RTCPeerConnection)return;
    if(document.hidden){timer=setTimeout(schedule,3000);return}
    lane=next;
    let pc;
    try{
      pc=peer=new RTCPeerConnection({iceServers:[]});
      const ch=dc=pc.createDataChannel('nx-control-v2');
      const media=wireMedia(pc);
      ch.binaryType='arraybuffer';
      qualify(pc,ch,media,()=>{
        if(pc!==peer||taking||ch.readyState!=='open'||media.readyState!=='open')return;
        if(document.hidden)return retry('hidden',true);
        taking=true;send({op:'take',csrf,ack:health.get(pc).echo});
      });
      wire(pc,ch);
      timer=setTimeout(()=>retry('offer_timeout'),5500);
      const offer=await pc.createOffer();
      await pc.setLocalDescription(offer);
      if(pc===peer&&control.send(JSON.stringify({type:'direct-offer',version:2,lane,sdp:offer.sdp}))===false)
        retry('offer_send');
    }catch{if(!closed&&(!pc||pc===peer))retry('offer')}
  }
  const api={
    get lane(){return lane},
    restart(){
      if(closed)return;
      const probing=!!peer;
      stop();
      if(probing)control.send(JSON.stringify({type:'direct-stop'}));
      schedule();
    },
    prepare(){if(live===api&&!backup&&!changing)probe()},
    recover(){
      if(changing)return true;
      if(live!==api)return false;
      retry('timeout');return true;
    },
    get taking(){return taking&&!closed},
    answer(m){
      if(!peer||m.lane!==lane)return;
      if(!m.sdp)return retry('no_answer');
      const pc=peer;
      pc.setRemoteDescription({type:'answer',sdp:m.sdp}).catch(()=>{if(peer===pc)retry('answer')});
    },
    command(value){
      const body=JSON.parse(value);
      if(body.type==='leave')leaving=body;
      return send({op:'control',body});
    },
    request(path,body,csrf){
      if(pending.size>=4)return Promise.reject(Error('请求过多'));
      return new Promise((resolve,reject)=>{
        const id=++serial;
        const finish=m=>{
          clearTimeout(timeout);pending.delete(id);
          if(m?.code===200)resolve(m.body);
          else if(m?.code===403)reject(authorizationError(m.body,path));
          else if(m?.code===503)reject(Object.assign(Error('连接暂未恢复'),{status:503,locked:m.body?.reason==='screen_locked'}));
          else reject(Error(m?.code===409?'状态已变化，请刷新':'操作结果待核实'));
        };
        const timeout=setTimeout(finish,6000);
        pending.set(id,{finish});
        send({op:'request',id,path,body,csrf});
      });
    },
    frames(){
      frame?.close();
      if(peer&&!changing&&!mediaChannels.has(peer)){
        const pc=peer,state=health.get(pc);
        try{
          const media=wireMedia(pc);
          media.onopen=()=>{
            if(pc!==peer||mediaChannels.get(pc)!==media)return;
            clearTimeout(state.timer);state.check();
          };
        }catch{retry('media_create')}
      }
      let first=true;
      const id=++serial;
      const f=frame={id,readyState:0,routeGeneration:control.routeGeneration,
        close(event={}){
          if(f.readyState===3)return;
          f.readyState=3;
          if(frame===f){frame=null;parts=[];if(live===api&&!first)send({op:'close',id})}
          queueMicrotask(()=>f.onclose?.({code:1000,side:'frames',routeGeneration:f.routeGeneration,...event}));
        },
        send(value){
          if(frame!==f||live!==api)return;
          send({op:first?'open':'frames',id,body:JSON.parse(value)});
          first=false;
        }
      };
      queueMicrotask(()=>{if(frame===f&&live===api){f.readyState=1;f.onopen?.()}});
      return f;
    },
    close(reason){
      if(closed)return;
      if(reason&&peer&&!changing)failedLane(lane,reason,true);
      if(reason&&changing&&backup)failedLane(backup.lane,reason,true);
      closed=true;
      if(live===api&&dc?.readyState==='open'){try{dc.send(JSON.stringify({op:'bye'}))}catch{}}
      stop();frame?.close()
    }
  };
  schedule();
  return api;
}
// Separate cipher sequences. Yield between media decryptions when control
// is queued, never reorder or skip a ciphertext within either sequence.
let controlWork=0;
export function channel(path) {
  if(path==='frames'&&live)return live.frames();
  const ws = new WebSocket(base.replace(/^https:/, 'wss:') + 'v2/' + path);
  ws.binaryType = 'arraybuffer';
  let context,
    tx = 0,
    rx = 0,
    out = [], draining = false,
    incoming = Promise.resolve(),
    pending = 0,
    waiting = 0,
    waitingBytes = 0;
  const fail = reason => {
    if(client.readyState===3||retired&&reason!=='direct_control')return;
    if(!['direct_control','receive_overload','send_overload'].includes(reason))reason='transport';
    direct?.close(reason);
    client.close();
    client.onclose?.({code:1006,side:path,routeGeneration:client.routeGeneration,reason});
  };
  let direct,csrf,retired=false,closing=false,waitingLeave;
  async function drain(){
    if(draining)return;
    draining=true;
    try{
      while(out.length&&client.readyState===1&&!retired&&!closing){
        const entry=out.shift();
        const bytes=await crypt('up|'+context,tx++,utf.encode(entry.value),'encrypt');
        pending--;
        if(client.readyState===1&&!retired&&!closing)ws.send(bytes);
      }
    }catch{fail('transport')}
    finally{draining=false}
  }
  const client = {
    readyState: 0,
    routeGeneration:0,
    routeChanged(){
      ++client.routeGeneration;
      client.onroutechange?.({routeGeneration:client.routeGeneration});
    },
    applyRouteMode(){
      if(!direct)return true;
      if(retired||direct.taking)return false;
      direct.restart();
      return true;
    },
    prepareDirect(){direct?.prepare()},
    recoverDirect(){return retired&&direct?.recover()},
    markFailure(){direct?.close('disconnect')},
    close() {
      direct?.close();
      client.readyState = 3;
      ws.close();
    },
    send(value) {
      if(closing||client.readyState!==1)return false;
      if(retired)return direct.command(value);
      const body=JSON.parse(value),type=body.type;
      if(path==='control'&&type==='leave')waitingLeave=value;
      if(direct?.taking&&ws.readyState!==1)return false;
      if(path==='control'&&tx===0&&!csrf)csrf=body.csrf;
      // Assign encryption sequence numbers only after scheduling. Never reorder
      // discrete input or a mouse release ahead of its own down.
      const proof=type==='painted'||type==='presented';
      const urgent=proof||releases(type)||lifecycle(body);
      const rank=urgent?0:lowPriority(type)?2:1;
      if(lowPriority(type)&&out.some(e=>e.type===type))return true;
      // Coalesce wheel totals at the producer before assigning a wire sequence.
        if(type==='wheel'&&body.signedTotal!=null&&!body.seal&&
           (pending>=4||ws.bufferedAmount>65536))return false;
        if(!urgent&&(pending>=32||ws.bufferedAmount>262144))return false;
      if(pending>=64||ws.bufferedAmount>1024*1024){fail('send_overload');return false}
      const entry={type,value,rank,gesture:body.gestureId};
      let i=out.length;
      while(i&&out[i-1].rank>rank){
        if(type==='mouse_up'&&out[i-1].gesture===entry.gesture)break;
        --i;
      }
      out.splice(i,0,entry);pending++;
      drain();
      return true;
    },
  };
  ws.onclose = event => {
    if(client.readyState===3||retired||direct?.taking&&event.code!==4009)return;
    if(cloudFrames===client)cloudFrames=null;
    closing=true;
    direct?.close(event.code===4009?null:'transport');
    const finish=()=>{
      if(client.readyState===3)return;
      client.readyState=3;
      client.onclose?.({code:event.code,reason:event.reason,wasClean:event.wasClean,side:path,routeGeneration:client.routeGeneration});
    };
    if(path!=='control'||event.code===4009)return finish();
    // The last encrypted record may be a revocation. Fence input at once,
    // then drain the ordered decryptions before deciding whether to reconnect.
    client.onroutesuspend?.();
    incoming.then(finish,finish);
  };
  ws.onmessage = (e) => {
    if(closing||retired||client.readyState===3)return;
    waitingBytes+=e.data.byteLength;
    if (++waiting > (path==='frames'?36:96)||waitingBytes>(path==='frames'?FRAME_BYTES+4096:524288))return fail('receive_overload');
    if(path==='control')controlWork++;
    incoming = incoming
      .then(async () => {
        waiting--;
        waitingBytes-=e.data.byteLength;
        if(path==='frames'&&controlWork)await new Promise(resolve=>setTimeout(resolve,0));
        if (client.readyState === 3||retired) return;
        if (!context) {
          if (e.data.byteLength !== 16) return fail();
          context = '/v2/' + path + '|' + pack(new Uint8Array(e.data));
          client.readyState = 1;
          if(path==='frames')cloudFrames=client;
          if(!closing)client.onopen?.();
          return;
        }
        const data=e.data;
        const b = await crypt('down|' + context, rx++, data, 'decrypt');
        if(client.readyState!==1||retired)return;
        if(path==='control'){
          const m=JSON.parse(text.decode(b));
          if(closing){
            if(m.type==='busy'||m.type==='revoked'||m.stopped||m.note==='stopped'||m.mediaProtected)
              client.onmessage?.({data:text.decode(b),routeGeneration:client.routeGeneration});
            return;
          }
          if(m.type==='released'&&m.left)waitingLeave=null;
          if(m.type==='direct-answer'){direct?.answer(m);return}
          if(m.directControl===false&&direct){direct.close('disabled');direct=null}
          if(m.directControl&&csrf&&!direct){
            direct=negotiate(client,csrf,()=>{
              retired=true;ws.close();
              if(waitingLeave)direct.command(waitingLeave);
            },fail);
          }
        }
        if (client.readyState === 1)
          client.onmessage?.({data:path==='frames'?b:text.decode(b),routeGeneration:client.routeGeneration});
      })
      .catch(fail)
      .finally(()=>{if(path==='control')controlWork--});
  };
  return client;
}
