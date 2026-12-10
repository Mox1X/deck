#!/usr/bin/env python3
"""Tracks Enter never edits Queue, including across session restoration."""
from pathlib import Path
import tempfile
import wave
from regression import Player

with tempfile.TemporaryDirectory(prefix='ormancy-enter-') as temp:
    base=Path(temp); root=base/'music'; data=base/'xdg'; root.mkdir()
    for name in ('a.wav','b.wav'):
        with wave.open(str(root/name),'wb') as out:
            out.setparams((1,2,8000,0,'NONE','not compressed')); out.writeframes(bytes(8000*2*30))
    binary=Path('target/release/ormancy-deck').resolve()
    p=Player(binary,root,data); p.wait(p.ready)
    def state(): return p.state()['roots'][0]
    def queue(): return state()['queue']
    p.send(':queue clear\r'); p.send('\r')
    p.wait(lambda: 'single_playback' in state())
    assert not queue()['tracks']
    p.send('a'); p.wait(lambda: len(queue()['tracks'])==1)
    p.send('\r'); p.wait(lambda: 'single_playback' not in state())
    ids=queue()['item_ids']; current=queue()['current_id']
    p.send('\r'); assert queue()['item_ids']==ids
    p.send(':playlists\r'); p.send('nEnter test\r'); p.send('\x1b')
    p.send('j\r'); p.wait(lambda: 'single_playback' in state())
    assert queue()['item_ids']==ids
    assert not state()['playlist_binding']['dirty']
    assert 'Single track' in p.screen.text()
    Path('verification/single-playback-120x32.txt').write_text(p.screen.text())
    p.send('n'); p.wait(lambda: 'single_playback' not in state())
    assert queue()['current_id']==current
    p.send('\r'); p.wait(lambda: 'single_playback' in state())
    p.close()
    p=Player(binary,root,data); p.wait(p.ready)
    assert 'single_playback' in p.state()['roots'][0]
    assert 'Ⅱ' in p.screen.text(),p.screen.text()
    assert p.state()['roots'][0]['queue']['item_ids']==ids
    p.close()
print('PASS: Enter preserves Queue, duplicates and saved playlist; a appends; Next returns to Queue; single session restores paused')
