use anyhow::{anyhow, Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::presets::Preset;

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
        return Err(anyhow!(
            "ffprobe failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }

    let v: Value = serde_json::from_slice(&out.stdout).context("invalid ffprobe JSON")?;
    let streams = v["streams"].as_array().ok_or_else(|| anyhow!("no streams found"))?;
    let vs = streams
        .iter()
        .find(|s| s["codec_type"] == "video")
        .ok_or_else(|| anyhow!("no video stream found"))?;

    let rate = vs["r_frame_rate"].as_str().unwrap_or("0/1");
    let mut parts = rate.split('/');
    let num = parts.next().unwrap_or("0").parse::<f64>().unwrap_or(0.0);
    let den = parts.next().unwrap_or("1").parse::<f64>().unwrap_or(1.0);
    let fps = if den > 0.0 { num / den } else { 0.0 };

    let duration = v["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let bitrate = v["format"]["bit_rate"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);

    Ok(MediaInfo {
        duration,
        width: vs["width"].as_u64().unwrap_or(0) as u32,
        height: vs["height"].as_u64().unwrap_or(0) as u32,
        fps,
        codec: vs["codec_name"].as_str().unwrap_or("unknown").to_string(),
        pix_fmt: vs["pix_fmt"].as_str().unwrap_or("unknown").to_string(),
        color_transfer: vs["color_transfer"].as_str().unwrap_or("unknown").to_string(),
        bitrate_kbps: bitrate / 1000,
    })
}

fn build_cpu_args(
    input: &Path,
    output: &Path,
    p: &Preset,
    info: &MediaInfo,
    tonemap: bool,
    cool: bool,
) -> Vec<String> {
    let hdr = p.hdr && info.is_hdr();
    let (prim, trc, matrix, pix, profile) = if hdr {
        ("bt2020", info.color_transfer.as_str(), "bt2020nc", "yuv420p10le", "main10")
    } else {
        ("bt709", "bt709", "bt709", "yuv420p", "main")
    };

    let scale = format!(
        "scale={}:{}:force_original_aspect_ratio=decrease:flags=lanczos,\
pad={}:{}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,fps={},format={}",
        p.width, p.height, p.width, p.height, p.fps, pix
    );

    let vf = if tonemap {
        format!(
            "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,{}",
            scale
        )
    } else {
        scale
    };

    let mut x265 = format!(
        "repeat-headers=1:colorprim={}:transfer={}:colormatrix={}",
        prim, trc, matrix
    );
    if hdr {
        x265.push_str(":hdr-opt=1");
    }
    if cool {
        x265.push_str(":pools=4");
    }

    let mut a: Vec<String> = vec![
        "-hide_banner".into(), "-nostdin".into(), "-y".into(), "-v".into(), "error".into(),
        "-i".into(), input.to_string_lossy().into_owned(),
        "-map".into(), "0:v:0".into(), "-map".into(), "0:a:0?".into(),
        "-c:v".into(), "libx265".into(),
        "-preset".into(), p.speed.into(),
        "-profile:v".into(), profile.into(),
        "-pix_fmt".into(), pix.into(),
        "-crf".into(), p.crf.to_string(),
        "-maxrate".into(), p.maxrate.into(),
        "-bufsize".into(), p.bufsize.into(),
        "-x265-params".into(), x265,
        "-vf".into(), vf,
        "-color_primaries".into(), prim.into(),
        "-color_trc".into(), trc.into(),
        "-colorspace".into(), matrix.into(),
        "-color_range".into(), "tv".into(),
        "-c:a".into(), "aac".into(),
        "-b:a".into(), p.audio_bitrate.into(),
        "-ar".into(), "48000".into(),
        "-ac".into(), "2".into(),
        "-tag:v".into(), "hvc1".into(),
        "-movflags".into(), "+faststart".into(),
        "-progress".into(), "pipe:1".into(),
        "-nostats".into(),
    ];
    a.push(output.to_string_lossy().into_owned());
    a
}

fn parse_hms(s: &str) -> Option<f64> {
    let mut it = s.trim().split(':');
    let h = it.next()?.parse::<f64>().ok()?;
    let m = it.next()?.parse::<f64>().ok()?;
    let sec = it.next()?.parse::<f64>().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec)
}

async fn run_ffmpeg(
    args: &[String],
    duration: f64,
    progress: Arc<dyn Fn(f64) + Send + Sync>,
) -> Result<()> {
    let mut child = Command::new("ffmpeg")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("could not start ffmpeg")?;

    let stderr = child.stderr.take();
    let tail: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let tail_writer = tail.clone();
    let drain = tokio::spawn(async move {
        if let Some(err) = stderr {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut buf = tail_writer.lock().unwrap();
                buf.push(line);
                if buf.len() > 60 {
                    buf.remove(0);
                }
            }
        }
    });

    let stdout = child.stdout.take().ok_or_else(|| anyhow!("no ffmpeg stdout"))?;
    let mut lines = BufReader::new(stdout).lines();
    while let Some(line) = lines.next_line().await.context("reading ffmpeg progress")? {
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

    if !status.success() {
        let log = tail.lock().unwrap().join("\n");
        return Err(anyhow!("ffmpeg exited with {status}\n{log}"));
    }
    Ok(())
}

pub async fn process(
    input: &Path,
    output: &Path,
    p: &Preset,
    info: &MediaInfo,
    encoder: &str,
    progress: Arc<dyn Fn(f64) + Send + Sync>,
) -> Result<()> {
    if let Some(parent) = output.parent() {
        tokio::fs::create_dir_all(parent).await.ok();
    }

    if encoder != "cpu" && encoder != "cpu_cool" {
        let args = crate::gpu::build_args(input, output, p, info, encoder);
        return run_ffmpeg(&args, info.duration, progress)
            .await
            .map_err(|e| anyhow!("{encoder} encode failed. No CPU fallback was applied.\n{e:#}"));
    }

    let cool = encoder == "cpu_cool";
    let mut owned = p.clone();
    if cool {
        owned.speed = "medium";
    }
    let p = &owned;

    let tonemap = info.is_hdr() && !p.hdr;
    let args = build_cpu_args(input, output, p, info, tonemap, cool);

    match run_ffmpeg(&args, info.duration, progress.clone()).await {
        Ok(()) => Ok(()),
        Err(e) if tonemap => {
            tracing::warn!("tonemap chain unavailable ({e:#}); retrying without it");
            let plain = build_cpu_args(input, output, p, info, false, cool);
            run_ffmpeg(&plain, info.duration, progress).await
        }
        Err(e) => Err(e),
    }
}

pub async fn detect_dovi(input: &Path, tmp: &Path) -> Result<Option<u64>> {
    let es = tmp.join("source.hevc");
    let rpu = tmp.join("source.rpu.bin");

    let extracted = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-y", "-v", "error", "-i"])
        .arg(input)
        .args(["-map", "0:v:0", "-c:v", "copy", "-bsf:v", "hevc_mp4toannexb", "-f", "hevc"])
        .arg(&es)
        .status()
        .await
        .context("could not start ffmpeg for RPU extraction")?;

    if !extracted.success() {
        return Ok(None);
    }

    let result = Command::new("dovi_tool")
        .arg("extract-rpu")
        .arg(&es)
        .arg("-o")
        .arg(&rpu)
        .output()
        .await;

    let _ = tokio::fs::remove_file(&es).await;

    let size = match result {
        Ok(o) if o.status.success() => tokio::fs::metadata(&rpu).await.map(|m| m.len()).unwrap_or(0),
        _ => 0,
    };
    let _ = tokio::fs::remove_file(&rpu).await;

    Ok(if size > 0 { Some(size) } else { None })
}
