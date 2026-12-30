// Run with CHROME_EXE pointing to Chrome and TMP pointing to an isolated test directory.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {mkdtemp, readFile, rm} from 'node:fs/promises';
import {createServer} from 'node:http';
import {join} from 'node:path';
import {promisify} from 'node:util';

const chrome = process.env.CHROME_EXE;
const temp = process.env.TMP;
assert(chrome && temp, 'Set CHROME_EXE and TMP before running this test.');
const ui = new URL('../../../../src/ui/', import.meta.url);
const styles = ['tokens.css', 'common.css', 'material.css', 'remote.css'];
const scripts = ['components.js', 'views/remote.js'];
const assets = new Map(await Promise.all([...styles, ...scripts].map(async name =>
  ['/' + name, await readFile(new URL(name, ui))])));

function page(theme) {
  return `<!doctype html><html lang="zh-CN" data-appearance="${theme}">
  <meta charset="utf-8">
  ${styles.map(name => `<link rel="stylesheet" href="/${name}">`).join('')}
  <main id="sheet" style="width: 360px"></main>
  <output id="result">waiting</output>
  <script>window.NX_CONFIG = {list_page_size: 5};</script>
  ${scripts.map(name => `<script src="/${name}"></script>`).join('')}
  <script>
    (async () => {
      const root = document.getElementById('sheet');
      const state = {
        enabled: false, devices: [], desktop: 'connected', reason: 'ready',
        continuitySettings: {notifications: false, notificationApps: ['ChatGPT', 'Orca'],
          trayApps: []}
      };
      const ctx = {
        active: () => true,
        render: () => {const view = NXRemote.view(); root.innerHTML = view.headActions + view.body;},
        notify: message => {throw Error(message);},
        api: async (method, action, data) => {
          if (method !== 'remote_connection') throw Error(method);
          if (action === 'discover-tray') return {apps: ['FlClash', '<App>', '华为云盘']};
          if (action === 'auto-path') state.auto_path=data.enabled;
          if (action === 'configure-continuity') state.continuitySettings = data;
          return structuredClone(state);
        }
      };
      const check = (ok, label) => {if (!ok) throw Error(label);};
      const find = selector => root.querySelector(selector);
      const act = selector => NXRemote.handle(find(selector), ctx, root);
      await NXRemote.enter(ctx);
      await act('[data-action=remote-preferences]');
      check(root.querySelectorAll('[role="switch"]').length === 2, 'two remote switches');
      check(!find('[data-feature=elevated]'), 'no elevation control');
      const color = getComputedStyle(find('.toggle-line')).color;
      check(root.scrollWidth <= root.clientWidth, 'no overflow');
      await act('[data-feature=notifications]');
      check(state.continuitySettings.notifications, 'notification switch writes');
      await act('[data-action=remote-picker]');
      check(find('[data-email="<App>"]').closest('.collection-row').textContent.includes('<App>'), 'escapes app name');
      await act('[data-email=FlClash]');
      check(state.continuitySettings.notificationApps.includes('FlClash'), 'adds discovered app');
      await act('[data-email=Orca]');
      check(!state.continuitySettings.notificationApps.includes('Orca'), 'removes app');
      check(!find('[data-feature=tray]') && root.querySelectorAll('.connection-lane button').length===3,'flat routes');
      await act('[data-action=remote-auto-path]');
      check(state.auto_path===false, 'automatic routing writes');
      document.getElementById('result').textContent = 'PASS|' + color;
    })().catch(error => {document.getElementById('result').textContent = 'FAIL|' + error.message;});
  </script></html>`;
}

const server = createServer((req, res) => {
  const theme = req.url === '/dark' ? 'dark' : 'light';
  if (assets.has(req.url)) {
    res.setHeader('Content-Type', req.url.endsWith('.css') ? 'text/css' : 'text/javascript');
    res.end(assets.get(req.url));
  } else {
    res.setHeader('Content-Type', 'text/html; charset=utf-8');
    res.end(page(theme));
  }
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const colors = [];
try {
  for (const theme of ['light', 'dark']) {
    const profile = await mkdtemp(join(temp, 'remote-settings-chrome-'));
    try {
      const {stdout} = await promisify(execFile)(chrome, [
        '--headless=new', '--no-first-run', '--disable-background-networking',
        `--user-data-dir=${profile}`, '--window-size=420,840', '--virtual-time-budget=3000',
        '--dump-dom', `http://127.0.0.1:${server.address().port}/${theme}`,
      ], {timeout: 30000, windowsHide: true});
      const result = stdout.match(/<output id="result">([^<]+)<\/output>/)?.[1];
      assert.match(result ?? '', /^PASS\|/, `${theme}: ${result}`);
      colors.push(result);
      console.log(`${theme}: ${result}`);
    } finally {
      await rm(profile, {recursive: true, force: true, maxRetries: 5, retryDelay: 200});
    }
  }
  assert.notEqual(...colors, 'light and dark must resolve distinct text colors');
} finally {
  server.close();
}
