//! RawNIND through MNN: on the phone's GPU (OpenCL) for Qualcomm chips whose NPU can't run fp16
//! models, and on the CPU if the GPU can't be used. The user is told when that happens.
//!
//! The model is a plain U-Net of 3x3 convolutions, so a phone GPU runs out of arithmetic long before
//! memory bandwidth. MNN's Winograd kernels trade one for the other, and run in fp16.

use crate::ai::models::INVALID_OUTPUT;
use crate::render::gpu::fallback::{app_version, load_record, store_record};
use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use std::ffi::{CString, c_char, c_int, c_void};
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[cfg(rawnind_mnn)]
const MODEL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/rawnind_linear_fp16.mnn"));
#[cfg(not(rawnind_mnn))]
const MODEL: &[u8] = &[];

/// Part of the identity of saved results; change it with the MNN version or the model.
const ENGINE: &str = "MNN 3.6.2, RawNIND v1";
const RECORD_FILE: &str = "gpu_denoise.json";

const LIBRARIES: [&str; 3] = if cfg!(windows) {
    ["MNN.dll", "", "mnn_shim.dll"]
} else {
    ["libMNN.so", "libMNN_CL.so", "libmnn_shim.so"]
};
const DRIVERS: [&str; 2] = [
    "/vendor/lib64/libOpenCL.so",
    "/system/vendor/lib64/libOpenCL.so",
];

// MNN's OpenCL mode flags. Its quick tuning finds kernels as fast as the thorough one, in seconds.
const TUNE_FAST: c_int = 16;
const BUFFERS: c_int = 64 | TUNE_FAST;
const IMAGES: c_int = 128 | TUNE_FAST;

pub const MARGIN: usize = 40;
pub const OVERLAP: usize = 56;
/// The network halves the tile four times.
const TILE_ALIGN: usize = 16;
const MIN_SIDE: usize = 256;
const BASE_TILE: usize = 512;
const MAX_PIXELS: usize = 1024 * 1024;
/// A larger tile makes each kernel run longer, and the screen has to wait for it.
const MAX_TILE_SECONDS: f32 = 2.5;
/// Left free for the rest of the app and the system.
const MEMORY_RESERVE: u64 = 700 << 20;

/// After this many crashes in a row while starting the GPU, it isn't used for a day.
const MAX_ATTEMPTS: u32 = 2;
const RETRY_AFTER_SECONDS: u64 = 24 * 60 * 60;

type Create = unsafe extern "C" fn(
    *const c_void,
    usize,
    *const c_char,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
    *mut c_char,
    usize,
) -> *mut c_void;
type Run = unsafe extern "C" fn(*mut c_void, *const f32, *mut f32) -> c_int;
type Destroy = unsafe extern "C" fn(*mut c_void);

struct Api {
    create: Create,
    run: Run,
    destroy: Destroy,
}

fn library_dir() -> Option<PathBuf> {
    std::env::var_os("RAPIDRAW_NATIVE_LIB_DIR").map(PathBuf::from)
}

fn api() -> Result<&'static Api> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| {
        let dir = library_dir().ok_or("the app's native library folder is unknown")?;
        let mut last = None;
        for name in LIBRARIES.iter().filter(|name| !name.is_empty()) {
            // Loading libMNN_CL.so registers the OpenCL backend. The libraries stay loaded.
            let library = unsafe { libloading::Library::new(dir.join(name)) }
                .map_err(|e| format!("{} can't be loaded: {}", name, e))?;
            last = Some(&*Box::leak(Box::new(library)));
        }
        let shim = last.ok_or("no MNN library")?;
        let missing = |e: libloading::Error| e.to_string();
        unsafe {
            Ok(Api {
                create: *shim.get::<Create>(b"rr_mnn_create\0").map_err(missing)?,
                run: *shim.get::<Run>(b"rr_mnn_run\0").map_err(missing)?,
                destroy: *shim.get::<Destroy>(b"rr_mnn_destroy\0").map_err(missing)?,
            })
        }
    })
    .as_ref()
    .map_err(|e| anyhow!("{}", e))
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct GpuSetup {
    mode: c_int,
    fp16: bool,
    /// For one 512 px tile.
    seconds: f32,
}

impl GpuSetup {
    /// MNN's Winograd kernels need a texture that gets too wide for the GPU with larger tiles.
    fn max_side(&self) -> usize {
        if self.mode == IMAGES { 512 } else { 2048 }
    }

    fn cache_file(&self, dir: &Path) -> PathBuf {
        dir.join(format!("{}-{}.bin", self.mode, self.fp16))
    }

