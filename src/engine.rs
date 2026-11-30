use anyhow::{anyhow, Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::presets::Spec;

#[derive(Clone, Debug, Serialize)]
pub struct MediaInfo {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub codec: String,
    pub pix_fmt: String,
    pub color_transfer: String,
    pub bitrate_kbps: u64,
}

impl MediaInfo {
    pub fn is_hdr(&self) -> bool {
        self.color_transfer == "smpte2084" || self.color_transfer == "arib-std-b67"
    }
}

pub async fn probe(path: &Path) -> Result<MediaInfo> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(path)
        .output()
        .await
        .context("could not start ffprobe")?;
    if !out.status.success() {
        return Err(anyhow!("ffprobe failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let v: Value = serde_json::from_slice(&out.stdout).context("invalid ffprobe JSON")?;
    let streams = v["streams"].as_array().ok_or_else(|| anyhow!("no streams"))?;
    let vs = streams.iter().find(|s| s["codec_type"] == "video")
        .ok_or_else(|| anyhow!("no video stream"))?;

    let rate = vs["r_frame_rate"].as_str().unwrap_or("0/1");
    let mut parts = rate.split('/');
    let num = parts.next().unwrap_or("0").parse::<f64>().unwrap_or(0.0);
    let den = parts.next().unwrap_or("1").parse::<f64>().unwrap_or(1.0);
    let fps = if den > 0.0 { num / den } else { 0.0 };

    Ok(MediaInfo {
        duration: v["format"]["duration"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0.0),
        width: vs["width"].as_u64().unwrap_or(0) as u32,
        height: vs["height"].as_u64().unwrap_or(0) as u32,
        fps,
        codec: vs["codec_name"].as_str().unwrap_or("unknown").to_string(),
        pix_fmt: vs["pix_fmt"].as_str().unwrap_or("unknown").to_string(),
        color_transfer: vs["color_transfer"].as_str().unwrap_or("unknown").to_string(),
        bitrate_kbps: v["format"]["bit_rate"].as_str()
            .and_then(|s| s.parse::<u64>().ok()).unwrap_or(0) / 1000,
    })
}

pub fn look(s: &Spec) -> String {
    let near = |v: f64| (v - 1.0).abs() < 0.005;
    if near(s.sat) && near(s.con) && near(s.gam) { return String::new(); }
    format!(",eq=contrast={:.2}:saturation={:.2}:gamma={:.2}", s.con, s.sat, s.gam)
}

pub fn geometry(s: &Spec, pix: &str) -> String {
    let (w, h, f) = (s.width, s.height, s.fps);
    match s.fit.as_str() {
        "crop" => format!(
            "scale={w}:{h}:force_original_aspect_ratio=increase:flags=lanczos,crop={w}:{h},setsar=1,fps={f},format={pix}"),
        "blur" => format!(
            "split=2[rvbg][rvfg];\
[rvbg]scale={w}:{h}:force_original_aspect_ratio=increase:flags=bicubic,crop={w}:{h},boxblur=24:2,setsar=1[rvg];\
[rvfg]scale={w}:{h}:force_original_aspect_ratio=decrease:flags=lanczos,setsar=1[rvf];\
[rvg][rvf]overlay=(W-w)/2:(H-h)/2,fps={f},format={pix}"),
        _ => format!(
            "scale={w}:{h}:force_original_aspect_ratio=decrease:flags=lanczos,\
pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,fps={f},format={pix}"),
    }
}

pub fn tonemap_prefix() -> &'static str {
    "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,"
}

pub fn colors(s: &Spec, info: &MediaInfo) -> (&'static str, String, &'static str, &'static str, &'static str) {
    if s.hdr && info.is_hdr() {
        ("bt2020", info.color_transfer.clone(), "bt2020nc", "yuv420p10le", "main10")
    } else {
        ("bt709", "bt709".to_string(), "bt709", "yuv420p", "main")
    }
}

pub fn input_args(input: &Path, s: &Spec) -> Vec<String> {
    let mut a: Vec<String> = Vec::new();
    if s.trim_start > 0.0 {
        a.push("-ss".into());
        a.push(format!("{:.3}", s.trim_start));
    }
    if s.trim_dur > 0.0 {
        a.push("-t".into());
        a.push(format!("{:.3}", s.trim_dur));
    }
    a.push("-i".into());
    a.push(input.to_string_lossy().into_owned());
    a
}

pub fn audio_args(s: &Spec) -> Vec<String> {
    let mut a: Vec<String> = vec!["-c:a".into(), "aac".into(), "-b:a".into(), s.audio_bitrate.clone()];
    if s.loudnorm {
        a.extend(["-af".into(), "loudnorm=I=-14:TP=-1:LRA=11".into()]);
    }
    a.extend(["-ar".into(), "48000".into(), "-ac".into(), "2".into()]);
    a
}

pub fn tail_args(output: &Path) -> Vec<String> {
    vec![
        "-tag:v".into(), "hvc1".into(),
        "-movflags".into(), "+faststart".into(),
        "-progress".into(), "pipe:1".into(),
        "-nostats".into(),
        output.to_string_lossy().into_owned(),
    ]
}

pub fn build_cpu_args(input: &Path, output: &Path, s: &Spec, info: &MediaInfo, tonemap: bool, cool: bool) -> Vec<String> {
    let (prim, trc, matrix, pix, profile) = colors(s, info);
    let geo = geometry(s, pix);
    let lk = look(s);
    let vf = if tonemap {
        format!("{}{}{}", tonemap_prefix(), geo, lk)
    } else {
        format!("{}{}", geo, lk)
    };

    let mut x265 = format!("repeat-headers=1:colorprim={}:transfer={}:colormatrix={}", prim, trc, matrix);
    if s.hdr && info.is_hdr() { x265.push_str(":hdr-opt=1"); }
    if cool { x265.push_str(":pools=4"); }

    let mut a: Vec<String> = vec![
        "-hide_banner".into(), "-nostdin".into(), "-y".into(), "-v".into(), "error".into(),
    ];
    a.extend(input_args(input, s));
    a.extend(["-map".into(), "0:v:0".into(), "-map".into(), "0:a:0?".into()]);
    a.extend(["-c:v".into(), "libx265".into(), "-preset".into(), s.speed.clone()]);
    if cool { a.extend(["-threads".into(), "4".into()]); }
    a.extend([
        "-profile:v".into(), profile.into(), "-pix_fmt".into(), pix.into(),
        "-crf".into(), s.crf.to_string(),
        "-maxrate".into(), s.maxrate.clone(), "-bufsize".into(), s.bufsize.clone(),
        "-x265-params".into(), x265, "-vf".into(), vf,
        "-color_primaries".into(), prim.into(), "-color_trc".into(), trc,
        "-colorspace".into(), matrix.into(), "-color_range".into(), "tv".into(),
    ]);
    a.extend(audio_args(s));
    a.extend(tail_args(output));
    a
}

fn parse_hms(v: &str) -> Option<f64> {
    let mut it = v.trim().split(':');
    let h = it.next()?.parse::<f64>().ok()?;
    let m = it.next()?.parse::<f64>().ok()?;
    let s = it.next()?.parse::<f64>().ok()?;
    Some(h * 3600.0 + m * 60.0 + s)
}

pub async fn run_ffmpeg(
    args: &[String],
    duration: f64,
    progress: Arc<dyn Fn(f64) + Send + Sync>,
    register: Arc<dyn Fn(u32) + Send + Sync>,
    cancel: Arc<AtomicBool>,
) -> Result<()> {
    let mut child = Command::new("ffmpeg")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0)
        .spawn()
        .context("could not start ffmpeg")?;

    if let Some(pid) = child.id() { register(pid); }

    let stderr = child.stderr.take();
    let tail: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let tw = tail.clone();
    let drain = tokio::spawn(async move {
        if let Some(e) = stderr {
            let mut lines = BufReader::new(e).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let mut b = tw.lock().unwrap();
                b.push(l);
                if b.len() > 60 { b.remove(0); }
            }
        }
    });

    let stdout = child.stdout.take().ok_or_else(|| anyhow!("no ffmpeg stdout"))?;
    let mut lines = BufReader::new(stdout).lines();
    while let Some(line) = lines.next_line().await.context("reading ffmpeg progress")? {
        if cancel.load(Ordering::SeqCst) {
            let _ = child.start_kill();
            break;
        }
        if let Some(v) = line.strip_prefix("out_time=") {
            if let Some(sec) = parse_hms(v) {
                if duration > 0.0 {
                    progress(((sec / duration) * 100.0).clamp(0.0, 99.0));
                }
            }
        }
    }

    let status = child.wait().await.context("waiting for ffmpeg")?;
    let _ = drain.await;
    register(0);

    if cancel.load(Ordering::SeqCst) {
        return Err(anyhow!("cancelled"));
    }
    if !status.success() {
        let log = tail.lock().unwrap().join("\n");
        return Err(anyhow!("ffmpeg exited with {status}\n{log}"));
    }
    Ok(())
}

