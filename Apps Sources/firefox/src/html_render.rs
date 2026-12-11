/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */
//! HTML/CSS layout + WebRender DisplayListBuilder renderer targeting Purple OS ARGB32 surfaces.

use crate::css_engine::{parse_stylesheet, resolve_colors, resolve_style, ComputedStyle, CssRule, SimpleElement};
use crate::inter::Inter;
use crate::js_engine::{DomBridge, JsRuntime};
use crate::nserror::nsresult;
use app_units::Au;
use webrender_api::units::{LayoutPoint, LayoutRect, LayoutSize};
use webrender_api::{
    ColorF, CommonItemProperties, DisplayItem, DisplayListBuilder, PipelineId, SpaceAndClipInfo,
};
use xml::reader::{EventReader, XmlEvent};

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum NodeKind {
    Heading,
    Paragraph,
    Link,
    ListItem,
    Code,
    Rule,
    InputBox,
    Button,
}

#[derive(Clone)]
pub struct DomNode {
    pub kind: NodeKind,
    pub tag: String,
    pub id: Option<String>,
    pub text: String,
    pub href: Option<String>,
    pub input_name: Option<String>,
    pub fg_color: u32,
    pub bg_color: Option<u32>,
    pub border_color: Option<u32>,
    pub border_width: i32,
    pub border_radius: i32,
    pub padding: i32,
    pub margin_top: i32,
    pub margin_bottom: i32,
    pub text_center: bool,
}

#[derive(Clone)]
pub enum HitAction {
    FocusUrl,
    Back,
    Forward,
    Reload,
    Home,
    ToggleBookmark,
    ToggleTrackingShield,
    ToggleExtensionsMenu,
    ToggleDownloadsMenu,
    ToggleAppMenu,
    ToggleFindBar,
    ToggleDevTools,
    ToggleBookmarksBar,
    SwitchTab(usize),
    CloseTab(usize),
    NewTab,
    NewPrivateTab,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    FindNext,
    FindPrev,
    FocusFind,
    ClosePopovers,
    ScrollTo(i32),
    Navigate(String),
    FocusInput,
    SubmitForm,
    ToggleExt(String),
}

#[derive(Clone)]
pub struct HitBox {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub action: HitAction,
}

impl HitBox {
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

#[derive(Clone)]
pub struct StyleSheet {
    pub body_bg: u32,
    pub body_fg: u32,
    pub h1_fg: u32,
    pub link_fg: u32,
    pub card_bg: u32,
}

impl Default for StyleSheet {
    fn default() -> Self {
        Self {
            body_bg: 0xFFFF_FFFF,
            body_fg: 0xFF1F_2328,
            h1_fg: 0xFF11_1827,
            link_fg: 0xFF1A_73E8,
            card_bg: 0xFFF3_F4F6,
        }
    }
}

pub struct ParsedDocument {
    pub title: String,
    pub styles: StyleSheet,
    pub css_rules: Vec<CssRule>,
    pub nodes: Vec<DomNode>,
    pub links: Vec<String>,
    pub form_action: Option<String>,
    pub form_input_name: Option<String>,
    pub console_logs: Vec<String>,
}

impl ParsedDocument {
    pub fn empty() -> Self {
        Self {
            title: String::from("Purple Gecko"),
            styles: StyleSheet::default(),
            css_rules: Vec::new(),
            nodes: Vec::new(),
            links: Vec::new(),
            form_action: None,
            form_input_name: None,
            console_logs: Vec::new(),
        }
    }

    pub fn title_str(&self) -> &str {
        if self.title.is_empty() {
            "Purple Gecko"
        } else {
            &self.title
        }
    }

