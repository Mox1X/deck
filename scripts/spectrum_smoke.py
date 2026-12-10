"""Real PipeWire spectrum check and optional process-tree comparison."""
import argparse
import json
import math
import os
from pathlib import Path
import socket
import statistics
import struct
import subprocess
import tempfile
import time
import wave
from regression import Player

def metrics(p):
    children=Path(f'/proc/{p.proc.pid}/task/{p.proc.pid}/children').read_text().split()
    ticks=rss=0
    for pid in [str(p.proc.pid),*children]:
        try:
            fields=Path(f'/proc/{pid}/stat').read_text().split()
            ticks+=int(fields[13])+int(fields[14]);rss+=int(fields[23])*os.sysconf('SC_PAGE_SIZE')//1024
        except FileNotFoundError: pass
    return ticks,rss,len(children)

def capture_nodes(p):
    graph=json.loads(subprocess.check_output(['pw-dump']))
    owned={x['id'] for x in graph if str(x.get('info',{}).get('props',{}).get('application.process.id'))==str(p.proc.pid)}
    return [x for x in graph if x.get('info',{}).get('props',{}).get('media.class')=='Stream/Input/Audio' and (x.get('info',{}).get('props',{}).get('client.id') in owned or str(x.get('info',{}).get('props',{}).get('application.process.id'))==str(p.proc.pid))]

def run(binary,base,root,native):
    config=base/'config/ormancy-deck/config.toml';config.parent.mkdir(parents=True)
    config.write_text('[interface]\nshow_cava=true\n')
    path=base/'spectrum.sock'
    p=Player(binary,root,base,extra_args=['--spectrum-socket',str(path)] if native else [])
    p.wait(p.ready)
    conn=None;buffer=b'';last={}
    if native:
        conn=socket.socket(socket.AF_UNIX);conn.connect(str(path));conn.setblocking(False)
    def drain(seconds):
        nonlocal buffer,last
        deadline=time.monotonic()+seconds
        while time.monotonic()<deadline:
            p.drain(.01)
            if conn:
                try: buffer+=conn.recv(65536)
                except BlockingIOError: pass
                while b'\n' in buffer:
                    line,buffer=buffer.split(b'\n',1);last=json.loads(line)
    started=time.monotonic();p.send('\r')
    deadline=started+12
    while True:
        drain(.02)
        if native:
            present=last.get('state')=='running' and max(last.get('levels',[0]))>0
        else:
            present=any(c in '▁▂▃▄▅▆▇█' for row in p.screen.grid[24:27] for c in row)
        if present: break
        assert time.monotonic()<deadline,(p.screen.text(),last)
    first=time.monotonic()-started
    drain(2)
    if native: assert capture_nodes(p), "no owned capture node found during playback"
    samples=[]
    for _ in range(3):
        before=metrics(p)[0];started=time.monotonic();drain(3)
        samples.append((metrics(p)[0]-before)/os.sysconf('SC_CLK_TCK')/(time.monotonic()-started)*100)
    _,rss,children=metrics(p)
    p.send(':panel cava off\r');drain(.5)
    if native:
        assert last.get('state')=='running',last  # subscriber keeps producer alive
        conn.close();conn=None;drain(.5)
        captures=capture_nodes(p)
        assert not captures,captures
    before=metrics(p)[0];started=time.monotonic();drain(3)
    hidden_cpu=(metrics(p)[0]-before)/os.sysconf('SC_CLK_TCK')/(time.monotonic()-started)*100
    p.close()
    if native: assert not path.exists()
    return dict(first_visible_frame_seconds=first,cpu_samples=samples,median_process_tree_cpu=statistics.median(samples),rss_tree_kib=rss,children=children,hidden_no_subscriber_cpu=hidden_cpu)

def main():
    parser=argparse.ArgumentParser();parser.add_argument('--binary',type=Path,default=Path('target/release/ormancy-deck'));parser.add_argument('--baseline',type=Path);args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ormancy-spectrum-smoke-') as tmp:
        base=Path(tmp);root=base/'music';root.mkdir()
        with wave.open(str(root/'tone.wav'),'wb') as f:
            f.setparams((1,2,48000,0,'NONE','not compressed'))
            data=b''.join(struct.pack('<h',int(math.sin(i*math.tau*1000/48000)*500)) for i in range(48000))
            f.writeframes(data*40)
        if args.baseline: print(json.dumps(dict(baseline=run(args.baseline.resolve(),base/'before',root,False))),flush=True)
        print(json.dumps(dict(native=run(args.binary.resolve(),base/'after',root,True))),flush=True)

if __name__=='__main__':main()
