//! roxmltree helpers for OOXML: namespace-agnostic child lookup, `mc:AlternateContent`
//! resolution and attribute parsing that never fails (bad values read as absent).
use roxmltree::{Document, Node};
use std::collections::HashMap;

pub type N<'a> = Node<'a, 'a>;

pub fn parse_options<'i>() -> roxmltree::ParsingOptions<'i> {
    // No DTDs (entity expansion bombs); bounded node count.
    roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: 8_000_000, ..Default::default() }
}

/// Every XML part of a package parsed once; parts that fail to parse are left out.
pub struct Docs<'a> {
    map: HashMap<String, Document<'a>>,
}

impl<'a> Docs<'a> {
    pub fn parse(pkg: &'a crate::opc::Package) -> Docs<'a> {
        let mut map = HashMap::new();
        for (name, text) in pkg.xml_parts() {
            if name.ends_with(".rels") {
                continue;
            }
            if let Ok(doc) = Document::parse_with_options(text, parse_options()) {
                map.insert(name.to_ascii_lowercase(), doc);
            }
        }
        Docs { map }
    }

    pub fn root(&self, part: &str) -> Option<N<'_>> {
        self.map.get(&part.trim_start_matches('/').to_ascii_lowercase()).map(|d| d.root_element())
    }
}

/// Namespace prefixes whose `mc:Choice` branches we understand.
const SUPPORTED: &[&str] = &["p14", "a14", "p15", "a15", "a16", "p16", "asvg", "a", "p", "r", "p188", "a1611"];

fn choice_supported(n: N) -> bool {
    n.attribute("Requires").is_some_and(|req| req.split_whitespace().all(|p| SUPPORTED.contains(&p)))
}

/// Element children with `mc:AlternateContent` replaced by the chosen branch's children.
pub fn kids<'a>(n: N<'a>) -> Vec<N<'a>> {
    let mut out = Vec::new();
    push_kids(n, &mut out, 0);
    out
}

fn push_kids<'a>(n: N<'a>, out: &mut Vec<N<'a>>, depth: u32) {
    for c in n.children().filter(Node::is_element) {
        if c.tag_name().name() == "AlternateContent" && depth < 8 {
            let branch = c
                .children()
                .filter(Node::is_element)
                .find(|b| b.tag_name().name() == "Choice" && choice_supported(*b))
                .or_else(|| c.children().filter(Node::is_element).find(|b| b.tag_name().name() == "Fallback"));
            if let Some(b) = branch {
                push_kids(b, out, depth + 1);
            }
        } else {
            out.push(c);
        }
    }
}

/// First child element with this local name (namespace ignored, AlternateContent resolved).
pub fn child<'a>(n: N<'a>, name: &str) -> Option<N<'a>> {
    if !n.children().any(|c| c.is_element() && c.tag_name().name() == "AlternateContent") {
        return n.children().find(|c| c.is_element() && c.tag_name().name() == name);
    }
    kids(n).into_iter().find(|c| c.tag_name().name() == name)
}

pub fn children<'a>(n: N<'a>, name: &'a str) -> impl Iterator<Item = N<'a>> + 'a {
    kids(n).into_iter().filter(move |c| c.tag_name().name() == name)
}

/// Follows a path of local names: `path(sp, &["spPr", "xfrm", "off"])`.
pub fn path<'a>(n: N<'a>, names: &[&str]) -> Option<N<'a>> {
    let mut cur = n;
    for name in names {
        cur = child(cur, name)?;
    }
    Some(cur)
}

pub fn name<'a>(n: N<'a>) -> &'a str {
    n.tag_name().name()
}

pub fn attr<'a>(n: N<'a>, name: &str) -> Option<&'a str> {
    // Attributes are matched by local name: `r:id` and `id` differ by namespace only.
    n.attributes().find(|a| a.name() == name && a.namespace().is_none()).map(|a| a.value())
}

/// An attribute in a namespace (e.g. `r:embed`), matched by local name and any namespace.
pub fn attr_ns<'a>(n: N<'a>, name: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == name && a.namespace().is_some()).map(|a| a.value())
}

pub fn i64a(n: N, name: &str) -> Option<i64> {
    let v = attr(n, name)?.trim();
    v.parse::<i64>().ok().or_else(|| v.parse::<f64>().ok().filter(|f| f.is_finite()).map(|f| f.clamp(-9.0e15, 9.0e15) as i64))
}

pub fn f64a(n: N, name: &str) -> Option<f64> {
    attr(n, name)?.trim().parse::<f64>().ok().filter(|f| f.is_finite())
}

pub fn boola(n: N, name: &str) -> Option<bool> {
    match attr(n, name)? {
        "1" | "true" | "on" | "t" => Some(true),
        "0" | "false" | "off" | "f" => Some(false),
        _ => None,
    }
}

/// ST_Percentage: "50000" (1/1000 %) or "50%" → 0.5.
pub fn pcta(n: N, name: &str) -> Option<f64> {
    let v = attr(n, name)?.trim();
    if let Some(p) = v.strip_suffix('%') {
        return p.parse::<f64>().ok().filter(|f| f.is_finite()).map(|f| f / 100.0);
    }
    v.parse::<f64>().ok().filter(|f| f.is_finite()).map(|f| f / 100_000.0)
}

/// Text of all descendant `t` elements.
pub fn text_of(n: N) -> String {
    n.descendants().filter(|d| d.is_element() && d.tag_name().name() == "t").filter_map(|d| d.text()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AC: &str = r#"<p:root xmlns:p="urn:p" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:p14="urn:p14" xmlns:p159="urn:p159">
      <mc:AlternateContent><mc:Choice Requires="p159"><p:transition><p:morph/></p:transition></mc:Choice>
      <mc:Fallback><p:transition><p:fade/></p:transition></mc:Fallback></mc:AlternateContent>
      <mc:AlternateContent><mc:Choice Requires="p14"><p:x v="choice"/></mc:Choice><mc:Fallback><p:x v="fallback"/></mc:Fallback></mc:AlternateContent>
    </p:root>"#;

    #[test]
    fn alternate_content_picks_a_supported_branch() {
        let d = Document::parse(AC).unwrap();
        let r = d.root_element();
        let t = child(r, "transition").unwrap();
        assert_eq!(name(kids(t)[0]), "fade", "unknown p159 → fallback");
        assert_eq!(attr(child(r, "x").unwrap(), "v"), Some("choice"));
    }

    #[test]
    fn attributes_never_fail() {
        let d = Document::parse(r#"<a x="12" y="1.5e3" z="abc" p="50%" q="25000" b="1"/>"#).unwrap();
        let n = d.root_element();
        assert_eq!(i64a(n, "x"), Some(12));
        assert_eq!(i64a(n, "y"), Some(1500));
        assert_eq!(i64a(n, "z"), None);
        assert_eq!(pcta(n, "p"), Some(0.5));
        assert_eq!(pcta(n, "q"), Some(0.25));
        assert_eq!(boola(n, "b"), Some(true));
    }

    #[test]
    fn dtd_is_rejected() {
        let bomb = r#"<?xml version="1.0"?><!DOCTYPE l [<!ENTITY a "aaaa"><!ENTITY b "&a;&a;">]><l>&b;</l>"#;
        assert!(Document::parse_with_options(bomb, parse_options()).is_err());
    }
}
