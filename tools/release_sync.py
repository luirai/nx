"""Check both release trees, or regenerate local files and optionally Harmony."""
import argparse
import ast
from contextlib import redirect_stdout
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[1]
VERSION = r'(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}'
HM_APP = 'AppScope/app.json5'
WORKSPACE = 'rust/Cargo.toml'
DESKTOP = 'rust/crates/nx-desktop/Cargo.toml'
LOCK = 'rust/Cargo.lock'
FIELDS = {
    'tools/build_assets/version.py': ('APP_VERSION', r'^APP_VERSION\s*=\s*"([^"]*)"'),
    'src/ui/remote-mobile/index.html': ('mobileVersion', r'<span id="mobileVersion">v([^<]*)</span>'),
    'src/ui/demo.js': ('nextVersion', r'if\(window\.NX_CONFIG\.version==="2\.4\.6"\)return "([^"]*)"'),
}


def unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f'duplicate key {key}')
        result[key] = value
    return result


def release():
    data = json.loads((ROOT / 'version.json').read_bytes(), object_pairs_hook=unique)
    if (not isinstance(data, dict) or set(data) != {'schema', 'version', 'harmonyVersionCode'}
            or type(data['schema']) is not int or data['schema'] != 1
            or not isinstance(data['version'], str) or not re.fullmatch(VERSION, data['version'])
            or type(data['harmonyVersionCode']) is not int or data['harmonyVersionCode'] <= 0):
        raise ValueError('invalid version.json')
    return data['version'], data['harmonyVersionCode']


# Tokenize the manifest dialect without exposing strings or comments to substitution.
TOKEN = re.compile(r'''(?:\s+|//[^\r\n]*|/\*.*?\*/)|("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|'''
                   r'''[a-zA-Z_$][\w$]*|-?[0-9]+(?:\.[0-9]+)?|[{}:,\[\]])''', re.S)


def manifest(text):
    tokens = []
    pos = 0
    while pos < len(text):
        match = TOKEN.match(text, pos)
        if not match:
            raise ValueError(f'invalid JSON5 at {pos}')
        if match[1]:
            tokens.append((match[1], match.span(1)))
        pos = match.end()
    # Convert comments, quoted strings, bare keys and trailing commas to JSON.
    normalized, spans, depth, in_app = [], {}, 0, False
    for i, (token, span) in enumerate(tokens):
        following = tokens[i + 1][0] if i + 1 < len(tokens) else None
        if token == ',' and following in ('}', ']'):
            continue
        if token.startswith("'"):
            token = json.dumps(ast.literal_eval(token))
        if following == ':':
            key = json.loads(token) if token.startswith('"') else token
            token = json.dumps(key)
            if depth == 1:
                in_app = key == 'app'
            elif depth == 2 and in_app and key in ('versionName', 'versionCode'):
                spans[key] = tokens[i + 2][1]
        depth += int(token in ('{', '[')) - int(token in ('}', ']'))
        normalized.append(token)
    data = json.loads(' '.join(normalized), object_pairs_hook=unique)
    if data['app']['bundleName'] != 'cn.lumierex.nx' or len(spans) != 2:
        raise ValueError('expected nx app and both Harmony version fields')
    return data, spans


def harmony(root, version, code):
    root = root.resolve()
    path = root / HM_APP
    if not (root / '.git').exists() or path.resolve() != path:
        raise ValueError('expected nx-hm checkout root')
    sha = subprocess.check_output(['git', '-C', str(root), 'rev-parse', '--verify', 'HEAD^{commit}'],
                                  text=True).strip()
    if os.environ.get('HM_SHA', sha) != sha:
        raise ValueError('nx-hm HEAD differs from HM_SHA')
    subprocess.run(['git', '-C', str(root), 'cat-file', '-e', sha + ':' + HM_APP], check=True)
    text = path.read_bytes().decode()
    data, spans = manifest(text)
    expected = {'versionName': version, 'versionCode': code}
    changes = []
    for key in sorted(spans, key=spans.get, reverse=True):
        actual = data['app'][key]
        if type(actual) is not type(expected[key]) or actual != expected[key]:
            changes.append(('nx-hm/' + HM_APP, 'app.' + key, expected[key], actual))
            start, end = spans[key]
            text = text[:start] + json.dumps(expected[key]) + text[end:]
    data['app'].update(expected)
    if manifest(text)[0] != data:
        raise ValueError('unexpected Harmony manifest changes')
    return path, text, changes


def read(name):
    return (ROOT / name).read_bytes().decode()


def replace_field(text, pattern, value, name, field, changes):
    matches = list(re.finditer(pattern, text, re.M))
    if len(matches) != 1:
        raise ValueError(f'{name} {field}: expected one field, found {len(matches)}')
    match = matches[0]
    if match[1] != value:
        changes.append((name, field, value, match[1]))
    return text[:match.start(1)] + value + text[match.end(1):]


