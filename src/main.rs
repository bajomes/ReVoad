mod engine;
mod gpu;
mod presets;
mod server;
mod spoofer;

use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[derive(Parser)]
#[command(name = "revoad", version, about = "Local video optimizer for social uploads")]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Open the local web UI (default)
    Ui { #[arg(long, default_value_t = 7777)] port: u16 },
    /// Encode from the terminal
    Run {
        #[arg(short, long)] input: PathBuf,
        #[arg(short, long)] output: PathBuf,
        #[arg(short, long, default_value = "tiktok")] preset: String,
        #[arg(short, long, default_value = "nvenc")] encoder: String,
        #[arg(long)] crf: Option<u32>,
        #[arg(long)] width: Option<u32>,
        #[arg(long)] height: Option<u32>,
        #[arg(long)] fps: Option<u32>,
        #[arg(long, default_value = "pad")] fit: String,
        #[arg(long)] ss: Option<f64>,
        #[arg(long)] dur: Option<f64>,
        #[arg(long)] loudnorm: bool,
        #[arg(long)] quality: Option<String>,
        #[arg(long)] spoof: bool,
        #[arg(long)] dovi: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();

    match Cli::parse().command.unwrap_or(Cmd::Ui { port: 7777 }) {
        Cmd::Ui { port } => server::serve(port).await,
        Cmd::Run { input, output, preset, encoder, crf, width, height, fps, fit,
                   ss, dur, loudnorm, quality, spoof, dovi } => {
            let p = presets::get(&preset).ok_or_else(|| anyhow!("unknown preset: {preset}"))?;
            let ov = presets::Overrides {
                crf, width, height, fps,
                fit: Some(fit), maxrate: None, bufsize: None,
                trim_start: ss, trim_dur: dur,
                loudnorm: Some(loudnorm),
                sat: None, con: None, gam: None,
            };
            let spec = presets::Spec::resolve(&p, &ov);
            let info = engine::probe(&input).await?;
            eprintln!("source: {}x{} {:.2}fps {} {}", info.width, info.height, info.fps, info.codec, info.pix_fmt);

            let progress: Arc<dyn Fn(f64) + Send + Sync> =
                Arc::new(|pct: f64| eprint!("\rencoding {:5.1}%", pct));
            let register: Arc<dyn Fn(u32) + Send + Sync> = Arc::new(|_pid: u32| {});
            let cancel = Arc::new(AtomicBool::new(false));

            engine::process(&input, &output, &spec, &info, &encoder,
                            progress, register.clone(), cancel.clone()).await?;
            eprintln!();

            if let Some(q) = quality {
                let tmp = std::env::temp_dir().join(format!("rv_{}", uuid::Uuid::new_v4()));
                match engine::measure(&input, &output, &spec, &q, &tmp, register.clone(), cancel.clone()).await {
                    Ok((label, score)) => eprintln!("{label}: {score:.4}"),
                    Err(e) => eprintln!("quality failed: {e:#}"),
                }
                let _ = tokio::fs::remove_dir_all(&tmp).await;
            }
            if dovi {
                let tmp = std::env::temp_dir().join(format!("rv_{}", uuid::Uuid::new_v4()));
                tokio::fs::create_dir_all(&tmp).await?;
                match engine::detect_dovi(&input, &tmp).await? {
                    Some(n) => eprintln!("Dolby Vision RPU: {n} bytes"),
                    None => eprintln!("no Dolby Vision RPU"),
                }
                let _ = tokio::fs::remove_dir_all(&tmp).await;
            }
            if spoof { spoofer::spoof_apple(&output).await?; }

            println!("{}", output.display());
            Ok(())
        }
    }
}