    pub fn parse_html(&mut self, html: &str) {
        self.title.clear();
        self.styles = StyleSheet::default();
        self.css_rules.clear();
        self.nodes.clear();
        self.links.clear();
        self.form_action = None;
        self.form_input_name = None;
        self.console_logs.clear();

        let trimmed = html.trim_start();
        if (trimmed.starts_with("<?xml")
            || trimmed.starts_with("<svg")
            || trimmed.starts_with("<rss")
            || trimmed.starts_with("<feed"))
            && self.try_parse_xml(trimmed)
        {
            return;
        }

        let bytes = html.as_bytes();
        let mut i = 0usize;
        let mut in_script = false;
        let mut in_style = false;
        let mut in_title = false;
        let mut style_buf = String::new();
        let mut script_buf = String::new();
        let mut scripts: Vec<String> = Vec::new();
        let mut current_kind = NodeKind::Paragraph;
        let mut current_tag = String::from("p");
        let mut current_id: Option<String> = None;
        let mut current_classes: Vec<String> = Vec::new();
        let mut current_href: Option<String> = None;

        while i < bytes.len() {
            if bytes[i] == b'<' {
                if html[i..].starts_with("<!--") {
                    if let Some(cend) = html[i + 4..].find("-->") {
                        i = i + 4 + cend + 3;
                        continue;
                    } else {
                        break;
                    }
                }
                let end = bytes[i + 1..]
                    .iter()
                    .position(|&b| b == b'>')
                    .map(|p| i + 1 + p)
                    .unwrap_or(bytes.len());
                let tag_raw = &html[i + 1..end];
                let tag_trim = tag_raw.trim();
                let closing = tag_trim.starts_with('/');
                let name_slice = tag_trim
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or("");

                if name_slice.eq_ignore_ascii_case("script") {
                    if !closing {
                        in_script = true;
                        script_buf.clear();
                    } else {
                        in_script = false;
                        if !script_buf.trim().is_empty() {
                            scripts.push(script_buf.clone());
                        }
                        script_buf.clear();
                    }
                } else if name_slice.eq_ignore_ascii_case("style") {
                    if !closing {
                        in_style = true;
                        style_buf.clear();
                    } else {
                        in_style = false;
                        println!("[HTML] css len={}", style_buf.len());
                        self.apply_css_rules(&style_buf);
                        println!("[HTML] css ok");
                    }
                } else if name_slice.eq_ignore_ascii_case("title") {
                    in_title = !closing;
                } else if !closing {
                    let elem_id = extract_attr(tag_raw, "id").map(decode_entities);
                    let elem_classes = extract_attr(tag_raw, "class")
                        .map(|c| c.split_whitespace().map(|s| s.to_ascii_lowercase()).collect::<Vec<_>>())
                        .unwrap_or_default();

                    if name_slice.eq_ignore_ascii_case("body") {
                        let (fg, bg) = resolve_colors(
                            &self.css_rules,
                            "body",
                            elem_id.as_deref(),
                            &elem_classes,
                            false,
                            self.styles.body_fg,
                            Some(self.styles.body_bg),
                        );
                        self.styles.body_fg = fg;
                        if let Some(bgc) = bg {
                            self.styles.body_bg = bgc;
                        }
                    } else if name_slice.eq_ignore_ascii_case("form") {
                        if self.form_action.is_none() {
                            self.form_action = extract_attr(tag_raw, "action").map(decode_entities);
                        }
                    } else if name_slice.eq_ignore_ascii_case("h1")
                        || name_slice.eq_ignore_ascii_case("h2")
                        || name_slice.eq_ignore_ascii_case("h3")
                        || name_slice.eq_ignore_ascii_case("h4")
                    {
                        current_kind = NodeKind::Heading;
                        current_tag = name_slice.to_ascii_lowercase();
                        current_id = elem_id;
                        current_classes = elem_classes;
                    } else if name_slice.eq_ignore_ascii_case("li") {
                        current_kind = NodeKind::ListItem;
                        current_tag = String::from("li");
                        current_id = elem_id;
                        current_classes = elem_classes;
                    } else if name_slice.eq_ignore_ascii_case("pre")
                        || name_slice.eq_ignore_ascii_case("code")
                    {
                        current_kind = NodeKind::Code;
                        current_tag = name_slice.to_ascii_lowercase();
                        current_id = elem_id;
                        current_classes = elem_classes;
                    } else if name_slice.eq_ignore_ascii_case("hr") {
                        self.push_node_styled(
                            NodeKind::Rule,
                            "hr",
                            elem_id.as_deref(),
                            &elem_classes,
                            "",
                            None,
                            None,
                        );
                    } else if name_slice.eq_ignore_ascii_case("a") {
                        current_kind = NodeKind::Link;
                        current_tag = String::from("a");
                        current_id = elem_id;
                        current_classes = elem_classes;
                        current_href = extract_attr(tag_raw, "href").map(decode_entities);
                    } else if name_slice.eq_ignore_ascii_case("input") {
                        let input_type = extract_attr(tag_raw, "type").unwrap_or("text");
                        if input_type.eq_ignore_ascii_case("hidden") {
                            i = (end + 1).min(bytes.len());
                            continue;
                        }
                        let input_name = extract_attr(tag_raw, "name").map(decode_entities);
                        let label = extract_attr(tag_raw, "value")
                            .or_else(|| extract_attr(tag_raw, "placeholder"))
                            .unwrap_or("Search...");
                        let kind = if input_type.eq_ignore_ascii_case("submit") {
                            NodeKind::Button
                        } else {
                            if self.form_input_name.is_none() {
                                self.form_input_name = input_name.clone();
                            }
                            NodeKind::InputBox
                        };
                        self.push_node_styled(
                            kind,
                            "input",
                            elem_id.as_deref(),
                            &elem_classes,
                            &decode_entities(label),
                            None,
                            input_name,
                        );
                    } else if name_slice.eq_ignore_ascii_case("button") {
                        current_kind = NodeKind::Button;
                        current_tag = String::from("button");
                        current_id = elem_id;
                        current_classes = elem_classes;
                    } else {
                        current_kind = NodeKind::Paragraph;
                        current_tag = if name_slice.is_empty() {
                            String::from("p")
                        } else {
                            name_slice.to_ascii_lowercase()
                        };
                        current_id = elem_id;
                        current_classes = elem_classes;
                    }
                } else if name_slice.eq_ignore_ascii_case("h1")
                    || name_slice.eq_ignore_ascii_case("h2")
                    || name_slice.eq_ignore_ascii_case("h3")
                    || name_slice.eq_ignore_ascii_case("h4")
                    || name_slice.eq_ignore_ascii_case("li")
                    || name_slice.eq_ignore_ascii_case("pre")
                    || name_slice.eq_ignore_ascii_case("code")
                    || name_slice.eq_ignore_ascii_case("a")
                    || name_slice.eq_ignore_ascii_case("button")
                {
                    current_kind = NodeKind::Paragraph;
                    current_tag = String::from("p");
                    current_id = None;
                    current_classes.clear();
                    current_href = None;
                }

                i = (end + 1).min(bytes.len());
            } else {
                let next_tag = bytes[i..]
                    .iter()
                    .position(|&b| b == b'<')
                    .map(|p| i + p)
                    .unwrap_or(bytes.len());
                let text = &html[i..next_tag];
                if in_style {
                    style_buf.push_str(text);
                } else if in_script {
                    script_buf.push_str(text);
                } else {
                    let collapsed = decode_entities(&collapse_ws(text));
                    if !collapsed.is_empty() {
                        if in_title {
                            self.title.push_str(&collapsed);
                        } else {
                            let href = current_href.clone();
                            let tag = current_tag.clone();
                            let id = current_id.clone();
                            let classes = current_classes.clone();
                            self.push_node_styled(
                                current_kind,
                                &tag,
                                id.as_deref(),
                                &classes,
                                &collapsed,
                                href,
                                None,
                            );
                        }
                    }
                }
            i = next_tag;
        }
        }
        if !scripts.is_empty() {
            let mut js = JsRuntime::new();
            for sc in &scripts {
                js.eval_script(sc, self);
            }
        }
    }

