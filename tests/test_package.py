"""A distributable must include every build module, not only edited fragments."""
from pathlib import Path
import hashlib
import http.client
import os
import re
import shutil
import subprocess
import time
import sys
import tempfile
import unittest
import zipfile
ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/'tools'))
from package import package

NOTIFICATION_LOOPBACK = """
const assert = require('node:assert/strict');
const WebSocket = require('ws');
const http = require('node:http');
const port = Number(process.argv[1]);
const host = 'fixture.invalid';
const id = Buffer.alloc(16).toString('base64url');
const slot = Buffer.alloc(16,1).toString('base64url');
const cookie = Buffer.alloc(71,2).toString('base64url');
const box = Buffer.alloc(64,3);
const ws = new WebSocket('ws://127.0.0.1:'+port+'/_relay/host','nx.relay.v1',{headers:{Host:host}});
const send = (...args)=>ws.send(Buffer.from(JSON.stringify(args)));
const seen = [];
function post(path, session){
  return new Promise((resolve,reject)=>{
    const headers = {Host:host,Origin:'https://'+host,'Content-Type':'application/octet-stream'};
    if(session)headers.Cookie='__Host-nx_'+id+'='+slot+'.'+cookie;
    http.request({host:'127.0.0.1',port,path:'/h/'+id+'/'+slot+'/'+path,method:'POST',headers},res=>{
      res.resume();
      resolve(res.statusCode);
    }).on('error',reject).end(box);
  });
}
ws.on('open',()=>send('auth',id,Buffer.alloc(32).toString('base64url')));
ws.on('message',async data=>{
  const [op,key,p,path,session,body]=JSON.parse(data);
  if(op==='ready')send('bind',slot,60);
  if(op==='http'){
    assert.deepEqual([p,session,body],[slot,cookie,box.toString('base64url')]);
    seen.push(path);
    send('result',key,409,body,null);
  }
  if(op==='bound'){
    const paths=['v2/notifications/query','v2/notifications/resolve'];
    for(const path of paths){
      assert.equal(await post(path,false),403);
      assert.equal(await post(path,true),409);
    }
    assert.equal(await post('v2/notifications/unknown',true),403);
    assert.deepEqual(seen,paths);
    process.exitCode=0;
    ws.close();
  }
});
process.exitCode=1;
"""

