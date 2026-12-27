use crate::adjustments::capture_sharpening;
use crate::ai::base_cache::{BaseCache, CachedBase, HALF_CHUNK, entry_key, source_string};
use crate::ai::models::{DenoiseDevice, DenoiseModel, DenoiseSession, denoise_device};
use crate::ai::shake_reduction;
use crate::app::state::{AppState, LoadedImage};
use crate::decode::formats::is_raw_file;
use crate::decode::image_loader::load_base_image_from_bytes;
use crate::library::file_ops::read_file_mapped;
use crate::render::adjustment_utils::is_effect_enabled;
use crate::render::color_space::working_luma;
use half::f16;
use half::slice::HalfFloatSliceExt;
use image::{DynamicImage, GenericImageView, Rgb32FImage, imageops};
use rayon::prelude::*;
use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;
use tauri::Manager;

const MODEL_TAG: &str = "nind-v7";
// fp16 on the Hexagon NPU differs from the CPU by about 1e-5, so cache it separately.
const NPU_MODEL_TAG: &str = "nind-v7-qnn";
const RAWNIND_TAG: &str = "rawnind-linear-v3";
const RAWNIND_NPU_TAG: &str = "rawnind-linear-v3-qnn";
const RAWNIND_GPU_TAG: &str = "rawnind-linear-v3-mnn-cl";
const BM3D_TAG: &str = "bm3d-v4";
const BM3D_INTENSITY: f32 = 0.15;

static CACHE: BaseCache = BaseCache::new(
    "ai_denoise",
    "rrdn",
    b"RRDN0003",
    b"RRDN0002",
    "ai-denoise",
    "AI denoise",
);

pub fn initialize_cache_dir(cache_dir: &Path) {
    CACHE.initialize_dir(cache_dir);
}

pub fn set_disk_cache_limit_gb(limit_gb: u32) {
    CACHE.set_disk_limit_gb(limit_gb);
}

