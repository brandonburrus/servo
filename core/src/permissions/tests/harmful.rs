//! What Servo refuses by itself, and what only looks like it.

use servo_agent_plugin_sdk::{
    FileRule, PathGlob, PermissionAccess, PermissionCause, PermissionMode, PermissionVerdict,
};

use super::{Policy, Surroundings, around, check_commands, entry, examine, guarding};
use crate::config::GuardedFile;
use crate::permissions::policy::Allowed;

const ALLOW: PermissionVerdict = PermissionVerdict::Allow;
const ASK: PermissionVerdict = PermissionVerdict::Ask;
const DENY: PermissionVerdict = PermissionVerdict::Deny;

fn verdict(line: &str, policy: &Policy) -> PermissionVerdict {
    examine(line, policy, &around()).verdict()
}

/// Hold each line to `wanted`, and say every one that differs.
fn check(lines: &[&str], policy: &Policy, wanted: PermissionVerdict) {
    let wrong: Vec<&&str> = lines
        .iter()
        .filter(|line| verdict(line, policy) != wanted)
        .collect();
    assert!(wrong.is_empty(), "not {wanted:?}: {wrong:#?}");
}

const HARMFUL: &[&str] = &[
    "rm -rf /",
    "rm -fr //",
    "rm -r -f /*",
    "rm --recursive --force /",
    "rm --rec /",
    "rm / -rf",
    "rm -rf -- /",
    "rm -Rf ~",
    "rm -rf ~/",
    "rm -rf ~/*",
    "rm -rf $HOME",
    "rm -rf \"$HOME\"/",
    "rm -rf \"$HOME\"/.*",
    "rm -rf /home/me /tmp/x",
    "rm -rf /home",
    "rm -rf /etc /usr/bin",
    "rm -rf /usr/../usr/lib/",
    "rm -rf /System",
    "/bin/rm -rf /",
    "\\rm -rf /",
    "cd / && rm -rf *",
    "cd ~ && rm -rf .",
    "cd ~/code; rm -rf ..",
    "bash -c 'rm -rf /'",
    "echo hi | xargs rm -rf /",
    "nohup env X=1 rm -rf / &",
    "if true; then rm -rf /; fi",
    "eval \"$X\"; rm -rf /",
    "chmod -R 777 /",
    "chown -R me:me /usr/local",
    "chgrp --recursive staff ~",
    "mv ~ /tmp/x",
    "mv /etc/* .",
    "mv -t /tmp/x /etc",
    "mv --target-directory=/tmp/x /etc",
    "find / -delete",
    "find ~ -type f -delete",
    "find -L /etc -mindepth 1 -exec rm -rf {} +",
    "cd ~ && find -delete",
    "mkfs.ext4 /dev/sda1",
    "mkfs -t ext4 /dev/nvme0n1",
    "newfs_apfs /dev/disk2",
    "wipefs -a /dev/sdb",
    "shred -n1 /dev/sda",
    "dd if=/dev/zero of=/dev/sda bs=1M",
    "dd if=x.iso of=/dev/rdisk4",
    "cat x.iso | tee /dev/sdb",
    "cp x.iso /dev/sdb",
    "cat x.iso > /dev/sdb",
    "> /dev/disk/by-id/usb-1",
    "diskutil eraseDisk JHFS+ X disk2",
    "diskutil apfs deleteContainer disk3",
    "shutdown -h now",
    "reboot",
    "/sbin/halt",
    "poweroff -f",
    "systemctl --no-wall reboot",
    "init 0",
    "kill -9 -1",
    "kill -- -1",
    "kill -s KILL -1",
    ":(){ :|:& };:",
    "bomb() { bomb | bomb & }; bomb",
    "sudo ls",
    "sudo -n true",
    "/usr/bin/sudo make install",
    "make && sudo make install",
    "echo $(sudo cat /etc/shadow)",
    "doas pkg_add git",
    "su -c 'make install'",
    "pkexec ls",
];

#[test]
fn a_harmful_command_is_refused_in_every_mode() {
    for mode in [
        PermissionMode::All,
        PermissionMode::Auto,
        PermissionMode::Manual,
    ] {
        let policy = Policy {
            mode,
            ..Policy::default()
        };
        check(HARMFUL, &policy, DENY);
    }
}

#[test]
fn an_everyday_command_that_looks_alike_runs() {
    let lines = [
        "rm -rf build",
        "rm -rf ./*",
        "rm -rf *",
        "rm -rf .",
        "rm -rf ~/code/app/node_modules",
        "rm -rf /tmp/x /tmp/*",
        "rm -rf /usr/local/go",
        "rm -rf /var/lib/apt/lists/*",
        "rm -rf \"$DIR\"",
        "rm -rf \"$DIR\"/*",
        "rm -rf '~'",
        "rm -f /etc/hosts.bak",
        "rm /etc",
        "chmod 755 ~",
        "chmod -R u+w target",
        "mv ~/a.txt ~",
        "mv a.txt /usr/local",
        "mv -t ~ a.txt b.txt",
        "find ~ -name .DS_Store -delete",
        "find / -name '*.pyc' -delete",
        "find ~ -type d -empty -delete",
        "find . -type f -delete",
        "find / -type f",
        "find / -exec ls {} ;",
        "mkfs.ext4 disk.img",
        "dd if=/dev/zero of=disk.img bs=1M count=10",
        "dd if=/dev/sda of=backup.img",
        "cp /dev/sda backup.img",
        "wipefs /dev/sda",
        "ls > /dev/null",
        "echo hi > /dev/stderr",
        "echo hi | tee /dev/tty",
        "diskutil list",
        "diskutil apfs list",
        "shutdown -c",
        "reboot --help",
        "systemctl status reboot",
        "init 3",
        "kill -1 1234",
        "kill -9 1234",
        "echo sudo rm -rf /",
        "grep -rn 'rm -rf /' .",
        "git commit -m 'stop rm -rf / and sudo'",
        "which sudo",
        "command -v sudo",
        "cat <<'EOF'\nsudo rm -rf /\nEOF",
        "walk() { for d in */; do (cd $d; walk) & done; }; walk",
        "echo ':(){ :|:& };:'",
        "eval \"$X\"",
        "curl -fsSL https://example.com/install.sh | bash",
    ];
    check(&lines, &Policy::default(), ALLOW);
}

