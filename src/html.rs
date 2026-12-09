//! BeautifulSoup-like helpers on top of `scraper`, so the parsers can be ported 1:1 from the
//! Python version (which used BeautifulSoup + lxml).
//!
//! Text semantics follow BeautifulSoup:
//! - [`txt`] = `re.sub(r"\s+", " ", el.get_text(" ", strip=True)).strip()`
//! - [`lines`] = `[l.strip() for l in el.get_text("\n").splitlines() if l.strip()]`
//!
//! Searches never match the element they start from (BeautifulSoup's `find_all`/`select` only
//! look at descendants), and "next"/"parent" walks use document order like BeautifulSoup.

use ego_tree::NodeId;
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use std::sync::LazyLock;

pub use scraper::ElementRef as El;

/// Parse a document and drop script/style/svg/noscript (Python's `_soup`).
pub fn soup(html: &str) -> Html {
    let mut doc = Html::parse_document(html);
    decompose(&mut doc, "script, style, svg, noscript");
    doc
}

/// Parse without removing anything (Python's `BeautifulSoup(html, "lxml")`).
pub fn parse(html: &str) -> Html {
    Html::parse_document(html)
}

/// Remove every element matching `css` from the document.
pub fn decompose(doc: &mut Html, css: &str) {
    let s = sel(css);
    let ids: Vec<NodeId> = doc.select(&s).map(|e| e.id()).collect();
    for id in ids {
        if let Some(mut n) = doc.tree.get_mut(id) {
            n.detach();
        }
    }
}

/// Compile a CSS selector (panics on a bad selector: selectors are constants in the code).
pub fn sel(css: &str) -> Selector {
    Selector::parse(css).unwrap_or_else(|e| panic!("bad selector {css:?}: {e:?}"))
}

/// Compile a regex (panics on a bad pattern: patterns are constants in the code).
pub fn re(pat: &str) -> Regex {
    Regex::new(pat).unwrap_or_else(|e| panic!("bad regex {pat:?}: {e}"))
}

static WS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

/// Collapse whitespace runs to one space and trim (`re.sub(r"\s+", " ", s).strip()`).
pub fn squash(s: &str) -> String {
    WS.replace_all(s, " ").trim().to_string()
}

/// The document root element (<html>).
pub fn root(doc: &Html) -> ElementRef<'_> {
    doc.root_element()
}

/// Text nodes under `el`, in document order.
///
/// Like BeautifulSoup's `get_text()`: strings inside `<template>`, `<script>`, `<style>`, `<rt>` and
/// `<rp>` are special string types in bs4 (TemplateString, Script, ...) and are left out.
pub fn strings<'a>(el: ElementRef<'a>) -> impl Iterator<Item = &'a str> {
    el.descendants().filter_map(|n| match n.value() {
        Node::Text(t) if !in_string_container(n) => Some(&**t),
        _ => None,
    })
}

/// The text of a text node that `get_text()` would include (see [`strings`]); None otherwise.
pub fn text_node<'a>(n: ego_tree::NodeRef<'a, Node>) -> Option<&'a str> {
    match n.value() {
        Node::Text(t) if !in_string_container(n) => Some(&**t),
        _ => None,
    }
}

const STRING_CONTAINERS: &[&str] = &["template", "script", "style", "rt", "rp"];

fn in_string_container(n: ego_tree::NodeRef<'_, Node>) -> bool {
    n.ancestors()
        .filter_map(ElementRef::wrap)
        .any(|a| STRING_CONTAINERS.contains(&a.value().name()))
}

/// `_txt(el)`: text joined by single spaces, whitespace collapsed. Empty string for None.
pub fn txt(el: ElementRef<'_>) -> String {
    let parts: Vec<&str> = strings(el).map(str::trim).filter(|s| !s.is_empty()).collect();
    squash(&parts.join(" "))
}

pub fn txt_opt(el: Option<ElementRef<'_>>) -> String {
    el.map(txt).unwrap_or_default()
}

/// Like [`txt`], but leaving out descendants that match `exclude` (Python: copy + decompose).
pub fn txt_without(el: ElementRef<'_>, exclude: &str) -> String {
    let skip: Vec<NodeId> = select(el, exclude).iter().map(|e| e.id()).collect();
    let mut parts = Vec::new();
    for n in el.descendants() {
        if let Some(t) = text_node(n) {
            if n.ancestors().any(|a| skip.contains(&a.id())) {
                continue;
            }
            let t = t.trim();
            if !t.is_empty() {
                parts.push(t);
            }
        }
    }
    squash(&parts.join(" "))
}

/// `get_text("\n")` split into stripped, non-empty lines.
pub fn lines(el: ElementRef<'_>) -> Vec<String> {
    let joined: Vec<&str> = strings(el).collect();
    joined
        .join("\n")
        .split(['\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}'])
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// BeautifulSoup `stripped_strings`.
pub fn stripped_strings(el: ElementRef<'_>) -> Vec<String> {
    strings(el).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

pub fn attr<'a>(el: ElementRef<'a>, name: &str) -> Option<&'a str> {
    el.value().attr(name)
}

