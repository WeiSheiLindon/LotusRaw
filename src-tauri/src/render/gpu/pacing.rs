//! Keeps single pieces of GPU work short on OpenGL.
//!
//! Android's Adreno driver kills work that runs longer than about two seconds, and
//! the next call into that context crashes the app. How long the image shader takes
//! depends on the phone and on the edits, so it is measured while it runs, and
//! large tiles are split accordingly.

use crate::render::gpu::compute::Grid;
use crate::render::gpu::pipelines::ALL_SHADER_FEATURES;
use crate::render::gpu::processor::RenderOutputPrecision;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// What the speed depends on: the compiled pipeline, and the edits that run in it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Work {
    pub precision: RenderOutputPrecision,
    pub compiled_features: u32,
    pub used_features: u32,
    pub masks: u32,
}

const TARGET_MS: f32 = 400.0;
/// Far above what a GPU needs while the full shader fits its instruction cache.
const OVERFLOWING_MS_PER_MP: f32 = 100.0;
/// Another app can hold up the GPU, so one slow run proves nothing.
const SLOW_RUNS_NEEDED: u32 = 2;
/// Shorter runs mostly measure fixed costs.
const MIN_SLOW_RUN: Duration = Duration::from_millis(50);
const MIN_ROWS: u32 = 64;
const GROUP_ROWS: u32 = 8;

static MS_PER_MP: Mutex<Option<HashMap<Work, f32>>> = Mutex::new(None);
static SLOW_RUNS: AtomicU32 = AtomicU32::new(0);

/// Returns the speed that was known before.
fn store(work: Work, ms_per_mp: f32) -> Option<f32> {
    MS_PER_MP
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_default()
        .insert(work, ms_per_mp)
}

/// Work that hasn't been timed yet starts with the smallest piece, to time it.
fn rows_for(ms_per_mp: Option<f32>, width: u32, remaining: u32) -> u32 {
    let ms_per_row = ms_per_mp.unwrap_or(f32::INFINITY) * width as f32 / 1e6;
    let rows = (TARGET_MS / ms_per_row).min(remaining as f32) as u32;
    if rows >= remaining {
        return remaining;
    }
    (rows / GROUP_ROWS * GROUP_ROWS)
        .max(MIN_ROWS)
        .min(remaining)
}

/// How many of the remaining rows can be rendered in one go.
pub fn rows(work: Work, width: u32, remaining: u32) -> u32 {
    let known = MS_PER_MP
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|speeds| speeds.get(&work).copied());
    rows_for(known, width, remaining)
}

pub fn finished(work: Work, pixels: u64, elapsed: Duration) {
    let ms_per_mp = elapsed.as_secs_f32() * 1e9 / pixels.max(1) as f32;
    let known = store(work, ms_per_mp);
    // The first run of a pipeline includes the driver compiling it.
    if known.is_none() || work.compiled_features != ALL_SHADER_FEATURES || full_shader_overflows() {
        return;
    }
    if ms_per_mp < OVERFLOWING_MS_PER_MP {
        SLOW_RUNS.store(0, Ordering::Relaxed);
    } else if elapsed > MIN_SLOW_RUN
        && SLOW_RUNS.fetch_add(1, Ordering::Relaxed) + 1 == SLOW_RUNS_NEEDED
    {
        log::info!(
            "Full image shader takes {ms_per_mp:.0} ms per megapixel; compiling it for the edits in use"
        );
    }
}

/// The driver gave up on this piece of work: use much smaller ones from now on.
pub fn killed(work: Work, pixels: u64) {
    const KILLED_AFTER_MS: f32 = 2000.0;
    store(work, 2.0 * KILLED_AFTER_MS * 1e6 / pixels.max(1) as f32);
    if work.compiled_features == ALL_SHADER_FEATURES {
        SLOW_RUNS.store(SLOW_RUNS_NEEDED, Ordering::Relaxed);
    }
}

/// Whether this GPU spends its time fetching the full shader instead of running it.
/// Then a shader with only the edits in use is worth the pause to compile it.
pub fn full_shader_overflows() -> bool {
    SLOW_RUNS.load(Ordering::Relaxed) >= SLOW_RUNS_NEEDED
}

static STEP_SPEEDS: Mutex<Option<HashMap<Step, Speed>>> = Mutex::new(None);

/// One kind of dispatch in the effects (noise reduction, blurs and so on). Many of them
/// take longer per pixel in larger images, so sizes are timed separately, and so is
/// `load`: how much one workgroup has to do where that differs under one name.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Step {
    entry: u64,
    size: u32,
    radius: u32,
    load: u32,
}

