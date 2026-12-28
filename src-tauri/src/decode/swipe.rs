//! Keeps the processor free for the screen while the user swipes between photos.

use crate::app::state::AppState;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A photo opened this soon after a swipe leaves some cores free, because another swipe is likely.
const LIKELY_AGAIN: Duration = Duration::from_millis(1500);
const FREE_CORES: usize = 2;

/// Kernel thread ids of the threads that share the heavy work.
static WORKERS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static LAST_SWIPE: Mutex<Option<Instant>> = Mutex::new(None);

pub fn register_worker() {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let tid = unsafe { libc::syscall(libc::SYS_gettid) } as u32;
        WORKERS.lock().unwrap_or_else(|e| e.into_inner()).push(tid);
    }
}

fn set_workers_background(background: bool) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    for &tid in WORKERS.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        unsafe {
            libc::setpriority(libc::PRIO_PROCESS, tid, if background { 10 } else { 0 });
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _ = (&WORKERS, background);
}

fn smaller_pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        rayon::ThreadPoolBuilder::new()
            .num_threads(cores.saturating_sub(FREE_CORES).max(1))
            .stack_size(8 * 1024 * 1024)
            .thread_name(|index| format!("swipe-decode-{index}"))
            .start_handler(|_| register_worker())
            .build()
            .ok()
    })
    .as_ref()
}

/// Runs the decoding of a photo that is opened.
pub fn decode<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    let is_swiping = LAST_SWIPE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|at| at.elapsed() < LIKELY_AGAIN);
    match is_swiping.then(smaller_pool).flatten() {
        Some(pool) => pool.install(work),
        None => work(),
    }
}

/// Holds back background work while a photo moves.
#[tauri::command]
pub fn set_swiping(active: bool, state: tauri::State<'_, AppState>) {
    *LAST_SWIPE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    set_workers_background(active);
    state.image_preloader.set_paused(active);
}