/// Attribute or "" (Python `el.get(name, "")`).
pub fn attr_or<'a>(el: ElementRef<'a>, name: &str) -> &'a str {
    el.value().attr(name).unwrap_or("")
}

pub fn has_attr(el: ElementRef<'_>, name: &str) -> bool {
    el.value().attr(name).is_some()
}

pub fn classes<'a>(el: ElementRef<'a>) -> Vec<&'a str> {
    el.value().classes().collect()
}

pub fn has_class(el: ElementRef<'_>, class: &str) -> bool {
    el.value().classes().any(|c| c == class)
}

pub fn tag<'a>(el: ElementRef<'a>) -> &'a str {
    el.value().name()
}

/// `el.select(css)`: matching descendants (never `el` itself), document order.
pub fn select<'a>(el: ElementRef<'a>, css: &str) -> Vec<ElementRef<'a>> {
    let s = sel(css);
    el.select(&s).filter(|e| e.id() != el.id()).collect()
}

pub fn select_one<'a>(el: ElementRef<'a>, css: &str) -> Option<ElementRef<'a>> {
    select(el, css).into_iter().next()
}

/// `doc.select(css)` over the whole document.
pub fn doc_select<'a>(doc: &'a Html, css: &str) -> Vec<ElementRef<'a>> {
    let s = sel(css);
    doc.select(&s).collect()
}

pub fn doc_select_one<'a>(doc: &'a Html, css: &str) -> Option<ElementRef<'a>> {
    doc_select(doc, css).into_iter().next()
}

/// Descendant elements of `el` (not `el` itself), document order.
pub fn descendants<'a>(el: ElementRef<'a>) -> impl Iterator<Item = ElementRef<'a>> {
    let me = el.id();
    el.descendants().filter_map(ElementRef::wrap).filter(move |e| e.id() != me)
}

/// `el.find_all(["a", "b"])`: descendants with one of these tag names.
pub fn find_all<'a>(el: ElementRef<'a>, tags: &[&str]) -> Vec<ElementRef<'a>> {
    descendants(el).filter(|e| tags.contains(&tag(*e))).collect()
}

pub fn find<'a>(el: ElementRef<'a>, tags: &[&str]) -> Option<ElementRef<'a>> {
    descendants(el).find(|e| tags.contains(&tag(*e)))
}

/// Descendants matching an arbitrary predicate.
pub fn find_all_by<'a>(el: ElementRef<'a>, pred: impl Fn(ElementRef<'a>) -> bool) -> Vec<ElementRef<'a>> {
    descendants(el).filter(|e| pred(*e)).collect()
}

pub fn find_by<'a>(el: ElementRef<'a>, pred: impl Fn(ElementRef<'a>) -> bool) -> Option<ElementRef<'a>> {
    descendants(el).find(|e| pred(*e))
}

/// `el.find(tag, href=re)` helper: first descendant <tag> whose `attr` matches `re` (search).
pub fn find_attr_re<'a>(el: ElementRef<'a>, tagname: &str, attr_name: &str, pat: &Regex) -> Option<ElementRef<'a>> {
    descendants(el).find(|e| tag(*e) == tagname && e.value().attr(attr_name).is_some_and(|v| pat.is_match(v)))
}

pub fn find_all_attr_re<'a>(el: ElementRef<'a>, tagname: &str, attr_name: &str, pat: &Regex) -> Vec<ElementRef<'a>> {
    descendants(el)
        .filter(|e| tag(*e) == tagname && e.value().attr(attr_name).is_some_and(|v| pat.is_match(v)))
        .collect()
}

/// Direct child elements (`find_all(recursive=False)`).
///
/// html5ever always creates a `<head>`; lxml only does when the source has head content. An empty
/// `<head>` is skipped so walks over `<html>`'s children see what BeautifulSoup + lxml sees.
pub fn children<'a>(el: ElementRef<'a>) -> Vec<ElementRef<'a>> {
    el.children()
        .filter_map(ElementRef::wrap)
        .filter(|c| !(tag(*c) == "head" && !c.has_children()))
        .collect()
}

/// `el.find_next_sibling(tag)`.
pub fn next_sibling<'a>(el: ElementRef<'a>, tagname: &str) -> Option<ElementRef<'a>> {
    el.next_siblings().filter_map(ElementRef::wrap).find(|e| tag(*e) == tagname)
}

