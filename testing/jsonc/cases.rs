// The dialect that core's config files and the terminal's `keybinds.json` are both read in.
// The terminal cannot depend on core, so this file is what keeps the two from drifting: a
// rule changed on one side fails here until the other follows. Both crates' tests
// `include!` it.

/// Texts that hold an object, each with whether it is read.
const JSONC_CASES: &[(&str, bool)] = &[
    ("{}", true),
    ("{ \"a\": {} } // a note", true),
    ("/* a note */ { \"a\": {}, }", true),
    ("\u{feff}{ \"a\": {} }", true),
    ("{ a: {} }", false),
    ("{ 'a': {} }", false),
    ("{ \"a\": {} \"b\": {} }", false),
    ("{ \"a\": 0x10 }", false),
    ("{ \"a\": +1 }", false),
    ("{ \"a\": .5 }", false),
    ("{ \"a\": NaN }", false),
    ("{ \"a\": \"\\x41\" }", false),
];
