/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */
//! CSS selector matching, cascade & style resolution powered by Mozilla's `selectors` + `cssparser`.

use cssparser::{Parser, ParserInput, ToCss, Token};
use precomputed_hash::PrecomputedHash;
use selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use selectors::bloom::BloomFilter;
use selectors::context::{
    MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, QuirksMode,
    SelectorCaches,
};
use selectors::matching::{matches_selector, ElementSelectorFlags};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayMode {
    Block,
    Flex,
    Grid,
    Table,
    None,
}

#[derive(Clone, Copy, Debug)]
pub struct ComputedStyle {
    pub fg_color: u32,
    pub bg_color: Option<u32>,
    pub border_color: Option<u32>,
    pub border_width: i32,
    pub border_radius: i32,
    pub padding: i32,
    pub margin_top: i32,
    pub margin_bottom: i32,
    pub gap: i32,
    pub font_bold: bool,
    pub text_center: bool,
    pub display: DisplayMode,
    pub display_none: bool,
}

impl ComputedStyle {
    pub fn with_defaults(fg: u32, bg: Option<u32>, bold: bool) -> Self {
        Self {
            fg_color: fg,
            bg_color: bg,
            border_color: None,
            border_width: 0,
            border_radius: 0,
            padding: 0,
            margin_top: 0,
            margin_bottom: 0,
            gap: 8,
            font_bold: bold,
            text_center: false,
            display: DisplayMode::Block,
            display_none: false,
        }
    }
}

#[derive(Default)]
struct RuleDeclarations {
    fg_color: Option<u32>,
    bg_color: Option<u32>,
    border_color: Option<u32>,
    border_width: Option<i32>,
    border_radius: Option<i32>,
    padding: Option<i32>,
    margin_top: Option<i32>,
    margin_bottom: Option<i32>,
    gap: Option<i32>,
    font_bold: Option<bool>,
    text_center: Option<bool>,
    display: Option<DisplayMode>,
    display_none: Option<bool>,
}

impl RuleDeclarations {
    fn has_any(&self) -> bool {
        self.fg_color.is_some()
            || self.bg_color.is_some()
            || self.border_color.is_some()
            || self.border_width.is_some()
            || self.border_radius.is_some()
            || self.padding.is_some()
            || self.margin_top.is_some()
            || self.margin_bottom.is_some()
            || self.gap.is_some()
            || self.font_bold.is_some()
            || self.text_center.is_some()
            || self.display.is_some()
            || self.display_none.is_some()
    }
}

pub struct CssRule {
    pub selectors: SelectorList<GeckoSelectorImpl>,
    decls: RuleDeclarations,
}

#[derive(Copy, Clone, Debug)]
pub struct SimpleElement<'a> {
    pub tag: &'a str,
    pub id: Option<&'a str>,
    pub classes: &'a [String],
    pub is_link: bool,
    pub is_root: bool,
    pub is_empty: bool,
    pub opaque_id: usize,
    pub parent: Option<&'a SimpleElement<'a>>,
}

impl<'a> selectors::Element for SimpleElement<'a> {
    type Impl = GeckoSelectorImpl;

    fn opaque(&self) -> OpaqueElement {
        OpaqueElement::new(&self.opaque_id)
    }

    fn parent_element(&self) -> Option<Self> {
        self.parent.copied()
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
            AttrSelectorOperation::WithValue { value, .. } => v.eq_ignore_ascii_case(&value.0),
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
        self.is_empty
    }

    fn is_root(&self) -> bool {
        self.is_root
    }

