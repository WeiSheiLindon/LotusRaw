use crate::ai::models::{DENOISE_OUTPUT, INVALID_OUTPUT, ModelSession};
use anyhow::{Result, ensure};
use image::{DynamicImage, Rgb32FImage};
use ndarray::Array4;
use ort::session::Session;
use ort::session::{OutputSelector, RunOptions};
use ort::value::Tensor;
use rayon::prelude::*;
use std::sync::Mutex;

#[derive(Clone, Copy)]
struct TileParams {
    cs: usize,
    margin: usize,
    overlap: usize,
    output: &'static str,
    /// The model expects sRGB-gamma input (trained on sRGB images): encode the linear tile before
    /// inference, with a little dither (see SRGB_DITHER), and decode the output back to linear.
    srgb: bool,
    /// Check every output tile against its input (see tile_fault) and redo or skip bad tiles.
    check: bool,
}

/// NAFNet blows up (outputs of +-hundreds, also in fp32 on the CPU) on smooth, nearly noise-free
/// areas, e.g. a dark sky: it was only trained on noisy photos. A fixed dither of this standard
/// deviation (sRGB units) keeps its input in the trained range; the model removes it again.
const SRGB_DITHER: f32 = 0.01;

const DENOISE_TILE: TileParams = TileParams {
    cs: 504,
    margin: 40,
    overlap: 56,
    output: DENOISE_OUTPUT,
    srgb: false,
    check: true,
};

/// NAFNet (SIDD, width 64): spatial size must be a multiple of 16, the ONNX model is fixed at 512.
pub const NAFNET_TILE_SIZE: usize = 512;

const NAFNET_TILE: TileParams = TileParams {
    cs: NAFNET_TILE_SIZE,
    margin: 40,
    overlap: 56,
    output: "output",
    srgb: true,
    check: true,
};

pub const UPSCALE_TILE_SIZE: usize = 544;

const UPSCALE_TILE: TileParams = TileParams {
    cs: UPSCALE_TILE_SIZE,
    margin: 16,
    overlap: 16,
    output: "output",
    srgb: false,
    check: false,
};

const SHAKE_REDUCTION_TILE: TileParams = TileParams {
    cs: 384,
    margin: 16,
    overlap: 32,
    output: "output",
    srgb: false,
    check: false,
};

#[inline]
fn mirror_coord(c: i32, size: i32) -> i32 {
    if c < 0 {
        (-c).min(size - 1)
    } else if c >= size {
        (2 * size - 1 - c).max(0)
    } else {
        c
    }
}

fn extract_tile_mirror(img: &Rgb32FImage, x0: i32, y0: i32, cs: usize) -> Array4<f32> {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let src = img.as_raw();
    let plane = cs * cs;
    let mut data = vec![0.0f32; 3 * plane];
    let (r, rest) = data.split_at_mut(plane);
    let (g, b) = rest.split_at_mut(plane);
    r.par_chunks_exact_mut(cs)
        .zip(g.par_chunks_exact_mut(cs))
        .zip(b.par_chunks_exact_mut(cs))
        .enumerate()
        .for_each(|(dy, ((r, g), b))| {
            let sy = mirror_coord(y0 + dy as i32, h) as usize;
            let row = &src[sy * w as usize * 3..(sy + 1) * w as usize * 3];
            for dx in 0..cs {
                let sx = mirror_coord(x0 + dx as i32, w) as usize * 3;
                r[dx] = row[sx];
                g[dx] = row[sx + 1];
                b[dx] = row[sx + 2];
            }
        });
    Array4::from_shape_vec((1, 3, cs, cs), data).expect("tile buffer matches its shape")
}

fn tile_origins(len: usize, params: TileParams) -> Vec<i32> {
    let valid = params.cs - 2 * params.margin;
    let step = (valid - params.overlap).max(1);
    let mut origins = Vec::new();
    let mut start = 0;
    loop {
        origins.push(start as i32 - params.margin as i32);
        if start + valid >= len {
            break;
        }
        start += step;
    }
    origins
}

fn tile_blend_weights(params: TileParams) -> Vec<f32> {
    let valid = params.cs - 2 * params.margin;
    let ramp = |d: usize| ((d as f32 + 0.5) / params.overlap.max(1) as f32).min(1.0);
    (0..valid)
        .map(|i| {
            let t = ramp(i).min(ramp(valid - 1 - i));
            t * t * (3.0 - 2.0 * t)
        })
        .collect()
}

/// sRGB transfer function, mirrored for negative values so that the noise around black in
/// scene-linear input isn't clipped (clipping it would lift the shadows and tint them).
fn srgb_encode(v: f32) -> f32 {
    let a = v.abs().min(1.0);
    let e = if a <= 0.003_130_8 {
        12.92 * a
    } else {
        1.055 * a.powf(1.0 / 2.4) - 0.055
    };
    e.copysign(v)
}

fn srgb_decode(v: f32) -> f32 {
    let a = v.abs().min(1.0);
    let l = if a <= 0.040_45 {
        a / 12.92
    } else {
        ((a + 0.055) / 1.055).powf(2.4)
    };
    l.copysign(v)
}

