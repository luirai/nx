"""Static pre-generation baseline. Use '-' for either checked-out tree."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
ETS = 'entry/src/main/ets/'
EXCEPTIONS = {'v2/notifications/query', 'v2/notifications/resolve'}


def reader(root, rev):
    if rev == '-':
        return lambda path: (root / path).read_text(encoding='utf-8')
    sha = subprocess.check_output([
        'git', '-C', str(root), 'rev-parse', '--verify', '--end-of-options', rev + '^{commit}'
    ]).decode().strip()

    def read(path):
        return subprocess.check_output(['git', '-C', str(root), 'show', sha + ':' + path]).decode()
    return read


def check(ok, name):
    if not ok:
        raise ValueError(name)


def between(source, start, end):
    _, found, tail = source.partition(start)
    check(found and end in tail, start)
    return tail.partition(end)[0]


def baseline(read, mobile):
    contract = json.loads(read('contracts/routes.json'))
    http, ws = contract['http'], contract['ws']
    paths = {r['path'] for r in http + ws}
    check(contract['schema'] == 1 and len(paths) == 15 and len(http) == 13 and len(ws) == 2,
          'v018 route set')
    server = read('rust/crates/nx-relay/src/server.rs')
    rows = re.findall(r'\("(GET|POST)", "(v2/[^"]+)", (\d+)\)',
                      between(server, 'const HTTP_ROUTES:', '];'))
    check(sorted(rows) == sorted((r['method'], r['path'], str(r['maxRelayEnvelopeBytes']))
                                 for r in http), 'relay HTTP')
    for route in http:
        body = 0 if route['method'] == 'GET' else route['maxRelayEnvelopeBytes']
        check(route['maxRelayHttpBytes'] == body, 'relay HTTP body ' + route['path'])
    sockets = re.findall(r'"(v2/[^"]+)"', between(server, 'const WS_ROUTES:', '];'))
    check(sorted(sockets) == sorted(r['path'] for r in ws), 'WS')
    check([r['path'] for r in ws if r.get('requiresControl') is True] == ['v2/frames'],
          'frames requires control')
    status = json.loads(between(server, 'const ALLOWED_RESULT_STATUS:', '];').split('=')[-1] + ']')
    check(status == contract['relay']['allowedResultStatus'] and 429 not in status
          and all(429 not in r['allowedStatus'] for r in http), 'inner status')

    desk = read('rust/crates/nx-desktop/src/mobile_http.rs')
    dispatch = between(desk, 'fn direct_request(', 'let input = Dispatch')
    direct = set(re.findall(r'Some\("[^"]+"\) => "/(v2/[^"]+)"', dispatch))
    declared = {r['path'] for r in http if 'direct' in r['carriers']}
    check(len(declared) == 6 and direct - declared == EXCEPTIONS and not declared - direct,
          'direct exception delta')
    py = read('src/nx/remote_routes.py').partition('def dispatch(')[2]
    check(set(re.findall(r"'/v2/([^']+)'", py)) == {
        'pair', 'session', 'status', 'control', 'frames', 'accounts/switch',
        'resume/toggle', 'auto-relay/toggle'}, 'python subset')

    transport = mobile(ETS + 'net/Transport.ets')
    actions = mobile(ETS + 'net/Actions.ts')
    web = '\n'.join(read('src/ui/remote-mobile/' + x + '.js') for x in ('app', 'control', 'relay'))
    for route in http:
        clients = ['web', 'nx-hm']
        if route['path'] == 'v2/windows':
            clients = []
        elif route['path'] == 'v2/providers/refresh':
            clients = ['web']
        elif route['path'] in EXCEPTIONS | {'v2/ledger/query'}:
            clients = ['nx-hm']
        check(route['clients'] == clients, 'clients ' + route['path'])
        for client, source in [('nx-hm', transport + actions), ('web', web)]:
            if client in route['clients']:
                check("'" + route['path'][3:] + "'" in source, client + ' ' + route['path'])

    session = desk.rpartition('"/v2/session" =>')[2].partition('"/v2/status" =>')[0]
    caps = set(re.findall(r'"(\w+)"', session))
    expected = set('sustainedMouse extendedKeys customKeys middleButton xButtons horizontalWheel '
                   'fineWheel cumulativeWheel dragWheel multiClick ledgerV1 noticeFeedV1 '
                   'relayPreviewV1 fileUpload uploadResume'.split())
    check(expected <= caps, 'session capabilities ' + str(expected - caps))
    interface = between(mobile(ETS + 'sync/Contract.ts'), 'interface Capabilities {', '}')
    keys = re.findall(r'(\w+)\?: boolean', interface)
    consumed = {'ledgerV1', 'noticeFeedV1', 'relayPreviewV1', 'fileUpload', 'uploadResume'}
    check(len(keys) == 5 and set(keys) == consumed, 'capability ' + str(set(keys) ^ consumed))
    check('response.responseCode===429' in transport and 'throw new Fault(409)' in transport,
          'HM errors')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('hm', type=Path)
    parser.add_argument('desktop_rev')
    parser.add_argument('hm_rev')
    args = parser.parse_args()
    try:
        baseline(reader(ROOT, args.desktop_rev), reader(args.hm, args.hm_rev))
    except (ValueError, KeyError, TypeError, OSError, subprocess.CalledProcessError) as exc:
        sys.exit(f'contract mismatch: {exc}')
    print('baseline OK; direct exceptions:', sorted(EXCEPTIONS))
