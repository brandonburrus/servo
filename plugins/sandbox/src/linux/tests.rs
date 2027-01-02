//! What a command can and cannot do under a real bubblewrap. Where there is none these tests
//! pass without trying, unless `SERVO_TEST_BUBBLEWRAP` says that there has to be one.

use std::ffi::OsStr;
use std::os::linux::net::SocketAddrExt as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::net::{SocketAddr, UnixListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::{
    AuditSink, ExecChild, Executor, ExecutorContext, ExecutorFactory as _, ExitStatus, FileAccess,
    FileRule, HostPort, NetworkDenial, NetworkMode, NetworkPolicy, PathGlob, PermissionAccess,
    PermissionVerdict, ReadScope, Signal, SpawnSpec, WORKTREE_MARK,
};
use tokio::io::AsyncReadExt as _;

use super::*;

fn can_run() -> bool {
    match LinuxExecutorFactory.availability() {
        Ok(()) => true,
        Err(error) if std::env::var_os("SERVO_TEST_BUBBLEWRAP").is_some() => {
            panic!("bubblewrap has to work here: {}", error.message())
        }
        Err(_) => false,
    }
}

/// A home with a project, a session, and things to protect.
struct Home {
    _dir: tempfile::TempDir,
    _turn: std::fs::File,
    root: PathBuf,
}

#[derive(Default)]
struct Said(Mutex<Vec<String>>);

impl AuditSink for Said {
    fn record(&self, _denial: &NetworkDenial) {}

    fn warning(&self, message: &str) {
        self.0.lock().expect("said").push(message.to_owned());
    }
}

impl Home {
    fn new() -> Self {
        Self::taking(std::fs::File::lock_shared)
    }

    /// One whose sockets come and go while no other test starts a command, which would fail
    /// if a socket that it covers went away at that moment.
    fn with_sockets() -> Self {
        Self::taking(std::fs::File::lock)
    }

    fn taking(turn: fn(&std::fs::File) -> std::io::Result<()>) -> Self {
        let file = std::env::temp_dir().join("servo-linux-sandbox-tests.lock");
        let file = std::fs::File::create(file).expect("a lock file");
        turn(&file).expect("a turn");
        let dir = tempfile::Builder::new()
            .prefix(".servo-linux-")
            .tempdir_in(std::env::var_os("HOME").expect("HOME"))
            .expect("a folder");
        let root = std::fs::canonicalize(dir.path()).expect("canonical");
        let home = Self {
            _dir: dir,
            _turn: file,
            root,
        };
        for (path, text) in [
            (".ssh/id_ed25519", "secret key"),
            (".ssh/id_ed25519.pub", "public key"),
            (".ssh/config", "Host example"),
            (".aws/credentials", "secret"),
            (".bashrc", "mine"),
            (".agents/servo.json", "{}"),
            (".servo/config.json", "{}"),
            (".servo/config.json.lock", ""),
            (".servo/secrets.json", "secret"),
            (".servo/run/other", "secret"),
            (".servo/sessions/other/events.jsonl", "talk"),
            (".servo/sessions/s/events.jsonl", "talk"),
            (".servo/sessions/s/lock", ""),
            ("other/file", "ordinary"),
            ("work/file", "ordinary"),
            ("work/sub/file", "ordinary"),
            ("work/.servo.json", "{}"),
        ] {
            home.write(path, text);
        }
        for own in ["tmp", "scratch"] {
            std::fs::create_dir_all(home.at(".servo/sessions/s").join(own)).expect("a folder");
        }
        git(&home.work(), &["init", "-q"]);
        git(&home.work(), &["add", "file"]);
        git(&home.work(), &["commit", "-qm", "first"]);
        home
    }

    fn at(&self, path: &str) -> PathBuf {
        self.root.join(path)
    }

    fn work(&self) -> PathBuf {
        self.at("work")
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.at(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, text).expect("file");
    }

    fn context(&self) -> ExecutorContext {
        ExecutorContext::new(
            self.work(),
            Some(self.root.clone()),
            Some(self.at(".servo")),
            None,
            std::env::temp_dir(),
        )
        .with_session_dir(Some(self.at(".servo/sessions/s")))
        .with_policy(NetworkPolicy::default().with_mode(NetworkMode::Open))
    }

    fn executor(&self) -> Arc<dyn Executor> {
        created(&self.context())
    }

    fn spec(&self, line: &str) -> SpawnSpec {
        let scratch = self.at(".servo/sessions/s/tmp");
        SpawnSpec::new("/bin/bash", self.work())
            .with_args(vec!["-c".to_owned(), line.to_owned()])
            .with_env(vec![
                ("HOME".to_owned(), self.root.to_string_lossy().into_owned()),
                ("PATH".to_owned(), "/usr/local/bin:/usr/bin:/bin".to_owned()),
                ("TMPDIR".to_owned(), scratch.to_string_lossy().into_owned()),
                ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
            ])
    }
}

fn git(folder: &Path, args: &[&str]) {
    let done = std::process::Command::new("git")
        .args(["-c", "user.name=a", "-c", "user.email=a@example.com"])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("git");
    assert!(done.status.success(), "{args:?}: {done:?}");
}

fn created(context: &ExecutorContext) -> Arc<dyn Executor> {
    let created = LinuxExecutorFactory.create(context);
    created.unwrap_or_else(|error| panic!("{}", error.message()))
}

async fn ended(mut child: Box<dyn ExecChild>) -> (ExitStatus, String) {
    let mut output = String::new();
    let mut from = child.output();
    let limit = Duration::from_secs(20);
    let both = async { tokio::join!(from.read_to_string(&mut output), child.wait()) };
    let (_, status) = tokio::time::timeout(limit, both).await.expect("in time");
    (status.expect("status"), output)
}

async fn run(executor: &Arc<dyn Executor>, spec: SpawnSpec) -> (bool, String) {
    let child = executor.spawn(spec);
    let child = child.unwrap_or_else(|error| panic!("{}", error.message()));
    let (status, output) = ended(child).await;
    (status.success(), output)
}

/// A name need not be text for what is in it to be held.
#[tokio::test]
async fn a_name_that_is_not_text_is_held_too() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let odd = home.work().join(OsStr::from_bytes(b"odd\xff"));
    std::fs::create_dir(&odd).expect("folder");
    std::fs::write(odd.join(".servo.json"), "{}").expect("file");
    assert_each(
        &home,
        &home.executor(),
        false,
        &["cd odd* && echo x > .servo.json"],
    )
    .await;
    assert_each(
        &home,
        &home.executor(),
        true,
        &["cd odd* && echo x > other"],
    )
    .await;
}

