# ReVoad

Local video optimizer for social uploads. Rust + axum + FFmpeg, served as a
single self-contained web UI on `127.0.0.1:7777`.

## Run

    ./revoad

Pick clips in the media bin, tune the deck, press **Encode selected**.
Only the current run is shown — there is no history list. Results land in
`~/Videos/ReVoad/output/`; save or open the folder from the run panel.

## Encoders

| Option | Notes |
|---|---|
| GPU — NVIDIA NVENC | Default. ~1x realtime on RTX 3050. |
| GPU — VAAPI / QSV | Intel iGPU paths. |
| CPU — x265 medium, 4 threads | Cooler software encode. |
| CPU — x265 slow, all threads | Best quality, very hot. |

GPU failures surface as errors. There is no silent CPU fallback.

## Presets and tuning

Presets (TikTok 2160x3840 q18, Reels 1080x1920 q20, WhatsApp 720x1280 q26)
pre-fill the deck; every value can be overridden per run without a rebuild:
CRF/CQ slider, width/height/fps with aspect lock, bitrate cap, fit mode
(pad / crop / blurred background), trim start+duration, loudness
normalization to -14 LUFS, Dolby Vision RPU probe, Apple camera metadata.

HDR is kept only when the source is HDR. HDR sources going to the SDR
WhatsApp preset are tonemapped, not relabelled.

## Quality metrics

Optional SSIM or VMAF pass after encoding (VMAF only if ffmpeg has libvmaf).
Both compare after an 8-bit 4:2:0 conversion, so on HDR they are relative
indicators, not absolute scores. Only valid with fit=pad; skipped otherwise.
The measurement pass is cancellable and stops with the job.

## Interface

Neutral cool-gray glass with one blue accent; light/dark toggle persisted
in localStorage. Soft pastel gradients live behind the glass so blur and
refraction create depth. Sound toggle in the header.

## Build

    RUSTFLAGS="-C target-cpu=native" cargo build --release

## Dependencies

ffmpeg, ffprobe (required); exiftool, dovi_tool (optional).

## Scope

Produces a clean, high-quality source encode with correct colour tags so a
platform's own transcode starts from the best possible input. It does not
bypass server-side re-encoding — TikTok, Instagram and WhatsApp transcode
essentially every upload.
