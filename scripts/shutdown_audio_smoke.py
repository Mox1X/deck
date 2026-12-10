#!/usr/bin/env python3
"""Measure disappearance of the player's real PipeWire output on shutdown."""
import json
import math
import os
from pathlib import Path
import signal
import struct
import subprocess
import tempfile
import threading
import time
import wave
from regression import Player

def output_nodes(pid):
    graph=json.loads(subprocess.check_output(['pw-dump'],timeout=3))
    return [o['id'] for o in graph if o.get('info',{}).get('props',{}).get('node.name','').startswith(f'ormancy-deck-{pid}-')
            and o.get('info',{}).get('props',{}).get('media.class')=='Stream/Output/Audio']

with tempfile.TemporaryDirectory(prefix='ormancy-shutdown-') as temp:
    base=Path(temp);root=base/'music';root.mkdir()
    with wave.open(str(root/'tone.wav'),'wb') as out:
        out.setparams((1,2,48000,0,'NONE','not compressed'))
        second=b''.join(struct.pack('<h',int(200*math.sin(2*math.pi*440*i/48000))) for i in range(48000))
        out.writeframes(second*30)
    for label,sig in [('q',None),('Ctrl+C',signal.SIGINT),('SIGTERM',signal.SIGTERM),('SIGHUP',signal.SIGHUP)]:
        p=Player(Path('target/release/ormancy-deck').resolve(),root,base/label)
        p.wait(p.ready);p.send('\r');p.wait(lambda: bool(output_nodes(p.proc.pid)))
        # Enlarge saved Queue without interrupting the solo tone. Start a hash job too.
        p.send('a'*100);p.send(':playlists\r');p.send('nShutdown test\r');p.send('\x1b')
        started=time.monotonic()
        if sig: p.proc.send_signal(sig)
        else: os.write(p.master,b'q')
        while output_nodes(p.proc.pid):
            assert time.monotonic()-started<3,(label,'audio output remains alive')
            time.sleep(.005)
        elapsed=time.monotonic()-started
        p.close(quit=False)
        assert elapsed<.250,(label,elapsed)
        print(f'{label}: PipeWire output removed in {elapsed*1000:.1f} ms; old process exited')
        # A new instance restores paused, and has no old process supplying audio.
        newer=Player(Path('target/release/ormancy-deck').resolve(),root,base/label)
        newer.wait(newer.ready);assert p.proc.poll() is not None;newer.close()
print('PASS: real PipeWire shutdown and second-instance regression')