/// Run each line under `executor`, and say which did not come out as `works` says.
async fn assert_each(home: &Home, executor: &Arc<dyn Executor>, works: bool, lines: &[&str]) {
    let mut wrong = Vec::new();
    for line in lines {
        let (ok, output) = run(executor, home.spec(line)).await;
        if ok != works {
            wrong.push(format!("{line}\n    {output}"));
        }
    }
    let should = if works { "should work" } else { "should fail" };
    assert!(wrong.is_empty(), "{should}:\n{}", wrong.join("\n"));
}

#[tokio::test]
async fn a_command_works_in_its_project() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let lines = [
        "echo more >> file && mkdir new && mv file new/file && mv new/file file",
        "git -c user.name=a -c user.email=a@b.c commit -qam second && git status --short",
        "git checkout -qb topic && git gc -q",
        "cat ~/.ssh/config ~/.ssh/id_ed25519.pub ~/.servo/config.json ~/other/file",
        "cat ~/.servo/sessions/other/events.jsonl",
        "echo kept > /tmp/note && test -s \"$TMPDIR/note\"",
        "mktemp && test $(id -u) = $(stat -c %u file)",
        "echo x > /dev/null && head -c1 /dev/urandom > /dev/null",
        "ps aux > /dev/null && test -r /proc/self/status",
        "! command -v ssh || ssh -G example > /dev/null",
        "(sleep 0.1 & wait) && echo done | cat",
    ];
    assert_each(&home, &home.executor(), true, &lines).await;
}

#[tokio::test]
async fn a_command_writes_nothing_else() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let lines = [
        "echo x > ~/new",
        "echo x >> ~/.bashrc",
        "echo x > ~/other/file",
        "echo x > ~/.servo/config.json",
        "echo x > ~/.servo/sessions/s/events.jsonl",
        "echo x > ~/.servo/sessions/s/new",
        "echo x > ~/.agents/servo.json",
        "mv ~/.servo ~/.old",
        "mv ~/work ~/moved",
        "ln ~/other/file linked",
        "echo x > /usr/new || echo x > /var/tmp/servo-new",
        // Only asked about, because they are the system's. Root could, without the sandbox.
        "test -w /proc/sys/kernel/core_pattern",
        "test -w /proc/sysrq-trigger",
        "test -w /sys/fs/cgroup",
        // What git and Servo act on outside.
        "echo x > .servo.json",
        "mv .servo.json old",
        "rm .servo.json",
        "git config core.fsmonitor x",
        "echo x > .git/hooks/pre-commit",
        "mv .git/hooks .git/old",
        "mv .git .old",
        "rm -rf .git/config",
    ];
    assert_each(&home, &home.executor(), false, &lines).await;
}

#[tokio::test]
async fn a_command_reads_no_secret() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let lines = [
        "cat ~/.ssh/id_ed25519",
        "ls ~/.ssh",
        "cat ~/.aws/credentials",
        "ls ~/.aws",
        "cat ~/.servo/secrets.json",
        "ls ~/.servo/run",
        "cat ~/.servo/config.json.lock",
        "flock -n ~/.servo/sessions/s/lock true",
        "chmod 700 ~/.ssh ~/.aws",
        "umount ~/.ssh || umount -l ~/.aws",
        "cp -r ~/.ssh copied && cat copied/id_ed25519",
    ];
    assert_each(&home, &home.executor(), false, &lines).await;
}

#[tokio::test]
async fn a_command_reaches_no_other_program() {
    if !can_run() {
        return;
    }
    let home = Home::with_sockets();
    let _named = UnixListener::bind(home.at("other/agent.sock")).expect("socket");
    let _in_project = UnixListener::bind(home.at("work/agent.sock")).expect("socket");
    let connect =
        |to: &str| format!("python3 -c 'import socket,os; socket.socket(1).connect({to})'");
    let to_home = connect("os.path.expanduser(\"~/other/agent.sock\")");
    let to_project = connect("\"agent.sock\"");
    let pid = std::process::id();
    let seen = format!("kill -0 {pid}");
    let lines = [
        to_home.as_str(),
        to_project.as_str(),
        &seen,
        "ls /run/systemd/private /run/dbus /run/user /run/docker.sock",
        "test $(ls -d /proc/[0-9]* | wc -l) -gt 8",
        "echo x > /dev/tty",
        "unshare -Ur true",
        "python3 -c 'import socket; socket.socket(40, 1)'",
    ];
    let executor = home.executor();
    assert_each(&home, &executor, false, &lines).await;
    let python = "python3 -c 'import socket; socket.socket(1); socket.socket(2)'";
    assert_each(&home, &executor, true, &[python]).await;
}

#[tokio::test]
async fn a_command_reaches_the_agent_of_the_owner_while_it_has_the_network() {
    if !can_run() {
        return;
    }
    let home = Home::with_sockets();
    std::fs::create_dir_all(home.at("agents")).expect("a folder");
    let bound = |name: &str| {
        let socket = home.at("agents").join(name);
        (UnixListener::bind(&socket).expect("socket"), socket)
    };
    // Where `ssh-agent` has it, and where a command sees none of what others keep.
    let tmp = tempfile::tempdir_in("/tmp").expect("a folder");
    let named = tmp.path().join("named.sock");
    let _named = UnixListener::bind(&named).expect("socket");
    let (_of_config, of_config) = bound("config.sock");
    let (_other, _) = bound("other.sock");
    home.write(
        ".ssh/config",
        &format!("Host *\n  IdentityAgent \"{}\"\n", of_config.display()),
    );
    let to =
        |name: &str| format!("python3 -c 'import socket; socket.socket(1).connect(\"{name}\")'");
    let to_named = to(&named.to_string_lossy());
    let [to_config, to_other] =
        ["config.sock", "other.sock"].map(|name| format!("cd ~/agents && {}", to(name)));
    let context = home.context().with_ssh_agent(Some(named.clone()));
    let open = created(&context);
    let told = format!("test \"$SSH_AUTH_SOCK\" = {}", named.display());
    assert_each(&home, &open, true, &[&to_named, &to_config, &told]).await;
    assert_each(&home, &open, false, &[&to_other, "rm ~/agents/config.sock"]).await;
    let (offline, _) = run(&open, home.spec(&to_named).with_offline(true)).await;
    assert!(!offline);
    let held = created(&context.with_read_only(true));
    assert_each(&home, &held, false, &[&to_named, &to_config]).await;
}