pub fn is_enabled(adjustments: &serde_json::Value) -> bool {
    is_effect_enabled(adjustments, "noiseReduction", "aiDenoiseEnabled")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DenoiseMethod {
    Nind,
    Bm3d,
    RawNind,
}

impl DenoiseMethod {
    pub const ALL: [Self; 3] = [Self::Nind, Self::Bm3d, Self::RawNind];

    pub fn from_adjustments(adjustments: &serde_json::Value) -> Self {
        match adjustments["aiDenoiseMethod"].as_str() {
            Some("bm3d") => Self::Bm3d,
            Some("rawnind") => Self::RawNind,
            _ => Self::Nind,
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::Nind => match denoise_device(DenoiseModel::Nind) {
                DenoiseDevice::Npu => NPU_MODEL_TAG,
                _ => MODEL_TAG,
            },
            Self::RawNind => match denoise_device(DenoiseModel::RawNind) {
                DenoiseDevice::Npu => RAWNIND_NPU_TAG,
                DenoiseDevice::Gpu => RAWNIND_GPU_TAG,
                DenoiseDevice::Cpu => RAWNIND_TAG,
            },
            Self::Bm3d => BM3D_TAG,
        }
    }
}

type Session = Arc<DenoiseSession>;

pub fn cache_epoch() -> u64 {
    CACHE.epoch()
}

fn key(source: &str, method: DenoiseMethod, steady: bool) -> String {
    let tag = shake_reduction::tag(method.tag(), steady);
    entry_key(source, &capture_sharpening::tag(&tag, source))
}

pub fn full_strength(path: &str, method: DenoiseMethod, steady: bool) -> Option<Arc<CachedBase>> {
    let source = source_string(path);
    CACHE.load(&key(&source, method, steady), &source)
}

/// Whether `apply_ai_denoise` would leave the image unchanged because its result can't be read.
pub fn is_result_missing(path: &str, adjustments: &serde_json::Value) -> bool {
    if !is_enabled(adjustments) || blend_strength(adjustments).0 <= 0.0 {
        return false;
    }
    let steady = shake_reduction::is_enabled(adjustments);
    (steady && shake_reduction::full_strength(path).is_none())
        || full_strength(path, DenoiseMethod::from_adjustments(adjustments), steady).is_none()
}

pub fn blend_strength(adjustments: &serde_json::Value) -> (f32, f32) {
    let amount =
        (adjustments["aiDenoiseAmount"].as_f64().unwrap_or(100.0) as f32 / 100.0).clamp(0.0, 1.0);
    let detail =
        (adjustments["aiDenoiseDetail"].as_f64().unwrap_or(15.0) as f32 / 100.0).clamp(0.0, 1.0);
    (amount, detail)
}

/// Keeps the color of near-black pixels from being amplified when grain brightens them.
const GRAIN_PEDESTAL: f32 = 1e-4;

/// Luminance noise that is kept scales the denoised pixel, so it keeps the denoised color. Adding it
/// equally to all channels would shift the color of dark pixels, which looks like color noise. The
/// part of the original that isn't denoised (`amount` below 1) is added back unchanged.
pub fn blend_into(out: &mut [f32], denoised: &[f16], (amount, detail): (f32, f32)) {
    let luma_keep = 1.0 - amount * (1.0 - detail);
    let chroma_keep = 1.0 - amount;
    let [luma_r, luma_g, luma_b] = working_luma();

    out.par_chunks_mut(HALF_CHUNK)
        .zip(denoised.par_chunks(HALF_CHUNK))
        .for_each(|(chunk, dn_chunk)| {
            let mut dn_values = vec![0.0f32; dn_chunk.len()];
            dn_chunk.convert_to_f32_slice(&mut dn_values);
            for (px, dn) in chunk
                .as_chunks_mut::<3>()
                .0
                .iter_mut()
                .zip(dn_values.as_chunks::<3>().0)
            {
                let r = [px[0] - dn[0], px[1] - dn[1], px[2] - dn[2]];
                let r_luma = luma_r * r[0] + luma_g * r[1] + luma_b * r[2];
                let dn_luma = luma_r * dn[0] + luma_g * dn[1] + luma_b * dn[2];
                let grain = luma_keep * r_luma;
                let scale = amount / (dn_luma.max(0.0) + GRAIN_PEDESTAL);
                for c in 0..3 {
                    let tint = chroma_keep + scale * (dn[c].max(0.0) + GRAIN_PEDESTAL);
                    px[c] = dn[c] + chroma_keep * (r[c] - r_luma) + grain * tint;
                }
            }
        });
}

pub fn apply_ai_denoise<'a>(
    base: &'a DynamicImage,
    path: &str,
    adjustments: &serde_json::Value,
    steady: bool,
) -> Cow<'a, DynamicImage> {
    if !is_enabled(adjustments) {
        return Cow::Borrowed(base);
    }

    let strength = blend_strength(adjustments);
    if strength.0 <= 0.0 {
        return Cow::Borrowed(base);
    }

    let method = DenoiseMethod::from_adjustments(adjustments);
    let Some(entry) = full_strength(path, method, steady) else {
        return Cow::Borrowed(base);
    };

    let (w, h) = base.dimensions();
    let resized: Option<Vec<f16>> = ((entry.width, entry.height) != (w, h)).then(|| {
        let resized = imageops::resize(&entry.to_rgb32f(), w, h, imageops::FilterType::Triangle);
        resized
            .as_raw()
            .par_iter()
            .map(|v| f16::from_f32(*v))
            .collect()
    });
    let denoised: &[f16] = resized.as_deref().unwrap_or(&entry.data);

    let mut out = base.to_rgb32f();
    blend_into(&mut out, denoised, strength);

    Cow::Owned(DynamicImage::ImageRgb32F(out))
}

const GRID_PERIOD: usize = 16;
const GRID_LATTICE: usize = 4;
const GRID_PHASES: usize = GRID_LATTICE * GRID_LATTICE;
const GRID_TAPS: usize = 7;
const GRID_CLIP: f32 = 1e-3;
const NYQUIST_STEP: usize = 4;
const NYQUIST_FULL: f32 = 1e-3;
const NYQUIST_NONE: f32 = 2e-3;

