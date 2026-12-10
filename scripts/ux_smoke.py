#!/usr/bin/env python3
"""Contributor-safe PTY coverage for queue guards and contextual UI."""
import json
from pathlib import Path
import tempfile
import wave
from regression import Player, wav

binary=Path('target/release/ormancy-deck').resolve()
with tempfile.TemporaryDirectory(prefix='ormancy-ux-') as tmp:
    base=Path(tmp);root=base/'music';data=base/'xdg'
    wav(root/'Album/alpha.wav');wav(root/'Album/beta.wav');wav(root/'Other/gamma.wav')
    for file in root.rglob('*.wav'):
        with wave.open(str(file),'wb') as out:
            out.setparams((1,2,8000,0,'NONE','not compressed'));out.writeframes(bytes(8000*2*30))
    directory=data/'config/ormancy-deck/playlists';directory.mkdir(parents=True)
    a=directory/'A.json';a.write_text(json.dumps({'version':1,'name':'A — opened document','tracks':['Album/alpha.wav']}))
    config=directory.parent/'config.toml'
    config.write_text('[interface]\nshow_cava=false\n[keys]\nactivate=["x"]\nqueue_append=["v"]\nplaylists=["m"]\nclear_filter=["ctrl+k"]\n')
    p=Player(binary,root,data);p.wait(p.ready)
    def state():return p.state()['roots'][0]
    def count():return len(state()['queue']['tracks'])
    p.send('v');p.wait(lambda:count()==1)
    p.send(':queue clear\r');assert 'Unsaved Queue' in p.screen.text(),p.screen.text()
    (Path('verification')/'ux-confirm-120x32.txt').write_text(p.screen.text())
    assert count()==1;p.send('\x1b');p.send('\x1b');assert count()==1
    p.send(':queue save-as B\r');p.wait(lambda: 'playlist_binding' in state())
    b=Path(state()['playlist_binding']['path']);before=b.read_bytes();p.send('v')
    p.send(':playlist A\r');assert 'Unsaved Queue' in p.screen.text();assert count()==2
    p.send('\x1b');p.send('\x1b')
    p.send('m');p.send('j'*sorted(f.stem for f in directory.glob('*.json')).index('A')+'\r')
    assert 'A — opened document' in p.screen.text(),p.screen.text()
    p.send('s');assert b.read_bytes()==before
    p.send('rRenamed A\r');assert json.loads(a.read_text())['name']=='Renamed A';assert b.read_bytes()==before
    p.send('q');assert p.proc.poll() is None
    p.send('\x1b');p.send('s');assert 'B' in p.screen.text();assert len(json.loads(b.read_text())['entries'])==2
    p.send('\x1b')
    p.send(':filter alpha\r');p.send(':queue shuffle-tracks\r')
    p.wait(lambda:count()==1 and 'playlist_binding' not in state())
    assert state()['queue']['shuffle'];assert b.exists()
    p.send('/x');p.send('\x1b');assert 'alpha' in p.screen.text()
    p.send('\x0b');assert '/ alpha' not in p.screen.text()
    p.send('jx');(Path('verification')/'ux-main-120x32.txt').write_text(p.screen.text())
    p.send(':typo\r');assert ':typo' in p.screen.text() and 'unknown command' in p.screen.text()
    (Path('verification')/'ux-palette-120x32.txt').write_text(p.screen.text())
    p.send('\x1b');p.send(':shuffle o');p.send('\x1b[B');p.send('\t');assert ':shuffle off' in p.screen.text()
    p.send('\x1b')
    p.resize(60,16);p.drain(.2);p.send('\x1b[Z');p.send('j');p.send('x')
    assert 'Tracks · Album' in p.screen.text(),p.screen.text()
    assert 'x Play' in p.screen.text(),p.screen.text()
    p.send('m');p.send('\r');p.send('r')
    p.send('Very long playlist name with Unicode 音楽 '*3)
    for width,height in [(60,16),(40,12)]:
        if width!=60:p.resize(width,height)
        p.drain(.3)
        text=p.screen.text();assert 'Enter Confirm' in text and 'Esc Cancel' in text,text
        (Path('verification')/f'ux-input-{width}x{height}.txt').write_text(text)
    p.send('\x1b');p.send('\x1b');p.send('\x1b');p.close()
    # Inspect a long document with missing paths without replacing Queue.
    long=directory/'long.json';long.write_text(json.dumps({'version':1,'name':'Long Paths','tracks':['Missing/'+'音楽-long-path/'*15+f'{i}.flac' for i in range(100)]}))
    p=Player(binary,root,data,width=120,height=32);p.wait(p.ready);p.send('m');p.send('k'*100+'j'*sorted(f.stem for f in directory.glob('*.json')).index('long')+'\r')
    p.wait(lambda:'Long Paths' in p.screen.text());p.send('j'*120)
    for width,height in [(120,32),(60,16),(40,12)]:
        if width!=120:p.resize(width,height)
        p.drain(.3);text=p.screen.text();assert 'Esc Back' in text and 'Relink' in text,text
        (Path('verification')/f'ux-paths-{width}x{height}.txt').write_text(text)
    p.send('r');p.send('A long replacement name 音楽'*4);assert 'Esc Cancel' in p.screen.text()
    p.send('\x1b');p.send('\x1b');p.send('\x1b');p.close()
    # Unbound save-and-load asks for a name and Cancel keeps every entry.
    data2=base/'manual';p=Player(binary,root,data2);p.wait(p.ready);p.send('a')
    playlists=data2/'config/ormancy-deck/playlists';playlists.mkdir(exist_ok=True)
    target=playlists/'target.json';target.write_text(json.dumps({'version':1,'name':'Target','tracks':['Other/gamma.wav']}))
    p.send(':playlist target\r');p.send('s');assert 'New playlist name' in p.screen.text(),p.screen.text()
    p.send('\x1b');assert 'Esc Cancel' in p.screen.text();p.send('sSaved manual\r')
    p.wait(lambda: p.state()['roots'][0].get('playlist_binding',{}).get('document',{}).get('name')=='Target')
    saved=[json.loads(f.read_text()) for f in playlists.glob('*.json') if f!=target]
    assert len(saved)==1 and saved[0]['entries'][0]['path']=='Album/alpha.wav'
    p.close()
print('PASS: preview A / Queue B, manual guards, cancel and save-and-load, shuffle detach, filter rollback, palette correction, custom keys, narrow navigation and pinned input')
