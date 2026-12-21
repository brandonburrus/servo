use super::*;

#[test]
fn slash_metadata_names_only_the_safe_spellings() {
    let slash = JobsSlash;
    assert_eq!(slash.name(), "jobs");
    assert!(slash.aliases().is_empty());
    assert!(slash.details().contains("never starts"));
    assert!(slash.usage().contains("logs <id>"));
}
