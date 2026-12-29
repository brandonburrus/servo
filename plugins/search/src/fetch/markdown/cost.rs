//! Whether HTML can be read at a sensible price.
//!
//! A few megabytes of elements that are never closed keep a parser busy for hours, a few
//! hundred unclosed `<b>`s are written out again in every paragraph after them, and each level
//! of a quotation is a mark in front of every line in it. Real pages come nowhere near a limit.
//!
//! What a parser makes of broken HTML follows rules that fill a book, so nothing here guesses:
//! the same parser reads the page once without keeping it, and is stopped when it is too much.

use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use htmd::node::Node;
use html5ever::interface::{ElementFlags, ExpandedName, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink as _};
use html5ever::{Attribute, ParseOpts, QualName, parse_document};

/// The most elements and attributes that are made, with those that are made again.
const MOST_MADE: usize = 1_000_000;
/// How long the parser may take. It is asked after each piece.
const PATIENCE: Duration = Duration::from_secs(5);
/// How much of the page the parser gets at once, in bytes.
const PIECE: usize = 2_048;
/// The most marks in front of lines, over all lines.
const MOST_MARKS: usize = 2_000_000;

/// Whether `html` costs no more to parse than a real page does.
pub(super) fn is_affordable(html: &str) -> bool {
    let since = Instant::now();
    let made = Rc::new(Cell::new(0));
    let counter = Counter {
        document: Made::new(None, None),
        made: Rc::clone(&made),
    };
    let mut parser = parse_document(counter, ParseOpts::default());
    let mut rest = html;
    while !rest.is_empty() {
        let (piece, after) = rest.split_at(rest.floor_char_boundary(PIECE.min(rest.len())));
        parser.process(StrTendril::from_slice(piece));
        if made.get() > MOST_MADE || since.elapsed() > PATIENCE {
            return false;
        }
        rest = after;
    }
    true
}

/// Whether the lines under `root` stay a sensible length with the marks that lists and
/// quotations put in front of them.
pub(super) fn is_flat(root: &Node<'_>, deepest: usize) -> bool {
    let mut marks = 0;
    let mut open = vec![(root.clone(), 0, 0)];
    while let Some((node, depth, inset)) = open.pop() {
        if depth > deepest {
            continue;
        }
        let breaks = node.text().map_or(0, |text| text.matches('\n').count());
        marks += (breaks + 1) * inset;
        if marks > MOST_MARKS {
            return false;
        }
        let is_inset = matches!(
            node.tag_name(),
            Some("blockquote" | "li" | "ul" | "ol" | "dd")
        );
        let inset = inset + usize::from(is_inset);
        let mut next = node.first_child();
        while let Some(child) = next {
            next = child.next_sibling();
            open.push((child, depth + 1, inset));
        }
    }
    true
}

/// An element, as much of it as the parser asks about.
struct Made {
    name: QualName,
    contents: Option<Rc<Made>>,
    is_integration_point: bool,
}

impl Made {
    fn new(name: Option<QualName>, flags: Option<ElementFlags>) -> Rc<Self> {
        let is_template = flags.as_ref().is_some_and(|flags| flags.template);
        Rc::new(Self {
            name: name.unwrap_or_else(|| QualName::new(None, "".into(), "".into())),
            contents: is_template.then(|| Self::new(None, None)),
            is_integration_point: flags
                .is_some_and(|flags| flags.mathml_annotation_xml_integration_point),
        })
    }
}

/// Counts what a parser makes, and forgets it.
struct Counter {
    document: Rc<Made>,
    made: Rc<Cell<usize>>,
}

impl TreeSink for Counter {
    type Handle = Rc<Made>;
    type Output = ();
    type ElemName<'a> = ExpandedName<'a>;

    fn finish(self) {}
    fn parse_error(&self, _: Cow<'static, str>) {}
    fn get_document(&self) -> Rc<Made> {
        Rc::clone(&self.document)
    }
    fn elem_name<'a>(&'a self, target: &'a Rc<Made>) -> ExpandedName<'a> {
        target.name.expanded()
    }
    fn create_element(
        &self,
        name: QualName,
        attributes: Vec<Attribute>,
        flags: ElementFlags,
    ) -> Rc<Made> {
        self.made.set(self.made.get() + 1 + attributes.len());
        Made::new(Some(name), Some(flags))
    }
    fn create_comment(&self, _: StrTendril) -> Rc<Made> {
        self.made.set(self.made.get() + 1);
        Made::new(None, None)
    }
    fn create_pi(&self, _: StrTendril, _: StrTendril) -> Rc<Made> {
        Made::new(None, None)
    }
    fn append(&self, _: &Rc<Made>, _: NodeOrText<Rc<Made>>) {}
    fn append_based_on_parent_node(&self, _: &Rc<Made>, _: &Rc<Made>, _: NodeOrText<Rc<Made>>) {}
    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}
    fn get_template_contents(&self, target: &Rc<Made>) -> Rc<Made> {
        Rc::clone(target.contents.as_ref().unwrap_or(target))
    }
    fn same_node(&self, one: &Rc<Made>, other: &Rc<Made>) -> bool {
        Rc::ptr_eq(one, other)
    }
    fn set_quirks_mode(&self, _: QuirksMode) {}
    fn append_before_sibling(&self, _: &Rc<Made>, _: NodeOrText<Rc<Made>>) {}
    fn add_attrs_if_missing(&self, _: &Rc<Made>, _: Vec<Attribute>) {}
    fn remove_from_parent(&self, _: &Rc<Made>) {}
    fn reparent_children(&self, _: &Rc<Made>, _: &Rc<Made>) {}
    fn is_mathml_annotation_xml_integration_point(&self, target: &Rc<Made>) -> bool {
        target.is_integration_point
    }
}
