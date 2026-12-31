//! A page of rows that stand under headings.

use crate::{BrowserCell, BrowserRow, BrowserRowKind, BrowserSource, PagePart, Sheet};

/// Things that a page shows as rows under headings.
pub trait Grouped: Send + Sync + 'static {
    /// What one row stands for.
    type One: Send + Sync;

    /// All of them, in the order that they have under each heading.
    fn all(&self) -> &[Self::One];

    /// The heading that `one` stands under.
    fn heading(&self, one: &Self::One) -> &'static str;

    /// How `one` looks as a row.
    fn row(&self, one: &Self::One) -> BrowserRow;

    /// What there is to read of `one`.
    fn details(&self, one: &Self::One) -> Vec<PagePart>;

    /// Whether `one` has `text`, which is lowercase.
    fn has(&self, one: &Self::One, text: &str) -> bool;
}

/// The rows of `look` under `headings`, in that order, and what a page reads them from. A
/// heading with nothing under it is left out.
pub fn rows<T: Grouped>(look: T, headings: &[&'static str]) -> (Vec<BrowserRow>, Rows<T>) {
    let (mut rows, mut of) = (Vec::new(), Vec::new());
    for heading in headings {
        let label = rows.len();
        for (at, one) in look.all().iter().enumerate() {
            if look.heading(one) != *heading {
                continue;
            }
            if rows.len() == label {
                let title = BrowserRow::new(*heading, BrowserCell::default(), vec![0]);
                rows.push(title.with_kind(BrowserRowKind::Label));
                of.push(None);
            }
            rows.push(look.row(one).with_under(Some(label)));
            of.push(Some(at));
        }
    }
    (rows, Rows { look, of })
}

/// What [`rows`] made the rows of.
#[derive(Debug)]
pub struct Rows<T> {
    look: T,
    /// What each row stands for. A heading has nothing.
    of: Vec<Option<usize>>,
}

impl<T: Grouped> Rows<T> {
    fn at(&self, row: usize) -> Option<&T::One> {
        let at = self.of.get(row).copied().flatten()?;
        self.look.all().get(at)
    }
}

impl<T: Grouped> BrowserSource for Rows<T> {
    fn read(&self, row: usize, _: Sheet) -> Vec<PagePart> {
        self.at(row)
            .map_or_else(Vec::new, |one| self.look.details(one))
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let has = |row: &usize| self.at(*row).is_some_and(|one| self.look.has(one, &text));
        (0..self.of.len()).filter(has).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Words(Vec<&'static str>);

    impl Grouped for Words {
        type One = &'static str;

        fn all(&self) -> &[Self::One] {
            &self.0
        }

        fn heading(&self, one: &Self::One) -> &'static str {
            match one.len() {
                0..=3 => "Short",
                _ => "Long",
            }
        }

        fn row(&self, one: &Self::One) -> BrowserRow {
            BrowserRow::new(*one, BrowserCell::default(), vec![0])
        }

        fn details(&self, one: &Self::One) -> Vec<PagePart> {
            vec![PagePart::text(*one)]
        }

        fn has(&self, one: &Self::One, text: &str) -> bool {
            one.contains(text)
        }
    }

    #[test]
    fn rows_stand_under_the_headings_that_have_some() {
        let words = Words(vec!["window", "cat", "winter"]);
        let (shown, source) = rows(words, &["Short", "Middle", "Long"]);
        let is_label: Vec<bool> = shown
            .iter()
            .map(|row| row.kind == BrowserRowKind::Label)
            .collect();
        assert_eq!(is_label, [true, false, true, false, false]);
        assert_eq!(source.find("WIN"), [3, 4]);
        assert_eq!(source.read(1, Sheet::default()), [PagePart::text("cat")]);
        assert!(source.read(0, Sheet::default()).is_empty());
        assert!(source.read(9, Sheet::default()).is_empty());
    }
}
