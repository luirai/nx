"""Focused Chrome regressions for the independent Item 211 mobile QA findings."""
import sys

from playwright.sync_api import expect

from ui_remote_item211 import browser_session
from ui_remote_mobile_hd import SOCKETS
from ui_remote_mobile_phase4 import CATALOG, SESSION, STORAGE, fn_bar, setup, stage
from ui_remote_mobile_startup import ORIGIN, fixture


def open_shortcuts(page, kind='keys'):
    page.locator('#homeSettings' if page.locator('#screen.landing').count() else '#more').tap()
    page.locator('#shortcuts').tap()
    if kind == 'text':
        page.locator('#shortcutKind [data-kind=text]').tap()
    expect(page.locator('#shortcutSheet')).to_be_visible()


def load_tab(page):
    page.goto(ORIGIN + '/')
    page.wait_for_function('()=>!!window.ctl')
    page.evaluate('deliver', CATALOG)
    open_shortcuts(page, 'text')


def check_shared_phrases(browser):
    init = SOCKETS + """
        window.addEventListener('storage', event=>{
          if(window.holdStorageEvent)event.stopImmediatePropagation();
        });
    """
    context, a, _ = fixture(browser, init=init, replies=[(200, SESSION)], mock_socket=False)
    try:
        context.set_default_timeout(6000)
        b = context.new_page()
        errors = []
        for page in (a, b):
            page.on('pageerror', lambda error: errors.append(str(error)))
            page.emulate_media(reduced_motion='reduce')
            load_tab(page)
            page.locator('#newShortcut').tap()
        a.locator('#phrase').fill('甲')
        b.locator('#phrase').fill('乙')
        # B deliberately keeps its old in-memory list until after the save.
        b.evaluate('window.holdStorageEvent=true')
        a.locator('#saveShortcut').tap()
        expect(a.locator('#items .chord')).to_have_text(['甲'])
        expect(b.locator('#phrase')).to_have_value('乙')
        b.locator('#saveShortcut').tap()
        expect(b.locator('#items .chord')).to_have_text(['甲', '乙'])
        expect(a.locator('#items .chord')).to_have_text(['甲', '乙'])
        load_tab(a)
        load_tab(b)
        expect(a.locator('#items .chord')).to_have_text(['甲', '乙'])
        expect(b.locator('#items .chord')).to_have_text(['甲', '乙'])

        a.get_by_role('button', name='修改 甲', exact=True).tap()
        b.evaluate('window.holdStorageEvent=true')
        b.get_by_role('button', name='更多 乙', exact=True).tap()
        a.locator('#phrase').fill('甲更新')
        a.locator('#saveShortcut').tap()
        expect(a.locator('#items .chord')).to_have_text(['甲更新', '乙'])
        b.get_by_role('button', name='删除 乙', exact=True).tap()
        expect(a.locator('#items .chord')).to_have_text(['甲更新'])
        data = a.evaluate('(key)=>JSON.parse(localStorage.getItem(key))', STORAGE)
        assert [item['value'] for item in data['items'] if item['kind'] == 'text'] == ['甲更新']

        a.get_by_role('button', name='修改 甲更新', exact=True).tap()
        load_tab(b)
        b.get_by_role('button', name='更多 甲更新', exact=True).tap()
        b.get_by_role('button', name='删除 甲更新', exact=True).tap()
        a.locator('#phrase').fill('不应复活已删除的短语')
        a.locator('#saveShortcut').tap()
        expect(a.locator('#shortcutStatus')).to_contain_text('已在其他页面修改')
        expect(a.locator('#phrase')).to_have_value('不应复活已删除的短语')
        expect(b.locator('#items .chord')).to_have_count(0)
        assert not errors, errors
    finally:
        context.close()
    print('Same-origin tabs merge stale adds, edits and deletes and receive storage updates')


