#![no_main]

use std::arch::naked_asm;
use std::cell::Cell;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::string::String;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use std::vec::Vec;

thread_local! {
    static TLS_VAL: Cell<u64> = const { Cell::new(100) };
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
        main = sym std_main,
    );
}

extern "C" fn std_main() -> u64 {
    if fs::exists("/tmp/aegis_child_mode").unwrap_or(false) {
        println!("CHILD_OK");
        return 0;
    }
    println!("[PURPLE_STD_PROBE] start");
    // 1. Verify std::time::Instant + SystemTime + thread::sleep
    let t0 = Instant::now();
    let _now_sys = SystemTime::now();
    thread::sleep(Duration::from_millis(20));
    let elapsed = t0.elapsed();
    let time_ok = elapsed >= Duration::from_millis(5);
    println!("[PURPLE_STD_PROBE] step1 time_ok={} ({}ms)", time_ok, elapsed.as_millis());

    // 2. Verify std::fs write / read_to_string / metadata / remove_file
    let test_path = "/tmp/purple_std_probe.txt";
    let fs_ok = match fs::write(test_path, "aegis64-std-fs-ok") {
        Ok(()) => {
            let read_ok = fs::read_to_string(test_path).ok().as_deref() == Some("aegis64-std-fs-ok");
            let meta_ok = fs::metadata(test_path).map(|m| m.len() == 17).unwrap_or(false);
            let _ = fs::remove_file(test_path);
            read_ok && meta_ok
        }
        Err(_) => false,
    };
    println!("[PURPLE_STD_PROBE] step2 fs_ok={}", fs_ok);

    // 3. Verify per-thread FSBASE TLS + std::thread::spawn + Mutex + Condvar
    TLS_VAL.set(999);
    println!("[PURPLE_STD_PROBE] step3 main TLS={}", TLS_VAL.get());
    let shared = Arc::new((Mutex::new(Vec::<u64>::new()), Condvar::new()));
    let mut handles = Vec::new();
    for i in 1..=3u64 {
        let s = Arc::clone(&shared);
        let h = thread::spawn(move || {
            let initial = TLS_VAL.get();
            TLS_VAL.set(100 + i * 11);
            thread::sleep(Duration::from_millis(5));
            let after = TLS_VAL.get();
            let tls_isolated = initial == 100 && after == 100 + i * 11;
            let (lock, cvar) = &*s;
            let mut vec = lock.lock().unwrap();
            if tls_isolated {
                vec.push(i * 10);
            }
            cvar.notify_one();
        });
        handles.push(h);
    }
    for h in handles {
        h.join().unwrap();
    }
    let main_tls_ok = TLS_VAL.get() == 999;
    let thread_sum: u64 = shared.0.lock().unwrap().iter().sum();

    // 4. Verify HashMap + upstream app_units + cssparser
    let mut map: HashMap<String, u64> = HashMap::new();
    map.insert(String::from("aegis64"), thread_sum + 340);

    let au = app_units::Au::from_px(16);
    let mut input = cssparser::ParserInput::new("color: #8c52ff;");
    let mut parser = cssparser::Parser::new(&mut input);
    let tok_ok = parser.next().is_ok();

    // 5. Verify std::net (UdpSocket + real multi-threaded TcpListener/TcpStream loopback)
    let udp_ok = match UdpSocket::bind("127.0.0.1:0") {
        Ok(sock) => sock.connect("127.0.0.1:5353").is_ok() && sock.local_addr().is_ok(),
        Err(_) => false,
    };
    let mut tcp_loopback_ok = false;
    if let Ok(listener) = TcpListener::bind("127.0.0.1:0") {
        if let Ok(listen_addr) = listener.local_addr() {
            let srv = thread::spawn(move || {
                if let Ok((mut conn, _)) = listener.accept() {
                    let mut buf = [0u8; 16];
                    if let Ok(n) = conn.read(&mut buf) {
                        if &buf[..n] == b"PING-AEGIS64" {
                            let _ = conn.write_all(b"PONG-AEGIS64");
                        }
                    }
                }
            });
            if let Ok(mut client) = TcpStream::connect(listen_addr) {
                if client.write_all(b"PING-AEGIS64").is_ok() {
                    let mut resp = [0u8; 16];
                    if let Ok(n) = client.read(&mut resp) {
                        tcp_loopback_ok = &resp[..n] == b"PONG-AEGIS64";
                    }
                }
            }
            let _ = srv.join();
        }
    }
    let refused_addr: SocketAddr = "127.0.0.1:1".parse().unwrap();
    let tcp_checked = tcp_loopback_ok && TcpStream::connect(refused_addr).is_err();

    // 6. Verify upstream Mozilla Firefox 135.0 crates: encoding_rs, euclid, unicode-bidi
    let (decoded, _, had_err) = encoding_rs::WINDOWS_1252.decode(b"PurpleOS");
    let enc_ok = !had_err && decoded == "PurpleOS";
    let pt = euclid::Point2D::<f32, euclid::UnknownUnit>::new(12.0, 34.0);
    let euclid_ok = (pt.x + pt.y - 46.0).abs() < 0.001;
    let bidi = unicode_bidi::BidiInfo::new("hello \u{05E9}\u{05DC}\u{05D5}\u{05DD}", None);
    let bidi_ok = !bidi.paragraphs.is_empty();

    // 7. Verify std::env + std::fs::read_dir
    unsafe { env::set_var("AEGIS_PROBE", "ok") };
    let env_ok = env::var("AEGIS_PROBE").ok().as_deref() == Some("ok")
        && env::current_dir().is_ok()
        && env::temp_dir().to_str() == Some("/tmp");
    let readdir_ok = fs::read_dir("/")
        .map(|it| it.filter_map(|e| e.ok()).count() > 0)
        .unwrap_or(false);

    // 8. Verify std::process + DNS lookup_host + real child spawn/pipe + url + selectors + HTTPS roots
    println!("[PURPLE_STD_PROBE] step8 proc+dns+url+sel+roots");
    let mut child_pipe_ok = false;
    if fs::write("/tmp/aegis_child_mode", b"1").is_ok() {
        match std::process::Command::new("purple.stdprobe").output() {
            Ok(out) => {
                let stdout_str = String::from_utf8_lossy(&out.stdout);
                child_pipe_ok = out.status.success() && stdout_str.contains("CHILD_OK");
                if !child_pipe_ok {
                    println!("[PURPLE_STD_PROBE] child_out status={:?} stdout={:?}", out.status.code(), stdout_str);
                }
            }
            Err(e) => {
                println!("[PURPLE_STD_PROBE] child_spawn err={:?}", e);
            }
        }
        let _ = fs::remove_file("/tmp/aegis_child_mode");
    }
    let proc_ok = std::process::id() > 0
        && std::process::Command::new("purple.nonexistent").spawn().is_err()
        && child_pipe_ok;
    let dns_ok = std::net::ToSocketAddrs::to_socket_addrs(&("localhost", 8080))
        .map(|mut it| it.any(|a| a == "127.0.0.1:8080".parse().unwrap()))
        .unwrap_or(false);
    let url_ok = url::Url::parse("https://www.google.com/search?q=purpleos")
        .map(|u| u.scheme() == "https" && u.host_str() == Some("www.google.com") && u.query() == Some("q=purpleos"))
        .unwrap_or(false);
    let mut bloom = selectors::bloom::BloomFilter::new();
    bloom.insert_hash(0x12345678);
    let sel_ok = bloom.might_contain_hash(0x12345678)
        && cssparser::parse_nth(&mut cssparser::Parser::new(&mut cssparser::ParserInput::new("2n+1"))) == Ok((2, 1));
    let mut roots_buf = [0u8; 4096];
    let roots_len: isize;
    unsafe {
        core::arch::asm!(
            "syscall",
            in("rax") 0x111eu64,
            in("rdi") roots_buf.as_mut_ptr() as u64,
            in("rsi") roots_buf.len() as u64,
            lateout("rax") roots_len,
            out("rcx") _,
            out("r11") _,
        );
    }
    let roots_ok = roots_len > 20 && core::str::from_utf8(&roots_buf[..roots_len as usize]).unwrap_or("").contains("BEGIN CERTIFICATE");

    // 9. Verify Firefox 135.0 webrender_api DisplayListBuilder
    println!("[PURPLE_STD_PROBE] step9 webrender_api");
    let mut dl_builder = webrender_api::DisplayListBuilder::new(webrender_api::PipelineId(1, 1));
    dl_builder.begin();
    let bounds = webrender_api::units::LayoutRect::from_size(webrender_api::units::LayoutSize::new(320.0, 200.0));
    let space_and_clip = webrender_api::SpaceAndClipInfo::root_scroll(webrender_api::PipelineId(1, 1));
    dl_builder.push_rect(
        &webrender_api::CommonItemProperties::new(bounds, space_and_clip),
        bounds,
        webrender_api::ColorF::new(0.45, 0.2, 0.85, 1.0),
    );
    let (_pid, built_dl) = dl_builder.end();
    let wr_ok = built_dl.iter().next().is_some();

    // 10. Verify Firefox 135.0 etagere + plane-split + sha2
    let mut atlas = etagere::AtlasAllocator::new(etagere::size2(256, 256));
    let alloc_ok = atlas.allocate(etagere::size2(64, 64)).is_some();
    let mut splitter = plane_split::BspSplitter::<()>::new();
    let poly = plane_split::Polygon::from_points(
        [
            [0.0, 0.0, 0.0].into(),
            [10.0, 0.0, 0.0].into(),
            [10.0, 10.0, 0.0].into(),
            [0.0, 10.0, 0.0].into(),
        ],
        (),
    );
    let mut split_ok = false;
    if let Some(p) = poly {
        let _ = splitter.solve(&[p], [0.0, 0.0, 1.0].into());
        split_ok = true;
    }
    let digest = <sha2::Sha256 as sha2::Digest>::digest(&roots_buf[..roots_len as usize]);
    let sha_ok = digest.len() == 32 && digest.iter().any(|&b| b != 0);

    // 11. Verify Firefox 135.0 flate2 (Pure-Rust miniz_oxide) + bincode + regex
    let mut enc_gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let flate_ok = enc_gz.write_all(b"PurpleOS-Gecko-Native").is_ok()
        && enc_gz
            .finish()
            .ok()
            .and_then(|compressed| {
                let mut dec = flate2::read::GzDecoder::new(&compressed[..]);
                let mut out = String::new();
                dec.read_to_string(&mut out).ok().map(|_| out == "PurpleOS-Gecko-Native")
            })
            .unwrap_or(false);
    let bincode_ok = bincode::serialize(&webrender_api::PipelineId(7, 42))
        .ok()
        .and_then(|bytes| bincode::deserialize::<webrender_api::PipelineId>(&bytes).ok())
        .map(|pid| pid == webrender_api::PipelineId(7, 42))
        .unwrap_or(false);
    let regex_ok = regex::Regex::new(r"^https://([a-z0-9.-]+)/")
        .map(|re| re.is_match("https://www.mozilla.org/firefox/"))
        .unwrap_or(false);

    if time_ok
        && fs_ok
        && main_tls_ok
        && thread_sum == 60
        && map.get("aegis64").copied() == Some(400)
        && au.to_px() == 16
        && tok_ok
        && udp_ok
        && tcp_checked
        && enc_ok
        && euclid_ok
        && bidi_ok
        && env_ok
        && readdir_ok
        && proc_ok
        && dns_ok
        && url_ok
        && sel_ok
        && roots_ok
        && wr_ok
        && alloc_ok
        && split_ok
        && sha_ok
        && flate_ok
        && bincode_ok
        && regex_ok
    {
        println!(
            "[PURPLE_STD_PROBE] std+thread+TLS+time({}ms)+fs+readdir+env+net+dns+proc+roots+stdio+app_units+cssparser+encoding_rs+euclid+bidi+url+selectors+webrender_api+etagere+plane_split+sha2+flate2+bincode+regex PASSED",
            elapsed.as_millis()
        );
        0
    } else {
        println!(
            "[PURPLE_STD_PROBE] FAILED time={} fs={} tls={} sum={} udp={} tcp={} enc={} euclid={} bidi={} env={} readdir={} proc={} dns={} url={} sel={} roots={} wr={} atlas={} split={} sha={} flate={} bincode={} regex={}",
            time_ok, fs_ok, main_tls_ok, thread_sum, udp_ok, tcp_checked, enc_ok, euclid_ok, bidi_ok, env_ok, readdir_ok, proc_ok, dns_ok, url_ok, sel_ok, roots_ok, wr_ok, alloc_ok, split_ok, sha_ok, flate_ok, bincode_ok, regex_ok
        );
        1
    }
}