impl Step {
    pub fn new(group: u32, entry: &str, load: u32, grid: Grid) -> Self {
        let mut hasher = DefaultHasher::new();
        (group, entry).hash(&mut hasher);
        Self {
            entry: hasher.finish(),
            size: grid.dst[0].max(grid.dst[1]).max(1).ilog2(),
            radius: grid.radius.max(1).ilog2(),
            load,
        }
    }

    pub fn ms_per_group(&self) -> Option<f32> {
        STEP_SPEEDS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|steps| steps.get(self))
            .map(|speed| speed.ms_per_group)
    }

    pub fn finished(&self, groups: u32, elapsed: Duration) {
        let ms = elapsed.as_secs_f32() * 1e3 / groups.max(1) as f32;
        STEP_SPEEDS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_default()
            .entry(*self)
            .and_modify(|speed| speed.update(ms))
            .or_insert(Speed {
                ms_per_group: ms,
                slowest: 0.0,
            });
    }
}

struct Speed {
    ms_per_group: f32,
    /// Leaves out the first run, which includes the driver compiling the step.
    slowest: f32,
}

impl Speed {
    /// Some parts of a photo leave a step with nothing to do. They must not make the next
    /// piece, which can be a hard one, too long.
    fn update(&mut self, measured: f32) {
        const MAX_UNEVENNESS: f32 = 4.0;
        self.slowest = self.slowest.max(measured);
        self.ms_per_group = measured
            .max((self.ms_per_group + measured) / 2.0)
            .max(self.slowest / MAX_UNEVENNESS);
    }
}

pub fn fits(ms: f32) -> bool {
    ms <= TARGET_MS
}

pub fn worth_timing(ms: f32) -> bool {
    ms > TARGET_MS / 4.0
}

/// How many of the remaining rows of workgroups to run in one go. Work starts small and
/// grows, because parts of a photo can be much slower than others, and a moved slider can
/// make a step much slower than it was.
pub fn piece(ms_per_row: Option<f32>, total: u32, remaining: u32, previous: Option<u32>) -> u32 {
    const FIRST_SHARE: u32 = 32;
    const GROWTH: u32 = 8;
    let rows = match ms_per_row {
        Some(ms) => {
            let target = match previous {
                Some(_) => TARGET_MS,
                None => TARGET_MS / 4.0,
            };
            (target / ms).min(remaining as f32) as u32
        }
        None => total.div_ceil(FIRST_SHARE),
    };
    rows.min(previous.map_or(u32::MAX, |rows| rows.saturating_mul(GROWTH)))
        .clamp(1, remaining)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_start_small_grow_and_respect_the_time_limit() {
        assert_eq!(piece(None, 640, 640, None), 20);
        assert_eq!(piece(Some(0.01), 640, 620, Some(20)), 160);
        assert_eq!(piece(Some(0.01), 640, 640, None), 640);
        assert_eq!(piece(Some(40.0), 640, 640, None), 2);
        assert_eq!(piece(Some(40.0), 640, 638, Some(2)), 10);
        assert_eq!(piece(Some(4000.0), 640, 640, None), 1);
        assert_eq!(piece(None, 3, 3, None), 1);
    }

    #[test]
    fn easy_parts_do_not_hide_how_slow_a_step_can_be() {
        let mut speed = Speed {
            ms_per_group: 100.0,
            slowest: 0.0,
        };
        speed.update(8.0);
        assert_eq!(speed.ms_per_group, 54.0);
        for _ in 0..100 {
            speed.update(0.001);
        }
        assert_eq!(speed.ms_per_group, 2.0);
        speed.update(12.0);
        assert_eq!(speed.ms_per_group, 12.0);
    }

    #[test]
    fn only_repeated_slow_runs_mean_the_full_shader_overflows() {
        let work = |used_features| Work {
            precision: RenderOutputPrecision::EightBit,
            compiled_features: ALL_SHADER_FEATURES,
            used_features,
            masks: 0,
        };
        let slow = Duration::from_millis(700);
        for features in 1..5 {
            finished(work(features), 1_000_000, slow);
        }
        assert!(!full_shader_overflows());
        finished(work(1), 1_000_000, slow);
        finished(work(2), 1_000_000, slow);
        assert!(full_shader_overflows());
    }

    #[test]
    fn fast_gpus_render_whole_tiles_and_slow_ones_split_them() {
        assert_eq!(rows_for(Some(10.0), 2048, 2048), 2048);
        let slow = rows_for(Some(400.0), 2048, 2048);
        assert!(slow < 2048 && slow.is_multiple_of(GROUP_ROWS));
        assert_eq!(rows_for(Some(1e6), 2048, 2048), MIN_ROWS);
        assert_eq!(rows_for(Some(1e6), 2048, 20), 20);
        assert_eq!(rows_for(None, 2048, 2048), MIN_ROWS);
    }
}
