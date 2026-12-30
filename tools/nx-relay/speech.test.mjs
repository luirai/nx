import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { copyFile, cp, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { request } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { test } from 'node:test';

async function fixture(t) {
  const root = await mkdtemp(join(tmpdir(), 'nx-speech-'));
  const assets = join(root, 'public'), hosts = join(root, 'hosts.json');
  let child;
  t.after(async () => {
    if (child && child.exitCode === null && child.signalCode === null) {
      const exited = once(child, 'exit');
      child.kill();
      await exited;
    }
    await rm(root, { recursive: true, force: true });
  });
  await cp(new URL('../../src/ui/remote-mobile/', import.meta.url), assets, { recursive: true });
  await copyFile(new URL('../../src/ui/tokens.css', import.meta.url), join(assets, 'tokens.css'));
  await copyFile(new URL('../../contracts/routes.json', import.meta.url), join(root, 'routes.json'));
  await copyFile(new URL('./invite.mjs', import.meta.url), join(root, 'invite.mjs'));
  await writeFile(hosts, '{}');
  // Even a reused release directory containing legacy files must not serve them.
  const old = join(root, 'speech', 'cn-022-v1');
  await mkdir(old, { recursive: true });
  await writeFile(join(old, 'recognizer-v2.js'), 'self.onmessage = () => {};');
  await writeFile(join(old, 'model.tar.gz'), 'unused');

  // Exercise the real HTTP dispatcher and source pin without websocket upgrades.
  const server = (await readFile(new URL('./server.mjs', import.meta.url), 'utf8'))
    .replace("import { WebSocketServer } from 'ws';", 'class WebSocketServer {}');
  child = spawn(process.execPath, ['--input-type=module', '-'], {
    cwd: root,
    windowsHide: true,
    env: { ...process.env, NX_HOSTS: hosts, NX_ORIGIN: 'https://fixture.invalid',
      NX_PORT: '0', NX_BIND: '127.0.0.1', NX_PUBLIC: assets },
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  const lines = createInterface({ input: child.stdout });
  child.stdin.end(server);
  const [line] = await Promise.race([
    once(lines, 'line'),
    once(child, 'exit').then(() => { throw Error('relay exited during startup'); }),
  ]);
  const port = Number(/port (\d+)/.exec(line)[1]);
  function get(path, headers = {}) {
    return new Promise((resolve, reject) => {
      const req = request({ host: '127.0.0.1', port, path, agent: false,
        headers: { Host: 'fixture.invalid', Origin: 'https://fixture.invalid', ...headers } }, res => {
        const chunks = [];
        res.on('error', reject);
        res.on('data', chunk => chunks.push(chunk));
        res.on('end', () => resolve({ code: res.statusCode, headers: res.headers, body: Buffer.concat(chunks) }));
      });
      req.on('error', reject);
      req.end();
    });
  }
  return get;
}

test('HTTP throttling specifies a retry delay without an offline status', async t => {
  const get = await fixture(t);
  const replies = await Promise.all(Array.from({ length: 120 }, () => get('/invalid')));
  const limited = replies.filter(reply => reply.code === 429);
  assert.ok(limited.length > 0);
  for (const { headers } of limited) {
    assert.equal(headers['retry-after'], '1');
    assert.equal(headers['x-nx-status'], undefined);
  }
  await new Promise(resolve => setTimeout(resolve, 1000));
  assert.equal((await get('/')).code, 200);
});

test('mobile entry and versioned scripts work without microphone or worker access', async t => {
  const get = await fixture(t);
  assert.equal((await get('/healthz')).code, 200);
  const page = await get('/');
  assert.equal(page.code, 200);
  const version = /data-build="([a-f0-9]{12})"/.exec(page.body.toString())[1];
  const offline = await get('/h/' + 'A'.repeat(22) + '/' + 'A'.repeat(22) + '/');
  assert.equal(offline.code, 503);
  const retry = await get('/h/' + 'A'.repeat(22) + '/' + 'A'.repeat(22) + '/?');
  assert.equal(retry.code, 503);
  assert.deepEqual(retry.body, offline.body);
  assert.ok(offline.body.toString().includes('/assets/' + version + '/app.js?v=' + version));
  for (const response of [page, offline]) {
    const policy = response.headers['content-security-policy'];
    assert.match(policy, /worker-src 'none';/);
    assert.doesNotMatch(policy, /wasm-unsafe-eval/);
    assert.equal(response.headers['permissions-policy'], 'microphone=()');
  }
  for (const file of ['app.js', 'keyboard.js', 'mobile.css']) {
    const asset = await get('/assets/' + version + '/' + file + '?v=' + version);
    assert.equal(asset.code, 200, file);
    assert.match(asset.headers['cache-control'], /immutable/);
    assert.ok(asset.body.length > 0);
    assert.doesNotMatch(asset.body.toString(), /new Worker\(|SpeechRecognition|\/assets\/speech\//);
  }
  const base = '/assets/' + version + '/';
  const slot = '/h/' + 'A'.repeat(22) + '/' + 'A'.repeat(22) + '/';
  assert.ok(page.body.toString().includes('href="/manifest.webmanifest"'));
  assert.ok(offline.body.toString().includes('href="./manifest.webmanifest"'));
  for (const entry of ['/', slot]) {
    const manifest = await get(entry + 'manifest.webmanifest');
    assert.equal(manifest.code, 200);
    assert.match(manifest.headers['content-type'], /^application\/manifest\+json/);
    const data = JSON.parse(manifest.body);
    assert.equal(data.name, 'nx');
    assert.equal(data.start_url, entry);
    assert.equal(data.scope, entry);
  }
  for (const size of [32, 180, 192, 512]) {
    const icon = await get(base + 'nx-icon-' + size + '.png');
    assert.equal(icon.code, 200);
    assert.equal(icon.headers['content-type'], 'image/png');
    assert.equal(icon.body.subarray(0, 8).toString('hex'), '89504e470d0a1a0a');
    assert.equal(icon.body.readUInt32BE(16), size);
    assert.equal(icon.body.readUInt32BE(20), size);
  }
});

test('legacy speech URLs stay unavailable including document navigations', async t => {
  const get = await fixture(t);
  for (const name of ['recognizer.js', 'recognizer-v2.js', 'model.tar.gz', 'model-part-0', 'LICENSE.txt']) {
    for (const dest of ['empty', 'document']) {
      const response = await get('/assets/speech/cn-022-v1/' + name, { 'Sec-Fetch-Dest': dest });
      assert.equal(response.code, 403, name);
      assert.equal(response.body.length, 0);
    }
  }
});
