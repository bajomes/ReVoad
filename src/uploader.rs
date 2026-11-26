use anyhow::{Context, Result};
use reqwest::multipart;
use std::path::Path;

pub struct Uploader {
    client: reqwest::Client,
}

impl Uploader {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148")
            .build()
            .expect("Failed to build reqwest client");
        Self { client }
    }

    pub async fn upload_chunked(&self, video_path: &str, endpoint: &str) -> Result<()> {
        let path = Path::new(video_path);
        let file_name = path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("video.mp4")
            .to_string();

        tracing::info!("Preparing chunked upload for {} to {}", file_name, endpoint);

        let file_bytes = tokio::fs::read(video_path).await?;
        
        let part = multipart::Part::bytes(file_bytes)
            .file_name(file_name)
            .mime_str("video/mp4")?;

        let form = multipart::Form::new()
            .text("device", "iPhone17,3")
            .text("os_version", "18.0")
            .part("file", part);

        let res = self.client
            .post(endpoint)
            .header("X-Apple-Device", "iPhone17,3")
            .multipart(form)
            .send()
            .await
            .context("Upload request failed")?;

        if !res.status().is_success() {
            anyhow::bail!("Upload failed with status: {}", res.status());
        }

        tracing::info!("Successfully uploaded to endpoint");
        Ok(())
    }
}
