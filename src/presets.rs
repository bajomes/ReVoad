use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub crf: u32,
    pub maxrate: &'static str,
    pub bufsize: &'static str,
    pub audio_bitrate: &'static str,
    pub hdr: bool,
    pub speed: &'static str,
    pub note: &'static str,
}

pub fn all() -> Vec<Preset> {
    vec![
        Preset {
            id: "tiktok",
            label: "TikTok - vertical 4K",
            width: 2160, height: 3840, fps: 30, crf: 18,
            maxrate: "25M", bufsize: "50M", audio_bitrate: "192k",
            hdr: true, speed: "slow",
            note: "HEVC 10-bit. Keeps HDR only when the source is HDR.",
        },
        Preset {
            id: "instagram",
            label: "Instagram Reels - 1080x1920",
            width: 1080, height: 1920, fps: 30, crf: 20,
            maxrate: "15M", bufsize: "30M", audio_bitrate: "192k",
            hdr: true, speed: "medium",
            note: "hvc1 + faststart. Keeps source HDR transfer.",
        },
        Preset {
            id: "whatsapp",
            label: "WhatsApp - small file",
            width: 720, height: 1280, fps: 30, crf: 26,
            maxrate: "3M", bufsize: "6M", audio_bitrate: "128k",
            hdr: false, speed: "medium",
            note: "SDR bt709. HDR sources are tonemapped.",
        },
    ]
}

pub fn get(id: &str) -> Option<Preset> {
    all().into_iter().find(|p| p.id == id)
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Overrides {
    #[serde(default)] pub crf: Option<u32>,
    #[serde(default)] pub width: Option<u32>,
    #[serde(default)] pub height: Option<u32>,
    #[serde(default)] pub fps: Option<u32>,
    #[serde(default)] pub fit: Option<String>,
    #[serde(default)] pub maxrate: Option<String>,
    #[serde(default)] pub bufsize: Option<String>,
    #[serde(default)] pub trim_start: Option<f64>,
    #[serde(default)] pub trim_dur: Option<f64>,
    #[serde(default)] pub loudnorm: Option<bool>,
    #[serde(default)] pub sat: Option<f64>,
    #[serde(default)] pub con: Option<f64>,
    #[serde(default)] pub gam: Option<f64>,
}

#[derive(Clone, Serialize)]
pub struct Spec {
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub crf: u32,
    pub maxrate: String,
    pub bufsize: String,
    pub audio_bitrate: String,
    pub hdr: bool,
    pub speed: String,
    pub fit: String,
    pub trim_start: f64,
    pub trim_dur: f64,
    pub loudnorm: bool,
    pub sat: f64,
    pub con: f64,
    pub gam: f64,
}

fn even(v: u32) -> u32 {
    let v = v.max(2);
    if v % 2 == 0 { v } else { v + 1 }
}

impl Spec {
    pub fn resolve(p: &Preset, o: &Overrides) -> Spec {
        let fit = match o.fit.as_deref() {
            Some("crop") => "crop",
            Some("blur") => "blur",
            _ => "pad",
        };
        let mr = o.maxrate.clone().filter(|s| !s.trim().is_empty());
        let maxrate = mr.clone().unwrap_or_else(|| p.maxrate.to_string());
        let bufsize = o.bufsize.clone().filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                if mr.is_some() { p.bufsize.to_string() } else { p.bufsize.to_string() }
            });
        Spec {
            id: p.id.to_string(),
            width: even(o.width.unwrap_or(p.width).clamp(16, 8192)),
            height: even(o.height.unwrap_or(p.height).clamp(16, 8192)),
            fps: o.fps.unwrap_or(p.fps).clamp(1, 120),
            crf: o.crf.unwrap_or(p.crf).clamp(0, 51),
            maxrate,
            bufsize,
            audio_bitrate: p.audio_bitrate.to_string(),
            hdr: p.hdr,
            speed: p.speed.to_string(),
            fit: fit.to_string(),
            trim_start: o.trim_start.unwrap_or(0.0).max(0.0),
            trim_dur: o.trim_dur.unwrap_or(0.0).max(0.0),
            loudnorm: o.loudnorm.unwrap_or(false),
            sat: o.sat.unwrap_or(1.0).clamp(0.0, 3.0),
            con: o.con.unwrap_or(1.0).clamp(0.1, 3.0),
            gam: o.gam.unwrap_or(1.0).clamp(0.1, 3.0),
        }
    }

    pub fn effective_duration(&self, source: f64) -> f64 {
        let remaining = (source - self.trim_start).max(0.0);
        if self.trim_dur > 0.0 { remaining.min(self.trim_dur) } else { remaining }
    }
}