    fn tile(&self, width: usize, height: usize, max_pixels: usize) -> (usize, usize) {
        let slowest = (BASE_TILE * BASE_TILE) as f32 * MAX_TILE_SECONDS / self.seconds.max(1e-3);
        plan_tile(
            width,
            height,
            max_pixels.min(slowest as usize),
            self.max_side(),
        )
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Record {
    identity: String,
    attempts: u32,
    attempted: u64,
    setup: Option<GpuSetup>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn record() -> Record {
    let system = super::models::system_property("ro.build.fingerprint").unwrap_or_default();
    let identity = format!("{}, RapidRAW {}, {}", ENGINE, app_version(), system);
    load_record::<Record>(RECORD_FILE)
        .filter(|record| record.identity == identity)
        .unwrap_or(Record {
            identity,
            ..Record::default()
        })
}

/// Notes that the GPU is about to be started, so a driver crash is known the next time.
fn begin_attempt() {
    let mut record = record();
    record.attempts += 1;
    record.attempted = now();
    store_record(RECORD_FILE, Some(&record));
}

fn end_attempt() {
    let mut record = record();
    if record.attempts > 0 {
        record.attempts = 0;
        store_record(RECORD_FILE, Some(&record));
    }
}

static FAILED: AtomicBool = AtomicBool::new(false);

pub fn has_model() -> bool {
    !MODEL.is_empty()
}

pub fn gpu_failed() -> bool {
    FAILED.load(Ordering::Relaxed)
}

pub fn gpu_unavailable_reason() -> Option<&'static str> {
    static REASON: OnceLock<Option<&'static str>> = OnceLock::new();
    *REASON.get_or_init(|| {
        if cfg!(target_os = "android") && !DRIVERS.iter().any(|path| Path::new(path).exists()) {
            return Some("this device has no OpenCL driver");
        }
        let record = record();
        (record.attempts >= MAX_ATTEMPTS
            && now().saturating_sub(record.attempted) < RETRY_AFTER_SECONDS)
            .then_some("the app closed while starting the GPU twice in a row; it is tried again after a day")
    })
}

fn mark_gpu_failed(message: String) {
    FAILED.store(true, Ordering::Relaxed);
    super::models::warn_about_accelerator(message);
}

struct Network {
    api: &'static Api,
    handle: NonNull<c_void>,
    width: usize,
    height: usize,
}

// The handle is only used through `&mut self` or by the one owner.
unsafe impl Send for Network {}

impl Drop for Network {
    fn drop(&mut self) {
        unsafe { (self.api.destroy)(self.handle.as_ptr()) }
    }
}

impl Network {
    fn new(
        gpu: Option<&GpuSetup>,
        cache_dir: &Path,
        (width, height): (usize, usize),
    ) -> Result<Self> {
        let api = api()?;
        let cache = gpu.map(|setup| setup.cache_file(cache_dir));
        let cache = CString::new(
            cache
                .as_deref()
                .unwrap_or(Path::new(""))
                .to_string_lossy()
                .as_bytes(),
        )?;
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(4));
        let mut error = [0u8; 256];
        let handle = unsafe {
            (api.create)(
                MODEL.as_ptr().cast(),
                MODEL.len(),
                cache.as_ptr(),
                gpu.map_or(0, |setup| setup.mode),
                gpu.is_some_and(|setup| setup.fp16) as c_int,
                threads as c_int,
                width as c_int,
                height as c_int,
                error.as_mut_ptr().cast(),
                error.len(),
            )
        };
        let handle = NonNull::new(handle).ok_or_else(|| {
            let end = error.iter().position(|&b| b == 0).unwrap_or(error.len());
            anyhow!("{}", String::from_utf8_lossy(&error[..end]))
        })?;
        Ok(Self {
            api,
            handle,
            width,
            height,
        })
    }

    fn run(&mut self, input: &[f32]) -> Result<Vec<f32>> {
        let len = 3 * self.width * self.height;
        ensure!(input.len() == len, "the tile has the wrong size");
        let mut output = vec![0.0f32; len];
        let code =
            unsafe { (self.api.run)(self.handle.as_ptr(), input.as_ptr(), output.as_mut_ptr()) };
        ensure!(code == 0, "MNN error {}", code);
        ensure!(output.iter().all(|v| v.is_finite()), INVALID_OUTPUT);
        Ok(output)
    }
}

/// The tile size that covers the photo with the least work: whole tiles, no wider or higher than
/// needed, so little is computed twice or outside the photo.
fn plan_tile(width: usize, height: usize, max_pixels: usize, max_side: usize) -> (usize, usize) {
    let max_pixels = max_pixels.max(BASE_TILE * BASE_TILE);
    let sides = |len: usize| {
        let mut sides = Vec::new();
        for count in 1.. {
            let valid = (len + (count - 1) * OVERLAP).div_ceil(count);
            let side = (valid + 2 * MARGIN).next_multiple_of(TILE_ALIGN);
            if side <= max_side {
                sides.push((side.max(MIN_SIDE), count));
            }
            if side <= MIN_SIDE {
                break;
            }
        }
        sides
    };
    let rows = sides(height);
    sides(width)
        .into_iter()
        .flat_map(|column| rows.iter().map(move |&row| (column, row)))
        .filter(|((w, _), (h, _))| w * h <= max_pixels)
        .min_by_key(|((w, columns), (h, rows))| w * columns * h * rows)
        .map_or((BASE_TILE, BASE_TILE), |((w, _), (h, _))| (w, h))
}

fn work(width: usize, height: usize, (w, h): (usize, usize)) -> usize {
    let count = |len: usize, side: usize| {
        let valid = side - 2 * MARGIN;
        1 + len.saturating_sub(valid).div_ceil(valid - OVERLAP)
    };
    count(width, w) * w * count(height, h) * h
}

fn available_memory() -> u64 {
    sysinfo::System::new_with_specifics(sysinfo::RefreshKind::nothing()).map_or(0, |mut system| {
        system.refresh_memory();
        system.available_memory()
    })
}

/// How many pixels a tile can have with the memory that is free now, after what the rest of the
/// denoise needs for a photo of this size. MNN needs about 700 bytes per pixel in fp16.
fn pixels_that_fit(width: usize, height: usize, fp16: bool) -> usize {
    let bytes_per_pixel = if fp16 { 1000 } else { 1800 };
    let photo = (width * height * 12) as u64;
    let free = available_memory().saturating_sub(MEMORY_RESERVE + photo);
    ((free / bytes_per_pixel) as usize).min(MAX_PIXELS)
}

/// A noisy test tile with a wide range of brightness, including highlights above 1.
fn test_tile() -> Vec<f32> {
    let mut seed = 0x9e37_79b9u32;
    let mut noise = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32 - 0.5
    };
    let mut tile = Vec::with_capacity(3 * BASE_TILE * BASE_TILE);
    for channel in 0..3 {
        for y in 0..BASE_TILE {
            for x in 0..BASE_TILE {
                let slope = (x + channel * 40) as f32 / BASE_TILE as f32;
                let level = 1.6 * slope * slope * if (y / 32) % 2 == 0 { 1.0 } else { 0.25 };
                tile.push((level + noise() * 0.12 * (level + 0.02).sqrt()).max(0.0));
            }
        }
    }
    tile
}

