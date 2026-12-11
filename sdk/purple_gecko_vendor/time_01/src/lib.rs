use std::sync::OnceLock;
use std::time::Instant;

static EPOCH: OnceLock<Instant> = OnceLock::new();

pub fn precise_time_ns() -> u64 {
    let start = EPOCH.get_or_init(Instant::now);
    start.elapsed().as_nanos() as u64
}
