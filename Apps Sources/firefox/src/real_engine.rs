//! Real HTML/CSS layout + paint engine for PurpleOS / Aegis64.
//!
//! Pipeline: html5ever (HTML5 parse) -> simple CSS cascade -> taffy (layout)
//! -> tiny-skia (2D paint) + ab_glyph (vector text).
//!
//! This module is deliberately self-contained (no OS calls) so it can be unit
//! tested on the host and then linked into the `firefox` app.

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use html5ever::tendril::TendrilSink;
use html5ever::{parse_document, ParseOpts};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use taffy::{
    AlignItems, AvailableSpace, Dimension, Display, FlexDirection, JustifyContent, LengthPercentage,
    LengthPercentageAuto, NodeId, Size, Style, TaffyTree,
};
use tiny_skia::{Color, Paint, Path, PathBuilder, Pixmap, Rect as SkRect, Shader, Stroke, Transform};

// ---------------------------------------------------------------------------
// Public page object
// ---------------------------------------------------------------------------

#[allow(dead_code)]
pub struct RealPage {
    pub title: String,
    rules: Vec<CssRule>,
    root: StyledNode,
    page_bg: u32,
    layout_width: f32,
    laid: Vec<LaidOut>,
    content_height: f32,
    /// Clickable link boxes in page coordinates (before scrolling).
    pub links: Vec<LinkRect>,
}

/// A clickable region produced from an inline `<a href>` run.
#[derive(Clone, Debug)]
pub struct LinkRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub href: String,
}

impl RealPage {
    pub fn parse(html: &str) -> Option<RealPage> {
        let dom: RcDom = parse_document(RcDom::default(), ParseOpts::default())
            .from_utf8()
            .read_from(&mut html.as_bytes())
            .ok()?;

        let title = find_title(&dom.document).unwrap_or_default();
        let css = collect_styles(&dom.document);
        let rules = parse_stylesheet(&css);

        let body = find_body(&dom.document).unwrap_or_else(|| dom.document.clone());
        let body_style = compute_style(&body, &rules);
        let body_node = build_block(&body, &rules, &body_style);
        let page_bg = body_node.style.background.unwrap_or(0xFFFF_FFFF);

        Some(RealPage {
            title,
            rules,
            root: body_node,
            page_bg,
            layout_width: -1.0,
            laid: Vec::new(),
            content_height: 0.0,
            links: Vec::new(),
        })
    }

    pub fn content_height(&self) -> f32 {
        self.content_height
    }

    pub fn background(&self) -> u32 {
        self.page_bg
    }

    pub fn ensure_layout(&mut self, width: f32, font: Option<&FontVec>) {
        if width <= 0.0 {
            return;
        }
        if (self.layout_width - width).abs() < 0.5 && !self.laid.is_empty() {
            return;
        }
        self.layout_width = width;

        let mut tree: TaffyTree<TextCtx> = TaffyTree::new();
        let built = build_taffy(&self.root, &mut tree);

        let mut laid = Vec::new();
        tree.compute_layout_with_measure(
            built.id,
            Size {
                width: AvailableSpace::Definite(width),
                height: AvailableSpace::Definite(100_000.0),
            },
            |inputs, _node_id, node_context, style| {
                let ctx = node_context.as_deref();
                taffy::compute_leaf_layout(inputs, style, |_, _| 0.0, |known, avail| {
                    measure_text(known, avail, ctx, font, width)
                })
            },
        )
        .ok();

        let root_layout = tree.layout(built.id).ok();
        self.content_height = root_layout.map(|l| l.size.height).unwrap_or(0.0).max(1.0);
        let mut links = Vec::new();
        collect_laid(&self.root, &built, &tree, 0.0, 0.0, font, &mut laid, &mut links);
        self.laid = laid;
        self.links = merge_links(links);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &self,
        pixels: &mut [u32],
        win_w: usize,
        win_h: usize,
        viewport_x: i32,
        viewport_y: i32,
        viewport_w: i32,
        viewport_h: i32,
        scroll_y: i32,
        font: Option<&FontVec>,
    ) {
        if viewport_w <= 0 || viewport_h <= 0 {
            return;
        }
        let vw = viewport_w.min(win_w as i32 - viewport_x.max(0)).max(1) as u32;
        let vh = viewport_h.min(win_h as i32 - viewport_y.max(0)).max(1) as u32;
        let Some(mut pm) = Pixmap::new(vw, vh) else {
            return;
        };
        let bg = argb_color(self.page_bg, 1.0);
        pm.fill(bg);

        for n in &self.laid {
            let ny = n.y - scroll_y as f32;
            if ny + n.h < 0.0 || ny > vh as f32 {
                continue;
            }
            if let Some(bgc) = n.background {
                fill_box(&mut pm, n.x, ny, n.w, n.h, n.radius, bgc);
            }
            if n.border > 0.0 {
                stroke_box(&mut pm, n.x, ny, n.w, n.h, n.radius, n.border, n.border_color);
            }
        }

        if let Some(font_ref) = font {
            for n in &self.laid {
                if n.text_lines.is_empty() {
                    continue;
                }
                let line_h = n.font_size * LINE_HEIGHT;
                let scaled = font_ref.as_scaled(PxScale::from(n.font_size));
                let ascent = scaled.ascent();
                let mut baseline = n.text_y - scroll_y as f32 + ascent;
                for line in &n.text_lines {
                    if baseline + line_h >= 0.0 && baseline - ascent <= vh as f32 {
                        let line_w = measure_line(font_ref, n.font_size, line);
                        let mut pen_x = n.text_x;
                        match n.align {
                            TextAlign::Center => pen_x += ((n.text_w - line_w) / 2.0).max(0.0),
                            TextAlign::Right => pen_x += (n.text_w - line_w).max(0.0),
                            TextAlign::Left => {}
                        }
                        draw_text(
                            &mut pm,
                            font_ref,
                            n.font_size,
                            pen_x,
                            baseline,
                            line,
                            n.color,
                            n.bold,
                        );
                    }
                    baseline += line_h;
                }
            }
        }

        blit_pixmap(&pm, pixels, win_w, win_h, viewport_x, viewport_y, vh as i32);
    }
}

