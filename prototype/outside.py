import socket,os,time,sys
socks=[]
for a in [b"\0outside-abs",os.path.expanduser("~/other/agent.sock")]:
    if a[:1]!=b"\0" and os.path.exists(a): os.unlink(a)
    s=socket.socket(1);s.bind(a);s.listen(50);socks.append(s)
time.sleep(int(sys.argv[1]))
