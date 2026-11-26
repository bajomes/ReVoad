mod presets;
mod spoofer;
mod engine;
mod uploader;

use anyhow::Result;
use clap::Parser;
use presets::get_presets;
use engine::ReVoadEngine;
use spoofer::spoof_apple_metadata;
use uploader::Uploader;

#[derive(Parser, Debug)]
#[command(name = "ReVoad", version = "1.0.0", author = "bajomes", about = "Video optimization pipeline for social media")]
struct Cli {
    #[arg(short, long)]
    input: String,

    #[arg(short, long)]
    output: String,

    #[arg(short, long, default_value = "TikTokUltra")]
    preset: String,

    #[arg(long)]
    spoof: bool,

    #[arg(long)]
    dovi: bool,

    #[arg(short, long)]
    upload: Option<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let cli = Cli::parse();

    let presets_map = get_presets();
    let preset = presets_map.get(&cli.preset)
        .unwrap_or_else(|| {
            eprintln!("Preset {} not found. Defaulting to TikTokUltra.", cli.preset);
            presets_map.get("TikTokUltra").unwrap()
        });

    ReVoadEngine::process_video(&cli.input, &cli.output, preset, cli.dovi).await?;

    if cli.spoof {
        spoof_apple_metadata(&cli.output).await?;
    }

    if let Some(endpoint) = cli.upload {
        let uploader = Uploader::new();
        uploader.upload_chunked(&cli.output, &endpoint).await?;
    }

    tracing::info!("Pipeline complete for {}", cli.output);
    Ok(())
}
