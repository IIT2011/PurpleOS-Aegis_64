/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */
#![no_main]

#[path = "../../../sdk/gui/inter.rs"]
mod inter;
mod about_pages;
mod css_engine;
mod extensions;
mod firefox_ui;
mod html_render;
mod js_engine;
mod necko_h2;
mod necko_services;
mod net_http;
mod real_engine;
mod nserror;
mod themes;
mod tls13;
mod wr;

use about_pages::{render_about_page, BookmarkEntry, DownloadEntry, FirefoxPrefs, HistoryEntry};
use ab_glyph::FontVec;
use core::arch::{asm, naked_asm};
use extensions::ExtensionManager;
use firefox_ui::{render_firefox_frame, ActivePopover, FirefoxFrameState, TabViewInfo};
use html_render::{HitAction, HitBox, ParsedDocument};
use necko_services::NeckoContext;
use real_engine::RealPage;
use themes::find_theme;
use purple_gecko_shim::{
    purple_gecko_capabilities, purple_widget_poll_event, purple_widget_present_argb32,
    GeckoWindowEvent, SYS_ABI_VERSION, SYS_STARTUP_INFO, SYS_TASK_SLEEP,
};

const SYS_CLOSE_WINDOW: u64 = 0x1103;
const EVENT_POINTER: u32 = 1;
const EVENT_KEY: u32 = 2;
const EVENT_CLOSE: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy)]
struct StartupInfo {
    abi_version: u64,
    window_handle: u64,
    width: u64,
    height: u64,
    resource_addr: u64,
    resource_size: u64,
    metadata_addr: u64,
    metadata_size: u64,
}

#[inline(always)]
unsafe fn sys0(n: u64) -> i64 {
    let r: i64;
    asm!("syscall", inlateout("rax") n => r, lateout("rcx") _, lateout("r11") _, options(nostack));
    r
}

#[inline(always)]
unsafe fn sys1(n: u64, a1: u64) -> i64 {
    let r: i64;
    asm!("syscall", inlateout("rax") n => r, in("rdi") a1, lateout("rcx") _, lateout("r11") _, options(nostack));
    r
}

#[no_mangle]
#[unsafe(naked)]
pub extern "C" fn _start() -> ! {
    naked_asm!(
        "and rsp, -16",
        "call {main}",
        "mov rdi, rax",
        "mov rax, 60",
        "syscall",
        "ud2",
        main = sym rust_main,
    );
}

struct BrowserTab {
    url: String,
    url_input: String,
    back_history: Vec<String>,
    forward_history: Vec<String>,
    doc: ParsedDocument,
    real_page: Option<RealPage>,
    resp: net_http::HttpResponse,
    pending_rx: Option<std::sync::mpsc::Receiver<net_http::HttpResponse>>,
    scroll_y: i32,
    max_scroll_y: i32,
    zoom_pct: i32,
    private_mode: bool,
    active_input: String,
}

impl BrowserTab {
    fn new(url: String, private_mode: bool) -> Self {
        Self {
            url_input: url.clone(),
            url: url.clone(),
            back_history: Vec::new(),
            forward_history: Vec::new(),
            doc: ParsedDocument::empty(),
            real_page: None,
            resp: net_http::HttpResponse::err(nserror::NS_OK, &url),
            pending_rx: None,
            scroll_y: 0,
            max_scroll_y: 600,
            zoom_pct: 100,
            private_mode,
            active_input: String::new(),
        }
    }
}

fn spawn_fetch(
    url: String,
    cookie_hdr: Option<String>,
    if_none_match: Option<String>,
) -> std::sync::mpsc::Receiver<net_http::HttpResponse> {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new()
        .name(String::from("gecko-fetch"))
        .spawn(move || {
            let mut resp = net_http::http_get_url_with_opts(
                &url,
                cookie_hdr.as_deref(),
                if_none_match.as_deref(),
            );
            if resp.status == nserror::NS_OK && !resp.body_utf8.is_empty() {
                resp.body_utf8 = inline_external_stylesheets(&resp.body_utf8, &resp.final_url);
            }
            let _ = tx.send(resp);
        });
    rx
}

/// Split the attributes of a single HTML tag into `(lowercased name, value)`.
fn html_tag_attrs(tag: &str) -> Vec<(String, String)> {
    let bytes = tag.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len()
            && !(bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_' || bytes[i] == b':')
        {
            i += 1;
        }
        let start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_' || bytes[i] == b':')
        {
            i += 1;
        }
        if start == i {
            i += 1;
            continue;
        }
        let name = tag[start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let vstart = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = tag[vstart..i].to_string();
                if i < bytes.len() {
                    i += 1;
                }
            } else {
                let vstart = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                value = tag[vstart..i].to_string();
            }
        }
        out.push((name, value));
    }
    out
}

