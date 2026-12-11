/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */
#![no_main]

#[path = "../../../sdk/gui/inter.rs"]
mod inter;
mod css_engine;
mod html_render;
mod net_http;
mod nserror;
mod tls13;

use core::arch::{asm, naked_asm};
use html_render::{HitAction, HitBox};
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

fn apply_fetch_result(
    resp: net_http::HttpResponse,
    doc: &mut html_render::ParsedDocument,
    fallback_url: &str,
) -> net_http::HttpResponse {
    if !resp.body_utf8.is_empty() {
        doc.parse_html(&resp.body_utf8);
    } else {
        let fallback = format!(
            "<html><title>Purple Gecko</title><h1>Waiting for network</h1><p>Run dhcp in AegisShell and press R to reload {}</p></html>",
            fallback_url
        );
        doc.parse_html(&fallback);
    }
    resp
}

fn spawn_fetch(url: String) -> std::sync::mpsc::Receiver<net_http::HttpResponse> {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new()
        .name(String::from("gecko-fetch"))
        .spawn(move || {
            let resp = net_http::http_get_url(&url);
            let _ = tx.send(resp);
        });
    rx
}

fn build_form_submit_url(
    base_url: &str,
    form_action: Option<&str>,
    input_name: Option<&str>,
    query_val: &str,
) -> String {
    let action = form_action.unwrap_or("/search");
    let resolved = resolve_href(base_url, action);
    let field = input_name.unwrap_or("q");
    if let Ok(mut u) = url::Url::parse(&resolved) {
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        ser.append_pair(field, query_val);
        u.set_query(Some(&ser.finish()));
        u.to_string()
    } else {
        resolved
    }
}

fn resolve_href(base: &str, href: &str) -> String {
    if let Ok(base_url) = url::Url::parse(base) {
        if let Ok(joined) = base_url.join(href.trim()) {
            return joined.to_string();
        }
    }
    href.to_string()
}