pub async fn process(
    input: &Path,
    output: &Path,
    s: &Spec,
    info: &MediaInfo,
    encoder: &str,
    progress: Arc<dyn Fn(f64) + Send + Sync>,
    register: Arc<dyn Fn(u32) + Send + Sync>,
    cancel: Arc<AtomicBool>,
) -> Result<()> {
    if let Some(p) = output.parent() { tokio::fs::create_dir_all(p).await.ok(); }
    let dur = s.effective_duration(info.duration);

    if encoder != "cpu" && encoder != "cpu_cool" {
        let args = crate::gpu::build_args(input, output, s, info, encoder);
        return run_ffmpeg(&args, dur, progress, register, cancel).await
            .map_err(|e| {
                if e.to_string().contains("cancelled") { e }
                else { anyhow!("{encoder} encode failed. No CPU fallback applied.\n{e:#}") }
            });
    }

    let cool = encoder == "cpu_cool";
    let mut owned = s.clone();
    if cool { owned.speed = "medium".to_string(); }
    let s = &owned;

    let tonemap = info.is_hdr() && !s.hdr;
    let args = build_cpu_args(input, output, s, info, tonemap, cool);
    match run_ffmpeg(&args, dur, progress.clone(), register.clone(), cancel.clone()).await {
        Ok(()) => Ok(()),
        Err(e) if tonemap && !e.to_string().contains("cancelled") => {
            tracing::warn!("tonemap unavailable ({e:#}); retrying without it");
            let plain = build_cpu_args(input, output, s, info, false, cool);
            run_ffmpeg(&plain, dur, progress, register, cancel).await
        }
        Err(e) => Err(e),
    }
}