// ---------------------------------------------------------------------------
// Styled tree
// ---------------------------------------------------------------------------

const LINE_HEIGHT: f32 = 1.38;

#[derive(Clone, Copy, Default)]
struct Edges {
    top: f32,
    right: f32,
    bottom: f32,
    left: f32,
}

impl Edges {
    fn all(v: f32) -> Self {
        Self { top: v, right: v, bottom: v, left: v }
    }
    fn vh(v: f32, h: f32) -> Self {
        Self { top: v, right: h, bottom: v, left: h }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DisplayKind {
    Block,
    Flex,
    None,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone)]
struct ComputedStyle {
    color: u32,
    background: Option<u32>,
    font_size: f32,
    bold: bool,
    padding: Edges,
    margin: Edges,
    border: f32,
    border_color: u32,
    radius: f32,
    display: DisplayKind,
    text_align: TextAlign,
    width: Option<Len>,
    height: Option<Len>,
    max_width: Option<Len>,
    gap: f32,
}

#[derive(Clone, Copy)]
enum Len {
    Px(f32),
    Pct(f32),
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self {
            color: 0xFF1B_1B1B,
            background: None,
            font_size: 16.0,
            bold: false,
            padding: Edges::default(),
            margin: Edges::default(),
            border: 0.0,
            border_color: 0xFF88_8888,
            radius: 0.0,
            display: DisplayKind::Block,
            text_align: TextAlign::Left,
            width: None,
            height: None,
            max_width: None,
            gap: 0.0,
        }
    }
}

struct StyledNode {
    tag: String,
    text: Option<String>,
    /// Inline anchors in this text run: (start char, end char, href).
    links: Vec<(usize, usize, String)>,
    style: ComputedStyle,
    children: Vec<StyledNode>,
}

fn default_style(tag: &str) -> ComputedStyle {
    let mut s = ComputedStyle::default();
    match tag {
        "body" => {
            s.margin = Edges::all(8.0);
        }
        "h1" => {
            s.font_size = 32.0;
            s.bold = true;
            s.margin = Edges::vh(14.0, 0.0);
        }
        "h2" => {
            s.font_size = 24.0;
            s.bold = true;
            s.margin = Edges::vh(12.0, 0.0);
        }
        "h3" => {
            s.font_size = 20.0;
            s.bold = true;
            s.margin = Edges::vh(10.0, 0.0);
        }
        "h4" | "h5" | "h6" => {
            s.font_size = 17.0;
            s.bold = true;
            s.margin = Edges::vh(8.0, 0.0);
        }
        "p" => {
            s.margin = Edges::vh(8.0, 0.0);
        }
        "ul" | "ol" => {
            s.margin = Edges::vh(8.0, 0.0);
            s.padding.left = 26.0;
        }
        "li" => {
            s.margin = Edges::vh(2.0, 0.0);
            s.display = DisplayKind::Block;
        }
        "a" => {
            s.color = 0xFF00_60DF;
        }
        "code" | "pre" => {
            s.font_size = 14.0;
            s.background = Some(0xFFF3_F3F3);
            s.padding = Edges::all(4.0);
        }
        "blockquote" => {
            s.margin = Edges::vh(8.0, 14.0);
            s.padding.left = 12.0;
            s.border = 3.0;
            s.border_color = 0xFFCC_CCCC;
        }
        "hr" => {
            s.border = 1.0;
            s.border_color = 0xFFCC_CCCC;
            s.margin = Edges::vh(8.0, 0.0);
        }
        "button" => {
            s.background = Some(0xFFE6_E6E6);
            s.padding = Edges::vh(4.0, 12.0);
            s.border = 1.0;
            s.border_color = 0xFF99_9999;
            s.display = DisplayKind::Block;
        }
        _ => {}
    }
    s
}

fn build_block(handle: &Handle, rules: &[CssRule], inherited: &ComputedStyle) -> StyledNode {
    let (tag, id, classes, style_attr, href) = element_info(handle);
    let mut style = if tag.is_empty() {
        inherited.clone()
    } else {
        let mut s = default_style(&tag);
        s.color = inherited.color;
        apply_rules(&mut s, rules, &tag, id.as_deref(), &classes);
        if let Some(attr) = style_attr {
            apply_declarations(&mut s, &parse_declarations(&attr));
        }
        s
    };

    if tag == "a" {
        if let Some(h) = href {
            let _ = h; // links are visual-only in this slice
        }
    }

    let mut children = Vec::new();
    let mut text_buf = String::new();
    let mut pending_links: Vec<String> = Vec::new();
    let text_style = style.clone();

    for child in handle.children.borrow().iter() {
        match &child.data {
            NodeData::Text { contents } => {
                text_buf.push_str(&contents.borrow());
            }
            NodeData::Element { name, .. } => {
                let ctag = name.local.to_string().to_ascii_lowercase();
                match ctag.as_str() {
                    "script" | "style" | "head" | "title" | "meta" | "link" | "noscript" => {}
                    "br" => text_buf.push(' '),
                    "img" => {
                        flush_text(&mut children, &mut text_buf, &text_style, &mut pending_links);
                        if let Some(mut img) = build_img(child) {
                            img.style.color = style.color;
                            children.push(img);
                        }
                    }
                    t if is_block_tag(t) => {
                        flush_text(&mut children, &mut text_buf, &text_style, &mut pending_links);
                        let child_style = compute_style(child, rules);
                        children.push(build_block(child, rules, &child_style));
                    }
                    _ => {
                        // Inline element: fold its text into the current run,
                        // remembering any anchors for hit-testing.
                        collect_inline_run(child, &mut text_buf, &mut pending_links);
                    }
                }
            }
            NodeData::Comment { .. } | NodeData::Doctype { .. } | NodeData::ProcessingInstruction { .. } => {}
            _ => {}
        }
    }
    flush_text(&mut children, &mut text_buf, &text_style, &mut pending_links);

    // Empty text-only nodes are fine; remove invisible empty blocks.
    if tag.is_empty() {
        style = inherited.clone();
    }

    StyledNode { tag, text: None, links: Vec::new(), style, children }
}

