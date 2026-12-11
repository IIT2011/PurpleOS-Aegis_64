//! Pure-Rust `pthread` mutex, condition variable, and TLS key runtime
//! backed by `AtomicU32` + Aegis64 `SYS_FUTEX` (`202`).

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

const EINVAL_POS: i32 = 22;
const EBUSY_POS: i32 = 16;
const EAGAIN_POS: i32 = 11;

#[repr(C)]
pub struct PthreadMutex {
    pub state: AtomicU32, // 0 = unlocked, 1 = locked, 2 = contended
}

#[repr(C)]
pub struct PthreadCond {
    pub seq: AtomicU32,
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn pthread_mutex_init(mutex: *mut PthreadMutex, _attr: *const u8) -> i32 {
    if mutex.is_null() {
        return EINVAL_POS;
    }
    (*mutex).state.store(0, Ordering::Release);
    0
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn pthread_mutex_destroy(mutex: *mut PthreadMutex) -> i32 {
    if mutex.is_null() {
        return EINVAL_POS;
    }
    if (*mutex).state.load(Ordering::Acquire) != 0 {
        return EBUSY_POS;
    }
    0
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn pthread_mutex_trylock(mutex: *mut PthreadMutex) -> i32 {
    if mutex.is_null() {
        return EINVAL_POS;
    }
    match (*mutex)
        .state
        .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
    {
        Ok(_) => 0,
        Err(_) => EBUSY_POS,
    }
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn pthread_mutex_lock(mutex: *mut PthreadMutex) -> i32 {
    if mutex.is_null() {
        return EINVAL_POS;
    }
    let state = &(*mutex).state;
    if state
        .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
        .is_ok()
    {
        return 0;
    }
    loop {
        let cur = state.load(Ordering::Relaxed);
        if cur == 2
            || state
                .compare_exchange(1, 2, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
        {
            if state.load(Ordering::Relaxed) != 0 {
                let _ = crate::purple_futex_wait(state as *const AtomicU32 as *const u32, 2);
            }
        }
        if state
            .compare_exchange(0, 2, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            return 0;
        }
    }
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn pthread_mutex_unlock(mutex: *mut PthreadMutex) -> i32 {
    if mutex.is_null() {
        return EINVAL_POS;
    }
    let state = &(*mutex).state;
    let prev = state.swap(0, Ordering::Release);
    if prev == 0 {
        return EINVAL_POS;
    }
    if prev == 2 {
        let _ = crate::purple_futex_wake(state as *const AtomicU32 as *const u32, 1);
    }
    0
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn pthread_cond_init(cond: *mut PthreadCond, _attr: *const u8) -> i32 {
    if cond.is_null() {
        return EINVAL_POS;
    }
    (*cond).seq.store(0, Ordering::Release);
    0
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn pthread_cond_destroy(cond: *mut PthreadCond) -> i32 {
    if cond.is_null() {
        EINVAL_POS
    } else {
        0
    }
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn pthread_cond_wait(
    cond: *mut PthreadCond,
    mutex: *mut PthreadMutex,
) -> i32 {
    if cond.is_null() || mutex.is_null() {
        return EINVAL_POS;
    }
    let seq = (*cond).seq.load(Ordering::Acquire);
    let rc = pthread_mutex_unlock(mutex);
    if rc != 0 {
        return rc;
    }
    let _ = crate::purple_futex_wait(&(*cond).seq as *const AtomicU32 as *const u32, seq);
    pthread_mutex_lock(mutex)
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn pthread_cond_signal(cond: *mut PthreadCond) -> i32 {
    if cond.is_null() {
        return EINVAL_POS;
    }
    (*cond).seq.fetch_add(1, Ordering::Release);
    let _ = crate::purple_futex_wake(&(*cond).seq as *const AtomicU32 as *const u32, 1);
    0
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn pthread_cond_broadcast(cond: *mut PthreadCond) -> i32 {
    if cond.is_null() {
        return EINVAL_POS;
    }
    (*cond).seq.fetch_add(1, Ordering::Release);
    let _ = crate::purple_futex_wake(&(*cond).seq as *const AtomicU32 as *const u32, 0x7FFF_FFFF);
    0
}

const MAX_TLS_KEYS: usize = 32;
static TLS_USED: [AtomicBool; MAX_TLS_KEYS] = [const { AtomicBool::new(false) }; MAX_TLS_KEYS];
static TLS_VALS: [AtomicUsize; MAX_TLS_KEYS] = [const { AtomicUsize::new(0) }; MAX_TLS_KEYS];

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn pthread_key_create(
    key: *mut u32,
    _destructor: Option<extern "C" fn(*mut u8)>,
) -> i32 {
    if key.is_null() {
        return EINVAL_POS;
    }
    for i in 0..MAX_TLS_KEYS {
        if TLS_USED[i]
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
        {
            TLS_VALS[i].store(0, Ordering::Release);
            *key = i as u32;
            return 0;
        }
    }
    EAGAIN_POS
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn pthread_key_delete(key: u32) -> i32 {
    let idx = key as usize;
    if idx >= MAX_TLS_KEYS || !TLS_USED[idx].load(Ordering::Acquire) {
        return EINVAL_POS;
    }
    TLS_VALS[idx].store(0, Ordering::Release);
    TLS_USED[idx].store(false, Ordering::Release);
    0
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn pthread_getspecific(key: u32) -> *mut u8 {
    let idx = key as usize;
    if idx >= MAX_TLS_KEYS || !TLS_USED[idx].load(Ordering::Acquire) {
        return core::ptr::null_mut();
    }
    TLS_VALS[idx].load(Ordering::Acquire) as *mut u8
}

#[cfg_attr(target_os = "none", no_mangle)]
pub unsafe extern "C" fn pthread_setspecific(key: u32, value: *const u8) -> i32 {
    let idx = key as usize;
    if idx >= MAX_TLS_KEYS || !TLS_USED[idx].load(Ordering::Acquire) {
        return EINVAL_POS;
    }
    TLS_VALS[idx].store(value as usize, Ordering::Release);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mutex_and_tls_in_rust() {
        unsafe {
            let mut mtx = PthreadMutex {
                state: AtomicU32::new(0),
            };
            assert_eq!(pthread_mutex_init(&mut mtx, core::ptr::null()), 0);
            assert_eq!(pthread_mutex_lock(&mut mtx), 0);
            assert_eq!(pthread_mutex_trylock(&mut mtx), EBUSY_POS);
            assert_eq!(pthread_mutex_unlock(&mut mtx), 0);
            assert_eq!(pthread_mutex_destroy(&mut mtx), 0);

            let mut cv = PthreadCond {
                seq: AtomicU32::new(0),
            };
            assert_eq!(pthread_cond_init(&mut cv, core::ptr::null()), 0);
            assert_eq!(pthread_cond_signal(&mut cv), 0);
            assert_eq!(pthread_cond_broadcast(&mut cv), 0);
            assert_eq!(pthread_cond_destroy(&mut cv), 0);

            let mut k = 0u32;
            assert_eq!(pthread_key_create(&mut k, None), 0);
            let val = 0x1234usize as *const u8;
            assert_eq!(pthread_setspecific(k, val), 0);
            assert_eq!(pthread_getspecific(k), val as *mut u8);
            assert_eq!(pthread_key_delete(k), 0);
        }
    }
}
