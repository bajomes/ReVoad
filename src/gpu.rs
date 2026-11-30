use std::path::Path;

use crate::engine::{self, MediaInfo};
use crate::presets::Spec;

#[derive(Clone, serde::Serialize)]
pub struct EncoderInfo {
    pub id: String,
    pub label: String,
    pub available: bool,
}

pub async fn available() -> Vec<EncoderInfo> {
    let listing = tokio::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output().await
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let has = |n: &str| listing.split_whitespace().any(|w| w == n);
    let dri = Path::new("/dev/dri/renderD128").exists();
    let nv = Path::new("/dev/nvidia0").exists() || Path::new("/dev/nvidiactl").exists();

    vec![
        EncoderInfo { id: "nvenc".into(), label: "GPU - NVIDIA NVENC (recommended)".into(),
                      available: has("hevc_nvenc") && nv },
        EncoderInfo { id: "vaapi".into(), label: "GPU - VAAPI (Intel iGPU)".into(),
                      available: has("hevc_vaapi") && dri },
        EncoderInfo { id: "qsv".into(), label: "GPU - Intel QuickSync".into(),
                      available: has("hevc_qsv") && dri },
        EncoderInfo { id: "cpu_cool".into(), label: "CPU - libx265 medium, 4 threads".into(),
                      available: true },
        EncoderInfo { id: "cpu".into(), label: "CPU - libx265 slow, all threads (HOT)".into(),
                      available: true },
    ]
}

pub fn build_args(input: &Path, output: &Path, s: &Spec, info: &MediaInfo, encoder: &str) -> Vec<String> {
    let hdr = s.hdr && info.is_hdr();
    let (prim, trc, matrix, pix, _profile) = engine::colors(s, info);
    let surf = if hdr { "p010le" } else { "nv12" };
    let tonemap = info.is_hdr() && !s.hdr;

    let mut a: Vec<String> = vec!["-hide_banner".into(), "-nostdin".into(), "-y".into(), "-v".into(), "error".into()];

    let vf = match encoder {
        "nvenc" => {
            let base = if tonemap { format!("{}{}", engine::tonemap_prefix(), engine::geometry(s, pix)) }
                       else { engine::geometry(s, pix) };
            format!("{}{},format={},hwupload_cuda", base, engine::look(s), surf)
        }
        "vaapi" => {
            a.extend(["-vaapi_device".into(), "/dev/dri/renderD128".into()]);
            let base = if tonemap { format!("{}{}", engine::tonemap_prefix(), engine::geometry(s, pix)) }
                       else { engine::geometry(s, pix) };
            format!("{}{},hwupload=derive_device=vaapi,scale_vaapi=format={}", base, engine::look(s), surf)
        }
        "qsv" => {
            a.extend(["-vaapi_device".into(), "/dev/dri/renderD128".into(),
                      "-init_hw_device".into(), "qsv=qs@vaapi".into(),
                      "-filter_hw_device".into(), "qs".into()]);
            let base = if tonemap { format!("{}{}", engine::tonemap_prefix(), engine::geometry(s, pix)) }
                       else { engine::geometry(s, pix) };
            format!("{}{},hwupload=extra_hw_frames=64,format=qsv", base, engine::look(s))
        }
        _ => format!("{}{}", engine::geometry(s, pix), engine::look(s)),
    };

    a.extend(engine::input_args(input, s));
    a.extend(["-map".into(), "0:v:0".into(), "-map".into(), "0:a:0?".into()]);
    a.extend(["-vf".into(), vf]);

    match encoder {
        "nvenc" => {
            a.extend(["-c:v".into(), "hevc_nvenc".into(),
                      "-preset".into(), "p6".into(), "-tune".into(), "hq".into(),
                      "-rc".into(), "vbr".into(), "-cq".into(), s.crf.to_string(),
                      "-b:v".into(), "0".into(),
                      "-maxrate".into(), s.maxrate.clone(), "-bufsize".into(), s.bufsize.clone(),
                      "-spatial-aq".into(), "1".into(), "-aq-strength".into(), "8".into(),
                      "-rc-lookahead".into(), "24".into()]);
            if hdr { a.extend(["-profile:v".into(), "main10".into()]); }
        }
        "vaapi" => {
            a.extend(["-c:v".into(), "hevc_vaapi".into(), "-rc_mode".into(), "VBR".into(),
                      "-qp".into(), s.crf.to_string(),
                      "-maxrate".into(), s.maxrate.clone(), "-bufsize".into(), s.bufsize.clone()]);
            if hdr { a.extend(["-profile:v".into(), "main10".into()]); }
        }
        "qsv" => {
            a.extend(["-c:v".into(), "hevc_qsv".into(), "-preset".into(), "medium".into(),
                      "-global_quality".into(), s.crf.to_string(),
                      "-maxrate".into(), s.maxrate.clone(), "-bufsize".into(), s.bufsize.clone()]);
            if hdr { a.extend(["-profile:v".into(), "main10".into()]); }
        }
        _ => {}
    }

    a.extend(["-color_primaries".into(), prim.into(), "-color_trc".into(), trc,
              "-colorspace".into(), matrix.into(), "-color_range".into(), "tv".into()]);
    a.extend(engine::audio_args(s));
    a.extend(engine::tail_args(output));
    a
}
