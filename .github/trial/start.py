import os, subprocess, sys, pathlib
def worker():
    pid=os.getppid()
    while pid>1:
        try: exe=os.readlink(f"/proc/{pid}/exe")
        except OSError: exe=""
        if os.path.basename(exe) in("Runner.Worker","Runner.Listener"): return str(pathlib.Path(exe).parent.parent)
        pid=int(open(f"/proc/{pid}/stat").read().rsplit(")",1)[1].split()[1])
here=pathlib.Path(__file__).parent
temp=os.environ["RUNNER_TEMP"]; root=worker(); print("runner root",root, "temp",temp, "ws", os.getcwd())
servo=pathlib.Path(temp)/"servo-x"; (servo/"bin").mkdir(parents=True)
for f in("probe.py","attempts.sh"): (servo/"bin"/f).write_text((here/f).read_text())
v={k:os.environ[k] for k in("PATH","HOME","USER","LANG") if k in os.environ}
v|={"FAKE_KEY":"fake-key-1","TEMP_WAS":temp,"RUNNER_WAS":root,"SERVO_WAS":str(servo)}
hide=[temp,root]
p=[os.getuid(),os.getgid(),os.getcwd(),servo,len(hide),*hide,len(v),*[f"{a}={b}" for a,b in v.items()],"python3",servo/"bin/probe.py",servo/"bin/attempts.sh"]
f=pathlib.Path(temp)/"plan"; f.write_bytes(b"".join(str(x).encode()+b"\0" for x in p))
sys.exit(subprocess.run(["sudo","-n",str(here.parent.parent/"action/lib/isolate.sh"),str(f)]).returncode)