#[inline]
fn hash32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// Triangular noise in -1..1 (standard deviation 1/sqrt(6)), fixed per image position and channel
/// so overlapping tiles see the same input.
#[inline]
fn dither(x: i32, y: i32, c: usize) -> f32 {
    let h = hash32(
        (y as u32).wrapping_mul(0x9e37_79b9)
            ^ hash32((x as u32).wrapping_mul(3).wrapping_add(c as u32)),
    );
    ((h & 0xffff) as f32 + (h >> 16) as f32) / 65535.0 - 1.0
}

fn srgb_encode_dithered(tile: &mut Array4<f32>, x0: i32, y0: i32) {
    let cs = tile.dim().3;
    let amplitude = SRGB_DITHER * 6f32.sqrt();
    let data = tile.as_slice_mut().expect("tile buffer is contiguous");
    let plane = data.len() / 3;
    data.par_chunks_exact_mut(cs)
        .enumerate()
        .for_each(|(row, line)| {
            let (c, y) = (row * cs / plane, y0 + (row % (plane / cs)) as i32);
            for (dx, v) in line.iter_mut().enumerate() {
                *v = srgb_encode(*v) + amplitude * dither(x0 + dx as i32, y, c);
            }
        });
}

/// Mean of each channel over the part of the tile that is kept, clamped like the blended output.
fn kept_means(tile: &Array4<f32>, margin: usize) -> [f32; 3] {
    let (h, w) = (tile.dim().2, tile.dim().3);
    let n = ((h - 2 * margin) * (w - 2 * margin)) as f32;
    std::array::from_fn(|c| {
        let plane = tile.slice(ndarray::s![0, c, margin..h - margin, margin..w - margin]);
        plane.iter().map(|v| v.clamp(0.0, 1.0)).sum::<f32>() / n
    })
}

/// A denoised tile must keep the brightness and color of its input. Normal tiles stay within about
/// 0.005; broken ones (bad accelerator output, or the model blowing up) are off by 0.04 to 0.7.
fn tile_fault(input: [f32; 3], output: [f32; 3]) -> Option<f32> {
    let worst = (0..3)
        .map(|c| (output[c] - input[c]).abs() - (0.03 + 0.15 * input[c]))
        .fold(f32::MIN, f32::max);
    (worst > 0.0).then(|| {
        (0..3)
            .map(|c| (output[c] - input[c]).abs())
            .fold(0.0, f32::max)
    })
}

fn map_in_place(tile: &mut Array4<f32>, f: fn(f32) -> f32) {
    match tile.as_slice_mut() {
        Some(data) => data.par_iter_mut().for_each(|v| *v = f(*v)),
        None => tile.mapv_inplace(f),
    }
}