fn median_across_blocks(src: &[f32], dst: &mut [f32], count: usize, stride: usize) {
    const NETWORK: [(usize, usize); 16] = [
        (0, 6),
        (2, 3),
        (4, 5),
        (0, 2),
        (1, 4),
        (3, 6),
        (0, 1),
        (2, 5),
        (3, 4),
        (1, 2),
        (4, 6),
        (2, 3),
        (4, 5),
        (1, 2),
        (3, 4),
        (5, 6),
    ];
    let reach = (GRID_TAPS / 2) as isize;
    dst.par_chunks_exact_mut(GRID_PHASES)
        .enumerate()
        .for_each(|(block, out)| {
            let line = block / stride % count;
            let first = block - line * stride;
            let mut taps: [[f32; GRID_PHASES]; GRID_TAPS] = std::array::from_fn(|t| {
                let at = (line as isize + t as isize - reach).clamp(0, count as isize - 1) as usize;
                let b = first + at * stride;
                src[b * GRID_PHASES..(b + 1) * GRID_PHASES]
                    .try_into()
                    .expect("block holds every phase")
            });
            for (a, b) in NETWORK {
                let (lo, hi) = (taps[a], taps[b]);
                for p in 0..GRID_PHASES {
                    taps[a][p] = lo[p].min(hi[p]);
                    taps[b][p] = lo[p].max(hi[p]);
                }
            }
            out.copy_from_slice(&taps[GRID_TAPS / 2]);
        });
}

fn nyquist_signs(x: usize, y: usize) -> [f32; 3] {
    let sign = |n: usize| if n.is_multiple_of(2) { 1.0 } else { -1.0 };
    [sign(x + y), sign(y), sign(x)]
}

fn remove_nyquist_patterns(image: &mut Rgb32FImage, c: usize, detail: &mut [f32]) {
    const SPLINE: [f32; 10] = [1.0, 3.0, 6.0, 10.0, 12.0, 12.0, 10.0, 6.0, 3.0, 1.0];
    let w = image.width() as usize;
    let h = image.height() as usize;
    let (sw, sh) = (w.div_ceil(NYQUIST_STEP), h.div_ceil(NYQUIST_STEP));
    let reach = SPLINE.len() / 2 - NYQUIST_STEP / 2;
    let taps = |center: usize, len: usize| {
        let start = center * NYQUIST_STEP;
        SPLINE
            .iter()
            .enumerate()
            .map(move |(t, &k)| ((start + t).saturating_sub(reach).min(len - 1), k / 64.0))
    };

    let mut rows = vec![[0.0f32; 3]; h * sw];
    rows.par_chunks_exact_mut(sw)
        .enumerate()
        .for_each(|(y, out)| {
            let line = &detail[y * w..(y + 1) * w];
            for (sx, acc) in out.iter_mut().enumerate() {
                for (x, k) in taps(sx, w) {
                    let v = line[x] * k;
                    for (a, s) in acc.iter_mut().zip(nyquist_signs(x, y)) {
                        *a += v * s;
                    }
                }
            }
        });

    let mut amplitude = [
        vec![0.0f32; sw * sh],
        vec![0.0f32; sw * sh],
        vec![0.0f32; sw * sh],
    ];
    let [checker, across, along] = &mut amplitude;
    checker
        .par_chunks_exact_mut(sw)
        .zip(across.par_chunks_exact_mut(sw))
        .zip(along.par_chunks_exact_mut(sw))
        .enumerate()
        .for_each(|(sy, ((p0, p1), p2))| {
            for (y, k) in taps(sy, h) {
                for (sx, acc) in rows[y * sw..(y + 1) * sw].iter().enumerate() {
                    p0[sx] += acc[0] * k;
                    p1[sx] += acc[1] * k;
                    p2[sx] += acc[2] * k;
                }
            }
        });
    drop(rows);
    for plane in &mut amplitude {
        box_filter(plane, sw, sh, 1, 1, 1);
    }

    let (fw, fh) = ((sw * NYQUIST_STEP) as f32, (sh * NYQUIST_STEP) as f32);
    image
        .par_chunks_exact_mut(w * 3)
        .zip(detail.par_chunks_exact_mut(w))
        .enumerate()
        .for_each(|(y, (row, det))| {
            let v = (y as f32 + 0.5) / fh;
            for (x, px) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                let tap = BilinearTap::new((x as f32 + 0.5) / fw, v, sw, sh);
                let mut pattern = 0.0;
                for (plane, s) in amplitude.iter().zip(nyquist_signs(x, y)) {
                    let a = tap.sample(plane);
                    let keep =
                        ((NYQUIST_NONE - a.abs()) / (NYQUIST_NONE - NYQUIST_FULL)).clamp(0.0, 1.0);
                    pattern += a * keep * s;
                }
                px[c] -= pattern;
                det[x] -= pattern;
            }
        });
}