pub async fn has_libvmaf() -> bool {
    Command::new("ffmpeg")
        .args(["-hide_banner", "-filters"])
        .output()
        .await
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("libvmaf"))
        .unwrap_or(false)
}

async fn run_capture(
    args: &[String],
    register: Arc<dyn Fn(u32) + Send + Sync>,
    cancel: Arc<AtomicBool>,
) -> Result<(bool, String)> {
    let mut child = Command::new("ffmpeg")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0)
        .spawn()
        .context("could not start ffmpeg")?;

    if let Some(pid) = child.id() { register(pid); }

    let buf: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let b1 = buf.clone();
    let op = child.stdout.take();
    let d1 = tokio::spawn(async move {
        if let Some(p) = op {
            let mut lines = BufReader::new(p).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let mut g = b1.lock().unwrap();
                g.push(l);
                if g.len() > 4000 { g.remove(0); }
            }
        }
    });
    let b2 = buf.clone();
    let ep = child.stderr.take();
    let d2 = tokio::spawn(async move {
        if let Some(p) = ep {
            let mut lines = BufReader::new(p).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let mut g = b2.lock().unwrap();
                g.push(l);
                if g.len() > 4000 { g.remove(0); }
            }
        }
    });

    let status = loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = child.start_kill();
            let _ = child.wait().await;
            register(0);
            let _ = d1.await;
            let _ = d2.await;
            return Err(anyhow!("cancelled"));
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => tokio::time::sleep(std::time::Duration::from_millis(120)).await,
            Err(e) => {
                register(0);
                let _ = d1.await;
                let _ = d2.await;
                return Err(anyhow!("could not wait on ffmpeg: {e}"));
            }
        }
    };

    let _ = d1.await;
    let _ = d2.await;
    register(0);
    let text = buf.lock().unwrap().join("\n");
    Ok((status.success(), text))
}

