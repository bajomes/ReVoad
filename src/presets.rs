use std::collections::HashMap;

pub struct Preset {
    pub name: String,
    pub ffmpeg_args: Vec<String>,
}

pub fn get_presets() -> HashMap<String, Preset> {
    let mut presets = HashMap::new();

    presets.insert("TikTokUltra".to_string(), Preset {
        name: "TikTokUltra".to_string(),
        ffmpeg_args: vec![
            "-c:v".into(), "libx265".into(),
            "-preset".into(), "slow".into(),
            "-crf".into(), "18".into(),
            "-x265-params".into(), "hdr-opt=1:repeat-headers=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:max-cll=1000,400".into(),
            "-c:a".into(), "aac".into(),
            "-b:a".into(), "192k".into(),
            "-r".into(), "60".into(),
            "-vf".into(), "fps=60".into(),
            "-tag:v".into(), "hvc1".into(),
        ],
    });

    presets.insert("InstagramHDR".to_string(), Preset {
        name: "InstagramHDR".to_string(),
        ffmpeg_args: vec![
            "-c:v".into(), "libx265".into(),
            "-preset".into(), "medium".into(),
            "-crf".into(), "20".into(),
            "-x265-params".into(), "hdr-opt=1:repeat-headers=1:colorprim=bt2020:transfer=arib-std-b67:colormatrix=bt2020nc".into(),
            "-c:a".into(), "aac".into(),
            "-b:a".into(), "128k".into(),
            "-r".into(), "60".into(),
            "-vf".into(), "fps=60".into(),
            "-tag:v".into(), "hvc1".into(),
            "-movflags".into(), "+faststart".into(),
        ],
    });

    presets.insert("WhatsAppBypass".to_string(), Preset {
        name: "WhatsAppBypass".to_string(),
        ffmpeg_args: vec![
            "-c:v".into(), "libx265".into(),
            "-preset".into(), "fast".into(),
            "-crf".into(), "24".into(),
            "-x265-params".into(), "profile=main10".into(),
            "-c:a".into(), "aac".into(),
            "-b:a".into(), "128k".into(),
            "-r".into(), "60".into(),
            "-vf".into(), "fps=60".into(),
            "-tag:v".into(), "hvc1".into(),
            "-bsf:v".into(), "hevc_mp4toannexb".into(),
            "-f".into(), "mp4".into(),
        ],
    });

    presets
}
