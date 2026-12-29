"""DPR 2 visual and interaction checks on synthetic desktop and mobile data.

Run with python -B tests/ui_cut2_checks.py <output directory>.
"""
import sys
from pathlib import Path
from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / folder) for folder in ('tests','src','tools')]
from build import panel
from ui_mobile_wire import setup, ART, CATALOG, KEY, mid


def check_confirmation(p, theme, material):
    assert p.locator('.panel-confirm[open]').evaluate("""(dialog,[theme,material])=>{
        const root=document.documentElement;
        const ref=document.createElement('div');
        ref.className='floating-surface';
        dialog.parentElement.append(ref);
        const actual=getComputedStyle(dialog), expected=getComputedStyle(ref);
        const ok=root.dataset.appearance===theme && root.dataset.material===material &&
            actual.backgroundColor===expected.backgroundColor &&
            actual.borderTopColor===expected.borderTopColor &&
            actual.borderTopWidth==='1px' && actual.borderTopStyle==='solid' &&
            actual.backdropFilter===expected.backdropFilter &&
            (actual.backdropFilter!=='none')===(material==='glass');
        ref.remove();
        return ok;
    }""",[theme,material]),(theme,material)


def desktop(b, out):
    p=b.new_page(viewport={'width':312,'height':458},device_scale_factor=2)
    p.set_default_timeout(5000)
    errors=[]
    p.on('pageerror',lambda e:errors.append(str(e)))
    def show(page):
        p.goto((out/'panel.html').as_uri()+'?appearance='+theme+'&open='+page)
        p.wait_for_function('window.NX_CASE_READY')
        p.wait_for_timeout(300)
    def click(action):
        p.locator('[data-action="'+action+'"]:visible').first.click()
    def snap(name):
        if name in ('vault','revealed'):p.locator('#vault-details').evaluate("n=>n.scrollIntoView({block:'center'})")
        p.mouse.move(0,0)
        p.wait_for_timeout(285)
        assert p.evaluate("""()=>{
            const s=document.querySelector('.sheet-body');
            return app.clientWidth===312&&app.clientHeight===458&&s.scrollWidth===s.clientWidth&&
                    !/显示|隐藏|\uFFFD/.test(s.innerText)&&
                    [...s.querySelectorAll('.transfer-eye,.vault-line .tool')].every(n=>{
                            const r=n.getBoundingClientRect();return r.width>=32&&r.height>=32&&n.querySelector('svg');
                    })
        }"""),name
        p.screenshot(path=out/(theme+'-'+name+'.png'))
        if name in ('single','plain','vault'):
            check_surface(name,'glass')
    def check_surface(name,material):
        reference={'single':'.account-target','plain':'.transfer-mode','vault':'.detail-reset'}[name]
        target='.detail-vault.is-open' if name=='vault' else '.transfer-group'
        assert p.evaluate("""([ref,target,material])=>{
            const surface=n=>{
                const s=getComputedStyle(n);
                return [s.backgroundColor,s.backgroundImage,s.boxShadow].join('|');
            };
            const cards=[...document.querySelectorAll(target)];
            const native=document.querySelector(ref);
            return document.documentElement.dataset.material===material &&
                cards.length===(target==='.transfer-group'?2:1) &&
                cards.every(n=>surface(n)===surface(native));
        }""",[reference,target,material]),(theme,material,name)
    for theme in ['light','dark']:
        show('data-export');snap('export')
        p.fill('#backup-password','testdemo')
        p.fill('#backup-confirm','testdemo')
        p.locator('[data-target=backup-password]').click()
        assert p.locator('#backup-password').get_attribute('type')=='text'
        p.locator('[data-value="plaintext"]').click();snap('plain')
        assert not p.input_value('#backup-password')
        click('export-save');snap('confirm')
        check_confirmation(p,theme,'glass')
        p.locator('.panel-confirm [value=cancel]').click()
        assert p.locator('.transfer-passwords').evaluate('n=>!!n.closest("[inert]")')
        click('export-pick');snap('pick')
        p.locator('.sheet-foot [data-action=export-pick]').click()
        click('export-save')
        p.locator('.panel-confirm [value=confirm]').click()
        p.get_by_text('nx.json',exact=True).wait_for()
        show('account-transfer&scenario=account-no-credential')
        assert not p.locator('[data-action=account-transfer-credential]').count()
        snap('missing')
        show('account-transfer');snap('single')
        click('account-transfer-credential');snap('credential')
        p.locator('.panel-confirm [value=cancel]').click()
        click('account-transfer-update');snap('update')
        p.fill('#account-json','{}')
        click('account-fill-open');snap('edit')
        assert not p.input_value('#account-json')
        p.fill('#account-password','demo')
        p.locator('[data-target=account-password]').click()
        p.locator('.transfer-drawer:not([inert]) [data-action=account-transfer-cancel]').click()
        assert not p.input_value('#account-password') and p.locator('#account-password').get_attribute('type')=='password'
        click('account-fill-open');click('account-fill-clipboard')
        p.wait_for_function("()=>document.querySelector('#account-password').value.length>0")
        p.evaluate('nxHidden()')
        assert not p.input_value('#account-password')
        show('detail&expand=vault');snap('vault')
        click('vault-reveal');snap('revealed')
        show('data-import');snap('import')
        click('import-file');snap('unlock')
        p.fill('#backup-unlock','nx-demo-2026');click('import-unlock')
        p.locator('[data-action=import-start]').wait_for()
        show('data-import&flow=import-json');click('import-file')
        p.locator('[data-action=import-start]').wait_for()
        assert not p.locator('#backup-unlock').count()
        show('data-import&flow=import-plaintext');click('import-file');snap('review')
        show('data-export')
        p.evaluate("NXPreview.notify('账号已切换，原任务未通过接续检查，请手动继续。')")
        snap('feedback')
        assert p.locator('.status-notification .status-text').evaluate("e=>e.scrollHeight===e.clientHeight&&e.clientHeight===40")
        p.wait_for_timeout(4400)
        assert not p.locator('.status-notification:visible').count()
        for name,page in [('single','account-transfer'),('plain','data-export'),('vault','detail&expand=vault')]:
            show(page+'&material=solid')
            if name=='plain':
                p.locator('[data-value="plaintext"]').click()
                p.wait_for_timeout(300)
            check_surface(name,'solid')
            if name=='plain':
                click('export-save')
                check_confirmation(p,theme,'solid')
                p.locator('.panel-confirm [value=cancel]').click()
        assert not errors,errors
        print(theme,'desktop passed')

    p.close()


