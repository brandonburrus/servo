//! What `skill load` prints: the skill's instructions, and where its other files are.

use std::fs;
use std::path::{Path, PathBuf};

use crate::catalog::{SKILL_FILE, Skill, read_skill_file};
use crate::skill;

/// How many lines of the body a load prints. The rest is one `cat` away, at the
/// path the output names.
pub(crate) const BODY_LINES: usize = 200;

/// How many other files a load lists.
const FILES_MAX: usize = 100;

/// How many files the walk looks at before it stops counting.
const WALK_MAX: usize = 1000;

/// The text a load prints for `skill`, read from disk now.
///
/// The catalog is fixed when the session starts but the files are not, so an edit
/// to a skill is what the next load shows. The problem is a phrase that completes
/// "the skill could not be loaded: ...".
pub(crate) fn render(skill: &Skill) -> Result<String, String> {
    let text = read_skill_file(&skill.dir)?;
    let dir_name = skill
        .dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let parsed = skill::parse(&text, &dir_name)?;

    let body = parsed.body.trim_end();
    let lines: Vec<&str> = body.lines().collect();
    let mut out = lines[..lines.len().min(BODY_LINES)].join("\n");
    if lines.len() > BODY_LINES {
        out.push_str(&format!(
            "\n[truncated: {BODY_LINES} of {} lines shown; the full file is {}]",
            lines.len(),
            skill.file().display()
        ));
    }
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(&format!("Full skill path: {}\n", skill.dir.display()));

    let (files, more) = other_files(&skill.dir);
    if !files.is_empty() {
        out.push_str("\nOther skill files:\n");
        for file in &files {
            out.push_str(&format!("- ./{file}\n"));
        }
        if more > 0 {
            out.push_str(&format!("- ... and {more} more\n"));
        }
    }
    Ok(out)
}

/// The files a skill carries besides its `SKILL.md`, relative to its directory.
///
/// Depth first with each directory's entries sorted by name, so the listing is the
/// same every time. Hidden entries and `node_modules` are not listed, and a linked
/// directory is not entered: a link could lead anywhere, and the walk must end.
/// The second value counts the files past the list, as far as the walk got.
fn other_files(dir: &Path) -> (Vec<String>, usize) {
    let mut found = Vec::new();
    walk(dir, &PathBuf::new(), &mut found);
    let more = found.len().saturating_sub(FILES_MAX);
    found.truncate(FILES_MAX);
    (found, more)
}

