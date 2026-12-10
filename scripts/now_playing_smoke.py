#!/usr/bin/env python3
"""Real libmpv lifecycle, JSONL subscriptions and spectrum coexistence."""
import json
from pathlib import Path
import socket
import statistics
import struct
import tempfile
import time
from regression import Player

def chunk(kind,data):return kind+struct.pack('<I',len(data))+data+(b'\0' if len(data)%2 else b'')
def wav(path,tags=False):
    fmt=chunk(b'fmt ',struct.pack('<HHIIHH',1,1,8000,16000,2,16))
    data=chunk(b'data',bytes(8000*2*30))
    info=chunk(b'LIST',b'INFO'+chunk(b'INAM',b'Socket Song\0')+chunk(b'IART',b'Socket Artist\0')+chunk(b'IPRD',b'Socket Album\0')) if tags else b''
    body=b'WAVE'+fmt+data+info;path.write_bytes(b'RIFF'+struct.pack('<I',len(body))+body)
class Client:
    def __init__(self,path):
        self.socket=socket.socket(socket.AF_UNIX);self.socket.connect(str(path));self.socket.setblocking(False);self.buffer=b'';self.frames=[]
    def drain(self):
        while True:
            try:data=self.socket.recv(65536)
            except BlockingIOError:break
            if not data:return False
            self.buffer+=data
            while b'\n' in self.buffer:
                line,self.buffer=self.buffer.split(b'\n',1);self.frames.append((time.monotonic(),json.loads(line)))
        return True
    def wait(self,p,predicate,timeout=5):
        end=time.monotonic()+timeout
        while time.monotonic()<end:
            self.drain()
            for _,f in reversed(self.frames):
                if predicate(f):return f
            p.drain(.01)
        raise AssertionError((self.frames[-8:],p.screen.text()))
    def close(self):self.socket.close()

with tempfile.TemporaryDirectory(prefix='ormancy-now-playing-') as temp:
    base=Path(temp);root=base/'music';root.mkdir();wav(root/'a-tagged.wav',True);wav(root/'b-untagged.wav');(root/'z-broken.mp3').write_bytes(b'not audio')
    path=base/'now.sock';spectrum=base/'spectrum.sock'
    binary=Path('target/release/ormancy-deck').resolve()
    p=Player(binary,root,base/'xdg',extra_args=('--now-playing-socket',str(path),'--spectrum-socket',str(spectrum)))
    p.wait(p.ready);client=Client(path);initial=client.wait(p,lambda f:True)
    assert initial=={'version':1,'type':'now_playing','state':'stopped','playback_id':None,'track':None,'position_ms':None,'duration_ms':None},initial
    spec=Client(spectrum);assert spec.wait(p,lambda f:True)['type']=='spectrum'
    client.socket.shutdown(socket.SHUT_WR)
    p.send('\r');playing=client.wait(p,lambda f:f['state']=='playing');pid=playing['playback_id']
    assert playing['track']=={'path':str(root/'a-tagged.wav'),'title':'Socket Song','artist':'Socket Artist','album':'Socket Album'},playing
    assert playing['duration_ms']==30000,playing
    start=time.monotonic()
    while time.monotonic()-start<1.2:client.drain();p.drain(.01)
    ticks=[t for t,f in client.frames if f['state']=='playing' and f['position_ms'] is not None]
    intervals=[b-a for a,b in zip(ticks,ticks[1:]) if .03<b-a<.3];median=statistics.median(intervals);assert .07<=median<=.16,intervals
    p.send(' ');paused=client.wait(p,lambda f:f['state']=='paused');assert paused['playback_id']==pid
    pos=paused['position_ms'];p.send('l');seek=client.wait(p,lambda f:f['state']=='paused' and f['position_ms'] is not None and f['position_ms']>=pos+4500);assert seek['playback_id']==pid
    p.send(' ');client.wait(p,lambda f:f['state']=='playing' and (f['position_ms'] or 0)>=pos+4500)
    p.send('\r');again=client.wait(p,lambda f:f['state']=='playing' and f['playback_id']!=pid);assert again['track']['path']==str(root/'a-tagged.wav')
    reconnect=Client(path);assert reconnect.wait(p,lambda f:True)['playback_id']==again['playback_id'];reconnect.close()
    p.send('j\r');untagged=client.wait(p,lambda f:f['state']=='playing' and f['track']['path']==str(root/'b-untagged.wav'))
    assert all(untagged['track'][key] is None for key in ['title','artist','album']),untagged
    p.send('n');stopped=client.wait(p,lambda f:f['state']=='stopped');assert all(stopped[k] is None for k in ['playback_id','track','position_ms','duration_ms'])
    p.send('j\r');client.wait(p,lambda f:f['state']=='loading' or f['state']=='stopped');p.drain(.4);client.drain();assert client.frames[-1][1]['state']=='stopped',client.frames[-5:]
    # Restored singleton must retain its observed seek and be paused.
    p.send('kk\r');client.wait(p,lambda f:f['state']=='playing');p.send('l');p.drain(.15);p.close();assert not path.exists();client.close();spec.close()
    p=Player(binary,root,base/'xdg',extra_args=('--now-playing-socket',str(path)))
    p.wait(p.ready);client=Client(path);restored=client.wait(p,lambda f:f['state']=='paused' and (f['position_ms'] or 0)>=4500);assert restored['track']['path']==str(root/'a-tagged.wav')
    p.close();assert client.drain() is False;client.close();assert not path.exists()
    print(f'PASS: tagged/null metadata, ID reload/pause/seek, stop/error, paused restore, reconnect/EOF, half-close, both sockets; median position interval {median*1000:.1f} ms')
