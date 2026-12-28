"""Pipe peer for native_static_phone. Only targets this process's Win32 window."""
import json
import os
import queue
import subprocess
import threading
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
    if '--lock' in sys.argv:
        # An independent queue owns the foreground lock. Only the fixture
        # may lock it, and process exit also releases it on test failure.
        left, top = map(int, sys.argv[-2:])
        guard = gui.CreateWindow(atom, 'LockFixture', wc.WS_OVERLAPPEDWINDOW,
                                 left, top, 360, 240, 0, 0, cls.hInstance, None)
        gui.ShowWindow(guard, wc.SW_SHOWNOACTIVATE)
        print(guard, flush=True)
        until = time.monotonic() + 4
        while gui.GetForegroundWindow() != guard and time.monotonic() < until:
            gui.PumpWaitingMessages()
            time.sleep(.005)
        assert gui.GetForegroundWindow() == guard
        assert ctypes.windll.user32.LockSetForegroundWindow(1)
        try:
            print('locked', flush=True)
            done = threading.Event()
            threading.Thread(target=lambda: (sys.stdin.readline(), done.set()), daemon=True).start()
            while not done.wait(.005) and time.monotonic() < until:
                gui.PumpWaitingMessages()
        finally:
            ctypes.windll.user32.LockSetForegroundWindow(2)
        assert not clicks
        return
    hwnd = gui.CreateWindow(atom, 'StaticPhoneFixture', wc.WS_OVERLAPPEDWINDOW,
                            70, 70, 480, 340, 0, 0, cls.hInstance, None)
    gui.ShowWindow(hwnd, wc.SW_SHOW)
    gui.UpdateWindow(hwnd)
    gui.SetWindowPos(hwnd, wc.HWND_TOPMOST, 70, 70, 480, 340, wc.SWP_SHOWWINDOW)
    if gui.GetForegroundWindow() != hwnd:
        user = ctypes.windll.user32
        for _ in range(10):
            assert not any(user.GetAsyncKeyState(i) < 0 for i in range(1, 255))
            assert gui.WindowFromPoint((200, 200)) == hwnd
            assert user.SetCursorPos(200, 200)
            win32api.mouse_event(wc.MOUSEEVENTF_MOVE, 0, 0)
            time.sleep(.05)
            gui.PumpWaitingMessages()
            user.SetForegroundWindow(hwnd)
            if gui.GetForegroundWindow() == hwnd:
                break
    assert gui.GetForegroundWindow() == hwnd
    monitors = win32api.EnumDisplayMonitors()
    secondary = next((r for _, _, r in monitors if not (r[0] <= 70 < r[2] and r[1] <= 70 < r[3])), None)
    other = (620, 0)
    if secondary:
        # Match the tray-host case: foreground on primary, target visible on secondary.
        gui.SetWindowPos(hwnd, wc.HWND_NOTOPMOST, secondary[0]+70, secondary[1]+70, 480, 340,
                         wc.SWP_NOACTIVATE | wc.SWP_SHOWWINDOW)
        gui.UpdateWindow(hwnd)
        other = (0, 0)
    rival = gui.CreateWindow(atom, 'ForegroundFixture', wc.WS_OVERLAPPEDWINDOW,
                            other[0]+40, other[1]+40, 360, 240, 0, 0, cls.hInstance, None)
    gui.ShowWindow(rival, wc.SW_SHOWNOACTIVATE)
    if secondary:
        assert win32api.MonitorFromWindow(hwnd) != win32api.MonitorFromWindow(rival)
        assert win32api.GetMonitorInfo(win32api.MonitorFromWindow(rival))['Flags'] & 1
    lock = ctypes.c_uint()
    assert ctypes.windll.user32.SystemParametersInfoW(0x2000, 0, ctypes.byref(lock), 0)
    print(f'monitors={len(monitors)}, lock={lock.value}', file=sys.stderr)
    print(hwnd, flush=True)
    if os.getenv('NX_BACKGROUND_PROBE'):
        results = []
        for scenario in ('normal', 'capture', 'held', 'disabled', 'locked'):
            assert input() == scenario
            if gui.GetForegroundWindow() == hwnd:
                gui.SetForegroundWindow(rival)
            assert gui.GetForegroundWindow() == rival
            if scenario == 'locked':
                guard = subprocess.Popen([sys.executable, '-B', __file__, '--lock',
                                          str(other[0]+40), str(other[1]+40)],
                                         stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
                guard_hwnd = int(guard.stdout.readline())
                gui.SetForegroundWindow(guard_hwnd)
                assert guard.stdout.readline().strip() == 'locked'
            if scenario == 'disabled':
                gui.EnableWindow(hwnd, False)
            if scenario == 'capture':
                gui.SetCapture(rival)
            elif scenario == 'held':
                assert not win32api.GetAsyncKeyState(wc.VK_F24)
                win32api.keybd_event(wc.VK_F24, 0, 0, 0)
                time.sleep(.05)
            try:
                if scenario == 'held':
                    assert win32api.GetAsyncKeyState(wc.VK_F24) < 0
                reply = queue.Queue()
                threading.Thread(target=lambda: reply.put(input()), daemon=True).start()
                print(scenario, flush=True)
                until = time.monotonic() + 3
                while reply.empty() and time.monotonic() < until:
                    gui.PumpWaitingMessages()
                    time.sleep(.005)
                results.append((scenario, reply.get_nowait(), gui.GetForegroundWindow() == hwnd))
            finally:
                if scenario == 'locked':
                    guard.stdin.close()
                    assert guard.wait(timeout=5) == 0
                if scenario == 'disabled':
                    gui.EnableWindow(hwnd, True)
                if scenario == 'capture' and gui.GetCapture() == rival:
                    gui.ReleaseCapture()
                if scenario == 'held':
                    win32api.keybd_event(wc.VK_F24, 0, wc.KEYEVENTF_KEYUP, 0)
        print(results, 'clicks', len(clicks), file=sys.stderr)
        assert not clicks and results[:-1] == [
            ('normal', 'activated', True), ('capture', 'local_input', False),
            ('held', 'local_input', False), ('disabled', 'activate_failed', False)]
        # Windows may still authorize the process that received the last input.
        assert results[-1] in (('locked', 'foreground_locked', False), ('locked', 'activated', True))
        return
    key = input()
    # Cross-queue foreground changes complete only while this GUI thread pumps.
    incoming = queue.Queue()

    def reader():
        for line in sys.stdin:
            incoming.put(line.rstrip())
        incoming.put(None)

    def receive():
        deadline = time.monotonic() + 8
        while incoming.empty() and time.monotonic() < deadline:
            gui.PumpWaitingMessages()
            time.sleep(.002)
        line = incoming.get_nowait()
        assert line is not None
        return line

    threading.Thread(target=reader, daemon=True).start()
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
        page.evaluate('''() => {
          window.failures=[];
          new MutationObserver(() => {
            const text=document.querySelector('#dynamicPill')?.textContent;
            if(/正在恢复窗口操控|操控恢复超时|点此重试/.test(text)) failures.push(text);
          }).observe(document.body,{subtree:true,childList:true,characterData:true});
        }''')
        lost = None
        sent = 0
        taps = acks = activations = 0
        idle = float(os.environ.get('NX_STATIC_IDLE', '60'))
        while time.monotonic() - start < idle + 16:
            gui.PumpWaitingMessages()
            now = time.monotonic() - start
            assert gui.GetForegroundWindow() in ((rival, hwnd) if lost and not restored else (hwnd,))
            batch = page.evaluate("commands.splice(0).filter(m=>['ping','viewport','painted','acquire','tap','releaseTargetInput','move','cursor'].includes(m.type))")
            for msg in batch:
                kind = msg['type']
                if kind == 'painted' and first is None:
                    first = now
                if kind == 'acquire' and msg.get('refresh'):
                    raise AssertionError('unexpected refresh')
                if kind == 'acquire' and msg.get('activate'):
                    assert sent == 2 and len(clicks) == taps == acks == 1
                    activations += 1
                    activation_id = msg["claim_id"]
                if kind == 'tap':
                    assert sent in (1, 3)
                    taps += 1
                if kind in ('acquire', 'tap') or kind == 'painted' and (first == now or sent):
                    print(round(now, 3), kind, msg.get('refresh'), file=sys.stderr)
            print(json.dumps(batch), flush=True)
            while line := receive():
                if line.startswith('@'):
                    page.evaluate("""b=>feed([Uint8Array.from(atob(b.replaceAll('-','+').replaceAll('_','/')),
                        c=>c.charCodeAt(0)).buffer])""", line[1:])
                    continue
                reply = json.loads(line)
                kind = reply['type']
                if kind in ('targetStatus', 'acquired', 'focus', 'ack', 'rejected'):
                    print(round(now, 3), kind, reply.get('targetState'), reply.get('inputReady'),
                          reply.get('error'), file=sys.stderr)
                if kind in ('rejected', 'focus'):
                    raise AssertionError((kind, reply.get('error')))
                if granted and (not lost or restored):
                    assert reply.get('inputPaused') != 'stale_frame', (now, 'idle lease revoked')
                page.evaluate('deliver', reply)
                if sent == 1 and lost and reply.get('targetState') == 'focus_lost':
                    assert len(clicks) == taps == acks == 1
                    page.locator('#trackpad').tap()
                    sent = 2
                if kind == 'acquired':
                    if granted is None:
                        granted = now
                        assert now - first < 1.5 and page.locator('#keyboard').is_enabled()
                    else:
                        assert sent == 2 and len(clicks) == 1 and activations == 1
                        assert reply["claim_id"] == activation_id and gui.GetForegroundWindow() == hwnd
                        page.evaluate('failures.length=0')
                        restored = now
                if kind == 'ack' and taps:
                    acks += 1
            if granted and not sent and now - granted > idle:
                assert not page.evaluate('failures')
                assert page.locator('#keyboard').is_enabled()
                page.locator('#trackpad').tap()
                sent = 1
            if sent == 1 and not lost and clicks and acks:
                assert len(clicks) == taps == acks == 1
                gui.SetForegroundWindow(rival)
                lost = now
            if restored and sent == 2 and now - restored > 5:
                assert len(clicks) == taps == acks == 1
                assert page.locator('#keyboard').is_enabled()
                page.locator('#trackpad').tap()
                sent = 3
            if sent == 3 and now - restored > 5.55:
                assert not page.evaluate('failures')
                assert taps == acks == len(clicks) == 2 and activations == 1
                print(f'idle={idle}s, activation=1, WM_LBUTTONUP=2, ACK=2', file=sys.stderr)
                return
            time.sleep(.008)
        raise AssertionError((first, granted, restored, sent, taps, acks, len(clicks)))


if __name__ == '__main__':
    run()
