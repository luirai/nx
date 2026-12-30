import { quota, readHosts, redeem } from './invite.mjs';
import { createServer } from 'node:http';
import { existsSync, readFileSync, watchFile } from 'node:fs';
import { randomBytes, createHash, createHmac, timingSafeEqual } from 'node:crypto';
import { isIP } from 'node:net';
import { dirname, join } from 'node:path';
import { WebSocketServer } from 'ws';

const packagedRoutes = new URL('./routes.json', import.meta.url);
const contract = JSON.parse(readFileSync(process.env.NX_ROUTES ||
  (existsSync(packagedRoutes) ? packagedRoutes : new URL('../../contracts/routes.json', import.meta.url)), 'utf8'));
const httpRoutes = new Map(contract.http.filter(r => r.carriers.includes('relay')).map(r => [r.path, r]));
const notificationRead = path => path === 'v2/notifications/query' || path === 'v2/notifications/resolve';
const wsRoutes = new Set(contract.ws.filter(r => r.carriers.includes('relay')).map(r => r.path));
if (contract.schema !== 1 || httpRoutes.size !== contract.http.length || wsRoutes.size !== contract.ws.length)
  throw Error('invalid routes');

const {
  NX_ORIGIN: origin,
  NX_HOSTS = 'hosts.json',
  NX_PUBLIC = 'public',
  NX_PORT = 18767,
  NX_BIND = '127.0.0.1',
} = process.env;
if (new URL(origin).origin !== origin || !origin.startsWith('https://')) throw Error('Invalid origin');
const installAssets = ['manifest.webmanifest', 'nx-icon-32.png', 'nx-icon-180.png', 'nx-icon-192.png', 'nx-icon-512.png'];
const assetTypes = {js: 'text/javascript', css: 'text/css', png: 'image/png', webmanifest: 'application/manifest+json'};
const assetType = name => assetTypes[name.split('.').at(-1)] ?? 'text/html';
function loadAssets(folder, reviewed, pin) {
  const assets = new Map(
    [
      'index.html',
      'app.js',
      'relay.js',
      'tokens.css',
      'control.js',
      'keyboard.js',
      'icons.js',
      'shortcuts.js',
      'files.js',
      'notifications.js',
      'vendor.js',
      'window.js',
      'media.js',
      'rtc.js',
      'viewport.js',
      'surface.js',
      'ambience-night.js',
      'hand-rig.js',
      'mobile.css',
      ...installAssets,
    ].map((n) => {
      try { return [n, readFileSync(join(folder,n))]; }
      catch { return [n, Buffer.alloc(0)]; }
    }),
  );
  if (!reviewed) {
    for (const name of ['ambience-night.js', 'media.js', 'icons.js', 'shortcuts.js', 'files.js', 'vendor.js', ...installAssets]) {
      if (!existsSync(join(folder, name))) assets.delete(name);
    }
  }
  // Match the reviewed source pin in tools/build_assets/remote_assets.py, before
  // generating versioned URLs or SRI from the local copy.
  const source = createHash('sha256');
  for (const name of [...assets.keys()].sort()) {
    const data = assets.get(name);
    const bytes = name.endsWith('.png') ? data : data.toString('latin1').replaceAll('\r\n', '\n');
    source.update(name + '\0').update(bytes, 'latin1').update('\0');
  }
  const complete = reviewed ? source.digest('hex') === 'bb4d0fc1a14ef1925af0d596b75fbf6372e3db077a6250b52a99ea4acf125f2e' : source.digest('hex') === pin;
  // One digest per asset generation. The page asks for `?v=` and gets its own
  // build injected here, so a phone cannot keep executing stale modules.
  const version = createHash('sha256')
    .update(Buffer.concat([...assets.keys()].sort().map((n) => assets.get(n))))
    .digest('hex')
    .slice(0, 12);
  for (const [name, body] of assets) {
    if (name.endsWith('.png')) continue;
    const text = body.toString('latin1').replaceAll('__NXV__', version);
    assets.set(name, Buffer.from(text, 'latin1'));
  }
  // Match the desktop route. Hash the exact bytes after version injection.
  let index = assets.get('index.html').toString('utf8');
  for (const name of ['app.js', 'tokens.css', 'mobile.css']) {
    const hash = createHash('sha256').update(assets.get(name)).digest('base64');
    index = index.replaceAll('__SRI_' + name + '__', hash);
    index = index.replace('"./' + name + '?', '"/assets/' + version + '/' + name + '?');
  }
  assets.set('index.html', Buffer.from(index));
  return { assets, complete, version, index };
}
const { assets, complete, version, index } = loadAssets(NX_PUBLIC, true);
let previous;
try {
  const folder = dirname(NX_PUBLIC);
  const pin = readFileSync(join(folder,'previous-source.sha256'),'utf8').trim();
  if (/^[a-f0-9]{64}$/.test(pin)) previous = loadAssets(join(folder,'previous-public'),false,pin);
} catch { /* the first release has no preceding generation */ }
function generationFor(build) {
  if (complete && build === version) return assets;
  if (previous?.complete && previous.version === build) return previous.assets;
}
const issued = new Map();
const sessionTag = (id,p,cookie) => createHash('sha256').update(id+p+cookie).digest('hex');
const hosts = new Map(),
  attachments = new Map(),
  rates = new Map(),
  peers = new Set();
