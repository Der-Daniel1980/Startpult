#!/usr/bin/env python3
"""Holt die Symbole der Programme aus ihren .ico-Dateien nach symbol/linux (PNG für das Menü, RGBA für das Fenster)."""
import struct,zlib,pathlib,re
z=pathlib.Path('symbol/linux'); z.mkdir(exist_ok=True)
def ico(f):
    b=open(f,'rb').read(); n=struct.unpack('<H',b[4:6])[0]; aus={}
    for i in range(n):
        g,l,o=b[6+16*i] or 256,*struct.unpack('<II',b[14+16*i:22+16*i]); aus[g]=b[o:o+l]
    return aus
def rgba(png):
    assert png[24:26]==b'\x08\x06' and png[28]==0
    w,h=struct.unpack('>II',png[16:24]); p=8; d=b''
    while p<len(png):
        l=struct.unpack('>I',png[p:p+4])[0]
        if png[p+4:p+8]==b'IDAT': d+=png[p+8:p+8+l]
        p+=12+l
    d=zlib.decompress(d); s=w*4; vor=bytes(s); aus=b''
    for y in range(h):
        f=d[y*(s+1)]; r=bytearray(d[y*(s+1)+1:(y+1)*(s+1)])
        for i in range(s):
            a=r[i-4] if i>3 else 0; b=vor[i]; c=vor[i-4] if i>3 else 0
            q=a+b-c; pa=min((abs(q-a),0,a),(abs(q-b),1,b),(abs(q-c),2,c))[2]
            r[i]=(r[i]+[0,a,b,(a+b)//2,pa][f])&255
        vor=bytes(r); aus+=vor
    return aus
for n,f in (('tonfang','../Tonfang/symbol/tonfang.ico'),('stimmpult','../Stimmpult/symbol/stimmpult.ico'),('startpult','symbol/startpult.ico')):
    i=ico(f); (z/f'{n}.png').write_bytes(i[256]); (z/f'{n}.rgba').write_bytes(rgba(i[64])); print(n,len(i[256]),len(rgba(i[64])))
