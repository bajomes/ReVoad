use anyhow::{Context, Result};
use std::process::Stdio;
use tokio::process::Command;

pub async fn spoof_apple_metadata(video_path: &str) -> Result<()> {
    tracing::info!("Spoofing Apple metadata for {}", video_path);
    
    let status = Command::new("exiftool")
        .args([
            "-overwrite_original",
            "-Make=Apple",
            "-Model=iPhone 16 Pro Max",
            "-Software=18.0",
            "-CreateDate=2026:10:15 12:00:00",
            "-ModifyDate=2026:10:15 12:00:00",
            "-TrackCreateDate=2026:10:15 12:00:00",
            "-MediaCreateDate=2026:10:15 12:00:00",
            video_path,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .context("Failed to execute exiftool")?;

    if !status.success() {
        tracing::warn!("exiftool exited with non-zero status, falling back to basic MP4 atom patch");
        patch_mp4_atoms_basic(video_path).await?;
    }
    
    Ok(())
}

async fn patch_mp4_atoms_basic(path: &str) -> Result<()> {
    let mut data = tokio::fs::read(path).await?;
    let target = b"hev1";
    let replacement = b"hvc1";
    
    for i in 0..data.len().saturating_sub(3) {
        if &data[i..i+4] == target {
            data[i..i+4].copy_from_slice(replacement);
        }
    }
    tokio::fs::write(path, data).await?;
    Ok(())
}