fn flush_text(
    children: &mut Vec<StyledNode>,
    buf: &mut String,
    style: &ComputedStyle,
    links: &mut Vec<String>,
) {
    let raw = collapse_ws(buf);
    buf.clear();
    let hrefs = core::mem::take(links);
    if raw.is_empty() {
        return;
    }
    // Extract exact anchor ranges from \u{1} ... \u{2} markers. The markers
    // survive whitespace collapsing, so offsets index the cleaned text.
    let mut text = String::with_capacity(raw.len());
    let mut ranges: Vec<(usize, usize, String)> = Vec::new();
    let mut href_idx = 0usize;
    let mut open: Option<usize> = None;
    let mut char_pos = 0usize;
    for ch in raw.chars() {
        match ch {
            '\u{1}' => open = Some(char_pos),
            '\u{2}' => {
                if let Some(start) = open.take() {
                    if char_pos > start {
                        if let Some(href) = hrefs.get(href_idx) {
                            ranges.push((start, char_pos, href.clone()));
                        }
                    }
                }
                href_idx += 1;
            }
            _ => {
                text.push(ch);
                char_pos += 1;
            }
        }
    }
    if text.is_empty() {
        return;
    }
    children.push(StyledNode {
        tag: String::from("#text"),
        text: Some(text),
        links: ranges,
        style: style.clone(),
        children: Vec::new(),
    });
}

fn build_img(handle: &Handle) -> Option<StyledNode> {
    let (_, _, _, _, _) = element_info(handle);
    let mut style = ComputedStyle::default();
    style.background = Some(0xFFE0_E0E0);
    style.width = Some(Len::Px(140.0));
    style.height = Some(Len::Px(90.0));
    style.margin = Edges::vh(6.0, 0.0);
    Some(StyledNode {
        tag: String::from("img"),
        text: Some(String::from("[image]")),
        links: Vec::new(),
        style,
        children: Vec::new(),
    })
}

fn collect_inline_text(handle: &Handle, out: &mut String) {
    let mut ignored = Vec::new();
    collect_inline_run(handle, out, &mut ignored);
}

fn collect_inline_run(handle: &Handle, out: &mut String, links: &mut Vec<String>) {
    match &handle.data {
        NodeData::Text { contents } => out.push_str(&contents.borrow()),
        NodeData::Element { name, .. } => {
            let tag = name.local.to_string().to_ascii_lowercase();
            if matches!(tag.as_str(), "script" | "style") {
                return;
            }
            if tag == "br" {
                out.push(' ');
            }
            if tag == "a" {
                let (_, _, _, _, href) = element_info(handle);
                if let Some(href) = href {
                    out.push('\u{1}');
                    links.push(href);
                    for c in handle.children.borrow().iter() {
                        collect_inline_run(c, out, links);
                    }
                    out.push('\u{2}');
                    return;
                }
            }
            for c in handle.children.borrow().iter() {
                collect_inline_run(c, out, links);
            }
        }
        _ => {
            for c in handle.children.borrow().iter() {
                collect_inline_run(c, out, links);
            }
        }
    }
}

fn collect_raw_text(handle: &Handle, out: &mut String) {
    match &handle.data {
        NodeData::Text { contents } => out.push_str(&contents.borrow()),
        _ => {
            for c in handle.children.borrow().iter() {
                collect_raw_text(c, out);
            }
        }
    }
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
            }
            prev_space = true;
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

fn element_info(handle: &Handle) -> (String, Option<String>, Vec<String>, Option<String>, Option<String>) {
    let NodeData::Element { name, attrs, .. } = &handle.data else {
        return (String::new(), None, Vec::new(), None, None);
    };
    let tag = name.local.to_string().to_ascii_lowercase();
    let mut id = None;
    let mut classes = Vec::new();
    let mut style = None;
    let mut href = None;
    for a in attrs.borrow().iter() {
        let key = a.name.local.to_string().to_ascii_lowercase();
        let val = a.value.to_string();
        match key.as_str() {
            "id" => id = Some(val),
            "class" => classes.extend(val.split_whitespace().map(|s| s.to_string())),
            "style" => style = Some(val),
            "href" => href = Some(val),
            _ => {}
        }
    }
    (tag, id, classes, style, href)
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "html"
            | "body"
            | "div"
            | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "li"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "nav"
            | "main"
            | "form"
            | "blockquote"
            | "pre"
            | "table"
            | "thead"
            | "tbody"
            | "tr"
            | "td"
            | "th"
            | "dl"
            | "dt"
            | "dd"
            | "figure"
            | "figcaption"
            | "hr"
            | "address"
            | "aside"
    )
}

