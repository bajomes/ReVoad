mod engine;
mod gpu;
mod presets;
mod server;
mod spoofer;
mod uploader;

use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Parser)]
#[command(name = "revoad", version, about = "Local video optimizer for social uploads")]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Open the local web UI (this is the default)
    Ui {
        #[arg(long, default_value_t = 7777)]
        port: u16,
    },
    /// Encode from the terminal
    Run {
        #[arg(short, long)]
        input: PathBuf,
        #[arg(short, long)]
        output: PathBuf,
        #[arg(short, long, default_value = "tiktok")]
        preset: String,
        #[arg(long)]
        spoof: bool,
        #[arg(long)]
        dovi: bool,
        #[arg(short, long)]
        upload: Option<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();

    match Cli::parse().command.unwrap_or(Cmd::Ui { port: 7777 }) {
        Cmd::Ui { port } => server::serve(port).await,
        Cmd::Run { input, output, preset, spoof, dovi, upload } => {
            let p = presets::get(&preset).ok_or_else(|| anyhow!("unknown preset: {preset}"))?;
            let info = engine::probe(&input).await?;
            eprintln!(
                "source: {}x{} {:.2}fps {} {}",
                info.width, info.height, info.fps, info.codec, info.pix_fmt
            );

            let progress: Arc<dyn Fn(f64) + Send + Sync> =
                Arc::new(|pct: f64| eprint!("\rencoding {:5.1}%", pct));
            engine::process(&input, &output, &p, &info, "cpu", progress).await?;
            eprintln!();

            if dovi {
                let tmp = std::env::temp_dir().join(format!("revoad_{}", uuid::Uuid::new_v4()));
                tokio::fs::create_dir_all(&tmp).await?;
                match engine::detect_dovi(&input, &tmp).await? {
                    Some(n) => eprintln!("Dolby Vision RPU in source: {n} bytes"),
                    None => eprintln!("no Dolby Vision RPU in source"),
                }
                let _ = tokio::fs::remove_dir_all(&tmp).await;
            }

            if spoof {
                spoofer::spoof_apple(&output).await?;
            }

            if let Some(url) = upload {
                uploader::Uploader::new()
                    .upload_chunked(&output.to_string_lossy(), &url)
                    .await?;
            }

            println!("{}", output.display());
            Ok(())
        }
    }
}