    fn add_element_unique_hashes(&self, _filter: &mut BloomFilter) -> bool {
        false
    }
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let bytes = css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push(' ');
        } else {
            let ch = css[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

pub fn parse_stylesheet(css: &str) -> Vec<CssRule> {
    let cleaned = strip_css_comments(css);
    let mut rules = Vec::new();
    parse_rule_stream(&cleaned, &mut rules);
    rules
}

fn parse_rule_stream(src: &str, rules: &mut Vec<CssRule>) {
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut sel_start = 0;

    while i < bytes.len() {
        if bytes[i] == b'{' {
            let header = src[sel_start..i].trim();
            // Find matching closing brace accounting for nested blocks & quotes
            let mut depth = 1usize;
            let mut j = i + 1;
            let mut in_quote: Option<u8> = None;
            while j < bytes.len() && depth > 0 {
                let b = bytes[j];
                if let Some(q) = in_quote {
                    if b == b'\\' {
                        j += 2;
                        continue;
                    }
                    if b == q {
                        in_quote = None;
                    }
                } else {
                    match b {
                        b'\'' | b'"' => in_quote = Some(b),
                        b'{' => depth += 1,
                        b'}' => depth -= 1,
                        _ => {}
                    }
                }
                j += 1;
            }
            let body_end = if depth == 0 { j - 1 } else { bytes.len() };
            let body = &src[i + 1..body_end];

            if header.starts_with('@') {
                // Recurse into @media / @supports blocks, skip @keyframes/@font-face
                let h_lc = header.to_ascii_lowercase();
                if h_lc.starts_with("@media") || h_lc.starts_with("@supports") {
                    parse_rule_stream(body, rules);
                }
            } else if !header.is_empty() {
                let mut sel_input = ParserInput::new(header);
                let mut sel_parser = Parser::new(&mut sel_input);
                if let Ok(selectors) =
                    SelectorList::parse(&SimpleSelectorParser, &mut sel_parser, ParseRelative::No)
                {
                    let mut decls = RuleDeclarations::default();
                    let mut decl_input = ParserInput::new(body);
                    let mut decl_parser = Parser::new(&mut decl_input);
                    parse_declarations(&mut decl_parser, &mut decls);
                    if decls.has_any() {
                        rules.push(CssRule { selectors, decls });
                    }
                }
            }

            i = j;
            sel_start = i;
        } else {
            if bytes[i] == b';' && bytes[sel_start..i].iter().all(|&c| c.is_ascii_whitespace() || c == b'@') {
                sel_start = i + 1;
            }
            i += 1;
        }
    }
}

pub fn resolve_style(
    rules: &[CssRule],
    elem: &SimpleElement<'_>,
    defaults: ComputedStyle,
) -> ComputedStyle {
    let mut caches = SelectorCaches::default();
    let mut ctx = MatchingContext::new(
        MatchingMode::Normal,
        None,
        &mut caches,
        QuirksMode::NoQuirks,
        NeedsSelectorFlags::No,
        MatchingForInvalidation::No,
    );

    let mut out = defaults;
    let mut fg_key = (0u32, 0usize);
    let mut bg_key = (0u32, 0usize);
    let mut bd_key = (0u32, 0usize);
    let mut bw_key = (0u32, 0usize);
    let mut pad_key = (0u32, 0usize);
    let mut mt_key = (0u32, 0usize);
    let mut mb_key = (0u32, 0usize);
    let mut br_key = (0u32, 0usize);
    let mut gap_key = (0u32, 0usize);
    let mut bold_key = (0u32, 0usize);
    let mut ta_key = (0u32, 0usize);
    let mut disp_key = (0u32, 0usize);

    for (order, rule) in rules.iter().enumerate() {
        let mut matched_spec: Option<u32> = None;
        for sel in rule.selectors.slice() {
            if matches_selector(sel, 0, None, elem, &mut ctx) {
                let sp = sel.specificity();
                matched_spec = Some(matched_spec.map_or(sp, |cur| cur.max(sp)));
            }
        }
        let Some(spec) = matched_spec else {
            continue;
        };
        let key = (spec, order + 1);
        if let Some(v) = rule.decls.fg_color {
            if key >= fg_key {
                fg_key = key;
                out.fg_color = v;
            }
        }
        if let Some(v) = rule.decls.bg_color {
            if key >= bg_key {
                bg_key = key;
                out.bg_color = Some(v);
            }
        }
        if let Some(v) = rule.decls.border_color {
            if key >= bd_key {
                bd_key = key;
                out.border_color = Some(v);
            }
        }
        if let Some(v) = rule.decls.border_width {
            if key >= bw_key {
                bw_key = key;
                out.border_width = v;
            }
        }
        if let Some(v) = rule.decls.padding {
            if key >= pad_key {
                pad_key = key;
                out.padding = v;
            }
        }
        if let Some(v) = rule.decls.margin_top {
            if key >= mt_key {
                mt_key = key;
                out.margin_top = v;
            }
        }
        if let Some(v) = rule.decls.margin_bottom {
            if key >= mb_key {
                mb_key = key;
                out.margin_bottom = v;
            }
        }
        if let Some(v) = rule.decls.border_radius {
            if key >= br_key {
                br_key = key;
                out.border_radius = v;
            }
        }
        if let Some(v) = rule.decls.gap {
            if key >= gap_key {
                gap_key = key;
                out.gap = v;
            }
        }
        if let Some(v) = rule.decls.font_bold {
            if key >= bold_key {
                bold_key = key;
                out.font_bold = v;
            }
        }
        if let Some(v) = rule.decls.text_center {
            if key >= ta_key {
                ta_key = key;
                out.text_center = v;
            }
        }
        if let Some(v) = rule.decls.display {
            if key >= disp_key {
                disp_key = key;
                out.display = v;
                out.display_none = v == DisplayMode::None;
            }
        }
        if let Some(v) = rule.decls.display_none {
            if key >= disp_key {
                disp_key = key;
                out.display_none = v;
            }
        }
    }
    out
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
        is_empty: false,
        opaque_id: 1,
        parent: None,
    };
    let st = resolve_style(rules, &elem, ComputedStyle::with_defaults(default_fg, default_bg, false));
    (st.fg_color, st.bg_color)
}

fn parse_declarations<'i, 't>(block: &mut Parser<'i, 't>, decls: &mut RuleDeclarations) {
    while let Ok(tok) = block.next() {
        let Token::Ident(prop) = tok else {
            continue;
        };
        let prop_lc = prop.to_ascii_lowercase();
        if block.expect_colon().is_ok() {
            match prop_lc.as_str() {
                "color" => {
                    if let Some(c) = parse_css_color(block) {
                        decls.fg_color = Some(c);
                    }
                }
                "background-color" | "background" => {
                    if let Some(c) = parse_css_color(block) {
                        decls.bg_color = Some(c);
                    }
                }
                "border-color" => {
                    if let Some(c) = parse_css_color(block) {
                        decls.border_color = Some(c);
                    }
                }
                "border" => {
                    if let Some(px) = parse_px_value(block) {
                        decls.border_width = Some(px.clamp(0, 8));
                    }
                    while let Ok(t) = block.next() {
                        match t {
                            Token::Semicolon => return,
                            Token::IDHash(_) | Token::Hash(_) | Token::Ident(_) | Token::Function(_) => {
                                if let Some(c) = parse_token_color(t) {
                                    decls.border_color = Some(c);
                                }
                            }
                            _ => {}
                        }
                    }
                    continue;
                }
                "border-radius" => {
                    if let Some(px) = parse_px_value(block) {
                        decls.border_radius = Some(px.clamp(0, 24));
                    }
                }
                "gap" => {
                    if let Some(px) = parse_px_value(block) {
                        decls.gap = Some(px.clamp(0, 48));
                    }
                }
                "padding" => {
                    if let Some(px) = parse_px_value(block) {
                        decls.padding = Some(px.clamp(0, 48));
                    }
                }
                "margin-top" => {
                    if let Some(px) = parse_px_value(block) {
                        decls.margin_top = Some(px.clamp(0, 48));
                    }
                }
                "margin-bottom" => {
                    if let Some(px) = parse_px_value(block) {
                        decls.margin_bottom = Some(px.clamp(0, 48));
                    }
                }
                "margin" => {
                    if let Some(px) = parse_px_value(block) {
                        let clamped = px.clamp(0, 48);
                        decls.margin_top = Some(clamped);
                        decls.margin_bottom = Some(clamped);
                    }
                }
                "font-weight" => {
                    if let Ok(t) = block.next() {
                        match t {
                            Token::Ident(v) => {
                                let l = v.to_ascii_lowercase();
                                decls.font_bold = Some(l == "bold" || l == "bolder");
                            }
                            Token::Number { int_value: Some(n), .. } => {
                                decls.font_bold = Some(*n >= 600);
                            }
                            _ => {}
                        }
                    }
                }
                "text-align" => {
                    if let Ok(Token::Ident(v)) = block.next() {
                        decls.text_center = Some(v.eq_ignore_ascii_case("center"));
                    }
                }
                "display" => {
                    if let Ok(Token::Ident(v)) = block.next() {
                        let mode = match v.to_ascii_lowercase().as_str() {
                            "none" => DisplayMode::None,
                            "flex" | "inline-flex" => DisplayMode::Flex,
                            "grid" | "inline-grid" => DisplayMode::Grid,
                            "table" => DisplayMode::Table,
                            _ => DisplayMode::Block,
                        };
                        decls.display = Some(mode);
                        decls.display_none = Some(mode == DisplayMode::None);
                    }
                }
                _ => {}
            }
        }
        while let Ok(t) = block.next() {
            if matches!(t, Token::Semicolon) {
                break;
            }
        }
    }
}

fn parse_px_value<'i, 't>(parser: &mut Parser<'i, 't>) -> Option<i32> {
    match parser.next().ok()? {
        Token::Dimension { value, unit, .. } if unit.eq_ignore_ascii_case("px") => {
            Some((*value as i32).max(0))
        }
        Token::Number { value, .. } if *value == 0.0 => Some(0),
        _ => None,
    }
}

fn parse_token_color(tok: &Token<'_>) -> Option<u32> {
    match tok {
        Token::IDHash(hex) | Token::Hash(hex) => parse_hex_color(hex),
        Token::Ident(name) => parse_named_color(name),
        _ => None,
    }
}

pub fn parse_css_color<'i, 't>(parser: &mut Parser<'i, 't>) -> Option<u32> {
    let tok = parser.next().ok()?.clone();
    match tok {
        Token::IDHash(hex) | Token::Hash(hex) => parse_hex_color(&hex),
        Token::Ident(name) => parse_named_color(&name),
        Token::Function(name) if name.eq_ignore_ascii_case("rgb") || name.eq_ignore_ascii_case("rgba") => {
            parser
                .parse_nested_block(|args| -> Result<u32, cssparser::ParseError<'i, ()>> {
                    let r = parse_channel(args)?;
                    let _ = args.try_parse(|p| p.expect_comma());
                    let g = parse_channel(args)?;
                    let _ = args.try_parse(|p| p.expect_comma());
                    let b = parse_channel(args)?;
                    let a = if args.try_parse(|p| p.expect_comma()).is_ok()
                        || args.try_parse(|p| p.expect_delim('/')).is_ok()
                    {
                        match args.next() {
                            Ok(Token::Number { value, .. }) => ((*value * 255.0).clamp(0.0, 255.0)) as u32,
                            Ok(Token::Percentage { unit_value, .. }) => {
                                ((*unit_value * 255.0).clamp(0.0, 255.0)) as u32
                            }
                            _ => 255,
                        }
                    } else {
                        255
                    };
                    Ok((a << 24) | (r << 16) | (g << 8) | b)
                })
                .ok()
        }
        _ => None,
    }
}

