use super::*;

#[test]
fn slash_metadata_names_only_the_safe_spellings() {
    let slash = JobsSlash;
    assert_eq!(slash.name(), "jobs");
    assert!(slash.aliases().is_empty());
    assert!(slash.details().contains("never starts"));
    assert!(slash.usage().contains("logs <id>"));
}

#[test]
fn slash_subcommands_are_the_forms_it_takes() {
    let taken: Vec<String> = JobsSlash
        .subcommands()
        .iter()
        .map(|doc| doc.spelled())
        .collect();
    assert_eq!(
        taken,
        ["/list", "/logs <id> [--tail N | --from BYTE]", "/kill <id>"]
    );
}