    fn try_parse_xml(&mut self, xml_src: &str) -> bool {
        let parser = EventReader::from_str(xml_src);
        let mut stack: Vec<(String, Option<String>, Vec<String>, Option<String>)> = Vec::new();
        let mut in_style = false;
        let mut style_buf = String::new();
        for ev in parser {
            match ev {
                Ok(XmlEvent::StartElement { name, attributes, .. }) => {
                    let tag = name.local_name.to_ascii_lowercase();
                    let mut id = None;
                    let mut classes = Vec::new();
                    let mut href = None;
                    for a in attributes {
                        if a.name.local_name.eq_ignore_ascii_case("id") {
                            id = Some(a.value);
                        } else if a.name.local_name.eq_ignore_ascii_case("class") {
                            classes = a
                                .value
                                .split_whitespace()
                                .map(|s| s.to_ascii_lowercase())
                                .collect();
                        } else if a.name.local_name.eq_ignore_ascii_case("href") {
                            href = Some(a.value);
                        }
                    }
                    if tag == "style" {
                        in_style = true;
                        style_buf.clear();
                    }
                    stack.push((tag, id, classes, href));
                }
                Ok(XmlEvent::EndElement { .. }) => {
                    if let Some((tag, _, _, _)) = stack.pop() {
                        if tag == "style" && in_style {
                            in_style = false;
                            self.apply_css_rules(&style_buf);
                        }
                    }
                }
                Ok(XmlEvent::Characters(text)) => {
                    if in_style {
                        style_buf.push_str(&text);
                        continue;
                    }
                    let collapsed = collapse_ws(&text);
                    if collapsed.is_empty() {
                        continue;
                    }
                    if let Some((tag, id, classes, href)) = stack.last().cloned() {
                        if tag == "title" {
                            self.title.push_str(&collapsed);
                        } else {
                            let kind = match tag.as_str() {
                                "h1" | "h2" | "h3" => NodeKind::Heading,
                                "a" | "link" => NodeKind::Link,
                                "button" => NodeKind::Button,
                                _ => NodeKind::Paragraph,
                            };
                            let link_href = if kind == NodeKind::Link && href.is_none() && collapsed.contains("://") {
                                Some(collapsed.clone())
                            } else {
                                href
                            };
                            self.push_node_styled(
                                kind,
                                &tag,
                                id.as_deref(),
                                &classes,
                                &collapsed,
                                link_href,
                                None,
                            );
                        }
                    }
                }
                Err(_) => return false,
                _ => {}
            }
        }
        !self.nodes.is_empty() || !self.title.is_empty()
    }