/// Fetch up to four same-page `<link rel=stylesheet>` resources and splice them
/// into the document as inline `<style>` blocks before the real engine sees it.
fn inline_external_stylesheets(html: &str, base_url: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut pos = 0usize;
    let mut fetched = 0usize;
    let mut css = String::new();
    while fetched < 4 {
        let Some(rel) = lower[pos..].find("<link") else { break };
        let start = pos + rel;
        let Some(gt) = lower[start..].find('>') else { break };
        let end = start + gt;
        let tag = &html[start..end];
        pos = end + 1;
        let attrs = html_tag_attrs(tag);
        let is_css = attrs.iter().any(|(k, v)| {
            k == "rel" && v.to_ascii_lowercase().split_whitespace().any(|x| x == "stylesheet")
        });
        if !is_css {
            continue;
        }
        let Some((_, href)) = attrs.iter().find(|(k, _)| k == "href") else { continue };
        if href.is_empty() {
            continue;
        }
        let target = resolve_href(base_url, href);
        if !target.starts_with("http://") && !target.starts_with("https://") {
            continue;
        }
        let sheet = net_http::http_get_url(&target);
        fetched += 1;
        if sheet.status == nserror::NS_OK
            && sheet.http_status >= 200
            && sheet.http_status < 300
            && !sheet.body_utf8.is_empty()
            && sheet.body_utf8.len() < 512 * 1024
        {
            css.push_str("\n/* inline: ");
            css.push_str(&target);
            css.push_str(" */\n");
            css.push_str(&sheet.body_utf8);
        }
    }
    if css.is_empty() {
        return html.to_string();
    }
    let block = format!("<style>{}</style>", css);
    match lower.rfind("</head>") {
        Some(idx) => {
            let mut out = String::with_capacity(html.len() + block.len());
            out.push_str(&html[..idx]);
            out.push_str(&block);
            out.push_str(&html[idx..]);
            out
        }
        None => format!("{}{}", block, html),
    }
}

fn resolve_href(base: &str, href: &str) -> String {
    let h = href.trim();
    if h.starts_with("about:") {
        return h.to_string();
    }
    if let Ok(base_url) = url::Url::parse(base) {
        if let Ok(joined) = base_url.join(h) {
            return joined.to_string();
        }
    }
    h.to_string()
}

fn build_form_submit_url(
    base_url: &str,
    form_action: Option<&str>,
    input_name: Option<&str>,
    query_val: &str,
    prefs: &FirefoxPrefs,
) -> String {
    let action = form_action.unwrap_or_else(|| prefs.search_action_url());
    let resolved = if action.starts_with("http://") || action.starts_with("https://") {
        action.to_string()
    } else {
        resolve_href(base_url, action)
    };
    let field = input_name.unwrap_or_else(|| prefs.search_param_name());
    if let Ok(mut u) = url::Url::parse(&resolved) {
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        ser.append_pair(field, query_val);
        u.set_query(Some(&ser.finish()));
        u.to_string()
    } else {
        resolved
    }
}

fn normalize_omnibox_input(raw: &str, prefs: &FirefoxPrefs) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return prefs.homepage.clone();
    }
    if t.starts_with("about:") || t.starts_with("http://") || t.starts_with("https://") {
        return if prefs.https_only && t.starts_with("http://") {
            format!("https://{}", &t[7..])
        } else {
            t.to_string()
        };
    }
    if t.contains('.') && !t.contains(' ') {
        let scheme = if prefs.https_only { "https" } else { "http" };
        return format!("{}://{}", scheme, t);
    }
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    ser.append_pair(prefs.search_param_name(), t);
    format!("{}?{}", prefs.search_action_url(), ser.finish())
}

fn apply_fetch_result(
    mut resp: net_http::HttpResponse,
    tab: &mut BrowserTab,
    ext_mgr: &ExtensionManager,
    prefs: &FirefoxPrefs,
    necko: &mut NeckoContext,
    history: &mut Vec<HistoryEntry>,
    downloads: &mut Vec<DownloadEntry>,
) {
    if let Ok(parsed) = url::Url::parse(&resp.final_url) {
        if let Some(host) = parsed.host_str() {
            if !tab.private_mode {
                necko.hsts.record_from_headers(host, &resp.headers);
                necko.normal_cookies.store_from_headers(host, parsed.path(), &resp.headers);
            } else {
                necko.private_cookies.store_from_headers(host, parsed.path(), &resp.headers);
            }
            if resp.http_status == 304 {
                if let Some(cached) = necko.cache.get(&resp.final_url) {
                    resp.http_status = cached.http_status;
                    resp.body_utf8 = cached.body_utf8;
                    resp.raw_bytes = cached.raw_bytes;
                    resp.peer_ip = cached.peer_ip;
                }
            } else if !tab.private_mode && !resp.body_utf8.is_empty() {
                necko.cache.store(
                    &resp.final_url,
                    resp.http_status,
                    &resp.body_utf8,
                    resp.raw_bytes,
                    resp.peer_ip,
                    &resp.headers,
                );
            }
        }
    }
    if !resp.body_utf8.is_empty() {
        tab.doc.parse_html(&resp.body_utf8);
        tab.real_page = RealPage::parse(&resp.body_utf8);
        let ext_css = ext_mgr.collect_injected_css(&resp.final_url);
        tab.doc.inject_extension_css(&ext_css);
        if prefs.javascript_enabled {
            for (ext_name, js) in ext_mgr.collect_injected_js(&resp.final_url) {
                tab.doc.inject_extension_js(&ext_name, &js);
            }
        }
        if !tab.private_mode {
            let title = tab.doc.title_str().to_string();
            history.push(HistoryEntry {
                title: title.clone(),
                url: resp.final_url.clone(),
            });
            if history.len() > 200 {
                history.remove(0);
            }
        }
        if resp.raw_bytes > 0 {
            let fname = resp
                .final_url
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("index.html");
            downloads.push(DownloadEntry {
                filename: fname.to_string(),
                url: resp.final_url.clone(),
                bytes: resp.raw_bytes,
                status: format!("HTTP {}", resp.http_status),
            });
            if downloads.len() > 64 {
                downloads.remove(0);
            }
        }
    } else {
        let fallback = format!(
            "<html><title>Network Error - Firefox</title>\
             <h1>Unable to connect</h1>\
             <p>Firefox can't establish a connection to {} ({}).</p>\
             <p>Run dhcp in AegisShell and click Reload (R), or open <a href=\"about:newtab\">about:newtab</a>.</p>\
             </html>",
            tab.url,
            resp.status.name()
        );
        tab.doc.parse_html(&fallback);
        tab.real_page = RealPage::parse(&fallback);
    }
    tab.resp = resp;
}

