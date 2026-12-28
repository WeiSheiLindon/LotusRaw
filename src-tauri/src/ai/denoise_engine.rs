//! Chooses what AI denoise runs on. On Android that is the NPU, or the GPU if the NPU can't be used,
//! and never the CPU, which takes minutes per photo. If neither works, denoise fails visibly.

use crate::ai::mnn;
use crate::ai::models::warn_about_accelerator;
use crate::ai::npu_libraries;
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// An engine that failed is left alone for this long, unless the user asks to try it again.
const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DenoiseDevice {
    Cpu,
    Npu,
    Gpu,
}

impl DenoiseDevice {
    pub fn to_byte(self) -> u8 {
        self as u8
    }

    pub fn from_byte(byte: u8) -> Option<Self> {
        [Self::Cpu, Self::Npu, Self::Gpu]
            .into_iter()
            .find(|device| device.to_byte() == byte)
    }
}

struct Failure {
    device: DenoiseDevice,
    reason: String,
    at: Instant,
}

static FAILURES: Mutex<Vec<Failure>> = Mutex::new(Vec::new());

fn failures() -> MutexGuard<'static, Vec<Failure>> {
    let mut failures = FAILURES.lock().unwrap_or_else(|e| e.into_inner());
    failures.retain(|failure| failure.at.elapsed() < RETRY_AFTER);
    failures
}

fn failure(device: DenoiseDevice) -> Option<String> {
    failures()
        .iter()
        .find(|failure| failure.device == device)
        .map(|failure| failure.reason.clone())
}

fn npu_problem() -> Option<String> {
    npu_libraries::unavailable_reason().or_else(|| failure(DenoiseDevice::Npu))
}

fn gpu_problem() -> Option<String> {
    if !mnn::has_model() {
        return Some("this build doesn't contain its model".to_string());
    }
    mnn::gpu_unavailable_reason().or_else(|| failure(DenoiseDevice::Gpu))
}

/// What the next AI denoise runs on, or why it can't run. Outside Android, ONNX Runtime decides
/// between the GPU and the CPU itself, which counts as `Cpu` here.
pub fn choose() -> Result<DenoiseDevice, String> {
    if !cfg!(target_os = "android") {
        return Ok(DenoiseDevice::Cpu);
    }
    let Some(npu) = npu_problem() else {
        return Ok(DenoiseDevice::Npu);
    };
    let Some(gpu) = gpu_problem() else {
        return Ok(DenoiseDevice::Gpu);
    };
    Err(format!("NPU: {}. GPU: {}.", npu, gpu))
}

/// Notes that an engine failed. Returns whether it is worth asking `choose` again.
pub fn mark_failed(device: DenoiseDevice, reason: &str) -> bool {
    if !cfg!(target_os = "android") {
        return false;
    }
    log::error!("AI denoise failed on {:?}: {}", device, reason);
    {
        let mut failures = failures();
        failures.retain(|failure| failure.device != device);
        failures.push(Failure {
            device,
            reason: reason.to_string(),
            at: Instant::now(),
        });
    }
    if device == DenoiseDevice::Npu && choose() == Ok(DenoiseDevice::Gpu) {
        warn_about_accelerator(format!(
            "The NPU couldn't run AI denoise, so the GPU does it: {}",
            reason
        ));
    }
    true
}

/// Lets every engine be tried again without restarting the app.
pub fn retry() {
    FAILURES.lock().unwrap_or_else(|e| e.into_inner()).clear();
    mnn::forget_failure();
    npu_libraries::forget_failure();
}
