/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */
//! CSS selector matching & specificity resolution powered by Mozilla's `selectors` + `cssparser`.

use cssparser::{Parser, ParserInput, ToCss, Token};
use precomputed_hash::PrecomputedHash;
use selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use selectors::bloom::BloomFilter;
use selectors::context::{
    MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, QuirksMode,
    SelectorCaches,
};
use selectors::matching::{matches_selector_list, ElementSelectorFlags};
use selectors::parser::{NonTSPseudoClass, ParseRelative, PseudoElement, SelectorImpl, SelectorList};
use selectors::OpaqueElement;
use std::borrow::Borrow;
use std::fmt;

#[derive(Clone, Debug, Default, Eq, PartialEq, Hash)]
pub struct CssAtom(pub String);

impl CssAtom {
    fn fnv1a(s: &str) -> u32 {
        let mut h: u32 = 0x811c_9dc5;
        for &b in s.as_bytes() {
            h ^= b as u32;
            h = h.wrapping_mul(0x0100_0193);
        }
        h
    }
}

impl PrecomputedHash for CssAtom {
    fn precomputed_hash(&self) -> u32 {
        Self::fnv1a(&self.0)
    }
}

impl ToCss for CssAtom {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        dest.write_str(&self.0)
    }
}

impl<'a> From<&'a str> for CssAtom {
    fn from(s: &'a str) -> Self {
        Self(s.to_ascii_lowercase())
    }
}

