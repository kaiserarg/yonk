"""Draws the flock from feathers: goose.py OUT.svg WIDTH HEIGHT X,Y,WIDTH[,OPACITY]...

flock.svg: goose.py f.svg 660 600 150,140,505 20,-15,225,.85 0,395,195,.65, rendered to a
PNG, then halftone.py f.png flock.svg 4.6"""
import math,sys
def P(x,y): return f"{x:.1f} {y:.1f}"
def feather(x,y,ang,L,W,fill,edge,shaft=True):
    c,s=math.cos(ang),math.sin(ang)
    def t(u,v): return P(x+u*c-v*s,y+u*s+v*c)
    d=f"M{t(0,-W*.25)}C{t(L*.3,-W*.62)} {t(L*.8,-W*.55)} {t(L,0)}C{t(L*.86,W*.5)} {t(L*.35,W*.6)} {t(0,W*.25)}Z"
    o=f'<path d="{d}" fill="{fill}" stroke="{edge}" stroke-width="2.2"/>'
    if shaft:o+=f'<path d="M{t(L*.12,0)}L{t(L*.93,0)}" stroke="{edge}" stroke-width=".7"/>'
    return o
def lerp(a,b,t): return a+(b-a)*t
def mix(a,b,t):
    a=[int(a[i:i+2],16) for i in(1,3,5)];b=[int(b[i:i+2],16) for i in(1,3,5)]
    return '#'+''.join(f'{round(lerp(p,q,t)):02x}' for p,q in zip(a,b))
def wing(S,E,Wr,Tp,tone,a0,a1,lens):
    """S shoulder, E elbow, Wr wrist, Tp hand end; feathers sweep from a0 (body) to a1 (tip), degrees"""
    o=[]
    white=mix('#f7f9fa','#77848f',tone);edge=mix('#4d565f','#2c343b',tone)
    blk=mix('#2c3238','#22272c',tone);blke=mix('#6a747e','#4b545c',tone)
    grey=mix('#a9b5c0','#7b8c9b',tone);greye=mix('#83919e','#67788a',tone)
    def along(pts,t):
        n=len(pts)-1;i=min(int(t*n),n-1);f=t*n-i
        return lerp(pts[i][0],pts[i+1][0],f),lerp(pts[i][1],pts[i+1][1],f)
    # secondaries + tertials (body to wrist)
    n=15
    for i in range(n):
        t=i/(n-1);x,y=along([S,E,Wr],t)
        o.append(feather(x,y,math.radians(lerp(a0,lerp(a0,a1,.42),t)),lerp(lens[0],lens[1],t),17,mix(white,edge,.10*(i%2)),edge))
    # primaries, inner first
    n=10
    for i in range(n):
        t=i/(n-1);x,y=along([Wr,Tp],t)
        L=lens[2]*(1-.55*(t-.72)**2*1.2) if t<.72 else lens[2]*(1-.9*(t-.72)**2)
        o.append(feather(x,y,math.radians(lerp(lerp(a0,a1,.46),a1,t)),lerp(lens[1],L,min(1,.35+t)),14.5,blk,blke))
    # primary coverts
    for i in range(9):
        t=i/8;x,y=along([Wr,Tp],t)
        o.append(feather(x,y,math.radians(lerp(lerp(a0,a1,.46),a1,t)),lens[1]*.52,13,grey,greye,False))
    # three rows of coverts
    for r,(k,w,n) in enumerate(((.62,17,14),(.42,15,15),(.24,13,17))):
        for i in range(n):
            t=i/(n-1);x,y=along([S,E,Wr],t)
            o.append(feather(x,y,math.radians(lerp(a0,lerp(a0,a1,.44),t)),lerp(lens[0],lens[1],t)*k,w,mix('#ffffff',white,.4 if tone<.3 else 1),edge,False))
    # leading edge
    q=f'M{P(S[0]+14,S[1]+6)}C{P(S[0]+16,S[1]-30)} {P(E[0]+16,E[1]+20)} {P(E[0]+7,E[1])}S{P(Wr[0]+12,Wr[1]+14)} {P(Wr[0]+5,Wr[1]-2)}L{P(Tp[0]+2,Tp[1]-2)}L{P(Tp[0]-3,Tp[1]+3)}L{P(Wr[0]-7,Wr[1]+7)}L{P(E[0]-10,E[1]+4)}L{P(S[0]-18,S[1]+8)}Z'
    o.append(f'<path d="{q}" fill="{mix("#ffffff",white,.5 if tone<.3 else 1)}"/>')
    return ''.join(o)
body='M96 330C140 312 196 296 250 290C300 284 346 288 384 288C424 288 462 276 500 266C520 261 534 254 550 253C566 252 578 259 582 268C585 276 580 284 570 287C556 291 540 291 524 296C492 306 462 326 424 342C380 360 318 366 262 358C200 350 146 342 96 330Z'
far=wing((372,292),(392,214),(372,140),(352,96),.42,196,262,(118,112,150))
near=wing((350,300),(330,206),(276,134),(236,98),0,176,226,(150,132,190))
tail=''.join(feather(150,326,math.radians(a),78,15,'#eef2f5','#4d565f') for a in (172,186,176,181))
svg=f'''<symbol id="goose" viewBox="0 -100 620 500">
<g fill="none">{far}</g>
<g fill="none">{tail}</g>
<path d="{body}" fill="url(#g-body)"/>
<path d="M150 341C230 352 330 352 398 326C446 306 482 286 530 281C500 300 466 324 424 342C360 368 236 360 150 341Z" fill="#7f97ab" opacity=".55"/>
<g fill="none" stroke="#c3ced8" stroke-width="1.1" stroke-linecap="round"><path d="M398 304c12-1 22-4 32-9M412 314c12-2 22-6 31-12M384 316c10 1 18-1 26-4M396 328c11-2 20-5 28-10M440 292c9-2 17-5 24-9M452 300c8-3 15-6 21-11"/></g>
<path d="M573 259C586 260 602 266 611 274C612 278 609 280 604 280C592 282 581 284 572 285C568 277 568 267 573 259Z" fill="#c9705a"/>
<path d="M573 273C586 275 598 276 609 277C600 280 584 281 572 280Z" fill="#3a2b2a"/>
<path d="M590 265l7 2" stroke="#7d3f33" stroke-width="1.6" stroke-linecap="round"/>
<circle cx="558" cy="265" r="6" fill="#161a20"/>
<g fill="none">{near}</g>
</symbol>'''
grad='<linearGradient id="g-body" x1="0" y1="0" x2="0" y2="1"><stop offset=".15" stop-color="#fff"/><stop offset="1" stop-color="#5a6672"/></linearGradient>'

u=lambda x,y,w,o=1:f'<use href="#goose" x="{x}" y="{y}" width="{w}" height="{w*500/620:.0f}" opacity="{o}"/>'
W,H=int(sys.argv[2]),int(sys.argv[3])
geese=''.join(u(*map(float,a.split(','))) for a in sys.argv[4:])
open(sys.argv[1],'w').write(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" width="{W}" height="{H}"><defs>{grad}{svg}</defs><rect width="{W}" height="{H}" fill="#000"/>{geese}</svg>')
