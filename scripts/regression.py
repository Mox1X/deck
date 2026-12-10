#!/usr/bin/env python3
"""Linux PTY regression and optional release CPU comparison; stdlib only.
Run: python3 scripts/regression.py [--baseline /path/to/old/binary]
"""
import argparse
import codecs
from terminal_screen import Screen
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import signal
import statistics
import struct
import subprocess
import tempfile
import termios
import time
import tomllib
import wave

class Player:
    def __init__(self, binary, root, data, width=120, height=32, extra_args=()):
        self.data = data
        state = data/'state/ormancy-deck/state.toml'
        self.state_mtime = state.stat().st_mtime_ns if state.exists() else None
        self.master, self.slave = pty.openpty()
        self.before = termios.tcgetattr(self.slave)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack('HHHH', height, width, 0, 0))
        env = dict(os.environ, TERM='xterm-256color', NO_COLOR='1',
                   XDG_CONFIG_HOME=str(data/'config'), XDG_STATE_HOME=str(data/'state'),
                   XDG_CACHE_HOME=str(data/'cache'))
        config = data/'config/ormancy-deck/config.toml'
        config.parent.mkdir(parents=True, exist_ok=True)
        if not config.exists():
            config.write_text('[interface]\nshow_cava = false\n')
        self.proc = subprocess.Popen([str(binary), *extra_args, str(root)], stdin=self.slave,
                                     stdout=self.slave, stderr=self.slave, env=env)
        self.raw = bytearray()
        self.screen = Screen(width, height)
        self.decoder = codecs.getincrementaldecoder("utf-8")("replace")
    def __del__(self):
        proc = getattr(self, 'proc', None)
        if proc and proc.poll() is None:
            proc.terminate()
            try: proc.wait(timeout=3)
            except subprocess.TimeoutExpired: proc.kill(); proc.wait()
    def drain(self, seconds):
        end = time.monotonic()+seconds
        while time.monotonic() < end:
            if select.select([self.master], [], [], min(.05, max(0, end-time.monotonic())))[0]:
                chunk = os.read(self.master, 65536)
                self.raw.extend(chunk)
                self.screen.feed(self.decoder.decode(chunk))
    def resize(self, width, height):
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack('HHHH', height, width, 0, 0))
        self.screen = Screen(width, height)
        self.proc.send_signal(signal.SIGWINCH)
    def send(self, text):
        os.write(self.master, text.encode()); self.drain(.1)
    def wait(self, predicate, seconds=15):
        end = time.monotonic()+seconds
        while not predicate():
            assert time.monotonic() < end, self.raw[-2000:]
            assert self.proc.poll() is None, self.proc.returncode
            self.drain(.05)
    def close(self, sig=None, quit=True):
        if sig: self.proc.send_signal(sig)
        elif quit: self.send('q')
        self.proc.wait(timeout=8)
        assert self.proc.returncode == 0, self.proc.returncode
        assert termios.tcgetattr(self.slave) == self.before, 'terminal not restored'
        os.close(self.master); os.close(self.slave)
    def ticks(self):
        fields = Path(f'/proc/{self.proc.pid}/stat').read_text().split()
        return int(fields[13])+int(fields[14])
    def ready(self):
        path = self.data/'state/ormancy-deck/state.toml'
        return bool(self.raw) and path.exists() and path.stat().st_mtime_ns != self.state_mtime
    def state(self):
        path = self.data/'state/ormancy-deck/state.toml'
        return tomllib.loads(path.read_text()) if path.exists() else {}

def wav(path):
    path.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), 'wb') as out:
        out.setparams((1, 2, 8000, 0, 'NONE', 'not compressed')); out.writeframes(bytes(320))

def regression(binary, base):
    root = base/'music'; wav(root/'song.wav')
    data = base/'session'
    p = Player(binary, root, data)
    p.wait(lambda: p.ready())
    p.send('a'); p.close()
    saved = (data/'state/ormancy-deck/state.toml').read_bytes()
    root.chmod(0)
    try:
        p = Player(binary, root, data)
        p.wait(lambda: 'Temporary session' in p.screen.text())
        p.close()
        assert (data/'state/ormancy-deck/state.toml').read_bytes() == saved
    finally: root.chmod(0o700)
    root.chmod(0)
    try:
        p = Player(binary, root, data)
        p.wait(lambda: 'Temporary session' in p.screen.text())
    finally: root.chmod(0o700)
    p.send('R')
    p.wait(lambda: 'refreshed' in p.screen.text())
    p.close(signal.SIGTERM)
    assert len(tomllib.loads((data/'state/ormancy-deck/state.toml').read_text())['roots'][0]['queue']['tracks']) == 1
    for sig in (signal.SIGINT, signal.SIGHUP):
        p = Player(binary, root, base/f'signal-{sig}')
        p.wait(lambda: p.ready()); p.close(sig)
    print('PASS: inaccessible root preserves saved session; SIGTERM/INT/HUP restore termios', flush=True)

