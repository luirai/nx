"""Opt-in Chromium + Node 22 + desktop loopback. No system trust changes."""
import base64
import datetime
import hashlib
import http.client
import ipaddress
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/'tools'))
from build_assets.remote_assets import FILES


def port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0))
        return sock.getsockname()[1]


def cert(folder):
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization as ser
    from cryptography.hazmat.primitives.asymmetric import ec
    key = ec.generate_private_key(ec.SECP256R1())
    now = datetime.datetime.now(datetime.timezone.utc)
    name = x509.Name([x509.NameAttribute(x509.NameOID.COMMON_NAME,'localhost')])
    crt = (x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(key.public_key())
           .serial_number(x509.random_serial_number()).not_valid_before(now-datetime.timedelta(minutes=1))
           .not_valid_after(now+datetime.timedelta(hours=1))
           .add_extension(x509.SubjectAlternativeName([x509.IPAddress(ipaddress.ip_address('127.0.0.1'))]),False)
           .sign(key,hashes.SHA256()))
    (folder/'cert').write_bytes(crt.public_bytes(ser.Encoding.PEM))
    (folder/'key').write_bytes(key.private_bytes(ser.Encoding.PEM,ser.PrivateFormat.PKCS8,ser.NoEncryption()))
    spki = key.public_key().public_bytes(ser.Encoding.DER,ser.PublicFormat.SubjectPublicKeyInfo)
    return base64.b64encode(hashlib.sha256(spki).digest()).decode()


def wait(fn):
    for _ in range(200):
        if result:=fn():
            return result
        time.sleep(.05)
    raise AssertionError('loopback timeout')


@unittest.skipUnless(os.getenv('NX_RUST_RESTART_TEST'), 'requires Rust debug and release mobile_relay_e2e binaries')
class RustRestart(unittest.TestCase):
    def test_restart(self):
        """Chrome keeps the same profile across Rust host exits and Node restarts."""
        from playwright.sync_api import sync_playwright
        evidence_path = os.getenv('NX_RUST_RESTART_EVIDENCE')
        evidence = Path(evidence_path) if evidence_path else None
        if evidence is not None:
            evidence.mkdir(parents=True, exist_ok=True)
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (root/'fixture-only').touch()
        pin = cert(root)
        public = root/'public'
        public.mkdir()
        for name in FILES:
            src = ROOT/'src/ui'/('' if name=='tokens.css' else 'remote-mobile')/name
            (public/name).write_bytes(src.read_bytes().replace(b'\r\n',b'\n'))
        def enc(b):
            return base64.urlsafe_b64encode(b).decode().rstrip('=')
        host = enc(bytes([11])*16)
        (root/'hosts.json').write_text('{"'+host+'":"'+enc(hashlib.sha256(bytes([22])*32).digest())+'"}')
        backend,front = port(),port()
        origin = f'https://127.0.0.1:{front}'
        script = """
        const tls=require('node:tls'),net=require('node:net'),fs=require('node:fs');
        const front=tls.createServer({key:fs.readFileSync('key'),cert:fs.readFileSync('cert')},a=>{
          const b=net.connect(+process.env.NX_PORT,'127.0.0.1');
          a.on('error',()=>b.destroy());b.on('error',()=>a.destroy());
          a.on('close',()=>b.destroy());b.on('close',()=>a.destroy());
          a.pipe(b).pipe(a)
        }).listen(+process.env.FRONT,'127.0.0.1',()=>{
          const {address,port}=front.address();
          console.log('TLS fixture listening on',address,'port',port);
        });
        import(process.env.SERVER)
        """
        def stop(child):
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=8)
            if child.stdout:
                child.stdout.close()
        def relay():
            child = subprocess.Popen(['node','-e',script],cwd=root,env=dict(os.environ,
                SERVER=(ROOT/'tools/nx-relay/server.mjs').as_uri(),NX_PORT=str(backend),NX_BIND='127.0.0.1',
                FRONT=str(front),NX_ORIGIN=origin,NX_PUBLIC=str(public),NX_HOSTS=str(root/'hosts.json')))
            self.addCleanup(stop,child)
            def healthy():
                c=http.client.HTTPConnection('127.0.0.1',backend,timeout=1)
                try:
                    c.request('GET','/healthz')
                    return c.getresponse().status==200
                except OSError:
                    return False
                finally:
                    c.close()
            wait(healthy)
            return child
        exe = root/'fixture.exe'
        def install(profile):
            path=Path(os.environ['CARGO_TARGET_DIR'])/profile
            binary,=path.rglob('mobile_relay_e2e-*.exe')
            shutil.copyfile(binary,root/'next.exe')
            os.replace(root/'next.exe',exe)
        def start(fresh=False):
            child=subprocess.Popen([exe,'--ignored','--exact','relay::browser_restart_host','--nocapture'],
                cwd=root,env=dict(os.environ,NX_FIXTURE_ROOT=str(root),NX_FIXTURE_ADDR=f'127.0.0.1:{backend}',
                NX_FIXTURE_TLS=str(front),NX_FIXTURE_FRESH=str(int(fresh))),stdout=subprocess.PIPE,text=True)
            self.addCleanup(stop,child)
            return child
        node=relay()
        install('debug')
        child=start(True)
        ticket=next(line.split()[-1] for line in child.stdout if 'fixture-ticket ' in line)
        engine=self.enterContext(sync_playwright())
        browser=engine.chromium.launch(executable_path=os.environ['NX_BROWSER'],
            args=['--ignore-certificate-errors-spki-list='+pin,'--no-proxy-server'])
        self.addCleanup(browser.close)
        page=browser.new_page(viewport={'width':390,'height':750})
        page.set_default_timeout(18000)
        pairs=[]
        page.on('request',lambda req:pairs.append(True) if req.url.endswith('/v2/pair') else None)
        page.goto(origin+'/h/'+host+'/'+enc(bytes([31])*16)+'/#pair='+ticket+'&k='+enc(bytes([42])*32))
        def live():
            page.wait_for_selector('#home.live')
            page.wait_for_timeout(500)
            self.assertTrue(page.locator('#home.live').is_visible())
        def offline():
            page.wait_for_selector('#home.live',state='detached')
        def capture(stage):
            if evidence is not None:
                page.screenshot(path=evidence / f'{stage}.png')
            print(f'{stage}: pairing requests={len(pairs)}', flush=True)
        live()
        initial=len(pairs)
        self.assertGreaterEqual(initial,2)
        capture('01-debug-paired')
        stop(child)
        offline()
        capture('02-host-stopped')
        child=start()
        live()
        self.assertEqual(len(pairs),initial)
        capture('03-host-reconnected')
        stop(node)
        offline()
        capture('04-relay-stopped')
        node=relay()
        live()
        self.assertEqual(len(pairs),initial)
        capture('05-relay-reconnected')
        stop(child)
        offline()
        page.reload()
        page.wait_for_selector('#startup[data-state=waiting]')
        page.get_by_role('heading',name='等待电脑上线').wait_for()
        capture('06-offline-reload')
        install('release')
        child=start()
        live()
        self.assertEqual(len(pairs),initial)
        self.assertIsNone(child.poll())
        capture('07-release-reconnected')
