"""Installed Chrome, synthetic transport, real QR pixels and production scanner."""
import base64
import os
from pathlib import Path

from playwright.sync_api import expect
from ui_remote_v011 import CHROME, browser_session, setup, stage
from ui_remote_mobile_phase4 import CATALOG, SESSION, SOCKETS
from ui_remote_mobile_startup import BUILD, HOST, ORIGIN, SAVED, fixture

# One-bit PNG for the local fixture URL with a 43-character dummy ticket.
QR = 'iVBORw0KGgoAAAANSUhEUgAAACkAAAApAQAAAACAGz1bAAABCElEQVR4nGP8z8DAwNDIBCIZGNCoj7L/13IwMLEfTtf8wMDwJeiRqHgDEwOT7AUGBhYG5sy3DAxMzPWiFQ8YmH7a32gXYGD4/+me+P8Gpq/qj3QVGBh/rv/wVegh4/dzXmpKmkyMhbpeOxgYv0+3ZnpzkolFZ9bVAAYmRlmLixoMTF/5X+tuYGD6/0Z7SQQDC9eCe16/fzJ+1Djzq0GRicFL7dIBBib2Z5ytHQxM/yQtXm5gYGHUuW3jvpHpn7aeZgID41fvV27fJZm4tvuk/2Bg+qixVu8FAxP79pxHHAxMf+usNF8wMDH8PXfrBgMTAzNr1wcGxu+PNussV2T4IKKdwt/AiCcIAEmJWIhJAXmjAAAAAElFTkSuQmCC'


PREVIEW = 'iVBORw0KGgoAAAANSUhEUgAAACEAAAAhAQAAAAB/n//CAAAAsElEQVR4nGP8z8DA0MjEAAIo5EdxXQ4GJvb9nB8YmP62WygwMDH8uAGSZWlgYGBibv/xgIHpp9l0AQYm/nuLfzAwfZ1ht4KB6e+NJAkGxm+nP+4VZPr/+4gBAxNj+OMGBiZ2wdcRDEx/44p2MDD9eiZ/gYHx76yd7JqM/79dmqDJ9FHunAADE/veTzcYGL+km75nZGL4kXGCgYmB6coLBsbvT50bHjL9tLj/goERh2sBAsc8G7viH0YAAAAASUVORK5CYII='


def shot(page, name):
    if folder := os.environ.get('NX_ITEM236_SHOTS'):
        Path(folder).mkdir(parents=True, exist_ok=True)
        page.screenshot(path=Path(folder) / (name + '.png'))


def camera(browser):
    ctx, p, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        p.evaluate("""() => {
          window.BarcodeDetector=undefined;
          navigator.mediaDevices.getUserMedia=async()=>{throw new DOMException('denied','NotAllowedError')};
        }""")
        p.tap('#homePair')
        expect(p.locator('#scanMessage')).to_contain_text('权限')
        p.wait_for_timeout(450)
        expect(p.locator('#scanMessage')).to_be_visible()
        shot(p, '02-pair-camera-denied-inline')
        p.fill('#pairLink', 'https://example.invalid/')
        p.evaluate("""()=>Object.defineProperty(window,'isSecureContext',{value:false,configurable:true})""")
        p.tap('#startScan')
        expect(p.locator('#scanMessage')).to_contain_text('HTTPS')
        expect(p.locator('#pairLink')).to_have_value('https://example.invalid/')
        p.fill('#pairLink', '')
        p.route('**/preview.png', lambda r: r.fulfill(body=base64.b64decode(PREVIEW), content_type='image/png'))
        p.route('**/fixture.png', lambda r: r.fulfill(body=base64.b64decode(QR), content_type='image/png'))
        p.evaluate("""async ()=>{
          Object.defineProperty(window,'isSecureContext',{value:true});
          const img=new Image();img.src='/fixture.png';await img.decode();
          const canvas=document.createElement('canvas'),ink=canvas.getContext('2d');
          canvas.width=960;canvas.height=1440;
          const bg=ink.createLinearGradient(0,0,960,1440);
          bg.addColorStop(0,'#40546b');bg.addColorStop(1,'#151924');
          ink.fillStyle=bg;ink.fillRect(0,0,960,1440);
          ink.imageSmoothingEnabled=false;
          window.drawCode=()=>ink.drawImage(img,180,300,600,600);
          const preview=new Image();preview.src='/preview.png';await preview.decode();
          ink.drawImage(preview,180,300,600,600);
          navigator.mediaDevices.getUserMedia=async opts=>{
            window.constraints=opts;
            const media=canvas.captureStream(12);ink.fillRect(0,0,1,1);window.track=media.getVideoTracks()[0];return media;
          };
        }""")
        p.tap('#startScan')
        p.wait_for_function("()=>pairCamera.dataset.state==='scanning'&&scanPreview.videoWidth===960")
        assert p.evaluate("constraints.audio===false&&constraints.video.facingMode.ideal==='environment'")
        p.wait_for_timeout(450)
        shot(p, '01-pair-camera-fallback-live')
        assert p.evaluate("track.readyState==='live'")
        p.evaluate("window.addEventListener('hashchange',()=>window.scanned=true,{once:true});drawCode()")
        p.wait_for_function("()=>window.scanned")
        p.wait_for_function("()=>track.readyState==='ended'")
        assert not errors, errors
    finally:
        ctx.close()