    fn apply_css_rules(&mut self, css: &str) {
        let mut parsed = parse_stylesheet(css);
        self.css_rules.append(&mut parsed);
        let (body_fg, body_bg) = resolve_colors(
            &self.css_rules,
            "body",
            None,
            &[],
            false,
            self.styles.body_fg,
            Some(self.styles.body_bg),
        );
        self.styles.body_fg = body_fg;
        if let Some(bg) = body_bg {
            self.styles.body_bg = bg;
        }
    }

    fn push_node_styled(
        &mut self,
        kind: NodeKind,
        tag: &str,
        id: Option<&str>,
        classes: &[String],
        text: &str,
        href: Option<String>,
        input_name: Option<String>,
    ) {
        if self.nodes.len() >= 512 {
            return;
        }
        let default_fg = match kind {
            NodeKind::Heading => self.styles.h1_fg,
            NodeKind::Link => self.styles.link_fg,
            NodeKind::Code => 0xFF0F_172A,
            _ => self.styles.body_fg,
        };
        let default_bg = match kind {
            NodeKind::InputBox => Some(0xFFFF_FFFF),
            NodeKind::Button => Some(self.styles.card_bg),
            NodeKind::Code => Some(0xFFF1_F5F9),
            _ => None,
        };
        let elem = SimpleElement {
            tag,
            id,
            classes,
            is_link: kind == NodeKind::Link,
            is_root: tag.eq_ignore_ascii_case("html"),
            is_empty: text.is_empty(),
            opaque_id: self.nodes.len() + 2,
            parent: None,
        };
        let computed = resolve_style(
            &self.css_rules,
            &elem,
            ComputedStyle::with_defaults(default_fg, default_bg, kind == NodeKind::Heading),
        );
        if computed.display_none {
            return;
        }
        let mut display_text = match kind {
            NodeKind::ListItem => format!("• {}", text),
            _ => text.to_string(),
        };
        if kind == NodeKind::Link {
            if let Some(ref target) = href {
                let link_num = if let Some(pos) = self.links.iter().position(|l| l == target) {
                    pos + 1
                } else {
                    self.links.push(target.clone());
                    self.links.len()
                };
                if link_num <= 9 {
                    display_text = format!("[{}] {}", link_num, text);
                }
            }
        }
        self.nodes.push(DomNode {
            kind,
            tag: tag.to_ascii_lowercase(),
            id: id.map(|s| s.to_string()),
            text: display_text,
            href,
            input_name,
            fg_color: computed.fg_color,
            bg_color: computed.bg_color,
            border_color: computed.border_color,
            border_width: computed.border_width,
            border_radius: computed.border_radius,
            padding: computed.padding,
            margin_top: computed.margin_top,
            margin_bottom: computed.margin_bottom,
            text_center: computed.text_center,
        });
    }
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';').filter(|&p| p <= 10) {
            let ent = &after[..semi];
            let decoded = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                "nbsp" => Some(' '),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => {
                    ent[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}


fn collapse_ws(s: &str) -> String {
    let mut out = String::new();
    let mut prev_ws = true;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn extract_attr<'a>(tag: &'a str, key: &str) -> Option<&'a str> {
    let b = tag.as_bytes();
    let k = key.as_bytes();
    let mut i = 0usize;
    while i < b.len() && !b[i].is_ascii_whitespace() {
        i += 1;
    }
    while i < b.len() {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let name_start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'>' && b[i] != b'/' {
            i += 1;
        }
        let attr_name = &b[name_start..i];
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= b.len() {
                break;
            }
            let (val_start, val_end) = if b[i] == b'"' || b[i] == b'\'' {
                let q = b[i];
                i += 1;
                let s = i;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                let e = i;
                if i < b.len() {
                    i += 1;
                }
                (s, e)
            } else {
                let s = i;
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                (s, i)
            };
            if attr_name.len() == k.len() && attr_name.eq_ignore_ascii_case(k) {
                return std::str::from_utf8(&b[val_start..val_end]).ok();
            }
        }
    }
    None
}

#[inline]
fn argb_to_colorf(argb: u32) -> ColorF {
    let a = ((argb >> 24) & 0xFF) as f32 / 255.0;
    let r = ((argb >> 16) & 0xFF) as f32 / 255.0;
    let g = ((argb >> 8) & 0xFF) as f32 / 255.0;
    let b = (argb & 0xFF) as f32 / 255.0;
    ColorF::new(r, g, b, a)
}

#[inline]
fn colorf_to_argb(c: ColorF) -> u32 {
    let a = (c.a.clamp(0.0, 1.0) * 255.0) as u32;
    let r = (c.r.clamp(0.0, 1.0) * 255.0) as u32;
    let g = (c.g.clamp(0.0, 1.0) * 255.0) as u32;
    let b = (c.b.clamp(0.0, 1.0) * 255.0) as u32;
    (a << 24) | (r << 16) | (g << 8) | b
}

impl DomBridge for ParsedDocument {
    fn get_title(&self) -> String {
        self.title.clone()
    }

