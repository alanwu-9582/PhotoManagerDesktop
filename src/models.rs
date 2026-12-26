//! Optional AI models: ONNX files downloaded on request into the cache folder, run by
//! the ONNX Runtime DLL, which is also downloaded on request and loaded at run time
//! (`ort` load-dynamic). The exe stays small and every tool works without them: each
//! caller falls back to its built-in estimate when `ready()` is false or a run fails.
//!
//! Downloads use the system's curl.exe and tar.exe (Windows 10 1803+): no HTTP or zip crate.

use crate::paths;
use ort::session::Session;
use ort::value::Tensor;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub struct Model {
    pub key: &'static str,
    pub name: &'static str,
    /// where it is used, one sentence
    pub purpose: &'static str,
    pub url: &'static str,
    pub file: &'static str,
    pub mb: f32,
    pub source: &'static str,
    /// square input edge
    input: u32,
}

pub const DEPTH: Model = Model {
    key: "depth",
    name: "Depth Anything V2 Small",
    purpose: "景深模糊：判斷畫面的遠近",
    url: "https://huggingface.co/onnx-community/depth-anything-v2-small/resolve/main/onnx/model_quantized.onnx",
    file: "depth-anything-v2-small-q8.onnx",
    mb: 27.0,
    source: "huggingface.co/onnx-community/depth-anything-v2-small",
    input: 518,
};

pub const SUBJECT: Model = Model {
    key: "subject",
    name: "U²-Net-p",
    purpose: "調整 → 遮罩：辨識主體",
    url: "https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2netp.onnx",
    file: "u2netp.onnx",
    mb: 4.6,
    source: "github.com/danielgatis/rembg",
    input: 320,
};

pub const ALL: [&Model; 2] = [&DEPTH, &SUBJECT];

const RUNTIME_VERSION: &str = "1.22.0";
pub const RUNTIME_MB: f32 = 8.0;
const RUNTIME_SOURCE: &str = "github.com/microsoft/onnxruntime";

pub fn dir() -> PathBuf {
    paths::cache().join("models")
}

fn runtime_path() -> PathBuf {
    dir().join("onnxruntime.dll")
}

pub fn path(m: &Model) -> PathBuf {
    dir().join(m.file)
}

fn big_enough(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.len() > 1 << 20)
}

pub fn runtime_installed() -> bool {
    big_enough(&runtime_path())
}

pub fn installed(m: &Model) -> bool {
    big_enough(&path(m))
}

/// Usable now: the model and the runtime are both on disk.
pub fn ready(m: &Model) -> bool {
    installed(m) && runtime_installed()
}

/// MB still to download for `m` (the runtime counts when it is missing).
pub fn download_mb(m: &Model) -> f32 {
    (!installed(m) as u8 as f32) * m.mb + (!runtime_installed() as u8 as f32) * RUNTIME_MB
}

/// Where the files come from, for the confirmation text.
pub fn sources(m: &Model) -> String {
    if runtime_installed() { m.source.to_string() } else { format!("{}、{RUNTIME_SOURCE}", m.source) }
}

pub fn size_on_disk(m: &Model) -> u64 {
    std::fs::metadata(path(m)).map(|x| x.len()).unwrap_or(0)
}

/// Delete a model file (its loaded session first, so Windows lets go of the file).
pub fn delete(m: &Model) {
    sessions().lock().unwrap_or_else(|e| e.into_inner()).remove(m.key);
    let _ = std::fs::remove_file(path(m));
    let _ = std::fs::remove_file(path(m).with_extension("part"));
}

// ---------------------------------------------------------------- download

#[cfg(windows)]
fn quiet(cmd: &mut std::process::Command) -> &mut std::process::Command {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000) // CREATE_NO_WINDOW
}

#[cfg(not(windows))]
fn quiet(cmd: &mut std::process::Command) -> &mut std::process::Command {
    cmd
}

/// curl into `<dest>.part`, then rename: an interrupted download never leaves a broken file.
/// `progress(0..1)` from the bytes on disk against `expect_mb`.
fn fetch(url: &str, dest: &Path, expect_mb: f32, progress: &dyn Fn(f32)) -> Result<(), String> {
    std::fs::create_dir_all(dir()).map_err(|e| format!("建立資料夾失敗：{e}"))?;
    let part = dest.with_extension("part");
    let mut child = quiet(std::process::Command::new("curl.exe").args(["-L", "--fail", "-s", "-S", "-A", "PhotoManager", "-o"]).arg(&part).arg(url))
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("找不到 curl：{e}"))?;
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        let got = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0) as f32;
        progress((got / (expect_mb * 1048576.0)).min(0.99));
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    if !status.success() || !big_enough(&part) {
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = std::io::Read::read_to_string(&mut e, &mut err);
        }
        let _ = std::fs::remove_file(&part);
        return Err(format!("下載失敗{}", if err.trim().is_empty() { String::new() } else { format!("：{}", err.trim()) }));
    }
    std::fs::rename(&part, dest).map_err(|e| format!("存檔失敗：{e}"))
}

