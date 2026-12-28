use crate::ai::mnn;
use crate::ai::models::{DenoiseSession, INVALID_OUTPUT, ModelSession};
use anyhow::{Result, ensure};
use image::Rgb32FImage;
use ort::session::{OutputSelector, RunOptions};
use ort::value::Tensor;
use rayon::prelude::*;
use std::sync::Mutex;

#[derive(Clone, Copy)]
struct TileParams {
    width: usize,
    height: usize,
    margin: usize,
    overlap: usize,
    output: &'static str,
    max: f32,
}

/// RawNIND: takes and returns linear Rec.2020 (the working space). The ONNX model is fixed at 512; MNN
/// chooses the tile size.
/// Highlights go above 1.0 there, and the model handles them, so its output has no upper limit.
const RAWNIND_TILE: TileParams = TileParams {
    width: 512,
    height: 512,
    margin: mnn::MARGIN,
    overlap: mnn::OVERLAP,
    output: "output",
    max: f32::INFINITY,
};

pub const UPSCALE_TILE_SIZE: usize = 544;

const UPSCALE_TILE: TileParams = TileParams {
    width: UPSCALE_TILE_SIZE,
    height: UPSCALE_TILE_SIZE,
    margin: 16,
    overlap: 16,
    output: "output",
    max: 1.0,
};

