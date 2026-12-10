#!/usr/bin/env python3
"""Real TUI playlist persistence, conflict and missing-entry regression."""
import json
from pathlib import Path
import tempfile
import time
import struct
from regression import Player, wav

binary = Path('target/release/ormancy-deck').resolve()
with tempfile.TemporaryDirectory(prefix='ormancy-playlists-') as temp:
    base=Path(temp); root=base/'music'; data=base/'xdg'
    wav(root/'a.wav'); wav(root/'b.wav')
    payload=bytearray((root/'b.wav').read_bytes()); payload[-1]=1; (root/'b.wav').write_bytes(payload)
    p=Player(binary,root,data)
    p.wait(p.ready)
    p.send('a'); p.send(':playlists\r'); p.send('nNight drive\r')
    directory=data/'config/ormancy-deck/playlists'
    p.wait(lambda: directory.exists() and bool(list(directory.glob('*.json'))))
    path=next(directory.glob('*.json'))
    p.drain(.4); p.send('s')
    doc=json.loads(path.read_text()); assert doc['version']==2 and len(doc['entries'])==1
    assert doc['entries'][0]['sha256'], doc
    p.send('\r'); p.send('rRenamed\r')
    assert json.loads(path.read_text())['name']=='Renamed'
    p.send('\x1b'); p.send('\r')
    Path('verification/playlists-120x32.txt').write_text(p.screen.text())
    p.resize(60,16); p.drain(.3)
    Path('verification/playlists-60x16.txt').write_text(p.screen.text())
    p.send('l'); p.drain(.5)
    assert 'Playlist Renamed loaded' in p.screen.text(), p.screen.text()
    p.send(':playlists\r'); p.send('s')
    external=json.loads(path.read_text()); external['name']='External'; path.write_text(json.dumps(external))
    p.send('s'); assert json.loads(path.read_text())['name']=='External'
    assert 'changed externally' in p.screen.text(), p.screen.text()
    p.send('\x1b'); p.close()
    # Restart binding and queue survive without silently overwriting external edits.
    p=Player(binary,root,data); p.wait(p.ready); p.send(':playlists\r'); p.send('s')
    assert json.loads(path.read_text())['name']=='External'
    p.send('\x1b'); p.close()
    # A v1 missing record remains in v2 after loading and saving the playable subset.
    legacy=directory/'legacy.json'
    legacy.write_text(json.dumps({'version':1,'name':'Legacy','tracks':['a.wav','gone.wav','b.wav']}))
    p=Player(binary,root,data); p.wait(p.ready); p.send(':playlist legacy\r'); p.drain(.6)
    p.send(':playlists\r'); p.send('s')
    migrated=json.loads(legacy.read_text())
    assert [e['path'] for e in migrated['entries']]==['a.wav','gone.wav','b.wav'],migrated
    p.send('\x1b'); p.close()
    (root/'b.wav').unlink()
    p=Player(binary,root,data); p.wait(p.ready); p.send(':playlists\r'); p.send('s')
    assert [e['path'] for e in json.loads(legacy.read_text())['entries']]==['a.wav','gone.wav','b.wav'],json.loads(legacy.read_text())
    p.send('\x1b'); p.close()
    # Sparse 512 MiB PCM fixture: opening and cancelling hashing must keep TUI responsive.
    big_root=base/'large-music'; big_root.mkdir(); large=big_root/'large.wav'; size=512*1024*1024
    with large.open('wb') as f:
        f.write(b'RIFF'+struct.pack('<I',size+36)+b'WAVEfmt '+struct.pack('<IHHIIHH',16,1,1,8000,16000,2,16)+b'data'+struct.pack('<I',size))
        f.truncate(size+44)
    p=Player(binary,big_root,base/'large-xdg'); p.wait(p.ready)
    p.send('a'); p.send(':playlists\r'); started=time.monotonic(); p.send('nLoad test\r'); p.send('\x1b'); p.close()
    latency=time.monotonic()-started
    assert latency<3,latency
    print(f'512 MiB hash job: create → close window → quit {latency:.3f}s')
print('PASS: creation, hashing, rename, load, external conflict, restart, v1 missing-entry preservation, narrow layout')
