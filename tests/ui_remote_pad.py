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
        def touch(kind,*points,wait=65):
            c.send('Input.dispatchTouchEvent',dict(type='touch'+kind,
                touchPoints=[dict(x=x,y=y,id=i+1) for i,(x,y) in enumerate(points)]))
            p.wait_for_timeout(wait)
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

        # Latch the mode on touch-down. Crossing the boundary must never swap modes.
        right=track['x']+track['width']
        assert right==p.evaluate('window.innerWidth'),(w,h,track)
        for source,destination in ((track['x']+24,x),(right-45,right-3)):
            n=len(events())
            touch('Start',(source,y))
            touch('Move',(destination,y+28))
            touch('End')
            only(n,'move')
        pad=p.locator('#trackpad')
        pointer=p.locator('#pointer').get_attribute('style')
        for dist,sy,dy in ((1,track['y']+2,33),(44,track['y']+track['height']-2,-33)):
            n=len(events())
            touch('Start',(right-dist,sy))
            assert pad.get_attribute('data-edge-scroll')=='idle'
            touch('Move',(x,sy+dy),wait=20)
            assert pad.get_attribute('data-edge-scroll')==('up' if dy<0 else 'down')
            touch('End')
            assert only(n,'wheel')==[('wheel',-1 if dy<0 else 1)]
            assert pad.get_attribute('data-edge-scroll') is None
            assert p.locator('#pointer').get_attribute('style')==pointer
        if w>h:
            # Preserve the full 44px usable width to the left of the safe area.
            pad.evaluate("e=>e.style.setProperty('--safe-end','21px')")
            n=len(events())
            touch('Start',(right-65,y))
            touch('Move',(right-65,y+33))
            touch('End')
            only(n,'wheel')
            pad.evaluate("e=>e.style.removeProperty('--safe-end')")
        # Neither an edge tap, a hold, nor a second contact may press a mouse button.
        n=len(events())
        touch('Start',(right-16,y))
        touch('End')
        touch('Start',(right-16,y))
        p.wait_for_timeout(480)
        assert not p.is_visible('#trackpad.drag-on')
        touch('Move',(x,y))
        touch('End')
        touch('Start',(right-16,y),(x,y))
        touch('End')
        touch('Start',(right-16,y))
        touch('Cancel')
        assert pad.get_attribute('data-edge-scroll') is None and len(events())==n,events()[n:]
        if w==390:
            # Small samples count toward a notch. A reversal starts at the peak.
            wheel=p.locator('#edgeWheel')
            resting=wheel.evaluate('canvas=>canvas.toDataURL()')
            touch('Start',(right-15,y))
            for dy in (3,5,7):
                touch('Move',(right-15,y+dy))
            assert len(events())==n,events()[n:]
            touch('Move',(right-15,y+8))
            assert only(n,'wheel')==[('wheel',1)]
            for dy in (11,15,19,23,27,31):
                touch('Move',(right-15,y+dy))
            assert only(n,'wheel')==[('wheel',1)]*2
            touch('Move',(right-15,y+23),wait=20)
            assert pad.get_attribute('data-edge-scroll')=='up'
            assert wheel.evaluate('canvas=>canvas.toDataURL()')!=resting
            p.wait_for_timeout(205)
            assert pad.get_attribute('data-edge-scroll')=='idle'
            assert wheel.evaluate('canvas=>canvas.toDataURL()')==resting
            touch('Move',(right-15,y+19))
            touch('Move',(right-15,y+15))
            touch('End')
            assert only(n,'wheel')==[('wheel',1)]*2+[('wheel',-1)]*2

            # Deliver samples in a single task, inside the wheel rate limit.
            # A normal lift keeps one bounded packet. Cancellation discards it.
            for end,values in (('up',[1,2]),('reverse',[1,-1]),('cancel',[1])):
                n=len(events())
                pad.evaluate("""(pad,end)=>pad.addEventListener('pointerdown',e=>{
                    const emit=(kind,dy)=>pad.dispatchEvent(new PointerEvent('pointer'+kind,{
                        pointerId:e.pointerId,clientX:e.clientX,clientY:e.clientY+dy
                    }));
                    for(const dy of [10,36,75,120])emit('move',dy);
                    if(end==='reverse')emit('move',110);
                    emit(end==='cancel'?'cancel':'up',end==='reverse'?110:120);
                },{once:true})""",end)
                touch('Start',(right-15,y))
                touch('End')
                assert only(n,'wheel')==[('wheel',value) for value in values]
                assert pad.get_attribute('data-edge-scroll') is None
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
        # Revoke the control lease during both types of scrolling.
        xs=(right-15,) if w==390 else (x-24,x+24)
        touch('Start',*((cx,y) for cx in xs))
        touch('Move',*((cx,y-30) for cx in xs))
        only(n,'wheel')
        n=len(events())
        p.evaluate("socket.onmessage({data:JSON.stringify({type:'revoked'})})")
        p.wait_for_selector('#keyboard:disabled',state='attached')
        touch('Move',*((cx,y-60) for cx in xs))
        touch('End')
        assert pad.get_attribute('data-edge-scroll') is None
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