fn walk(root: &Path, relative: &Path, found: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(root.join(relative)) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        if found.len() >= WALK_MAX {
            return;
        }
        let name = entry.file_name();
        let text = name.to_string_lossy();
        if text.starts_with('.') || text == "node_modules" {
            continue;
        }
        let path = relative.join(&name);
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            walk(root, &path, found);
        } else if relative.as_os_str().is_empty() && text == SKILL_FILE {
            continue;
        } else if kind.is_file() || (kind.is_symlink() && root.join(&path).is_file()) {
            found.push(path.to_string_lossy().replace('\\', "/"));
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::catalog::Scope;

    fn make(root: &Path, files: &[(&str, &str)]) -> Skill {
        for (relative, text) in files {
            let path = root.join("demo").join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        Skill {
            name: "demo".to_owned(),
            description: "d".to_owned(),
            scope: Scope::Global,
            dir: root.join("demo"),
        }
    }

    fn body_of(lines: usize) -> String {
        (1..=lines).map(|n| format!("line {n}\n")).collect()
    }

    fn skill_md(body: &str) -> String {
        format!("---\nname: demo\ndescription: d\n---\n{body}")
    }

    #[test]
    fn a_load_is_the_body_then_the_path_with_no_files_section_when_there_are_none() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = make(tmp.path(), &[("SKILL.md", &skill_md("# Demo\n\nDo it.\n"))]);
        assert_eq!(
            render(&skill).unwrap(),
            format!(
                "# Demo\n\nDo it.\n\nFull skill path: {}\n",
                skill.dir.display()
            )
        );
    }

    #[test]
    fn the_other_files_are_listed_relative_and_sorted() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = make(
            tmp.path(),
            &[
                ("SKILL.md", &skill_md("Body\n")),
                ("scripts/run.py", ""),
                ("references/guide.md", ""),
                ("references/api.md", ""),
                ("assets/logo.png", ""),
            ],
        );
        let out = render(&skill).unwrap();
        let listing = out.split("Other skill files:\n").nth(1).unwrap();
        assert_eq!(
            listing,
            "- ./assets/logo.png\n- ./references/api.md\n- ./references/guide.md\n- ./scripts/run.py\n"
        );
        assert!(out.starts_with("Body\n\nFull skill path: "));
    }

    #[test]
    fn the_body_is_cut_at_200_lines_and_says_where_the_rest_is() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = make(tmp.path(), &[("SKILL.md", &skill_md(&body_of(201)))]);
        let out = render(&skill).unwrap();
        assert!(out.contains("line 200\n[truncated: 200 of 201 lines shown; the full file is "));
        assert!(!out.contains("line 201"));
        assert!(out.contains(&format!("{}]\n\nFull skill path:", skill.file().display())));
    }

    #[test]
    fn a_body_of_exactly_200_lines_is_not_cut() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = make(tmp.path(), &[("SKILL.md", &skill_md(&body_of(200)))]);
        let out = render(&skill).unwrap();
        assert!(out.contains("line 200\n\nFull skill path:"), "{out}");
        assert!(!out.contains("truncated"));
    }

    #[test]
    fn trailing_blank_lines_do_not_count_toward_the_cut() {
        let tmp = tempfile::tempdir().unwrap();
        let body = format!("{}{}", body_of(200), "\n\n\n");
        let skill = make(tmp.path(), &[("SKILL.md", &skill_md(&body))]);
        assert!(!render(&skill).unwrap().contains("truncated"));
    }

    #[test]
    fn a_skill_with_no_body_still_names_its_path() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = make(tmp.path(), &[("SKILL.md", &skill_md(""))]);
        assert_eq!(
            render(&skill).unwrap(),
            format!("Full skill path: {}\n", skill.dir.display())
        );
    }

    #[cfg(unix)]
    #[test]
    fn hidden_files_node_modules_and_linked_directories_are_not_listed() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.txt"), "s").unwrap();
        let skill = make(
            tmp.path(),
            &[
                ("SKILL.md", &skill_md("b")),
                (".git/config", ""),
                (".env", ""),
                ("node_modules/pkg/index.js", ""),
                ("kept/file.txt", ""),
            ],
        );
        symlink(outside.path(), skill.dir.join("escape")).unwrap();
        symlink(skill.dir.join("kept/file.txt"), skill.dir.join("alias.txt")).unwrap();
        let out = render(&skill).unwrap();
        let listing = out.split("Other skill files:\n").nth(1).unwrap();
        assert_eq!(listing, "- ./alias.txt\n- ./kept/file.txt\n");
    }

    #[test]
    fn a_skill_md_in_a_subdirectory_is_listed_but_the_top_one_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = make(
            tmp.path(),
            &[("SKILL.md", &skill_md("b")), ("sub/SKILL.md", "other")],
        );
        let out = render(&skill).unwrap();
        assert!(
            out.ends_with("Other skill files:\n- ./sub/SKILL.md\n"),
            "{out}"
        );
    }

    #[test]
    fn the_file_list_is_capped_and_counts_the_rest() {
        let tmp = tempfile::tempdir().unwrap();
        let mut files = vec![("SKILL.md".to_owned(), skill_md("b"))];
        files.extend((0..130).map(|n| (format!("f/{n:03}.txt"), String::new())));
        let pairs: Vec<(&str, &str)> = files
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
            .collect();
        let skill = make(tmp.path(), &pairs);
        let out = render(&skill).unwrap();
        assert_eq!(out.matches("\n- ./f/").count(), 100);
        assert!(out.contains("- ./f/099.txt\n"));
        assert!(!out.contains("100.txt"));
        assert!(out.ends_with("- ... and 30 more\n"), "{out}");
    }

    #[test]
    fn a_load_reads_the_file_as_it_is_now() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = make(tmp.path(), &[("SKILL.md", &skill_md("old\n"))]);
        assert!(render(&skill).unwrap().starts_with("old"));
        fs::write(skill.file(), skill_md("new\n")).unwrap();
        assert!(render(&skill).unwrap().starts_with("new"));
    }

    #[test]
    fn a_skill_that_went_away_or_went_bad_reports_why() {
        let tmp = tempfile::tempdir().unwrap();
        let skill = make(tmp.path(), &[("SKILL.md", &skill_md("b"))]);
        fs::write(skill.file(), "no frontmatter now").unwrap();
        assert!(render(&skill).unwrap_err().contains("does not open with"));
        fs::remove_dir_all(&skill.dir).unwrap();
        assert!(render(&skill).unwrap_err().contains("could not be read"));
    }

    #[cfg(unix)]
    #[test]
    fn a_skill_file_that_now_links_outside_is_refused_at_load_time() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("x.md"), skill_md("stolen")).unwrap();
        let skill = make(tmp.path(), &[("SKILL.md", &skill_md("b"))]);
        fs::remove_file(skill.file()).unwrap();
        symlink(outside.path().join("x.md"), skill.file()).unwrap();
        assert!(
            render(&skill)
                .unwrap_err()
                .contains("outside its skill directory")
        );
    }
}