// ---------------------------------------------------------------------------
// CSS
// ---------------------------------------------------------------------------

struct CssRule {
    selector: SimpleSelector,
    specificity: u32,
    decls: Vec<(String, String)>,
}

struct SimpleSelector {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    universal: bool,
}

impl SimpleSelector {
    fn specificity(&self) -> u32 {
        let mut n = if self.id.is_some() { 100 } else { 0 };
        n += self.classes.len() as u32 * 10;
        if self.tag.is_some() {
            n += 1;
        }
        n
    }

    fn matches(&self, tag: &str, id: Option<&str>, classes: &[String]) -> bool {
        if let Some(t) = &self.tag {
            if t != tag {
                return false;
            }
        }
        if let Some(i) = &self.id {
            if Some(i.as_str()) != id {
                return false;
            }
        }
        for c in &self.classes {
            if !classes.iter().any(|x| x == c) {
                return false;
            }
        }
        if !self.universal && self.tag.is_none() && self.id.is_none() && self.classes.is_empty() {
            return false;
        }
        true
    }
}

fn parse_stylesheet(css: &str) -> Vec<CssRule> {
    let mut rules = Vec::new();
    let mut rest = strip_comments(css);
    loop {
        let Some(open) = rest.find('{') else { break };
        let header = rest[..open].trim().to_string();
        let Some(close_rel) = rest[open + 1..].find('}') else { break };
        let body = rest[open + 1..open + 1 + close_rel].to_string();
        rest = rest[open + 1 + close_rel + 1..].to_string();
        if header.starts_with('@') {
            continue;
        }
        let decls = parse_declarations(&body);
        if decls.is_empty() {
            continue;
        }
        for sel in header.split(',') {
            if let Some(selector) = parse_simple_selector(sel) {
                let specificity = selector.specificity();
                rules.push(CssRule { selector, specificity, decls: decls.clone() });
            }
        }
    }
    rules.sort_by_key(|r| r.specificity);
    rules
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut i = 0;
    let b = css.as_bytes();
    while i < b.len() {
        if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(b.len());
        } else {
            out.push(b[i] as char);
            i += 1;
        }
    }
    out
}

fn parse_simple_selector(s: &str) -> Option<SimpleSelector> {
    let s = s.trim();
    if s.is_empty() || s.starts_with('@') || s.contains(':') || s.contains('[') || s.contains('>') {
        return None;
    }
    // Only simple compound selectors (tag.class#id) are supported; skip
    // descendant/child selectors rather than over-applying their last part.
    if s.split_whitespace().count() != 1 {
        return None;
    }
    let last = s;
    let mut sel = SimpleSelector { tag: None, id: None, classes: Vec::new(), universal: false };
    let mut rest = last;
    let tag_end = rest.find(['.', '#']).unwrap_or(rest.len());
    if tag_end > 0 {
        let tag = &rest[..tag_end];
        if tag == "*" {
            sel.universal = true;
        } else {
            sel.tag = Some(tag.to_ascii_lowercase());
        }
        rest = &rest[tag_end..];
    } else {
        sel.universal = true;
    }
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('.') {
            let end = r.find(['.', '#']).unwrap_or(r.len());
            if end == 0 {
                return None;
            }
            sel.classes.push(r[..end].to_string());
            rest = &r[end..];
        } else if let Some(r) = rest.strip_prefix('#') {
            let end = r.find(['.', '#']).unwrap_or(r.len());
            if end == 0 {
                return None;
            }
            sel.id = Some(r[..end].to_string());
            rest = &r[end..];
        } else {
            return None;
        }
    }
    Some(sel)
}

fn parse_declarations(body: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for part in body.split(';') {
        let Some(colon) = part.find(':') else { continue };
        let prop = part[..colon].trim().to_ascii_lowercase();
        let mut val = part[colon + 1..].trim().to_string();
        if let Some(i) = val.to_ascii_lowercase().find("!important") {
            val.truncate(i);
            val = val.trim().to_string();
        }
        if !prop.is_empty() && !val.is_empty() {
            out.push((prop, val));
        }
    }
    out
}

fn compute_style(handle: &Handle, rules: &[CssRule]) -> ComputedStyle {
    let (tag, id, classes, style_attr, _) = element_info(handle);
    let mut s = default_style(&tag);
    apply_rules(&mut s, rules, &tag, id.as_deref(), &classes);
    if let Some(attr) = style_attr {
        apply_declarations(&mut s, &parse_declarations(&attr));
    }
    s
}

fn apply_rules(s: &mut ComputedStyle, rules: &[CssRule], tag: &str, id: Option<&str>, classes: &[String]) {
    for r in rules {
        if r.selector.matches(tag, id, classes) {
            apply_declarations(s, &r.decls);
        }
    }
}