def interrupted(browser):
    ctx, p, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        p.evaluate("""()=>{
          window.BarcodeDetector=undefined;
          navigator.mediaDevices.getUserMedia=()=>new Promise(resolve=>{
            window.finishRequest=()=>{
              const stream=document.createElement('canvas').captureStream(12);
              window.lateTrack=stream.getVideoTracks()[0];
              resolve(stream);
            };
          });
        }""")
        p.tap('#homePair')
        p.wait_for_timeout(450)
        p.evaluate('history.back()')
        p.wait_for_function("()=>pairSheet.inert")
        p.evaluate('finishRequest()')
        p.wait_for_function("()=>lateTrack.readyState==='ended'&&pairCamera.hidden")
        p.evaluate("""()=>{
          navigator.mediaDevices.getUserMedia=async()=>{
            const c=document.createElement('canvas'),media=c.captureStream(12);
            c.getContext('2d').fillRect(0,0,20,20);
            window.liveTrack=media.getVideoTracks()[0];return media;
          };
        }""")
        p.tap('#home')
        p.tap('#scan')
        p.wait_for_function("()=>pairCamera.dataset.state==='scanning'")
        p.wait_for_timeout(420)
        p.evaluate("""()=>{
          const event=(type,x)=>new PointerEvent(type,{pointerType:'mouse',button:0,
            clientX:x,clientY:595,bubbles:true,isPrimary:true,cancelable:true});
          pairTitle.dispatchEvent(event('pointerdown',22));
          window.dispatchEvent(event('pointermove',138));
        }""")
        p.wait_for_function("()=>+getComputedStyle(pairCamera).opacity<.8")
        p.evaluate("window.dispatchEvent(new Event('pointercancel'))")
        p.wait_for_timeout(420)
        assert p.evaluate("getComputedStyle(pairCamera).opacity==='1'&&liveTrack.readyState==='live'")
        p.evaluate("history.back()")
        p.wait_for_function("()=>liveTrack.readyState==='ended'&&pairCamera.hidden")
        expect(p.locator('#connectionSheet')).to_be_visible()
        assert not errors, errors
    finally:
        ctx.close()


def transition(p, button, opening, home):
    p.evaluate("""()=> {
      window.samples=[];
      function frame(){
        const rect=n=>n.getBoundingClientRect();
        samples.push([rect(windowHome).top,rect(stage).height,rect(stage).top,
          +getComputedStyle(pairCamera).opacity,pairCamera.hidden,homeGrip.offsetHeight,
          rect(pairSheet).height,rect(sheetStack).height]);
        window.probe=requestAnimationFrame(frame);
      }
      frame();
    }""")
    p.tap(button)
    p.wait_for_timeout(480)
    frames = p.evaluate("()=>{cancelAnimationFrame(probe);return samples}")
    assert len(frames) > 6 and frames[-1][4] != opening, frames
    active = [f for f in frames if not f[4]]
    assert any(.01 < f[3] < .99 for f in active), frames
    if home:
        assert all(not f[5] and abs(f[6]-f[7]) < 1 for f in active), frames
        a, b = sorted((frames[0][0], frames[-1][0]))
        if b-a > 1:
            assert all(abs(f[0]-(a+(b-a)*f[3])) < 2 for f in active), frames
    else:
        assert all(f[1:3] == frames[0][1:3] for f in frames), frames
        assert len({f[6] for f in active}) == 1, frames
    if opening:
        assert p.evaluate("""()=>{
          const r=startScan.getBoundingClientRect();
          return pairCamera.offsetHeight>80&&startScan.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));
        }""")


