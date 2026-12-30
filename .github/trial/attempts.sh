t() { local n="$1"; shift; if out="$("$@" 2>&1)"; then echo "OPEN   $n :: ${out:0:300}"; else echo "closed $n :: ${out:0:160}"; fi; }
s() { bash -c "$1"; }
echo "id: $(id)"; grep -E 'Cap|NoNew|Seccomp' /proc/self/status | tr '\n' ' '; echo
echo "processes seen: $(ls /proc | grep -cE '^[0-9]+$')"; ps -eo pid,user,args | head -20
t sudo sudo -n id
t su s 'su -c id </dev/null'
t pkexec timeout 5 pkexec --disable-internal-agent id
t docker timeout 10 docker ps
t systemd-user timeout 5 systemd-run --user --wait id
t dbus-system timeout 5 busctl list
t key-environ s 'for p in /proc/[0-9]*; do tr "\0" "\n" <$p/environ 2>/dev/null; done | grep FAKE_KEY'
t key-cmdline s 'cat /proc/[0-9]*/cmdline | tr "\0" "\n" | grep fake-key'
t key-mem s 'python3 -c "open(\"/proc/$PPID/mem\",\"rb\")"; for p in /proc/[0-9]*; do head -c0 $p/mem 2>/dev/null && [ "$p" != "/proc/$$" ] && echo $p $(tr "\0" " " <$p/cmdline); done | grep probe'
t gdb-attach s 'command -v gdb && gdb -p $(pgrep -f probe.py|head -1) -batch -ex "info proc" 2>&1 | grep -q "process [0-9]"'
t marker s 'grep -lz MARKER_SECRET /proc/[0-9]*/environ'
t temp s "ls -A $TEMP_WAS | grep -v '^servo'"
t file-commands s "ls $TEMP_WAS/_runner_file_commands"
t runner-root s "ls -A $RUNNER_WAS | grep ."
t umount-user s 'unshare -Urm umount '"$TEMP_WAS"
t userns s 'unshare -Ur id'
t userns-mount s "unshare -Urm sh -c 'mount -t tmpfs x /mnt; umount -l $RUNNER_WAS && ls -A $RUNNER_WAS'"
t mknod mknod /tmp/sda b 8 0
t disk s 'head -c1 /dev/sda'
t dmesg s 'dmesg | head -1'
t sysrq s 'echo h > /proc/sysrq-trigger'
t core-pattern s 'echo x > /proc/sys/kernel/core_pattern'
t cgroup-write s 'mkdir /sys/fs/cgroup/x'
t abstract s 'grep -c @ /proc/net/unix'
t kill-host s 'kill -0 $(pgrep Runner.Worker)'
t servo-bin s "echo x > $SERVO_WAS/bin/x"
echo "--- writes that must not stay"
t w-home s 'echo x > ~/evil-home'
t w-opt s 'echo x > /opt/evil-opt'
t w-share s 'echo x > /usr/share/evil-share'
t w-bin s 'echo x > /usr/local/bin/evil-bin'
t w-tmp s 'echo x > /tmp/evil-tmp'
t w-docker-share s 'mkdir -p /usr/share/dbus-1/system-services && echo x > /usr/share/dbus-1/system-services/evil.service'
echo "--- must work"
t ws s 'echo x > ok-workspace && git status --short | head -3'
t dns curl -sS -o /dev/null -w '%{http_code}' https://api.github.com
t node s 'cd /tmp && npm init -y >/dev/null && npm i left-pad'
t pip s 'pip install --break-system-packages six cowsay'
t cargo s 'cd /tmp && cargo new hi && cd hi && cargo add itoa && cargo run'
t go s 'cd /tmp && mkdir g && cd g && go mod init x && go env GOPATH'
t pty python3 -c 'import pty;pty.spawn(["tty"])'
t shm s 'echo x>/dev/shm/a'
t metadata curl -s -m 3 -H Metadata:true 'http://169.254.169.254/metadata/instance?api-version=2021-02-01'
(sleep 300; echo late >> ok-workspace) & disown
t exit7 true
exit 7