fn apply_declarations(s: &mut ComputedStyle, decls: &[(String, String)]) {
    for (prop, val) in decls {
        match prop.as_str() {
            "color" => {
                if let Some(c) = parse_color(val) {
                    s.color = c;
                }
            }
            "background" | "background-color" => {
                if let Some(c) = parse_color(val) {
                    s.background = Some(c);
                }
            }
            "font-size" => {
                if let Some(v) = parse_px(val) {
                    s.font_size = v.clamp(6.0, 96.0);
                }
            }
            "font-weight" => {
                s.bold = val == "bold" || val == "bolder" || val.parse::<u32>().map(|n| n >= 600).unwrap_or(false);
            }
            "padding" => s.padding = parse_edges(val),
            "padding-top" => s.padding.top = parse_px(val).unwrap_or(s.padding.top),
            "padding-right" => s.padding.right = parse_px(val).unwrap_or(s.padding.right),
            "padding-bottom" => s.padding.bottom = parse_px(val).unwrap_or(s.padding.bottom),
            "padding-left" => s.padding.left = parse_px(val).unwrap_or(s.padding.left),
            "margin" => s.margin = parse_edges(val),
            "margin-top" => s.margin.top = parse_px(val).unwrap_or(s.margin.top),
            "margin-right" => s.margin.right = parse_px(val).unwrap_or(s.margin.right),
            "margin-bottom" => s.margin.bottom = parse_px(val).unwrap_or(s.margin.bottom),
            "margin-left" => s.margin.left = parse_px(val).unwrap_or(s.margin.left),
            "border" | "border-width" => {
                let (w, c) = parse_border(val);
                s.border = w;
                s.border_color = c;
            }
            "border-color" => {
                if let Some(c) = parse_color(val) {
                    s.border_color = c;
                }
            }
            "border-radius" => {
                if let Some(v) = parse_px(val) {
                    s.radius = v.max(0.0);
                }
            }
            "display" => {
                s.display = match val.as_str() {
                    "none" => DisplayKind::None,
                    "flex" | "inline-flex" => DisplayKind::Flex,
                    _ => DisplayKind::Block,
                };
            }
            "text-align" => {
                s.text_align = match val.as_str() {
                    "center" => TextAlign::Center,
                    "right" | "end" => TextAlign::Right,
                    _ => TextAlign::Left,
                };
            }
            "width" => s.width = parse_len(val),
            "height" => s.height = parse_len(val),
            "max-width" => s.max_width = parse_len(val),
            "gap" => {
                if let Some(v) = parse_px(val) {
                    s.gap = v;
                }
            }
            _ => {}
        }
    }
}

fn parse_edges(v: &str) -> Edges {
    let p: Vec<&str> = v.split_whitespace().collect();
    let px = |s: &str| parse_px(s).unwrap_or(0.0);
    match p.len() {
        1 => Edges::all(px(p[0])),
        2 => Edges::vh(px(p[0]), px(p[1])),
        3 => Edges {
            top: px(p[0]),
            right: px(p[1]),
            bottom: px(p[2]),
            left: px(p[1]),
        },
        4 => Edges {
            top: px(p[0]),
            right: px(p[1]),
            bottom: px(p[2]),
            left: px(p[3]),
        },
        _ => Edges::default(),
    }
}

fn parse_border(v: &str) -> (f32, u32) {
    let mut w = 1.0;
    let mut c = 0xFF88_8888;
    for part in v.split_whitespace() {
        if let Some(px) = parse_px(part) {
            w = px;
        } else if let Some(col) = parse_color(part) {
            c = col;
        }
    }
    (w, c)
}

fn parse_px(v: &str) -> Option<f32> {
    let v = v.trim();
    if let Some(x) = v.strip_suffix("px") {
        x.trim().parse().ok()
    } else if let Some(x) = v.strip_suffix("em") {
        x.trim().parse::<f32>().ok().map(|n| n * 16.0)
    } else if let Some(x) = v.strip_suffix("rem") {
        x.trim().parse::<f32>().ok().map(|n| n * 16.0)
    } else {
        v.parse().ok()
    }
}

fn parse_len(v: &str) -> Option<Len> {
    let v = v.trim();
    if let Some(x) = v.strip_suffix('%') {
        x.trim().parse::<f32>().ok().map(|n| Len::Pct(n / 100.0))
    } else {
        parse_px(v).map(Len::Px)
    }
}

fn parse_color(v: &str) -> Option<u32> {
    let v = v.trim();
    if let Some(hex) = v.strip_prefix('#') {
        return match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(0xFF00_0000 | ((r as u32) << 16) | ((g as u32) << 8) | b as u32)
            }
            6 => {
                let r = u32::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u32::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u32::from_str_radix(&hex[4..6], 16).ok()?;
                Some(0xFF00_0000 | (r << 16) | (g << 8) | b)
            }
            8 => {
                let r = u32::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u32::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u32::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u32::from_str_radix(&hex[6..8], 16).ok()?;
                Some((a << 24) | (r << 16) | (g << 8) | b)
            }
            _ => None,
        };
    }
    let lower = v.to_ascii_lowercase();
    let named = match lower.as_str() {
        "black" => 0xFF00_0000,
        "white" => 0xFFFF_FFFF,
        "red" => 0xFFDC_2626,
        "green" => 0xFF16_A34A,
        "blue" => 0xFF25_63EB,
        "purple" => 0xFF7C_3AED,
        "gray" | "grey" => 0xFF6B_7280,
        "silver" => 0xFFC0_C0C0,
        "navy" => 0xFF1E_3A8A,
        "teal" => 0xFF0D_9488,
        "orange" => 0xFFEA_580C,
        "yellow" => 0xFFEA_B308,
        "cyan" | "aqua" => 0xFF06_B6D4,
        "magenta" | "fuchsia" => 0xFFD9_46EF,
        "transparent" => 0x0000_0000,
        _ => {
            if lower.starts_with("rgb") {
                return parse_rgb(&lower);
            }
            return None;
        }
    };
    Some(named)
}