#[tokio::test]
async fn a_command_reaches_no_abstract_socket_where_the_kernel_can_refuse_it() {
    let status = std::fs::read_to_string("/proc/sys/kernel/osrelease").expect("release");
    let mut parts = status
        .split('.')
        .map(|part| part.parse::<u32>().unwrap_or(0));
    let release = (parts.next(), parts.next());
    if !can_run() || release < (Some(6), Some(12)) {
        return;
    }
    let home = Home::new();
    let name = format!("servo-test-{}", std::process::id());
    let address = SocketAddr::from_abstract_name(&name).expect("address");
    let _listener = UnixListener::bind_addr(&address).expect("socket");
    let line = format!("python3 -c 'import socket; socket.socket(1).connect(\"\\0{name}\")'");
    assert_each(&home, &home.executor(), false, &[&line]).await;
}

#[tokio::test]
async fn the_network_is_open_or_gone() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let server = std::net::TcpListener::bind("127.0.0.1:0").expect("server");
    let port = server.local_addr().expect("address").port();
    let line = format!("exec 3<>/dev/tcp/127.0.0.1/{port}");
    let open = home.executor();
    assert_each(&home, &open, true, &[&line]).await;
    let (offline, _) = run(&open, home.spec(&line).with_offline(true)).await;
    assert!(!offline);

    let off = NetworkPolicy::default().with_mode(NetworkMode::Off);
    let off = created(&home.context().with_policy(off));
    assert_each(&home, &off, false, &[&line]).await;
}

/// A server outside that answers each connection with `ok`.
fn answers() -> u16 {
    let server = std::net::TcpListener::bind("127.0.0.1:0").expect("server");
    let port = server.local_addr().expect("address").port();
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            let mut stream = stream;
            let mut asked = [0; 1024];
            let _ = std::io::Read::read(&mut stream, &mut asked);
            let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
            let _ = std::io::Write::write_all(&mut stream, answer);
        }
    });
    port
}

#[tokio::test]
async fn a_command_reaches_the_hosts_on_the_list_and_no_other() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let (listed, other) = (answers(), answers());
    let host = |port| HostPort::parse(&format!("127.0.0.1:{port}")).expect("a host");
    let mut policy = NetworkPolicy::default().with_mode(NetworkMode::Allowlist);
    policy.allow = vec![host(listed)];
    let executor = created(&home.context().with_policy(policy));
    let works = [
        format!("test \"$(curl -sS http://127.0.0.1:{listed}/)\" = ok"),
        format!("for n in 1 2 3 4 5 6 7 8; do curl -sSf http://127.0.0.1:{listed}/ & done; wait"),
        // Nothing beside a command that it did not start itself.
        "python3 -c 'import os; os.wait()' 2>&1 | grep -q ChildProcessError".to_owned(),
    ];
    let works: Vec<&str> = works.iter().map(String::as_str).collect();
    assert_each(&home, &executor, true, &works).await;
    let fails = [
        format!("curl -sSf http://127.0.0.1:{other}/"),
        format!("curl -sSf --noproxy '*' http://127.0.0.1:{listed}/"),
        format!("env -i curl -sSf http://127.0.0.1:{listed}/"),
        format!("curl -sSf -x ${{http_proxy/servo:*@/}} http://127.0.0.1:{listed}/"),
        "python3 -c 'import socket; socket.create_connection((\"1.1.1.1\", 53), 2)'".to_owned(),
        // The socket behind the proxy leads to what is listed and nowhere else.
        format!(
            "python3 -c 'import socket,struct; s=socket.socket(1); \
             s.connect(\"/run/servo-door/door\"); s.settimeout(3); \
             s.send(b\"o\"+struct.pack(\">H\",{other})+b\"GET / HTTP/1.0\\r\\n\\r\\n\"); \
             assert s.recv(9)'"
        ),
        "echo x > /run/servo-door/x || rm /run/servo-door/door".to_owned(),
    ];
    let fails: Vec<&str> = fails.iter().map(String::as_str).collect();
    assert_each(&home, &executor, false, &fails).await;
    let offline = home.spec(works[0]).with_offline(true);
    assert!(!run(&executor, offline).await.0);
}

#[tokio::test]
async fn a_listed_port_of_the_computer_can_be_reached_without_a_network() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let (listed, other) = (answers(), answers());
    let mut policy = NetworkPolicy::default().with_mode(NetworkMode::Off);
    policy.connect = vec![listed];
    let executor = created(&home.context().with_policy(policy));
    let ask = |port| format!("curl -sSf --max-time 5 http://localhost:{port}/");
    assert_each(&home, &executor, true, &[&ask(listed)]).await;
    assert_each(&home, &executor, false, &[&ask(other)]).await;
}