fn remove_tile_grid(image: &mut Rgb32FImage, max: f32) {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let (bw, bh) = (w.div_ceil(GRID_PERIOD), h.div_ceil(GRID_PERIOD));
    if bw < 2 || bh < 2 {
        return;
    }

    for c in 0..3 {
        let mut detail: Vec<f32> = image.as_raw().par_chunks_exact(3).map(|px| px[c]).collect();
        let mut low = detail.clone();
        box_filter(&mut low, w, h, 1, GRID_PERIOD / 2, GRID_PERIOD / 2 - 1);
        detail
            .par_iter_mut()
            .zip(low.par_iter())
            .for_each(|(d, &l)| *d -= l);
        drop(low);

        remove_nyquist_patterns(image, c, &mut detail);

        let mut blocks = vec![0.0f32; bw * bh * GRID_PHASES];
        let share = (GRID_PHASES as f32) / (GRID_PERIOD * GRID_PERIOD) as f32;
        blocks
            .par_chunks_exact_mut(bw * GRID_PHASES)
            .enumerate()
            .for_each(|(by, row)| {
                for py in 0..GRID_PERIOD {
                    let y = (by * GRID_PERIOD + py).min(h - 1);
                    let lane_y = py % GRID_LATTICE * GRID_LATTICE;
                    for bx in 0..bw {
                        for px in 0..GRID_PERIOD {
                            let i = y * w + (bx * GRID_PERIOD + px).min(w - 1);
                            row[bx * GRID_PHASES + lane_y + px % GRID_LATTICE] +=
                                detail[i].clamp(-GRID_CLIP, GRID_CLIP) * share;
                        }
                    }
                }
            });
        drop(detail);

        let mut across = vec![0.0f32; blocks.len()];
        median_across_blocks(&blocks, &mut across, bw, 1);
        median_across_blocks(&across, &mut blocks, bh, bw);
        drop(across);

        blocks
            .par_chunks_exact_mut(GRID_PHASES)
            .for_each(|pattern| {
                let mean = pattern.iter().sum::<f32>() / GRID_PHASES as f32;
                pattern.iter_mut().for_each(|v| *v -= mean);
            });

        image
            .par_chunks_exact_mut(w * 3)
            .enumerate()
            .for_each(|(y, row)| {
                let (by, lane_y) = (y / GRID_PERIOD, y % GRID_LATTICE * GRID_LATTICE);
                for (x, px) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                    let block = by * bw + x / GRID_PERIOD;
                    let v = blocks[block * GRID_PHASES + lane_y + x % GRID_LATTICE];
                    px[c] = (px[c] - v).clamp(0.0, max);
                }
            });
    }
}

pub(crate) const LOW_BLOCK: usize = 16;

pub(crate) fn restore_low_frequencies(denoised: &mut Rgb32FImage, source: &Rgb32FImage) {
    let (w, h) = (source.width() as usize, source.height() as usize);
    restore_means(denoised, w, h, block_means(source, w, h), |_| 1.0);
}

pub(crate) fn block_means(image: &[f32], w: usize, h: usize) -> Vec<Vec<f32>> {
    let (sw, sh) = (w.div_ceil(LOW_BLOCK), h.div_ceil(LOW_BLOCK));
    (0..3)
        .map(|c| {
            let mut plane = vec![0.0f32; sw * sh];
            plane
                .par_chunks_exact_mut(sw)
                .enumerate()
                .for_each(|(sy, row)| {
                    let y_range = sy * LOW_BLOCK..((sy + 1) * LOW_BLOCK).min(h);
                    for (sx, out) in row.iter_mut().enumerate() {
                        let x_range = sx * LOW_BLOCK..((sx + 1) * LOW_BLOCK).min(w);
                        let mut acc = 0.0f32;
                        for y in y_range.clone() {
                            for x in x_range.clone() {
                                acc += image[(y * w + x) * 3 + c];
                            }
                        }
                        *out = acc / (y_range.len() * x_range.len()) as f32;
                    }
                });
            plane
        })
        .collect()
}

