/// The variables of Servo's own environment that a program gets when it is given nothing
/// else of it: what a program needs to find others, its home, and the language of the person.
///
/// Whatever else such a program gets, the owner gave it by name.
pub const BASE_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "TMP",
    "TEMP",
    "USER",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "SYSTEMROOT",
    "PATHEXT",
];
