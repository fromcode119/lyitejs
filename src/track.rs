//! Measurement only: every live block with where it was made, written to a file on request.
use std::alloc::{GlobalAlloc, Layout};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(false);
thread_local!(static IN: Cell<bool> = const { Cell::new(false) });
type Stack = [usize; 10];
static LIVE: std::sync::Mutex<Option<std::collections::HashMap<usize, (usize, Stack)>>> = std::sync::Mutex::new(None);
extern "C" { fn backtrace(buf: *mut *mut u8, size: i32) -> i32; }

pub struct Track;
unsafe impl GlobalAlloc for Track {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = crate::alloc::Small.alloc(l);
        if !p.is_null() && ON.load(Relaxed) && !IN.try_with(|i| i.get()).unwrap_or(true) {
            IN.with(|i| i.set(true));
            let mut ips = [std::ptr::null_mut::<u8>(); 10];
            let n = backtrace(ips.as_mut_ptr(), 10) as usize;
            let mut st: Stack = [0; 10];
            for i in 0..n { st[i] = ips[i] as usize; }
            if let Ok(mut m) = LIVE.lock() { m.get_or_insert_with(Default::default).insert(p as usize, (l.size(), st)); }
            IN.with(|i| i.set(false));
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if ON.load(Relaxed) && !IN.try_with(|i| i.get()).unwrap_or(true) {
            IN.with(|i| i.set(true));
            if let Ok(mut m) = LIVE.lock() { if let Some(m) = m.as_mut() { m.remove(&(p as usize)); } }
            IN.with(|i| i.set(false));
        }
        crate::alloc::Small.dealloc(p, l)
    }
}

pub fn write(path: &str) {
    IN.with(|i| i.set(true));
    ON.store(false, Relaxed);
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let exe = std::fs::read_link("/proc/self/exe").map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let base = maps.lines().find(|l| l.ends_with(&exe)).and_then(|l| usize::from_str_radix(l.split('-').next()?, 16).ok()).unwrap_or(0);
    let mut out = String::new();
    if let Ok(m) = LIVE.lock() { if let Some(m) = m.as_ref() { for (p, (size, st)) in m.iter() {
        out.push_str(&format!("{p:x} {size}"));
        for ip in st.iter().skip(2).filter(|&&ip| ip != 0) { out.push_str(&format!(" {:x}", ip.wrapping_sub(base).wrapping_sub(1))); }
        out.push('\n');
    } } }
    let _ = std::fs::write(path, out);
    IN.with(|i| i.set(false));
}
