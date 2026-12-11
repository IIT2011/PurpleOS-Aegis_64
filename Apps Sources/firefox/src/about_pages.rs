/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

//! Official Firefox `about:` internal pages (`about:newtab`, `about:home`,
//! `about:addons`, `about:preferences`, `about:history`, `about:bookmarks`,
//! `about:downloads`, `about:config`, `about:support`, `about:privatebrowsing`).

use crate::extensions::ExtensionManager;
use crate::necko_services::NeckoContext;
use crate::themes::{find_theme, OFFICIAL_THEMES};

#[derive(Clone, Debug)]
pub struct BookmarkEntry {
    pub title: String,
    pub url: String,
}

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub title: String,
    pub url: String,
}

#[derive(Clone, Debug)]
pub struct DownloadEntry {
    pub filename: String,
    pub url: String,
    pub bytes: usize,
    pub status: String,
}

#[derive(Clone, Debug)]
pub struct FirefoxPrefs {
    pub dark_theme: bool,
    pub theme_id: String,
    pub tracking_protection: bool,
    pub javascript_enabled: bool,
    pub https_only: bool,
    pub show_bookmarks_bar: bool,
    pub search_engine: String, // "google" | "duckduckgo" | "wikipedia"
    pub homepage: String,
}

impl Default for FirefoxPrefs {
    fn default() -> Self {
        Self {
            dark_theme: true,
            theme_id: String::from("firefox-compact-dark@mozilla.org"),
            tracking_protection: true,
            javascript_enabled: true,
            https_only: false,
            show_bookmarks_bar: true,
            search_engine: String::from("google"),
            homepage: String::from("about:newtab"),
        }
    }
}