fn navigate_tab(
    tab: &mut BrowserTab,
    mut target_url: String,
    push_history: bool,
    prefs: &FirefoxPrefs,
    ext_mgr: &mut ExtensionManager,
    necko: &mut NeckoContext,
    bookmarks: &[BookmarkEntry],
    history: &[HistoryEntry],
    downloads: &[DownloadEntry],
) {
    if target_url.starts_with("http://") {
        if let Ok(mut u) = url::Url::parse(&target_url) {
            if let Some(host) = u.host_str().map(|s| s.to_string()) {
                if necko.hsts.should_upgrade_https(&host) {
                    let _ = u.set_scheme("https");
                    target_url = u.to_string();
                }
            }
        }
    }
    if push_history && tab.url != target_url {
        tab.back_history.push(tab.url.clone());
        tab.forward_history.clear();
    }
    tab.url = target_url.clone();
    tab.url_input = target_url.clone();
    tab.active_input.clear();
    tab.scroll_y = 0;
    tab.real_page = None;

    if target_url.starts_with("about:") {
        println!("[FF] about_render {}", target_url);
        tab.pending_rx = None;
        if let Some((title, html)) = render_about_page(
            &target_url,
            prefs,
            ext_mgr,
            necko,
            bookmarks,
            history,
            downloads,
            tab.private_mode,
        ) {
            println!("[FF] about_html len={}", html.len());
            tab.doc.parse_html(&html);
            println!("[FF] about_parsed");
            tab.doc.title = title;
            tab.resp = net_http::HttpResponse::err(nserror::NS_OK, &target_url);
            tab.resp.http_status = 200;
            tab.resp.raw_bytes = html.len();
        } else {
            let html = format!(
                "<html><title>About Page Not Found</title><h1>Unknown about: URL</h1><p>{}</p></html>",
                target_url
            );
            tab.doc.parse_html(&html);
        }
        return;
    }

    if let Some(blocker) = ext_mgr.is_url_blocked(&target_url) {
        tab.pending_rx = None;
        let html = format!(
            "<html><title>Blocked by {}</title>\
             <h1>Blocked by Enhanced Tracking Protection ({})</h1>\
             <p>Navigation to {} was blocked to protect your privacy.</p>\
             <p><a href=\"about:addons\">Manage Extensions</a> | <a href=\"about:newtab\">New Tab</a></p></html>",
            blocker, blocker, target_url
        );
        tab.doc.parse_html(&html);
        tab.resp = net_http::HttpResponse::err(nserror::NS_ERROR_FAILURE, &target_url);
        return;
    }

    let (cookie_hdr, etag_hdr) = if let Ok(u) = url::Url::parse(&target_url) {
        let host = u.host_str().unwrap_or("");
        let is_https = u.scheme() == "https";
        let jar = if tab.private_mode {
            &necko.private_cookies
        } else {
            &necko.normal_cookies
        };
        let c = jar.cookie_header_for(host, u.path(), is_https);
        let et = if !tab.private_mode {
            necko.cache.entries.get(&target_url).and_then(|e| e.etag.clone())
        } else {
            None
        };
        (c, et)
    } else {
        (None, None)
    };

    tab.pending_rx = Some(spawn_fetch(target_url, cookie_hdr, etag_hdr));
}

fn handle_about_action(
    action_url: &str,
    prefs: &mut FirefoxPrefs,
    ext_mgr: &mut ExtensionManager,
    bookmarks: &mut Vec<BookmarkEntry>,
    history: &mut Vec<HistoryEntry>,
    downloads: &mut Vec<DownloadEntry>,
) -> Option<&'static str> {
    let rest = action_url.strip_prefix("about:action/")?;
    if let Some(ext_id) = rest.strip_prefix("toggle_ext/") {
        ext_mgr.toggle(ext_id);
        return Some("about:addons");
    }
    if let Some(idx_str) = rest.strip_prefix("del_bookmark/") {
        if let Ok(idx) = idx_str.parse::<usize>() {
            if idx < bookmarks.len() {
                bookmarks.remove(idx);
            }
        }
        return Some("about:bookmarks");
    }
    if let Some(theme_id) = rest.strip_prefix("set_theme/") {
        let th = find_theme(theme_id);
        prefs.theme_id = th.id.to_string();
        prefs.dark_theme = th.is_dark;
        return Some("about:addons");
    }
    match rest {
        "toggle_theme" => {
            prefs.dark_theme = !prefs.dark_theme;
            prefs.theme_id = if prefs.dark_theme {
                String::from("firefox-compact-dark@mozilla.org")
            } else {
                String::from("firefox-compact-light@mozilla.org")
            };
            Some("about:preferences")
        }
        "toggle_bookmarks_bar" => {
            prefs.show_bookmarks_bar = !prefs.show_bookmarks_bar;
            Some("about:preferences")
        }
        "toggle_etp" => {
            prefs.tracking_protection = !prefs.tracking_protection;
            ext_mgr.tracking_protection_enabled = prefs.tracking_protection;
            Some("about:preferences")
        }
        "toggle_https_only" => {
            prefs.https_only = !prefs.https_only;
            Some("about:preferences")
        }
        "toggle_js" => {
            prefs.javascript_enabled = !prefs.javascript_enabled;
            Some("about:preferences")
        }
        "search/google" => {
            prefs.search_engine = String::from("google");
            Some("about:preferences")
        }
        "search/duckduckgo" => {
            prefs.search_engine = String::from("duckduckgo");
            Some("about:preferences")
        }
        "search/wikipedia" => {
            prefs.search_engine = String::from("wikipedia");
            Some("about:preferences")
        }
        "clear_history" => {
            history.clear();
            Some("about:history")
        }
        "clear_downloads" => {
            downloads.clear();
            Some("about:downloads")
        }
        _ => None,
    }
}