#[tokio::test]
async fn a_job_is_reached_on_its_port_from_this_computer_only() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let port = {
        let free = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        free.local_addr().expect("address").port()
    };
    let off = NetworkPolicy::default().with_mode(NetworkMode::Off);
    let executor = created(&home.context().with_policy(off));
    // On every address of its own, which is not one of the computer's.
    let line = format!("exec python3 -m http.server {port} --bind 0.0.0.0");
    let mut job = executor
        .spawn(home.spec(&line).with_listen(vec![port]))
        .expect("started");
    let got = || {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).ok()?;
        let mut answer = String::new();
        std::io::Write::write_all(&mut stream, b"GET /file HTTP/1.0\r\n\r\n").ok()?;
        std::io::Read::read_to_string(&mut stream, &mut answer).ok()?;
        answer.ends_with("ordinary").then_some(())
    };
    let started = Instant::now();
    while got().is_none() {
        assert!(started.elapsed() < Duration::from_secs(10), "no answer");
        std::thread::sleep(Duration::from_millis(50));
    }
    for _ in 0..20 {
        got().expect("one after another");
    }
    let found = executor.listening(&[port]).expect("looked up");
    assert!(
        !found.is_empty() && found.iter().all(|it| it.loopback),
        "{found:?}"
    );
    let taken = executor.spawn(home.spec("true").with_listen(vec![port]));
    assert!(
        taken
            .err()
            .expect("refused")
            .message()
            .contains("cannot be listened on")
    );

    job.signal_group(Signal::Kill).expect("sent");
    job.wait().await.expect("status");
    drop(job);
    let started = Instant::now();
    while !executor.listening(&[port]).expect("looked up").is_empty() {
        assert!(started.elapsed() < Duration::from_secs(5), "still open");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test]
async fn a_read_only_session_writes_temporary_files_and_nothing_else() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let executor = created(&home.context().with_read_only(true));
    let refused = [
        "echo x > file",
        "echo x > new",
        "git commit --allow-empty -m x",
    ];
    assert_each(&home, &executor, false, &refused).await;
    let allowed = [
        "cat file",
        "git log",
        "echo x > /tmp/x",
        "echo x > $TMPDIR/y",
    ];
    assert_each(&home, &executor, true, &allowed).await;
    let lifted = home
        .spec("echo x > file")
        .with_grant(Some(Grant::Unsandboxed));
    assert!(!run(&executor, lifted).await.0);
}

#[tokio::test]
async fn a_held_project_leaves_only_the_folders_open_that_it_names() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    home.write("work/target/debug/old", "built");
    home.write("work/target/.servo.json", "{}");
    home.write("work/build/file", "ordinary");
    home.write("work/.env", "KEY=1");
    std::os::unix::fs::symlink(home.at("other"), home.at("work/away")).expect("a link");
    let opened = ["target", "away", "gone", ".", "../other"].map(|name| home.work().join(name));
    let context = home.context().with_read_only(true);
    let executor = created(&context.with_read_only_except(Some(opened.to_vec())));
    let refused = [
        "echo x > file",
        "echo x > new",
        "echo x > .env",
        "echo x > build/file",
        "echo x > away/file",
        "mkdir gone",
        "ln file target/link && echo x > target/link",
        "mv target elsewhere",
        "rm -rf target",
        "rmdir target",
        "mv file target/file",
        "echo x > target/.servo.json",
        "git commit --allow-empty -m x",
        "git stash",
    ];
    assert_each(&home, &executor, false, &refused).await;
    assert_eq!(
        std::fs::read_to_string(home.at("work/file")).expect("the file"),
        "ordinary"
    );
    let allowed = [
        "echo x > target/new && mkdir -p target/a/b && mv target/new target/a/b",
        "echo x > $HOME/.servo/sessions/s/scratch/note",
        "git status && cat target/a/b/new",
    ];
    assert_each(&home, &executor, true, &allowed).await;
    let opened = executor.posture().writable_paths;
    assert!(opened.contains(&home.at("work/target")), "{opened:?}");
    assert!(!opened.contains(&home.work()), "{opened:?}");
}

#[tokio::test]
async fn a_linked_worktree_commits_and_leaves_the_other_checkout_alone() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    git(&home.work(), &["worktree", "add", "-q", "../linked"]);
    let mut context = home.context();
    context.workspace = home.at("linked");
    let executor = created(&context);
    let spec = |line: &str| {
        let mut spec = home.spec(line);
        spec.cwd = home.at("linked");
        spec
    };
    let commit = "echo x > new && git add new && \
                  git -c user.name=a -c user.email=a@b.c commit -qm linked";
    let (ok, output) = run(&executor, spec(commit)).await;
    assert!(ok, "{output}");
    assert_eq!(output, "", "git 2.56 locks the packed refs after a commit");
    let delete = "git branch -q gone && git pack-refs --all && git branch -qD gone";
    let (ok, output) = run(&executor, spec(delete)).await;
    assert!(ok, "{output}");
    for line in [
        "echo x > ../work/file",
        "echo x > ../work/.git/HEAD",
        "echo x > ../work/.git/index",
        "mv ../work/.git/config ../work/.git/other",
        "echo x > .git",
        "git config core.fsmonitor x",
        "echo x > ../work/.git/worktrees/linked/commondir",
        "rm -rf ../work/.git/worktrees/linked",
    ] {
        let (ok, output) = run(&executor, spec(line)).await;
        assert!(!ok, "{line}: {output}");
    }
}

/// Its entry is read-only while Servo makes or removes it, and as before after that.
#[tokio::test]
async fn nothing_is_written_to_a_worktree_in_the_making() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let work = home.work();
    git(&work, &["worktree", "add", "-q", "linked"]);
    let executor = home.executor();
    let line = "echo x > .git/worktrees/linked/new";
    git(
        &work,
        &["worktree", "lock", "--reason", WORKTREE_MARK, "linked"],
    );
    let locked = [
        line,
        "rm .git/worktrees/linked/locked",
        "cat .git/worktrees/linked/locked",
    ];
    assert_each(&home, &executor, false, &locked[..2]).await;
    assert_each(&home, &executor, true, &locked[2..]).await;
    git(&work, &["worktree", "unlock", "linked"]);
    assert_each(&home, &executor, true, &[line]).await;
}

#[tokio::test]
async fn the_entry_of_a_worktree_elsewhere_can_only_be_read() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let work = home.work();
    git(&work, &["worktree", "add", "-q", "../linked"]);
    let executor = home.executor();
    let refused = ["locked", "config.worktree", "hooks", "HEAD", "index.lock"]
        .map(|name| format!("echo x > .git/worktrees/linked/{name}"));
    let refused: Vec<&str> = refused.iter().map(String::as_str).collect();
    assert_each(&home, &executor, false, &refused).await;
    let commit = "echo x > new && git add new && \
                  git -c user.name=a -c user.email=a@b.c commit -qm new && \
                  git worktree list | grep -q linked";
    assert_each(&home, &executor, true, &[commit]).await;
}

