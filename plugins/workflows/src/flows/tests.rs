use super::*;
use crate::check;
use crate::folder::{Found, Shelves};
use crate::testing::write;

struct Shelf(tempfile::TempDir);

impl Shelf {
    fn new() -> Self {
        Self(tempfile::tempdir().expect("a folder"))
    }

    /// Put a workflow at `path` whose steps are `steps`.
    fn put(&self, path: &str, front: &str, steps: &str) -> &Self {
        let name = path.rsplit('/').next().unwrap_or(path);
        let text = format!("---\nname: {name}\ndescription: One\n{front}---\n{steps}");
        write(
            &self.0.path().join("workflows").join(path).join(FILE),
            &text,
        );
        self
    }

    fn found(&self, name: &str) -> Found {
        let home = std::fs::canonicalize(self.0.path()).expect("a folder");
        let shelves = Shelves {
            home: Some(home),
            ..Shelves::default()
        };
        shelves.find(name).expect("it is there")
    }

    #[track_caller]
    fn wrong(&self, name: &str) -> Vec<String> {
        let problems = self.found(name).read.expect_err("something is wrong");
        problems
            .iter()
            .map(|problem| format!("{}: {}", file_of(name, problem), problem.text))
            .collect()
    }

    #[track_caller]
    fn steps(&self, name: &str) -> Vec<String> {
        let found = self.found(name);
        let workflow = found.read.unwrap_or_else(|wrong| panic!("{wrong:?}"));
        assert_eq!(check(&workflow), []);
        let mut names = Vec::new();
        each_step(&workflow, &found.at.path(), &mut |step, folders, _| {
            let own = folders.own.strip_prefix(self.0.path().join("workflows"));
            let own = own.map(|own| own.display().to_string());
            names.push(format!("{} in {}", step.name, own.unwrap_or_default()));
        });
        names
    }
}

const GO: &str = "# Go\nGo on.\n";

fn uses(name: &str) -> String {
    format!("# Use\n- workflow: {name}\n")
}

const USES: &str = "uses: { workflows: [two] }\n";

#[test]
fn one_is_found_in_the_folder_and_then_where_it_is_named() {
    let shelf = Shelf::new();
    shelf
        .put(
            "one",
            USES,
            &format!("{}# End\n- workflow: own\n", uses("two")),
        )
        .put("one/workflows/own", "", &uses("beside"))
        .put("one/workflows/beside", "", GO)
        .put("two", "", &uses("deep"))
        .put("two/workflows/deep", "", GO);
    assert_eq!(
        shelf.steps("one"),
        [
            "Use in one",
            "Use/Use in two",
            "Use/Use/Go in two/workflows/deep",
            "End in one",
            "End/Use in one/workflows/own",
            "End/Use/Go in one/workflows/beside",
        ]
    );
}

#[test]
fn one_that_leads_back_to_itself_is_refused_with_the_way() {
    let shelf = Shelf::new();
    shelf
        .put("one", "uses: { workflows: [one] }\n", &uses("one"))
        .put("three", "", &uses("a"))
        .put("three/workflows/a", "", &uses("b"))
        .put("three/workflows/b", "", &uses("a"));
    let circle = "leads back to itself";
    assert_eq!(
        shelf.wrong("one"),
        [format!(
            "one/WORKFLOW.md: the workflow `one` {circle}: one > one"
        )]
    );
    assert_eq!(
        shelf.wrong("three"),
        [format!(
            "three/workflows/b/WORKFLOW.md: the workflow `a` {circle}: three > a > b > a"
        )]
    );
}

#[test]
fn what_cannot_be_used_is_told_in_its_own_file() {
    let shelf = Shelf::new();
    shelf.put("one", "", &uses("two")).put("two", "", GO);
    assert!(shelf.wrong("one")[0].contains("`uses: { workflows: [two] }`"));

    shelf.put("one", "uses: { workflows: [gone] }\n", GO);
    assert_eq!(
        shelf.wrong("one"),
        ["one/WORKFLOW.md: there is no workflow `gone` to use"]
    );

    shelf
        .put("one", USES, &uses("two"))
        .put("two", "uses: { workflows: [one] }\n", GO);
    assert!(shelf.wrong("one")[0].starts_with("two/WORKFLOW.md: `uses: workflows` works only"));

    shelf.put("two", "", "# Go\n- modle: x\nGo.\n");
    assert!(shelf.wrong("one")[0].starts_with("two/WORKFLOW.md: "));

    // One more than three inside each other.
    let deep = Shelf::new();
    deep.put("one", "", &uses("a"))
        .put("one/workflows/a", "", &uses("b"))
        .put("one/workflows/b", "", &uses("c"))
        .put("one/workflows/c", "", GO);
    let wrong = deep.wrong("one");
    assert!(wrong[0].contains("one > a > b > c"), "{wrong:?}");

    let held = Shelf::new();
    held.put("one", "", &uses("a"))
        .put("one/workflows/a", "", GO)
        .put("one/workflows/a/workflows/b", "", GO);
    let wrong = held.wrong("one");
    assert!(wrong[0].contains("cannot have a `workflows/`"), "{wrong:?}");
}

#[test]
fn what_one_is_given_is_held_to_its_inputs() {
    let shelf = Shelf::new();
    let front =
        "inputs:\n  topic (text): a\n  rounds (number, default 2): b\n  data (file, optional): c\n";
    let two = "# Go\n- repeat: {{rounds}} times\nOn {{topic}}.\n";
    let one = |with: &str| {
        shelf.put("two", front, two).put(
            "one",
            "uses: { workflows: [two] }\n",
            &format!("# A\n- outputs: n (number), f (file)\nX.\n# Use\n- workflow: two\n{with}"),
        );
        let workflow = shelf.found("one").read.expect("it can be read");
        let problems = check(&workflow).into_iter();
        problems.map(|problem| problem.text).collect::<Vec<_>>()
    };
    assert_eq!(
        one("- with: topic = {{A.n}}, data = {{A.f}}, rounds = 3\n"),
        [""; 0]
    );
    for (with, why) in [
        ("", "`two` needs the input `topic`"),
        (
            "- with: topic = a, other = b\n",
            "has no input `other`, but topic",
        ),
        (
            "- with: topic = a, rounds = b\n",
            "`rounds` has to be a number",
        ),
        (
            "- with: topic = a, rounds = {{A.n}}\n",
            "has to be known when the run starts",
        ),
        (
            "- with: topic = a, data = {{A.n}}\n",
            "`data` has to be a file",
        ),
        ("- with: topic = {{B.n}}\n", "there is no step `B`"),
    ] {
        let problems = one(with);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains(why), "{problems:?}");
    }
}
