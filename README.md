# ReVoad

Zero-compression social media video optimizer and uploader engine.

Built in Rust with FFmpeg/x265, dovi_tool, and async chunked uploading.

## Presets
- **TikTokUltra**: 4K 60fps HDR10 (PQ), HEVC Main10
- **InstagramHDR**: 1080p 60fps HLG, strict 9:16
- **WhatsAppBypass**: Ultra-efficient HEVC, sub-16MB target

## Usage
\`\`\`bash
./revoad -i input.mp4 -o output.mp4 --preset TikTokUltra --spoof --dovi
\`\`\`

## Build
\`\`\`bash
RUSTFLAGS="-C target-cpu=native" cargo build --release
\`\`\`
