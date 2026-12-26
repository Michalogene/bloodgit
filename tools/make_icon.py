"""Draws assets/bloodgit.ico from the same shape the app draws. Standard library only."""
import struct, zlib, math, pathlib

def bez(p, n=24):
    out = []
    for i in range(n):
        t = i / n; u = 1 - t
        out.append(tuple(u**3*p[0][k] + 3*u*u*t*p[1][k] + 3*u*t*t*p[2][k] + t**3*p[3][k] for k in (0, 1)))
    return out

DROP = (bez([(.5,0),(.62,.2),(.9,.42),(.9,.62)]) + bez([(.9,.62),(.9,.84),(.72,1),(.5,1)])
        + bez([(.5,1),(.28,1),(.1,.84),(.1,.62)]) + bez([(.1,.62),(.1,.42),(.38,.2),(.5,0)]))
EDGES = list(zip(DROP, DROP[1:] + DROP[:1]))

def in_drop(x, y):
    c = False
    for (x1, y1), (x2, y2) in EDGES:
        if (y1 > y) != (y2 > y) and x < (x2-x1)*(y-y1)/(y2-y1)+x1:
            c = not c
    return c

def seg(x, y, a, b):
    dx, dy = b[0]-a[0], b[1]-a[1]
    t = max(0, min(1, ((x-a[0])*dx+(y-a[1])*dy)/(dx*dx+dy*dy)))
    return math.hypot(x-a[0]-t*dx, y-a[1]-t*dy)

def white(x, y):
    return (seg(x, y, (.39,.46), (.39,.8)) < .038 or seg(x, y, (.39,.7), (.63,.54)) < .038
            or any(math.hypot(x-cx, y-cy) < .085 for cx, cy in ((.39,.44),(.39,.8),(.64,.53))))

def png(n):
    ss = 4; rows = []
    for py in range(n):
        row = bytearray([0])
        for px in range(n):
            r = g = b = a = 0
            for sy in range(ss):
                for sx in range(ss):
                    x = ((px+(sx+.5)/ss)/n - .02)/.96; y = ((py+(sy+.5)/ss)/n - .02)/.96
                    if in_drop(x, y):
                        c = (255,255,255) if white(x, y) else (int(224-40*y), int(58-24*y), int(80-24*y))
                        r += c[0]; g += c[1]; b += c[2]; a += 1
            row += bytes([r//a, g//a, b//a, a*255//(ss*ss)] if a else [0,0,0,0])
        rows.append(bytes(row))
    ch = lambda t, d: struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t+d))
    return (b'\x89PNG\r\n\x1a\n' + ch(b'IHDR', struct.pack('>IIBBBBB', n, n, 8, 6, 0, 0, 0))
            + ch(b'IDAT', zlib.compress(b''.join(rows), 9)) + ch(b'IEND', b''))

sizes = [16, 20, 24, 32, 48, 256]
imgs = [png(n) for n in sizes]
off = 6 + 16*len(sizes); head = struct.pack('<HHH', 0, 1, len(sizes))
for n, d in zip(sizes, imgs):
    head += struct.pack('<BBBBHHII', n % 256, n % 256, 0, 0, 1, 32, len(d), off); off += len(d)
out = pathlib.Path(__file__).parent.parent / 'assets' / 'bloodgit.ico'
out.write_bytes(head + b''.join(imgs)); print(out, out.stat().st_size)