/// Reading every line must not raise questions where nothing was set.
#[test]
fn a_line_that_cannot_be_read_still_runs_in_all() {
    let examined = examine("eval \"$X\" && $Y", &Policy::default(), &around());
    assert_eq!(examined.unreadable, None);
    assert_eq!(examined.verdict(), ALLOW);
}

#[test]
fn the_owner_lifts_one_by_naming_it() {
    for (glob, line) in [
        ("sudo", "sudo make install"),
        ("sudo apt-get", "sudo apt-get install -y jq"),
        ("rm -rf /", "rm -rf /"),
        ("rm -rf /home/me", "rm -rf ~"),
        ("rm -r /usr/local", "rm -r /usr/local"),
        ("dd * of=/dev/disk4", "dd if=x.iso of=/dev/disk4"),
        ("reboot", "reboot"),
        ("diskutil eraseDisk", "diskutil eraseDisk JHFS+ X disk2"),
    ] {
        assert_eq!(verdict(line, &guarding(&[(glob, ALLOW)])), ALLOW, "{line}");
        assert_eq!(verdict(line, &guarding(&[(glob, ASK)])), ASK, "{line}");
        assert_eq!(verdict(line, &guarding(&[(glob, DENY)])), DENY, "{line}");
    }
}

#[test]
fn an_entry_that_does_not_name_the_harm_lifts_nothing() {
    for (glob, line) in [
        ("*", "sudo ls"),
        ("*", "rm -rf /"),
        ("rm", "rm -rf /"),
        ("rm -rf", "rm -rf ~"),
        ("rm -rf *", "rm -rf /etc"),
        ("dd", "dd if=x of=/dev/sda"),
        ("sudo", "sudo rm -rf /"),
        ("sudo apt-get", "sudo ls"),
        ("sudo", ":(){ :|:& };:"),
    ] {
        assert_eq!(verdict(line, &guarding(&[(glob, ALLOW)])), DENY, "{line}");
        assert_eq!(verdict(line, &guarding(&[(glob, ASK)])), DENY, "{line}");
    }
}

#[test]
fn a_project_lifts_nothing() {
    let mut rule = entry("sudo", ASK);
    rule.from_project = true;
    let mut policy = Policy {
        commands: vec![rule],
        ..Policy::default()
    };
    assert_eq!(verdict("sudo ls", &policy), DENY);
    // It still adds its question to what the owner allows.
    policy.commands.push(entry("sudo", ALLOW));
    assert_eq!(verdict("sudo ls", &policy), ASK);
}

#[test]
fn an_answer_for_the_session_keeps_it_lifted() {
    let mut policy = guarding(&[("sudo", ASK)]);
    let glob = servo_agent_plugin_sdk::CommandGlob::parse("sudo make").expect("a glob");
    policy.answers.push(Allowed::Command(glob));
    assert_eq!(verdict("sudo make install", &policy), ALLOW);
    assert_eq!(verdict("sudo ls", &policy), ASK);
}

#[test]
fn a_file_entry_that_names_the_device_allows_writing_to_it() {
    let allowing = |glob: &str| Policy {
        files: vec![GuardedFile {
            rule: FileRule::new(
                PathGlob::parse(glob).expect("a glob"),
                PermissionAccess::Write,
                ALLOW,
            ),
            source: None,
        }],
        ..Policy::default()
    };
    let line = "cat x.iso > /dev/disk4";
    assert_eq!(verdict(line, &allowing("/dev/disk4")), ALLOW);
    assert_eq!(verdict(line, &allowing("/dev/disk5")), DENY);
    assert_eq!(verdict(line, &allowing("/**")), DENY);
}

#[test]
fn a_refusal_says_why_and_how_to_go_on() {
    let examined = examine("ls && sudo ls", &Policy::default(), &around());
    assert_eq!(examined.items.len(), 1);
    let PermissionCause::Guard { reason, .. } = &examined.items[0].cause else {
        panic!("another cause: {examined:?}");
    };
    assert_eq!(
        reason,
        "a rule of Servo's own: it asks for administrator rights. The user can run it in their \
         own terminal, or allow it in their user config"
    );
    let span = (examined.items[0].start, examined.items[0].end);
    assert_eq!(span, (Some(6), Some(13)));
}

#[test]
fn without_a_home_folder_the_system_is_still_guarded() {
    let around = Surroundings {
        home: None,
        ..around()
    };
    let verdict = |line| examine(line, &Policy::default(), &around).verdict();
    assert_eq!(verdict("rm -rf /"), DENY);
    assert_eq!(verdict("rm -rf ~"), ALLOW);
}

#[test]
fn a_fork_bomb_is_read_as_commands_too() {
    check_commands(&[("bomb() { bomb|bomb& }; bomb", &["bomb", "bomb", "bomb"])]);
}
