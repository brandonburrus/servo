use super::*;

const FILE: &str = "\
---
globs: \"web/**\"
---
# Rules

Be kind to the reader,
and be brief.

## Testing

- Run `task test`
  before a commit.
- Two parts:
  - one
  - two
1. First this

```sh
- not an item
```

<!-- - neither
- this -->
| a | table |
* Last
";

fn said(text: &str) -> Vec<(String, bool)> {
    let all = entries(text).into_iter();
    all.map(|it| (it.text, it.can_go)).collect()
}

#[test]
fn a_file_is_its_items_and_paragraphs() {
    let wants = [
        ("Be kind to the reader, and be brief.", true),
        ("Run `task test` before a commit.", true),
        ("Two parts:", false),
        ("one", true),
        ("two", true),
        ("First this", true),
        ("Last", true),
    ];
    assert_eq!(said(FILE), wants.map(|(text, go)| (text.to_owned(), go)));
    let under: Vec<String> = entries(FILE).into_iter().map(|it| it.under).collect();
    assert_eq!((&*under[0], &*under[1]), ("Rules", "Testing"));
}

#[test]
fn what_hangs_on_an_item_keeps_it() {
    let text = "- See:\n\n  ```sh\n  ls\n  ```\n- Alone\n\n  And more\n\n# Next\n";
    let all = said(text);
    assert_eq!(all[0], ("See:".to_owned(), false));
    assert_eq!(all[1], ("Alone".to_owned(), false));
}

#[test]
fn one_is_taken_out_whole() {
    let less = without(FILE, "Run `task test` before a commit.").expect("it is there");
    assert_eq!(
        less,
        FILE.replace("- Run `task test`\n  before a commit.\n", "")
    );
    let less = without(FILE, "Be kind to the reader, and be brief.").expect("it is there");
    assert!(less.contains("# Rules\n\n## Testing"), "{less}");
    assert_eq!(without("- a\r\n- b", "b").as_deref(), Some("- a\r\n"));
    for text in ["Two parts:", "not there", "not an item"] {
        assert_eq!(without(FILE, text), None, "{text}");
    }
    assert_eq!(without("- a\n- a\n", "a"), None, "it is not clear which");
}

#[test]
fn another_takes_its_place_with_its_mark() {
    let new = with(FILE, "Run `task test` before a commit.", "Run it").expect("it is there");
    assert!(
        new.contains("## Testing\n\n- Run it\n- Two parts:"),
        "{new}"
    );
    assert_eq!(with("  2. a\r\nb", "a b", "c").as_deref(), Some("  2. c"));
}