fn parse_channel<'i, 't>(p: &mut Parser<'i, 't>) -> Result<u32, cssparser::ParseError<'i, ()>> {
    let tok = p.next()?.clone();
    match tok {
        Token::Number { value, .. } => Ok((value.clamp(0.0, 255.0)) as u32),
        Token::Percentage { unit_value, .. } => Ok(((unit_value * 255.0).clamp(0.0, 255.0)) as u32),
        _ => Err(p.new_unexpected_token_error(tok)),
    }
}

fn parse_named_color(name: &str) -> Option<u32> {
    match name.to_ascii_lowercase().as_str() {
        "white" => Some(0xFFFF_FFFF),
        "black" => Some(0xFF00_0000),
        "red" => Some(0xFFDC_2626),
        "blue" => Some(0xFF25_63EB),
        "green" => Some(0xFF16_A34A),
        "purple" => Some(0xFF7C_3AED),
        "gray" | "grey" => Some(0xFF6B_7280),
        "silver" => Some(0xFFC0_C0C0),
        "navy" => Some(0xFF1E_3A8A),
        "teal" => Some(0xFF0D_9488),
        "orange" => Some(0xFFEA_580C),
        "yellow" => Some(0xFFEA_B308),
        "cyan" | "aqua" => Some(0xFF06_B6D4),
        "magenta" | "fuchsia" => Some(0xFFD9_46EF),
        "transparent" => Some(0x0000_0000),
        _ => None,
    }
}

fn parse_hex_color(hex: &str) -> Option<u32> {
    let b = hex.as_bytes();
    if b.len() == 6 {
        let v = u32::from_str_radix(hex, 16).ok()?;
        Some(0xFF00_0000 | v)
    } else if b.len() == 8 {
        let rgb = u32::from_str_radix(&hex[0..6], 16).ok()?;
        let a = u32::from_str_radix(&hex[6..8], 16).ok()?;
        Some((a << 24) | rgb)
    } else if b.len() == 3 {
        let r = u32::from_str_radix(&hex[0..1], 16).ok()? * 17;
        let g = u32::from_str_radix(&hex[1..2], 16).ok()? * 17;
        let bl = u32::from_str_radix(&hex[2..3], 16).ok()? * 17;
        Some(0xFF00_0000 | (r << 16) | (g << 8) | bl)
    } else {
        None
    }
}
