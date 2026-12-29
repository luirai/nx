import hashlib

FILES = ('index.html','tokens.css','mobile.css','app.js','relay.js','control.js','window.js','media.js','rtc.js','viewport.js','surface.js','hand-rig.js','keyboard.js','icons.js','shortcuts.js','files.js','notifications.js','vendor.js','manifest.webmanifest','nx-icon-32.png','nx-icon-180.png','nx-icon-192.png','nx-icon-512.png')

# Reviewed source pin shared with tools/nx-relay/server.mjs. The delivery
# version and SRI are derived later and cannot detect truncated source files.
SOURCE_SHA256 = 'a5cb0de630944a9880432367c835377abae2d7a0446c549af3dcf5db244e5b03'


def source_digest(files):
    digest = hashlib.sha256()
    for name in sorted(FILES):
        data = files[name]
        if not name.endswith('.png'):
            data = data.replace(b'\r\n', b'\n')
        digest.update(name.encode()+b'\0'+data+b'\0')
    return digest.hexdigest()


if __name__ == '__main__':
    from pathlib import Path
    ui = Path(__file__).resolve().parents[1]/'ui'
    print(source_digest({n:(ui/('' if n=='tokens.css' else 'remote-mobile')/n).read_bytes() for n in FILES}))
