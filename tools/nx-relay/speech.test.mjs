import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { link, mkdir, mkdtemp, readFile, rename, rm, symlink, unlink, writeFile } from 'node:fs/promises';
import { request } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { test } from 'node:test';

const prefix = '/assets/speech/cn-022-v1/';
const partSize = 1024 * 1024;
const data = new Map([
  ['recognizer.js', Buffer.from('self.onmessage = () => {};\n')],
  ['recognizer-v2.js', Buffer.from('self.onmessage = () => postMessage(2);\n')],
  ['model.tar.gz', Buffer.concat([Buffer.alloc(partSize, 0xff), Buffer.from('\r\n__NXV__')])],
  ['LICENSE.txt', Buffer.from('Fixture license\n')],
]);
const digest = bytes => createHash('sha256').update(bytes).digest('hex');

async function fixture(t) {
  const root = await mkdtemp(join(tmpdir(), 'nx-speech-'));
  const dir = join(root, 'speech', 'cn-022-v1'), hosts = join(root, 'hosts.json');
  let child;
  t.after(async () => {
    if (child && child.exitCode === null && child.signalCode === null) {
      const exited = once(child, 'exit');
      child.kill();
      await exited;
    }
    await rm(root, { recursive: true, force: true });
  });
  await mkdir(dir, { recursive: true });
  await writeFile(hosts, '{}');

  // Run the HTTP dispatcher on loopback with synthetic file pins. No websocket
  // upgrades or production speech package are needed to exercise this route.
  let pinned = 0;
  const server = (await readFile(new URL('./server.mjs', import.meta.url), 'utf8'))
    .replace("import { WebSocketServer } from 'ws';", 'class WebSocketServer {}')
    .replace(/\['(recognizer(?:-v2)?\.js|model\.tar\.gz|LICENSE\.txt)', \{ size: [\d_]+, sha256: '[^']+'/g, (_, name) => {
      const bytes = data.get(name);
      pinned++;
      return "['" + name + "', { size: " + bytes.length + ", sha256: '" + digest(bytes) + "'";
    });
  assert.equal(pinned, data.size);
  child = spawn(process.execPath, ['--input-type=module', '-'], {
    cwd: root,
    windowsHide: true,
    env: { ...process.env, NX_HOSTS: hosts, NX_ORIGIN: 'https://fixture.invalid',
      NX_PORT: '0', NX_BIND: '127.0.0.1', NX_PUBLIC: join(root, 'public') },
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  const lines = createInterface({ input: child.stdout });
  child.stdin.end(server);
  const [line] = await Promise.race([
    once(lines, 'line'),
    once(child, 'exit').then(() => { throw Error('relay exited during startup'); }),
  ]);
  const port = Number(/port (\d+)/.exec(line)[1]);
  function get(path, { method = 'GET', headers = {}, abort = false } = {}) {
    return new Promise((resolve, reject) => {
      const req = request({ host: '127.0.0.1', port, path, method, agent: false,
        headers: { Host: 'fixture.invalid', Origin: 'https://fixture.invalid', ...headers } }, res => {
        const chunks = [];
        res.on('error', reject);
        res.on('data', chunk => {
          if (abort) {
            resolve(res.statusCode);
            res.destroy();
          } else chunks.push(chunk);
        });
        res.on('end', () => resolve({ code: res.statusCode, headers: res.headers, body: Buffer.concat(chunks) }));
      });
      req.on('error', reject);
      req.end();
    });
  }
  return { dir, get };
}

test('optional speech assets use exact URLs, isolated CSP and raw immutable bytes', { timeout: 15000 }, async t => {
  const { dir, get } = await fixture(t);
  const page = await get('/');
  assert.equal(page.code, 200);
  assert.match(page.headers['content-security-policy'], /worker-src 'self'/);
  assert.doesNotMatch(page.headers['content-security-policy'], /unsafe-eval|blob:/);
  const missing = await get(prefix + 'recognizer.js');
  assert.equal(missing.code, 503);
  assert.equal(missing.body.length, 0);
  assert.match(missing.headers['cache-control'], /no-store/);
  for (const [name, bytes] of data) await writeFile(join(dir, name), bytes);
  const replies = await Promise.all([...data.keys(), 'model.tar.gz'].map(name => get(prefix + name)));
  for (const [index, name] of [...data.keys(), 'model.tar.gz'].entries()) {
    const { code, headers, body } = replies[index];
    assert.equal(code, 200);
    assert.equal(digest(body), digest(data.get(name)));
    assert.equal(headers['content-length'], String(data.get(name).length));
    assert.equal(headers['content-encoding'], undefined);
    assert.equal(headers['cross-origin-resource-policy'], 'same-origin');
    assert.equal(headers['x-content-type-options'], 'nosniff');
    assert.match(headers['cache-control'], /immutable/);
    assert.equal(headers['set-cookie'], undefined);
    assert.equal(headers['access-control-allow-origin'], undefined);
    const policy = headers['content-security-policy'];
    if (name === 'recognizer.js' || name === 'recognizer-v2.js') {
      assert.match(headers['content-type'], /^text\/javascript/);
      assert.match(policy, /script-src 'wasm-unsafe-eval'; connect-src 'self'; worker-src 'none'/);
      assert.doesNotMatch(policy, /'unsafe-eval'|blob:/);
    } else {
      assert.doesNotMatch(policy, /unsafe-eval/);
      assert.match(headers['content-type'], name === 'LICENSE.txt' ? /^text\/plain/ : /^application\/octet-stream$/);
    }
  }
  for (const path of [prefix + '../hosts.json', prefix + '%2e%2e/LICENSE.txt', prefix + 'other',
    prefix + 'model.tar.gz?v=1', prefix + 'license.txt', '/assets/speech/other/recognizer.js']) {
    assert.equal((await get(path)).code, 404);
  }
  const worker = prefix + 'recognizer.js';
  assert.equal((await get(worker, { method: 'POST' })).code, 403);
  assert.equal((await get(worker, { headers: { Origin: 'https://other.invalid' } })).code, 403);
  assert.equal((await get(worker, { headers: { 'Sec-Fetch-Site': 'cross-site' } })).code, 403);
  assert.equal(await get(prefix + 'model.tar.gz', { abort: true }), 200);
  assert.equal((await get(worker)).code, 200);
});

test('numbered speech parts are exact slices of the pinned archive', { timeout: 15000 }, async t => {
  const { dir, get } = await fixture(t);
  const name = 'model.tar.gz', model = data.get(name);
  const part = index => get(prefix + 'model-part-' + index);
  // A valid first MiB cannot be served from an incomplete or corrupted archive.
  const damaged = Buffer.from(model);
  damaged[partSize] ^= 1;
  await writeFile(join(dir, name), damaged);
  assert.equal((await part(0)).code, 503);
  await writeFile(join(dir, name), model);
  const pieces = await Promise.all([part(0), part(1)]);
  for (const [index, { code, body, headers }] of pieces.entries()) {
    const expected = model.subarray(index * partSize, (index + 1) * partSize);
    assert.equal(code, 200);
    assert.equal(headers['content-length'], String(expected.length));
    assert.equal(headers['content-type'], 'application/octet-stream');
    assert.equal(headers['content-encoding'], undefined);
    assert.equal(headers['cross-origin-resource-policy'], 'same-origin');
    assert.match(headers['cache-control'], /immutable/);
    assert.doesNotMatch(headers['content-security-policy'], /unsafe-eval/);
    assert.equal(digest(body), digest(expected));
  }
  assert.equal(digest(Buffer.concat(pieces.map(piece => piece.body))), digest(model));
  for (const index of ['2', '41', '42', '99999', '', '00', '01', '-1', '+1', '1.0', '%30', '0?v=1', '0/']) {
    assert.equal((await part(index)).code, 404, 'model-part-' + index);
  }
});

test('untrusted replacements and linked sidecars fail closed without affecting the page', { timeout: 15000 }, async t => {
  const { dir, get } = await fixture(t);
  const name = 'recognizer.js', path = prefix + name, file = join(dir, name), valid = data.get(name);
  await writeFile(file, valid);
  assert.equal((await get(path)).code, 200);
  for (const modified of [Buffer.alloc(valid.length), Buffer.from('short')]) {
    await writeFile(file + '.next', modified);
    // On Windows the final response byte can arrive just before the file
    // descriptor closes. Retry transient sharing violations on the fixture.
    for (let attempt = 0; ; attempt++) {
      try { await rename(file + '.next', file); break; }
      catch (error) {
        if (error.code !== 'EPERM' || process.platform !== 'win32' || attempt >= 10) throw error;
        await new Promise(resolve => setTimeout(resolve, 30));
      }
    }
    const bad = await get(path);
    assert.equal(bad.code, 503);
    assert.equal(bad.body.length, 0);
  }
  await writeFile(file, valid);
  assert.equal((await get(path)).code, 200);
  await link(file, file + '.link');
  assert.equal((await get(path)).code, 503);
  await unlink(file + '.link');
  await rename(dir, dir + '.real');
  await symlink(dir + '.real', dir, process.platform === 'win32' ? 'junction' : 'dir');
  assert.equal((await get(path)).code, 503);
  assert.equal((await get('/')).code, 200);
});