pub(crate) fn restore_means(
    image: &mut [f32],
    w: usize,
    h: usize,
    before: Vec<Vec<f32>>,
    weight: impl Fn(&[f32]) -> f32 + Sync,
) {
    let after = block_means(image, w, h);
    let drift = before
        .into_iter()
        .zip(after)
        .map(|(mut b, a)| {
            b.iter_mut().zip(a).for_each(|(b, a)| *b -= a);
            b
        })
        .collect();
    add_low_frequencies(image, w, h, drift, weight);
}

pub(crate) fn add_low_frequencies(
    image: &mut [f32],
    w: usize,
    h: usize,
    mut planes: Vec<Vec<f32>>,
    weight: impl Fn(&[f32]) -> f32 + Sync,
) {
    let (sw, sh) = (w.div_ceil(LOW_BLOCK), h.div_ceil(LOW_BLOCK));
    if sw < 2 || sh < 2 {
        return;
    }
    for plane in &mut planes {
        for _ in 0..3 {
            box_filter(plane, sw, sh, 1, 1, 1);
        }
    }
    let taps = |n: usize, cells: usize| {
        (0..n)
            .map(|i| {
                let f = ((i as f32 + 0.5) / n as f32 * cells as f32 - 0.5)
                    .clamp(0.0, (cells - 1) as f32);
                let lo = f as usize;
                (lo, (lo + 1).min(cells - 1), f - lo as f32)
            })
            .collect::<Vec<_>>()
    };
    let (columns, rows) = (taps(w, sw), taps(h, sh));
    image
        .par_chunks_exact_mut(w * 3)
        .zip(rows)
        .for_each(|(row, (y0, y1, wy))| {
            let lines: Vec<Vec<f32>> = planes
                .iter()
                .map(|p| {
                    let (a, b) = (&p[y0 * sw..(y0 + 1) * sw], &p[y1 * sw..(y1 + 1) * sw]);
                    a.iter().zip(b).map(|(a, b)| a + (b - a) * wy).collect()
                })
                .collect();
            for (px, &(x0, x1, wx)) in row.as_chunks_mut::<3>().0.iter_mut().zip(&columns) {
                let k = weight(px);
                if k <= 0.0 {
                    continue;
                }
                for (v, line) in px.iter_mut().zip(&lines) {
                    *v += (line[x0] + (line[x1] - line[x0]) * wx) * k;
                }
            }
        });
}

fn run_denoiser(
    base: Cow<DynamicImage>,
    session: Option<&Session>,
    method: DenoiseMethod,
    on_progress: &(dyn Fn(f32) -> bool + Sync),
) -> Result<Rgb32FImage, String> {
    let source = match &*base {
        DynamicImage::ImageRgb32F(image) => Cow::Borrowed(image),
        other => Cow::Owned(other.to_rgb32f()),
    };
    let (w, h) = (source.width() as usize, source.height() as usize);
    let means = block_means(&source, w, h);
    let rawnind = method == DenoiseMethod::RawNind;
    let mut output = match session {
        Some(session) => crate::ai::tiling::run_ai_denoise(&source, session, rawnind, on_progress)
            .map_err(|e| e.to_string())?,
        None => crate::ai::bm3d::denoise(&source, BM3D_INTENSITY, on_progress)
            .ok_or("Denoise was cancelled")?,
    };

    // RawNIND denoises highlights above 1.0 itself. Adding the noisy excess to its output would brighten
    // them, and `restore_means` would then take that color out of the dark areas around them.
    if rawnind {
        drop(source);
        drop(base);
        remove_tile_grid(&mut output, f32::INFINITY);
    } else {
        if session.is_some() {
            remove_tile_grid(&mut output, 1.0);
        }
        output
            .par_iter_mut()
            .zip(source.as_raw().par_iter())
            .for_each(|(dn, &src)| *dn += (src - 1.0).max(0.0));
    }

    restore_means(&mut output, w, h, means, |_| 1.0);
    Ok(output)
}