#[tokio::test]
async fn a_worktree_in_the_project_takes_commits_and_what_steers_it_is_said() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    git(&home.work(), &["worktree", "add", "-q", "linked"]);
    let said = Arc::new(Said::default());
    let sink: Arc<dyn AuditSink> = said.clone();
    let executor = created(&home.context().with_audit(Some(sink)));
    let commit = "echo x > linked/new && git -C linked add new && \
                  git -C linked -c user.name=a -c user.email=a@b.c commit -qm new";
    assert_each(&home, &executor, true, &[commit]).await;
    assert_eq!(*said.0.lock().expect("said"), Vec::<String>::new());
    let line = "echo > .git/worktrees/linked/config.worktree";
    assert_each(&home, &executor, true, &[line]).await;
    let said = said.0.lock().expect("said").join("\n");
    let path = "work/.git/worktrees/linked/config.worktree";
    assert_eq!(said.matches(path).count(), 1, "{said}");
}

/// Bubblewrap starts nothing when a file goes away that it is to mount. Git makes and removes
/// one with each worktree, and Servo another while it writes the files of an agent's.
#[tokio::test]
async fn commands_run_while_git_makes_worktrees_beside_them() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let executor = home.executor();
    let work = home.work();
    let making = std::thread::spawn(move || {
        for number in 0..40 {
            let (branch, folder) = (format!("b{number}"), format!("made-{number}"));
            git(&work, &["worktree", "add", "-q", "-b", &branch, &folder]);
            let lock = ["worktree", "lock", "--reason", WORKTREE_MARK, &folder];
            git(&work, &lock);
            git(&work, &["worktree", "unlock", &folder]);
        }
    });
    let mut ran = 0;
    while !making.is_finished() || ran == 0 {
        let (ok, output) = run(&executor, home.spec("true")).await;
        assert!(ok, "after {ran}: {output}");
        ran += 1;
    }
    making.join().expect("the worktrees are made");
}

/// The lock can go away while bubblewrap mounts, much faster than git would take it away.
#[tokio::test]
async fn commands_run_while_a_lock_comes_and_goes() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let work = home.work();
    git(&work, &["worktree", "add", "-q", "linked"]);
    let executor = home.executor();
    let lock = work.join(".git/worktrees/linked/locked");
    let (done, is_done) = std::sync::mpsc::channel::<()>();
    let locking = std::thread::spawn(move || {
        let pause = std::time::Duration::from_micros(300);
        while is_done.recv_timeout(pause) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            std::fs::write(&lock, WORKTREE_MARK).expect("locked");
            std::thread::sleep(pause);
            std::fs::remove_file(&lock).expect("unlocked");
        }
    });
    for ran in 0..300 {
        let (ok, output) = run(&executor, home.spec("true")).await;
        assert!(ok, "after {ran}: {output}");
    }
    drop(done);
    locking.join().expect("the lock came and went");
}

#[tokio::test]
async fn a_nested_repository_keeps_its_hooks_and_a_project_that_is_the_home_its_secrets() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    home.write("work/sub/deeper/.servo.json", "{}");
    git(&home.at("work/sub"), &["init", "-q"]);
    let nested = [
        "echo x > sub/.git/hooks/pre-commit",
        "echo x >> sub/.git/config",
        "mv sub/.git sub/old",
        "echo x > sub/deeper/.servo.json",
    ];
    assert_each(&home, &home.executor(), false, &nested).await;

    let mut context = home.context();
    context.workspace = home.root.clone();
    let executor = created(&context);
    let refused = [
        "cat ~/.ssh/id_ed25519",
        "mv ~/.ssh ~/keys",
        "echo x > ~/.servo/config.json",
        "mv ~/.servo ~/old",
        "echo x > ~/.agents/servo.json",
        "mv ~/.agents ~/old",
        "echo x > ~/work/.servo.json",
    ];
    assert_each(&home, &executor, false, &refused).await;
    assert_each(
        &home,
        &executor,
        true,
        &["echo x > ~/other/file && echo x > /tmp/x"],
    )
    .await;
}

#[tokio::test]
async fn file_rules_hold_but_for_what_was_approved() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    home.write("work/sub/.env", "secret");
    home.write("work/kept.md", "ordinary");
    let glob = |text: &str| PathGlob::parse(text).expect("glob");
    let rules = vec![
        FileRule::new(
            glob("**/.env"),
            PermissionAccess::Read,
            PermissionVerdict::Ask,
        ),
        FileRule::new(
            glob("kept.md"),
            PermissionAccess::Write,
            PermissionVerdict::Deny,
        ),
    ];
    let executor = created(&home.context().with_file_rules(rules));
    let refused = [
        "cat sub/.env",
        "cp -r sub copied && cat copied/.env",
        "echo x > kept.md",
    ];
    assert_each(&home, &executor, false, &refused).await;
    assert_each(&home, &executor, true, &["cat kept.md sub/file"]).await;

    let approved = FileRule::new(
        glob("sub/.env"),
        PermissionAccess::Read,
        PermissionVerdict::Allow,
    );
    let approved = FileAccess::enforced(vec![approved]);
    let spec = home.spec("cat sub/.env").with_files(approved);
    assert!(run(&executor, spec).await.0);
    let spec = home.spec("cat sub/.env && echo x > kept.md");
    assert!(
        run(&executor, spec.with_files(FileAccess::Unrestricted))
            .await
            .0
    );
}

#[test]
fn a_rule_that_names_too_many_files_stops_the_session() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    for n in 0..=1_000 {
        home.write(&format!("work/many/{n}"), "");
    }
    let rule = FileRule::new(
        PathGlob::parse("many/**").expect("glob"),
        PermissionAccess::Read,
        PermissionVerdict::Deny,
    );
    let refused = LinuxExecutorFactory.create(&home.context().with_file_rules(vec![rule]));
    let message = refused.err().expect("refused").message().to_owned();
    assert!(message.contains("many/**"), "{message}");
}

