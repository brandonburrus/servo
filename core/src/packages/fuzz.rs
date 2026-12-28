//! Entry points for the fuzz targets only.

use std::path::Path;

/// Read whatever is at `root` as a package, and hash it.
pub(crate) fn read(root: &Path) {
    if let Ok(contents) = super::contents::read(root, "fuzzed", None) {
        assert!(super::is_valid_name(&contents.name));
        let _ = contents.approvable();
    }
    let _ = super::files::fingerprint(root, None);
}

/// Take `source` as what the owner typed.
pub(crate) fn source(source: &str) {
    if let Ok(super::Source::Repository { address, .. }) =
        super::Source::parse(source, Path::new("/work"), None)
    {
        assert!(address.as_str().starts_with("https://"));
    }
}