extern "C" fn rust_main() -> u64 {
    println!("[GECKO] start");
    if unsafe { sys0(SYS_ABI_VERSION) } != 1 {
        return 1;
    }
    let ptr = unsafe { sys0(SYS_STARTUP_INFO) };
    if ptr <= 0 {
        return 1;
    }
    let info = unsafe { *(ptr as *const StartupInfo) };
    let handle = info.window_handle as i64;
    let w = (info.width as usize).max(320);
    let h = (info.height as usize).max(240);

    let caps = purple_gecko_capabilities();
    let _ = caps.swgl_software_compositor;

    let mut pixels = vec![0u32; w * h];
    let mut font = Box::new(inter::Inter::EMPTY);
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
    println!("[GECKO] font_ok={} {}x{}", font_ok, w, h);

    let mut current_url = String::from("http://www.google.com/");
    if let Ok(seed) = std::fs::read_to_string("/tmp/gecko_url.txt") {
        let trimmed = seed.trim();
        if !trimmed.is_empty() {
            current_url = trimmed.to_string();
        }
    }

    let mut history: Vec<String> = Vec::new();
    let mut hit_boxes: Vec<HitBox> = Vec::new();
    let mut doc = html_render::ParsedDocument::empty();
    let mut resp = net_http::HttpResponse::err(nserror::NS_OK, &current_url);
    let mut pending_rx: Option<std::sync::mpsc::Receiver<net_http::HttpResponse>> =
        Some(spawn_fetch(current_url.clone()));
    let mut scroll_y: i32 = 0;
    let mut editing_url = false;
    let mut editing_input = false;
    let mut active_input = String::new();
    let mut dirty = true;
    let mut prev_btn_down = false;

    let start_nav = |next_url: String,
                     cur: &mut String,
                     hist: &mut Vec<String>,
                     pending: &mut Option<std::sync::mpsc::Receiver<net_http::HttpResponse>>,
                     active_in: &mut String,
                     scroll_y: &mut i32,
                     dirty: &mut bool| {
        if *cur != next_url {
            hist.push(cur.clone());
        }
        *cur = next_url.clone();
        *pending = Some(spawn_fetch(next_url));
        active_in.clear();
        *scroll_y = 0;
        *dirty = true;
    };

    loop {
        if let Some(ref rx) = pending_rx {
            if let Ok(fetched) = rx.try_recv() {
                resp = apply_fetch_result(fetched, &mut doc, &current_url);
                println!(
                    "[GECKO] fetched url={} http={} raw={} nodes={} links={}",
                    resp.final_url,
                    resp.http_status,
                    resp.raw_bytes,
                    doc.nodes.len(),
                    doc.links.len()
                );
                pending_rx = None;
                dirty = true;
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
                    let btn_down = (ev.detail & 1) != 0;
                    if btn_down && !prev_btn_down {
                        if let Some(hb) = hit_boxes.iter().find(|b| b.contains(px, py)).cloned() {
                            match hb.action {
                                HitAction::FocusUrl => {
                                    editing_url = true;
                                    editing_input = false;
                                    dirty = true;
                                }
                                HitAction::FocusInput => {
                                    editing_input = true;
                                    editing_url = false;
                                    dirty = true;
                                }
                                HitAction::SubmitForm => {
                                    editing_input = false;
                                    editing_url = false;
                                    let target = build_form_submit_url(
                                        &resp.final_url,
                                        doc.form_action.as_deref(),
                                        doc.form_input_name.as_deref(),
                                        &active_input,
                                    );
                                    start_nav(
                                        target,
                                        &mut current_url,
                                        &mut history,
                                        &mut pending_rx,
                                        &mut active_input,
                                        &mut scroll_y,
                                        &mut dirty,
                                    );
                                }
                                HitAction::Reload => {
                                    editing_url = false;
                                    editing_input = false;
                                    pending_rx = Some(spawn_fetch(current_url.clone()));
                                    scroll_y = 0;
                                    dirty = true;
                                }
                                HitAction::Back => {
                                    editing_url = false;
                                    editing_input = false;
                                    if let Some(prev) = history.pop() {
                                        current_url = prev;
                                        pending_rx = Some(spawn_fetch(current_url.clone()));
                                        active_input.clear();
                                        scroll_y = 0;
                                        dirty = true;
                                    }
                                }
                                HitAction::Navigate(href) => {
                                    editing_url = false;
                                    editing_input = false;
                                    let target = resolve_href(&resp.final_url, &href);
                                    start_nav(
                                        target,
                                        &mut current_url,
                                        &mut history,
                                        &mut pending_rx,
                                        &mut active_input,
                                        &mut scroll_y,
                                        &mut dirty,
                                    );
                                }
                            }
                        } else if editing_url || editing_input {
                            editing_url = false;
                            editing_input = false;
                            dirty = true;
                        }
                    }
                    prev_btn_down = btn_down;
                }
                EVENT_KEY => {
                    let ch = (ev.arg0 & 0xFF) as u8;
                    if editing_url {
                        match ch {
                            b'\r' | b'\n' => {
                                editing_url = false;
                                if !current_url.contains("://") {
                                    current_url = format!("http://{}", current_url);
                                }
                                pending_rx = Some(spawn_fetch(current_url.clone()));
                                scroll_y = 0;
                                dirty = true;
                            }
                            27 => {
                                editing_url = false;
                                dirty = true;
                            }
                            8 | 127 => {
                                current_url.pop();
                                dirty = true;
                            }
                            0x20..=0x7E => {
                                current_url.push(ch as char);
                                dirty = true;
                            }
                            _ => {}
                        }
                    } else if editing_input {
                        match ch {
                            b'\r' | b'\n' => {
                                editing_input = false;
                                let target = build_form_submit_url(
                                    &resp.final_url,
                                    doc.form_action.as_deref(),
                                    doc.form_input_name.as_deref(),
                                    &active_input,
                                );
                                start_nav(
                                    target,
                                    &mut current_url,
                                    &mut history,
                                    &mut pending_rx,
                                    &mut active_input,
                                    &mut scroll_y,
                                    &mut dirty,
                                );
                            }
                            27 => {
                                editing_input = false;
                                dirty = true;
                            }
                            8 | 127 => {
                                active_input.pop();
                                dirty = true;
                            }
                            0x20..=0x7E => {
                                active_input.push(ch as char);
                                dirty = true;
                            }
                            _ => {}
                        }
                    } else if ch == b'q' || ch == b'Q' || ch == 27 {
                        unsafe {
                            let _ = sys1(SYS_CLOSE_WINDOW, handle as u64);
                        }
                        return 0;
                    } else if ch == b'g' || ch == b'G' || ch == b'/' {
                        editing_url = true;
                        dirty = true;
                    } else if ch == b'f' || ch == b'F' {
                        editing_input = true;
                        dirty = true;
                    } else if ch == b'b' || ch == b'B' || ch == 8 {
                        if let Some(prev) = history.pop() {
                            current_url = prev;
                            pending_rx = Some(spawn_fetch(current_url.clone()));
                            active_input.clear();
                            scroll_y = 0;
                            dirty = true;
                        }
                    } else if ch == b'r' || ch == b'R' {
                        pending_rx = Some(spawn_fetch(current_url.clone()));
                        scroll_y = 0;
                        dirty = true;
                    } else if (b'1'..=b'9').contains(&ch) {
                        let idx = (ch - b'1') as usize;
                        if let Some(href) = doc.links.get(idx).cloned() {
                            let target = resolve_href(&resp.final_url, &href);
                            start_nav(
                                target,
                                &mut current_url,
                                &mut history,
                                &mut pending_rx,
                                &mut active_input,
                                &mut scroll_y,
                                &mut dirty,
                            );
                        }
                    } else if ch == b'j' || ch == b'J' {
                        scroll_y = (scroll_y + 32).min(600);
                        dirty = true;
                    } else if ch == b'k' || ch == b'K' {
                        scroll_y = (scroll_y - 32).max(0);
                        dirty = true;
                    }
                }
                _ => {}
            }
        }

        if dirty {
            html_render::render_browser_frame(
                &mut pixels,
                w,
                h,
                font_ref,
                &resp.final_url,
                editing_url,
                editing_input,
                &active_input,
                pending_rx.is_some(),
                !history.is_empty(),
                resp.peer_ip,
                resp.http_status,
                resp.raw_bytes,
                resp.was_gzip,
                resp.status,
                &doc,
                scroll_y,
                &mut hit_boxes,
            );
            let pr = unsafe { purple_widget_present_argb32(handle, pixels.as_ptr(), w as u32, h as u32) };
            println!("[GECKO] presented rc={}", pr);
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