fn run_tiled(
    img: &Rgb32FImage,
    session: &Mutex<ModelSession>,
    params: TileParams,
    scale: u32,
    on_progress: &(dyn Fn(f32) -> bool + Sync),
) -> Result<Rgb32FImage> {
    let s = scale as usize;
    let (width, height) = (img.width() as usize, img.height() as usize);
    let (out_w, out_h) = (width * s, height * s);
    let valid = params.cs - 2 * params.margin;
    let weights = tile_blend_weights(TileParams {
        cs: params.cs * s,
        margin: params.margin * s,
        overlap: params.overlap * s,
        ..params
    });
    let xs = tile_origins(width, params);
    let ys = tile_origins(height, params);
    let total = xs.len() * ys.len();

    let mut accumulator = vec![0.0f32; out_w * out_h * 3];
    let mut weight_sum = vec![0.0f32; out_w * out_h];
    let origins: Vec<(i32, i32)> = ys
        .iter()
        .flat_map(|&y| xs.iter().map(move |&x| (y, x)))
        .collect();

    std::thread::scope(|scope| -> Result<()> {
        let (sender, receiver) = std::sync::mpsc::sync_channel::<Result<Array4<f32>>>(1);
        let origins_ref = &origins;
        scope.spawn(move || {
            let mut warned = false;
            let mut warn_once = |message: String| {
                if warned {
                    log::warn!("{}", message);
                } else {
                    warned = true;
                    crate::ai::models::accelerator_warning(message);
                }
            };
            for (i, &(y0, x0)) in origins_ref.iter().enumerate() {
                let tile = (|| -> Result<Array4<f32>> {
                    if !on_progress(i as f32 / total as f32) {
                        return Err(anyhow::anyhow!("Generation was cancelled"));
                    }
                    let source = extract_tile_mirror(img, x0, y0, params.cs);
                    let mut crop = source.clone();
                    if params.srgb {
                        srgb_encode_dithered(&mut crop, x0, y0);
                    }
                    let t_input = Tensor::from_array(crop)?;
                    let run_options = RunOptions::new()?
                        .with_outputs(OutputSelector::no_default().with(params.output));
                    let infer = |session: &mut Session| -> Result<Array4<f32>> {
                        let outputs =
                            session.run_with_options(ort::inputs![&t_input], &run_options)?;
                        let output = outputs[0].try_extract_array::<f32>()?;
                        ensure!(output.iter().all(|v| v.is_finite()), INVALID_OUTPUT);
                        let mut tile = output
                            .as_standard_layout()
                            .into_owned()
                            .into_dimensionality::<ndarray::Ix4>()
                            .map_err(|e| anyhow::anyhow!("Unexpected output shape: {}", e))?;
                        if params.srgb {
                            map_in_place(&mut tile, srgb_decode);
                        }
                        Ok(tile)
                    };
                    let mut session = session.lock().unwrap();
                    let accelerated = session.is_accelerated();
                    let tile = session.run(&infer)?;
                    if !params.check || scale != 1 {
                        return Ok(tile);
                    }
                    let expected = kept_means(&source, params.margin);
                    let Some(off) = tile_fault(expected, kept_means(&tile, params.margin)) else {
                        return Ok(tile);
                    };
                    let place = format!("tile {} at ({}, {})", i, x0, y0);
                    if accelerated {
                        let redone = session.run_on_cpu(&infer)?;
                        let off_cpu = tile_fault(expected, kept_means(&redone, params.margin));
                        if off_cpu.is_none() {
                            warn_once(format!(
                                "AI denoise: the accelerator returned a wrong result for {} (off by {:.3}), so it was redone on the CPU.",
                                place, off
                            ));
                            return Ok(redone);
                        }
                    }
                    warn_once(format!(
                        "AI denoise failed on {} (off by {:.3}); that part of the photo was left without AI denoise.",
                        place, off
                    ));
                    Ok(source)
                })();
                let failed = tile.is_err();
                if sender.send(tile).is_err() || failed {
                    break;
                }
            }
        });

        for (&(y0, x0), tile) in origins.iter().zip(receiver) {
            let tile = tile?;
            let (tile_h, tile_w) = (tile.dim().2, tile.dim().3);
            if tile_h < params.cs * s || tile_w < params.cs * s {
                return Err(anyhow::anyhow!(
                    "Unexpected output tile size {:?} for a {} px input",
                    tile.dim(),
                    params.cs
                ));
            }
            let data = tile
                .as_slice()
                .ok_or_else(|| anyhow::anyhow!("Output tile is not contiguous"))?;
            let plane = tile_h * tile_w;

            let (ox, oy, om) = (x0 * scale as i32, y0 * scale as i32, params.margin * s);
            let top = oy + om as i32;
            let first = top.max(0) as usize;
            let last = (top + (valid * s) as i32).clamp(0, out_h as i32) as usize;
            if first >= last {
                continue;
            }
            accumulator[first * out_w * 3..last * out_w * 3]
                .par_chunks_exact_mut(out_w * 3)
                .zip(weight_sum[first * out_w..last * out_w].par_chunks_exact_mut(out_w))
                .enumerate()
                .for_each(|(row, (acc, wsum))| {
                    let ty = (first + row) as i32 - top;
                    let ty = ty as usize;
                    let line = (om + ty) * tile_w + om;
                    for tx in 0..valid * s {
                        let gx = ox + (om + tx) as i32;
                        if gx < 0 || gx >= out_w as i32 {
                            continue;
                        }
                        let w = weights[ty] * weights[tx];
                        let gx = gx as usize;
                        for c in 0..3 {
                            let v = data[c * plane + line + tx].clamp(0.0, 1.0);
                            acc[gx * 3 + c] += v * w;
                        }
                        wsum[gx] += w;
                    }
                });
        }
        Ok(())
    })?;

    accumulator
        .par_chunks_exact_mut(3)
        .zip(weight_sum.par_iter())
        .for_each(|(px, &w)| {
            let inv = if w > 0.0 { 1.0 / w } else { 0.0 };
            for v in px {
                *v = (*v * inv).clamp(0.0, 1.0);
            }
        });
    Rgb32FImage::from_raw(out_w as u32, out_h as u32, accumulator)
        .ok_or_else(|| anyhow::anyhow!("Tiled output does not match its dimensions"))
}

pub fn run_ai_denoise(
    rgb_img: &Rgb32FImage,
    session: &Mutex<ModelSession>,
    nafnet: bool,
    on_progress: &(dyn Fn(f32) -> bool + Sync),
) -> Result<DynamicImage> {
    let params = if nafnet { NAFNET_TILE } else { DENOISE_TILE };
    let out = run_tiled(rgb_img, session, params, 1, on_progress)?;
    Ok(DynamicImage::ImageRgb32F(out))
}

pub fn run_ai_upscale(
    rgb_img: &Rgb32FImage,
    session: &Mutex<ModelSession>,
    scale: u32,
    on_progress: &(dyn Fn(f32) -> bool + Sync),
) -> Result<Rgb32FImage> {
    run_tiled(rgb_img, session, UPSCALE_TILE, scale, on_progress)
}

pub fn run_ai_shake_reduction(
    rgb_img: &Rgb32FImage,
    session: &Mutex<ModelSession>,
    on_progress: &(dyn Fn(f32) -> bool + Sync),
) -> Result<Rgb32FImage> {
    run_tiled(rgb_img, session, SHAKE_REDUCTION_TILE, 1, on_progress)
}