    fn set_title(&mut self, title: &str) {
        self.title = title.to_string();
    }

    fn find_by_id(&self, id: &str) -> Option<usize> {
        self.nodes
            .iter()
            .position(|n| n.id.as_deref().is_some_and(|nid| nid == id))
    }

    fn query_selector(&self, sel: &str) -> Option<usize> {
        let s = sel.trim();
        if let Some(id) = s.strip_prefix('#') {
            return self.find_by_id(id);
        }
        self.nodes
            .iter()
            .position(|n| n.tag.eq_ignore_ascii_case(s))
    }

    fn get_text(&self, idx: usize) -> String {
        self.nodes.get(idx).map(|n| n.text.clone()).unwrap_or_default()
    }

    fn set_text(&mut self, idx: usize, text: &str) {
        if let Some(n) = self.nodes.get_mut(idx) {
            n.text = text.to_string();
        }
    }

    fn set_fg_color(&mut self, idx: usize, color: u32) {
        if let Some(n) = self.nodes.get_mut(idx) {
            n.fg_color = color;
        }
    }

    fn set_bg_color(&mut self, idx: usize, color: u32) {
        if let Some(n) = self.nodes.get_mut(idx) {
            n.bg_color = Some(color);
        }
    }

    fn create_paragraph(&mut self, text: &str) -> usize {
        self.push_node_styled(NodeKind::Paragraph, "p", None, &[], text, None, None);
        self.nodes.len().saturating_sub(1)
    }

    fn log(&mut self, msg: &str) {
        if self.console_logs.len() < 128 {
            self.console_logs.push(msg.to_string());
        }
    }
}

impl ParsedDocument {
    pub fn inject_extension_css(&mut self, css: &str) {
        if !css.trim().is_empty() {
            self.apply_css_rules(css);
            // Re-apply body/node colors from newly injected extension rules
            let (bfg, bbg) = resolve_colors(
                &self.css_rules,
                "body",
                None,
                &[],
                false,
                self.styles.body_fg,
                Some(self.styles.body_bg),
            );
            self.styles.body_fg = bfg;
            if let Some(bg) = bbg {
                self.styles.body_bg = bg;
            }
            for n in &mut self.nodes {
                let (fg, bg) = resolve_colors(
                    &self.css_rules,
                    &n.tag,
                    n.id.as_deref(),
                    &[],
                    n.kind == NodeKind::Link,
                    n.fg_color,
                    n.bg_color,
                );
                n.fg_color = fg;
                if bg.is_some() {
                    n.bg_color = bg;
                }
            }
        }
    }