impl Borrow<str> for CssAtom {
    fn borrow(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SimplePseudoClass {}

impl ToCss for SimplePseudoClass {
    fn to_css<W: fmt::Write>(&self, _dest: &mut W) -> fmt::Result {
        Ok(())
    }
}

impl NonTSPseudoClass for SimplePseudoClass {
    type Impl = GeckoSelectorImpl;
    fn is_active_or_hover(&self) -> bool {
        false
    }
    fn is_user_action_state(&self) -> bool {
        false
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SimplePseudoElement {}

impl ToCss for SimplePseudoElement {
    fn to_css<W: fmt::Write>(&self, _dest: &mut W) -> fmt::Result {
        Ok(())
    }
}

impl PseudoElement for SimplePseudoElement {
    type Impl = GeckoSelectorImpl;
}

#[derive(Clone, Debug)]
pub struct GeckoSelectorImpl;

impl SelectorImpl for GeckoSelectorImpl {
    type ExtraMatchingData<'a> = ();
    type AttrValue = CssAtom;
    type Identifier = CssAtom;
    type LocalName = CssAtom;
    type NamespaceUrl = CssAtom;
    type NamespacePrefix = CssAtom;
    type BorrowedNamespaceUrl = str;
    type BorrowedLocalName = str;
    type NonTSPseudoClass = SimplePseudoClass;
    type PseudoElement = SimplePseudoElement;
}

struct SimpleSelectorParser;

impl<'i> selectors::parser::Parser<'i> for SimpleSelectorParser {
    type Impl = GeckoSelectorImpl;
    type Error = selectors::parser::SelectorParseErrorKind<'i>;
}

pub struct CssRule {
    pub selectors: SelectorList<GeckoSelectorImpl>,
    pub fg_color: Option<u32>,
    pub bg_color: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct SimpleElement<'a> {
    pub tag: &'a str,
    pub id: Option<&'a str>,
    pub classes: &'a [String],
    pub is_link: bool,
    pub is_root: bool,
    pub opaque_id: usize,
}

impl<'a> selectors::Element for SimpleElement<'a> {
    type Impl = GeckoSelectorImpl;

    fn opaque(&self) -> OpaqueElement {
        OpaqueElement::new(&self.opaque_id)
    }

    fn parent_element(&self) -> Option<Self> {
        None
    }

    fn parent_node_is_shadow_root(&self) -> bool {
        false
    }

    fn containing_shadow_host(&self) -> Option<Self> {
        None
    }

    fn is_pseudo_element(&self) -> bool {
        false
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        None
    }

    fn next_sibling_element(&self) -> Option<Self> {
        None
    }

    fn first_element_child(&self) -> Option<Self> {
        None
    }

    fn is_html_element_in_html_document(&self) -> bool {
        true
    }

    fn has_local_name(&self, local_name: &str) -> bool {
        self.tag.eq_ignore_ascii_case(local_name)
    }

    fn has_namespace(&self, ns: &str) -> bool {
        ns.is_empty()
    }

    fn is_same_type(&self, other: &Self) -> bool {
        self.tag.eq_ignore_ascii_case(other.tag)
    }

    fn attr_matches(
        &self,
        _ns: &NamespaceConstraint<&CssAtom>,
        local_name: &CssAtom,
        operation: &AttrSelectorOperation<&CssAtom>,
    ) -> bool {
        let val = if local_name.0 == "id" {
            self.id
        } else {
            None
        };
        let Some(v) = val else {
            return false;
        };
        match operation {
            AttrSelectorOperation::Exists => true,
            AttrSelectorOperation::WithValue { value, .. } => {
                v.eq_ignore_ascii_case(&value.0)
            }
        }
    }

    fn match_non_ts_pseudo_class(
        &self,
        _pc: &SimplePseudoClass,
        _context: &mut MatchingContext<GeckoSelectorImpl>,
    ) -> bool {
        false
    }

    fn match_pseudo_element(
        &self,
        _pe: &SimplePseudoElement,
        _context: &mut MatchingContext<GeckoSelectorImpl>,
    ) -> bool {
        false
    }

    fn apply_selector_flags(&self, _flags: ElementSelectorFlags) {}

    fn is_link(&self) -> bool {
        self.is_link
    }

    fn is_html_slot_element(&self) -> bool {
        false
    }

    fn has_id(&self, id: &CssAtom, case_sensitivity: CaseSensitivity) -> bool {
        match self.id {
            Some(eid) => case_sensitivity.eq(eid.as_bytes(), id.0.as_bytes()),
            None => false,
        }
    }

    fn has_class(&self, name: &CssAtom, case_sensitivity: CaseSensitivity) -> bool {
        self.classes
            .iter()
            .any(|c| case_sensitivity.eq(c.as_bytes(), name.0.as_bytes()))
    }

    fn has_custom_state(&self, _name: &CssAtom) -> bool {
        false
    }

    fn imported_part(&self, _name: &CssAtom) -> Option<CssAtom> {
        None
    }

    fn is_part(&self, _name: &CssAtom) -> bool {
        false
    }

    fn is_empty(&self) -> bool {
        false
    }

    fn is_root(&self) -> bool {
        self.is_root
    }

    fn add_element_unique_hashes(&self, _filter: &mut BloomFilter) -> bool {
        false
    }
}

pub fn parse_stylesheet(css: &str) -> Vec<CssRule> {
    let mut rules = Vec::new();
    let mut rest = css;
    while let Some(open) = rest.find('{') {
        let sel_str = rest[..open].trim();
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            break;
        };
        let decl_str = &after_open[..close];
        rest = &after_open[close + 1..];

        let mut sel_input = ParserInput::new(sel_str);
        let mut sel_parser = Parser::new(&mut sel_input);
        let Ok(selectors) = SelectorList::parse(&SimpleSelectorParser, &mut sel_parser, ParseRelative::No) else {
            continue;
        };

        let mut fg_color = None;
        let mut bg_color = None;
        let mut decl_input = ParserInput::new(decl_str);
        let mut decl_parser = Parser::new(&mut decl_input);
        parse_declarations(&mut decl_parser, &mut fg_color, &mut bg_color);

        if fg_color.is_some() || bg_color.is_some() {
            rules.push(CssRule {
                selectors,
                fg_color,
                bg_color,
            });
        }
    }
    rules
}

pub fn resolve_colors(
    rules: &[CssRule],
    tag: &str,
    id: Option<&str>,
    classes: &[String],
    is_link: bool,
    default_fg: u32,
    default_bg: Option<u32>,
) -> (u32, Option<u32>) {
    let elem = SimpleElement {
        tag,
        id,
        classes,
        is_link,
        is_root: tag.eq_ignore_ascii_case("html"),
        opaque_id: 1,
    };
    let mut caches = SelectorCaches::default();
    let mut ctx = MatchingContext::new(
        MatchingMode::Normal,
        None,
        &mut caches,
        QuirksMode::NoQuirks,
        NeedsSelectorFlags::No,
        MatchingForInvalidation::No,
    );
    let mut best_fg: (u32, usize, u32) = (0, 0, default_fg);
    let mut best_bg: (u32, usize, Option<u32>) = (0, 0, default_bg);
    for (order, rule) in rules.iter().enumerate() {
        if matches_selector_list(&rule.selectors, &elem, &mut ctx) {
            let spec = rule
                .selectors
                .slice()
                .iter()
                .map(|s| s.specificity())
                .max()
                .unwrap_or(0);
            if let Some(fg) = rule.fg_color {
                if (spec, order) >= (best_fg.0, best_fg.1) {
                    best_fg = (spec, order, fg);
                }
            }
            if let Some(bg) = rule.bg_color {
                if (spec, order) >= (best_bg.0, best_bg.1) {
                    best_bg = (spec, order, Some(bg));
                }
            }
        }
    }
    (best_fg.2, best_bg.2)
}

fn parse_declarations<'i, 't>(
    block: &mut Parser<'i, 't>,
    fg_color: &mut Option<u32>,
    bg_color: &mut Option<u32>,
) {
    while let Ok(tok) = block.next() {
        let Token::Ident(prop) = tok else {
            continue;
        };
        let prop_lc = prop.to_ascii_lowercase();
        if block.expect_colon().is_err() {
            continue;
        }
        if let Some(argb) = parse_css_color(block) {
            if prop_lc == "background-color" || prop_lc == "background" {
                *bg_color = Some(argb);
            } else if prop_lc == "color" {
                *fg_color = Some(argb);
            }
        }
        while let Ok(t) = block.next() {
            if matches!(t, Token::Semicolon) {
                break;
            }
        }
    }
}

pub fn parse_css_color<'i, 't>(parser: &mut Parser<'i, 't>) -> Option<u32> {
    let tok = parser.next().ok()?.clone();
    match tok {
        Token::IDHash(hex) | Token::Hash(hex) => parse_hex_color(&hex),
        Token::Ident(name) => match name.to_ascii_lowercase().as_str() {
            "white" => Some(0xFFFF_FFFF),
            "black" => Some(0xFF00_0000),
            "red" => Some(0xFFDC_2626),
            "blue" => Some(0xFF25_63EB),
            "green" => Some(0xFF16_A34A),
            "purple" => Some(0xFF7C_3AED),
            "gray" | "grey" => Some(0xFF6B_7280),
            _ => None,
        },
        _ => None,
    }
}

fn parse_hex_color(hex: &str) -> Option<u32> {
    let b = hex.as_bytes();
    if b.len() == 6 {
        let v = u32::from_str_radix(hex, 16).ok()?;
        Some(0xFF00_0000 | v)
    } else if b.len() == 3 {
        let r = u32::from_str_radix(&hex[0..1], 16).ok()? * 17;
        let g = u32::from_str_radix(&hex[1..2], 16).ok()? * 17;
        let bl = u32::from_str_radix(&hex[2..3], 16).ok()? * 17;
        Some(0xFF00_0000 | (r << 16) | (g << 8) | bl)
    } else {
        None
    }
}