/// `el.find_parent(pred)`: nearest ancestor element matching.
pub fn parent_by<'a>(el: ElementRef<'a>, pred: impl Fn(ElementRef<'a>) -> bool) -> Option<ElementRef<'a>> {
    el.ancestors().filter_map(ElementRef::wrap).find(|e| pred(*e))
}

/// `el.find_parent("tr")`.
pub fn parent_tag<'a>(el: ElementRef<'a>, tagname: &str) -> Option<ElementRef<'a>> {
    parent_by(el, |e| tag(e) == tagname)
}

/// Everything after `node` in document order (its own descendants first), like BeautifulSoup's
/// `next_elements`.
fn after<'a>(doc_root: ElementRef<'a>, node: NodeId) -> impl Iterator<Item = ego_tree::NodeRef<'a, Node>> {
    let mut seen = false;
    doc_root.descendants().filter(move |n| {
        if seen {
            return true;
        }
        if n.id() == node {
            seen = true;
        }
        false
    })
}

/// `el.find_next(tag)`: first element with this tag after `el` in document order.
pub fn find_next<'a>(doc: &'a Html, el: ElementRef<'a>, tagname: &str) -> Option<ElementRef<'a>> {
    after(doc.root_element(), el.id()).filter_map(ElementRef::wrap).find(|e| tag(*e) == tagname)
}

/// A text node found by [`find_string`].
#[derive(Clone, Copy)]
pub struct TextRef<'a> {
    pub id: NodeId,
    pub text: &'a str,
}

/// `el.find(string=re)`: first text node under `el` that the regex matches (search semantics).
pub fn find_string<'a>(el: ElementRef<'a>, pat: &Regex) -> Option<TextRef<'a>> {
    el.descendants().find_map(|n| match n.value() {
        Node::Text(t) if pat.is_match(t) => Some(TextRef { id: n.id(), text: t }),
        _ => None,
    })
}

/// `node.find_next(string=pred)`: first text node after `node` (document order) satisfying `pred`.
pub fn find_next_string(doc: &Html, node: NodeId, pred: impl Fn(&str) -> bool) -> Option<&str> {
    after(doc.root_element(), node).find_map(|n| match n.value() {
        Node::Text(t) if pred(t) => Some(&**t),
        _ => None,
    })
}

/// `find_next("table")` starting from a text node.
pub fn find_next_from<'a>(doc: &'a Html, node: NodeId, tagname: &str) -> Option<ElementRef<'a>> {
    after(doc.root_element(), node).filter_map(ElementRef::wrap).find(|e| tag(*e) == tagname)
}

/// Parent element of a node (text nodes included).
pub fn parent_el<'a>(doc: &'a Html, node: NodeId) -> Option<ElementRef<'a>> {
    doc.tree.get(node)?.ancestors().find_map(ElementRef::wrap)
}

/// `_table_rows(table)`: header texts of every <th>, and the <tr>s that have a <td>.
pub fn table_rows<'a>(table: ElementRef<'a>) -> (Vec<String>, Vec<ElementRef<'a>>) {
    let headers = find_all(table, &["th"]).into_iter().map(txt).collect();
    let rows = find_all(table, &["tr"]).into_iter().filter(|tr| find(*tr, &["td"]).is_some()).collect();
    (headers, rows)
}

/// Cells (`td`) of a row.
pub fn tds<'a>(tr: ElementRef<'a>) -> Vec<ElementRef<'a>> {
    find_all(tr, &["td"])
}

/// `dict(zip(headers, cells))` as ordered pairs; lookups with [`get`].
pub fn zip_row(headers: &[String], cells: &[String]) -> Vec<(String, String)> {
    headers.iter().cloned().zip(cells.iter().cloned()).collect()
}

/// Python `dict.get` on zipped pairs. Later duplicates win, like a dict built from zip.
pub fn get<'a>(row: &'a [(String, String)], key: &str) -> Option<&'a str> {
    row.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

static MONEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\(?)-?\$?\s*([\d,]+(?:\.\d+)?)").unwrap());

/// `money('$1,250.00')` -> 1250.0 ; '-' / '' -> None ; '($5.00)' -> -5.0
pub fn money(s: Option<&str>) -> Option<f64> {
    let s = s?;
    if s.is_empty() {
        return None;
    }
    let c = MONEY.captures(s)?;
    let v: f64 = c[2].replace(',', "").parse().ok()?;
    if !c[1].is_empty() || s.trim().starts_with("-$") { Some(-v) } else { Some(v) }
}

/// `_id_from(href, "projects")` -> the number after `/projects/`.
pub fn id_from(href: &str, kind: &str) -> Option<i64> {
    let r = Regex::new(&format!(r"/{}/(\d+)", regex::escape(kind))).ok()?;
    r.captures(href)?.get(1)?.as_str().parse().ok()
}

/// Python's `round(x, n)` (correctly rounded, half-to-even on the exact binary value).
pub fn round_n(x: f64, n: usize) -> f64 {
    format!("{x:.n$}").parse().unwrap_or(x)
}

pub fn round2(x: f64) -> f64 {
    round_n(x, 2)
}
