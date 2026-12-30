"""Synthetic browser fixture confined to loopback, with no desktop access."""
import base64
import hashlib
import io
import mimetypes
import socket
import struct
from http.server import BaseHTTPRequestHandler
from urllib.parse import urlsplit
from websockets.sync.server import serve
from websockets.exceptions import ConnectionClosed
from build_assets.remote_assets import FILES
from contextlib import contextmanager
from pathlib import Path
import os
import tempfile
import threading
import time
from types import SimpleNamespace
import json
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[1]


def packet(image, header, edge, *, with_status=False):
    # Leave room for the authentication tag. Never queue a second frame.
    image = image.copy()
    for size, quality in ((edge,75), (min(edge,960),60), (720,48), (480,40)):
        image.thumbnail((size,size))
        out = io.BytesIO()
        image.save(out,'JPEG',quality=quality)
        meta = json.dumps(dict(header,version=2,encoded=image.size)).encode()
        data = struct.pack('!I',len(meta))+meta+out.getvalue()
        if len(data)+16 <= 256*1024:
            return (data,size==edge and quality==75) if with_status else data
    raise ValueError('frame budget')


class Demo:
    def save(self):
        pass

    def status(self):
        now = self.now
        accounts = [dict(name=name,id=str(i),current=i==0,plan='Plus',available=True,windows=[
            dict(label=label,remaining=remaining,resetsAt=now+delay)
            for label,remaining,delay in [('5h',quota,7200),('周',quota-10,86400)]])
            for i,(name,quota) in enumerate([('研究',62),('日常',88),('备用',41)])]
        return dict(revision=1,quotaUpdatedAt=now,accounts=accounts,current=accounts[0],nextId='1',
                    usage=dict(today=12345,week=84321,agents={'codex':60000,'claude':24321},
                               costs=[dict(currency='USD',min='1.23',max='1.23',partial=False)]),
                    switching={'active':False},resume=dict(enabled=True,autoRelay=True,
                    latest=dict(label='正在接续',updatedAt=now,done=2,failed=1,blocked=1,waiting=1,total=5)))

    def control(self,ws):
        listing = dict(type='list',status=self.status(),supported=True,
                                windows=[dict(id='main',label='整个桌面 · 屏幕 1（主屏）',control=True),
                                         dict(id='second',label='整个桌面 · 屏幕 2',control=True),
                                         dict(id='orca',label='Orca · 1',control=True),
                                         dict(id='fixture',label='Terminal · 2',control=True),
                                         dict(id='chrome',label='Chrome · 3',control=True)])
        for i,row in enumerate(listing['windows']):
            row.update(kind='display' if i<2 else 'window',primary=i==0)
        if getattr(self,'native_titles',False):
            listing['windows']=[dict(id='1a-2b-3c',title='文档 · 测试'),dict(id='2a-2b-3c',title='终端')]
        ws.send(json.dumps(dict(listing, windows=[], note='unknown')))
        while True:
            m = json.loads(ws.recv(timeout=6))
            self.messages.append(m)
            if m['type']=='windows':
                if getattr(self,'silent',False):
                    continue
                response = dict(listing,windows=[],note='empty') if getattr(self,'empty',False) else listing
            elif m['type']=='acquire':
                response = dict(type='acquired',leaseId='demo',inputAck='lease-v1')
                if hasattr(self,'activate_test_window') and not self.activate_test_window(m):
                    response = dict(type='focus',windowId=m['windowId'],epoch=m['epoch'])
            elif m['type']=='leave':
                with self.lock:
                    old=ws.session['channels'].pop('/v2/frames',None)
                response = dict(type='released',left=True)
                if old:
                    old.close()
            else:
                response = dict(type='ack',seq=m.get('seq'))
                if m['type'] in ('key','text'):
                    response.update(leaseId=m['leaseId'])
                if m['type'] in ('mouse_down','mouse_up'):
                    response.update(gestureId=m['gestureId'])
            ws.send(json.dumps(response))

    def frames(self,ws,hello):
        image = Image.new('RGB',(800,520),'#17191d')
        draw = ImageDraw.Draw(image)
        draw.rectangle((0,0,800,52),fill='#313438')
        font = ImageFont.truetype('consola.ttf',26)
        for y,t,color in [(10,'  >_  Terminal                              +   ×','#ffffff'),
                          (90,'  C:\\Projects> python check.py','#f1f1f1'),
                          (152,'  Running local checks...','#c0c4cf'),
                          (214,'  [OK]  Desktop preview','#74dba1'),
                          (264,'  [OK]  Mobile preview','#74dba1'),
                          (352,'  C:\\Projects> _','#f1f1f1')]:
            draw.text((4,y),t,fill=color,font=font)
        overlay = hello.get('pointer')=='overlay-v1'
        if not overlay:
            draw.polygon([(420,270),(420,306),(430,296),(441,315),(448,311),(437,292),(452,292)],fill='white')
        i=0
        while True:
            i+=1
            ws.send(packet(image,dict(epoch='demo',frameId=i,size=image.size,overlay=overlay,protection=0),960))
            assert json.loads(ws.recv(timeout=3))=={'ack':i}
            time.sleep(.1)