/// RawNIND is trained on unprocessed raw photos. The base image already has color noise reduction,
/// which smears the noise into blotches the model keeps as detail, so develop the raw without it.
fn unprocessed_raw(
    app_handle: &tauri::AppHandle,
    path: &str,
    base: &DynamicImage,
) -> Result<DynamicImage, String> {
    let source = source_string(path);
    let mut settings = crate::app::settings::load_settings(app_handle.clone()).unwrap_or_default();
    settings.raw_preprocessing_color_nr = Some(0.0);
    let bytes = read_file_mapped(Path::new(&source)).map_err(|e| e.to_string())?;
    let raw = load_base_image_from_bytes(&bytes, &source, false, &settings, None)
        .map_err(|e| e.to_string())?;
    if raw.dimensions() != base.dimensions() {
        return Err(format!(
            "The unprocessed RAW is {:?}, but the photo is {:?}",
            raw.dimensions(),
            base.dimensions()
        ));
    }
    Ok(raw)
}

fn denoise(
    app_handle: &tauri::AppHandle,
    path: &str,
    base: &DynamicImage,
    session: Option<&Session>,
    method: DenoiseMethod,
    steady: bool,
    on_progress: &(dyn Fn(f32) -> bool + Sync),
) -> Result<Rgb32FImage, String> {
    if method != DenoiseMethod::RawNind || steady || !is_raw_file(source_string(path)) {
        let input = capture_sharpening::ai_input(base, path, steady)?;
        return run_denoiser(input, session, method, on_progress);
    }
    if !on_progress(0.0) {
        return Err("Denoise was cancelled".to_string());
    }
    let raw = unprocessed_raw(app_handle, path, base)?;
    let denoised = run_denoiser(Cow::Owned(raw), session, method, on_progress)?;
    // Sharpen after denoising, so noise isn't sharpened into the model's input.
    let denoised = Cow::Owned(DynamicImage::ImageRgb32F(denoised));
    Ok(capture_sharpening::apply(denoised, path, false)
        .into_owned()
        .into_rgb32f())
}

async fn load_session(
    app_handle: tauri::AppHandle,
    method: DenoiseMethod,
) -> Result<Option<Session>, String> {
    let model = match method {
        DenoiseMethod::Nind => DenoiseModel::Nind,
        DenoiseMethod::RawNind => DenoiseModel::RawNind,
        DenoiseMethod::Bm3d => return Ok(None),
    };
    let state = app_handle.state::<AppState>();
    crate::ai::models::get_or_init_denoise_model(
        &app_handle,
        &state.ai_state,
        &state.ai_init_lock,
        model,
    )
    .await
    .map(Some)
    .map_err(|e| e.to_string())
}

pub fn ensure_generated(
    app_handle: &tauri::AppHandle,
    loaded_image: &LoadedImage,
    adjustments: &serde_json::Value,
) {
    if !is_enabled(adjustments) {
        return;
    }

    let path = loaded_image.path.clone();
    let steady = shake_reduction::is_enabled(adjustments);
    if shake_reduction::is_waiting(&path, steady) {
        return;
    }
    let source = source_string(&path);
    let method = DenoiseMethod::from_adjustments(adjustments);
    let Some(job) = CACHE.job(key(&source, method, steady), &loaded_image.image, source) else {
        return;
    };
    let session = load_session(app_handle.clone(), method);
    let handle = app_handle.clone();
    CACHE.spawn(
        app_handle,
        loaded_image,
        job,
        true,
        session,
        move |session, base, progress| {
            denoise(
                &handle,
                &path,
                base,
                session.as_ref(),
                method,
                steady,
                progress,
            )
        },
    );
}

pub fn has_cached_entry(path: &str, method: DenoiseMethod, steady: bool) -> bool {
    let source = source_string(path);
    CACHE.has_entry(&key(&source, method, steady), &source)
}

pub fn is_generating(path: &str) -> bool {
    let source = source_string(path);
    DenoiseMethod::ALL.iter().any(|&method| {
        [false, true]
            .into_iter()
            .any(|steady| CACHE.is_pending(&key(&source, method, steady)))
    })
}

pub fn wanted_keys(path: &str, adjustments: &serde_json::Value) -> Vec<String> {
    let steady = shake_reduction::is_enabled(adjustments);
    let method = DenoiseMethod::from_adjustments(adjustments);
    is_enabled(adjustments)
        .then(|| key(&source_string(path), method, steady))
        .into_iter()
        .collect()
}