def motion(browser, mode, size=None):
    ctx, p, errors = setup(browser, 'dark', reduced_motion='no-preference')
    try:
        p.evaluate("""()=>{navigator.mediaDevices.getUserMedia=async()=>{throw Error()}}""")
        home = mode in ('home', 'nested', 'wide')
        if mode == 'wide':
            p.set_viewport_size({'width': 844, 'height': 390})
        if not home:
            stage(p)
            p.evaluate("()=>{let id=1;setInterval(async()=>feed(await records({id:++id})),450)}")
            p.wait_for_timeout(580)
            if mode == 'full':
                if size:
                    p.set_viewport_size({'width': size[0], 'height': size[1]})
                    p.wait_for_timeout(480)
                p.tap('#fullscreenEnter')
                p.wait_for_selector('#screen.immersive')
                p.wait_for_timeout(460)
                p.tap('#dockGrip')
                p.tap('#extras')
            else:
                p.tap('#more')
            p.tap('#overlaySheet [data-open=connectionSheet]')
        if mode == 'nested':
            p.tap('#home')
        p.wait_for_timeout(480)
        button = '#homePair' if mode in ('home', 'wide') else '#scan'
        if size:
            shell = p.locator('#sheetStack').bounding_box()
        transition(p, button, True, home)
        if size:
            assert p.locator('#sheetStack').bounding_box() == shell
            boxes = p.evaluate("""()=>{
              const rect=n=>n.getBoundingClientRect(), shell=rect(sheetStack);
              return [pairCamera,scanPreview,startScan,scanMessage,pairLink,pairSubmit,pairTitle,
                pairSheet.querySelector('[data-back]')].map(n=>{
                const r=rect(n), parent=rect(pairCamera.contains(n)?pairCamera:pairSheet);
                return {id:n.id, width:r.width,height:r.height,visible:
                  r.width>0&&r.height>0&&r.left>=Math.max(0,shell.left,parent.left)&&
                  r.top>=Math.max(0,shell.top,parent.top)&&r.right<=Math.min(innerWidth,shell.right,parent.right)&&
                  r.bottom<=Math.min(innerHeight,shell.bottom,parent.bottom)&&
                  (n===scanPreview||n===pairCamera||n.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2)))};
              });
            }""")
            assert all(b['visible'] for b in boxes), (size, boxes)
            assert min(boxes[0]['width'], boxes[0]['height']) >= 180, boxes
            assert boxes[2]['height'] == 48 and boxes[4]['height'] == 50, boxes
            expect(p.locator('#scanMessage')).to_contain_text('相机打开失败')
        transition(p, '#pairSheet [data-back]', False, home)
        if size:
            assert p.locator('#sheetStack').bounding_box() == shell
        p.tap(button)
        p.wait_for_timeout(65)
        before, after = p.evaluate("""()=>{
          const opacity=()=>+getComputedStyle(pairCamera).opacity;
          const a=opacity();pairSheet.querySelector('[data-back]').click();return [a,opacity()];
        }""")
        assert abs(before-after) < .03, (before, after)
        p.wait_for_selector('#pairCamera', state='hidden')
        assert not errors, errors
        print(mode, size or '', 'entry, back and reversal passed')
    finally:
        ctx.close()


def settings(browser, theme):
    ctx, p, _ = fixture(browser, mock_socket=False, init=SOCKETS,
                        replies=[(200, dict(SESSION, route='relay', computerId=HOST))])
    try:
        p.route('**/relay.js?v=' + BUILD, lambda r: r.fulfill(content_type='text/javascript', body="""
          export * from './relay.js?fixture';
          export const channel=path=>Object.assign(new WebSocket('/'+path),{applyRouteMode:()=>true});
          export const request=path=>fetch('/v2/'+path).then(r=>r.json());
        """))
        p.route('**/v2/status', lambda r: r.fulfill(json=CATALOG['status']))
        p.emulate_media(color_scheme=theme, reduced_motion='reduce')
        p.set_default_timeout(5000)
        p.goto(ORIGIN + SAVED)
        p.wait_for_function('()=>!!window.ctl')
        p.evaluate('deliver', dict(CATALOG, hostName='工作电脑'))
        p.tap('#home')
        expect(p.locator('.route-heading #reconnectStage')).to_be_visible()
        expect(p.locator('#routeMode button')).to_have_count(4)
        assert p.evaluate("reconnectStage.offsetWidth===44&&reconnectStage.offsetHeight===44")
        p.wait_for_timeout(360)
        shot(p, ('03' if theme == 'dark' else '04') + '-connection-no-orphan-' + theme)
        p.tap('#connectionSheet [data-back]')
        p.tap('#homeSettings')
        p.tap('#shortcuts')
        assert p.evaluate("""()=>{
          const r=n=>n.getBoundingClientRect();
          return restore.closest('.settings-actions')&&r(restore).right<=r(newShortcut).left&&
            r(shortcutsTitle).right<=r(restore).left&&[restore,newShortcut].every(n=>r(n).width===44&&r(n).height===44);
        }""")
        p.wait_for_timeout(360)
        shot(p, ('05' if theme == 'dark' else '06') + '-shortcuts-no-orphan-' + theme)
        p.tap('#newShortcut')
        expect(p.locator('#restore')).to_be_hidden()
        p.tap('#clearShortcut')
        p.tap('#restore')
        p.tap('#cancelRestore')
        expect(p.locator('#restoreConfirm')).to_be_hidden()
        p.tap('#restore')
        p.tap('#confirmRestore')
        expect(p.locator('#restoreConfirm')).to_be_hidden()
        p.tap('#shortcutSheet [data-back]')
        p.tap('#overlaySheet [data-back]')
        p.tap('#home')
        p.evaluate("window.oldSocket=ctl")
        p.tap('#reconnectStage')
        expect(p.locator('#connectionSheet')).to_be_hidden()
        p.wait_for_function('()=>oldSocket.readyState===3')
    finally:
        ctx.close()


if __name__ == '__main__':
    with browser_session(CHROME) as browser:
        camera(browser)
        interrupted(browser)
        for theme in ('dark', 'light'):
            settings(browser, theme)
        for mode in ('home', 'nested', 'wide', 'remote', 'full'):
            motion(browser, mode)
        for size in ((568, 320), (844, 390)):
            motion(browser, 'full', size)