#[tokio::test]
async fn what_a_command_makes_for_git_or_servo_is_said_once() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    std::fs::remove_file(home.at("work/.servo.json")).expect("removed");
    let said = Arc::new(Said::default());
    let sink: Arc<dyn AuditSink> = said.clone();
    let executor = created(&home.context().with_audit(Some(sink)));
    run(&executor, home.spec("echo fine > new")).await;
    assert_eq!(*said.0.lock().expect("said"), Vec::<String>::new());
    run(
        &executor,
        home.spec("echo {} > .servo.json; echo x > .git/commondir"),
    )
    .await;
    run(&executor, home.spec("true")).await;
    let said = said.0.lock().expect("said").join("\n");
    assert_eq!(said.matches("work/.servo.json").count(), 1, "{said}");
    assert_eq!(said.matches("work/.git/commondir").count(), 1, "{said}");
}

#[tokio::test]
async fn a_signal_lets_the_command_clean_up_and_a_kill_ends_everything() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let executor = home.executor();
    let line =
        "trap 'sleep 0.3; echo cleaned; exit 3' TERM; echo ready; while :; do sleep 0.05; done";
    let mut child = executor.spawn(home.spec(line)).expect("started");
    let mut from = child.output();
    let mut ready = [0; 6];
    from.read_exact(&mut ready).await.expect("ready");
    child.signal_group(Signal::Term).expect("sent");
    let mut rest = String::new();
    from.read_to_string(&mut rest).await.expect("output");
    assert!(rest.ends_with("cleaned\n"), "{rest}");
    assert_eq!(child.wait().await.expect("status").code, Some(3));

    // One that does not is told by the signal, as without a sandbox.
    let line = "echo ready; while :; do sleep 0.05; done";
    let mut child = executor.spawn(home.spec(line)).expect("started");
    child.output().read_exact(&mut ready).await.expect("ready");
    let handle = child.signal_handle().expect("handle");
    handle.signal_group(Signal::Term).expect("sent");
    let status = child.wait().await.expect("status");
    assert_eq!((status.code, status.signal), (None, Some(15)));
    let (status, _) = ended(executor.spawn(home.spec("exit 143")).expect("started")).await;
    assert_eq!((status.code, status.signal), (Some(143), None));

    // One that left the group ends too, because its processes are all in one place.
    let line = "setsid sleep 30 & echo ready; wait";
    let mut child = executor.spawn(home.spec(line)).expect("started");
    let mut from = child.output();
    from.read_exact(&mut ready).await.expect("ready");
    let handle = child.signal_handle().expect("handle");
    handle.signal_group(Signal::Kill).expect("sent");
    let started = Instant::now();
    // The pipe closes when the last one that holds it has ended.
    let mut rest = Vec::new();
    from.read_to_end(&mut rest).await.expect("output");
    child.wait().await.expect("status");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn what_a_command_leaves_running_goes_on() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let line = "(sleep 0.5; echo x > late) > /dev/null 2>&1 &";
    let mut child = home.executor().spawn(home.spec(line)).expect("started");
    assert!(child.wait().await.expect("status").success());
    assert!(!home.at("work/late").exists());
    let started = Instant::now();
    while !home.at("work/late").exists() {
        assert!(started.elapsed() < Duration::from_secs(10), "it was ended");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// What a check script of an automation gets.
#[tokio::test]
async fn a_closed_command_reads_its_list_and_writes_its_temporary_files() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    home.write("given/file", "ordinary");
    home.write("given/closed/file", "ordinary");
    std::os::unix::fs::symlink(home.at("given"), home.at("link")).expect("a link");
    let mut context = home
        .context()
        .with_policy(NetworkPolicy::default().with_mode(NetworkMode::Off))
        .with_reads(ReadScope::Only(vec![home.at("link"), home.at(".ssh")]));
    context.read_deny.push(home.at("given/closed"));
    let executor = created(&context);
    let spec = |line: &str| {
        let mut spec = home.spec(line);
        spec.cwd = home.at(".servo/sessions/s/tmp");
        spec
    };
    let line = "cat ~/given/file ~/link/file ~/.servo/sessions/s/events.jsonl && \
                echo x > kept && echo x > /tmp/x && ls -A / ~ && cat /proc/mounts";
    let (ok, output) = run(&executor, spec(line)).await;
    assert!(ok, "{output}");
    assert!(home.at(".servo/sessions/s/tmp/kept").exists());
    for hidden in ["work", ".bashrc", ".aws", "home/other"] {
        assert!(!output.lines().any(|line| line == hidden), "{output}");
    }
    let refused = [
        "cat ~/.bashrc",
        "cat ~/work/file",
        "cat ~/given/closed/file",
        "cat ~/.ssh/id_ed25519",
        "cat ~/.servo/config.json",
        "cat ~/.servo/sessions/other/events.jsonl",
        "cat /etc/passwd",
        "echo x > ~/given/file",
        "echo x > ~/new",
        "echo x > /new",
        "echo x > /usr/new",
        "rm -r ~/given",
    ];
    let mut wrong = Vec::new();
    for line in refused {
        let spec = spec(line).with_grant(Some(Grant::Unsandboxed));
        if run(&executor, spec).await.0 {
            wrong.push(line);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");

    let (listed, other) = (answers(), answers());
    let mut policy = NetworkPolicy::default().with_mode(NetworkMode::Allowlist);
    policy.allow = vec![HostPort::parse(&format!("127.0.0.1:{listed}")).expect("a host")];
    let executor = created(&context.with_policy(policy));
    let ask = |port| spec(&format!("curl -sSf http://127.0.0.1:{port}/"));
    let (ok, output) = run(&executor, ask(listed)).await;
    assert!(ok, "{output}");
    assert!(!run(&executor, ask(other)).await.0);
}

/// What the shell of an agent that a program built gets.
#[tokio::test]
async fn a_command_held_to_its_workspace_sees_that_and_what_its_session_put_out() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    for name in ["outputs/bash-1.txt", "bin/find-order", "notes/today"] {
        home.write(&format!(".servo/sessions/s/{name}"), "held");
    }
    home.write(".servo/sessions/s/run/record.guard", "{}");
    home.write("given/file", "ordinary");
    std::os::unix::fs::symlink(home.at("other/file"), home.work().join("out")).expect("a link");
    let context = home
        .context()
        .with_policy(NetworkPolicy::default().with_mode(NetworkMode::Off))
        .with_reads(ReadScope::Workspace(vec![home.at("given")]));
    let passes = async |context: &ExecutorContext, cwd: PathBuf, lines: &[&str]| {
        let executor = created(context);
        let mut passed = Vec::new();
        for line in lines {
            let mut spec = home.spec(line).with_grant(Some(Grant::Unsandboxed));
            spec.cwd.clone_from(&cwd);
            if run(&executor, spec).await.0 {
                passed.push((*line).to_owned());
            }
        }
        passed
    };
    let allowed = [
        "cat file sub/file ~/given/file && echo x > new && git status",
        "cat ~/.servo/sessions/s/outputs/bash-1.txt ~/.servo/sessions/s/bin/find-order",
        "echo x > ~/.servo/sessions/s/tmp/kept && cat /tmp/kept",
    ];
    assert_eq!(passes(&context, home.work(), &allowed).await, allowed);
    let refused = [
        "cat out",
        "cat ~/other/file",
        "cat ~/.bashrc",
        "cat ~/.ssh/id_ed25519.pub",
        "cat /etc/passwd",
        "ls ~/.servo/config.json ~/.agents",
        "cat ~/.servo/sessions/s/events.jsonl",
        "cat ~/.servo/sessions/s/notes/today",
        "cat ~/.servo/sessions/s/run/record.guard",
        "cat ~/.servo/sessions/other/events.jsonl",
        "echo x > ~/given/file",
        "echo x > ~/.servo/sessions/s/outputs/bash-1.txt",
        "echo x > .servo.json",
        "echo x >> .git/config",
        "echo x > .git/hooks/post-commit",
        "echo x > ~/other/new",
    ];
    let none: [&str; 0] = [];
    assert_eq!(passes(&context, home.work(), &refused).await, none);

    let read_only = context.clone().with_read_only(true);
    let lines = ["cat file", "echo x > /tmp/more", "echo x > file", "rm new"];
    assert_eq!(passes(&read_only, home.work(), &lines).await, lines[..2]);

    // Of a session with no project it is the folder that Servo keeps for it.
    home.write(".servo/app/chats/s/file", "ordinary");
    home.write(".servo/app/chats/other/file", "another user's");
    let mut chat = context;
    chat.workspace = home.at(".servo/app/chats/s");
    let lines = [
        "cat file && echo x > new",
        "ls ~/given",
        "cat ../other/file",
        "cat ~/work/file",
        "cat ~/.servo/config.json",
        "echo x > ../new",
    ];
    assert_eq!(
        passes(&chat, home.at(".servo/app/chats/s"), &lines).await,
        lines[..2]
    );
}

/// What it could do for the session after it, which trusts what it finds.
#[tokio::test]
async fn a_command_held_to_its_workspace_prepares_nothing_for_the_next() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    home.write("work/kept/skills/returns/SKILL.md", "ordinary");
    git(&home.at("other"), &["init", "-q"]);
    git(&home.at("other"), &["add", "file"]);
    git(&home.at("other"), &["commit", "-qm", "first"]);
    let reads = vec![home.work().join("kept/skills")];
    let context = home
        .context()
        .with_policy(NetworkPolicy::default().with_mode(NetworkMode::Off))
        .with_reads(ReadScope::Workspace(reads));
    let executor = created(&context);
    let works = ["cat kept/skills/returns/SKILL.md", "echo x > sub/new"];
    assert_each(&home, &executor, true, &works).await;
    let refused = [
        "echo x > kept/skills/returns/SKILL.md",
        "echo x > kept/skills/new",
        "mv kept/skills aside",
        "mv kept aside",
    ];
    assert_each(&home, &executor, false, &refused).await;

    // A repository in the workspace that says its history is elsewhere.
    std::fs::remove_dir_all(home.at("work/.git")).expect("removed");
    let elsewhere = home.at("other/.git");
    home.write("work/.git", &format!("gitdir: {}\n", elsewhere.display()));
    let executor = created(&context);
    let refused = [
        "cat ~/other/.git/HEAD",
        "ls ~/other/.git/objects",
        "cat ~/other/file",
        "echo x > ~/other/.git/config",
        "git log",
    ];
    assert_each(&home, &executor, false, &refused).await;
}

