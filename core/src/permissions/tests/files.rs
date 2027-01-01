//! File rules against the paths a line writes out.

use std::path::PathBuf;

use servo_agent_plugin_sdk::{
    FileRule, PathGlob, PermissionAccess, PermissionCause, PermissionKind, PermissionMode,
    PermissionVerdict,
};

use super::guarding;
use crate::config::GuardedFile;
use crate::permissions::{Allowed, Examined, Policy, Surroundings, examine};

const ASK: PermissionVerdict = PermissionVerdict::Ask;
const DENY: PermissionVerdict = PermissionVerdict::Deny;
const READ: PermissionAccess = PermissionAccess::Read;
const WRITE: PermissionAccess = PermissionAccess::Write;

/// A project with migrations and keys in it.
struct Project {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

fn project() -> Project {
    let temp = tempfile::tempdir().expect("a directory");
    let root = std::fs::canonicalize(temp.path()).expect("canonical");
    for folder in [
        "work/migrations/old",
        "work/src",
        "work/certs",
        "work/empty",
        "home",
    ] {
        std::fs::create_dir_all(root.join(folder)).expect("a folder");
    }
    for file in [
        "work/migrations/1.sql",
        "work/migrations/2.sql",
        "work/migrations/old/0.sql",
        "work/src/main.rs",
        "work/certs/key.pem",
        "work/a",
        "home/notes",
    ] {
        std::fs::write(root.join(file), "").expect("a file");
    }
    Project { _temp: temp, root }
}

fn rule(glob: &str, access: PermissionAccess, verdict: PermissionVerdict) -> GuardedFile {
    GuardedFile {
        rule: FileRule::new(PathGlob::parse(glob).expect("a glob"), access, verdict),
        source: Some("config.json".to_owned()),
    }
}

impl Project {
    fn around(&self) -> Surroundings {
        Surroundings {
            dir: self.root.join("work"),
            checkout: self.root.join("work"),
            home: Some(self.root.join("home")),
            writable: vec![self.root.join("scratch")],
            path: Some("/usr/bin:/bin".into()),
            ..Surroundings::default()
        }
    }

    fn examine(&self, line: &str, files: &[GuardedFile]) -> Examined {
        let policy = Policy {
            files: files.to_vec(),
            ..guarding(&[("sudo", PermissionVerdict::Allow)])
        };
        examine(line, &policy, &self.around())
    }

    /// The files a line raises, from the root of the project, with their access.
    fn raised(&self, line: &str, files: &[GuardedFile]) -> Vec<String> {
        let examined = self.examine(line, files);
        assert_eq!(examined.unreadable, None, "{line}");
        let mut raised: Vec<String> = examined
            .items
            .iter()
            .map(|item| {
                assert_eq!(item.kind, PermissionKind::File, "{line}");
                let path = item.path.as_deref().expect("a path");
                let path = path
                    .strip_prefix(&format!("{}/", self.root.join("work").display()))
                    .unwrap_or(path);
                let access = item.access.expect("an access").as_str();
                format!("{access} {path}")
            })
            .collect();
        raised.sort();
        raised
    }

