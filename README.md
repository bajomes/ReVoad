# ReVoad

Local video optimizer for social uploads. Rust + axum + FFmpeg.

## Run

    ./revoad

Opens http://127.0.0.1:7777. Pick a video, pick a preset, hit Start.
Output lands in `~/Videos/ReVoad/output/`.

## Encoders

| Option | Notes |
|---|---|
| GPU - NVIDIA NVENC | Default. ~1x realtime on RTX 3050. |
| GPU - VAAPI / QSV | Intel iGPU paths. |
| CPU - libx265 medium, 4 threads | Cooler software encode. |
| CPU - libx265 slow, all threads | Best quality, very hot. |

GPU failures surface as errors. There is no silent CPU fallback.

## Presets

| Preset | Output | CRF/CQ | Cap |
|---|---|---|---|
| tiktok | 2160x3840 | 18 | 25M |
| instagram | 1080x1920 | 20 | 15M |
| whatsapp | 720x1280 | 26 | 3M |

HDR is preserved only when the source is HDR. HDR sources going to the
SDR WhatsApp preset are tonemapped, not relabelled.

## Build

    RUSTFLAGS="-C target-cpu=native" cargo build --release

## Dependencies

ffmpeg, ffprobe (required); exiftool, dovi_tool (optional).

## Scope

This produces a clean, high-quality source encode with correct colour
tags so a platform's own transcode starts from the best possible input.
It does not bypass server-side re-encoding — TikTok, Instagram and
WhatsApp transcode essentially every upload.
