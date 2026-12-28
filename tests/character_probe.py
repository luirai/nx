"""Test-only sampler clock for the real mobile surface. Never shipped with the UI."""


def instrument(source):
    hook = 'const pose=sampleCharacter(state,now);'
    assert source.count(hook) == 1
    return source.replace(hook, """
      if(transfer&&window.holdNext&&state.serial!==window.previousHold){
        window.holdNext=false;
        window.heldSwitch={serial:state.serial,ms:0,action:state.action};
      }
      const held=window.heldSwitch;
      const paused=held?.serial===state.serial;
      const at=paused?state.since+held.ms:now;
      const pose=sampleCharacter(state,at);
      window.rigFrame={...pose,ms:at-state.since};
      if(window.recordRig)recordRig.push(rigFrame);
      if(paused){
        held.sample=t=>sampleCharacter(state,state.since+t);
        held.play=()=>{if(state.serial===held.serial)state={...state,since:performance.now()-held.ms};window.heldSwitch=null};
      }
    """)


def probe_route(route):
    response = route.fetch()
    route.fulfill(response=response, body=instrument(response.text()))


def hold_next_switch(page):
    page.evaluate('()=>{window.previousHold=window.heldSwitch?.serial;window.heldSwitch=null;window.holdNext=true}')


def seek(page, ms):
    return page.evaluate("""async ms=>{
      heldSwitch.ms=ms;
      for(let i=0;i<5;i++){
        await new Promise(requestAnimationFrame);
        if(rigFrame.serial===heldSwitch.serial&&Math.abs(rigFrame.ms-ms)<.001)return rigFrame;
      }
      throw Error('No owned pose at '+ms+' ms, got '+rigFrame.mode+' '+rigFrame.ms);
    }""", ms)


def ink(page, theme):
    result = page.evaluate("""()=>{
      const canvas=document.querySelector('#characterHands'),ctx=canvas.getContext('2d');
      const {width:w,height:h}=canvas,pixels=ctx.getImageData(0,0,w,h).data;
      let n=0,sum=0,first=h,last=0,rgb=null;
      for(let i=0;i<pixels.length;i+=4){
        if(pixels[i+3]!==255)continue;
        const y=Math.floor(i/4/w);
        first=Math.min(first,y);last=Math.max(last,y);
        sum+=i/4%w;n++;
        if(!rgb||pixels[i]<rgb[0])rgb=[...pixels.slice(i,i+3)];
      }
      return {n,rgb,x:sum/n/devicePixelRatio,first:first/devicePixelRatio,last:last/devicePixelRatio};
    }""")
    assert result['n'] > 80, result
    expected = [5, 5, 7] if theme == 'dark' else [0, 0, 0]
    assert all(abs(x-y) <= 1 for x, y in zip(result['rgb'], expected)), result
    return result
