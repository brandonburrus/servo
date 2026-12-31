use super::Way;

#[test]
fn only_folders_where_a_file_can_match_are_looked_through() {
    let into = |glob, folders: &[&str]| -> Vec<bool> {
        folders
            .iter()
            .map(|folder| Way::of(glob).goes_into(folder.as_ref()))
            .collect()
    };
    let folders = ["docs", "docs/a", "docs/a/b", "target"];
    assert_eq!(into("docs/**", &folders), [true, true, true, false]);
    assert_eq!(into("docs/a/*.md", &folders), [true, true, false, false]);
    assert_eq!(into("docs/*/*.md", &folders), [true, true, false, false]);
    assert_eq!(into("*.md", &folders), [false; 4]);
    assert_eq!(into("*/*.md", &folders), [true, false, false, true]);
    assert_eq!(into("**/*.md", &folders), [true; 4]);
    assert_eq!(into("{docs/a/b,src}/*.md", &folders), [true; 4]);
}