def check_landscape_header(browser):
    context, page, errors = setup(browser, 'light', width=844, height=390)
    try:
        for original, switched in [('light', 'dark'), ('dark', 'light')]:
            expect(page.locator('html')).to_have_attribute('data-appearance', original)
            geometry = page.locator('.home-actions').evaluate("""actions=>{
              const home=actions.closest('.c-top').getBoundingClientRect();
              const list=document.querySelector('#windowHome').getBoundingClientRect();
              return [...actions.children].every(button=>{
                const r=button.getBoundingClientRect();
                return r.width===42&&r.height===42&&r.top>=home.top&&r.bottom<=home.bottom&&
                  r.left>=home.left&&r.right<=list.left-8&&
                  button.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));
              });
            }""")
            assert geometry
            open_shortcuts(page)
            page.keyboard.press('Escape')
            page.keyboard.press('Escape')
            expect(page.locator('#overlaySheet')).to_be_hidden()
            page.locator('#homePair').tap()
            expect(page.locator('#pairLink')).to_be_visible()
            page.locator('#pairSheet [data-back]').tap()
            page.locator('#homeSettings').tap()
            page.locator('#overlaySheet [data-open=appearanceSheet]').tap()
            page.locator(f'#theme [data-value={switched}]').tap()
            page.locator('#appearanceSheet [data-back]').tap()
            page.locator('#overlaySheet [data-back]').tap()
            expect(page.locator('html')).to_have_attribute('data-appearance', switched)
        assert not errors, errors
    finally:
        context.close()
    print('Landscape pairing and settings buttons are hit-testable from the sidebar in both themes')


def check_composing_escape(browser):
    context, page, errors = setup(browser, 'light')
    try:
        stage(page)
        page.locator('#pick').tap()
        sheet = page.locator('#filmstripTray')
        search = page.locator('#windowSearch')
        sheet.locator('.window-find').tap()
        expect(search).to_be_focused()
        cdp = context.new_cdp_session(page)
        cdp.send('Input.imeSetComposition', {'text': '项目', 'selectionStart': 2, 'selectionEnd': 2})
        expect(search).to_have_value('项目')
        page.keyboard.press('Escape')
        expect(sheet).to_be_visible()
        expect(sheet.locator('.window-find')).to_have_attribute('aria-expanded', 'true')
        cdp.send('Input.imeSetComposition', {'text': '', 'selectionStart': 0, 'selectionEnd': 0})
        search.dispatch_event('keydown', {'key': 'Escape', 'keyCode': 229, 'bubbles': True})
        expect(sheet.locator('.window-find')).to_have_attribute('aria-expanded', 'true')
        page.keyboard.press('Escape')
        expect(sheet).to_be_visible()
        expect(sheet.locator('.window-find')).to_have_attribute('aria-expanded', 'false')
        page.keyboard.press('Escape')
        expect(sheet).to_be_hidden()
        assert not errors, errors
    finally:
        context.close()
    print('IME Escape cancels composition without dismissing the selected window sheet')


def check_last_combination_keys(browser):
    for width, height in ((360, 640), (844, 390)):
        context, page, errors = setup(browser, 'light', width=width, height=height)
        try:
            stage(page)
            open_shortcuts(page)
            page.locator('#newShortcut').tap()
            for key in ('F11', 'F12'):
                page.locator('#combo').tap()
                page.locator('#comboKeys').evaluate("""options=>{
                  const scroller=options.closest('.sh-body');
                  scroller.scrollTop=scroller.scrollHeight;
                }""")
                option = page.get_by_role('option', name=key, exact=True)
                assert option.evaluate("""el=>{
                  const r=el.getBoundingClientRect(),body=el.closest('.sh-body').getBoundingClientRect();
                  return r.top>=body.top&&r.bottom<=Math.min(body.bottom,innerHeight)&&
                    el===document.elementFromPoint(r.x+r.width/2,r.y+r.height/2);
                }"""), (width, height, key, option.bounding_box())
                box = option.bounding_box()
                page.touchscreen.tap(box['x'] + box['width'] / 2, box['y'] + box['height'] / 2)
                expect(page.locator('#shortcutPreview')).to_have_text(key)
            assert not errors, errors
        finally:
            context.close()
    print('F11 and F12 are fully visible and accept direct taps in 360×640 and 844×390')