const pending = new Set(), priority = new Set();
const incoming = new Set();
const frameRate = quota('FRAME_RATE', 30, 240);
const frameBurst = quota('FRAME_BURST', 60, 480);
const pools = {
  vip: {rates:new Map(), sockets:new Set(), capacity:64, online:16, httpLimit:128, videoLimit:4, controlLimit:32, perHost:4, videos:0, controls:0, requests:0},
  guest: {
    rates:new Map(), sockets:new Set(), capacity:96,
    online:quota('ONLINE', 8, 16), httpLimit:16, videoLimit:quota('VIDEOS', 2, 16),
    controlLimit:quota('CONTROLS', 16, 32), perHost:quota('HOST_CONTROLS', 2, 4),
    hostVideos:quota('HOST_VIDEOS', 1, 1), videos:0, controls:0, requests:0,
  },
};
const random = (n) => randomBytes(n).toString('base64url');
function check(ok) {
  if (!ok) throw Error('invalid');
}
function bytes(s, n) {
  check(typeof s === 'string');
  const b = Buffer.from(s, 'base64url');
  check(b.toString('base64url') === s && (!n || b.length === n));
  return b;
}
let allowed = readHosts();
const hostHash = row => typeof row === 'string' ? row : row?.hash;
function applyRegistry(next) {
  for (const [id, h] of hosts) {
    if (hostHash(next[id]) !== hostHash(allowed[id]) || pools[next[id]?.tier ?? 'vip'] !== h.pool) {
      hosts.delete(id);
      terminate(h.ws, 'registry');
    }
  }
  allowed = next;
}
function reload() {
  try { applyRegistry(readHosts()); } catch { /* keep last valid registry */ }
}
process.on('SIGHUP', reload);
watchFile(NX_HOSTS, {persistent:false, interval:500}, reload);
const revokedSlots = new Map();
class RateLimit extends Error {}
function rate(key, limit, burst = limit, table = rates) {
  const now = Date.now();
  let r = table.get(key);
  if (!r) {
    if (table.size >= 4096) throw new RateLimit();
    r = { time: now, left: burst };
    table.set(key, r);
  }
  r.left = Math.min(burst, r.left + ((now - r.time) * limit) / 1000);
  r.time = now;
  if (r.left < 1) throw new RateLimit();
  r.left--;
}
const slotEntry = /^\/h\/[\w-]{22}\/[\w-]{22}\/$/;
function source(req) {
  const h = req.headers;
  for (const key of ['host', 'origin', 'cookie', 'x-nx-client-ip', 'sec-fetch-site', 'x-nx-box'])
    check((req.headersDistinct[key]?.length || 0) <= 1);
  check(h.host === new URL(origin).host);
  const peer = req.socket.remoteAddress;
  const trusted = ['127.0.0.1', '::1', '::ffff:127.0.0.1'].includes(peer);
  const ip = trusted && h['x-nx-client-ip'] || peer;
  check(isIP(ip));
  let key = ip;
  if (isIP(ip) === 6) {
    const [left, right] = new URL('http://[' + ip + ']/').hostname.slice(1, -1).split('::');
    const a = left ? left.split(':') : [],
      b = right ? right.split(':') : [];
    key = [...a, ...Array(8 - a.length - b.length).fill('0'), ...b].slice(0, 4).join(':');
  }
  return key;
}
function charge(key, table) {
  rate('all', 300, 300, table);
  rate('ip' + key, 60, 60, table);
}
function verify(req, upgrade = false) {
  const h = req.headers, key = source(req);

  if (upgrade && ['/_relay/host', '/_relay/frames'].includes(req.url)) {
    check(
      !('origin' in h) &&
        !('cookie' in h) &&
        h['sec-websocket-protocol'] === 'nx.relay.v1',
    );

    // Even when anonymous quotas are exhausted, allow a bounded proof
    // attempt. Only verified VIP credentials can leave the priority queue.
    let queue = pending;
    try {
      if (pending.size >= 16) throw new RateLimit();
      charge(key, rates);
      if (req.url.endsWith('host')) rate('login' + key, 5 / 60, 5);
    } catch (error) {
      if (!(error instanceof RateLimit)) throw error;
      queue = priority;
    }
    return { internal:true, key, queue };
  }
  // A host id alone must not grant access to a reserved bucket.
  const route = /^\/h\/([\w-]{22})\/([\w-]{22})\//.exec(req.url);
  const target = route && hosts.get(route[1]);
  const table = target?.slots.get(route[2]) > Date.now() ? target.pool.rates : rates;
  charge(key, table);
  check(['none', 'same-origin'].includes(h['sec-fetch-site'] ?? 'none'));
  check(h.origin === origin || (!upgrade && req.method === 'GET' && h.origin === undefined));
  const [url, query, extra] = req.url.split('?');
  if (!upgrade && req.method === 'GET' && req.url === '/manifest.webmanifest')
    return { manifestEntry: '/' };
  if (!upgrade && req.method === 'GET' &&
      (url === '/' || (h['sec-fetch-dest'] === 'document' &&
        /^\/(?!(?:_relay|assets)(?:\/|$))[\w/-]+$/.test(url) && !/^\/h\/[\w-]{22}\/[\w-]{22}\//.test(url))))
    return { landing: true };
  // A version query belongs to static page assets only: never to the API, and
  // never with a second '?' that would make the two sides read different paths.
  // The standalone retry form submits an empty query at the document URL.
  const retry = !upgrade && req.method === 'GET' && query === '' && extra === undefined && slotEntry.test(url);
  const asset = retry ? undefined : query;
  if (asset !== undefined) {
    if (extra !== undefined || !/^v=[\w.-]{1,32}$/.test(asset)) throw Error('invalid');
    if (!/^\/h\/[\w-]{22}\/[\w-]{22}\/[\w.-]+$/.test(url) || url.endsWith('/v2') ||
        url.includes('/v2/')) throw Error('invalid');
  }
  const m = /^\/h\/([\w-]{22})\/([\w-]{22})\/(.*)$/.exec(url);
  check(m);
  const [, id, p, path] = m;
  bytes(id, 16);
  bytes(p, 16);
  if (!upgrade && req.method === 'GET' && path === 'manifest.webmanifest') {
    check(query === undefined);
    return { manifestEntry: `/h/${id}/${p}/` };
  }
  const hst = hosts.get(id);
  check(!/[?#%]/.test(path) && !path.includes('..') && !path.includes('//'));
  const revoked = revokedSlots.get(id + p) > Date.now();
  if (revoked && upgrade) throw Error('invalid');
  const replacement = h['x-nx-replacement-slot'];
  let authorization = revoked ? 'revoked' : null;
  if (!revoked && !(hst?.slots.get(p) > Date.now())) {
    if (!upgrade && path==='v2/session' && req.method==='GET' && !replacement) {
      authorization=hst?'host_reconnecting':'host_offline';
    } else if (upgrade && wsRoutes.has(path)) {
      authorization = hst ? 'host_reconnecting' : 'host_offline';
    } else {
      if (req.method !== 'GET' || path !== 'v2/session' ||
          !(hst?.slots.get(replacement) > Date.now())) return null;
      authorization = 'expired';
    }
  }
  const name = '__Host-nx_' + id;
  const cookies = (h.cookie || '')
    .split(';')
    .map((x) => x.trim())
    .filter((x) => x.startsWith(name + '='));
  check(cookies.length <= 1);
  const value = cookies[0]?.slice(name.length + 1) || '';
  const dot = value.indexOf('.');
  const cookie = dot === -1 ? value : value.slice(0, dot) === p ? value.slice(dot + 1) : '';
  if (cookie) bytes(cookie, 71);
  if (authorization?.startsWith('host_') &&
      !(issued.get(sessionTag(id,p,cookie))>Date.now())) return null;
  if (upgrade && authorization && !cookie) return null;
  if (path === 'v2/pair') rate('pair' + key, 4, 8, table);
  if (upgrade || path.startsWith('v2/')) rate('host' + id, 12, 24, table);
  return { hst, p, path, cookie, name, asset, authorization };
}
function sessionCookie(name, value, maxAge) {
  return name + '=' + value + '; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=' + maxAge;
}
const offline = '暂时无法连接，请检查电脑上的远程连接。';
function scriptPolicy(body) {
  const script = /<script id="nx-bootstrap">([\s\S]*?)<\/script>/.exec(String(body))?.[1];
  return script ? "script-src 'self' 'sha256-" +
    createHash('sha256').update(script.replaceAll('\r\n','\n')).digest('base64') + "'; " : '';
}
function startup(state) {
  const shell = complete && index.split('<!-- nx-startup -->')[1]?.split('<!-- /nx-startup -->')[0];
  if (shell) return index.split('<body>')[0].replace('./manifest.webmanifest', '/manifest.webmanifest') + '<body>' +
    shell.replace('data-state="boot"', 'data-state="' + state + '"') + '</body></html>';
  return `<!doctype html><html lang="zh-CN"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<title>nx · 页面加载失败</title>
<style>
body{--bg:#fff;--ink:#111214;--hint:#53565c;margin:0;background:var(--bg);color:var(--ink);
  font:550 16px/1.5 system-ui,sans-serif;text-align:center}
@media(prefers-color-scheme:dark){body{--bg:#111214;--ink:#fff;--hint:#c7c9cd}}
main{box-sizing:border-box;min-height:100vh;min-height:100dvh;display:flex;flex-direction:column;
  align-items:center;justify-content:center;padding:20px;
  padding:calc(20px + env(safe-area-inset-top)) calc(20px + env(safe-area-inset-right))
          calc(20px + env(safe-area-inset-bottom)) calc(20px + env(safe-area-inset-left))}
h1{font-size:25px;font-weight:750;line-height:1.3;margin:16px 0 8px}
p{margin:0;color:var(--hint)}
form{margin:32px 0 0;width:100%;max-width:260px}
button{min-height:52px;width:100%;padding:10px 20px;border:0;border-radius:999px;
  background:var(--ink);color:var(--bg);font:700 17px/1.4 system-ui,sans-serif;cursor:pointer}
button:active{opacity:.75}
@media(max-height:380px){svg{height:56px}h1{margin-top:4px}form{margin-top:18px}}
</style>
<main id="startup">
<svg width="80" height="80" viewBox="0 0 32 32" fill="none" aria-hidden="true">
  <path stroke="currentColor" stroke-width="2.8" stroke-linecap="round" stroke-linejoin="round"
    d="M6.5 22V14.2a4.8 4.8 0 0 1 9.6 0V22M20 13.6l6.4 6.4m0-6.4L20 20"/>
</svg>
<h1>页面加载失败</h1><p>请检查网络后重新加载</p>
<form method="get"><button type="submit">重新加载</button></form>
</main></html>`;
}
const immutable = { 'Cache-Control':'public, max-age=31536000, immutable' };
function reply(res, status = 503, data = offline, type = 'text/plain', extra = {}) {
  if (res.destroyed || res.writableEnded) return;
  res.writeHead(status, {
    'Content-Type': type === 'image/png' ? type : type + '; charset=utf-8',
    ...(extra['Cache-Control'] ? {} : {
      'Cache-Control': 'no-store, no-cache, must-revalidate', Pragma: 'no-cache', Expires: '0',
    }),
    'Referrer-Policy': 'no-referrer',
    'Permissions-Policy': 'microphone=()',
    'Accept-CH': 'Sec-CH-UA, Sec-CH-UA-Model',
    'X-Content-Type-Options': 'nosniff',
    'X-NX': '2',
    'Content-Security-Policy':
      "default-src 'self'; " + (type === 'text/html' ? scriptPolicy(data) : '') + "style-src 'self' 'unsafe-inline'; connect-src 'self' " +
      origin.replace('https:', 'wss:') +
      "; object-src 'none'; worker-src 'none'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'",
    ...extra,
  });
  res.end(data);
}

// One full media unit plus framing. The separate control socket keeps its own budget.
const mediaQueueBytes = 1536 * 1024 + 4096;
// Process-local only. No user-supplied strings or identifiers in diagnostics.
const events = [], counts = new Map();
function observe(ws, action, reason, code, now = Date.now()) {
  const role = ws.role;
  const key = [role, action, reason].join('.');
  counts.set(key, Math.min(Number.MAX_SAFE_INTEGER, (counts.get(key) || 0) + 1));
  while (events.length && (events.length >= 8192 || now - events[0].at > 86400000)) events.shift();
  events.push({ at:now, mono:performance.now(), correlation:ws.correlation, role, action, reason, code, lifetime:Math.max(0, now - ws.started),
    rtt:ws.rtt, delay:Math.max(0, now - ws.alive - 10000) });
}
function terminate(ws, reason) {
  if (ws.terminating) return;
  ws.terminating = true;
  observe(ws, 'terminate', reason);
  ws.terminate();
}
function send(ws, body, media = false) {
  if (ws.readyState !== 1) {
    terminate(ws, 'not_open');
    return;
  }
  if (ws.bufferedAmount + body.length + 10 > (media ? mediaQueueBytes : 262144 + 10)) {
    terminate(ws, 'backpressure');
    return;
  }
  const timer = setTimeout(() => terminate(ws, 'send_timeout'), 10000);
  ws.send(body, { binary: true }, (e) => {
    clearTimeout(timer);
    if (e) terminate(ws, 'write');
  });
}
const record = (ws, ...a) => send(ws, Buffer.from(JSON.stringify(a)));
function finish(s, notify = true, reason) {
  if (!s.hst.streams.delete(s.id)) return;
  clearTimeout(s.timer);
  observe(s.phone || s.hst.ws, 'finish', reason || (notify ? 'peer' : 'desktop'));
  if (s.res) {
    s.hst.pool.requests--;
    s.hst.http--;
    reply(s.res);
  } else {
    if (s.token) {
      attachments.delete(s.token);
      s.hst.pool.videos--;
      if(s.hst.delivery?.streamRev===s.id)s.hst.delivery=null;
      if (s.frame) terminate(s.frame, 'frame_end');
    } else s.hst.pool.controls--;
    s.phone.close(1013, reason);
  }
  if (notify && s.hst.ws.readyState === 1) record(s.hst.ws, 'close', s.id);
}
function stream(info, values, timeout) {
  const { hst } = info;
  check(hst.ws.readyState === 1 && hst.seq < 0xffffffff);
  const s = { ...info, ...values, id: ++hst.seq };
  hst.streams.set(s.id, s);
  s.timer = setTimeout(() => finish(s, true, 'open_timeout'), timeout);
  return s;
}
const failures = new Map();
const windowMs = 600000;
async function redeemRequest(req, res) {
  const key = source(req);
  check(!('origin' in req.headers) && !('cookie' in req.headers));
  let n = 0, body = '';
  for await (const chunk of req) {
    n += chunk.length;
    if (n > 256) break;
    body += chunk.toString('latin1');
  }
  // Check and charge synchronously after body collection, including concurrent attempts.
  const now = Date.now();
  const attempts = (failures.get(key) || []).filter(t => now - t < windowMs);
  if (attempts.length >= 5 || (!failures.has(key) && failures.size >= 4096))
    return reply(res, 429, '', 'text/plain', {'Retry-After':'600'});
  let data;
  if (n <= 256 && /^application\/json(?:;|$)/i.test(req.headers['content-type'] || '')) {
    try { data = JSON.parse(body); } catch { /* invalid */ }
  }
  let result;
  try { result = data && Object.keys(data).length === 1 && redeem(data.code); }
  catch { return reply(res, 503, ''); }
  if (!result) {
    failures.set(key, [...attempts, now]);
    return reply(res, 403, '');
  }
  applyRegistry(result.hosts);
  reply(res, 200, JSON.stringify(result.credential), 'application/json');
}
async function request(req, res) {
  res.setTimeout(15000, () => res.destroy());
  try {
    if (req.url === '/v2/invite/redeem' && req.method === 'POST') return await redeemRequest(req, res);
    if (req.url === '/healthz' && req.method === 'GET') return complete ? reply(res, 200, 'ok') : reply(res, 503, 'invalid assets');
    const published = /^\/assets\/([a-f0-9]{12})\/([\w.-]+)(?:\?v=([a-f0-9]{12}))?$/.exec(req.url);
    if (req.method === 'GET' && published && published[2] !== 'index.html' && assets.has(published[2])) {
      const [, generation, file, query] = published;
      const files = generationFor(generation);
      if (!files) return reply(res, complete ? 409 : 503, '');
      if (query && query !== generation) return reply(res, 409, '');
      if (file === 'manifest.webmanifest' && generation === version) return reply(res, 404, '');
      if (!files.has(file)) return reply(res, 404, '');
      return reply(res, 200, files.get(file), assetType(file), immutable);
    }
    const info = verify(req);
    if (info?.manifestEntry) {
      const type = assetType('manifest.webmanifest');
      if (!complete) return reply(res, 503, '', type);
      return reply(res, 200, assets.get('manifest.webmanifest').toString('utf8')
        .replaceAll('__NX_ENTRY__', info.manifestEntry), type);
    }
    if (info?.landing) return reply(res, 200, startup(complete ? 'missing' : 'assets'), 'text/html');
    if (!info) return req.method === 'GET' && slotEntry.test(req.url.replace(/\?$/, ''))
      ? reply(res, 503, complete ? assets.get('index.html') : startup('assets'), 'text/html') : reply(res);
    const { hst, p, path, cookie } = info;
    const file = path || 'index.html';
    if (assets.has(file) && req.method === 'GET') {
      if (!complete) return reply(res, 503, file === 'index.html' ? startup('assets') : '', 'text/html');
      const files = file === 'index.html' && info.asset === undefined ? assets : generationFor(info.asset?.slice(2));
      if (!files) return reply(res, 409, '');
      return reply(
        res,
        200,
        files.get(file),
        assetType(file),
      );
    }
    if(info.authorization?.startsWith('host_')){
      observe(hst?.ws??{role:'http',started:Date.now(),alive:Date.now(),correlation:random(8)},'503',info.authorization);
      return reply(res,503,'','text/plain',{'X-NX-Status':info.authorization});
    }
    if (info.authorization) {
      const headers = { 'X-NX-Authorization': info.authorization };
      const box = req.headers['x-nx-box'];
      if (path === 'v2/session' && req.method === 'GET' && cookie && box && bytes(box).length >= 40)
        headers['Set-Cookie'] = sessionCookie(info.name, '', 0);
      return reply(res, 403, '', 'text/plain', headers);
    }
    const post = req.method === 'POST';
    const route = httpRoutes.get(path);
    check(route && route.method === req.method && (!notificationRead(path) || cookie));
    let box = req.headers['x-nx-box'];
    if (post) {
      const limit = route.maxRelayHttpBytes;
      if (Number(req.headers['content-length']) > limit) return reply(res, 413, '');
      check(req.headers['content-type'] === 'application/octet-stream');
      let n = 0;
      const chunks = [];
      for await (const chunk of req) {
        n += chunk.length;
        if (n > limit) return reply(res, 413, '');
        chunks.push(chunk);
      }
      box = Buffer.concat(chunks).toString('base64url');
    }
    const size = bytes(box).length;
    if (size > route.maxRelayEnvelopeBytes) return reply(res, 413, '');
    check(size >= 40);
    if (hst.http >= 8 || hst.pool.requests >= hst.pool.httpLimit) {
      observe(hst.ws,'503','busy');
      return reply(res,503,'','text/plain',{'X-NX-Status':'busy'});
    }
    // Return a retryable response for a busy upload route before a large record
    // can exhaust the shared host socket and disconnect every control session.
    if (path === 'v2/files/upload' && hst.ws.bufferedAmount > 192 * 1024) return reply(res);
    const s = stream(info, { res }, 12000);
    hst.http++;
    hst.pool.requests++;
    res.once('close', () => finish(s));
    // Keep the existing record shape. Forward only display markers, not a full UA.
    const agent = (req.headers['user-agent'] || '') + ' ' + (req.headers['sec-ch-ua'] || '');
    const labels = agent.match(/ipad|iphone|macintosh|mobile\/|mac os|harmony|arkweb|huaweibrowser|huawei browser|huawei|android|windows|micromessenger|wechat|edg(?:e|a|ios)?\/|microsoft edge|firefox|fxios|chrome|crios|chromium|safari/gi) || [];
    const hints = [...new Set(labels.map(s => s.toLowerCase()))].join(' ');
    const model = (req.headers['sec-ch-ua-model'] || '').slice(0, 64);
    record(hst.ws, 'http', s.id, p, path, cookie, box, hints + '\n' + model);
  } catch (error) {
    if (error instanceof RateLimit) return reply(res, 429, offline, 'text/plain', { 'Retry-After': '1' });
    reply(res, 403, '');
  }
}
function issueTurn() {
  const host = new URL(origin).hostname;
  let secret = process.env.NX_TURN_SECRET;
  if (!secret) {
    try { secret = readFileSync('/etc/turnserver/secret', 'utf8').trim(); }
    catch { return []; }
  }
  if (!secret) return [];
  const username = Math.floor(Date.now()/1000) + 600 + ':' + random(16);
  const credential = createHmac('sha1', secret).update(username).digest('base64');
  const urls = ['turn:'+host+':3478?transport=udp', 'turn:'+host+':3478?transport=tcp'];
  if (process.env.NX_TURN_TLS === '1') urls.push('turns:'+host+':5349?transport=tcp');
  return [{urls, username, credential}];
}

function hostMessage(h, b) {
  const [op, id, value, data, cookie] = JSON.parse(b);
  check(hosts.get(h.id)===h);
  if(op==='echo' && h.echo){
    bytes(id,16);
    h.ws.emit('verifiedHeartbeat');
    record(h.ws,'echoed',id);
    return;
  }
  if (op === 'turn') {
    try {
      bytes(id, 16);
      rate('turn:'+h.id, 12/60, 6, h.pool.rates);
      check(h.slots.get(value) > Date.now() && Number.isInteger(data) &&
            Math.abs(data-Date.now()/1000)<30 && !h.nonces.has(id));
      for (const [nonce,until] of h.nonces) if (until<Date.now()) h.nonces.delete(nonce);
      h.nonces.set(id, Date.now()+61000);
      record(h.ws, 'turn', id, [issueTurn(), issueTurn()]);
    } catch { record(h.ws, 'turn', id, [[], []]); }
    return;
  }
  if (op === 'bind') {
    bytes(id, 16);
    check(
      Number.isInteger(value) && value > 0 && value <= 28800 && (h.slots.has(id) || h.slots.size < 10),
    );
    revokedSlots.delete(h.id + id);
    h.slots.set(id, Date.now() + value * 1000);
    record(h.ws, 'bound', id);
    return;
  }
  if (op === 'unbind') {
    if (h.slots.has(id)) {
      // Preserve the distinction from an offline desktop after the host closes.
      if (revokedSlots.size >= 1024) revokedSlots.delete(revokedSlots.keys().next().value);
      revokedSlots.set(h.id + id, Date.now() + 86400000);
    }
    unbind(h, id);
    return;
  }
  const s = h.streams.get(id);
  if (!s) return;
  if (op === 'close') return finish(s, false);
  if (s.res) {
    check(
      op === 'result' &&
        contract.relay.allowedResultStatus.includes(value) &&
        (!notificationRead(s.path) || httpRoutes.get(s.path).allowedStatus.includes(value)) &&
        bytes(data).length <= contract.relay.maxResponseCiphertextBytes,
    );
    const headers = {};
    if (cookie === '' && s.path === 'v2/session' && value === 403) {
      headers['Set-Cookie'] = sessionCookie(s.name, '', 0);
    } else if (cookie || cookie === '') {
      check(s.path === 'v2/pair' && value === 200);
      bytes(cookie, 71);
      if(issued.size>=1024)issued.delete(issued.keys().next().value);
      issued.set(sessionTag(h.id,s.p,cookie),Date.now()+34560000000);
      headers['Set-Cookie'] = sessionCookie(s.name, s.p + '.' + cookie, 34560000);
    }
    reply(s.res, value, bytes(data), 'application/octet-stream', headers);
    finish(s, false);
  } else {
    check(!s.token && op === 'data');
    forward(s, bytes(value));
  }
}
function unbind(h, p) {
  h.slots.delete(p);
  for (const s of h.streams.values()) if (s.p === p) finish(s);
}
function forward(s, b) {
  if (!s.ready) {
    check(b.length === 16);
    clearTimeout(s.timer);
    s.ready = true;
    // A desktop-issued control context also authenticates sessions paired
    // before this relay process was started.
    if(!s.token && s.cookie){
      if(issued.size>=1024)issued.delete(issued.keys().next().value);
      issued.set(sessionTag(s.hst.id,s.p,s.cookie),Date.now()+34560000000);
    }
  } else check(b.length <= (s.token ? 262144 : 32768));
  send(s.phone, b, Boolean(s.token));
}
function authenticate(ws, req, {key, queue}) {
  // Desktop identity arrives in the first binary message. Never let
  // silent handshakes pin every slot until their timeout.
  if (queue === priority && queue.size >= 4) {
    const oldest = queue.values().next().value;
    queue.delete(oldest);
    terminate(oldest, 'auth_capacity');
  }
  queue.add(ws);
  const timer = setTimeout(() => terminate(ws, 'auth_timeout'), 3000);
  let active = true;
  function done() {
    if (active) {
      clearTimeout(timer);
      queue.delete(ws);
      active = false;
    }
  }
  ws.once('close', done);
  ws.once('message', async (b, binary) => {
    done();
    if (ws.readyState !== 1) return;
    try {
      check(binary && b.length < 256);
      const [op, id, secret, capability] = JSON.parse(b);
      if (req.url === '/_relay/frames') {
        const s = attachments.get(id);
        check(op === 'attach' && s && s.hst.streams.has(s.id));
        check(queue !== priority || s.hst.pool === pools.vip);
        charge(key, s.hst.pool.rates);
        reserve(req.socket, s.hst.pool);
        attachments.delete(id);
        s.frame = ws;
        ws.on('message', (b, bin) => {
          try {
            check(bin && s.hst.streams.has(s.id));
            // Context is not a frame. Keep the budget across stream reopens.
            if (s.ready && s.hst.pool === pools.guest)
              rate('down:' + s.hst.id, frameRate, frameBurst, pools.guest.rates);
            forward(s, b);
          } catch (error) {
            finish(s, true, error instanceof RateLimit ? 'rate_down' : 'frame_invalid');
          }
        });
        ws.once('close', () => finish(s, true, 'frame_closed'));
        return;
      }
      check(op === 'auth');
      bytes(id, 16);
      const hash = createHash('sha256').update(bytes(secret, 32)).digest();
      const sum = hostHash(allowed[id]);
      check(timingSafeEqual(hash, sum ? bytes(sum) : Buffer.alloc(32)) && sum);
      const pool = pools[allowed[id].tier ?? 'vip'];
      check(queue !== priority || pool === pools.vip);
      charge(key, pool.rates);
      const bucket = queue === pending && rates.get('login' + key);
      if (bucket) bucket.left = Math.min(5, bucket.left + 1);
      reserve(req.socket, pool);
      const old=hosts.get(id);
      if(old){
        const nonce=randomBytes(16);
        const live=await new Promise(resolve=>{
          const pong=data=>{if(data.equals(nonce))finish(true)};
          const verified=()=>finish(true);
          const timer=setTimeout(()=>finish(false),2500);
          old.ws.once('verifiedHeartbeat',verified);
          function finish(value){clearTimeout(timer);old.ws.off('pong',pong);old.ws.off('verifiedHeartbeat',verified);resolve(value)}
          old.ws.on('pong',pong);
          old.ws.ping(nonce);
        });
        if(ws.readyState!==1)return;
        if(live||hosts.has(id)&&hosts.get(id)!==old)return ws.close(1013);
        if(hosts.get(id)===old){hosts.delete(id);terminate(old.ws,'superseded')}
      }
      if (hostHash(allowed[id]) !== sum || pools[allowed[id].tier ?? 'vip'] !== pool) return ws.close(1008);
      if ([...hosts.values()].filter(h => h.pool === pool).length >= pool.online) return ws.close(1013);
      const h = { ws, id, pool, nonces: new Map(), slots: new Map(), streams: new Map(), seq: 0, http: 0 };
      hosts.set(id, h);
      ws.on('message', (b, bin) => {
        try {
          check(bin);
          hostMessage(h, b);
        } catch {
          terminate(ws, 'host_invalid');
        }
      });
      ws.once('close', () => {
        if (hosts.get(id) === h) hosts.delete(id);
        for (const s of h.streams.values()) finish(s, false, 'host_reconnecting');
      });
      record(ws, 'ready', random(16));
      if(capability==='echo-v1'){h.echo=true;record(ws,'echo-v1')}
    } catch {
      ws.close(1008);
    }
  });
}
function mobile(ws, info) {
  const { hst, p, path, cookie, authorization } = info;
  if (authorization || hst.ws.readyState !== 1)
    return ws.close(1013, authorization || 'host_reconnecting');
  const frames = path === 'v2/frames';
  const same = [...hst.streams.values()].filter((s) => s.p === p && s.phone);
  check(cookie);
  if (frames) {
    const owner=sessionTag(hst.id,p,cookie);
    if (hst.delivery && hst.delivery.owner!==owner) return ws.close(4009,'busy');
    if (!same.some(s=>!s.token&&s.ready&&s.cookie===cookie)) return ws.close(1013,'control_unavailable');
    if(hst.delivery)finish(hst.delivery.stream,true,'replaced');
    if(hst.pool.hostVideos === 0 || hst.pool.videos >= hst.pool.videoLimit)return ws.close(4009,'busy');
  } else if (same.filter((s) => s.path === path).length >= 2 || hst.pool.controls >= hst.pool.controlLimit ||
      [...hst.streams.values()].filter((s) => s.phone && !s.token).length >= hst.pool.perHost) {
    return ws.close(4009, 'busy');
  }
  const token = frames ? random(32) : null;
  const s = stream(info, { phone: ws, token }, frames ? 15000 : 5000);
  if (frames) {
    hst.pool.videos++;
    hst.delivery={owner:sessionTag(hst.id,p,cookie),streamRev:s.id,stream:s};
    attachments.set(token, s);
  } else hst.pool.controls++;
  ws.once('close', () => finish(s));
  ws.on('message', (b, bin) => {
    try {
      check(bin && s.ready && hst.streams.has(s.id));
      // Painted receipts, wheel input and viewport events share one stream.
      rate('control' + hst.id + ':' + s.id + ':' + p, frames ? 60 : 96, frames ? 120 : 144, hst.pool.rates);
      if (frames) send(s.frame, b);
      else record(hst.ws, 'data', s.id, b.toString('base64url'));
    } catch (error) {
      finish(s, true, error instanceof RateLimit ? (frames ? 'rate_frames' : 'rate_control') : 'protocol');
    }
  });
  record(hst.ws, 'open', s.id, p, path, cookie, token);
}
const server = createServer(
  { maxHeaderSize: 8192, headersTimeout: 5000, requestTimeout: 5000, connectionsCheckingInterval: 1000 },
  request,
);
// Bound raw TCP (including keep-alive and slow headers) separately from
// authenticated WebSockets. Leave headroom for closing sockets.
const incomingLimit = 160;
server.maxConnections = incomingLimit + pools.vip.capacity + pools.guest.capacity + 16;
server.on('connection', socket => {
  if (incoming.size >= incomingLimit) {
    const oldest = incoming.values().next().value;
    incoming.delete(oldest);
    oldest.destroy();
  }
  incoming.add(socket);
  socket.once('close', () => incoming.delete(socket));
});
function reserve(socket, pool) {
  check(pool.sockets.size < pool.capacity && incoming.delete(socket));
  pool.sockets.add(socket);
  socket.once('close', () => pool.sockets.delete(socket));
}
server.setTimeout(16000);
const sockets = [12288, 131072, 262144].map(
  (maxPayload) => new WebSocketServer({ noServer: true, perMessageDeflate: false, maxPayload }),
);
server.on('upgrade', (req, socket, head) => {
  try {
    const info = verify(req, true);
    check(info && (info.internal || wsRoutes.has(info.path)));
    sockets[info.internal ? (req.url.endsWith('host') ? 1 : 2) : 0].handleUpgrade(
      req,
      socket,
      head,
      (ws) => {
        peers.add(ws);
        ws.correlation=random(8);
        ws.role = info.internal ? (req.url.endsWith('host') ? 'host' : 'desktop_frames') :
          (info.path === 'v2/frames' ? 'frames' : 'control');
        ws.alive = ws.started = Date.now();
        ws.on('error', () => terminate(ws, 'socket'));
        ws.once('close', code => {
          peers.delete(ws);
          observe(ws, 'close', 'socket', code);
        });
        ws.on('pong', data => {
          const pending=ws.challenges;
          if(!pending)return;
          const index=pending.findIndex(probe=>data.equals(probe.nonce));
          if(index<0)return;
          const sent=pending[index].sent, now=Date.now();
          pending.splice(0,index+1);
          if(now-sent>=15000)return;
          ws.alive=now;
          ws.rtt=now-sent;
          ws.emit('verifiedHeartbeat');
        });
        try {
          if (info.internal) authenticate(ws, req, info);
          else {
            if (!info.authorization) reserve(socket, info.hst.pool);
            mobile(ws, info);
          }
        } catch {
          terminate(ws, 'upgrade');
        }
      },
    );
  } catch {
    socket.destroy();
  }
});
setInterval(() => {
  const now = Date.now();
  for (const [key, times] of failures) if (now - times.at(-1) >= windowMs) failures.delete(key);
  for (const table of [rates, pools.vip.rates, pools.guest.rates])
    for (const [key, r] of table) if (now - r.time > 60000) table.delete(key);
  for (const h of hosts.values()) for (const [p, end] of h.slots) if (now >= end) unbind(h, p);
  for (const ws of peers)
    if (now - ws.alive >= 15000) terminate(ws, 'heartbeat');
    else if (ws.readyState === 1) {
      const pending=ws.challenges??=[];
      while(pending.length && (pending.length>=16 || now-pending[0].sent>=15000))pending.shift();
      const nonce=randomBytes(16);
      pending.push({nonce,sent:now});
      ws.ping(nonce);
    }
  while (events.length && now - events[0].at > 86400000) events.shift();
}, 5000).unref();
server.listen(Number(NX_PORT), NX_BIND, () => {
  const { address, port } = server.address();
  console.log(`Node relay listening on ${address} port ${port}`);
});
