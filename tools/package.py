"""Package the maintained source, build assets and tests."""
from __future__ import annotations
import argparse
import hashlib
import sys
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT/'src'))
from desktop_version import DESKTOP_VERSION as APP_VERSION
RELAY = tuple('tools/nx-relay/'+name for name in (
    'server.mjs','invite.mjs','package.json','package-lock.json','README.md','install.sh',
    'nx-relay.service','Caddyfile.example','nginx.example'))
MOBILE_VENDOR = tuple('tools/mobile-vendor/'+name for name in (
    'package.json', 'package-lock.json', 'build.mjs', 'embla-carousel.LICENSE', 'README.md'))
TOP = RELAY + MOBILE_VENDOR + ('README.md', 'README.en.md', 'USAGE.md', 'CHANGELOG.md', 'LICENSE', '.gitignore', 'accounts.sample.txt',
       'version.json', 'build.cmd', 'setup.cmd', 'start.cmd', 'preview.cmd',
       'tools/build_assets/panel.json', 'tools/build_assets/mobile.json', 'rust/crates/nx-vault/src/settings.json',
       'contracts/routes.json', 'src/ui/remote-mobile/manifest.webmanifest',
       'tests/fixtures/remote_cut2_vectors.json', 'tests/remote_routes_contract.mjs', 'tests/remote_wss_player.mjs',
       'requirements-browser.txt', 'docs/DESIGN.md', 'src/ui/vendor/jsQR.LICENSE', f'ChatGPTnx-v{APP_VERSION}.html',
       'rust/.gitignore', 'rust/Cargo.toml', 'rust/Cargo.lock', 'rust/README.md', 'rust/BENCH_B5.md',
       'rust/crates/nx-desktop/src/updater/public-trust.json')
EXTENSIONS = {'.go', '.mod', '.sum', '.py', '.js', '.cjs', '.mjs', '.css', '.ps1', '.cs', '.cpp', '.ico', '.svg', '.html', '.png', '.rs', '.toml'}

def package(output: Path) -> int:
    files = [ROOT/name for name in TOP]
    for folder in ('src','tests','tools','docs/images','rust/crates'):
        files.extend(p for p in (ROOT/folder).rglob('*')
                     if 'node_modules' not in p.parts and not p.is_relative_to(ROOT/'tools/nx-relay')
                     and p.is_file() and p.suffix in EXTENSIONS)
    files = sorted(set(files),key=lambda p:p.relative_to(ROOT).as_posix())
    if any(not p.is_file() for p in files):
        raise RuntimeError('Required source archive inputs are missing')
    output.parent.mkdir(parents=True,exist_ok=True)
    hashes=[]
    with ZipFile(output,'w',ZIP_DEFLATED) as archive:
        for path in files:
            name=path.relative_to(ROOT).as_posix();data=path.read_bytes()
            if name == 'tools/nx-relay/install.sh':
                data = data.replace(b'\r\n', b'\n')
            archive.writestr(name,data)
            hashes.append(hashlib.sha256(data).hexdigest()+'  '+name)
        archive.writestr('MANIFEST.sha256','\n'.join(hashes)+'\n')
    with ZipFile(output) as archive:
        if archive.testzip() is not None or len(archive.namelist())!=len(files)+1:
            raise RuntimeError('Source archive CRC/count verification failed')
        for name in archive.namelist():
            if name.startswith(('_data/','snapshots/','_wip/','.git/','.venv/','reference/')) or name in {'accounts.txt','auth.json','ChatGPTnx.exe'}:
                raise RuntimeError('Private/runtime/reference data entered source archive')
        for row in hashes:
            digest,name=row.split('  ',1)
            if hashlib.sha256(archive.read(name)).hexdigest()!=digest:
                raise RuntimeError('Source manifest verification failed')
    return len(files)+1

if __name__=='__main__':
    parser=argparse.ArgumentParser();parser.add_argument('--output',required=True,type=Path)
    args=parser.parse_args();print(f'Packaged {package(args.output.resolve())} files, including manifest')
