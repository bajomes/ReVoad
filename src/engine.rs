use anyhow::{Context, Result};
use serde::Deserialize;
use std::process::Stdio;
use tokio::process::Command;

use crate::presets::Preset;

#[derive(Deserialize, Debug)]
pub struct FFprobeFormat {
    pub duration: Option<String>,
}

#[derive(Deserialize, Debug)]
pub struct FFprobeOutput {
    pub format: Option<FFprobeFormat>,
}

pub struct ReVoadEngine;

impl ReVoadEngine {
    pub async fn get_duration(video_path: &str) -> Result<f64> {
        let output = Command::new("ffprobe")
            .args([
                "-v", "quiet",
                "-print_format", "json",
                "-show_format",
                video_path,
            ])
            .output()
            .await
            .context("Failed to run ffprobe")?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let parsed: FFprobeOutput = serde_json::from_str(&stdout)
            .context("Failed to parse ffprobe JSON")?;

        if let Some(fmt) = parsed.format {
            if let Some(dur) = fmt.duration {
                return dur.parse::<f64>().context("Failed to parse duration");
            }
        }
        Ok(0.0)
    }

    pub async fn process_video(input: &str, output: &str, preset: &Preset, use_dovi: bool) -> Result<()> {
        tracing::info!("Processing {} -> {} with preset {}", input, output, preset.name);
        
        let mut ffmpeg_args = vec![
            "-i".to_string(), input.to_string(),
            "-y".to_string(),
        ];
        ffmpeg_args.extend(preset.ffmpeg_args.clone());
        ffmpeg_args.push(output.to_string());

        let status = Command::new("ffmpeg")
            .args(&ffmpeg_args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .context("FFmpeg execution failed")?;

        if !status.success() {
            anyhow::bail!("FFmpeg failed to process video");
        }

        if use_dovi {
            tracing::info!("Running dovi_tool to verify/patch Dolby Vision RPU");
            let dovi_status = Command::new("dovi_tool")
                .args(["info", output])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await
                .context("dovi_tool execution failed")?;
                
            if !dovi_status.success() {
                tracing::warn!("dovi_tool reported missing or invalid DoVi RPU");
            }
        }

        Ok(())
    }
}
