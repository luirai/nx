import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

function digest(folder, source) {
  const hash = createHash('sha256');
  for (const name of readdirSync(folder).sort()) {
    const bytes = readFileSync(join(folder, name));
    if (!source) hash.update(bytes);
    else {
      hash.update(name + '\0');
      if (name.endsWith('.png')) hash.update(bytes);
      else hash.update(bytes.toString('latin1').replaceAll('\r\n', '\n'), 'latin1');
      hash.update('\0');
    }
  }
  return hash.digest('hex');
}

async function check(root, expected, health = 200) {
  const child = spawn(process.execPath, [fileURLToPath(new URL('./server.mjs', import.meta.url))], {
    env: { ...process.env, NX_HOSTS: join(root, 'hosts.json'), NX_ORIGIN: 'https://fixture.invalid',
      NX_PORT: '0', NX_BIND: '127.0.0.1', NX_PUBLIC: join(root, 'public') },
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  try {
    const [line] = await once(createInterface({input: child.stdout}), 'line', {signal: AbortSignal.timeout(8000)});
    const base = 'http://127.0.0.1:' + /port (\d+)/.exec(line)[1];
    assert.equal((await fetch(base + '/healthz')).status, health);
    // Request the *damaged* generation's own version so stale URLs cannot mask a bad pin.
    const version = digest(join(root, 'previous-public'), false).slice(0, 12);
    const url = base + '/assets/' + version + '/app.js?v=' + version;
    const response = await fetch(url);
    assert.equal(response.status, expected);
    if (expected === 200) {
      const app = readFileSync(join(root, 'previous-public', 'app.js'), 'utf8');
      assert.equal(await response.text(), app.replaceAll('__NXV__', version));
    }
  } finally {
    if (child.exitCode === null) {
      const exited = once(child, 'exit');
      child.kill();
      await exited;
    }
  }
}

test('rolling upgrade from the 23-file v0.1.4 public directory', async t => {
  const root = mkdtempSync(join(tmpdir(), 'nx-upgrade-'));
  t.after(() => rmSync(root, {recursive: true, force: true}));
  const current = join(root, 'public'), previous = join(root, 'previous-public');
  mkdirSync(current);
  mkdirSync(previous);
  writeFileSync(join(root, 'hosts.json'), '{}');
  const ui = fileURLToPath(new URL('../../src/ui/', import.meta.url));
  const mobile = join(ui, 'remote-mobile');
  // Release checks supply the actual tag export. Shallow checkouts use the same 23-file schema.
  const baseline = process.env.NX_RELAY_V014_PUBLIC;
  for (const name of [...readdirSync(mobile), 'tokens.css']) {
    copyFileSync(join(name === 'tokens.css' ? ui : mobile, name), join(current, name));
    if (name !== 'ambience-night.js') copyFileSync(join(baseline || current, name), join(previous, name));
  }
  assert.equal(readdirSync(current).length, 24);
  assert.equal(readdirSync(previous).length, 23);
  const pin = digest(previous, true);
  if (baseline) assert.equal(pin, 'a5cb0de630944a9880432367c835377abae2d7a0446c549af3dcf5db244e5b03');
  writeFileSync(join(root, 'previous-source.sha256'), pin);
  await check(root, 200);
  const file = join(previous, 'vendor.js'), saved = readFileSync(file);
  writeFileSync(file, 'tampered');
  await check(root, 409);
  rmSync(file);
  await check(root, 409);
  writeFileSync(file, saved);
  writeFileSync(join(previous, 'ambience-night.js'), '');
  await check(root, 409);
  rmSync(join(current, 'ambience-night.js'));
  await check(root, 503, 503);
});