impl FirefoxPrefs {
    pub fn search_action_url(&self) -> &'static str {
        match self.search_engine.as_str() {
            "duckduckgo" => "https://duckduckgo.com/",
            "wikipedia" => "https://en.wikipedia.org/w/index.php",
            _ => "https://www.google.com/search",
        }
    }

    pub fn search_param_name(&self) -> &'static str {
        match self.search_engine.as_str() {
            "wikipedia" => "search",
            _ => "q",
        }
    }

    pub fn search_label(&self) -> &'static str {
        match self.search_engine.as_str() {
            "duckduckgo" => "DuckDuckGo",
            "wikipedia" => "Wikipedia",
            _ => "Google",
        }
    }
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn render_about_page(
    url: &str,
    prefs: &FirefoxPrefs,
    ext_mgr: &ExtensionManager,
    necko: &NeckoContext,
    bookmarks: &[BookmarkEntry],
    history: &[HistoryEntry],
    downloads: &[DownloadEntry],
    private_mode: bool,
) -> Option<(String, String)> {
    let base = url.split('?').next().unwrap_or(url).trim_end_matches('/');
    let active_theme = find_theme(&prefs.theme_id);
    let (bg, fg, card_bg, muted, accent) = if private_mode {
        ("#25003e", "#fbfbfe", "#32104e", "#c8b2e8", "#a855f7")
    } else {
        (
            active_theme.ntp_bg,
            active_theme.ntp_fg,
            active_theme.ntp_card,
            active_theme.ntp_muted,
            active_theme.ntp_accent,
        )
    };

    let common_style = format!(
        "<style>\
         body {{ background-color: {bg}; color: {fg}; }}\
         h1 {{ color: {fg}; }}\
         h2 {{ color: {accent}; }}\
         p, li {{ color: {muted}; }}\
         a {{ color: {accent}; }}\
         .card {{ background-color: {card_bg}; }}\
         </style>"
    );

    match base {
        "about:newtab" | "about:home" => {
            if private_mode {
                return render_about_page(
                    "about:privatebrowsing",
                    prefs,
                    ext_mgr,
                    necko,
                    bookmarks,
                    history,
                    downloads,
                    true,
                );
            }
            let mut bm_links = String::new();
            for b in bookmarks.iter().take(6) {
                bm_links.push_str(&format!(
                    "<li><a href=\"{}\">{}</a> — {}</li>",
                    html_escape(&b.url),
                    html_escape(&b.title),
                    html_escape(&b.url)
                ));
            }
            let html = format!(
                "<html><head><title>New Tab - Firefox</title>{common_style}</head><body>\
                 <h1>Firefox</h1>\
                 <p>PurpleOS Native Edition • WebRender + Stylo + TLS 1.3 + HTTP/2</p>\
                 <form action=\"{}\" method=\"get\">\
                 <input type=\"text\" name=\"{}\" placeholder=\"Search with {} or enter address\" />\
                 <input type=\"submit\" value=\"Search\" />\
                 </form>\
                 <h2>Top Sites &amp; Shortcuts</h2>\
                 <ul>\
                 <li><a href=\"https://www.mozilla.org/\">Mozilla</a></li>\
                 <li><a href=\"https://en.wikipedia.org/\">Wikipedia</a></li>\
                 <li><a href=\"https://www.google.com/\">Google</a></li>\
                 <li><a href=\"https://duckduckgo.com/\">DuckDuckGo</a></li>\
                 <li><a href=\"about:addons\">Extensions &amp; Themes (about:addons)</a></li>\
                 <li><a href=\"about:preferences\">Firefox Settings (about:preferences)</a></li>\
                 <li><a href=\"about:support\">Troubleshooting Info (about:support)</a></li>\
                 </ul>\
                 <h2>Bookmarks</h2>\
                 <ul>{bm_links}</ul>\
                 <h2>Privacy Protection</h2>\
                 <p>Enhanced Tracking Protection: {} • Trackers Blocked: {}</p>\
                 </body></html>",
                prefs.search_action_url(),
                prefs.search_param_name(),
                prefs.search_label(),
                if prefs.tracking_protection { "ON (Strict)" } else { "OFF" },
                ext_mgr.total_trackers_blocked,
            );
            Some((String::from("New Tab"), html))
        }
        "about:privatebrowsing" => {
            let html = format!(
                "<html><head><title>Private Browsing - Firefox</title>{common_style}</head><body>\
                 <h1>Private Browsing</h1>\
                 <p>Firefox clears your search and browsing history when you close all private tabs. \
                 This does not make you anonymous on the internet, but keeps local activity private.</p>\
                 <form action=\"{}\" method=\"get\">\
                 <input type=\"text\" name=\"{}\" placeholder=\"Search privately with {}\" />\
                 <input type=\"submit\" value=\"Private Search\" />\
                 </form>\
                 <h2>Privacy Guarantees</h2>\
                 <ul>\
                 <li>History is not recorded for Private Tabs</li>\
                 <li>Enhanced Tracking Protection: Active</li>\
                 <li>TLS 1.3 + HTTP/2 ALPN enforced where available</li>\
                 </ul>\
                 </body></html>",
                prefs.search_action_url(),
                prefs.search_param_name(),
                prefs.search_label(),
            );
            Some((String::from("Private Browsing"), html))
        }
        "about:addons" => {
            let mut items = String::new();
            for ext in &ext_mgr.extensions {
                let status = if ext.enabled { "ENABLED" } else { "DISABLED" };
                let action_lbl = if ext.enabled { "Disable" } else { "Enable" };
                let perms = if ext.permissions.is_empty() {
                    String::from("none")
                } else {
                    ext.permissions.join(", ")
                };
                items.push_str(&format!(
                    "<li><b>{}</b> v{} (MV{}) [{}] — {} \
                     <a href=\"about:action/toggle_ext/{}\">[{}]</a><br/>\
                     Permissions: {} | Blocked: {}</li>",
                    html_escape(&ext.name),
                    html_escape(&ext.version),
                    ext.manifest_version,
                    status,
                    html_escape(&ext.description),
                    html_escape(&ext.id),
                    action_lbl,
                    html_escape(&perms),
                    ext.blocked_count,
                ));
            }
            let mut theme_items = String::new();
            for th in OFFICIAL_THEMES {
                let active = th.id == prefs.theme_id;
                theme_items.push_str(&format!(
                    "<li><b>{}</b> {} — <a href=\"about:action/set_theme/{}\">[{}]</a></li>",
                    html_escape(th.name),
                    if active { "[ACTIVE]" } else { "" },
                    html_escape(th.id),
                    if active { "Active" } else { "Enable Theme" },
                ));
            }
            let html = format!(
                "<html><head><title>Add-ons Manager</title>{common_style}</head><body>\
                 <h1>Add-ons &amp; Themes Manager</h1>\
                 <h2>Extensions (WebExtensions)</h2>\
                 <ul>{items}</ul>\
                 <h2>Official Firefox Themes ({} built-in)</h2>\
                 <ul>{theme_items}</ul>\
                 <p><a href=\"about:newtab\">Back to New Tab</a> | <a href=\"about:preferences\">Open Settings</a></p>\
                 </body></html>",
                OFFICIAL_THEMES.len(),
            );
            Some((String::from("Add-ons Manager"), html))
        }
        "about:preferences" | "about:settings" => {
            let html = format!(
                "<html><head><title>Settings - Firefox</title>{common_style}</head><body>\
                 <h1>Firefox Settings (about:preferences)</h1>\
                 <h2>Appearance &amp; Theme</h2>\
                 <ul>\
                 <li>Proton Theme: <b>{}</b> — <a href=\"about:action/toggle_theme\">[Switch Dark/Light]</a> | <a href=\"about:addons\">[Browse All {} Themes]</a></li>\
                 <li>Bookmarks Toolbar: <b>{}</b> — <a href=\"about:action/toggle_bookmarks_bar\">[Toggle Bookmarks Bar]</a></li>\
                 </ul>\
                 <h2>Privacy &amp; Security</h2>\
                 <ul>\
                 <li>Enhanced Tracking Protection: <b>{}</b> — <a href=\"about:action/toggle_etp\">[Toggle ETP]</a></li>\
                 <li>HTTPS-Only Mode: <b>{}</b> — <a href=\"about:action/toggle_https_only\">[Toggle HTTPS-Only]</a></li>\
                 <li>JavaScript Engine (SpiderMonkey Pure-Rust): <b>{}</b> — <a href=\"about:action/toggle_js\">[Toggle JavaScript]</a></li>\
                 </ul>\
                 <h2>Default Search Engine</h2>\
                 <ul>\
                 <li>Current: <b>{}</b></li>\
                 <li><a href=\"about:action/search/google\">Use Google</a> | \
                 <a href=\"about:action/search/duckduckgo\">Use DuckDuckGo</a> | \
                 <a href=\"about:action/search/wikipedia\">Use Wikipedia</a></li>\
                 </ul>\
                 <p><a href=\"about:addons\">Manage Extensions</a> | <a href=\"about:config\">Advanced (about:config)</a> | <a href=\"about:support\">Troubleshooting</a></p>\
                 </body></html>",
                if prefs.dark_theme { "Proton Dark" } else { "Proton Light" },
                OFFICIAL_THEMES.len(),
                if prefs.show_bookmarks_bar { "Visible" } else { "Hidden" },
                if prefs.tracking_protection { "Strict (Enabled)" } else { "Disabled" },
                if prefs.https_only { "Enabled" } else { "Disabled" },
                if prefs.javascript_enabled { "Enabled" } else { "Disabled" },
                prefs.search_label(),
            );
            Some((String::from("Settings"), html))
        }
        "about:history" => {
            let mut list = String::new();
            if history.is_empty() {
                list.push_str("<li>No browsing history recorded yet.</li>");
            } else {
                for h in history.iter().rev().take(40) {
                    list.push_str(&format!(
                        "<li><a href=\"{}\">{}</a> — {}</li>",
                        html_escape(&h.url),
                        html_escape(&h.title),
                        html_escape(&h.url)
                    ));
                }
            }
            let html = format!(
                "<html><head><title>History - Firefox</title>{common_style}</head><body>\
                 <h1>Browsing History</h1>\
                 <p><a href=\"about:action/clear_history\">[Clear Recent History]</a></p>\
                 <ul>{list}</ul>\
                 </body></html>"
            );
            Some((String::from("History"), html))
        }
        "about:bookmarks" => {
            let mut list = String::new();
            if bookmarks.is_empty() {
                list.push_str("<li>No bookmarks saved. Click the ☆ star in the address bar to bookmark a page.</li>");
            } else {
                for (i, b) in bookmarks.iter().enumerate() {
                    list.push_str(&format!(
                        "<li><a href=\"{}\">{}</a> ({}) <a href=\"about:action/del_bookmark/{}\">[Remove]</a></li>",
                        html_escape(&b.url),
                        html_escape(&b.title),
                        html_escape(&b.url),
                        i
                    ));
                }
            }
            let html = format!(
                "<html><head><title>Bookmarks - Firefox</title>{common_style}</head><body>\
                 <h1>Bookmarks Library</h1>\
                 <ul>{list}</ul>\
                 </body></html>"
            );
            Some((String::from("Bookmarks"), html))
        }
        "about:downloads" => {
            let mut list = String::new();
            if downloads.is_empty() {
                list.push_str("<li>No downloads yet in this session.</li>");
            } else {
                for d in downloads.iter().rev().take(30) {
                    list.push_str(&format!(
                        "<li><b>{}</b> — {} bytes ({}) — {}</li>",
                        html_escape(&d.filename),
                        d.bytes,
                        html_escape(&d.status),
                        html_escape(&d.url)
                    ));
                }
            }
            let html = format!(
                "<html><head><title>Downloads - Firefox</title>{common_style}</head><body>\
                 <h1>Downloads</h1>\
                 <p><a href=\"about:action/clear_downloads\">[Clear Downloads]</a></p>\
                 <ul>{list}</ul>\
                 </body></html>"
            );
            Some((String::from("Downloads"), html))
        }
        "about:config" => {
            let html = format!(
                "<html><head><title>about:config - Firefox</title>{common_style}</head><body>\
                 <h1>Advanced Configuration (about:config)</h1>\
                 <p>Proceed with caution. Live runtime preferences for Purple Gecko:</p>\
                 <ul>\
                 <li>browser.theme.dark = <b>{}</b> <a href=\"about:action/toggle_theme\">[toggle]</a></li>\
                 <li>privacy.trackingprotection.enabled = <b>{}</b> <a href=\"about:action/toggle_etp\">[toggle]</a></li>\
                 <li>javascript.enabled = <b>{}</b> <a href=\"about:action/toggle_js\">[toggle]</a></li>\
                 <li>dom.security.https_only_mode = <b>{}</b> <a href=\"about:action/toggle_https_only\">[toggle]</a></li>\
                 <li>browser.toolbars.bookmarks.visibility = <b>{}</b> <a href=\"about:action/toggle_bookmarks_bar\">[toggle]</a></li>\
                 <li>gfx.webrender.all = <b>true</b></li>\
                 <li>network.http.http2.enabled = <b>true</b></li>\
                 <li>security.tls.version.max = <b>4 (TLS 1.3)</b></li>\
                 </ul>\
                 </body></html>",
                prefs.dark_theme,
                prefs.tracking_protection,
                prefs.javascript_enabled,
                prefs.https_only,
                prefs.show_bookmarks_bar,
            );
            Some((String::from("about:config"), html))
        }
        "about:support" | "about:firefox" => {
            let html = format!(
                "<html><head><title>Troubleshooting Information</title>{common_style}</head><body>\
                 <h1>Application Basics — Firefox (Purple Gecko)</h1>\
                 <ul>\
                 <li>Name: Firefox Desktop (PurpleOS Native Port)</li>\
                 <li>Version: 134.0a1 (Gecko / Stylo / WebRender)</li>\
                 <li>Target ABI: x86_64-aegis64 (GUI ABI v1, W^X Enforced)</li>\
                 <li>Graphics Compositor: WebRender DisplayListBuilder + SWGL ARGB8888</li>\
                 <li>CSS Engine: Stylo cssparser 0.38 + selectors 0.26</li>\
                 <li>JavaScript Engine: Pure-Rust ECMAScript VM + DomBridge</li>\
                 <li>Networking: Necko HTTP/2 (RFC 7540 + HPACK) + HTTP/1.1 + TLS 1.3 (ALPN h2)</li>\
                 <li>Active Extensions: {} / {}</li>\
                 <li>Necko Cache: {} entries ({} hits / {} misses) | Cookies: {} | HSTS Hosts: {}</li>\
                 </ul>\
                 <p><a href=\"about:cache\">Inspect Necko Cache &amp; Cookies (about:cache)</a></p>\
                 </body></html>",
                ext_mgr.extensions.iter().filter(|e| e.enabled).count(),
                ext_mgr.extensions.len(),
                necko.cache.entries.len(),
                necko.cache.hits,
                necko.cache.misses,
                necko.normal_cookies.cookies.len(),
                necko.hsts.hosts.len(),
            );
            Some((String::from("Troubleshooting Information"), html))
        }
        "about:cache" | "about:networking" => {
            let mut cache_rows = String::new();
            for (u, e) in &necko.cache.entries {
                cache_rows.push_str(&format!(
                    "<li>{} — HTTP {} ({}B)</li>",
                    html_escape(u),
                    e.http_status,
                    e.raw_bytes
                ));
            }
            if cache_rows.is_empty() {
                cache_rows.push_str("<li>Cache is empty.</li>");
            }
            let mut cookie_rows = String::new();
            for c in &necko.normal_cookies.cookies {
                cookie_rows.push_str(&format!(
                    "<li><b>{}</b> ({}{}) — SameSite={} Secure={} HttpOnly={}</li>",
                    html_escape(&c.name),
                    html_escape(&c.domain),
                    html_escape(&c.path),
                    html_escape(&c.same_site),
                    c.secure,
                    c.http_only
                ));
            }
            if cookie_rows.is_empty() {
                cookie_rows.push_str("<li>No cookies stored.</li>");
            }
            let html = format!(
                "<html><head><title>Necko Networking &amp; Cache</title>{common_style}</head><body>\
                 <h1>Necko Networking, Cache &amp; Security</h1>\
                 <p>Cache Hits: {} | Cache Misses: {} | HSTS Hosts: {}</p>\
                 <h2>HTTP Cache (nsICacheStorage)</h2>\
                 <ul>{cache_rows}</ul>\
                 <h2>CookieJar (nsICookieService / RFC 6265)</h2>\
                 <ul>{cookie_rows}</ul>\
                 </body></html>",
                necko.cache.hits,
                necko.cache.misses,
                necko.hsts.hosts.len(),
            );
            Some((String::from("Necko Networking"), html))
        }
        _ => None,
    }
}
