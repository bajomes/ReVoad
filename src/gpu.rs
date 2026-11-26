use std::path::Path;

use crate::presets::Preset;
use crate::engine::MediaInfo;

#[derive(Clone, serde::Serialize)]
pub struct EncoderInfo {
    pub id: String,
    pub label: String,
    pub available: bool,
}

pub async fn available() -> Vec<EncoderInfo> {
    let listing = tokio::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .await
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();

    let has = |name: &str| listing.split_whitespace().any(|w| w == name);
    let dri = Path::new("/dev/dri/renderD128").exists();
    let nvidia = Path::new("/dev/nvidia0").exists() || Path::new("/dev/nvidiactl").exists();

    vec![
        EncoderInfo {
            id: "nvenc".into(),
            label: "GPU - NVIDIA NVENC (recommended)".into(),
            available: has("hevc_nvenc") && nvidia,
        },
        EncoderInfo {
            id: "vaapi".into(),
            label: "GPU - VAAPI (Intel iGPU)".into(),
            available: has("hevc_vaapi") && dri,
        },
        EncoderInfo {
            id: "qsv".into(),
            label: "GPU - Intel QuickSync".into(),
            available: has("hevc_qsv") && dri,
        },
        EncoderInfo {
            id: "cpu_cool".into(),
            label: "CPU - libx265 medium, 4 threads (cooler)".into(),
            available: true,
        },
        EncoderInfo {
            id: "cpu".into(),
            label: "CPU - libx265 slow, all threads (HOT)".into(),
            available: true,
        },
    ]
}

pub fn build_args(
    input: &Path,
    output: &Path,
    p: &Preset,
    info: &MediaInfo,
    encoder: &str,
) -> Vec<String> {
    let hdr = p.hdr && info.is_hdr();
    let pix = if hdr { "yuv420p10le" } else { "yuv420p" };
    let surf = if hdr { "p010le" } else { "nv12" };

    let tonemap = info.is_hdr() && !p.hdr;
    let pre = if tonemap {
        "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,"
    } else {
        ""
    };

    let base = format!(
        "{}scale={}:{}:force_original_aspect_ratio=decrease:flags=lanczos,\
pad={}:{}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,fps={},format={}",
        pre, p.width, p.height, p.width, p.height, p.fps, pix
    );

    let mut a: Vec<String> = vec!["-hide_banner".into(), "-nostdin".into(), "-y".into()];

    let vf = match encoder {
        "nvenc" => format!("{},format={},hwupload_cuda", base, surf),
        "vaapi" => {
            a.extend(["-vaapi_device".into(), "/dev/dri/renderD128".into()]);
            format!("{},hwupload=derive_device=vaapi,scale_vaapi=format={}", base, surf)
        }
        "qsv" => {
            a.extend(["-vaapi_device".into(), "/dev/dri/renderD128".into(),
                      "-init_hw_device".into(), "qsv=qs@vaapi".into(),
                      "-filter_hw_device".into(), "qs".into()]);
            format!("{},hwupload=extra_hw_frames=64,format=qsv", base)
        }
        _ => base,
    };

    a.extend(["-i".into(), input.to_string_lossy().into_owned()]);
    a.extend(["-map".into(), "0:v:0".into(), "-map".into(), "0:a:0?".into()]);
    a.extend(["-vf".into(), vf]);

    match encoder {
        "nvenc" => {
            a.extend(["-c:v".into(), "hevc_nvenc".into(),
                      "-preset".into(), "p6".into(),
                      "-tune".into(), "hq".into(),
                      "-rc".into(), "vbr".into(),
                      "-cq".into(), p.crf.to_string(),
                      "-b:v".into(), "0".into(),
                      "-maxrate".into(), p.maxrate.into(),
                      "-bufsize".into(), p.bufsize.into(),
                      "-spatial-aq".into(), "1".into(),
                      "-aq-strength".into(), "8".into(),
                      "-rc-lookahead".into(), "24".into()]);
            if hdr {
                a.extend(["-profile:v".into(), "main10".into()]);
            }
        }
        "vaapi" => {
            a.extend(["-c:v".into(), "hevc_vaapi".into(),
                      "-rc_mode".into(), "VBR".into(),
                      "-qp".into(), p.crf.to_string(),
                      "-maxrate".into(), p.maxrate.into(),
                      "-bufsize".into(), p.bufsize.into()]);
            if hdr {
                a.extend(["-profile:v".into(), "main10".into()]);
            }
        }
        "qsv" => {
            a.extend(["-c:v".into(), "hevc_qsv".into(),
                      "-preset".into(), "medium".into(),
                      "-global_quality".into(), p.crf.to_string(),
                      "-maxrate".into(), p.maxrate.into(),
                      "-bufsize".into(), p.bufsize.into()]);
            if hdr {
                a.extend(["-profile:v".into(), "main10".into()]);
            }
        }
        _ => {}
    }

    if hdr {
        a.extend(["-color_primaries".into(), "bt2020".into(),
                  "-color_trc".into(), info.color_transfer.clone(),
                  "-colorspace".into(), "bt2020nc".into(),
                  "-color_range".into(), "tv".into()]);
    } else {
        a.extend(["-color_primaries".into(), "bt709".into(),
                  "-color_trc".into(), "bt709".into(),
                  "-colorspace".into(), "bt709".into(),
                  "-color_range".into(), "tv".into()]);
    }

    a.extend(["-c:a".into(), "aac".into(),
              "-b:a".into(), p.audio_bitrate.into(),
              "-ar".into(), "48000".into(),
              "-ac".into(), "2".into(),
              "-tag:v".into(), "hvc1".into(),
              "-movflags".into(), "+faststart".into(),
              "-progress".into(), "pipe:1".into(),
              "-nostats".into()]);
    a.push(output.to_string_lossy().into_owned());
    a
}