class PackageTests(unittest.TestCase):
    def test_installed_relay_starts_from_source_archive(self):
        shell = shutil.which('sh')
        if not shell and os.name == 'nt' and shutil.which('git'):
            shell = Path(shutil.which('git')).parents[1] / 'bin/sh.exe'
        ws = Path(os.getenv('NX_TEST_WS', ROOT / 'tools/nx-relay/node_modules/ws'))
        if not shell or not Path(shell).exists() or not shutil.which('node') or not ws.is_dir():
            self.skipTest('requires sh, Node and npm ci in tools/nx-relay')
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            package(root / 'source.zip')
            with zipfile.ZipFile(root / 'source.zip') as archive:
                archive.extractall(root / 'source')
            release = root / 'release'
            subprocess.run([shell, 'install.sh', '--stage', release.as_posix()],
                           cwd=root / 'source/tools/nx-relay', check=True, timeout=30)
            self.assertEqual((release / 'routes.json').read_bytes(),
                             (ROOT / 'contracts/routes.json').read_bytes())
            shutil.copytree(ws, release / 'node_modules/ws')
            subprocess.run(['node', '-e', """
                const id = Buffer.alloc(16).toString('base64url');
                const hash = require('crypto').createHash('sha256').update(Buffer.alloc(32)).digest('base64url');
                require('fs').writeFileSync('hosts.json', JSON.stringify({[id]:hash}));
            """], cwd=release, check=True, timeout=10)
            env = {k:v for k,v in os.environ.items() if not k.startswith('NX_')}
            env.update(NX_ORIGIN='https://fixture.invalid', NX_PORT='0', NX_BIND='127.0.0.1')
            subprocess.run(['node', '--check', 'server.mjs'], cwd=release, check=True, timeout=10)
            log = root / 'relay.log'
            with log.open('wb') as output, subprocess.Popen(
                    ['node', 'server.mjs'], cwd=release, env=env,
                    stdout=output, stderr=subprocess.STDOUT) as child:
                try:
                    deadline = time.monotonic() + 10
                    while child.poll() is None and time.monotonic() < deadline:
                        match = re.search(rb'listening on 127[.]0[.]0[.]1 port ([0-9]+)', log.read_bytes())
                        if match:
                            break
                        time.sleep(.05)
                    else:
                        self.fail(log.read_text(errors='replace'))
                    conn = http.client.HTTPConnection('127.0.0.1', int(match[1]), timeout=5)
                    try:
                        conn.request('GET', '/healthz')
                        response = conn.getresponse()
                        self.assertEqual((response.status, response.read()), (200, b'ok'))
                        for path in ('/', '/?'):
                            conn.request('GET', path, headers={'Host':'fixture.invalid'})
                            response = conn.getresponse()
                            response.read()
                            self.assertEqual(response.status, 200)
                    finally:
                        conn.close()
                    subprocess.run(['node', '-e', NOTIFICATION_LOOPBACK, match[1].decode()],
                                   cwd=release, check=True, timeout=15)
                finally:
                    child.kill()
                    child.wait(timeout=5)

    def test_complete_source_without_runtime_data(self):
        with tempfile.TemporaryDirectory() as temp:
            target=Path(temp)/'source.zip';package(target)
            with zipfile.ZipFile(target) as archive:
                names=set(archive.namelist())
                for source in (ROOT/'rust/crates').rglob('*'):
                    if source.is_file() and source.suffix in {'.rs','.toml','.js'}:
                        self.assertIn(source.relative_to(ROOT).as_posix(),names)
                for name in ('build.cmd','LICENSE','README.en.md','src/assets/nx.ico','tools/build_assets/panel.json', 'tools/build_assets/mobile.json', 'rust/crates/nx-vault/src/settings.json',
                             'tools/build_assets/remote_assets.py','src/ui/runtime.js',
                             'src/ui/views/settings.js','tests/runtime_checks.cjs',
                             'version.json','contracts/routes.json','tests/fixtures/remote_cut2_vectors.json',
                             'tests/remote_routes_contract.mjs','src/ui/remote-mobile/manifest.webmanifest',
                             'tests/remote_wss_player.mjs',
                             'tests/ui_refactor_checks.py','tools/browser_session.py',
                             'src/continue_in_desktop.ps1',
                             'src/update_helper.cs','src/native/nx_capture.cpp',
                             'src/update_common.cs',
                             'src/update_wrapper.cs',
                             'preview.cmd','src/ui/views/onboarding.js','src/ui/preview.js',
                             'tools/screen_catalog.py','tools/templates/explorer.html',
                             'tools/build_explorer.py','tools/build_gallery.py',
                             'tests/ui_final_checks.py','tests/quota_columns_checks.cjs','src/ui/preferences.js','src/ui/views/editors.js','tools/test_resume_priority.ps1','tools/test_automatic_resume.ps1','rust/crates/nx-continuation/src/lib.rs','rust/crates/nx-desktop/src/lib.rs'):
                    self.assertIn(name,names)
                self.assertFalse(any(n.startswith(('_data/','snapshots/','reference/','.git/','_wip/','docs/validation/')) for n in names))
                for file in ('server.mjs','invite.mjs','package.json','package-lock.json','README.md','install.sh',
                             'nx-relay.service','Caddyfile.example','nginx.example'):
                    self.assertIn('tools/nx-relay/'+file,names)
                self.assertFalse(any('node_modules/' in n or n.endswith('/hosts.json') for n in names))
                self.assertIn('rust/crates/nx-desktop/src/updater/public-trust.json',names)
                self.assertIn('docs/DESIGN.md',names)
                self.assertIn('docs/images/nx-mark.png',names)
                self.assertNotIn('accounts.txt',names)
                self.assertIsNone(archive.testzip())

    def test_manifest_covers_every_payload_once(self):
        with tempfile.TemporaryDirectory() as temp:
            target=Path(temp)/'source.zip';package(target)
            with zipfile.ZipFile(target) as archive:
                manifest=archive.read('MANIFEST.sha256').decode().splitlines()
                listed=set()
                for row in manifest:
                    digest,name=row.split('  ',1);self.assertNotIn(name,listed);listed.add(name)
                    self.assertEqual(hashlib.sha256(archive.read(name)).hexdigest(),digest)
                self.assertEqual(listed,set(archive.namelist())-{'MANIFEST.sha256'})