pub fn cancel_left_photos(open_path: &str) {
    CACHE.cancel_left_photos(open_path);
}

pub fn cancel(path: &str, keys: Option<&[String]>) {
    CACHE.cancel(path, keys);
}

pub fn generate_for_base(
    app_handle: &tauri::AppHandle,
    path: &str,
    base: &DynamicImage,
    method: DenoiseMethod,
    steady: bool,
) -> Result<bool, String> {
    if let Some(waiting) = shake_reduction::wait(path, steady) {
        return waiting;
    }
    CACHE.generate_blocking(
        app_handle,
        path,
        base,
        key(&source_string(path), method, steady),
        load_session(app_handle.clone(), method),
        |session, base, progress| {
            denoise(
                app_handle,
                path,
                base,
                session.as_ref(),
                method,
                steady,
                progress,
            )
        },
    )
}

#[tauri::command]
pub fn clear_ai_denoise_cache() -> Result<(), String> {
    CACHE.clear()
}

struct BilinearTap {
    i00: usize,
    i10: usize,
    i01: usize,
    i11: usize,
    wx: f32,
    wy: f32,
}

impl BilinearTap {
    #[inline(always)]
    fn new(u: f32, v: f32, w: usize, h: usize) -> Self {
        let fx = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
        let fy = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
        let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        Self {
            i00: y0 * w + x0,
            i10: y0 * w + x1,
            i01: y1 * w + x0,
            i11: y1 * w + x1,
            wx: fx - x0 as f32,
            wy: fy - y0 as f32,
        }
    }

    #[inline(always)]
    fn sample(&self, buf: &[f32]) -> f32 {
        let top = buf[self.i00] + (buf[self.i10] - buf[self.i00]) * self.wx;
        let bot = buf[self.i01] + (buf[self.i11] - buf[self.i01]) * self.wx;
        top + (bot - top) * self.wy
    }
}

fn box_filter(buf: &mut [f32], w: usize, h: usize, ch: usize, before: usize, after: usize) {
    if before + after == 0 || w < 2 || h < 2 {
        return;
    }
    let (rb, ra) = (before as isize, after as isize);
    let inv = 1.0 / (before + after + 1) as f32;
    let wi = w as isize;
    let hi = h as isize;
    let stride = w * ch;

    buf.par_chunks_exact_mut(stride).for_each(|row| {
        let src = row.to_vec();
        let mut sums = vec![0.0f32; ch];
        for i in -rb..=ra {
            let ix = i.clamp(0, wi - 1) as usize;
            for (c, s) in sums.iter_mut().enumerate() {
                *s += src[ix * ch + c];
            }
        }
        for x in 0..w {
            for (c, s) in sums.iter().enumerate() {
                row[x * ch + c] = *s * inv;
            }
            let add = ((x as isize + ra + 1).clamp(0, wi - 1)) as usize;
            let sub = ((x as isize - rb).clamp(0, wi - 1)) as usize;
            for (c, s) in sums.iter_mut().enumerate() {
                *s += src[add * ch + c] - src[sub * ch + c];
            }
        }
    });

    let src = buf.to_vec();
    let threads = rayon::current_num_threads().max(1);
    let block_rows = h.div_ceil(threads).max(1);

    buf.par_chunks_mut(block_rows * stride)
        .enumerate()
        .for_each(|(bi, block)| {
            let y_start = bi * block_rows;
            let rows_here = block.len() / stride;
            let mut sums = vec![0.0f32; stride];

            for i in -rb..=ra {
                let iy = (y_start as isize + i).clamp(0, hi - 1) as usize * stride;
                for (j, s) in sums.iter_mut().enumerate() {
                    *s += src[iy + j];
                }
            }

            for yy in 0..rows_here {
                let y = y_start + yy;
                let base = yy * stride;
                for (j, s) in sums.iter().enumerate() {
                    block[base + j] = *s * inv;
                }
                let add = ((y as isize + ra + 1).clamp(0, hi - 1)) as usize * stride;
                let sub = ((y as isize - rb).clamp(0, hi - 1)) as usize * stride;
                for (j, s) in sums.iter_mut().enumerate() {
                    *s += src[add + j] - src[sub + j];
                }
            }
        });
}