const SHAKE_REDUCTION_TILE: TileParams = TileParams {
    width: 384,
    height: 384,
    margin: 16,
    overlap: 32,
    output: "output",
    max: 1.0,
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

fn extract_tile_mirror(img: &Rgb32FImage, x0: i32, y0: i32, params: TileParams) -> Vec<f32> {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let src = img.as_raw();
    let plane = params.width * params.height;
    let mut data = vec![0.0f32; 3 * plane];
    let (r, rest) = data.split_at_mut(plane);
    let (g, b) = rest.split_at_mut(plane);
    r.par_chunks_exact_mut(params.width)
        .zip(g.par_chunks_exact_mut(params.width))
        .zip(b.par_chunks_exact_mut(params.width))
        .enumerate()
        .for_each(|(dy, ((r, g), b))| {
            let sy = mirror_coord(y0 + dy as i32, h) as usize;
            let row = &src[sy * w as usize * 3..(sy + 1) * w as usize * 3];
            for dx in 0..params.width {
                let sx = mirror_coord(x0 + dx as i32, w) as usize * 3;
                r[dx] = row[sx];
                g[dx] = row[sx + 1];
                b[dx] = row[sx + 2];
            }
        });
    data
}

fn tile_origins(len: usize, side: usize, params: TileParams) -> Vec<i32> {
    let valid = side - 2 * params.margin;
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

/// Where one tile lands on an axis of the output, and how much each of its pixels counts there.
struct Span {
    /// First output pixel, and the tile pixel that goes there.
    start: usize,
    offset: usize,
    weights: Vec<f32>,
}

/// The tiles form a grid, so their blend weights can be normalized for each axis separately.
fn blend_spans(
    origins: &[i32],
    side: usize,
    len: usize,
    params: TileParams,
    s: usize,
) -> Vec<Span> {
    let (margin, overlap) = (params.margin * s, params.overlap * s);
    let valid = side * s - 2 * margin;
    let ramp = |d: usize| ((d as f32 + 0.5) / overlap.max(1) as f32).min(1.0);
    let mut total = vec![0.0f32; len];
    let mut spans: Vec<Span> = origins
        .iter()
        .map(|&origin| {
            // The first tile starts at the edge of the image, the last one can reach over it.
            let start = (origin + params.margin as i32) as usize * s;
            let weights: Vec<f32> = (0..valid.min(len - start))
                .map(|i| {
                    let t = ramp(i).min(ramp(valid - 1 - i));
                    t * t * (3.0 - 2.0 * t)
                })
                .collect();
            for (sum, w) in total[start..].iter_mut().zip(&weights) {
                *sum += w;
            }
            Span {
                start,
                offset: margin,
                weights,
            }
        })
        .collect();
    for span in &mut spans {
        for (w, sum) in span.weights.iter_mut().zip(&total[span.start..]) {
            *w /= sum;
        }
    }
    spans
}

fn run_onnx(
    session: &Mutex<ModelSession>,
    crop: Vec<f32>,
    params: TileParams,
    scale: usize,
) -> Result<Vec<f32>> {
    let t_input = Tensor::from_array(([1, 3, params.height, params.width], crop))?;
    let run_options =
        RunOptions::new()?.with_outputs(OutputSelector::no_default().with(params.output));
    session.lock().unwrap().run(|session| {
        let outputs = session.run_with_options(ort::inputs![&t_input], &run_options)?;
        let (shape, data) = outputs[0].try_extract_tensor::<f32>()?;
        ensure!(
            shape[..] == [1, 3, params.height * scale, params.width * scale].map(|n| n as i64),
            "Unexpected output shape {:?} for a {}x{} px input",
            shape,
            params.width,
            params.height
        );
        ensure!(data.iter().all(|v| v.is_finite()), INVALID_OUTPUT);
        Ok(data.to_vec())
    })
}

/// One tile through RawNIND's ONNX model, to check the engine.
pub fn run_rawnind_tile(session: &Mutex<ModelSession>, tile: Vec<f32>) -> Result<Vec<f32>> {
    run_onnx(session, tile, RAWNIND_TILE, 1)
}

/// Runs `infer` on overlapping tiles and blends the results. `infer` takes and returns planar RGB.
fn run_tiled(
    img: &Rgb32FImage,
    mut infer: impl FnMut(Vec<f32>) -> Result<Vec<f32>> + Send,
    params: TileParams,
    scale: u32,
    on_progress: &(dyn Fn(f32) -> bool + Sync),
) -> Result<Rgb32FImage> {
    let s = scale as usize;
    let (width, height) = (img.width() as usize, img.height() as usize);
    let (out_w, out_h) = (width * s, height * s);
    let xs = tile_origins(width, params.width, params);
    let ys = tile_origins(height, params.height, params);
    let columns = blend_spans(&xs, params.width, out_w, params, s);
    let rows = blend_spans(&ys, params.height, out_h, params, s);
    let total = xs.len() * ys.len();
    let (tile_w, plane) = (params.width * s, params.width * params.height * s * s);

    let mut accumulator = vec![0.0f32; out_w * out_h * 3];
    std::thread::scope(|scope| -> Result<()> {
        let (sender, receiver) = std::sync::mpsc::sync_channel::<Result<Vec<f32>>>(1);
        let origins = ys.iter().flat_map(|&y| xs.iter().map(move |&x| (y, x)));
        scope.spawn(move || {
            for (i, (y0, x0)) in origins.enumerate() {
                let tile = if on_progress(i as f32 / total as f32) {
                    infer(extract_tile_mirror(img, x0, y0, params))
                } else {
                    Err(anyhow::anyhow!(GENERATION_CANCELLED))
                };
                let failed = tile.is_err();
                if sender.send(tile).is_err() || failed {
                    break;
                }
            }
        });

        let spans = rows
            .iter()
            .flat_map(|row| columns.iter().map(move |column| (row, column)));
        for ((row, column), tile) in spans.zip(receiver) {
            let tile = tile?;
            accumulator[row.start * out_w * 3..(row.start + row.weights.len()) * out_w * 3]
                .par_chunks_exact_mut(out_w * 3)
                .zip(&row.weights)
                .enumerate()
                .for_each(|(y, (acc, &wy))| {
                    let line = (row.offset + y) * tile_w + column.offset;
                    let [r, g, b] = [0, plane, 2 * plane]
                        .map(|c| &tile[c + line..c + line + column.weights.len()]);
                    let acc = acc[column.start * 3..].as_chunks_mut::<3>().0;
                    for ((((px, &wx), &r), &g), &b) in
                        acc.iter_mut().zip(&column.weights).zip(r).zip(g).zip(b)
                    {
                        let w = wx * wy;
                        px[0] += r.clamp(0.0, params.max) * w;
                        px[1] += g.clamp(0.0, params.max) * w;
                        px[2] += b.clamp(0.0, params.max) * w;
                    }
                });
        }
        Ok(())
    })?;
    if params.max.is_finite() {
        accumulator
            .par_iter_mut()
            .for_each(|v| *v = v.min(params.max));
    }
    Rgb32FImage::from_raw(out_w as u32, out_h as u32, accumulator)
        .ok_or_else(|| anyhow::anyhow!("Tiled output does not match its dimensions"))
}

pub const GENERATION_CANCELLED: &str = "Generation was cancelled";

pub fn run_ai_denoise(
    rgb_img: &Rgb32FImage,
    session: &DenoiseSession,
    on_progress: &(dyn Fn(f32) -> bool + Sync),
) -> Result<Rgb32FImage> {
    match session {
        DenoiseSession::Onnx(session) => {
            let infer = |crop| run_onnx(session, crop, RAWNIND_TILE, 1);
            run_tiled(rgb_img, infer, RAWNIND_TILE, 1, on_progress)
        }
        DenoiseSession::Mnn(session) => {
            // Locked for the whole photo, because the session is set up for its tile size.
            let mut session = session.lock().unwrap_or_else(|e| e.into_inner());
            let session = &mut *session;
            // The photo may have been left while another one was denoised.
            ensure!(on_progress(0.0), GENERATION_CANCELLED);
            let (width, height) =
                session.prepare(rgb_img.width() as usize, rgb_img.height() as usize)?;
            let params = TileParams {
                width,
                height,
                ..RAWNIND_TILE
            };
            let infer = |crop: Vec<f32>| session.run(&crop);
            let result = run_tiled(rgb_img, infer, params, 1, on_progress);
            session.finish();
            result
        }
    }
}

pub fn run_ai_upscale(
    rgb_img: &Rgb32FImage,
    session: &Mutex<ModelSession>,
    scale: u32,
    on_progress: &(dyn Fn(f32) -> bool + Sync),
) -> Result<Rgb32FImage> {
    run_tiled(
        rgb_img,
        |crop| run_onnx(session, crop, UPSCALE_TILE, scale as usize),
        UPSCALE_TILE,
        scale,
        on_progress,
    )
}

pub fn run_ai_shake_reduction(
    rgb_img: &Rgb32FImage,
    session: &Mutex<ModelSession>,
    on_progress: &(dyn Fn(f32) -> bool + Sync),
) -> Result<Rgb32FImage> {
    run_tiled(
        rgb_img,
        |crop| run_onnx(session, crop, SHAKE_REDUCTION_TILE, 1),
        SHAKE_REDUCTION_TILE,
        1,
        on_progress,
    )
}