    pub fn inject_extension_js(&mut self, ext_name: &str, js: &str) {
        if !js.trim().is_empty() {
            let mut rt = JsRuntime::new();
            rt.eval_script(js, self);
            self.log(&format!("[WebExt: {}] executed", ext_name));
        }
    }
}

pub fn argb_to_colorf_pub(c: u32) -> ColorF {
    argb_to_colorf(c)
}

pub fn fill_rect_pub(pixels: &mut [u32], w: usize, h: usize, x: i32, y: i32, rw: i32, rh: i32, col: u32) {
    fill_rect(pixels, w, h, x, y, rw, rh, col);
}

pub fn draw_text_pub(pixels: &mut [u32], w: usize, h: usize, f: &Inter, x: i32, y: i32, s: &str, col: u32) {
    draw_text(pixels, w, h, f, x, y, s, col);
}

pub fn wrap_words_pub(text: &str, max_chars: usize) -> Vec<String> {
    wrap_words(text, max_chars)
}

pub fn render_browser_frame(
    pixels: &mut [u32],
    w: usize,
    h: usize,
    font: Option<&Inter>,
    url: &str,
    editing_url: bool,
    editing_input: bool,
    active_input: &str,
    loading: bool,
    can_back: bool,
    ip: [u8; 4],
    http_status: u16,
    total_bytes: usize,
    was_gzip: bool,
    status: nsresult,
    doc: &ParsedDocument,
    scroll_y: i32,
    hit_boxes: &mut Vec<HitBox>,
) -> i32 {
    hit_boxes.clear();
    let pipeline = PipelineId(1, 1);
    let space_and_clip = SpaceAndClipInfo::root_scroll(pipeline);
    let mut dl = DisplayListBuilder::new(pipeline);
    dl.begin(60.0);
    let mut wr_rects: Vec<(LayoutRect, u32)> = Vec::new();

    let mut push_wr_rect = |builder: &mut DisplayListBuilder, x: f32, y: f32, rw: f32, rh: f32, col: u32| {
        if rw <= 0.0 || rh <= 0.0 {
            return;
        }
        let bounds = LayoutRect::from_origin_and_size(LayoutPoint::new(x, y), LayoutSize::new(rw, rh));
        builder.push_rect(
            &CommonItemProperties::new(bounds, space_and_clip),
            bounds,
            argb_to_colorf(col),
        );
        wr_rects.push((bounds, col));
    };

    // Chrome: Back [<], Reload [R], URL bar, status badge
    push_wr_rect(&mut dl, 0.0, 0.0, w as f32, 76.0, 0xFF1F_1833);
    push_wr_rect(&mut dl, 12.0, 8.0, 260.0, 24.0, 0xFF33_2752);

    let back_col = if can_back { 0xFF3A_2D5C } else { 0xFF25_1D3B };
    push_wr_rect(&mut dl, 12.0, 38.0, 28.0, 28.0, back_col);
    hit_boxes.push(HitBox { x: 12, y: 38, w: 28, h: 28, action: HitAction::Back });

    push_wr_rect(&mut dl, 44.0, 38.0, 28.0, 28.0, 0xFF3A_2D5C);
    hit_boxes.push(HitBox { x: 44, y: 38, w: 28, h: 28, action: HitAction::Reload });

    let url_w = (w as i32 - 274).max(80);
    let url_box_col = if editing_url { 0xFF2B_1D47 } else { 0xFF14_0F24 };
    push_wr_rect(&mut dl, 78.0, 38.0, url_w as f32, 28.0, url_box_col);
    hit_boxes.push(HitBox { x: 78, y: 38, w: url_w, h: 28, action: HitAction::FocusUrl });

    let badge_col = if status.succeeded() { 0xFF1E_4D35 } else { 0xFF5A_2334 };
    push_wr_rect(&mut dl, (w as f32 - 186.0).max(100.0), 38.0, 174.0, 28.0, badge_col);
    push_wr_rect(&mut dl, 0.0, 76.0, w as f32, (h as f32 - 102.0).max(1.0), doc.styles.body_bg);

    let mut y_au = Au::from_px(96 - scroll_y);
    let mut text_items: Vec<(i32, i32, String, u32)> = Vec::new();
    let max_chars = ((w.saturating_sub(80)) / 7).max(24);

    if url.contains("google.com") && doc.nodes.len() <= 3 {
        let cx = (w as i32) / 2 - 42;
        if y_au.to_px() >= 76 {
            text_items.push((cx, y_au.to_px(), String::from("Google"), 0xFF42_85F4));
            y_au += Au::from_px(38);
        }
    }

    for node in &doc.nodes {
        y_au += Au::from_px(node.margin_top);
        let y = y_au.to_px();
        if y > h as i32 - 28 {
            break;
        }
        let bidi = unicode_bidi::BidiInfo::new(&node.text, None);
        let _rtl = bidi
            .paragraphs
            .first()
            .map(|p| p.level.is_rtl())
            .unwrap_or(false);

        match node.kind {
            NodeKind::Rule => {
                if y >= 76 {
                    push_wr_rect(&mut dl, 32.0, y as f32 + 4.0, (w as f32 - 64.0).max(40.0), 1.0, 0xFFCB_D5E1);
                }
                y_au += Au::from_px(12 + node.margin_bottom);
            }
            NodeKind::InputBox => {
                if y >= 76 {
                    let bw = ((w as i32) - 240).max(160);
                    let border_col = if editing_input { 0xFF7C_3AED } else { 0xFFD0_D7DE };
                    push_wr_rect(&mut dl, 120.0, y as f32 - 4.0, bw as f32, 30.0, border_col);
                    push_wr_rect(&mut dl, 121.0, y as f32 - 3.0, (bw - 2) as f32, 28.0, 0xFFFF_FFFF);
                    hit_boxes.push(HitBox {
                        x: 120,
                        y: y - 4,
                        w: bw,
                        h: 30,
                        action: HitAction::FocusInput,
                    });
                    let shown = if editing_input {
                        format!("{}_", active_input)
                    } else if !active_input.is_empty() {
                        active_input.to_string()
                    } else {
                        node.text.clone()
                    };
                    let txt_col = if editing_input || !active_input.is_empty() {
                        0xFF1F_2328
                    } else {
                        0xFF5F_6368
                    };
                    text_items.push((132, y + 2, shown, txt_col));
                }
                y_au += Au::from_px(40);
            }
            NodeKind::Button => {
                if y >= 76 {
                    let bx = (w as i32) / 2 - 80;
                    push_wr_rect(&mut dl, bx as f32, y as f32 - 2.0, 160.0, 28.0, node.bg_color.unwrap_or(0xFFF3_F4F6));
                    hit_boxes.push(HitBox {
                        x: bx,
                        y: y - 2,
                        w: 160,
                        h: 28,
                        action: HitAction::SubmitForm,
                    });
                    text_items.push((bx + 20, y + 4, node.text.clone(), node.fg_color));
                }
                y_au += Au::from_px(40);
            }
            _ => {
                let line_step = if node.kind == NodeKind::Heading { 28 } else { 22 };
                let lines = wrap_words(&node.text, max_chars);
                let pad = node.padding.max(if node.bg_color.is_some() { 6 } else { 0 });
                let start_y = y_au.to_px();
                let block_h = (lines.len() as i32) * line_step + pad * 2;
                let block_x = 32.0;
                let block_w = (w as f32 - 64.0).max(80.0);

                if start_y + block_h > 76 && start_y < h as i32 - 28 {
                    if let Some(bdc) = node.border_color {
                        if node.border_width > 0 {
                            push_wr_rect(&mut dl, block_x, (start_y - pad) as f32, block_w, block_h as f32, bdc);
                        }
                    }
                    if let Some(bgc) = node.bg_color {
                        let bw = if node.border_color.is_some() { node.border_width.max(1) } else { 0 };
                        push_wr_rect(
                            &mut dl,
                            block_x + bw as f32,
                            (start_y - pad + bw) as f32,
                            (block_w - (bw * 2) as f32).max(1.0),
                            (block_h - bw * 2).max(1) as f32,
                            bgc,
                        );
                    }
                }

                for line in lines {
                    let ly = y_au.to_px();
                    if ly >= 76 && ly <= h as i32 - 28 {
                        let tx = if node.text_center {
                            let est_w = (line.len() as i32) * 8;
                            ((w as i32 - est_w) / 2).max(36 + pad)
                        } else {
                            36 + pad
                        };
                        text_items.push((tx, ly, line, node.fg_color));
                    }
                    y_au += Au::from_px(line_step);
                }
                if node.kind == NodeKind::Link {
                    if let Some(ref href) = node.href {
                        let end_y = y_au.to_px();
                        if end_y > 76 && start_y < h as i32 - 28 {
                            hit_boxes.push(HitBox {
                                x: 32,
                                y: start_y.max(76),
                                w: (w as i32 - 64).max(80),
                                h: (end_y - start_y.max(76)).max(20),
                                action: HitAction::Navigate(href.clone()),
                            });
                        }
                    }
                }
                y_au += Au::from_px(4 + pad + node.margin_bottom);
            }
        }
    }

    // Status bar
    push_wr_rect(&mut dl, 0.0, (h as f32 - 26.0).max(0.0), w as f32, 26.0, 0xFF1A_142B);

    let (_pid, built_dl) = dl.end();
    let mut dl_items = 0usize;
    let mut iter = built_dl.iter();
    while let Some(item) = iter.next() {
        if matches!(item.item(), DisplayItem::Rectangle(_)) {
            dl_items += 1;
        }
    }
    for (b, col) in wr_rects {
        fill_rect(
            pixels,
            w,
            h,
            b.min.x as i32,
            b.min.y as i32,
            b.width() as i32,
            b.height() as i32,
            col,
        );
    }

    if let Some(f) = font {
        draw_text(pixels, w, h, f, 20, 12, doc.title_str(), 0xFFF3_EFFF);
        draw_text(pixels, w, h, f, 20, 44, "<", if can_back { 0xFFFF_FFFF } else { 0xFF7A_6E9C });
        draw_text(pixels, w, h, f, 53, 44, "R", 0xFFFF_FFFF);
        let url_display = if editing_url {
            format!("{}_", url)
        } else {
            url.to_string()
        };
        draw_text(pixels, w, h, f, 86, 44, &url_display, 0xFFE8_E0FF);
        let badge = if loading {
            String::from("LOADING...")
        } else {
            format!(
                "{} {} ({}B{})",
                status.name(),
                http_status,
                total_bytes,
                if was_gzip { "+gz" } else { "" }
            )
        };
        draw_text(pixels, w, h, f, (w as i32 - 178).max(106), 44, &badge, 0xFFFF_FFFF);

        for (tx, ty, txt, col) in &text_items {
            draw_text(pixels, w, h, f, *tx, *ty, txt, *col);
        }

        let footer = format!(
            "Gecko+WebRender({} items) | {}.{}.{}.{} | [1-9] Link [F] Form [B] Back [G] URL [R] Reload",
            dl_items, ip[0], ip[1], ip[2], ip[3]
        );
        draw_text(pixels, w, h, f, 12, (h as i32 - 20).max(0), &footer, 0xFFC7_B8EA);
    }
    let content_bottom = y_au.to_px() + scroll_y;
    (content_bottom - (h as i32 - 40)).max(0)
}

fn wrap_words(text: &str, max_chars: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        if cur.is_empty() {
            cur.push_str(word);
        } else if cur.len() + 1 + word.len() <= max_chars {
            cur.push(' ');
            cur.push_str(word);
        } else {
            lines.push(cur);
            cur = word.to_string();
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn fill_rect(pixels: &mut [u32], w: usize, h: usize, x: i32, y: i32, rw: i32, rh: i32, col: u32) {
    let a = ((col >> 24) & 0xFF) as u8;
    if a == 0 {
        return;
    }
    let x0 = x.max(0) as usize;
    let y0 = y.max(0) as usize;
    let x1 = (x + rw).min(w as i32).max(0) as usize;
    let y1 = (y + rh).min(h as i32).max(0) as usize;
    for py in y0..y1 {
        let row = &mut pixels[py * w..(py + 1) * w];
        for px in x0..x1 {
            row[px] = if a == 255 { col } else { blend(row[px], col, a) };
        }
    }
}

fn draw_text(pixels: &mut [u32], w: usize, h: usize, inter: &Inter, mut x: i32, y: i32, text: &str, col: u32) {
    for ch in text.chars() {
        if x >= w as i32 - 12 {
            break;
        }
        let b = if ch.is_ascii() { ch as u8 } else { b'?' };
        let g = inter.glyph(b);
        for gy in 0..crate::inter::HEIGHT {
            let py = y + gy as i32;
            if py < 0 || py >= h as i32 {
                continue;
            }
            for gx in 0..24 {
                let cov = g.coverage[gy][gx];
                if cov == 0 {
                    continue;
                }
                let px = x + crate::inter::Glyph::x_offset(gx) as i32;
                if px < 0 || px >= w as i32 {
                    continue;
                }
                let idx = (py as usize) * w + (px as usize);
                pixels[idx] = blend(pixels[idx], col, cov);
            }
        }
        x += (g.advance / crate::inter::SUBPIXELS).max(1) as i32;
    }
}

#[inline]
fn blend(dst: u32, src: u32, alpha: u8) -> u32 {
    let a = alpha as u32;
    let inv = 255 - a;
    let r = (((src >> 16) & 0xFF) * a + ((dst >> 16) & 0xFF) * inv) / 255;
    let g = (((src >> 8) & 0xFF) * a + ((dst >> 8) & 0xFF) * inv) / 255;
    let b = ((src & 0xFF) * a + (dst & 0xFF) * inv) / 255;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}
