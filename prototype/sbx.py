#!/usr/bin/env python3
"""Prototype: Servo's macOS policy as a bubblewrap command. usage: sbx.py [--offline] workspace -- cmd..."""
import os,sys,ctypes,struct,re
a=sys.argv[1:]; off='--offline' in a; land='--landlock' in a; a=[x for x in a if x not in('--offline','--landlock')]
ws=os.path.realpath(a[0]); cmd=a[2:]; H=os.path.expanduser('~'); S=H+'/.servo'
tmp=S+'/sessions/s1/tmp'; os.makedirs(tmp,exist_ok=True)
b=['bwrap','--unshare-user','--unshare-pid','--unshare-ipc','--unshare-uts','--unshare-cgroup-try','--disable-userns',
 '--die-with-parent','--new-session','--cap-drop','ALL','--ro-bind','/','/','--dev','/dev','--proc','/proc',
 '--tmpfs','/run','--perms','1777','--tmpfs','/tmp']
if off: b+=['--unshare-net']
for p in ['/run/systemd/resolve','/run/NetworkManager/resolv.conf','/run/current-system','/run/opengl-driver']:
    if os.path.exists(p): b+=['--ro-bind',p,p]
E=os.path.exists
b+=['--bind',ws,ws,'--bind',tmp,tmp]
def hide(p):
    global b
    if not os.path.lexists(p): return
    p=os.path.realpath(p)
    if os.path.isdir(p): b+=['--perms','000','--tmpfs',p,'--remount-ro',p]
    else: b+=['--perms','000','--ro-bind-data','9',p]
for r in ['.gnupg','.aws','.netrc','.bash_history','.docker','.kube','.config/gh','.ssh']: hide(f'{H}/{r}')
if E(H+'/.ssh'):
    i=b.index(H+'/.ssh'); b[i-2]='111'; 
    ro=b.pop(); b.pop()
    for n in os.listdir(H+'/.ssh'):
        if n in('config','known_hosts') or n.endswith('.pub'): b+=['--ro-bind',f'{H}/.ssh/{n}',f'{H}/.ssh/{n}']
    b+=['--remount-ro',H+'/.ssh']
for r in ['secrets.json','credentials.json','run','locks']: hide(f'{S}/{r}')
g=ws+'/.git'
if os.path.isdir(g):
    b+=['--bind',g,g]   # a mount point can't be renamed
    for n in ['config','hooks']:
        if E(f'{g}/{n}'): b+=['--ro-bind',f'{g}/{n}',f'{g}/{n}']
if E(ws+'/.servo.json'): b+=['--ro-bind',ws+'/.servo.json',ws+'/.servo.json']
# every named socket that is left and somebody listens on
for l in open('/proc/net/unix').read().splitlines()[1:]:
    f=l.split(None,7)
    if len(f)==8 and f[7].startswith('/') and not f[7].startswith(('/run/','/tmp/','/var/run/')) and E(f[7]) and f[7]!=os.environ.get('SERVO_SOCKET'):
        try: b+=['--ro-bind','/dev/null',os.path.realpath(f[7])]
        except OSError: pass
r,w=os.pipe(); os.close(w); os.dup2(r,9,inheritable=True)
b+=['--chdir',ws,'--setenv','TMPDIR',tmp,'--']+cmd
if land:
    l=ctypes.CDLL(None,use_errno=True)
    # scope: abstract unix sockets(1) and signals(2), ABI 6
    attr=struct.pack('QQQ',0,0,1|2)
    fd=l.syscall(444,attr,24,0)
    if fd<0: sys.exit('landlock '+os.strerror(ctypes.get_errno()))
    l.prctl(38,1,0,0,0)
    if l.syscall(446,fd,0): sys.exit('landlock restrict '+os.strerror(ctypes.get_errno()))
os.execvp('bwrap',b)