def assets():
    ui = ROOT / 'src/ui'
    files = {name: (ui / ('' if name == 'tokens.css' else 'remote-mobile') / name).read_bytes()
             for name in FILES}
    for name, data in files.items():
        if not name.endswith('.png'):
            files[name] = data.replace(b'__NXV__', b'123456789abc')
    for name in ('app.js', 'mobile.css', 'tokens.css'):
        digest = base64.b64encode(hashlib.sha256(files[name]).digest())
        files['index.html'] = files['index.html'].replace(f'__SRI_{name}__'.encode(), digest)
    return files


@contextmanager
def fixture(approve=False):
    files = assets()
    r = Demo()
    r.bridge, r.messages, r.now = r, [], int(time.time())
    r.lock = threading.RLock()
    session = dict(channels={})
    approved = threading.Event()
    if approve:
        approved.set()

    def decide(ticket, allow, write):
        if allow:
            approved.set()
        r.auth.pending.pop(ticket, None)

    r.auth = SimpleNamespace(pending={}, sessions={'demo': session}, decide=decide)

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def reply(self, data, content='application/json', status=200):
            self.send_response(status)
            self.send_header('Content-Type', content)
            self.send_header('Content-Length', str(len(data)))
            self.send_header('X-NX', '2')
            self.end_headers()
            self.wfile.write(data)

        def do_POST(self):
            self.rfile.read(int(self.headers.get('Content-Length', 0)))
            if self.path == '/v2/pair' and not approved.is_set():
                r.auth.pending['demo'] = True
                self.reply(b'{"id":"demo","ok":false}')
            else:
                self.reply(b'{"ok":true}')

        def do_GET(self):
            path = urlsplit(self.path).path
            if path == '/v2/session':
                if approved.is_set():
                    self.reply(b'{"route":"wifi","csrf":"demo","write":true}')
                else:
                    self.reply(b'{"authorization":"missing"}', status=403)
            elif path == '/v2/status':
                self.reply(json.dumps(r.status()).encode())
            else:
                name = path.split('/')[-1] or 'index.html'
                if name in files:
                    self.reply(files[name], mimetypes.guess_type(name)[0] or 'application/octet-stream')
                else:
                    self.send_error(404)

    def channel(ws):
        path = ws.request.path
        if path not in ('/v2/control', '/v2/frames') or not approved.is_set():
            return
        ws.session = session
        try:
            hello = json.loads(ws.recv(timeout=5))
            with r.lock:
                session['channels'][path] = ws
            if path == '/v2/control':
                r.control(ws)
            else:
                r.frames(ws, hello)
        except ConnectionClosed:
            pass
        finally:
            with r.lock:
                if session['channels'].get(path) is ws:
                    del session['channels'][path]

    with tempfile.TemporaryDirectory() as folder, serve(channel, '127.0.0.1', 0) as server:
        r.paths = SimpleNamespace(data=Path(folder), resources=Path(os.getenv('NX_BUILD_ROOT', ROOT/'_wip/build'))/'resources')
        r.origin = 'http://127.0.0.1:' + str(server.socket.getsockname()[1])
        r.url = r.origin + '/#pair=demo'
        websocket = server.handler

        def dispatch(sock, addr):
            with sock:
                sock.settimeout(5)
                try:
                    prefix = sock.recv(128, socket.MSG_PEEK)
                except TimeoutError:
                    return
                if prefix.startswith((b'GET /v2/control ', b'GET /v2/frames ')):
                    sock.settimeout(None)
                    websocket(sock, addr)
                elif prefix:
                    Handler(sock, addr, server)

        server.handler = dispatch
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield r
        finally:
            server.shutdown()
            thread.join()
            for ws in list(session['channels'].values()):
                ws.close()
