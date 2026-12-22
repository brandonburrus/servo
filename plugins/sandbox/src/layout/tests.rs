use super::project_config_files;

include!("../../../../testing/project-walk/cases.rs");

#[test]
fn the_project_file_walk_matches_the_cases_shared_with_core() {
    for case in WALK_CASES {
        let tree = tempfile::tempdir().expect("temp dir");
        let (cwd, applies) = lay_out(tree.path(), case);

        // Nearest first here, and the order of deny rules does not matter.
        let mut denied = project_config_files(&cwd);
        denied.reverse();

        assert_eq!(denied, applies, "{}", case.name);
    }
}
