"""Trusted Chrome touch with an isolated fine-wheel peer."""
from pathlib import Path
import sys

from PIL import Image
from playwright.sync_api import expect

from ui_remote_item208 import browser_session, workspace, touch
from ui_remote_item211 import shoot


def exercise(browser, output):
    with workspace(browser, 'dark', scale=2, batch3=True) as (page, host):
        page.wait_for_timeout(550)
        pad = page.locator('#trackpad')
        eyes = page.locator('#seamEyes')
        bounds = pad.bounding_box()
        y = bounds['y'] + bounds['height']*.62
        event = touch(page)

        def wheels():
            return [m['wheelDelta'] for m in host.messages if m['type']=='wheel']

        for x, side in [(10,None),(380,None),(57,'left'),(333,'right')]:
            event('Start', (x,y))
            assert pad.get_attribute('data-edge-scroll') == side
            event('Cancel')

        event('Start', (57,y))
        event('Move', (57,y+20))
        page.wait_for_timeout(160)
        expect(pad).to_have_attribute('data-edge-scroll','left')
        wave = shoot(page)
        event('End')
        event('Start', (220,y))
        event('Move', (315,y+48))
        page.wait_for_timeout(190)
        gaze = page.evaluate('''()=>{
          const g=document.querySelector('.seam-eyes-gaze');
          const m=new DOMMatrix(getComputedStyle(g).transform);
          const bounds=[...g.querySelectorAll('span')].map(e=>e.getBoundingClientRect());
          return [m.m41,m.m42,bounds.every(r=>r.top>stage.getBoundingClientRect().bottom &&
            r.bottom<bar.getBoundingClientRect().top),bounds[1].width/bounds[0].width];
        }''')
        assert 8 <= gaze[0] <= 11.5 and 3.5 <= gaze[1] <= 4.5 and gaze[2] and gaze[3]>1.08, gaze
        photos = [shoot(page)]
        event('End')
        page.wait_for_timeout(260)
        expect(eyes).to_have_attribute('data-pose','track_gaze')
        page.wait_for_timeout(600)
        expect(eyes).not_to_have_attribute('data-pose','track_gaze')
        page.evaluate('''async()=>{
          const url=performance.getEntriesByType('resource').find(e=>e.name.includes('/surface.js?')).name;
          window.actor=(await import(url)).character(document.querySelector('#screen'));
        }''')
        for name in ['confused','wink','sleepy','locked_rest','happy_arc']:
            if name=='locked_rest':
                page.evaluate("bar.dataset.pillMood='lock'")
            else:
                page.evaluate("name=>actor.react(name)",name)
            expect(eyes).to_have_attribute('data-pose',name)
            page.wait_for_timeout(145)
            photos.append(shoot(page))
            if name=='locked_rest':
                page.evaluate('delete bar.dataset.pillMood')
        if output:
            assert wave.size==(780,1688)
            result=Image.new('RGB',(1560,1688))
            result.paste(wave)
            top=round(page.locator('#bar').bounding_box()['y']*2)-148
            for i,photo in enumerate(photos):
                result.paste(photo.crop((0,top,780,top+282)),(780,i*282))
            result.save(output/'16-dot-wave-scroll-and-eyes.png')

        cdp = page.context.new_cdp_session(page)
        page.evaluate("trackpad.addEventListener('pointerdown',e=>window.t0=performance.timeOrigin+e.timeStamp)")
        def stroke(interval):
            before=len(wheels())
            cdp.send('Input.dispatchTouchEvent',dict(type='touchStart',touchPoints=[dict(x=333,y=y,id=1)]))
            start=page.evaluate('t0')
            for i in range(1,6):
                cdp.send('Input.dispatchTouchEvent',dict(type='touchMove',
                    touchPoints=[dict(x=333,y=y+i*14,id=1)],timestamp=(start+i*interval)/1000))
            cdp.send('Input.dispatchTouchEvent',dict(type='touchEnd',touchPoints=[],
                timestamp=(start+6*interval)/1000))
            page.wait_for_timeout(105)
            return sum(wheels()[before:])

        slow=stroke(135)
        fast=stroke(17)
        assert fast>slow*1.7 and slow>0, (slow,fast)
        at=len(wheels())
        page.wait_for_timeout(630)
        tail=wheels()[at:]
        assert len(tail)>=5 and min(tail)>0 and sum(tail[:3])>2*sum(tail[-3:]), tail
        stroke(17)
        event('Start',(195,y))
        count=len(wheels())
        page.wait_for_timeout(220)
        assert len(wheels())==count
        event('Cancel')
        print('Gaze dx/dy, contained, perspective',gaze,'slow/fast',slow,fast,'tail',tail,'braked')


if __name__=='__main__':
    with browser_session(sys.argv[1]) as chrome:
        exercise(chrome, Path(sys.argv[2]) if len(sys.argv)>2 else None)