fn accurate(output: &[f32], reference: &[f32]) -> bool {
    let (mut bias, mut error, mut worst) = (0.0f64, 0.0f64, 0.0f32);
    for (a, b) in output.iter().zip(reference) {
        bias += f64::from(a - b);
        error += f64::from((a - b).abs());
        worst = worst.max((a - b).abs());
    }
    let count = reference.len() as f64;
    let (bias, error) = (bias / count, error / count);
    log::info!(
        "GPU denoise check: average error {:.5}, bias {:.5}, largest error {:.4}",
        error,
        bias,
        worst
    );
    bias.abs() < 0.001 && error < 0.002 && worst < 0.05
}

/// Finds the fastest way to run the model on this GPU whose result matches the CPU's. OpenCL drivers
/// differ too much between phones to assume either.
fn calibrate(cache_dir: &Path) -> Result<GpuSetup> {
    let _ = fs::remove_dir_all(cache_dir);
    fs::create_dir_all(cache_dir)?;
    let size = (BASE_TILE, BASE_TILE);
    let input = test_tile();
    let reference = Network::new(None, cache_dir, size)?.run(&input)?;
    let mut problem = anyhow!("its results are wrong");
    for fp16 in [true, false] {
        let mut best: Option<(f32, GpuSetup)> = None;
        for mode in [BUFFERS, IMAGES] {
            let mut setup = GpuSetup {
                mode,
                fp16,
                seconds: 0.0,
            };
            let mut measure = || -> Result<bool> {
                let mut network = Network::new(Some(&setup), cache_dir, size)?;
                network.run(&input)?;
                let started = Instant::now();
                let output = network.run(&input)?;
                setup.seconds = started.elapsed().as_secs_f32();
                Ok(accurate(&output, &reference))
            };
            match measure() {
                Ok(true) => {
                    let tile = setup.tile(6000, 4000, MAX_PIXELS);
                    let cost = work(6000, 4000, tile) as f32 * setup.seconds;
                    log::info!("GPU denoise: {:?} works, 24 MP tiles {:?}", setup, tile);
                    if best.is_none_or(|(least, _)| cost < least) {
                        best = Some((cost, setup));
                    }
                }
                Ok(false) => log::warn!("GPU denoise: {:?} gives wrong results", setup),
                Err(e) => {
                    log::warn!("GPU denoise: {:?} failed: {}", setup, e);
                    problem = e;
                }
            }
        }
        if let Some((_, setup)) = best {
            return Ok(setup);
        }
    }
    Err(problem)
}