pub async fn measure(
    source: &Path,
    output: &Path,
    s: &Spec,
    metric: &str,
    tmp: &Path,
    register: Arc<dyn Fn(u32) + Send + Sync>,
    cancel: Arc<AtomicBool>,
) -> Result<(String, f64)> {
    tokio::fs::create_dir_all(tmp).await.ok();
    let (w, h, f) = (s.width, s.height, s.fps);
    let pre = format!(
        "[0:v]scale={w}:{h}:force_original_aspect_ratio=decrease:flags=bicubic,\
pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,fps={f},format=yuv420p[ref];\
[1:v]scale={w}:{h},setsar=1,fps={f},format=yuv420p[dist];"
    );

    let mut a: Vec<String> = vec!["-hide_banner".into(), "-nostdin".into(), "-y".into(), "-v".into(), "info".into()];
    a.extend(input_args(source, s));
    a.extend(["-i".into(), output.to_string_lossy().into_owned()]);

    let score = if metric == "vmaf" {
        let json = tmp.join("vmaf.json");
        a.extend(["-lavfi".into(),
            format!("{pre}[ref][dist]libvmaf=log_fmt=json:log_path={}:n_threads=4", json.to_string_lossy())]);
        a.extend(["-f".into(), "null".into(), "-".into()]);
        let (ok, text) = run_capture(&a, register.clone(), cancel.clone()).await?;
        if !ok {
            return Err(anyhow!("libvmaf failed: {}", text.trim()));
        }
        let raw = tokio::fs::read_to_string(&json).await.context("no vmaf log produced")?;
        let v: Value = serde_json::from_str(&raw).context("bad vmaf json")?;
        let pooled = &v["pooled_metrics"]["vmaf"];
        let mean = pooled["mean"].as_f64()
            .or_else(|| pooled["harmonic_mean"].as_f64())
            .ok_or_else(|| anyhow!("vmaf mean missing"))?;
        let _ = tokio::fs::remove_file(&json).await;
        ("VMAF".to_string(), mean)
    } else {
        a.extend(["-lavfi".into(), format!("{pre}[ref][dist]ssim")]);
        a.extend(["-f".into(), "null".into(), "-".into()]);
        let (ok, text) = run_capture(&a, register.clone(), cancel.clone()).await?;
        if !ok {
            return Err(anyhow!("ssim failed: {}", text.trim()));
        }
        let idx = text.rfind("All:").ok_or_else(|| anyhow!("no SSIM result: {}", text.trim()))?;
        let rest = &text[idx + 4..];
        let tok: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        let v: f64 = tok.parse().context("could not parse SSIM value")?;
        ("SSIM".to_string(), v)
    };
    Ok(score)
}

pub async fn detect_dovi(input: &Path, tmp: &Path) -> Result<Option<u64>> {
    let es = tmp.join("source.hevc");
    let rpu = tmp.join("source.rpu.bin");
    let ok = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-y", "-v", "error", "-i"])
        .arg(input)
        .args(["-map", "0:v:0", "-c:v", "copy", "-bsf:v", "hevc_mp4toannexb", "-f", "hevc"])
        .arg(&es).status().await.context("could not start ffmpeg for RPU")?;
    if !ok.success() { return Ok(None); }

    let res = Command::new("dovi_tool").arg("extract-rpu").arg(&es).arg("-o").arg(&rpu).output().await;
    let _ = tokio::fs::remove_file(&es).await;
    let size = match res {
        Ok(o) if o.status.success() => tokio::fs::metadata(&rpu).await.map(|m| m.len()).unwrap_or(0),
        _ => 0,
    };
    let _ = tokio::fs::remove_file(&rpu).await;
    Ok(if size > 0 { Some(size) } else { None })
}