fn parse_rgb(v: &str) -> Option<u32> {
    let open = v.find('(')?;
    let close = v.rfind(')')?;
    let parts: Vec<&str> = v[open + 1..close].split(',').collect();
    if parts.len() < 3 {
        return None;
    }
    let ch = |s: &str| -> u8 {
        let s = s.trim();
        if let Some(p) = s.strip_suffix('%') {
            let n: f32 = p.trim().parse().unwrap_or(0.0);
            (n * 2.55).clamp(0.0, 255.0) as u8
        } else {
            s.parse::<f32>().unwrap_or(0.0).clamp(0.0, 255.0) as u8
        }
    };
    let r = ch(parts[0]);
    let g = ch(parts[1]);
    let b = ch(parts[2]);
    let a = if parts.len() >= 4 {
        (parts[3].trim().parse::<f32>().unwrap_or(1.0).clamp(0.0, 1.0) * 255.0) as u8
    } else {
        255
    };
    Some(((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32)
}

// ---------------------------------------------------------------------------
// DOM helpers
// ---------------------------------------------------------------------------

fn find_body(h: &Handle) -> Option<Handle> {
    if let NodeData::Element { name, .. } = &h.data {
        if name.local.to_string() == "body" {
            return Some(h.clone());
        }
    }
    for c in h.children.borrow().iter() {
        if let Some(found) = find_body(c) {
            return Some(found);
        }
    }
    None
}

fn find_title(h: &Handle) -> Option<String> {
    if let NodeData::Element { name, .. } = &h.data {
        if name.local.to_string() == "title" {
            let mut s = String::new();
            collect_raw_text(h, &mut s);
            return Some(collapse_ws(&s));
        }
    }
    for c in h.children.borrow().iter() {
        if let Some(found) = find_title(c) {
            return Some(found);
        }
    }
    None
}

fn collect_styles(h: &Handle) -> String {
    let mut out = String::new();
    if let NodeData::Element { name, .. } = &h.data {
        if name.local.to_string() == "style" {
            collect_raw_text(h, &mut out);
            out.push('\n');
            return out;
        }
    }
    for c in h.children.borrow().iter() {
        out.push_str(&collect_styles(c));
    }
    out
}

// ---------------------------------------------------------------------------
// Taffy build / layout
// ---------------------------------------------------------------------------

struct TextCtx {
    text: String,
    font_size: f32,
}

struct Built {
    id: NodeId,
    children: Vec<Built>,
}

fn build_taffy(node: &StyledNode, tree: &mut TaffyTree<TextCtx>) -> Built {
    if node.text.is_some() {
        let text = node.text.clone().unwrap_or_default();
        let ctx = TextCtx { text, font_size: node.style.font_size };
        let style = Style {
            display: Display::Block,
            size: Size { width: Dimension::percent(1.0), height: Dimension::auto() },
            ..Default::default()
        };
        let id = tree.new_leaf_with_context(style, ctx).unwrap();
        return Built { id, children: Vec::new() };
    }

    let children: Vec<Built> = node
        .children
        .iter()
        .filter(|c| c.style.display != DisplayKind::None)
        .map(|c| build_taffy(c, tree))
        .collect();
    let ids: Vec<NodeId> = children.iter().map(|c| c.id).collect();

    let mut style = Style {
        display: match node.style.display {
            DisplayKind::Flex => Display::Flex,
            _ => Display::Block,
        },
        size: Size {
            width: dim(node.style.width),
            height: dim(node.style.height),
        },
        min_size: Size { width: LengthPercentageAuto::auto(), height: LengthPercentageAuto::auto() },
        max_size: Size { width: dim_auto(node.style.max_width), height: LengthPercentageAuto::auto() },
        padding: rect_lp(node.style.padding),
        border: rect_lp(Edges::all(node.style.border)),
        margin: rect_lpa(node.style.margin),
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::FLEX_START,
        justify_content: JustifyContent::FLEX_START,
        gap: Size {
            width: LengthPercentage::length(node.style.gap),
            height: LengthPercentage::length(node.style.gap),
        },
        ..Default::default()
    };
    if node.style.display != DisplayKind::Flex {
        style.gap = Size { width: LengthPercentage::length(0.0), height: LengthPercentage::length(0.0) };
    }

    let id = tree.new_with_children(style, &ids).unwrap();
    Built { id, children }
}

fn dim(v: Option<Len>) -> Dimension {
    match v {
        Some(Len::Px(x)) => Dimension::length(x),
        Some(Len::Pct(x)) => Dimension::percent(x),
        None => Dimension::auto(),
    }
}

fn dim_auto(v: Option<Len>) -> LengthPercentageAuto {
    match v {
        Some(Len::Px(x)) => LengthPercentageAuto::length(x),
        Some(Len::Pct(x)) => LengthPercentageAuto::percent(x),
        None => LengthPercentageAuto::auto(),
    }
}

fn rect_lp(e: Edges) -> taffy::Rect<LengthPercentage> {
    taffy::Rect {
        left: LengthPercentage::length(e.left),
        right: LengthPercentage::length(e.right),
        top: LengthPercentage::length(e.top),
        bottom: LengthPercentage::length(e.bottom),
    }
}

fn rect_lpa(e: Edges) -> taffy::Rect<LengthPercentageAuto> {
    taffy::Rect {
        left: LengthPercentageAuto::length(e.left),
        right: LengthPercentageAuto::length(e.right),
        top: LengthPercentageAuto::length(e.top),
        bottom: LengthPercentageAuto::length(e.bottom),
    }
}

fn measure_text(
    known: Size<Option<f32>>,
    available: Size<AvailableSpace>,
    ctx: Option<&TextCtx>,
    font: Option<&FontVec>,
    viewport: f32,
) -> Size<f32> {
    let Some(ctx) = ctx else {
        return Size { width: known.width.unwrap_or(0.0), height: known.height.unwrap_or(0.0) };
    };
    let width = known.width.unwrap_or_else(|| match available.width {
        AvailableSpace::Definite(w) => w,
        AvailableSpace::MinContent => 0.0,
        AvailableSpace::MaxContent => viewport,
    });
    let lines = wrap_text(&ctx.text, width.max(1.0), font, ctx.font_size);
    let height = lines.len() as f32 * ctx.font_size * LINE_HEIGHT;
    Size { width: known.width.unwrap_or(width), height: known.height.unwrap_or(height) }
}

fn wrap_text(text: &str, max_width: f32, font: Option<&FontVec>, font_size: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0.0f32;
    let space_w = measure_line_opt(font, font_size, " ");
    for word in text.split_whitespace() {
        let w = measure_line_opt(font, font_size, word);
        if !cur.is_empty() && cur_w + space_w + w > max_width {
            lines.push(cur);
            cur = String::new();
            cur_w = 0.0;
        }
        if !cur.is_empty() {
            cur.push(' ');
            cur_w += space_w;
        }
        cur.push_str(word);
        cur_w += w;
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn measure_line(font: &FontVec, size: f32, text: &str) -> f32 {
    measure_line_opt(Some(font), size, text)
}

fn measure_line_opt(font: Option<&FontVec>, size: f32, text: &str) -> f32 {
    match font {
        Some(f) => {
            let scaled = f.as_scaled(PxScale::from(size));
            text.chars().map(|ch| scaled.h_advance(scaled.glyph_id(ch))).sum()
        }
        None => text.chars().count() as f32 * size * 0.53,
    }
}

// ---------------------------------------------------------------------------
// Laid-out nodes
// ---------------------------------------------------------------------------

struct LaidOut {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    background: Option<u32>,
    border: f32,
    border_color: u32,
    radius: f32,
    text_lines: Vec<String>,
    text_x: f32,
    text_y: f32,
    text_w: f32,
    font_size: f32,
    color: u32,
    bold: bool,
    align: TextAlign,
}

fn merge_links(mut links: Vec<LinkRect>) -> Vec<LinkRect> {
    links.sort_by(|a, b| {
        a.href
            .cmp(&b.href)
            .then(a.y.total_cmp(&b.y))
            .then(a.x.total_cmp(&b.x))
    });
    let mut merged: Vec<LinkRect> = Vec::with_capacity(links.len());
    for l in links {
        if let Some(last) = merged.last_mut() {
            if last.href == l.href && (last.y - l.y).abs() < 1.0 && l.x <= last.x + last.w + 2.0 {
                let right = (last.x + last.w).max(l.x + l.w);
                last.w = right - last.x;
                continue;
            }
        }
        merged.push(l);
    }
    merged
}

fn collect_laid(
    node: &StyledNode,
    built: &Built,
    tree: &TaffyTree<TextCtx>,
    parent_x: f32,
    parent_y: f32,
    font: Option<&FontVec>,
    out: &mut Vec<LaidOut>,
    link_out: &mut Vec<LinkRect>,
) {
    let Ok(layout) = tree.layout(built.id) else { return };
    let x = parent_x + layout.location.x;
    let y = parent_y + layout.location.y;
    let w = layout.size.width;
    let h = layout.size.height;

    if let Some(text) = &node.text {
        let lines = wrap_text(text, w.max(1.0), font, node.style.font_size);
        let line_h = node.style.font_size * LINE_HEIGHT;
        // Character offset of each wrapped line within `lines.join(" ")`.
        let mut line_starts = Vec::with_capacity(lines.len());
        let mut cursor = 0usize;
        for line in &lines {
            line_starts.push(cursor);
            cursor += line.chars().count() + 1;
        }
        for (lstart, lend, href) in &node.links {
            for (li, line) in lines.iter().enumerate() {
                let base = line_starts[li];
                let chars: Vec<char> = line.chars().collect();
                let a = (*lstart).max(base);
                let b = (*lend).min(base + chars.len());
                if a >= b {
                    continue;
                }
                let prefix: String = chars[..a - base].iter().collect();
                let mid: String = chars[a - base..b - base].iter().collect();
                let x0 = measure_line_opt(font, node.style.font_size, &prefix);
                let x1 = x0 + measure_line_opt(font, node.style.font_size, &mid);
                let align_off = match node.style.text_align {
                    TextAlign::Center => ((w - measure_line_opt(font, node.style.font_size, line)) / 2.0).max(0.0),
                    TextAlign::Right => (w - measure_line_opt(font, node.style.font_size, line)).max(0.0),
                    TextAlign::Left => 0.0,
                };
                link_out.push(LinkRect {
                    x: x + align_off + x0,
                    y: y + li as f32 * line_h,
                    w: (x1 - x0).max(4.0),
                    h: line_h,
                    href: href.clone(),
                });
            }
        }
        out.push(LaidOut {
            x,
            y,
            w,
            h,
            background: None,
            border: 0.0,
            border_color: 0,
            radius: 0.0,
            text_lines: lines,
            text_x: x,
            text_y: y,
            text_w: w,
            font_size: node.style.font_size,
            color: node.style.color,
            bold: node.style.bold,
            align: node.style.text_align,
        });
    } else {
        out.push(LaidOut {
            x,
            y,
            w,
            h,
            background: node.style.background,
            border: node.style.border,
            border_color: node.style.border_color,
            radius: node.style.radius,
            text_lines: Vec::new(),
            text_x: x,
            text_y: y,
            text_w: w,
            font_size: node.style.font_size,
            color: node.style.color,
            bold: node.style.bold,
            align: node.style.text_align,
        });
    }

    for (child, child_built) in node.children.iter().zip(built.children.iter()) {
        if child.style.display != DisplayKind::None {
            collect_laid(child, child_built, tree, x, y, font, out, link_out);
        }
    }
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

fn argb_color(argb: u32, alpha_mul: f32) -> Color {
    let a = ((argb >> 24) & 0xFF) as f32 / 255.0 * alpha_mul;
    let r = ((argb >> 16) & 0xFF) as f32 / 255.0;
    let g = ((argb >> 8) & 0xFF) as f32 / 255.0;
    let b = (argb & 0xFF) as f32 / 255.0;
    Color::from_rgba(r, g, b, a).unwrap_or(Color::BLACK)
}

fn rounded_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = radius.max(0.0).min(w / 2.0).min(h / 2.0);
    if r <= 0.5 {
        return Some(PathBuilder::from_rect(SkRect::from_xywh(x, y, w, h)?));
    }
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

fn fill_box(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, radius: f32, argb: u32) {
    let Some(path) = rounded_path(x, y, w, h, radius) else { return };
    let mut paint = Paint::default();
    paint.shader = Shader::SolidColor(argb_color(argb, 1.0));
    paint.anti_alias = true;
    pm.fill_path(&path, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
}

fn stroke_box(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, radius: f32, width: f32, argb: u32) {
    let Some(path) = rounded_path(x, y, w, h, radius) else { return };
    let mut paint = Paint::default();
    paint.shader = Shader::SolidColor(argb_color(argb, 1.0));
    paint.anti_alias = true;
    let stroke = Stroke { width: width.max(0.5), ..Default::default() };
    pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

fn draw_text(
    pm: &mut Pixmap,
    font: &FontVec,
    size: f32,
    x: f32,
    baseline: f32,
    text: &str,
    argb: u32,
    bold: bool,
) {
    let scale = PxScale::from(size);
    let scaled = font.as_scaled(scale);
    let mut pen = x;
    let offsets: &[f32] = if bold { &[0.0, 0.55] } else { &[0.0] };
    for ch in text.chars() {
        let id = scaled.glyph_id(ch);
        if !ch.is_whitespace() {
            for off in offsets {
                let glyph = id.with_scale_and_position(scale, ab_glyph::point(pen + *off, baseline));
                if let Some(outlined) = font.outline_glyph(glyph) {
                    let b = outlined.px_bounds();
                    outlined.draw(|gx, gy, cov| {
                        let px = b.min.x as i32 + gx as i32;
                        let py = b.min.y as i32 + gy as i32;
                        blend_pixel(pm, px, py, argb, cov);
                    });
                }
            }
        }
        pen += scaled.h_advance(id);
    }
}

fn blend_pixel(pm: &mut Pixmap, x: i32, y: i32, argb: u32, coverage: f32) {
    if x < 0 || y < 0 || x >= pm.width() as i32 || y >= pm.height() as i32 {
        return;
    }
    let cov = coverage.clamp(0.0, 1.0);
    let a = ((argb >> 24) & 0xFF) as f32 / 255.0 * cov;
    if a <= 0.0 {
        return;
    }
    let r = ((argb >> 16) & 0xFF) as f32;
    let g = ((argb >> 8) & 0xFF) as f32;
    let b = (argb & 0xFF) as f32;
    let idx = ((y as u32 * pm.width() + x as u32) * 4) as usize;
    let d = pm.data_mut();
    let inv = 1.0 - a;
    d[idx] = (r * a + d[idx] as f32 * inv) as u8;
    d[idx + 1] = (g * a + d[idx + 1] as f32 * inv) as u8;
    d[idx + 2] = (b * a + d[idx + 2] as f32 * inv) as u8;
    d[idx + 3] = 255;
}

fn blit_pixmap(
    pm: &Pixmap,
    dst: &mut [u32],
    dst_w: usize,
    dst_h: usize,
    ox: i32,
    oy: i32,
    view_h: i32,
) {
    let src = pm.data();
    let pw = pm.width() as i32;
    let ph = pm.height().min(view_h.max(0) as u32) as i32;
    for y in 0..ph {
        let dy = oy + y;
        if dy < 0 || dy >= dst_h as i32 {
            continue;
        }
        for x in 0..pw {
            let dx = ox + x;
            if dx < 0 || dx >= dst_w as i32 {
                continue;
            }
            let i = ((y as u32 * pm.width() + x as u32) * 4) as usize;
            let a = src[i + 3];
            if a == 0 {
                continue;
            }
            let argb = ((a as u32) << 24)
                | ((src[i] as u32) << 16)
                | ((src[i + 1] as u32) << 8)
                | src[i + 2] as u32;
            let di = dy as usize * dst_w + dx as usize;
            dst[di] = blend_argb(dst[di], argb);
        }
    }
}

fn blend_argb(dst: u32, src: u32) -> u32 {
    let sa = ((src >> 24) & 0xFF) as u32;
    if sa == 255 {
        return src;
    }
    if sa == 0 {
        return dst;
    }
    let da = ((dst >> 24) & 0xFF) as u32;
    let out_a = sa + da * (255 - sa) / 255;
    if out_a == 0 {
        return 0;
    }
    let blend = |s: u32, d: u32| -> u32 {
        (s * sa + d * da * (255 - sa) / 255) / out_a
    };
    let r = blend((src >> 16) & 0xFF, (dst >> 16) & 0xFF);
    let g = blend((src >> 8) & 0xFF, (dst >> 8) & 0xFF);
    let b = blend(src & 0xFF, dst & 0xFF);
    (out_a << 24) | (r << 16) | (g << 8) | b
}
