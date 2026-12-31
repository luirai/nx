import hashlib
import json
from pathlib import Path

MOBILE = json.loads(Path(__file__).with_name('mobile.json').read_text(encoding='utf-8'))
FILES = tuple(MOBILE['files'])
SOURCE_SHA256 = MOBILE['source_sha256']


def source_digest(files):
    digest = hashlib.sha256()
    for name in sorted(FILES):
        data = files[name]
        if not name.endswith('.png'):
            data = data.replace(b'\r\n', b'\n')
        digest.update(name.encode()+b'\0'+data+b'\0')
    return digest.hexdigest()


if __name__ == '__main__':
    ui = Path(__file__).resolve().parents[1]/'ui'
    print(source_digest({n:(ui/('' if n=='tokens.css' else 'remote-mobile')/n).read_bytes() for n in FILES}))