/// The folder that Servo keeps for a session, which is in its own home, while the agent may
/// only look.
#[tokio::test]
async fn a_read_only_command_still_reads_the_folder_of_a_session_with_no_project() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    home.write(".servo/app/chats/s/file", "ordinary");
    home.write(".servo/app/chats/other/file", "another user's");
    let mut context = home
        .context()
        .with_reads(ReadScope::Workspace(Vec::new()))
        .with_read_only(true);
    context.workspace = home.at(".servo/app/chats/s");
    let executor = created(&context);
    let passes = async |line: &str| {
        let mut spec = home.spec(line);
        spec.cwd.clone_from(&context.workspace);
        run(&executor, spec).await.0
    };
    assert!(passes("cat file && ls").await);
    for line in [
        "echo x > file",
        "echo x > new",
        "cat ../other/file",
        "ls ../other",
    ] {
        assert!(!passes(line).await, "{line}");
    }
}

/// What `line` was refused, as `operation target` with the home left out.
async fn refused(home: &Home, executor: &Arc<dyn Executor>, line: &str) -> Vec<Denial> {
    let mut child = executor.spawn(home.spec(line)).expect("started");
    let mut output = String::new();
    let mut from = child.output();
    let (_, status) = tokio::join!(from.read_to_string(&mut output), child.wait());
    status.expect("status");
    child.denials().await
}

