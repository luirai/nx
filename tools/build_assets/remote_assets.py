import hashlib

FILES = ('index.html','tokens.css','mobile.css','app.js','relay.js','control.js','window.js','media.js','rtc.js','viewport.js','surface.js','ambience-night.js','hand-rig.js','keyboard.js','icons.js','shortcuts.js','files.js','notifications.js','vendor.js','manifest.webmanifest','nx-icon-32.png','nx-icon-180.png','nx-icon-192.png','nx-icon-512.png')

# Reviewed source pin shared with tools/nx-relay/server.mjs. The delivery
# version and SRI are derived later and cannot detect truncated source files.
SOURCE_SHA256 = '2aac8029fb68493a9eb97bf916001c3c67ce95198d92b482cdc9ad5241aebd98'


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
