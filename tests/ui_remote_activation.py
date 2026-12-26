"""Opt-in Chrome touch test using only two disposable Windows targets.

NX_ACTIVATION_EXE points to the compiled nx-win browser_activation test.
The loopback fixture supplies video and transport. Rust performs actual
foreground activation. No clicks or keystrokes are injected into Windows.
"""
from contextlib import ExitStack
import os
from pathlib import Path
import subprocess
import sys
import time
import win32gui

from ui_remote_mobile_checks import browser_session, fixture


def windows():
    import tkinter as tk
    a = tk.Tk()
    b = tk.Toplevel(a)
    for index, (win, name) in enumerate(((a, 'fixture'), (b, 'orca'))):
        win.title('NX activation test ' + name)
        win.geometry(f'320x220+{40+index*350}+100')
        tk.Label(win, text=name).pack()
    # Make the fixture process the last input source, like a locally active app.
    import win32api
    a.after(120, lambda: win32api.mouse_event(1, 0, 0))
    a.after(60000, a.destroy)
    a.mainloop()


def run():
    with ExitStack() as stack:
        def spawn(args, **kw):
            child = stack.enter_context(subprocess.Popen(args, **kw))
            stack.callback(child.terminate)
            return child

        browser = stack.enter_context(browser_session(Path(os.environ['NX_BROWSER'])))
        host = stack.enter_context(fixture(True))
        page = browser.new_page(viewport=dict(width=400, height=702),
                                device_scale_factor=3.2, is_mobile=True, has_touch=True)
        page.set_default_timeout(5000)
        page.goto(host.url)
        page.tap('#pick')
        page.wait_for_selector('#choices [data-target=fixture]')
        app = spawn([sys.executable, '-B', __file__, 'windows'])
        for _ in range(80):
            handles = {n: win32gui.FindWindow(None, 'NX activation test '+n)
                       for n in ('fixture', 'orca')}
            if all(handles.values()):
                break
            time.sleep(.05)
        assert all(handles.values())
        time.sleep(.3)
        helper = spawn([os.environ['NX_ACTIVATION_EXE'], '--ignored', '--nocapture'],
                       env=dict(os.environ, NX_TEST_WINDOW_PID=str(app.pid)),
                       text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE)

        def activate(m):
            target = m['windowId']
            assert target in handles and app.poll() is None
            mode = 'automatic' if m.get('automatic') else 'explicit'
            print(mode, target, file=helper.stdin, flush=True)
            for line in helper.stdout:
                if line.startswith('activation '):
                    return line.strip() == 'activation true'
            raise RuntimeError('activation helper exited')

        # The first request is refused. A new selection must create a new stream.
        deny_once = [True]
        def guarded(m):
            if deny_once:
                deny_once.pop()
                return False
            return activate(m)
        host.activate_test_window = guarded
        first = 'orca' if win32gui.GetForegroundWindow() == handles['fixture'] else 'fixture'
        second = 'fixture' if first == 'orca' else 'orca'
        assert not activate(dict(windowId=first, automatic=True))

        def claims():
            return [m for m in host.messages if m['type'] == 'acquire']

        def choose(name):
            count = len(claims())
            page.tap(f'#choices [data-target={name}]')
            for _ in range(100):
                if len(claims()) > count:
                    break
                page.wait_for_timeout(40)
            pending = claims()[count:]
            assert len(pending) == 1 and pending[0]['windowId'] == name
            assert not pending[0].get('automatic')

        def returned_to_list():
            page.wait_for_selector('#pick[aria-expanded=true]', state='attached')
            page.wait_for_selector('#filmstripTray:visible')
            page.wait_for_selector('#plane canvas', state='hidden')
            assert page.is_disabled('#keyboard') and page.is_hidden('#talkBar')

        choose(first)
        returned_to_list()
        assert win32gui.GetForegroundWindow() != handles[first]
        assert len(claims()) == 1
        for index, name in enumerate([first, second]*5):
            if index:
                page.tap('#pick')
            start = time.monotonic()
            choose(name)
            page.wait_for_selector('#keyboard:enabled')
            actual = win32gui.GetForegroundWindow() == handles[name]
            print(index, name, round((time.monotonic()-start)*1000), 'ms',
                  'foreground', actual, 'notice', page.inner_text('#notice'), flush=True)
            assert actual and page.is_enabled('#keyboard') and page.is_visible('#plane canvas')
            assert len(claims()) == index + 2
        # Transfer foreground to the other test window, then break video.
        assert activate(dict(windowId=first))
        with host.lock:
            frame_channel = next(iter(host.auth.sessions.values()))['channels']['/v2/frames']
        frame_channel.close()
        returned_to_list()
        assert win32gui.GetForegroundWindow() == handles[first]
        assert claims()[-1].get('automatic') and claims()[-1]['windowId'] == second
        choose(second)
        page.wait_for_selector('#keyboard:enabled')
        assert win32gui.GetForegroundWindow() == handles[second]
        with host.lock:
            assert next(iter(host.auth.sessions.values()))['channels']['/v2/frames'] is not frame_channel
        print('Background reconnect refused. Explicit selection opened a fresh stream.')
        page.close()


if __name__ == '__main__':
    windows() if sys.argv[1:] == ['windows'] else run()
