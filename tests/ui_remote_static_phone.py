"""Pipe peer for native_static_phone. Only targets this process's Win32 window."""
import json
import os
import sys
import time

import win32api
import win32con as wc
import win32gui as gui
from ui_remote_mobile_hd import SOCKETS
from ui_remote_mobile_phase4 import CATALOG
from ui_remote_mobile_startup import ORIGIN, fixture
from ui_remote_mobile_checks import browser_session


def run():
    import ctypes
    ctypes.windll.user32.SetProcessDpiAwarenessContext(-4)
    clicks = []

    def procedure(hwnd, msg, wparam, lparam):
        if msg == wc.WM_LBUTTONUP:
            clicks.append(lparam)
        return gui.DefWindowProc(hwnd, msg, wparam, lparam)

    cls = gui.WNDCLASS()
    cls.lpfnWndProc = procedure
    cls.hInstance = win32api.GetModuleHandle(None)
    cls.hbrBackground = wc.COLOR_WINDOW + 1
    cls.lpszClassName = 'StaticPhoneFixture'
    atom = gui.RegisterClass(cls)
    hwnd = gui.CreateWindow(atom, 'StaticPhoneFixture', wc.WS_OVERLAPPEDWINDOW,
                            70, 70, 480, 340, 0, 0, cls.hInstance, None)
    gui.ShowWindow(hwnd, wc.SW_SHOW)
    gui.UpdateWindow(hwnd)
    gui.SetWindowPos(hwnd, wc.HWND_TOPMOST, 70, 70, 480, 340, wc.SWP_SHOWWINDOW)
    if gui.GetForegroundWindow() != hwnd:
        win32api.mouse_event(wc.MOUSEEVENTF_MOVE, 0, 0)
        time.sleep(.15)
        gui.PumpWaitingMessages()
        gui.SetForegroundWindow(hwnd)
    assert gui.GetForegroundWindow() == hwnd
    print(hwnd, flush=True)
    key = input()
    with browser_session(os.environ['NX_BROWSER']) as browser:
        _, page, _ = fixture(browser, init=SOCKETS, mock_socket=False, replies=[
            (200, {'route': 'wifi', 'csrf': 'fixture', 'write': True})])
        page.set_default_timeout(5000)
        page.goto(ORIGIN + '/')
        page.wait_for_function('() => !!window.ctl')
        listing = dict(CATALOG, continuity='v1', windows=[
            dict(id=key, label='StaticPhoneFixture', kind='window', control=True)])
        page.evaluate('deliver', dict(listing, windows=[], note='unknown'))
        page.evaluate('deliver', listing)
        page.locator(f'#choices [data-target="{key}"]').tap()
        page.wait_for_function('() => !!window.hello')
        hello = page.evaluate('hello')
        hello.pop('csrf', None)
        print(json.dumps(hello), flush=True)
        start = time.monotonic()
        first = granted = restored = None
        sent = 0
        taps = acks = refreshes = 0
        idle = float(os.environ.get('NX_STATIC_IDLE', '60'))
        while time.monotonic() - start < idle + 10:
            gui.PumpWaitingMessages()
            now = time.monotonic() - start
            assert gui.GetForegroundWindow() == hwnd
            batch = page.evaluate("commands.splice(0).filter(m=>['ping','viewport','painted','acquire','tap','releaseTargetInput','move','cursor'].includes(m.type))")
            for msg in batch:
                kind = msg['type']
                if kind == 'painted' and first is None:
                    first = now
                if kind == 'acquire' and msg.get('refresh'):
                    assert sent == 1 and msg['automatic'] and not msg.get('activate')
                    refreshes += 1
                if kind == 'tap':
                    assert sent == 2
                    taps += 1
                if kind in ('acquire', 'tap') or kind == 'painted' and (first == now or sent):
                    print(round(now, 3), kind, msg.get('refresh'), file=sys.stderr)
            print(json.dumps(batch), flush=True)
            while line := input():
                if line.startswith('@'):
                    page.evaluate("""b=>feed([Uint8Array.from(atob(b.replaceAll('-','+').replaceAll('_','/')),
                        c=>c.charCodeAt(0)).buffer])""", line[1:])
                    continue
                reply = json.loads(line)
                kind = reply['type']
                if kind in ('targetStatus', 'acquired', 'focus', 'ack', 'rejected'):
                    print(round(now, 3), kind, reply.get('targetState'), reply.get('inputReady'),
                          reply.get('error'), file=sys.stderr)
                page.evaluate('deliver', reply)
                if kind == 'acquired':
                    if granted is None:
                        granted = now
                        assert now - first < 1.5 and page.locator('#keyboard').is_enabled()
                    else:
                        assert sent == 1 and not clicks
                        restored = now
                if kind == 'ack' and taps:
                    acks += 1
            if granted and not sent and now - granted > idle:
                page.locator('#trackpad').tap()
                sent = 1
            if restored and sent == 1 and now - restored > .055:
                page.locator('#trackpad').tap()
                sent = 2
            if clicks and now - restored > .55:
                assert refreshes == taps == acks == len(clicks) == 1
                print(f'idle={idle}s, refresh=1, WM_LBUTTONUP=1, ACK=1', file=sys.stderr)
                return
            time.sleep(.008)
        raise AssertionError((first, granted, restored, sent, taps, acks, len(clicks)))


if __name__ == '__main__':
    run()
