//! Reading a `sed` script far enough to know that it only deletes and substitutes.

use std::iter::Peekable;
use std::str::Chars;

/// Whether `script` holds only deletions, and substitutions that write and run
/// nothing.
///
/// A delimiter between square brackets ends the pattern to GNU's `sed` and not to the
/// one of BSD, so the script has to be harmless read either way.
pub(super) fn only_edits(script: &str) -> bool {
    [false, true]
        .into_iter()
        .all(|brackets| read(script, brackets).is_some())
}

type Script<'a> = Peekable<Chars<'a>>;

fn read(script: &str, brackets: bool) -> Option<()> {
    let mut rest = script.chars().peekable();
    let mut commands = 0;
    loop {
        while rest
            .next_if(|&letter| letter.is_ascii_whitespace() || letter == ';')
            .is_some()
        {}
        if rest.peek().is_none() {
            return (commands > 0).then_some(());
        }
        addresses(&mut rest, brackets)?;
        match rest.next()? {
            'd' => {}
            's' => {
                let delimiter = rest
                    .next()
                    .filter(|letter| !matches!(letter, '\\' | '\n'))?;
                until(&mut rest, delimiter, brackets)?;
                until(&mut rest, delimiter, false)?;
                while rest
                    .next_if(|&letter| letter.is_ascii_digit() || "gpiImM".contains(letter))
                    .is_some()
                {}
            }
            _ => return None,
        }
        commands += 1;
        while rest
            .next_if(|letter| matches!(letter, ' ' | '\t'))
            .is_some()
        {}
        if rest.next().is_some_and(|end| !matches!(end, ';' | '\n')) {
            return None;
        }
    }
}

/// Pass the lines a command is for: none, one address, or two.
fn addresses(rest: &mut Script<'_>, brackets: bool) -> Option<()> {
    let spaces = |rest: &mut Script<'_>| while rest.next_if_eq(&' ').is_some() {};
    address(rest, brackets, false)?;
    spaces(rest);
    if rest.next_if_eq(&',').is_some() {
        spaces(rest);
        address(rest, brackets, true)?;
        spaces(rest);
    }
    while rest.next_if_eq(&'!').is_some() {
        spaces(rest);
    }
    Some(())
}

fn address(rest: &mut Script<'_>, brackets: bool, second: bool) -> Option<()> {
    let digits = |rest: &mut Script<'_>| {
        let mut any = false;
        while rest.next_if(char::is_ascii_digit).is_some() {
            any = true;
        }
        any
    };
    match rest.peek() {
        Some('$') => {
            rest.next();
        }
        Some('/') => {
            rest.next();
            until(rest, '/', brackets)?;
            while rest.next_if(|letter| "IM".contains(*letter)).is_some() {}
        }
        Some('+' | '~') if second => {
            rest.next();
            digits(rest).then_some(())?;
        }
        Some(letter) if letter.is_ascii_digit() => {
            digits(rest);
            if rest.next_if_eq(&'~').is_some() {
                digits(rest).then_some(())?;
            }
        }
        _ if second => return None,
        _ => {}
    }
    Some(())
}

/// Pass everything up to the next `delimiter`, and that. With `brackets`, one inside a
/// set does not count.
fn until(rest: &mut Script<'_>, delimiter: char, brackets: bool) -> Option<()> {
    loop {
        match rest.next()? {
            letter if letter == delimiter => return Some(()),
            '\\' => {
                rest.next()?;
            }
            '\n' => return None,
            '[' if brackets => {
                rest.next_if_eq(&'^');
                rest.next_if_eq(&']');
                loop {
                    match rest.next()? {
                        ']' => break,
                        '\n' => return None,
                        '[' if matches!(rest.peek(), Some(':' | '.' | '=')) => {
                            let kind = rest.next()?;
                            while !(rest.next()? == kind && rest.peek() == Some(&']')) {}
                            rest.next();
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::only_edits;

    #[test]
    fn deletions_and_substitutions_are_told_from_everything_else() {
        let harmless = [
            "s/a/b/",
            "s/a/b/g",
            "s|a/b|c|gI",
            "s/a/b/2p; s/c/d/",
            "1d",
            "$d",
            "/^#/d",
            "/a/,/b/d",
            "2,+3s/x/y/",
            "0~4d",
            "/a/I!s/x/y/",
            "s/a\\/b/c/",
            "s/a/one\\\ntwo/",
            "s/[[:space:]]*$//",
            "s,w,e,",
            "1d\n2d",
        ];
        for script in harmless {
            assert!(only_edits(script), "{script:?}");
        }
        let others = [
            "",
            "p",
            "s/a/b/w out",
            "s/a/b/e",
            "s/a/b/ge",
            "w out",
            "1e touch x",
            "r /etc/passwd",
            "/a/{d}",
            "s/a/b",
            "s/a/b/ x",
            "s/a/b/;w out",
            "s/a/b/\ne touch x",
            "\\,a,d",
            "a text",
            "s/a/b/}",
            // One kind of `sed` ends the pattern inside the brackets.
            "s/[/]/x/;w out/g",
            "s/[/]/w out/",
        ];
        for script in others {
            assert!(!only_edits(script), "{script:?}");
        }
    }
}
