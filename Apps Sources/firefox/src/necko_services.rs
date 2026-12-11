/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

//! Necko Network Services: CookieJar (`nsICookieService` / RFC 6265),
//! HTTP Cache (`nsICacheStorage`), and HSTS (`nsISiteSecurityService`).

use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: String,
}

#[derive(Default)]
pub struct CookieJar {
    pub cookies: Vec<Cookie>,
}

impl CookieJar {
    pub fn store_from_headers(&mut self, host: &str, req_path: &str, headers: &[(String, String)]) {
        let host_low = host.to_ascii_lowercase();
        let default_path = req_path
            .rsplit_once('/')
            .map(|(p, _)| if p.is_empty() { "/" } else { p })
            .unwrap_or("/");

        for (k, v) in headers {
            if !k.eq_ignore_ascii_case("set-cookie") {
                continue;
            }
            let mut parts = v.split(';');
            let Some(nv) = parts.next() else { continue };
            let Some((name, val)) = nv.split_once('=') else { continue };
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let val = val.trim();

            let mut domain = host_low.clone();
            let mut path = default_path.to_string();
            let mut secure = false;
            let mut http_only = false;
            let mut same_site = String::from("Lax");
            let mut delete = false;

            for attr in parts {
                let a = attr.trim();
                if a.eq_ignore_ascii_case("secure") {
                    secure = true;
                } else if a.eq_ignore_ascii_case("httponly") {
                    http_only = true;
                } else if let Some((ak, av)) = a.split_once('=') {
                    let ak = ak.trim();
                    let av = av.trim();
                    if ak.eq_ignore_ascii_case("domain") {
                        let d = av.trim_start_matches('.').to_ascii_lowercase();
                        if host_low == d || host_low.ends_with(&format!(".{d}")) {
                            domain = d;
                        }
                    } else if ak.eq_ignore_ascii_case("path") && av.starts_with('/') {
                        path = av.to_string();
                    } else if ak.eq_ignore_ascii_case("samesite") {
                        same_site = av.to_string();
                    } else if ak.eq_ignore_ascii_case("max-age") && av == "0" {
                        delete = true;
                    }
                }
            }

            self.cookies
                .retain(|c| !(c.name == name && c.domain == domain && c.path == path));
            if !delete {
                if self.cookies.len() >= 256 {
                    self.cookies.remove(0);
                }
                self.cookies.push(Cookie {
                    name: name.to_string(),
                    value: val.to_string(),
                    domain,
                    path,
                    secure,
                    http_only,
                    same_site,
                });
            }
        }
    }

    pub fn cookie_header_for(&self, host: &str, path: &str, is_https: bool) -> Option<String> {
        let host_low = host.to_ascii_lowercase();
        let mut pairs = Vec::new();
        for c in &self.cookies {
            if c.secure && !is_https {
                continue;
            }
            let domain_match = host_low == c.domain || host_low.ends_with(&format!(".{}", c.domain));
            let path_match = path.starts_with(&c.path);
            if domain_match && path_match {
                pairs.push(format!("{}={}", c.name, c.value));
            }
        }
        if pairs.is_empty() {
            None
        } else {
            Some(pairs.join("; "))
        }
    }
}

#[derive(Clone, Debug)]
pub struct CachedEntry {
    pub url: String,
    pub http_status: u16,
    pub body_utf8: String,
    pub etag: Option<String>,
    pub raw_bytes: usize,
    pub peer_ip: [u8; 4],
}

#[derive(Default)]
pub struct HttpCache {
    pub entries: HashMap<String, CachedEntry>,
    pub hits: u32,
    pub misses: u32,
}

impl HttpCache {
    pub fn get(&mut self, url: &str) -> Option<CachedEntry> {
        if let Some(e) = self.entries.get(url).cloned() {
            self.hits = self.hits.saturating_add(1);
            Some(e)
        } else {
            self.misses = self.misses.saturating_add(1);
            None
        }
    }

    pub fn store(&mut self, url: &str, http_status: u16, body: &str, raw_bytes: usize, peer_ip: [u8; 4], headers: &[(String, String)]) {
        if http_status != 200 || body.is_empty() {
            return;
        }
        let mut no_store = false;
        let mut etag = None;
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("cache-control") && v.to_ascii_lowercase().contains("no-store") {
                no_store = true;
            } else if k.eq_ignore_ascii_case("etag") {
                etag = Some(v.clone());
            }
        }
        if no_store {
            return;
        }
        if self.entries.len() >= 64 {
            if let Some(first_key) = self.entries.keys().next().cloned() {
                self.entries.remove(&first_key);
            }
        }
        self.entries.insert(
            url.to_string(),
            CachedEntry {
                url: url.to_string(),
                http_status,
                body_utf8: body.to_string(),
                etag,
                raw_bytes,
                peer_ip,
            },
        );
    }
}

#[derive(Default)]
pub struct HstsStore {
    /// Maps lowercase host -> include_subdomains
    pub hosts: HashMap<String, bool>,
}

impl HstsStore {
    pub fn record_from_headers(&mut self, host: &str, headers: &[(String, String)]) {
        let host_low = host.to_ascii_lowercase();
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("strict-transport-security") {
                let low = v.to_ascii_lowercase();
                if low.contains("max-age=0") {
                    self.hosts.remove(&host_low);
                } else if low.contains("max-age=") {
                    let inc_sub = low.contains("includesubdomains");
                    self.hosts.insert(host_low.clone(), inc_sub);
                }
            }
        }
    }

    pub fn should_upgrade_https(&self, host: &str) -> bool {
        let host_low = host.to_ascii_lowercase();
        if self.hosts.contains_key(&host_low) {
            return true;
        }
        for (h, inc_sub) in &self.hosts {
            if *inc_sub && host_low.ends_with(&format!(".{h}")) {
                return true;
            }
        }
        false
    }
}

pub struct NeckoContext {
    pub normal_cookies: CookieJar,
    pub private_cookies: CookieJar,
    pub cache: HttpCache,
    pub hsts: HstsStore,
}

impl NeckoContext {
    pub fn new() -> Self {
        let mut hsts = HstsStore::default();
        // Preload key Mozilla/HTTPS domains (nsISiteSecurityService preload list subset)
        hsts.hosts.insert(String::from("mozilla.org"), true);
        hsts.hosts.insert(String::from("wikipedia.org"), true);
        hsts.hosts.insert(String::from("github.com"), true);
        Self {
            normal_cookies: CookieJar::default(),
            private_cookies: CookieJar::default(),
            cache: HttpCache::default(),
            hsts,
        }
    }
}