#[inline(always)]
unsafe fn raw_dbg(s: &[u8]) {
    let _r: i64;
    asm!(
        "syscall",
        inlateout("rax") 1u64 => _r,
        in("rdi") 1u64,
        in("rsi") s.as_ptr(),
        in("rdx") s.len(),
        lateout("rcx") _,
        lateout("r11") _,
        options(nostack)
    );
}

extern "C" fn rust_main() -> u64 {
    unsafe { raw_dbg(b"[FF] A\n"); }
    let abi = unsafe { sys0(SYS_ABI_VERSION) };
    unsafe { raw_dbg(b"[FF] B\n"); }
    if abi != 1 {
        return 1;
    }
    let ptr = unsafe { sys0(SYS_STARTUP_INFO) };
    unsafe { raw_dbg(b"[FF] C\n"); }
    if ptr <= 0 {
        return 1;
    }
    let info = unsafe { *(ptr as *const StartupInfo) };
    let handle = info.window_handle as i64;
    let w = (info.width as usize).max(320);
    let h = (info.height as usize).max(240);
    println!("[FIREFOX] info w={} h={} res={}", w, h, info.resource_size);

    let caps = purple_gecko_capabilities();
    let _ = caps.swgl_software_compositor;

    let mut pixels = vec![0u32; w * h];
    println!("[FIREFOX] pixels ok");
    let mut font = Box::new(inter::Inter::EMPTY);
    println!("[FIREFOX] font box ok");
    let font_ok = info.resource_addr != 0
        && (1..=1024 * 1024).contains(&(info.resource_size as usize))
        && font
            .load(unsafe {
                core::slice::from_raw_parts(
                    info.resource_addr as *const u8,
                    info.resource_size as usize,
                )
            })
            .is_some();
    let font_ref = if font_ok { Some(&*font) } else { None };
    // ab_glyph needs its own owned font data for vector outlines.
    let real_font: Option<FontVec> = if info.resource_addr != 0
        && (1..=1024 * 1024).contains(&(info.resource_size as usize))
    {
        let bytes = unsafe {
            core::slice::from_raw_parts(info.resource_addr as *const u8, info.resource_size as usize)
        }
        .to_vec();
        FontVec::try_from_vec(bytes).ok()
    } else {
        None
    };
    println!("[FIREFOX] font_ok={} {}x{} real_font={}", font_ok, w, h, real_font.is_some());

    let mut prefs = FirefoxPrefs::default();
    let mut ext_mgr = ExtensionManager::new();
    let mut necko = NeckoContext::new();
    println!("[FIREFOX] state init ok");
    let mut bookmarks: Vec<BookmarkEntry> = vec![
        BookmarkEntry { title: String::from("New Tab"), url: String::from("about:newtab") },
        BookmarkEntry { title: String::from("Mozilla"), url: String::from("https://www.mozilla.org/") },
        BookmarkEntry { title: String::from("Google"), url: String::from("http://www.google.com/") },
        BookmarkEntry { title: String::from("Wikipedia"), url: String::from("https://en.wikipedia.org/") },
    ];
    let mut history: Vec<HistoryEntry> = Vec::new();
    let mut downloads: Vec<DownloadEntry> = Vec::new();

    let mut initial_url = String::from("about:newtab");
    if let Ok(seed) = std::fs::read_to_string("/tmp/gecko_url.txt") {
        let trimmed = seed.trim();
        if !trimmed.is_empty() {
            initial_url = trimmed.to_string();
        }
    }

    let mut tabs: Vec<BrowserTab> = vec![BrowserTab::new(initial_url.clone(), false)];
    let mut active_tab: usize = 0;
    navigate_tab(
        &mut tabs[0],
        initial_url,
        false,
        &prefs,
        &mut ext_mgr,
        &mut necko,
        &bookmarks,
        &history,
        &downloads,
    );
    println!("[FIREFOX] initial nav ok nodes={}", tabs[0].doc.nodes.len());

    let mut hit_boxes: Vec<HitBox> = Vec::new();
    let mut editing_url = false;
    let mut editing_input = false;
    let mut editing_find = false;
    let mut find_open = false;
    let mut find_query = String::new();
    let mut find_match_idx = 0usize;
    let mut devtools_open = false;
    let mut popover = ActivePopover::None;
    let mut dirty = true;
    let mut prev_btn_down = false;
    let mut prev_rbtn_down = false;
    let mut hover_x: i32 = -1;
    let mut hover_y: i32 = -1;

    loop {
        for tab in &mut tabs {
            if let Some(ref rx) = tab.pending_rx {
                if let Ok(fetched) = rx.try_recv() {
                    apply_fetch_result(
                        fetched,
                        tab,
                        &ext_mgr,
                        &prefs,
                        &mut necko,
                        &mut history,
                        &mut downloads,
                    );
                    tab.pending_rx = None;
                    dirty = true;
                }
            }
        }

        while let Some(ev) = poll_event(handle) {
            match ev.kind {
                EVENT_CLOSE => {
                    unsafe {
                        let _ = sys1(SYS_CLOSE_WINDOW, handle as u64);
                    }
                    return 0;
                }
                EVENT_POINTER => {
                    let px = ev.arg0 as i32;
                    let py = ev.arg1 as i32;
                    if px != hover_x || py != hover_y {
                        hover_x = px;
                        hover_y = py;
                        if py < 120 || popover != ActivePopover::None || px >= (w as i32 - 18) {
                            dirty = true;
                        }
                    }
                    let btn_down = (ev.detail & 1) != 0;
                    let rbtn_down = (ev.detail & 2) != 0;
                    if rbtn_down && !prev_rbtn_down {
                        editing_url = false;
                        editing_input = false;
                        editing_find = false;
                        popover = ActivePopover::ContextMenu(px, py);
                        dirty = true;
                    }
                    prev_rbtn_down = rbtn_down;
                    if btn_down && !prev_btn_down {
                        if let Some(hb) = hit_boxes.iter().find(|b| b.contains(px, py)).cloned() {
                            match hb.action {
                                HitAction::FocusUrl => {
                                    editing_url = true;
                                    editing_input = false;
                                    editing_find = false;
                                    popover = ActivePopover::None;
                                    dirty = true;
                                }
                                HitAction::FocusInput => {
                                    editing_input = true;
                                    editing_url = false;
                                    editing_find = false;
                                    popover = ActivePopover::None;
                                    dirty = true;
                                }
                                HitAction::FocusFind => {
                                    editing_find = true;
                                    editing_url = false;
                                    editing_input = false;
                                    dirty = true;
                                }
                                HitAction::SubmitForm => {
                                    editing_input = false;
                                    editing_url = false;
                                    popover = ActivePopover::None;
                                    let tab = &mut tabs[active_tab];
                                    let target = build_form_submit_url(
                                        &tab.resp.final_url,
                                        tab.doc.form_action.as_deref(),
                                        tab.doc.form_input_name.as_deref(),
                                        &tab.active_input,
                                        &prefs,
                                    );
                                    navigate_tab(
                                        tab,
                                        target,
                                        true,
                                        &prefs,
                                        &mut ext_mgr,
                                        &mut necko,
                                        &bookmarks,
                                        &history,
                                        &downloads,
                                    );
                                    dirty = true;
                                }
                                HitAction::Reload => {
                                    popover = ActivePopover::None;
                                    let tab = &mut tabs[active_tab];
                                    let u = tab.url.clone();
                                    navigate_tab(
                                        tab,
                                        u,
                                        false,
                                        &prefs,
                                        &mut ext_mgr,
                                        &mut necko,
                                        &bookmarks,
                                        &history,
                                        &downloads,
                                    );
                                    dirty = true;
                                }
                                HitAction::Back => {
                                    popover = ActivePopover::None;
                                    let tab = &mut tabs[active_tab];
                                    if let Some(prev) = tab.back_history.pop() {
                                        tab.forward_history.push(tab.url.clone());
                                        navigate_tab(
                                            tab,
                                            prev,
                                            false,
                                            &prefs,
                                            &mut ext_mgr,
                                            &mut necko,
                                            &bookmarks,
                                            &history,
                                            &downloads,
                                        );
                                        dirty = true;
                                    }
                                }
                                HitAction::Forward => {
                                    popover = ActivePopover::None;
                                    let tab = &mut tabs[active_tab];
                                    if let Some(next) = tab.forward_history.pop() {
                                        tab.back_history.push(tab.url.clone());
                                        navigate_tab(
                                            tab,
                                            next,
                                            false,
                                            &prefs,
                                            &mut ext_mgr,
                                            &mut necko,
                                            &bookmarks,
                                            &history,
                                            &downloads,
                                        );
                                        dirty = true;
                                    }
                                }
                                HitAction::Home => {
                                    popover = ActivePopover::None;
                                    let target = prefs.homepage.clone();
                                    navigate_tab(
                                        &mut tabs[active_tab],
                                        target,
                                        true,
                                        &prefs,
                                        &mut ext_mgr,
                                        &mut necko,
                                        &bookmarks,
                                        &history,
                                        &downloads,
                                    );
                                    dirty = true;
                                }
                                HitAction::ToggleBookmark => {
                                    let cur_url = tabs[active_tab].url.clone();
                                    let cur_title = tabs[active_tab].doc.title_str().to_string();
                                    if let Some(pos) = bookmarks.iter().position(|b| b.url == cur_url) {
                                        bookmarks.remove(pos);
                                    } else {
                                        bookmarks.push(BookmarkEntry {
                                            title: cur_title,
                                            url: cur_url,
                                        });
                                    }
                                    dirty = true;
                                }
                                HitAction::ToggleTrackingShield => {
                                    popover = if popover == ActivePopover::TrackingShield {
                                        ActivePopover::None
                                    } else {
                                        ActivePopover::TrackingShield
                                    };
                                    dirty = true;
                                }
                                HitAction::ToggleExtensionsMenu => {
                                    popover = if popover == ActivePopover::Extensions {
                                        ActivePopover::None
                                    } else {
                                        ActivePopover::Extensions
                                    };
                                    dirty = true;
                                }
                                HitAction::ToggleDownloadsMenu => {
                                    popover = if popover == ActivePopover::Downloads {
                                        ActivePopover::None
                                    } else {
                                        ActivePopover::Downloads
                                    };
                                    dirty = true;
                                }
                                HitAction::ToggleAppMenu => {
                                    popover = if popover == ActivePopover::AppMenu {
                                        ActivePopover::None
                                    } else {
                                        ActivePopover::AppMenu
                                    };
                                    dirty = true;
                                }
                                HitAction::ToggleFindBar => {
                                    find_open = !find_open;
                                    editing_find = find_open;
                                    popover = ActivePopover::None;
                                    dirty = true;
                                }
                                HitAction::ToggleDevTools => {
                                    devtools_open = !devtools_open;
                                    popover = ActivePopover::None;
                                    dirty = true;
                                }
                                HitAction::ToggleBookmarksBar => {
                                    prefs.show_bookmarks_bar = !prefs.show_bookmarks_bar;
                                    popover = ActivePopover::None;
                                    dirty = true;
                                }
                                HitAction::SwitchTab(idx) => {
                                    if idx < tabs.len() {
                                        active_tab = idx;
                                        editing_url = false;
                                        editing_input = false;
                                        popover = ActivePopover::None;
                                        dirty = true;
                                    }
                                }
                                HitAction::CloseTab(idx) => {
                                    if tabs.len() > 1 && idx < tabs.len() {
                                        tabs.remove(idx);
                                        if active_tab >= tabs.len() {
                                            active_tab = tabs.len() - 1;
                                        }
                                        dirty = true;
                                    }
                                }
                                HitAction::NewTab => {
                                    popover = ActivePopover::None;
                                    let mut t = BrowserTab::new(prefs.homepage.clone(), false);
                                    navigate_tab(
                                        &mut t,
                                        prefs.homepage.clone(),
                                        false,
                                        &prefs,
                                        &mut ext_mgr,
                                        &mut necko,
                                        &bookmarks,
                                        &history,
                                        &downloads,
                                    );
                                    tabs.push(t);
                                    active_tab = tabs.len() - 1;
                                    dirty = true;
                                }
                                HitAction::NewPrivateTab => {
                                    popover = ActivePopover::None;
                                    let mut t = BrowserTab::new(String::from("about:privatebrowsing"), true);
                                    navigate_tab(
                                        &mut t,
                                        String::from("about:privatebrowsing"),
                                        false,
                                        &prefs,
                                        &mut ext_mgr,
                                        &mut necko,
                                        &bookmarks,
                                        &history,
                                        &downloads,
                                    );
                                    tabs.push(t);
                                    active_tab = tabs.len() - 1;
                                    dirty = true;
                                }
                                HitAction::ZoomIn => {
                                    tabs[active_tab].zoom_pct = (tabs[active_tab].zoom_pct + 10).min(200);
                                    dirty = true;
                                }
                                HitAction::ZoomOut => {
                                    tabs[active_tab].zoom_pct = (tabs[active_tab].zoom_pct - 10).max(60);
                                    dirty = true;
                                }
                                HitAction::ZoomReset => {
                                    tabs[active_tab].zoom_pct = 100;
                                    dirty = true;
                                }
                                HitAction::FindNext => {
                                    find_match_idx = find_match_idx.wrapping_add(1);
                                    dirty = true;
                                }
                                HitAction::FindPrev => {
                                    find_match_idx = find_match_idx.saturating_sub(1);
                                    dirty = true;
                                }
                                HitAction::ClosePopovers => {
                                    popover = ActivePopover::None;
                                    dirty = true;
                                }
                                HitAction::ScrollTo(target_y) => {
                                    tabs[active_tab].scroll_y = target_y.clamp(0, tabs[active_tab].max_scroll_y);
                                    dirty = true;
                                }
                                HitAction::ToggleExt(id) => {
                                    ext_mgr.toggle(&id);
                                    if tabs[active_tab].url.starts_with("about:addons") {
                                        let u = tabs[active_tab].url.clone();
                                        navigate_tab(
                                            &mut tabs[active_tab],
                                            u,
                                            false,
                                            &prefs,
                                            &mut ext_mgr,
                                            &mut necko,
                                            &bookmarks,
                                            &history,
                                            &downloads,
                                        );
                                    }
                                    dirty = true;
                                }
                                HitAction::Navigate(href) => {
                                    editing_url = false;
                                    editing_input = false;
                                    popover = ActivePopover::None;
                                    if let Some(refresh_page) = handle_about_action(
                                        &href,
                                        &mut prefs,
                                        &mut ext_mgr,
                                        &mut bookmarks,
                                        &mut history,
                                        &mut downloads,
                                    ) {
                                        navigate_tab(
                                            &mut tabs[active_tab],
                                            refresh_page.to_string(),
                                            false,
                                            &prefs,
                                            &mut ext_mgr,
                                            &mut necko,
                                            &bookmarks,
                                            &history,
                                            &downloads,
                                        );
                                    } else {
                                        let target = resolve_href(&tabs[active_tab].resp.final_url, &href);
                                        navigate_tab(
                                            &mut tabs[active_tab],
                                            target,
                                            true,
                                            &prefs,
                                            &mut ext_mgr,
                                            &mut necko,
                                            &bookmarks,
                                            &history,
                                            &downloads,
                                        );
                                    }
                                    dirty = true;
                                }
                            }
                        } else {
                            editing_url = false;
                            editing_input = false;
                            editing_find = false;
                            popover = ActivePopover::None;
                            dirty = true;
                        }
                    }
                    prev_btn_down = btn_down;
                }
                EVENT_KEY => {
                    let ch = (ev.arg0 & 0xFF) as u8;
                    let mods = ev.detail;
                    let ctrl = (mods & 2) != 0;

                    if editing_url {
                        match ch {
                            b'\r' | b'\n' => {
                                editing_url = false;
                                let target = normalize_omnibox_input(&tabs[active_tab].url_input, &prefs);
                                navigate_tab(
                                    &mut tabs[active_tab],
                                    target,
                                    true,
                                    &prefs,
                                    &mut ext_mgr,
                                    &mut necko,
                                    &bookmarks,
                                    &history,
                                    &downloads,
                                );
                                dirty = true;
                            }
                            27 => {
                                editing_url = false;
                                tabs[active_tab].url_input = tabs[active_tab].url.clone();
                                dirty = true;
                            }
                            8 | 127 => {
                                tabs[active_tab].url_input.pop();
                                dirty = true;
                            }
                            0x20..=0x7E => {
                                tabs[active_tab].url_input.push(ch as char);
                                dirty = true;
                            }
                            _ => {}
                        }
                    } else if editing_input {
                        match ch {
                            b'\r' | b'\n' => {
                                editing_input = false;
                                let tab = &mut tabs[active_tab];
                                let target = build_form_submit_url(
                                    &tab.resp.final_url,
                                    tab.doc.form_action.as_deref(),
                                    tab.doc.form_input_name.as_deref(),
                                    &tab.active_input,
                                    &prefs,
                                );
                                navigate_tab(
                                    tab,
                                    target,
                                    true,
                                    &prefs,
                                    &mut ext_mgr,
                                    &mut necko,
                                    &bookmarks,
                                    &history,
                                    &downloads,
                                );
                                dirty = true;
                            }
                            27 => {
                                editing_input = false;
                                dirty = true;
                            }
                            8 | 127 => {
                                tabs[active_tab].active_input.pop();
                                dirty = true;
                            }
                            0x20..=0x7E => {
                                tabs[active_tab].active_input.push(ch as char);
                                dirty = true;
                            }
                            _ => {}
                        }
                    } else if editing_find {
                        match ch {
                            b'\r' | b'\n' => {
                                find_match_idx = find_match_idx.wrapping_add(1);
                                dirty = true;
                            }
                            27 => {
                                editing_find = false;
                                find_open = false;
                                dirty = true;
                            }
                            8 | 127 => {
                                find_query.pop();
                                find_match_idx = 0;
                                dirty = true;
                            }
                            0x20..=0x7E => {
                                find_query.push(ch as char);
                                find_match_idx = 0;
                                dirty = true;
                            }
                            _ => {}
                        }
                    } else if ctrl && (ch == b'l' || ch == b'L' || ch == 12) {
                        editing_url = true;
                        dirty = true;
                    } else if ctrl && (ch == b'b' || ch == b'B' || ch == 2) {
                        prefs.show_bookmarks_bar = !prefs.show_bookmarks_bar;
                        dirty = true;
                    } else if ctrl && (ch == b'r' || ch == b'R' || ch == 18) {
                        let tab = &mut tabs[active_tab];
                        let u = tab.url.clone();
                        navigate_tab(
                            tab,
                            u,
                            false,
                            &prefs,
                            &mut ext_mgr,
                            &mut necko,
                            &bookmarks,
                            &history,
                            &downloads,
                        );
                        dirty = true;
                    } else if ctrl && (ch == b't' || ch == b'T' || ch == 20) {
                        let mut t = BrowserTab::new(prefs.homepage.clone(), false);
                        navigate_tab(
                            &mut t,
                            prefs.homepage.clone(),
                            false,
                            &prefs,
                            &mut ext_mgr,
                            &mut necko,
                            &bookmarks,
                            &history,
                            &downloads,
                        );
                        tabs.push(t);
                        active_tab = tabs.len() - 1;
                        dirty = true;
                    } else if ctrl && (ch == b'w' || ch == b'W' || ch == 23) {
                        if tabs.len() > 1 {
                            tabs.remove(active_tab);
                            if active_tab >= tabs.len() {
                                active_tab = tabs.len() - 1;
                            }
                            dirty = true;
                        }
                    } else if ctrl && (ch == b'f' || ch == b'F' || ch == 6) {
                        find_open = !find_open;
                        editing_find = find_open;
                        dirty = true;
                    } else if ch == b'q' || ch == b'Q' || ch == 27 {
                        if popover != ActivePopover::None {
                            popover = ActivePopover::None;
                            dirty = true;
                        } else {
                            unsafe {
                                let _ = sys1(SYS_CLOSE_WINDOW, handle as u64);
                            }
                            return 0;
                        }
                    } else if ch == b'g' || ch == b'G' || ch == b'/' {
                        editing_url = true;
                        dirty = true;
                    } else if ch == b'f' || ch == b'F' {
                        editing_input = true;
                        dirty = true;
                    } else if ch == b'd' || ch == b'D' {
                        devtools_open = !devtools_open;
                        dirty = true;
                    } else if ch == b'b' || ch == b'B' || ch == 8 {
                        let tab = &mut tabs[active_tab];
                        if let Some(prev) = tab.back_history.pop() {
                            tab.forward_history.push(tab.url.clone());
                            navigate_tab(
                                tab,
                                prev,
                                false,
                                &prefs,
                                &mut ext_mgr,
                                &mut necko,
                                &bookmarks,
                                &history,
                                &downloads,
                            );
                            dirty = true;
                        }
                    } else if ch == b'r' || ch == b'R' {
                        let tab = &mut tabs[active_tab];
                        let u = tab.url.clone();
                        navigate_tab(
                            tab,
                            u,
                            false,
                            &prefs,
                            &mut ext_mgr,
                            &mut necko,
                            &bookmarks,
                            &history,
                            &downloads,
                        );
                        dirty = true;
                    } else if ch == b'+' || ch == b'=' {
                        tabs[active_tab].zoom_pct = (tabs[active_tab].zoom_pct + 10).min(200);
                        dirty = true;
                    } else if ch == b'-' {
                        tabs[active_tab].zoom_pct = (tabs[active_tab].zoom_pct - 10).max(60);
                        dirty = true;
                    } else if ch == b'0' {
                        tabs[active_tab].zoom_pct = 100;
                        dirty = true;
                    } else if (b'1'..=b'9').contains(&ch) {
                        let idx = (ch - b'1') as usize;
                        if let Some(href) = tabs[active_tab].doc.links.get(idx).cloned() {
                            let target = resolve_href(&tabs[active_tab].resp.final_url, &href);
                            navigate_tab(
                                &mut tabs[active_tab],
                                target,
                                true,
                                &prefs,
                                &mut ext_mgr,
                                &mut necko,
                                &bookmarks,
                                &history,
                                &downloads,
                            );
                            dirty = true;
                        }
                    } else if ch == b'j' || ch == b'J' {
                        let tab = &mut tabs[active_tab];
                        tab.scroll_y = (tab.scroll_y + 32).min(tab.max_scroll_y);
                        dirty = true;
                    } else if ch == b'k' || ch == b'K' {
                        let tab = &mut tabs[active_tab];
                        tab.scroll_y = (tab.scroll_y - 32).max(0);
                        dirty = true;
                    }
                }
                _ => {}
            }
        }

        if dirty {
            if let Some(page) = tabs[active_tab].real_page.as_mut() {
                page.ensure_layout(w as f32, real_font.as_ref());
            }
            let tab_views: Vec<TabViewInfo<'_>> = tabs
                .iter()
                .map(|t| TabViewInfo {
                    title: t.doc.title_str(),
                    loading: t.pending_rx.is_some(),
                    private_mode: t.private_mode,
                })
                .collect();
            let cur = &tabs[active_tab];
            let is_bookmarked = bookmarks.iter().any(|b| b.url == cur.url);
            let frame_state = FirefoxFrameState {
                tabs: &tab_views,
                active_tab,
                url: &cur.url,
                url_input: &cur.url_input,
                editing_url,
                editing_input,
                active_input: &cur.active_input,
                loading: cur.pending_rx.is_some(),
                can_back: !cur.back_history.is_empty(),
                can_forward: !cur.forward_history.is_empty(),
                is_bookmarked,
                zoom_pct: cur.zoom_pct,
                private_mode: cur.private_mode,
                ip: cur.resp.peer_ip,
                http_status: cur.resp.http_status,
                total_bytes: cur.resp.raw_bytes,
                was_gzip: cur.resp.was_gzip,
                status: cur.resp.status,
                doc: &cur.doc,
                real_page: cur.real_page.as_ref(),
                real_font: real_font.as_ref(),
                scroll_y: cur.scroll_y,
                max_scroll_y: cur.max_scroll_y,
                hover_x,
                hover_y,
                prefs: &prefs,
                ext_mgr: &ext_mgr,
                bookmarks: &bookmarks,
                history: &history,
                downloads: &downloads,
                popover,
                find_open,
                find_query: &find_query,
                find_match_idx,
                devtools_open,
            };
            let max_s = render_firefox_frame(
                &mut pixels,
                w,
                h,
                font_ref,
                &frame_state,
                &mut hit_boxes,
            );
            tabs[active_tab].max_scroll_y = max_s;
            let pr = unsafe { purple_widget_present_argb32(handle, pixels.as_ptr(), w as u32, h as u32) };
            println!("[FIREFOX] presented rc={}", pr);
            dirty = false;
        }
        unsafe {
            let _ = sys1(SYS_TASK_SLEEP, 2);
        }
    }
}

fn poll_event(handle: i64) -> Option<GeckoWindowEvent> {
    let mut ev = GeckoWindowEvent::default();
    let r = unsafe { purple_widget_poll_event(handle, &mut ev) };
    if r == 1 {
        Some(ev)
    } else {
        None
    }
}
