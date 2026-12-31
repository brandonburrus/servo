//! Changing one field of front matter that a person wrote.

/// Set the field `key` of the mapping `yaml` to `value`, or take it out. Every other line
/// stays as it is.
pub fn set_yaml_field(yaml: &mut String, key: &str, value: Option<&str>) {
    let mut lines: Vec<&str> = yaml.split_inclusive('\n').collect();
    let starts = |line: &str| {
        let rest = line.strip_prefix(key).map(str::trim_start);
        rest.is_some_and(|rest| rest.starts_with(':'))
    };
    let line = value.map(|value| format!("{key}: {value}\n"));
    match lines.iter().position(|line| starts(line)) {
        Some(at) => {
            let goes_on = |line: &&&str| line.starts_with([' ', '\t', '-', '\n', '\r']);
            let mut end = at + 1 + lines[at + 1..].iter().take_while(goes_on).count();
            // The empty lines after it are not part of it.
            while end > at + 1 && lines[end - 1].trim().is_empty() {
                end -= 1;
            }
            lines.splice(at..end, line.as_deref());
        }
        None => lines.extend(line.as_deref()),
    }
    *yaml = lines.concat();
}

#[cfg(test)]
mod tests {
    use super::set_yaml_field;

    #[test]
    fn only_the_lines_of_the_field_change() {
        let mut yaml = "name: a\ntext: >\n  one\n  two\n\n# kept\nlist:\n- b\n".to_owned();
        set_yaml_field(&mut yaml, "text", Some("three"));
        assert_eq!(yaml, "name: a\ntext: three\n\n# kept\nlist:\n- b\n");
        set_yaml_field(&mut yaml, "list", None);
        set_yaml_field(&mut yaml, "new", Some("4"));
        assert_eq!(yaml, "name: a\ntext: three\n\n# kept\nnew: 4\n");
    }
}