def check_landscape_keyboard_arch(browser):
    for theme in ('light', 'dark'):
        context, page, errors = setup(browser, theme, width=844, height=390)
        try:
            stage(page)
            fn_bar(page)
            key = page.locator('#selectAll')
            expect(key).to_be_visible()
            # Commands share one horizontal row with the send button.
            key.scroll_into_view_if_needed()
            geometry = key.evaluate("""el=>{
              const work=document.querySelector('#work'),panel=work.getBoundingClientRect();
              const left=document.querySelector('#trackpad').getBoundingClientRect().left;
              const radius=parseFloat(getComputedStyle(work,'::before').borderBottomLeftRadius);
              const r=el.getBoundingClientRect();
              const ink=Math.hypot(Math.max(0,left+radius+1-r.left),Math.max(0,r.bottom-panel.bottom+radius+1));
              return {ink,radius,hit:el.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))};
            }""")
            assert geometry['radius'] == 0 and geometry['hit'], geometry
            assert not errors, errors
        finally:
            context.close()
    print('Landscape select-all key is reachable on the scrolled command row in both themes')


def check_host_input_readiness(browser, proof_id=6):
    context, page, errors = setup(browser, 'light')
    try:
        page.evaluate('deliver', {**CATALOG, 'continuity': 'v1'})
        page.locator('#choices [data-target=editor]').tap()
        page.wait_for_function('()=>!!window.hello')

        def feed(id):
            page.evaluate("async id=>feed(await records({id,epoch:1}))", id)

        def claim(number):
            return page.wait_for_function(
                "n=>commands.filter(m=>m.type==='acquire')[n-1]", arg=number).json_value()

        def grant(request, revision):
            page.evaluate("""([r,revision])=>deliver({...r,type:'acquired',state:'CONTROLLING',revision,
              leaseId:'ready-'+r.claim_id,inputAck:'lease-v1'})""", [request, revision])

        status = {'type': 'targetStatus', 'windowId': 'editor',
                  'media_epoch': page.evaluate('hello.media_epoch'), 'epoch': 1, 'generation': 1,
                  'protection': 1, 'hostInstanceId': 'desktop', 'state': 'VIEWING'}

        def ready(sequence, reason, allowed):
            proof = {'presentedFrameId': proof_id} if allowed else {}
            page.evaluate('deliver', {**status, **proof, 'statusSeq': sequence, 'revision': sequence,
                                      'targetState': reason, 'inputReady': allowed})

        # This sequence exercises automatic recovery after occlusion.
        # Physical input is latched separately in ui_remote_overhaul.
        ready(1, 'focus_lost', False)
        feed(1)
        first = claim(1)
        assert first['automatic'] is False
        grant(first, 1)
        expect(page.locator('#keyboard')).to_be_enabled()
        view = page.locator('#plane canvas')

        for sequence, reason in ((2, 'occluded'), (3, 'focus_lost'), (4, 'ready'), (5, 'minimized')):
            ready(sequence, reason, False)
            feed(sequence)
            expect(page.locator('#keyboard')).to_be_disabled()
            expect(view).to_be_visible()
            assert page.evaluate("commands.filter(m=>m.type==='acquire').length") == 1

        ready(6, 'ready', False)
        feed(6)
        # Settle the first eligible paint before the snapshot. A snapshot
        # naming it must immediately converge without needing another frame.
        page.wait_for_function("()=>commands.some(m=>m.type==='painted'&&m.ack===6&&!m.video)")
        page.evaluate('()=>new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))')
        ready(7, 'ready', True)
        if proof_id == 7:
            assert page.evaluate("commands.filter(m=>m.type==='acquire').length") == 1
            feed(7)
        recovered = claim(2)
        assert recovered['frameId'] == proof_id
        if proof_id == 6:
            feed(7)
        assert recovered['automatic'] and recovered['epoch'] == first['epoch']
        ready(5, 'minimized', False)  # Late pre-recovery state cannot revoke the claim.
        feed(8)
        grant(recovered, 8)
        expect(page.locator('#keyboard')).to_be_enabled()
        assert page.evaluate('opens===1&&commands.filter(m=>m.type==="acquire").length===2')
        assert not errors, errors
    finally:
        context.close()
    print(f'Host readiness and paint {proof_id} converge into exactly one automatic acquisition')


if __name__ == '__main__':
    with browser_session(sys.argv[1]) as chrome:
        check_shared_phrases(chrome)
        check_landscape_header(chrome)
        check_composing_escape(chrome)
        check_last_combination_keys(chrome)
        check_landscape_keyboard_arch(chrome)
        for proof_id in (6, 7):
            check_host_input_readiness(chrome, proof_id)