pub struct MnnSession {
    gpu: Option<GpuSetup>,
    cache_dir: PathBuf,
    /// Only exists while a photo is denoised, because it holds hundreds of MB.
    network: Option<Network>,
    /// The GPU was started for this photo and hasn't finished a tile yet.
    starting: bool,
}

impl MnnSession {
    pub fn new(cache_dir: PathBuf, use_gpu: bool) -> Result<Self> {
        api()?;
        let mut session = Self {
            gpu: None,
            cache_dir,
            network: None,
            starting: false,
        };
        if !use_gpu || gpu_failed() {
            log::info!("RawNIND runs on the CPU (AI GPU acceleration is off or not available)");
            return Ok(session);
        }
        let setup = match (gpu_unavailable_reason(), record().setup) {
            (Some(reason), _) => Err(anyhow!("{}", reason)),
            (None, Some(setup)) => Ok(setup),
            (None, None) => {
                let started = Instant::now();
                begin_attempt();
                let setup = calibrate(&session.cache_dir);
                let mut record = record();
                record.attempts = 0;
                record.setup = setup.as_ref().ok().copied();
                store_record(RECORD_FILE, Some(&record));
                log::info!("Set the GPU up for AI denoise in {:.1?}", started.elapsed());
                setup
            }
        };
        match setup {
            Ok(setup) => {
                log::info!("RawNIND runs on the GPU (OpenCL): {:?}", setup);
                session.gpu = Some(setup);
            }
            Err(e) => mark_gpu_failed(format!(
                "AI denoise can't use the GPU, so it runs on the CPU (much slower): {}",
                e
            )),
        }
        Ok(session)
    }

    /// Gets ready for a photo of this size and returns the tile size to use.
    pub fn prepare(&mut self, width: usize, height: usize) -> Result<(usize, usize)> {
        self.finish();
        let started = Instant::now();
        while let Some(setup) = self.gpu {
            let mut pixels = pixels_that_fit(width, height, setup.fp16);
            if !self.starting {
                begin_attempt();
                self.starting = true;
            }
            loop {
                let tile = setup.tile(width, height, pixels);
                match Network::new(Some(&setup), &self.cache_dir, tile) {
                    Ok(network) => {
                        self.network = Some(network);
                        log::info!(
                            "GPU denoise: {}x{} px tiles, ready in {:.1?}",
                            tile.0,
                            tile.1,
                            started.elapsed()
                        );
                        return Ok(tile);
                    }
                    Err(e) if tile.0 * tile.1 > BASE_TILE * BASE_TILE => {
                        log::warn!("A {}x{} px tile doesn't work: {}", tile.0, tile.1, e);
                        pixels = tile.0 * tile.1 / 2;
                    }
                    Err(e) => {
                        self.use_cpu(e);
                        break;
                    }
                }
            }
        }
        let tile = plan_tile(
            width,
            height,
            pixels_that_fit(width, height, false) / 2,
            1024,
        );
        self.network = Some(Network::new(None, &self.cache_dir, tile)?);
        Ok(tile)
    }

    fn use_cpu(&mut self, error: anyhow::Error) {
        self.finish();
        self.gpu = None;
        mark_gpu_failed(format!(
            "The GPU failed during AI denoise, so it continues on the CPU (much slower): {}",
            error
        ));
    }

    pub fn run(&mut self, input: &[f32]) -> Result<Vec<f32>> {
        let network = self
            .network
            .as_mut()
            .ok_or_else(|| anyhow!("AI denoise isn't ready"))?;
        let size = (network.width, network.height);
        match network.run(input) {
            Ok(output) => {
                if std::mem::take(&mut self.starting) {
                    end_attempt();
                }
                Ok(output)
            }
            Err(e) if self.gpu.is_some() => {
                self.use_cpu(e);
                let mut network = Network::new(None, &self.cache_dir, size)?;
                let output = network.run(input);
                self.network = Some(network);
                output
            }
            Err(e) => Err(e),
        }
    }

    /// Gives the memory back. The compiled kernels are cached, so the next photo starts quickly.
    pub fn finish(&mut self) {
        self.network = None;
        if std::mem::take(&mut self.starting) {
            end_attempt();
        }
    }
}
