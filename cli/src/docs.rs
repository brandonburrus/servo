//! `servo docs`: the manual this build was made with, read from inside the binary,
//! so it needs no network and never describes another version.

mod markdown;

use std::collections::BTreeMap;

use crate::args::{DocsArgs, Fail};
use crate::out::Out;
use crate::table::{Gives, column};
use markdown::Page;

// `PAGES`, each page's name and MDX source, written by `build.rs`.
include!(concat!(env!("OUT_DIR"), "/docs.rs"));

/// The groups of the manual, in reading order.
const GROUPS: [&str; 5] = ["start", "use", "customize", "understand", "reference"];

/// The most matching lines one search prints.
const GREP_LIMIT: usize = 100;

/// The most characters of a matching line a search prints.
const GREP_WIDTH: usize = 200;

/// Run one `servo docs` form. A page or a search that finds nothing exits 1.
pub(crate) fn run(args: DocsArgs) -> Result<u8, Fail> {
    let manual = manual();
    let found = match args {
        DocsArgs::List => Ok(list(&manual)),
        DocsArgs::Page(name) => {
            find(&manual, &name).map(|(_, page)| page.text().trim_end().to_owned())
        }
        DocsArgs::Grep(text) => grep(&manual, &text),
    };
    match found {
        Ok(text) => {
            Out::stdout().line(text)?;
            Ok(0)
        }
        Err(missing) => {
            missing.print();
            Ok(1)
        }
    }
}

/// Every page, parsed, in reading order: the site's navigation, where a page's
/// `order` places it among its siblings and its children follow it.
fn manual() -> Vec<(&'static str, Page)> {
    let group = |name: &str| {
        let first = name.split('/').next().unwrap_or_default();
        GROUPS.iter().position(|group| *group == first)
    };
    let mut manual: Vec<(&str, Page)> = PAGES
        .iter()
        .map(|(name, source)| (*name, Page::parse(source)))
        .collect();
    let places: BTreeMap<&str, (u32, String)> = manual
        .iter()
        .map(|(name, page)| (*name, (page.order, page.title.clone())))
        .collect();
    manual.sort_by_cached_key(|(name, _)| {
        // Where each page above this one comes among its siblings, then itself.
        let path: Vec<_> = name
            .match_indices('/')
            .map(|(at, _)| &name[..at])
            .chain([*name])
            .filter_map(|page| places.get_key_value(page))
            .map(|(page, (order, title))| (*order, title.clone(), *page))
            .collect();
        (group(name), path)
    });
    manual
}

/// Each page a listing shows, by name, with its title.
pub(crate) fn pages() -> Vec<(String, String)> {
    let manual = manual();
    let shown = manual.into_iter().filter(|(_, page)| !page.hidden);
    shown
        .map(|(name, page)| (name.to_owned(), page.title))
        .collect()
}

fn list(manual: &[(&str, Page)]) -> String {
    let rows = manual
        .iter()
        .filter(|(_, page)| !page.hidden)
        .map(|(name, page)| vec![(*name).to_owned(), page.title.clone()])
        .collect();
    let table = crate::table::render(
        vec![
            column("PAGE", Gives::Nothing),
            column("TITLE", Gives::Title),
        ],
        rows,
    );
    format!(
        "{table}\nRead a page with servo docs <page>; search them all with servo docs --grep <text>."
    )
}

/// The page `query` names: its own name, its address on the site, or the last part
/// of its name when only one page has it.
fn find<'m>(
    manual: &'m [(&'static str, Page)],
    query: &str,
) -> Result<&'m (&'static str, Page), Fail> {
    let address = query
        .split('#')
        .next()
        .unwrap_or_default()
        .trim_matches('/');
    let address = address.strip_suffix(".md").unwrap_or(address);
    // The site serves `start/install` at `/docs/install/` and `use/sessions` at
    // `/docs/use/sessions/`.
    let route = address.strip_prefix("docs/").unwrap_or(address);
    let started = format!("start/{route}");
    let exact = [address, route, started.as_str()]
        .into_iter()
        .find_map(|name| manual.iter().find(|(page, _)| *page == name));
    if let Some(page) = exact {
        return Ok(page);
    }
    let ending = format!("/{route}");
    let ends: Vec<_> = manual
        .iter()
        .filter(|(name, _)| !route.is_empty() && name.ends_with(&ending))
        .collect();
    match ends[..] {
        [page] => Ok(page),
        [] => Err(Fail::new(
            format!("there is no docs page {query}"),
            "servo docs lists the pages; servo docs --grep <text> searches them",
        )),
        _ => {
            let names: Vec<&str> = ends.iter().map(|(name, _)| *name).collect();
            Err(Fail::new(
                format!("more than one docs page is named {query}"),
                format!("name one of {}", names.join(", ")),
            ))
        }
    }
}

/// The lines holding `text`, ignoring case, as `page:line: words`, numbered as
/// `servo docs <page>` prints them.
fn grep(manual: &[(&str, Page)], text: &str) -> Result<String, Fail> {
    let needle = text.to_lowercase();
    let mut found = Vec::new();
    let mut left = 0;
    for (name, page) in manual {
        for (number, line) in page.text().lines().enumerate() {
            if !line.to_lowercase().contains(&needle) {
                continue;
            }
            if found.len() == GREP_LIMIT {
                left += 1;
                continue;
            }
            let mut words: String = line.trim().chars().take(GREP_WIDTH).collect();
            if words.len() < line.trim().len() {
                words.push_str("...");
            }
            found.push(format!("{name}:{}: {words}", number + 1));
        }
    }
    if found.is_empty() {
        return Err(Fail::new(
            format!("no docs page holds {text}"),
            "try fewer or other words, or list the pages with servo docs",
        ));
    }
    if left > 0 {
        found.push(format!(
            "... and {left} more lines; search for something narrower"
        ));
    }
    Ok(found.join("\n"))
}

#[cfg(test)]
mod tests;