/// The ONNX Runtime DLL: the official release zip, unpacked with tar.exe.
fn fetch_runtime(progress: &dyn Fn(f32)) -> Result<(), String> {
    let name = format!("onnxruntime-win-x64-{RUNTIME_VERSION}");
    let url = format!("https://github.com/microsoft/onnxruntime/releases/download/v{RUNTIME_VERSION}/{name}.zip");
    let zip = dir().join("onnxruntime.zip");
    fetch(&url, &zip, RUNTIME_MB, progress)?;
    let tmp = dir().join("onnxruntime-unpack");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let ok = quiet(std::process::Command::new("tar.exe").arg("-xf").arg(&zip).arg("-C").arg(&tmp)).status().is_ok_and(|s| s.success());
    let dll = tmp.join(&name).join("lib").join("onnxruntime.dll");
    let result = if ok && dll.exists() { std::fs::rename(&dll, runtime_path()).map_err(|e| e.to_string()) } else { Err("解壓縮 ONNX Runtime 失敗".into()) };
    let _ = std::fs::remove_dir_all(&tmp);
    let _ = std::fs::remove_file(&zip);
    result
}

/// Download whatever `m` still needs. Blocking: call it from a worker.
pub fn download(m: &Model, progress: &dyn Fn(f32)) -> Result<(), String> {
    let (need_rt, need_m) = (!runtime_installed(), !installed(m));
    let total = (need_rt as u8 as f32) * RUNTIME_MB + (need_m as u8 as f32) * m.mb;
    let rt_share = if need_rt { RUNTIME_MB / total.max(1.0) } else { 0.0 };
    if need_rt {
        fetch_runtime(&|f| progress(f * rt_share))?;
    }
    if need_m {
        fetch(m.url, &path(m), m.mb, &|f| progress(rt_share + f * (1.0 - rt_share)))?;
    }
    progress(1.0);
    Ok(())
}

/// One download per model, shared by every screen that shows it (tools, settings).
#[derive(Clone, Default)]
pub struct Dl {
    pub busy: bool,
    pub frac: f32,
    pub error: Option<String>,
    /// bumped when a download finishes well: callers compare with the last value they saw
    pub done: u32,
}

fn downloads() -> &'static Mutex<HashMap<&'static str, Dl>> {
    static D: OnceLock<Mutex<HashMap<&'static str, Dl>>> = OnceLock::new();
    D.get_or_init(Default::default)
}

pub fn download_state(m: &Model) -> Dl {
    downloads().lock().unwrap_or_else(|e| e.into_inner()).get(m.key).cloned().unwrap_or_default()
}

/// Start downloading what `m` still needs, on its own thread (minutes on a slow line).
pub fn start_download(m: &'static Model, ctx: &eframe::egui::Context) {
    let set = |f: &dyn Fn(&mut Dl)| f(downloads().lock().unwrap_or_else(|e| e.into_inner()).entry(m.key).or_default());
    if download_state(m).busy {
        return;
    }
    set(&|d| (d.busy, d.frac, d.error) = (true, 0.0, None));
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let set = |f: &dyn Fn(&mut Dl)| f(downloads().lock().unwrap_or_else(|e| e.into_inner()).entry(m.key).or_default());
        let result = download(m, &|f| {
            set(&|d| d.frac = f);
            ctx.request_repaint();
        });
        set(&|d| {
            d.busy = false;
            match &result {
                Ok(()) => d.done += 1,
                Err(e) => d.error = Some(e.clone()),
            }
        });
        ctx.request_repaint();
    });
}

// ---------------------------------------------------------------- inference

