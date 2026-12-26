"""Exercise mobile attachments with synthetic file transfers, media and input receipts."""
from base64 import urlsafe_b64decode
from contextlib import contextmanager
import os

from playwright.sync_api import expect, sync_playwright
from ui_remote_mobile_phase4 import grant, setup, stage


def saved(name):
    return dict(ok=True, name=name, location='电脑端数据目录 / 手机收件箱',
                reference='D:\\本机 数据\\手机收件箱\\' + name)


@contextmanager
def workspace(browser, *results):
    context, page, errors = setup(browser, 'light')
    replies, held = iter(results), []

    def upload(route):
        data = route.request.post_data_json
        if data['action'] == 'finish':
            result = next(replies)
            if result is None:
                held.append(route)
                return
        else:
            size = len(urlsafe_b64decode(data.get('bytes', '') + '==='))
            result = dict(ok=True, received=data.get('offset', 0) + size)
        route.fulfill(json=result, headers={'X-NX': '2'})

    try:
        stage(page)
        page.route('**/v2/files/upload', upload)
        page.evaluate("""() => {
            window.batches = [];
            const sheet = document.getElementById('fileSheet');
            sheet.addEventListener('uploadend', e => batches.push(e.detail));
        }""")
        yield page, held
        assert not errors, errors
    finally:
        context.close()


def choose(page, *names):
    page.locator('#files').tap()
    page.locator('#fileInput').set_input_files([
        dict(name=name, mimeType='text/plain', buffer=b'x') for name in names
    ])
    page.locator('#sendFiles').tap()


def finished(page, added, complete=True):
    result = page.wait_for_function('() => batches[0]').json_value()
    assert result == dict(added=added, complete=complete), result
    expect(page.locator('#fileProgressPanel')).to_be_hidden()
    assert not inputs(page)


def inputs(page):
    return page.evaluate("commands.filter(m=>['key','text'].includes(m.type))")


def switch(page, target, epoch):
    page.locator('#pick').tap()
    page.locator(f'#choices [data-target="{target}"]').tap()
    page.wait_for_function("id=>commands.filter(m=>m.type==='selectTarget').at(-1)?.windowId===id",
                           arg=target)
    page.evaluate("""async epoch=>{
        const request=commands.filter(m=>m.type==='selectTarget').at(-1);
        deliver({...request,type:'targetSelected',epoch});
        await feed(await records({id:1,mediaEpoch:request.media_epoch,epoch}));
    }""", epoch)
    claim = page.wait_for_function("epoch=>commands.find(m=>m.type==='acquire'&&m.epoch===epoch)",
                                   arg=epoch).json_value()
    grant(page, claim)
    page.locator('#keyboard').tap()


def send_draft(browser):
    first, last = saved('计划 (1).txt'), saved('截图说明.txt')
    with workspace(browser, first, saved('移除.txt'), last) as (page, _):
        choose(page, '计划.txt', '移除.txt', last['name'])
        finished(page, 3)
        expect(page.locator('#fileSheet')).to_be_hidden()
        expect(page.locator('#fileStatus')).to_contain_text('尚未发送')
        rows, field = page.locator('#attachments .attachment'), page.locator('#systemText')
        expect(rows).to_have_count(3)
        expect(rows.first).to_contain_text(first['name'])
        rows.nth(1).locator('button').tap()
        expect(rows).to_have_count(2)
        expect(page.locator('#commitText')).to_be_enabled()
        text = '帮我比较这两个文件'
        field.fill(text)
        assert not inputs(page)
        page.locator('#commitText').tap()
        values = ['"' + row['reference'] + '" ' for row in [first, last]] + [text]
        for index, value in enumerate(values):
            messages = inputs(page)
            assert len(messages) == index+1, messages
            current = messages[-1]
            assert (current['type'], current['windowId'], current['value']) == ('text', 'editor', value)
            expect(field).to_have_value(text)
            expect(page.locator('#commitText')).to_be_disabled()
            if not index:
                page.evaluate("m=>deliver({type:'ack',seq:m.seq,leaseId:'stale'})", current)
                assert inputs(page) == messages
                expect(rows).to_have_count(2)
            page.evaluate("m=>deliver({type:'ack',seq:m.seq,leaseId:m.leaseId})", current)
        expect(rows).to_have_count(0)
        expect(field).to_have_value('')
        assert len(inputs(page)) == len(values)