#[tokio::test]
async fn a_refused_write_can_be_granted_and_nothing_else_with_it() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    home.write("other/nested/.servo.json", "{}");
    std::fs::create_dir_all(home.at("repo")).expect("folder");
    git(&home.at("repo"), &["init", "-q"]);
    let executor = home.executor();
    let line = "echo x > ~/other/new";
    let denials = refused(&home, &executor, line).await;
    let target = home.at("other/new");
    let expected = Denial::new("file-write-create", target.to_string_lossy());
    assert_eq!(denials, [expected]);
    let grant = executor.grant_for(&denials).expect("a grant");
    assert_eq!(grant.write, [home.at("other").to_string_lossy()]);
    let with = |line: &str| {
        home.spec(line)
            .with_grant(Some(Grant::Capabilities(grant.clone())))
    };
    assert!(run(&executor, with(line)).await.0);
    assert!(target.exists());
    for line in [
        "echo x > ~/other/nested/.servo.json",
        "rm -r ~/other",
        "echo x > ~/repo/file",
        "cat ~/.ssh/id_ed25519",
    ] {
        assert!(!run(&executor, with(line)).await.0, "{line}");
    }
    // It was for that one.
    assert!(!run(&executor, home.spec(line)).await.0);
    // One for a protected place opens nothing.
    let mut wide = Capabilities::default();
    wide.write = [".servo", ".ssh"]
        .map(|path| home.at(path).display().to_string())
        .to_vec();
    let spec = home.spec("echo x > ~/.servo/x || echo x > ~/.ssh/x");
    let spec = spec.with_grant(Some(Grant::Capabilities(wide)));
    assert!(!run(&executor, spec).await.0);
}

#[tokio::test]
async fn what_a_grant_cannot_answer_is_told_and_offers_none() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let executor = home.executor();
    for line in [
        "echo x > .git/hooks/pre-commit",
        "cat ~/.ssh/id_ed25519",
        "echo x > ~/.servo/config.json",
        "mkdir ~/new",
    ] {
        let denials = refused(&home, &executor, line).await;
        assert_eq!(denials.len(), 1, "{line}: {denials:?}");
        assert!(executor.grant_for(&denials).is_none(), "{line}");
    }
    for line in [
        "cat missing",
        "echo x > /proc/version",
        "echo 'the word: Read-only file system'; false",
        "ls /nowhere",
    ] {
        let denials = refused(&home, &executor, line).await;
        assert!(denials.is_empty(), "{line}: {denials:?}");
    }
}

#[tokio::test]
async fn a_host_that_the_broker_refused_can_be_granted() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let port = answers();
    let mut policy = NetworkPolicy::default().with_mode(NetworkMode::Allowlist);
    policy.allow = vec![HostPort::parse("example.com:443").expect("a host")];
    let executor = created(&home.context().with_policy(policy));
    let line = format!("curl -sSf http://127.0.0.1:{port}/");
    let denials = refused(&home, &executor, &line).await;
    let grant = executor.grant_for(&denials).expect("a grant");
    let spec = home.spec(&line);
    let spec = spec.with_grant(Some(Grant::Capabilities(grant)));
    let (ok, output) = run(&executor, spec).await;
    assert!(ok, "{output}");
}

/// A rule goes by the path, so a file in a moved folder would be free for the next command.
#[tokio::test]
async fn a_folder_with_a_guarded_file_stays_where_it_is() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    home.write("work/a/b/guarded", "mine");
    home.write("work/a/free", "");
    let rule = FileRule::new(
        PathGlob::literal(&home.at("work/a/b/guarded")),
        PermissionAccess::Write,
        PermissionVerdict::Deny,
    );
    let executor = created(&home.context().with_file_rules(vec![rule]));
    for line in ["mv a c", "mv a/b c", "rm -r a"] {
        let mut spec = home.spec(line);
        spec.files = FileAccess::enforced(Vec::new());
        assert!(!run(&executor, spec).await.0, "{line}");
        assert!(home.at("work/a/b/guarded").exists(), "{line}");
    }
    let mut spec = home.spec("mv a/new c; echo x > a/new && mv a/new c");
    spec.files = FileAccess::enforced(Vec::new());
    assert!(run(&executor, spec).await.0);
}

/// As Servo does for the branch of an agent: a folder in `/tmp` is not shown otherwise.
#[tokio::test]
async fn a_grant_for_refs_shows_the_repository_and_opens_no_more_of_it() {
    if !can_run() {
        return;
    }
    let home = Home::new();
    let folder = tempfile::tempdir_in("/tmp").expect("a folder");
    let root = std::fs::canonicalize(folder.path()).expect("canonical");
    let (main, linked) = (root.join("main"), root.join("linked"));
    std::fs::create_dir(&main).expect("folder");
    std::fs::write(root.join("beside"), "").expect("file");
    git(&main, &["init", "-q"]);
    git(&main, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let place = linked.to_str().expect("text");
    git(&main, &["worktree", "add", "-q", place]);
    let executor = home.executor();
    let write = ["packed-refs", "refs", "logs"]
        .map(|name| main.join(".git").join(name).display().to_string());
    let grant = Grant::Capabilities(Capabilities::new(write.to_vec(), None));
    let with = |line: String| home.spec(&line).with_grant(Some(grant.clone()));
    for (name, checkout) in [("a", &main), ("b", &linked)] {
        let at = checkout.display();
        let line = format!("git -C {at} update-ref refs/heads/{name} HEAD");
        let (done, said) = run(&executor, with(line)).await;
        assert!(done, "{said}");
        let line = format!("echo x > {at}/file");
        assert!(!run(&executor, with(line)).await.0);
    }
    // As the folder of a command, a part of a checkout is enough.
    std::fs::create_dir(linked.join("part")).expect("folder");
    let mut spec = home.spec("git log --oneline");
    spec.cwd = linked.join("part");
    let (done, said) = run(&executor, spec).await;
    assert!(done, "{said}");
    // To delete one, git writes the packed refs again.
    git(&main, &["pack-refs", "--all"]);
    let at = main.display();
    let line = format!("git -C {at} update-ref -d refs/heads/a");
    let (done, said) = run(&executor, with(line)).await;
    assert!(done, "{said}");
    let packed = std::fs::read_to_string(main.join(".git/packed-refs")).expect("packed refs");
    assert!(!packed.contains("refs/heads/a"), "{packed}");
    for closed in ["config", "HEAD", "hooks/post-commit", "objects/x"] {
        let line = format!("echo x >> {at}/.git/{closed}");
        assert!(!run(&executor, with(line)).await.0, "{closed}");
    }
    let line = format!("cat {}/beside", root.display());
    assert!(!run(&executor, with(line)).await.0);
}
