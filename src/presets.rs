use serde::Serialize;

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
            label: "TikTok - max quality (2160x3840)",
            width: 2160,
            height: 3840,
            fps: 30,
            crf: 18,
            maxrate: "25M",
            bufsize: "50M",
            audio_bitrate: "192k",
            hdr: true,
            speed: "slow",
            note: "Vertical 4K, HEVC 10-bit. Keeps HDR only if the source is HDR.",
        },
        Preset {
            id: "instagram",
            label: "Instagram Reels (1080x1920)",
            width: 1080,
            height: 1920,
            fps: 30,
            crf: 20,
            maxrate: "15M",
            bufsize: "30M",
            audio_bitrate: "192k",
            hdr: true,
            speed: "medium",
            note: "hvc1 tag + faststart. Keeps source HDR transfer characteristics.",
        },
        Preset {
            id: "whatsapp",
            label: "WhatsApp - small file (720x1280)",
            width: 720,
            height: 1280,
            fps: 30,
            crf: 26,
            maxrate: "3M",
            bufsize: "6M",
            audio_bitrate: "128k",
            hdr: false,
            speed: "medium",
            note: "SDR bt709. HDR sources are tonemapped, not just relabelled.",
        },
    ]
}

pub fn get(id: &str) -> Option<Preset> {
    all().into_iter().find(|p| p.id == id)
}
