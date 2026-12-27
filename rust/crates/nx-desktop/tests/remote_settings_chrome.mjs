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
          tray: false, trayApps: [], elevated: false}, elevationState: 'idle'
      };
      let consent = false, prompt = '';
      const ctx = {
        confirm: async text => {prompt = text; return consent;},
        active: () => true,
        render: () => {root.innerHTML = NXRemote.view().body;},
        notify: message => {throw Error(message);},
        api: async (method, action, data) => {
          if (method !== 'remote_connection') throw Error(method);
          if (action === 'discover-tray') return {apps: ['FlClash', '华为云盘']};
          if (action === 'configure-continuity') state.continuitySettings = data;
          return structuredClone(state);
        }
      };
      const check = (ok, label) => {if (!ok) throw Error(label);};
      const find = selector => root.querySelector(selector);
      const act = selector => NXRemote.handle(find(selector), ctx, root);
      await NXRemote.enter(ctx);
      check(root.querySelectorAll('[role="switch"]').length === 3, 'three remote switches');
      check(find('[data-feature=elevated]').getAttribute('aria-checked') === 'false', 'UAC defaults off');
      check(getComputedStyle(find('.remote-feature + .remote-feature')).borderTopWidth === '1px', 'row border');
      const border = getComputedStyle(find('#remote-notice-app')).borderBottomColor;
      check(getComputedStyle(find('#remote-notice-app')).borderLeftColor === border, 'symmetric input border');
      check(find('.remote-features').scrollWidth <= find('.remote-features').clientWidth, 'no overflow');
      await act('[data-feature=notifications]');
      check(state.continuitySettings.notifications, 'notification switch writes');
      find('#remote-notice-app').value = '<App>';
      await act('[data-action=remote-notice-add]');
      check(state.continuitySettings.notificationApps.includes('<App>'), 'adds app');
      check(find('[data-name="<App>"]').textContent.includes('<App>'), 'escapes app name');
      await act('[data-name=Orca]');
      check(!state.continuitySettings.notificationApps.includes('Orca'), 'removes app');
      await act('[data-feature=tray]');
      check(find('[data-name=FlClash]'), 'tray is discovered on enable');
      await act('[data-action=remote-tray-scan]');
      await act('[data-name=FlClash]');
      check(find('[data-name=FlClash]').getAttribute('aria-pressed') === 'true', 'tray selection');
      await act('[data-feature=elevated]');
      check(!state.continuitySettings.elevated, 'switch alone grants no elevation');
      check(prompt.includes('Windows 可能不再提示'), 'elevation confirmation text');
      check(document.activeElement === find('[data-feature=elevated]'), 'cancel restores focus');
      check(!state.continuitySettings.elevated, 'cancel grants no elevation');
      consent = true;
      await act('[data-feature=elevated]');
      check(state.continuitySettings.elevated && state.continuitySettings.elevationConfirmed, 'local consent grants elevation');
      state.elevationState = 'pending';
      await NXRemote.tick(ctx, root);
      check(find('.remote-features [role=status]').textContent.includes('Windows'), 'status');
      document.getElementById('result').textContent = 'PASS|' + border;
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
const borders = [];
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
      borders.push(result);
      console.log(`${theme}: ${result}`);
    } finally {
      await rm(profile, {recursive: true, force: true, maxRetries: 5, retryDelay: 200});
    }
  }
  assert.notEqual(...borders, 'light and dark must resolve distinct border colors');
} finally {
  server.close();
}
