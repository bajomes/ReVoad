use anyhow::{anyhow, Context, Result};
use std::path::Path;
use tokio::process::Command;

pub async fn spoof_apple(path: &Path) -> Result<()> {
    let out = Command::new("exiftool")
        .arg("-overwrite_original")
        .arg("-api")
        .arg("LargeFileSupport=1")
        .arg("-QuickTime:Make=Apple")
        .arg("-QuickTime:Model=iPhone 16 Pro Max")
        .arg("-QuickTime:Software=18.0")
        .arg(path)
        .output()
        .await
        .context("could not start exiftool")?;

    if !out.status.success() {
        return Err(anyhow!(
            "exiftool failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}
