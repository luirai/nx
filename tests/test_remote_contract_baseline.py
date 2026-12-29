"""Exercise both CLI readers on tiny independent checkouts."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
ETS = 'entry/src/main/ets/'


def put(root, path, text):
    dest = root / path
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text(text, encoding='utf-8')
    return dest


def commit(root):
    for args in (['init', '-q'], ['add', '.'], ['-c', 'user.name=test', '-c', 'user.email=test@example.org',
                                              'commit', '--no-gpg-sign', '-qm', 'fixture']):
        subprocess.run(['git', *args], cwd=root, check=True)


class Baseline(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        local, hm = Path(temp.name) / 'desktop', Path(temp.name) / 'hm'
        cls.hm = hm
        cls.tool = local / 'tools/check_remote_contract.py'
        cls.tool.parent.mkdir(parents=True)
        shutil.copyfile(ROOT / 'tools' / cls.tool.name, cls.tool)
        paths = ['v2/test' + str(i) for i in range(11)] + [
            'v2/notifications/query', 'v2/notifications/resolve']
        http = [dict(path=p, method='POST', maxRelayEnvelopeBytes=10, maxRelayHttpBytes=10,
                     allowedStatus=[200], clients=['web', 'nx-hm'] if i < 11 else ['nx-hm'],
                     carriers=['direct'] if i < 6 else [])
                for i, p in enumerate(paths)]
        cls.routes = put(local, 'contracts/routes.json', json.dumps(dict(
            schema=1, http=http, ws=[dict(path='v2/control'), dict(path='v2/frames', requiresControl=True)],
            relay=dict(allowedResultStatus=[200]))))
        rows = ','.join(f'("POST", "{path}", 10)' for path in paths)
        cls.server = put(local, 'rust/crates/nx-relay/src/server.rs',
                         f'const HTTP_ROUTES: X = [{rows}];\n'
                         'const WS_ROUTES: X = ["v2/control","v2/frames"];\n'
                         'const ALLOWED_RESULT_STATUS: X = [200];')
        dispatch = '\n'.join(f'Some("{p[3:]}") => "/{p}",' for p in paths[:6] + paths[-2:])
        keys = ['noticeFeedV1', 'ledgerV1', 'relayPreviewV1', 'fileUpload', 'uploadResume']
        desktop = keys + ('sustainedMouse extendedKeys customKeys middleButton xButtons '
                          'horizontalWheel fineWheel cumulativeWheel dragWheel multiClick').split()
        put(local, 'rust/crates/nx-desktop/src/mobile_http.rs',
            f'fn direct_request() {dispatch} let input = Dispatch\n'
            f'"/v2/session" => {json.dumps(desktop)}\n"/v2/status" =>')
        put(local, 'src/nx/remote_routes.py', 'def dispatch():\n' + '\n'.join(
            f"'/v2/{p}'" for p in ('pair', 'session', 'status', 'control', 'frames',
                                   'accounts/switch', 'resume/toggle', 'auto-relay/toggle')))
        clients = '\n'.join(repr(path[3:]) for path in paths)
        for name in ('app', 'control', 'relay'):
            put(local, f'src/ui/remote-mobile/{name}.js', clients)
        put(hm, ETS + 'net/Transport.ets', 'if(response.responseCode===429) throw new Fault(409)')
        put(hm, ETS + 'net/Actions.ts', clients)
        cls.caps = put(hm, ETS + 'sync/Contract.ts',
                       'interface Capabilities {\n' + '\n'.join(k + '?: boolean' for k in keys) + '\n}')
        commit(local)
        commit(hm)

    def run_gate(self, code, rev='-'):
        proc = subprocess.run([sys.executable, '-B', self.tool, self.hm, rev, rev],
                              capture_output=True, text=True)
        self.assertEqual(proc.returncode, code, proc.stderr)
        if code:
            self.assertIn('contract mismatch:', proc.stderr)
        else:
            self.assertIn("['v2/notifications/query', 'v2/notifications/resolve']", proc.stdout)

    def test_readers(self):
        self.run_gate(0)
        self.run_gate(0, 'HEAD')

    def test_mutations(self):
        original = self.routes.read_text()
        for field, value in [('method', 'GET'), ('path', 'v2/moved'), ('allowedStatus', [429]),
                             ('clients', []), ('maxRelayHttpBytes', 0), ('requiresControl', False),
                             ('missing', None)]:
            with self.subTest(field=field):
                data = json.loads(original)
                if field == 'missing':
                    data['http'].pop()
                elif field == 'requiresControl':
                    data['ws'][1][field] = value
                else:
                    data['http'][0][field] = value
                self.routes.write_text(json.dumps(data))
                try:
                    self.run_gate(1)
                finally:
                    self.routes.write_text(original)
        caps = self.caps.read_text()
        self.caps.write_text(caps.replace('ledgerV1', 'ledgerV2'))
        try:
            self.run_gate(1)
        finally:
            self.caps.write_text(caps)

    def test_even_matching_inner_429_is_invalid(self):
        original, server = self.routes.read_text(), self.server.read_text()
        data = json.loads(original)
        data['relay']['allowedResultStatus'].append(429)
        self.routes.write_text(json.dumps(data))
        self.server.write_text(server.replace('[200]', '[200,429]'))
        try:
            self.run_gate(1)
        finally:
            self.routes.write_text(original)
            self.server.write_text(server)
