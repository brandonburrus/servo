use std::os::unix::fs::PermissionsExt as _;

use super::*;

const HOMES: [&str; 2] = ["/home/me/.servo", "/srv/other \"50%\" & <b> \\ $HOME"];

fn service(keeper: Keeper, home: &str, program: &str) -> Service {
    let user_home = Path::new("/home/me");
    Service::at(keeper, Path::new(home), user_home, None, program.into())
}

/// A service in `root` whose keeper is a stand-in that writes down what it is asked, and then
/// does `script`.
fn kept(root: &Path, keeper: Keeper, script: &str) -> Service {
    let control = root.join("control");
    let asked = root.join("asked");
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> '{}'\ncd '{}'\n{script}\n",
        asked.display(),
        root.display()
    );
    fs::write(&control, script).expect("written");
    fs::set_permissions(&control, fs::Permissions::from_mode(0o700)).expect("runnable");
    let home = root.join(".servo");
    let mut service = Service::at(keeper, &home, root, None, "/opt/servo".into());
    service.control = control;
    service.owner = 501;
    service
}

/// What the stand-in in `root` was asked since the last time.
fn asked(root: &Path) -> Vec<String> {
    let said = fs::read_to_string(root.join("asked")).unwrap_or_default();
    let _ = fs::remove_file(root.join("asked"));
    said.lines().map(str::to_owned).collect()
}

/// A launchd that has the service while there is a file `loaded`.
const LAUNCHD: &str = "case $1 in\n\
    print) test -f loaded && echo '\tstate = running' ;;\n\
    bootstrap) touch loaded ;;\n\
    bootout) rm loaded ;;\n\
    esac";

#[test]
fn a_home_of_its_own_has_a_service_of_its_own() {
    let named = |keeper, home| {
        let service = service(keeper, home, "/opt/servo");
        (service.name.clone(), service.file.display().to_string())
    };
    let (name, file) = named(Keeper::Launchd, HOMES[0]);
    assert_eq!(name, "dev.getservo.automations");
    assert_eq!(
        file,
        "/home/me/Library/LaunchAgents/dev.getservo.automations.plist"
    );
    let (name, file) = named(Keeper::Systemd, HOMES[0]);
    assert_eq!(name, "servo-automations.service");
    assert_eq!(
        file,
        "/home/me/.config/systemd/user/servo-automations.service"
    );

    let (name, _) = named(Keeper::Launchd, HOMES[1]);
    let key = name.strip_prefix("dev.getservo.automations.");
    assert_eq!(key.map(str::len), Some(8), "{name}");
    let (name, _) = named(Keeper::Systemd, HOMES[1]);
    assert_ne!(name, "servo-automations.service");

    let config = Some(Path::new("/etc/mine"));
    let elsewhere = Service::at(
        Keeper::Systemd,
        Path::new(HOMES[0]),
        Path::new("/home/me"),
        config,
        "/opt/servo".into(),
    );
    assert!(elsewhere.file().starts_with("/etc/mine/systemd/user"));
}

#[test]
fn its_file_names_the_program_and_the_home_whatever_is_in_them() {
    let odd = "/opt/a \"b\" & <c> 50% \\ $d/servo";
    let root = tempfile::tempdir().expect("a folder");
    for keeper in [Keeper::Launchd, Keeper::Systemd] {
        for home in HOMES {
            let mut service = service(keeper, home, odd);
            service.file = root.path().join("file");
            fs::write(&service.file, service.text()).expect("written");
            assert_eq!(service.installed().as_deref(), Some(Path::new(odd)));
        }
    }
    let plist = service(Keeper::Launchd, HOMES[1], odd).text();
    for part in [
        "<string>/opt/a \"b\" &amp; &lt;c&gt; 50% \\ $d/servo</string>",
        "<string>/srv/other \"50%\" &amp; &lt;b&gt; \\ $HOME</string>",
        "/logs/automations.log</string>",
    ] {
        assert!(plist.contains(part), "{part} in {plist}");
    }
    let unit = service(Keeper::Systemd, HOMES[1], odd).text();
    for part in [
        r#"ExecStart="/opt/a \"b\" & <c> 50%% \\ $$d/servo" automation serve"#,
        r#"Environment="SERVO_HOME=/srv/other \"50%%\" & <b> \\ $HOME""#,
        "KillMode=process",
    ] {
        assert!(unit.contains(part), "{part} in {unit}");
    }
}