def mobile(b, out):
    for theme in ['dark','light']:
        ctx,p,errors=setup(b,theme,window_art=ART,reduced_motion='no-preference')
        p.set_default_timeout(5000)
        editor=dict(CATALOG['windows'][0],appKey=KEY,ratioSavable=True,ratioResizable=True,
                geometryRev=3,visibleWidth=900,visibleHeight=1400,logicalWidth=900,logicalHeight=1400,
                resizeWidth=900,resizeHeight=1400,resizedByRemote=True)
        catalog=dict(CATALOG,continuity='v1',ratioV1=True,ratioRevision=0,ratioPrefs={},windows=[editor])
        p.evaluate('deliver',catalog)
        p.locator('#choices [data-target=editor]').tap()
        p.wait_for_function('()=>!!window.hello')
        p.evaluate("async id=>feed(await records({id,shape:[900,1400]}))",41)
        claim=p.wait_for_function("id=>commands.find(m=>m.type==='acquire'&&m.frameId===id)",arg=41).json_value()
        p.evaluate('deliver',dict(editor,**{**claim,'type':'acquired','state':'CONTROLLING',
                'inputAck':'lease-v1','leaseId':'initial','revision':41,'ratioRevision':0,'ratioPrefs':{}}))
        p.evaluate("()=>{let id=41;window.pictures=setInterval(async()=>feed(await records({id:++id,shape:[900,1400]})),450)}")
        p.wait_for_timeout(900)
        p.locator('#split').tap()
        p.wait_for_function("()=>island.dataset.ratio==='menu'")
        p.wait_for_timeout(370)
        assert p.evaluate("""()=>{
                const r=island.getBoundingClientRect(),m=seamFiles.getBoundingClientRect();
                return r.top-bar.getBoundingClientRect().top>=16&&Math.abs(r.y+r.height/2-m.y-m.height/2)<.5
        }""")
        p.screenshot(path=out/(theme+'-ratio-menu.png'))
        x,y=mid(p,'#resizeArc')
        p.mouse.move(x,y);p.mouse.down();p.mouse.move(x,y-195.55,steps=10);p.mouse.up()
        p.wait_for_timeout(340)
        p.screenshot(path=out/(theme+'-ratio-before.png'))
        assert p.evaluate("()=>island.dataset.ratio==='quick'&&ratioTools.innerText.includes('1 : 1')")
        p.evaluate("""async ()=>{
            clearInterval(pictures);window.checks=[];
            const start=performance.now();
            function track(t){
                const [m,r,a,s,e]=[seamFiles,island,bar,stage,seamEyes].map(x=>x.getBoundingClientRect());
                checks.push([t-start,m.y+m.height/2-r.y-r.height/2,r.top-a.top,a.top,s.bottom,e.bottom]);
                if(t-start<650)requestAnimationFrame(track);
            }
            requestAnimationFrame(track);
            await feed(await records({id:60,shape:[900,900]}));
        }""")
        p.wait_for_timeout(110)
        p.screenshot(path=out/(theme+'-ratio-moving.png'))
        p.wait_for_timeout(560)
        p.screenshot(path=out/(theme+'-ratio-after.png'))
        frames=p.evaluate('checks')
        assert len({row[3] for row in frames})>3
        gap=frames[0][3]-frames[0][4]
        for _,offset,inset,top,bottom,eyes in frames:
            assert abs(offset)<.5 and inset>=16
            assert abs(top-bottom-gap)<.5 and abs(eyes-top)<.5
        print(theme,len(frames),'frames checked')
        p.mouse.click(12,40)
        p.wait_for_timeout(360)
        p.evaluate("""()=>{
                island.dispatchEvent(new CustomEvent('pillannounce',{detail:{kind:'host',app:'任务',text:'新通知',summary:'新通知'}}));
        }""")
        p.wait_for_timeout(430)
        p.locator('#more').tap()
        p.wait_for_timeout(480)
        p.screenshot(path=out/(theme+'-settings-dot.png'))
        p.locator('[data-open=appearanceSheet]').tap()
        p.wait_for_timeout(520)
        assert p.evaluate("""()=>{
                const d=document.querySelector('.grip-unread'),r=d.getBoundingClientRect();
                const g=appearanceSheet.querySelector('.sh-handle').getBoundingClientRect();
                return d.closest('.overlay-sheet')===appearanceSheet&&getComputedStyle(d).visibility==='visible'&&
                Math.abs(r.left+2-g.left-g.width/2-20)<.5&&Math.abs(r.top+2-g.top-g.height/2)<.5
        }""")
        assert not errors,errors
        p.screenshot(path=out/(theme+'-appearance-dot.png'))
        ctx.close()


if __name__ == '__main__':
    output = Path(sys.argv[1]).resolve()
    output.mkdir(parents=True,exist_ok=True)
    (output/'panel.html').write_text(panel(demo=True),encoding='utf-8')
    with sync_playwright() as pw:
        browser=pw.chromium.launch(channel='chrome',headless=True,args=['--disable-background-networking'])
        try:
            desktop(browser,output)
            mobile(browser,output)
        finally:
            browser.close()