def local_versions(version, changes):
    updates = {}
    for name, (field, pattern) in FIELDS.items():
        updates[name] = replace_field(read(name), pattern, version, name, field, changes)
    for name, section in [(WORKSPACE, 'workspace.package'), (DESKTOP, 'package')]:
        pattern = r'^\[' + re.escape(section) + r'\][^\[]*?^version\s*=\s*"([^"]*)"'
        updates[name] = replace_field(read(name), pattern, version, name, section + '.version', changes)
    workspace = tomllib.loads(updates[WORKSPACE])['workspace']
    members = {tomllib.loads(read('rust/' + member + '/Cargo.toml'))['package']['name']
               for member in workspace['members']}
    found = set()
    parts = re.split(r'(?=^\[\[package\]\])', read(LOCK), flags=re.M)
    for i in range(1, len(parts)):
        package = tomllib.loads(parts[i])['package'][0]
        name = package['name']
        if name in members and 'source' not in package:
            if name in found:
                raise ValueError(f'{LOCK}: duplicate local package {name}')
            found.add(name)
            parts[i] = replace_field(parts[i], r'^version\s*=\s*"([^"]*)"', version,
                                     LOCK, name + '.version', changes)
    if members != found:
        raise ValueError(f'{LOCK}: missing local packages {sorted(members - found)}')
    updates[LOCK] = ''.join(parts)
    return updates


def render_explorer():
    import build_explorer as builder
    if hasattr(builder, 'render_explorer'):
        return builder.render_explorer()

    # Older builders return HTML but require a Path-like output even for a dry run.
    class MemoryOutput:
        @property
        def parent(self):
            return self

        def mkdir(self, **kwargs):
            pass

        def write_text(self, *args, **kwargs):
            pass

        def resolve(self):
            return None

    with redirect_stdout(io.StringIO()):
        return builder.build_explorer(MemoryOutput())


def previews(version, write, changes):
    target = ROOT / f'ChatGPTnx-v{version}.html'
    pages = sorted(ROOT.glob('ChatGPTnx-v*.html'))
    if write:
        if len(pages) != 1 or pages[0].is_symlink():
            raise ValueError('expected one managed offline preview')
        old = pages[0]
        match = re.fullmatch(r'ChatGPTnx-v(' + VERSION + r')\.html', old.name)
        html = old.read_text(encoding='utf-8')
        if not match or f'<title>nx-v{match[1]} ' not in html or 'function debugSnapshot()' not in html:
            raise ValueError(f'unrecognized offline preview {old.name}')
        return old
    if [p.name for p in pages] != [target.name]:
        changes.append(('.', 'ChatGPTnx-v*.html', [target.name], [p.name for p in pages]))
    cmd = '@echo off\nsetlocal\nstart "" "%~dp0' + target.name + '"\n'
    launcher = ROOT / 'preview.cmd'
    actual = launcher.read_text(encoding='utf-8') if launcher.is_file() else None
    if actual != cmd:
        changes.append(('preview.cmd', 'launcher', cmd, actual))
    if target.is_file():
        expected = render_explorer()
        actual = target.read_text(encoding='utf-8')
        if actual != expected:
            changes.append((target.name, 'rendered SHA256', hashlib.sha256(expected.encode()).hexdigest(),
                            hashlib.sha256(actual.encode()).hexdigest()))


def sync(version, write):
    changes = []
    updates = local_versions(version, changes)
    old = previews(version, write, changes)
    import sync_mobile_assets as assets
    inputs = list(assets.source_paths().values()) + [row[0] for row in assets.PINS]
    missing = [p.relative_to(ROOT).as_posix() for p in inputs if not p.is_file()]
    if missing:
        if write:
            raise ValueError(f'{missing}: missing asset input')
        return changes + [(p, 'asset input', 'file', 'missing') for p in missing]
    files = assets.source_files()
    assets.verify_manifest(files)
    if write:
        for name, text in updates.items():
            path = ROOT / name
            if path.read_bytes() != text.encode():
                path.write_bytes(text.encode())
        files = assets.source_files()
    digest = assets.source_digest(files).encode()
    if write:
        assets.write_pins(digest)
        assets.verify_pins(digest)
        import build_explorer
        target = ROOT / f'ChatGPTnx-v{version}.html'
        build_explorer.build_explorer(target)
        if target != old:
            old.unlink()
        return []
    for path, prefix, suffix in assets.PINS:
        values = re.findall(prefix + rb'(' + assets.HEX + rb')' + suffix, path.read_bytes())
        if values != [digest]:
            changes.append((path.relative_to(ROOT).as_posix(), 'source pin', digest.decode(),
                            [value.decode() for value in values]))
    return changes


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('--check', action='store_true')
    mode.add_argument('--write', action='store_true')
    parser.add_argument('--hm', type=Path)
    parser.add_argument('--write-hm', action='store_true')
    args = parser.parse_args()
    if args.write_hm and not args.write:
        parser.error('--write-hm requires --write')
    if (args.check or args.write_hm) and not args.hm:
        parser.error('--hm is required')
    try:
        version, code = release()
        if args.hm:
            path, text, hm_changes = harmony(args.hm, version, code)
    except (ValueError, OSError, KeyError, TypeError, IndexError, subprocess.CalledProcessError) as exc:
        parser.error(str(exc))
    try:
        changes = sync(version, args.write)
        if args.write_hm and hm_changes:
            path.write_bytes(text.encode())
        if args.check:
            changes.extend(hm_changes)
    except (ValueError, RuntimeError, OSError, KeyError, ImportError, SyntaxError) as exc:
        print(f'release mismatch: {exc}', file=sys.stderr)
        return 1
    for name, field, expected, actual in changes:
        print(f'{name} {field}: expected {expected!r}, actual {actual!r}', file=sys.stderr)
    return int(bool(changes))


if __name__ == '__main__':
    sys.exit(main())