#[test]
fn systemd_is_asked_for_no_more_than_what_changed() {
    let root = tempfile::tempdir().expect("a folder");
    let root = root.path();
    let service = kept(
        root,
        Keeper::Systemd,
        "test $2 = is-active && echo active; true",
    );
    assert_eq!(service.installed(), None);
    // There is none, so nobody is asked.
    service.remove().expect("nothing is there");
    assert!(asked(root).is_empty());

    service.install().expect("installed");
    let name = "servo-automations.service";
    assert_eq!(
        asked(root),
        [
            "--user daemon-reload".to_owned(),
            format!("--user enable {name}"),
            format!("--user restart {name}")
        ]
    );
    assert_eq!(
        service.installed().as_deref(),
        Some(Path::new("/opt/servo"))
    );
    assert_eq!(service.runs(), Some(true));
    asked(root);

    service.install().expect("it is there");
    assert_eq!(
        asked(root),
        [
            format!("--user enable {name}"),
            format!("--user start {name}")
        ]
    );

    let wants = service.file().with_file_name("default.target.wants");
    fs::create_dir(&wants).expect("a folder");
    std::os::unix::fs::symlink(service.file(), wants.join(name)).expect("a link");
    service.remove().expect("removed");
    assert!(!service.file().exists());
    assert!(wants.join(name).symlink_metadata().is_err());
    assert_eq!(
        asked(root),
        [
            "--user daemon-reload".to_owned(),
            format!("--user stop {name}")
        ]
    );
}

#[test]
fn launchd_takes_a_new_text_only_after_it_gave_up_the_old() {
    let root = tempfile::tempdir().expect("a folder");
    let root = root.path();
    let mut service = kept(root, Keeper::Launchd, LAUNCHD);
    let target = "gui/501/dev.getservo.automations";
    let bootstrap = format!("bootstrap gui/501 {}", service.file().display());
    service.install().expect("installed");
    assert_eq!(
        asked(root),
        [
            format!("print {target}"),
            bootstrap.clone(),
            format!("kickstart {target}")
        ]
    );
    assert!(
        root.join(".servo/logs").is_dir(),
        "launchd does not make it"
    );
    assert_eq!(service.runs(), Some(true));
    asked(root);

    service.install().expect("it is there");
    assert_eq!(
        asked(root),
        [format!("print {target}"), format!("kickstart {target}")]
    );

    service.program = "/opt/other/servo".into();
    service.install().expect("installed anew");
    assert_eq!(
        asked(root),
        [
            format!("print {target}"),
            format!("bootout {target}"),
            bootstrap,
            format!("kickstart {target}")
        ]
    );

    service.remove().expect("removed");
    assert_eq!(asked(root), [format!("bootout {target}")]);
    assert_eq!(service.runs(), Some(false));
}

/// It says so for a moment after `bootout`.
#[test]
fn launchd_is_asked_again_while_it_still_gives_the_old_one_up() {
    let root = tempfile::tempdir().expect("a folder");
    let script = "case $1 in\n\
        print) exit 113 ;;\n\
        bootstrap) echo x >> tries; test $(wc -l < tries) -gt 2 || { echo busy >&2; exit 5; } ;;\n\
        esac";
    let service = kept(root.path(), Keeper::Launchd, script);
    service.install().expect("the third time");
    let tries = fs::read_to_string(root.path().join("tries")).expect("tries");
    assert_eq!(tries.lines().count(), 3);
}

#[test]
fn what_the_keeper_says_is_wrong_is_passed_on() {
    let root = tempfile::tempdir().expect("a folder");
    let says = "echo; echo 'Failed to connect to bus' >&2; exit 1";
    let service = kept(root.path(), Keeper::Systemd, says);
    let fail = service.install().expect_err("it fails");
    assert_eq!(
        fail.problem(),
        "control daemon-reload did not work: Failed to connect to bus"
    );
    assert!(fail.hint().contains("systemd with a user session"));
    assert_eq!(service.runs(), Some(false));

    let mut missing = kept(root.path(), Keeper::Launchd, "");
    missing.control = root.path().join("nothing");
    assert_eq!(missing.runs(), None);
    fs::create_dir_all(missing.file().parent().expect("a folder")).expect("made");
    fs::write(missing.file(), "").expect("written");
    let fail = missing.remove().expect_err("it fails");
    assert!(fail.problem().contains("could not be run"), "{fail}");
}