def image_draft(browser):
    with workspace(browser, saved('图.png')) as (page, _):
        png = page.evaluate("""() => {
            const image=document.createElement('canvas');
            image.width=48;image.height=32;
            const brush=image.getContext('2d');
            brush.fillStyle='#ff8800';brush.fillRect(0,0,48,32);
            return image.toDataURL().split(',')[1];
        }""")
        page.locator('#files').tap()
        page.locator('#fileInput').set_input_files(dict(
            name='图.png', mimeType='image/png', buffer=urlsafe_b64decode(png)))
        page.locator('#sendFiles').tap()
        finished(page, 1)
        thumb = page.locator('#attachments canvas')
        expect(thumb).to_be_visible()
        assert thumb.evaluate("c => Array.from(c.getContext('2d').getImageData(5,5,1,1).data)") == [255, 136, 0, 255]
        page.locator('#systemText').fill('带图片的草稿')
        page.locator('#keyboard').tap()
        expect(thumb).to_be_hidden()
        expect(page.locator('#draftPreview')).to_have_text('1 个附件 · 带图片的草稿')
        page.locator('#openEditor').tap()
        expect(page.locator('#systemText')).to_be_focused()
        expect(thumb).to_be_visible()
        page.get_by_role('button', name='移除附件 图.png').tap()
        expect(thumb).to_have_count(0)
        expect(page.locator('#systemText')).to_have_value('带图片的草稿')
        page.locator('#keyboard').tap()
        expect(page.locator('#draftPreview')).to_have_text('带图片的草稿')
        assert not inputs(page)


def interrupted_draft(browser):
    with workspace(browser, saved('已确认.txt'), saved('待确认.txt')) as (page, _):
        choose(page, '已确认.txt', '待确认.txt')
        finished(page, 2)
        field = page.locator('#systemText')
        field.fill('先保留这段文字')
        page.locator('#commitText').tap()
        first, = inputs(page)
        page.evaluate("m=>deliver({type:'ack',seq:m.seq,leaseId:m.leaseId})", first)
        _, second = inputs(page)
        page.evaluate("m=>deliver({type:'rejected',seq:m.seq,leaseId:m.leaseId})", second)
        page.evaluate("m=>deliver({type:'ack',seq:m.seq,leaseId:m.leaseId})", second)
        expect(page.locator('#attachments .attachment')).to_have_count(1)
        expect(page.locator('#attachments')).to_contain_text('待确认.txt')
        expect(field).to_have_value('先保留这段文字')
        assert inputs(page) == [first, second]


def inbox_and_failure(browser):
    legacy = saved('旧电脑.txt')
    del legacy['reference']
    with workspace(browser, legacy) as (page, _):
        choose(page, legacy['name'])
        finished(page, 0)
        expect(page.locator('#fileSheet')).to_be_visible()
        expect(page.locator('#fileStatus')).to_have_text('已保存 1 个文件。')
        expect(page.locator('#fileLocation')).to_contain_text('手机收件箱')
    invalid = [r'\\share\folder\a.txt', r'D:\..\a.txt', r'D:\wrong.txt', 'D:\\bad\nline\\a.txt']
    with workspace(browser, *(dict(saved('a.txt'), reference=path) for path in invalid)) as (page, _):
        choose(page, *['a.txt'] * len(invalid))
        finished(page, 0)
        expect(page.locator('#fileStatus')).to_contain_text('未加入草稿')
        expect(page.locator('#attachments .attachment')).to_have_count(0)
    with workspace(browser, saved('第一份.txt'), dict(ok=False,error='upload_storage')) as (page, _):
        choose(page, '第一份.txt', '第二份.txt')
        finished(page, 1, False)
        expect(page.locator('#selectedFiles .file-row')).to_have_count(1)
        expect(page.locator('#selectedFiles')).to_contain_text('第二份.txt')
        expect(page.locator('#fileStatus')).to_contain_text('电脑无法保存')
        expect(page.locator('#attachments .attachment')).to_have_count(1)


def isolate_windows(browser):
    with workspace(browser, saved('笔记.txt')) as (page, _):
        choose(page, '笔记.txt')
        finished(page, 1)
        page.locator('#systemText').fill('编辑器草稿')
        switch(page, 'browser', 12)
        expect(page.locator('#systemText')).to_have_value('')
        expect(page.locator('#attachments .attachment')).to_have_count(0)
        switch(page, 'editor', 13)
        expect(page.locator('#systemText')).to_have_value('编辑器草稿')
        expect(page.locator('#attachments .attachment')).to_have_count(1)
        assert not inputs(page)
    with workspace(browser, None) as (page, held):
        with page.expect_request(lambda r: r.url.endswith('/v2/files/upload') and
                                 r.post_data_json.get('action') == 'finish'):
            choose(page, '晚到.txt')
        page.keyboard.press('Escape')
        expect(page.locator('#fileSheet')).to_be_hidden()
        switch(page, 'browser', 12)
        page.locator('#systemText').fill('保留这个草稿')
        held.pop().fulfill(json=saved('晚到.txt'), headers={'X-NX':'2'})
        finished(page, 0)
        expect(page.locator('#systemText')).to_have_value('保留这个草稿')
        expect(page.locator('#attachments .attachment')).to_have_count(0)


if __name__ == '__main__':
    with sync_playwright() as playwright:
        executable = os.getenv('NX_BROWSER')
        browser = playwright.chromium.launch(channel=None if executable else 'chrome', executable_path=executable)
        for check in (image_draft, inbox_and_failure, send_draft, interrupted_draft, isolate_windows):
            check(browser)
            print(check.__name__, 'passed', flush=True)
        browser.close()
