//! Real-time weather sync over HTTP (Open-Meteo current_weather API).
//!
//! Throttled and non-fatal: skips when no IPv4 address is configured,
//! retries every 2 minutes on failure, and refreshes every 15 minutes once synced.

use alloc::format;
use core::sync::atomic::{AtomicI64, Ordering};

use crate::sync::Spinlock;

const SYNC_INTERVAL_TICKS: i64 = 15 * 60 * 100; // 15 minutes at 100 Hz PIT
const RETRY_INTERVAL_TICKS: i64 = 120 * 100; // 2 minutes between retries

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WeatherKind {
    Sunny,
    PartlyCloudy,
    Cloudy,
    Rain,
    Storm,
}

#[derive(Clone, Copy)]
pub struct WeatherSnapshot {
    pub temp_c: i16,
    pub code: u8,
    pub synced: bool,
}

impl WeatherSnapshot {
    pub const fn offline() -> Self {
        Self {
            temp_c: 0,
            code: 0,
            synced: false,
        }
    }

    pub fn condition(self) -> &'static str {
        match self.code {
            0 => "Clear",
            1 | 2 => "Partly Cloudy",
            3 => "Overcast",
            45 | 48 => "Foggy",
            51 | 53 | 55 | 56 | 57 => "Drizzle",
            61 | 63 | 65 | 66 | 67 => "Rain",
            71 | 73 | 75 | 77 | 85 | 86 => "Snow",
            80 | 81 | 82 => "Showers",
            95 | 96 | 99 => "Storm",
            _ => "Clear",
        }
    }

    pub fn kind(self) -> WeatherKind {
        match self.code {
            0 => WeatherKind::Sunny,
            1 | 2 => WeatherKind::PartlyCloudy,
            3 | 45 | 48 => WeatherKind::Cloudy,
            95 | 96 | 99 => WeatherKind::Storm,
            51..=86 => WeatherKind::Rain,
            _ => WeatherKind::PartlyCloudy,
        }
    }
}

static SNAPSHOT: Spinlock<WeatherSnapshot> = Spinlock::new(WeatherSnapshot::offline());
static LAST_SYNC_TICK: AtomicI64 = AtomicI64::new(-1);
static LAST_ATTEMPT_TICK: AtomicI64 = AtomicI64::new(-1);

pub fn snapshot() -> WeatherSnapshot {
    *SNAPSHOT.lock()
}

pub fn city_name(buf: &mut [u8; 32]) -> &str {
    if let Ok(Some(len)) = crate::kernel::preferences::get(b"weather.city", buf) {
        if let Ok(s) = core::str::from_utf8(&buf[..len]) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
    }
    "Visakhapatnam"
}

fn read_coord<'a>(key: &[u8], buf: &'a mut [u8; 16], default: &'a str) -> &'a str {
    if let Ok(Some(len)) = crate::kernel::preferences::get(key, buf) {
        if let Ok(s) = core::str::from_utf8(&buf[..len]) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
    }
    default
}

/// Parse an integer or decimal number immediately after `"key":` in JSON.
fn parse_json_number_rounded(body: &str, key: &str) -> Option<i32> {
    let idx = body.find(key)?;
    let rest = &body[idx + key.len()..];
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b':' || bytes[i] == b'\t') {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    let neg = if bytes[i] == b'-' {
        i += 1;
        true
    } else {
        false
    };
    let mut val: i32 = 0;
    let mut saw_digit = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        saw_digit = true;
        val = val.saturating_mul(10).saturating_add((bytes[i] - b'0') as i32);
        i += 1;
    }
    if !saw_digit {
        return None;
    }
    // Round half-up on first decimal digit if present
    if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
        if bytes[i + 1] >= b'5' {
            val = val.saturating_add(1);
        }
    }
    Some(if neg { -val } else { val })
}

/// Throttled background weather fetch called from the kernel network poll loop.
pub fn maybe_sync() {
    let now_tick = crate::drivers::pit::get_ticks() as i64;
    let last_sync = LAST_SYNC_TICK.load(Ordering::Relaxed);
    if last_sync >= 0 && now_tick - last_sync < SYNC_INTERVAL_TICKS {
        return;
    }
    let last_attempt = LAST_ATTEMPT_TICK.load(Ordering::Relaxed);
    if last_attempt >= 0 && now_tick - last_attempt < RETRY_INTERVAL_TICKS {
        return;
    }
    if super::get_ip() == [0; 4] {
        return;
    }
    LAST_ATTEMPT_TICK.store(now_tick, Ordering::Relaxed);

    let mut lat_buf = [0u8; 16];
    let mut lon_buf = [0u8; 16];
    let lat = read_coord(b"weather.lat", &mut lat_buf, "17.6868");
    let lon = read_coord(b"weather.lon", &mut lon_buf, "83.2185");
    let url = format!(
        "http://api.open-meteo.com/v1/forecast?latitude={}&longitude={}&current_weather=true",
        lat, lon
    );

    let mut resp = [0u8; 2048];
    let Ok(n) = super::http::http_get(&url, &mut resp) else {
        return;
    };
    let Ok(text) = core::str::from_utf8(&resp[..n]) else {
        return;
    };
    let body = text
        .find("\r\n\r\n")
        .map(|i| &text[i + 4..])
        .unwrap_or(text);
    // Focus on the `"current_weather"` object so we don't match unit strings
    let cw = body
        .find("\"current_weather\"")
        .map(|i| &body[i..])
        .unwrap_or(body);

    if let Some(temp) = parse_json_number_rounded(cw, "\"temperature\"") {
        let code = parse_json_number_rounded(cw, "\"weathercode\"")
            .unwrap_or(0)
            .clamp(0, 99) as u8;
        *SNAPSHOT.lock() = WeatherSnapshot {
            temp_c: temp.clamp(-99, 99) as i16,
            code,
            synced: true,
        };
        LAST_SYNC_TICK.store(now_tick, Ordering::Relaxed);
        crate::drivers::serial::println("Weather: synced live conditions via Open-Meteo");
    }
}
