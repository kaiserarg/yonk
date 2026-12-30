"""Halftone: PNG -> SVG of round dots. dots.py IN.png OUT.svg PITCH"""
import sys
from PIL import Image
im=Image.open(sys.argv[1]).convert('RGB');W,H=im.size;p=float(sys.argv[3])
sm=im.resize((int(W/p*2),int(H/p*2)),Image.BOX)
lv={};bill={}
r=0;y=p/2
while y<H:
    x=p/2+(p/2 if r%2 else 0)
    while x<W:
        q=sm.getpixel((min(int(x/p*2),sm.width-1),min(int(y/p*2),sm.height-1)))
        b=(q[0]*.3+q[1]*.59+q[2]*.11)/255
        hot=q[0]-q[2]>50
        if b>.035:
            v=max(1,min(7,round((b**.85)*7))); v=max(v,6) if hot else v
            (bill if hot else lv).setdefault(v,[]).append((x,y))
        x+=p
    y+=p*.866;r+=1
def path(ps):
    o='';
    for x,y in ps:o+=f'M{x:.4g} {y:.4g}h0'
    return o
o=f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" width="{W}" height="{H}" fill="none" stroke-linecap="round">'
for c,g in (('#f4f5f2',lv),('#ff7a3d',bill)):
    for v,ps in sorted(g.items()): o+=f'<path stroke="{c}" stroke-width="{p*(.16+.108*v):.2f}" d="{path(ps)}"/>'
open(sys.argv[2],'w').write(o+'</svg>\n');print(sum(map(len,lv.values())),sum(map(len,bill.values())))