    fn check(&self, files: &[GuardedFile], cases: &[(&str, &[&str])]) {
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|(line, expected)| {
                let raised = self.raised(line, files);
                (raised != *expected)
                    .then(|| format!("{line:?}\n  raised {raised:?}\n  wanted {expected:?}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

#[test]
fn a_file_a_line_writes_is_held_against_the_rules() {
    let one: &[&str] = &["write migrations/1.sql"];
    project().check(
        &[rule("migrations/**", WRITE, ASK)],
        &[
            ("echo x > migrations/1.sql", one),
            ("echo x >> migrations/1.sql", one),
            ("echo x >| migrations/1.sql", one),
            ("echo x &> migrations/1.sql", one),
            ("echo x >& migrations/1.sql", one),
            ("echo x 2> migrations/1.sql", one),
            ("cat <> migrations/1.sql", one),
            ("> migrations/1.sql", one),
            ("{ echo x; } > migrations/1.sql", one),
            ("exec 3> migrations/1.sql", one),
            ("rm migrations/1.sql", one),
            ("rm -f -- a migrations/1.sql", one),
            ("sudo rm migrations/1.sql", one),
            ("bash -c 'rm migrations/1.sql'", one),
            ("touch migrations/1.sql", one),
            ("mkdir -p migrations/x", &["write migrations/x"]),
            ("rmdir migrations/x", &["write migrations/x"]),
            ("tee -a migrations/1.sql", one),
            ("truncate -s 0 migrations/1.sql", one),
            ("chmod 600 migrations/1.sql", one),
            ("chown me migrations/1.sql", one),
            ("ln -s a migrations/x", &["write migrations/x"]),
            ("ln migrations/1.sql x", one),
            ("dd if=a of=migrations/1.sql", one),
            ("sed -i s/a/b/ migrations/1.sql", one),
            (
                "sed -Ei.bak s/a/b/ migrations/1.sql",
                &["write migrations/1.sql", "write migrations/1.sql.bak"],
            ),
            (
                "sed --in-pl='old/*' p migrations/1.sql",
                &["write migrations/1.sql"],
            ),
            ("sed -i'../migrations/x-*' p src/main.rs", &[]),
            (
                "cd src && sed -i'../migrations/x-*' p main.rs",
                &["write migrations/x-main.rs"],
            ),
            ("shred -n 3 migrations/1.sql", one),
            ("sed -n -i '' -e p migrations/1.sql", one),
            ("sed --in-place p migrations/1.sql", one),
            ("git add migrations/1.sql", one),
            ("git rm migrations/1.sql", one),
            ("git restore migrations/1.sql", one),
            ("git checkout main -- migrations/1.sql", one),
            ("git mv migrations/1.sql x", one),
            // Not a write.
            ("cat migrations/1.sql", &[]),
            ("sed -n p migrations/1.sql", &[]),
            ("sed -e s/i/j/ migrations/1.sql", &[]),
            ("cp migrations/1.sql x", &[]),
            ("dd if=migrations/1.sql of=x", &[]),
            ("git diff migrations/1.sql", &[]),
            ("git -c a.b=c rm -f migrations/1.sql", one),
            ("git rm :/migrations/1.sql", one),
            ("git rm ':(top)migrations/1.sql'", one),
            ("git rm ':(icase)migrations/1.sql'", one),
            ("git checkout -- ':!migrations/1.sql'", &[]),
            ("echo x > src/main.rs", &[]),
            ("echo x > /dev/null 2>&1", &[]),
            ("echo 'rm migrations/1.sql'", &[]),
        ],
    );
}

/// A relative rule is about the session's own checkout too when the line runs in
/// another one.
#[test]
fn a_line_in_another_checkout_is_held_to_both() {
    let project = project();
    let policy = Policy {
        files: vec![
            rule("migrations/**", WRITE, ASK),
            rule("**/*.pem", READ, DENY),
        ],
        ..guarding(&[])
    };
    let around = Surroundings {
        dir: project.root.join("other"),
        checkout: project.root.join("other"),
        workspace: project.root.join("work"),
        ..project.around()
    };
    let raised = |line: &str| -> Vec<String> {
        examine(line, &policy, &around)
            .items
            .iter()
            .filter_map(|item| item.path.clone())
            .collect()
    };
    let at = |path: &str| project.root.join(path).display().to_string();
    assert_eq!(
        raised("echo x > ../work/migrations/1.sql"),
        [at("work/migrations/1.sql")]
    );
    assert_eq!(
        raised("echo x > migrations/9.sql"),
        [at("other/migrations/9.sql")]
    );
    assert_eq!(
        raised("cat ../work/certs/key.pem"),
        [at("work/certs/key.pem")]
    );
    assert!(raised("echo x > ../work/a").is_empty());
}

/// Naming the folder raises what going there first does, and the folder is named
/// itself. The files a run is given are still found from where the line starts.
#[test]
fn a_run_in_another_folder_raises_what_going_there_first_does() {
    let project = project();
    let rules = [
        rule("certs/key.pem", READ, ASK),
        rule("migrations/**", READ, ASK),
        rule("migrations", READ, ASK),
    ];
    for folder in ["migrations", "src/../migrations", "src", "certs"] {
        let run = "servo run key.pem";
        let raised = project.raised(&format!("cd {folder} && {run}"), &rules);
        let named = project.raised(&format!("servo --cwd {folder} run key.pem"), &rules);
        assert_eq!(named, raised, "{folder}");
        assert_eq!(raised.is_empty(), folder == "src", "{folder}: {raised:?}");
    }
    let one: &[&str] = &["read certs/key.pem"];
    project.check(
        &rules,
        &[
            ("servo run --cwd migrations x", &["read migrations"]),
            ("servo run --cwd=src/../migrations x", &["read migrations"]),
            ("servo --cwd src run --attach certs/key.pem x", one),
            ("servo run --cwd src --attach certs/key.pem x", one),
        ],
    );
}

#[test]
fn a_git_path_can_start_at_the_top_of_the_repository() {
    let project = project();
    std::fs::create_dir(project.root.join("work/.git")).expect("a repository");
    let one: &[&str] = &["write migrations/1.sql"];
    project.check(
        &[rule("migrations/**", WRITE, ASK)],
        &[
            ("cd src && git rm ':(top)migrations/1.sql'", one),
            ("git -C src rm :/migrations/1.sql", one),
            ("cd src && git rm migrations/1.sql", &[]),
        ],
    );
}

#[test]
fn a_copy_or_a_move_writes_where_it_puts_things() {
    let one: &[&str] = &["write migrations/1.sql"];
    let into: &[&str] = &["write migrations/a"];
    project().check(
        &[rule("migrations/**", WRITE, ASK)],
        &[
            ("cp a migrations/1.sql", one),
            ("cp a migrations", into),
            ("cp a migrations/", into),
            ("cp -t migrations a", into),
            ("cp --target-directory=migrations a", into),
            (
                "cp a src/main.rs migrations",
                &["write migrations/a", "write migrations/main.rs"],
            ),
            ("cp a migrations -S .bak", into),
            ("cp -S a migrations/1.sql", one),
            ("install -S a migrations/1.sql", one),
            ("rsync a migrations/ --exclude x", &["write migrations"]),
            ("mv a migrations", into),
            ("mv migrations/1.sql x", one),
            ("mv -t migrations a", into),
            ("ln -s a migrations", into),
            ("install -m 644 a migrations", into),
            ("install -m 644 a migrations/1.sql", one),
            ("install -d migrations/x", &["write migrations/x"]),
            ("rsync -a a migrations/", into),
            ("rsync -a a host:migrations/", &[]),
            ("rsync -e ssh host:a migrations/", into),
            ("cp a b", &[]),
            ("cp a; git", &[]),
            ("cp -tmigrations a", into),
            ("cp --target-directory migrations a", into),
            ("cp a* migrations", into),
            ("cp \"$X\" migrations", &[]),
            ("cp a \"$X\"", &[]),
            (
                "mkdir -p migrations/x && cp a migrations/x",
                &["write migrations/x", "write migrations/x/a"],
            ),
        ],
    );
    // What is in a folder that is copied by its contents lands there too.
    let project = project();
    std::fs::create_dir_all(project.root.join("work/new")).expect("a folder");
    std::fs::write(project.root.join("work/new/3.sql"), "").expect("a file");
    project.check(
        &[rule("migrations/**", WRITE, ASK)],
        &[
            ("cp -r new/. migrations", &["write migrations/3.sql"]),
            (
                "rsync -a new/ migrations",
                &["write migrations/3.sql", "write migrations/new"],
            ),
        ],
    );
}

#[test]
fn a_file_a_line_reads_is_every_argument_and_input() {
    let key: &[&str] = &["read certs/key.pem"];
    project().check(
        &[rule("**/*.pem", READ, ASK)],
        &[
            ("cat certs/key.pem", key),
            ("cat < certs/key.pem", key),
            ("anything --at all certs/key.pem", key),
            ("cp certs/key.pem x", key),
            ("tool --file=certs/key.pem", key),
            ("tool -fcerts/key.pem", key),
            ("dd if=certs/key.pem", key),
            ("curl -d @certs/key.pem x", key),
            ("curl -F f=@certs/key.pem x", key),
            ("echo $(cat certs/key.pem)", key),
            ("cat < x; cat certs/key.txt", &[]),
            ("cat ./certs/../certs//key.pem", key),
            ("./certs/key.pem", key),
            ("cat certs/*", key),
            ("echo x > certs/key.pem", &[]),
            // What a variable holds is left to the sandbox.
            ("cat \"$X\" $Y \"certs/$X\"", &[]),
        ],
    );
}

#[test]
fn a_path_starts_from_where_the_shell_is() {
    let one: &[&str] = &["write migrations/1.sql"];
    project().check(
        &[rule("migrations/*.sql", WRITE, ASK)],
        &[
            ("cd migrations && rm 1.sql", one),
            ("cd migrations; rm 1.sql", one),
            ("cd src && rm ../migrations/1.sql", one),
            ("pushd migrations && rm 1.sql", one),
            ("pushd migrations; popd; rm migrations/1.sql", one),
            ("pushd -n src && rm migrations/1.sql", one),
            ("pushd -n migrations && rm 1.sql", &[]),
            ("pushd -n migrations; popd; rm 1.sql", one),
            ("cd -P -- migrations && rm 1.sql", one),
            ("cd -- -dir && rm ../migrations/1.sql", one),
            ("(cd migrations && rm 1.sql)", one),
            ("(cd migrations); rm 1.sql", &[]),
            ("cd migrations | rm 1.sql", &[]),
            ("cd migrations & rm 1.sql", &[]),
            ("cd migrations && cd .. && rm 1.sql", &[]),
            ("cd src && rm 1.sql", &[]),
            // It may not have moved, so both places are tried.
            ("true || cd migrations; rm 1.sql", one),
            ("cd src || true; rm migrations/1.sql", one),
            ("cd src || rm migrations/1.sql", one),
            ("if cd migrations; then rm 1.sql; fi", one),
            ("if true; then cd migrations; fi; rm 1.sql", one),
            ("for x in 1 2; do rm 1.sql; cd migrations; done", one),
            ("cd \"$X\"; rm migrations/1.sql", one),
            ("cd \"$X\" && rm migrations/1.sql", &[]),
            ("command cd migrations && rm 1.sql", one),
            ("eval 'cd migrations' && rm 1.sql", one),
            ("env -C migrations rm 1.sql", one),
            ("git -C migrations rm 1.sql", one),
            ("git -C src -C ../migrations add 1.sql", one),
            ("cd ~ && rm ../work/migrations/1.sql", one),
            // However many places there are, the likely one is among them.
            (
                "cd src; cd ..; cd empty; cd ..; cd certs; cd ..; cd migrations; rm 1.sql",
                one,
            ),
            (
                "cd a; cd b; cd c; cd d; cd /; cd -; rm migrations/1.sql",
                one,
            ),
        ],
    );
}

#[test]
fn a_glob_is_expanded_against_the_disk() {
    let both: &[&str] = &["write migrations/1.sql", "write migrations/2.sql"];
    project().check(
        &[rule("migrations/*.sql", WRITE, ASK)],
        &[
            ("rm migrations/*", both),
            ("rm */1.sql", &["write migrations/1.sql"]),
            ("rm m*/[12].sql", both),
            ("rm migrations/[!1].sql", &["write migrations/2.sql"]),
            ("rm migrations/?.s\\ql", both),
            ("rm migrations/{1,2}.sql", both),
            ("rm migrations/3*", &[]),
            ("rm \"migrations/*\"", &[]),
            ("rm src/*", &[]),
            ("cd migrations && rm *.sql", both),
            ("git rm 'migrations/*.sql'", both),
            ("echo x > migrations/1*", &["write migrations/1.sql"]),
            // What does not match stays as it is written.
            (
                "touch migrations/new[1].sql",
                &["write migrations/new[1].sql"],
            ),
        ],
    );
}

#[test]
fn taking_away_a_folder_takes_what_it_holds() {
    let folder: &[&str] = &["write migrations"];
    let project = project();
    project.check(
        &[rule("migrations/**/*.sql", WRITE, ASK)],
        &[
            ("rm -rf migrations", folder),
            ("rm -rf migrations/", folder),
            ("rm -rf migrations/old", &["write migrations/old"]),
            ("mv migrations x", folder),
            ("rm -rf *", folder),
            ("chmod -R 700 migrations", folder),
            ("chmod 700 migrations", &[]),
            ("chmod --rec 700 migrations", folder),
            ("chgrp -R staff migrations", folder),
            ("git rm -r migrations", folder),
            ("git add .", &[]),
            ("rm -rf src empty certs", &[]),
            ("cp -r migrations x", &[]),
        ],
    );
    // The project itself is named by its whole path.
    for line in ["rm -rf .", "git checkout -- .", "git clean -fd"] {
        let raised = project.raised(line, &[rule("migrations/**/*.sql", WRITE, ASK)]);
        assert_eq!(
            raised,
            [format!("write {}", project.root.join("work").display())],
            "{line}"
        );
    }
    // What is copied over a folder with `--delete` replaces what it holds.
    project.check(
        &[rule("migrations/**/*.sql", WRITE, ASK)],
        &[
            ("rsync -a --delete src/ migrations", folder),
            ("rsync -a src/ migrations", &[]),
        ],
    );
    // A rule with nothing to guard there is not in the way.
    project.check(
        &[rule("empty/**", WRITE, ASK), rule("nowhere/x", WRITE, ASK)],
        &[("rm -rf empty nowhere src", &[])],
    );
    // The strictest of what it holds decides.
    let rules = [
        rule("migrations/**", WRITE, ASK),
        rule("**/0.sql", WRITE, DENY),
    ];
    assert_eq!(project.examine("rm -rf migrations", &rules).verdict(), DENY);
    assert_eq!(
        project.examine("rm migrations/1.sql", &rules).verdict(),
        ASK
    );
}

#[cfg(unix)]
#[test]
fn a_folder_too_large_to_look_through_is_asked_about() {
    let project = project();
    let large = project.root.join("work/large");
    std::fs::create_dir(&large).expect("a folder");
    for index in 0..crate::permissions::disk::MOST + 1 {
        std::fs::hard_link(project.root.join("work/a"), large.join(index.to_string()))
            .or_else(|_| std::fs::write(large.join(index.to_string()), ""))
            .expect("a file");
    }
    for verdict in [ASK, DENY] {
        let rules = [rule("**/*.pem", WRITE, verdict)];
        let examined = project.examine("rm -rf large", &rules);
        assert_eq!(examined.verdict(), ASK, "nobody knows that it holds one");
        assert_eq!(examined.items.len(), 1);
        for line in [
            "rm large/*",
            "rm large/*.pem",
            "mv large/* src",
            "cp -r large/. src",
            "rm **/x",
        ] {
            let examined = project.examine(line, &rules);
            assert_eq!(examined.verdict(), ASK, "{line}");
        }
        // No rule is about anything in there.
        let elsewhere = [rule("migrations/**", WRITE, verdict)];
        assert_eq!(project.examine("rm large/*", &elsewhere).items, []);
    }
}

#[cfg(unix)]
#[test]
fn a_link_is_the_file_it_leads_to_as_well_as_its_own_name() {
    use std::os::unix::fs::symlink;

    let project = project();
    let work = project.root.join("work");
    symlink(work.join("migrations/1.sql"), work.join("link")).expect("a link");
    symlink(work.join("migrations"), work.join("folder")).expect("a link");
    symlink(work.join("src"), work.join("elsewhere")).expect("a link");
    project.check(
        &[rule("migrations/**", WRITE, ASK)],
        &[
            ("echo x > link", &["write link"]),
            ("echo x > folder/1.sql", &["write folder/1.sql"]),
            ("echo x > folder/new", &["write folder/new"]),
            ("cd folder && rm 1.sql", &["write folder/1.sql"]),
            // The kernel goes up from where the link leads, and the shell does not.
            (
                "echo x > elsewhere/../migrations/new",
                &["write migrations/new"],
            ),
        ],
    );
    // A rule about the link's own name holds too.
    project.check(
        &[rule("elsewhere/*", WRITE, ASK)],
        &[
            ("echo x > elsewhere/main.rs", &["write elsewhere/main.rs"]),
            ("echo x > src/main.rs", &["write src/main.rs"]),
        ],
    );
}

/// `cd` goes up from a link by its name, but not with `-P` or `set -P`, and
/// `chdir` never does, so both folders are tried.
#[cfg(unix)]
#[test]
fn going_up_from_a_link_also_leads_where_the_kernel_says() {
    use std::os::unix::fs::symlink;

    let project = project();
    let work = project.root.join("work");
    symlink(work.join("migrations/old"), work.join("into")).expect("a link");
    let one: &[&str] = &["write migrations/1.sql"];
    project.check(
        &[rule("migrations/*.sql", WRITE, ASK)],
        &[
            ("cd -P into/.. && rm 1.sql", one),
            ("set -P; cd into; cd ..; rm 1.sql", one),
            ("env -C into/.. rm 1.sql", one),
            ("cd into/.. && rm 1.sql", one),
        ],
    );
}

/// An entry that allows a file says nothing of the one a `..` after a link names.
#[cfg(unix)]
#[test]
fn a_redirect_is_not_settled_by_the_name_a_link_climbs_past() {
    use std::os::unix::fs::symlink;

    let project = project();
    symlink(project.root.join("home"), project.root.join("work/out")).expect("a link");
    let policy = Policy {
        mode: PermissionMode::Manual,
        files: vec![rule("x", WRITE, PermissionVerdict::Allow)],
        ..guarding(&[])
    };
    let raised = |line: &str| examine(line, &policy, &project.around()).items.len();
    assert_eq!(raised("> x"), 0);
    assert_eq!(raised("> out/../x"), 1);
}

#[test]
fn a_file_is_decided_by_the_first_row_that_applies() {
    let project = project();
    let answered = |answers: &[(&str, PermissionAccess)], files: &[GuardedFile], line: &str| {
        let policy = Policy {
            files: files.to_vec(),
            answers: answers
                .iter()
                .map(|(glob, access)| {
                    Allowed::File(PathGlob::parse(glob).expect("a glob"), *access)
                })
                .collect(),
            ..guarding(&[])
        };
        examine(line, &policy, &project.around()).verdict()
    };
    let asks = [rule("migrations/**", WRITE, ASK)];
    let both = [
        rule("migrations/**", WRITE, ASK),
        rule("migrations/1.sql", WRITE, DENY),
    ];
    let line = "rm migrations/1.sql";
    let allow = PermissionVerdict::Allow;
    assert_eq!(answered(&[], &both, line), DENY);
    assert_eq!(answered(&[("migrations/**", WRITE)], &both, line), DENY);
    assert_eq!(answered(&[], &asks, line), ASK);
    assert_eq!(answered(&[("migrations/1.sql", WRITE)], &asks, line), allow);
    // An answer about reading says nothing about writing, or about another file.
    assert_eq!(answered(&[("migrations/1.sql", READ)], &asks, line), ASK);
    assert_eq!(answered(&[("migrations/2.sql", WRITE)], &asks, line), ASK);
    let folder = "rm -rf migrations";
    assert_eq!(answered(&[("migrations/1.sql", WRITE)], &asks, folder), ASK);
    assert_eq!(answered(&[("migrations", WRITE)], &asks, folder), allow);
    assert_eq!(answered(&[("migrations", WRITE)], &both, folder), DENY);
    // An entry that allows a file does not outweigh one that asks.
    let allows = [
        rule("migrations/**", WRITE, ASK),
        rule("migrations/1.sql", WRITE, allow),
    ];
    assert_eq!(answered(&[], &allows, line), ASK);
    assert_eq!(answered(&[], &allows[1..], line), allow);
}

#[test]
fn a_file_item_says_what_and_where_it_is() {
    let project = project();
    let examined = project.examine(
        "true && rm 'migrations/1.sql' > src/x",
        &[
            rule("migrations/**", WRITE, ASK),
            rule("src/**", WRITE, DENY),
        ],
    );
    let [write, redirect] = examined.items.as_slice() else {
        panic!("{examined:?}");
    };
    let line = "true && rm 'migrations/1.sql' > src/x";
    let marked = |item: &servo_agent_plugin_sdk::PermissionItem| {
        line[item.start.expect("a start")..item.end.expect("an end")].to_owned()
    };
    let path = project.root.join("work/migrations/1.sql");
    assert_eq!(write.path.as_deref(), path.to_str());
    assert_eq!(write.suggested.as_deref(), path.to_str());
    assert_eq!(write.words, []);
    assert_eq!(marked(write), "'migrations/1.sql'");
    assert_eq!(
        write.cause,
        PermissionCause::entry("migrations/**", Some("config.json".to_owned()))
    );
    assert_eq!(redirect.verdict, DENY);
    assert_eq!(redirect.suggested, None);
    assert_eq!(marked(redirect), "src/x");

    // A path that a glob would read as more than itself is not offered.
    let examined = project.examine("touch 'migrations/a*b'", &[rule("**", WRITE, ASK)]);
    assert_eq!(examined.items[0].suggested, None);

    // From an unknown place, a whole path is still a path.
    let whole = format!(
        "cd \"$X\" && rm {}/work/migrations/1*",
        project.root.display()
    );
    let examined = project.examine(&whole, &[rule("migrations/**", WRITE, ASK)]);
    assert_eq!(examined.items[0].path.as_deref(), path.to_str());

    // The strictest thing said about a file is what is said.
    let examined = project.examine(
        "chmod 700 migrations/old; rm -rf migrations/old",
        &[
            rule("migrations/**", WRITE, ASK),
            rule("**/0.sql", WRITE, DENY),
        ],
    );
    assert_eq!(examined.items.len(), 1);
    assert_eq!(examined.items[0].verdict, DENY);

    // The same file twice is one question.
    let examined = project.examine(
        "rm migrations/1.sql; rm ./migrations/1.sql",
        &[rule("migrations/**", WRITE, ASK)],
    );
    assert_eq!(examined.items.len(), 1);
}

#[test]
fn a_command_and_its_file_are_two_questions() {
    let project = project();
    let policy = Policy {
        files: vec![rule("migrations/**", WRITE, ASK)],
        answers: vec![Allowed::Command(
            servo_agent_plugin_sdk::CommandGlob::parse("rm").expect("a glob"),
        )],
        ..guarding(&[("rm", ASK)])
    };
    let examined = examine("rm migrations/1.sql", &policy, &project.around());
    assert_eq!(examined.items.len(), 1);
    assert_eq!(examined.items[0].kind, PermissionKind::File);
}

#[test]
fn files_of_a_line_that_cannot_be_read_are_still_held() {
    let project = project();
    let examined = project.examine(
        "$X; rm migrations/1.sql",
        &[rule("migrations/**", WRITE, DENY)],
    );
    assert!(examined.unreadable.is_some());
    assert_eq!(examined.verdict(), DENY);
}

#[test]
fn many_files_of_one_glob_are_one_question_about_their_folder() {
    let project = project();
    let many = project.root.join("work/many");
    std::fs::create_dir(&many).expect("a folder");
    for index in 0..100 {
        std::fs::write(many.join(format!("{index}.sql")), "").expect("a file");
    }
    project.check(
        &[rule("many/*.sql", WRITE, ASK)],
        &[("rm many/*", &["write many"])],
    );
}
