"""Loopback touch routing. The terminal and lease are synthetic."""
import os
from pathlib import Path
from ui_remote_mobile_checks import browser_session,fixture


def run(browser,w,h):
    with fixture(True) as remote:
        p=browser.new_page(viewport=dict(width=w,height=h),is_mobile=True,has_touch=True)
        p.set_default_timeout(5000)
        errors=[]
        p.on('pageerror',lambda error: errors.append(str(error)))
        p.add_init_script("""window.WebSocket=class extends WebSocket {
            constructor(...args){super(...args);if(args[0].endsWith('/control'))window.socket=this}
        }""")
        c=p.context.new_cdp_session(p)
        def touch(kind,*points):
            c.send('Input.dispatchTouchEvent',dict(type='touch'+kind,
                touchPoints=[dict(x=x,y=y,id=i+1) for i,(x,y) in enumerate(points)]))
            p.wait_for_timeout(65)
        def events():
            return [(m['type'],m.get('value')) for m in remote.messages
                    if m['type'] in ('wheel','move','tap','mouse_down','mouse_up','key','text')]
        def only(n,kind):
            result=events()[n:]
            assert result and {k for k,v in result}=={kind},(w,h,result,kind)
            return result
        p.goto(remote.url)
        p.tap('#pick')
        p.tap('#choices [data-target=fixture]')
        p.wait_for_selector('#keyboard:enabled')
        p.tap('#keyboard')
        p.wait_for_selector('#systemText:focus')
        draft='保留在手机'
        c.send('Input.insertText',dict(text=draft))
        p.wait_for_selector('#commitText:enabled')
        p.press('#systemText','Enter')
        assert p.is_visible('#trackpad #nxCloud') and not p.locator('#trackpad button').count()
        track=p.locator('#trackpad').bounding_box()
        field=p.locator('#systemBar').bounding_box()
        assert track['height']>0 and track['y']+track['height']<=field['y']+.5,(track,field)
        x,y=track['x']+track['width']/2,track['y']+track['height']/2
        # Crossing from the pad onto a live input button cancels the gesture.
        button=p.locator('#commitText').bounding_box()
        send=(button['x']+button['width']/2,button['y']+button['height']/2)
        touch('Start',(x,y),send)
        touch('End')
        assert not events(),('mixed contact',events())
        touch('Start',(x,y))
        touch('End')
        touch('Start',(x-24,y),(x+24,y))
        touch('End')
        assert events()==[('tap','left'),('tap','right')],events()

        # The entire pad, including both edges, moves the pointer.
        left,right=track['x']+24,track['x']+track['width']-24
        for edge in (left,right):
            n=len(events())
            touch('Start',(edge,y))
            touch('Move',(x,y))
            touch('End')
            only(n,'move')
        # Long-press followed by movement owns one drag until release.
        n=len(events())
        touch('Start',(x,y))
        p.wait_for_selector('#trackpad.drag-on')
        touch('Move',(x+35,y))
        touch('End')
        assert [k for k,_ in events()[n:]]==['mouse_down','move','mouse_up'],events()[n:]
        assert not p.is_visible('#trackpad.drag-on')

        dy=min(14,track['height']/4)
        n=len(events())
        touch('Start',(x-28,y+dy),(x+28,y+dy))
        touch('Move',(x-28,y+dy-35),(x+28,y+dy-35))
        touch('Move',(x-28,y+dy-50),(x+28,y+dy-50))
        touch('End')
        assert all(v<0 for k,v in only(n,'wheel'))
        n=len(events())
        touch('Start',(x-24,y),(x+24,y))
        touch('Move',(x-24,y+35),(x+24,y+35))
        touch('Cancel')
        assert all(v>0 for k,v in only(n,'wheel'))
        n=len(events())
        # Browser dispatches a parallel swipe one contact at a time, including
        # when the fingers are staggered rather than sitting side by side.
        touch('Start',(x-10,y+dy),(x+10,y-dy))
        touch('Move',(x-10,y+dy-36),(x+10,y-dy-36))
        touch('End')
        only(n,'wheel')

        # Single-finger swipes on the actual picture scroll, not pointer moves.
        b=p.locator('#plane').bounding_box()
        u,v=b['x']+b['width']/2,b['y']+b['height']/2
        n=len(events())
        touch('Start',(u,v))
        touch('Move',(u,v+35))
        touch('End')
        only(n,'wheel')
        # Both surfaces zoom locally without leaking wheel or button events.
        n=len(events())
        for cx,cy in ((x,y),(u,v)):
            before=p.locator('#plane').bounding_box()['width']
            touch('Start',(cx-16,cy),(cx+16,cy))
            touch('Move',(cx-32,cy),(cx+32,cy))
            touch('End')
            assert p.locator('#plane').bounding_box()['width']>before*1.5
        assert len(events())==n,events()[n:]
        assert p.is_visible('#systemText') and p.input_value('#systemText')==draft
        assert not [e for e in events() if e[0] in ('key','text')], events()
        touch('Start',(x-24,y),(x+24,y))
        touch('Move',(x-24,y-30),(x+24,y-30))
        only(n,'wheel')
        n=len(events())
        p.evaluate("socket.onmessage({data:JSON.stringify({type:'revoked'})})")
        p.wait_for_selector('#keyboard:disabled',state='attached')
        touch('Move',(x-24,y-60),(x+24,y-60))
        touch('End')
        p.eval_on_selector('#commitText','button=>button.click()')
        p.wait_for_timeout(100)
        assert len(events())==n and p.is_hidden('#systemText'),events()[n:]
        assert not errors, errors
        print(w,h,'passed',flush=True)
        p.close()


if __name__=='__main__':
    with browser_session(Path(os.environ['NX_BROWSER'])) as browser:
        for width,height in ((320,568),(480,320),(568,320),(390,844),(844,390)):
            run(browser,width,height)