def ui_regression(binary, base, snapshots=None):
    root = base/'ui-music'
    wav(root/'song.wav')
    for i in range(12): wav(root/'Українська 音楽'/f'{i}.wav')
    def start(name):
        p = Player(binary, root, base/name)
        p.wait(p.ready)
        return p
    def capture(p, name):
        if snapshots:
            snapshots.mkdir(parents=True, exist_ok=True)
            (snapshots/f'{name}.txt').write_text(p.screen.text())
    for key, label in [('?', 'Help'), ('w', 'Warnings'), ('s', 'Sort by')]:
        p = start(f'overlay-{label}')
        if key == '?': capture(p, 'p3-folders-120x32')
        p.send(key); p.wait(lambda: label in p.screen.text())
        if key == '?':
            for width in (80, 40):
                p.resize(width,12); p.wait(lambda: 'Help' in p.screen.text())
                p.send('j'*80)
                p.wait(lambda: 'Free listening:' in p.screen.text())
                capture(p, f'p3-help-{width}x12-end')
                p.send('k'*80); p.wait(lambda: 'Enter plays' in p.screen.text())
            p.resize(120,32); p.wait(lambda: 'Enter plays' in p.screen.text())
        p.send('q'); assert p.proc.poll() is None
        p.send('\x1b'); p.close()  # q exits only after returning to the main screen
    for context in ('', '?', 'w', 's', '/', ':'):
        p = start(f'control-c-{ord(context) if context else 0}')
        if context: p.send(context)
        p.send('\x03'); p.close(quit=False)
    p = start('filter-input')
    p.send('/artist:'); p.wait(lambda: 'Invalid filter:' in p.screen.text())
    p.send('x'); p.wait(lambda: 'Invalid filter:' not in p.screen.text())
    p.send('\x7f'); p.wait(lambda: 'Invalid filter:' in p.screen.text())
    p.send('\x7f'); p.wait(lambda: 'Invalid filter:' not in p.screen.text())
    p.send(':'); p.wait(lambda: 'Invalid filter:' in p.screen.text())
    p.send('\x1b'); p.wait(lambda: 'Invalid filter:' not in p.screen.text())
    p.send(':filter artist:\r'); p.wait(lambda: 'Command' in p.screen.text())
    assert ':filter artist:' in p.screen.text()
    p.send('\x1b:filter song\r'); p.wait(lambda: 'Command' not in p.screen.text())
    p.send('/q'); assert p.proc.poll() is None
    p.send('\x1b:q'); assert p.proc.poll() is None
    p.send('\x03'); p.close(quit=False)
    print('PASS: A13-A17 modal quit, Ctrl+C, resize, keyboard and palette filter corrections', flush=True)


def performance(binary, root, data):
    p = Player(binary, root, data)
    started = time.monotonic()
    p.wait(lambda: p.ready(), 60)
    ready_seconds = time.monotonic()-started
    p.send('\x1b[Za')  # folders, append whole root
    p.drain(3)
    samples = []
    for _ in range(5):
        before, started = p.ticks(), time.monotonic()
        p.drain(15)
        samples.append((p.ticks()-before)/os.sysconf('SC_CLK_TCK')/(time.monotonic()-started)*100)
    fields = Path(f'/proc/{p.proc.pid}/stat').read_text().split()
    rss_kib = int(fields[23])*os.sysconf('SC_PAGE_SIZE')//1024
    p.raw.clear(); started = time.monotonic(); p.send('R')
    p.wait(lambda: 'refreshed' in p.screen.text(), 60)
    rescan_seconds = time.monotonic()-started
    p.close()
    assert len(p.state()['roots'][0]['queue']['tracks']) == 10000
    started = time.monotonic(); p = Player(binary, root, data)
    p.wait(lambda: p.ready(), 60)
    restore_seconds = time.monotonic()-started; p.close()
    return dict(samples=samples, median_cpu=statistics.median(samples), ready_seconds=ready_seconds,
                restore_seconds=restore_seconds, rescan_seconds=rescan_seconds, rss_kib=rss_kib)

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', type=Path, default=Path('target/release/ormancy-deck'))
    parser.add_argument('--baseline', type=Path)
    parser.add_argument('--snapshots', type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ormancy-regression-') as tmp:
        base = Path(tmp); regression(args.binary.resolve(), base)
        ui_regression(args.binary.resolve(), base, args.snapshots)
        if args.baseline:
            root = base/'large'
            for d in range(100):
                for n in range(100): wav(root/f'D{d:03}'/f'track{n:04}.wav')
            before = performance(args.baseline.resolve(), root, base/'before')
            print(json.dumps(dict(baseline=before)), flush=True)
            after = performance(args.binary.resolve(), root, base/'after')
            print(json.dumps(dict(result=after)), flush=True)
            assert after['median_cpu'] <= before['median_cpu']*.2, 'CPU reduction below 80%'

if __name__ == '__main__': main()