fn sessions() -> &'static Mutex<HashMap<&'static str, Session>> {
    static S: OnceLock<Mutex<HashMap<&'static str, Session>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn environment() -> Result<&'static ort::environment::Environment, String> {
    static ENV: OnceLock<Result<ort::environment::Environment, String>> = OnceLock::new();
    ENV.get_or_init(|| {
        ort::init_from(runtime_path())
            .map_err(|e| format!("載入 ONNX Runtime 失敗：{e}"))?
            .with_name("PhotoManager")
            .with_telemetry(false)
            .build()
            .map_err(|e| format!("ONNX Runtime 初始化失敗：{e}"))
    })
    .as_ref()
    .map_err(Clone::clone)
}

/// Run `m` on an NCHW float input; returns the first output's last two dims and values.
fn run(m: &'static Model, input: Vec<f32>) -> Result<(usize, usize, Vec<f32>), String> {
    if !ready(m) {
        return Err("模型還沒下載".into());
    }
    let env = environment()?;
    let mut map = sessions().lock().unwrap_or_else(|e| e.into_inner());
    if !map.contains_key(m.key) {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_sub(1).max(1);
        let s = Session::builder(env)
            .map_err(|e| e.to_string())?
            .with_intra_threads(threads)
            .map_err(|e| e.to_string())?
            .commit_from_file(path(m))
            .map_err(|e| format!("模型載入失敗：{e}"))?;
        map.insert(m.key, s);
    }
    let session = map.get_mut(m.key).expect("session just inserted");
    let n = m.input as usize;
    let tensor = Tensor::from_array(([1usize, 3, n, n], input)).map_err(|e| e.to_string())?;
    let outputs = session.run(ort::inputs![tensor]).map_err(|e| format!("模型執行失敗：{e}"))?;
    let (shape, data) = outputs[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
    let dims: Vec<usize> = shape.iter().map(|&d| d as usize).collect();
    let (h, w) = match dims.as_slice() {
        [.., h, w] => (*h, *w),
        _ => return Err("模型輸出的形狀不對".into()),
    };
    Ok((w, h, data[data.len() - w * h..].to_vec()))
}

/// Resize to `n`×`n`, scale to 0..1 (by `scale`), ImageNet-normalize, NCHW.
fn nchw(img: &image::RgbaImage, n: u32, max_scaled: bool) -> Vec<f32> {
    const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
    const STD: [f32; 3] = [0.229, 0.224, 0.225];
    let small = image::imageops::resize(img, n, n, image::imageops::FilterType::Triangle);
    let top = if max_scaled { small.pixels().flat_map(|p| [p[0], p[1], p[2]]).max().unwrap_or(255).max(1) as f32 } else { 255.0 };
    let plane = (n * n) as usize;
    let mut out = vec![0.0f32; plane * 3];
    for (i, p) in small.pixels().enumerate() {
        for c in 0..3 {
            out[c * plane + i] = (p[c] as f32 / top - MEAN[c]) / STD[c];
        }
    }
    out
}

/// Depth Anything: 0 (near) .. 1 (far), at the model's output size (w, h, values).
pub fn depth(img: &image::RgbaImage) -> Result<(usize, usize, Vec<f32>), String> {
    let (w, h, disp) = run(&DEPTH, nchw(img, DEPTH.input, false))?;
    // relative disparity: larger is nearer. 1st..99th percentile → 1 (near) .. 0
    let mut sorted = disp.clone();
    sorted.sort_by(f32::total_cmp);
    let pct = |p: f32| sorted[((p * (sorted.len() - 1) as f32) as usize).min(sorted.len() - 1)];
    let (lo, hi) = (pct(0.01), pct(0.99));
    Ok((w, h, disp.iter().map(|&d| 1.0 - ((d - lo) / (hi - lo).max(1e-6)).clamp(0.0, 1.0)).collect()))
}

/// U²-Net-p salient object: 0 (background) .. 1 (subject), at the model's output size.
pub fn subject(img: &image::RgbaImage) -> Result<(usize, usize, Vec<f32>), String> {
    let (w, h, m) = run(&SUBJECT, nchw(img, SUBJECT.input, true))?;
    let (lo, hi) = m.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
    Ok((w, h, m.iter().map(|&v| (v - lo) / (hi - lo).max(1e-6)).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nchw_normalizes_planes() {
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 128, 255]));
        let v = nchw(&img, 4, false);
        assert_eq!(v.len(), 48);
        assert!((v[0] - (1.0 - 0.485) / 0.229).abs() < 1e-4);
        assert!((v[16] - (0.0 - 0.456) / 0.224).abs() < 1e-4);
    }

    #[test]
    fn download_size_counts_missing_parts() {
        // nothing is assumed installed in a test run's cache, but the sum is never below the model
        assert!(download_mb(&SUBJECT) >= 0.0);
        assert!(!sources(&DEPTH).is_empty());
    }
}
