"""Small ANSI screen decoder for the Linux PTY regression harness."""
import re
import unicodedata

class Screen:
    def __init__(self, cols, rows):
        self.cols, self.rows = cols, rows
        self.grid = [[' '] * cols for _ in range(rows)]
        self.x = self.y = 0
        self.pending = ''
    def feed(self, s):
        s = self.pending + s
        self.pending = ''
        i = 0
        while i < len(s):
            c = s[i]
            if c == '\x1b':
                if i + 1 >= len(s): self.pending = s[i:]; break
                if s[i+1] == '[':
                    m = re.match(r'\x1b\[([0-?]*)([ -/]*)([@-~])', s[i:])
                    if not m: self.pending = s[i:]; break
                    raw, _, cmd = m.groups()
                    p = [int(v) if v else 0 for v in raw.lstrip('?').split(';')]
                    v = p[0] or 1
                    if cmd in 'Hf':
                        self.y = max(0, min(self.rows-1, v-1)); self.x = max(0,min(self.cols-1,(p[1] if len(p)>1 and p[1] else 1)-1))
                    elif cmd == 'G': self.x = min(self.cols-1,v-1)
                    elif cmd == 'd': self.y = min(self.rows-1,v-1)
                    elif cmd == 'A': self.y = max(0,self.y-v)
                    elif cmd == 'B': self.y = min(self.rows-1,self.y+v)
                    elif cmd == 'C': self.x = min(self.cols-1,self.x+v)
                    elif cmd == 'D': self.x = max(0,self.x-v)
                    elif cmd == 'J':
                        if p[0] in (2,3): self.grid = [[' ']*self.cols for _ in range(self.rows)]
                        elif p[0] == 0:
                            self.grid[self.y][self.x:] = [' '] * (self.cols-self.x)
                            for y in range(self.y+1,self.rows): self.grid[y]=[' ']*self.cols
                    elif cmd == 'K':
                        a,b = (0,self.cols) if p[0]==2 else ((0,self.x+1) if p[0]==1 else (self.x,self.cols))
                        self.grid[self.y][a:b]=[' ']*(b-a)
                    elif cmd == 'X': self.grid[self.y][self.x:min(self.cols,self.x+v)]=[' ']*min(v,self.cols-self.x)
                    i += m.end(); continue
                if s[i+1] == ']':
                    m = re.search(r'\x07|\x1b\\',s[i+2:])
                    if not m: self.pending=s[i:]; break
                    i += 2+m.end(); continue
                i += 2; continue
            if c == '\r': self.x=0
            elif c == '\n': self.y=min(self.rows-1,self.y+1)
            elif c == '\b': self.x=max(0,self.x-1)
            elif ord(c)>=32 and c!='\x7f':
                width = 0 if unicodedata.combining(c) else (2 if unicodedata.east_asian_width(c) in 'WF' else 1)
                if width:
                    if self.x >= self.cols: self.x=0; self.y=min(self.rows-1,self.y+1)
                    self.grid[self.y][self.x]=c
                    if width==2 and self.x+1<self.cols: self.grid[self.y][self.x+1]=''
                    self.x += width
                elif self.x: self.grid[self.y][min(self.x-1,self.cols-1)]+=c
            i += 1
    def text(self): return '\n'.join(''.join(row) for row in self.grid)
