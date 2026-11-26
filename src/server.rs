use anyhow::Result;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

use crate::{engine, presets, spoofer};

type Jobs = Arc<Mutex<HashMap<String, Job>>>;

#[derive(Clone, Serialize)]
struct Job {
    id: String,
    state: String,
    percent: f64,
    message: String,
    input: String,
    output: String,
    error: Option<String>,
    log: Vec<String>,
}

#[derive(Clone)]
struct AppState {
    jobs: Jobs,
    home: PathBuf,
    out_dir: PathBuf,
}

#[derive(Deserialize)]
struct JobReq {
    input: String,
    preset: String,
    #[serde(default)]
    encoder: String,
    #[serde(default)]
    spoof: bool,
    #[serde(default)]
    dovi: bool,
}

pub async fn serve(port: u16) -> Result<()> {
    let home = std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/"));
    let home = std::fs::canonicalize(&home).unwrap_or(home);
    let out_dir = home.join("Videos/ReVoad/output");
    tokio::fs::create_dir_all(&out_dir).await?;

    let state = AppState {
        jobs: Arc::new(Mutex::new(HashMap::new())),
        home,
        out_dir,
    };

    let app = Router::new()
        .route("/", get(index))
        .route("/api/presets", get(list_presets))
        .route("/api/encoders", get(list_encoders))
        .route("/api/files", get(list_files))
        .route("/api/jobs", post(create_job).get(list_jobs))
        .route("/api/jobs/:id", get(job_status))
        .route("/api/jobs/:id/file", get(job_file))
        .route("/api/tools", get(list_tools))
        .route("/api/reveal", post(reveal))
        .with_state(state);

    let addr = format!("127.0.0.1:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    let url = format!("http://{addr}");
    println!("ReVoad UI -> {url}   (Ctrl+C to stop)");
    let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
    axum::serve(listener, app).await?;
    Ok(())
}

async fn index() -> Html<&'static str> {
    Html(include_str!("ui.html"))
}

async fn list_presets() -> Json<serde_json::Value> {
    Json(json!(presets::all()))
}

async fn list_files(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let requested = q
        .get("dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| st.home.join("Videos"));
    let dir = std::fs::canonicalize(&requested).unwrap_or_else(|_| st.home.clone());

    if !dir.starts_with(&st.home) {
        return Err((StatusCode::FORBIDDEN, "path is outside your home directory".into()));
    }

    let mut entries = Vec::new();
    let mut rd = tokio::fs::read_dir(&dir)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;

    while let Some(e) = rd
        .next_entry()
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let p = e.path();
        let is_dir = p.is_dir();
        if !is_dir {
            let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
            if !matches!(ext.as_str(), "mp4" | "mov" | "mkv" | "webm" | "m4v" | "avi" | "ts") {
                continue;
            }
        }
        let size = tokio::fs::metadata(&p).await.map(|m| m.len()).unwrap_or(0);
        entries.push(json!({
            "name": name,
            "path": p.to_string_lossy(),
            "is_dir": is_dir,
            "size": size,
        }));
    }

    entries.sort_by(|a, b| {
        let ad = a["is_dir"].as_bool().unwrap_or(false);
        let bd = b["is_dir"].as_bool().unwrap_or(false);
        bd.cmp(&ad).then(
            a["name"].as_str().unwrap_or("").cmp(b["name"].as_str().unwrap_or("")),
        )
    });

    let parent = dir
        .parent()
        .filter(|p| p.starts_with(&st.home))
        .map(|p| p.to_string_lossy().to_string());

    Ok(Json(json!({
        "dir": dir.to_string_lossy(),
        "parent": parent,
        "entries": entries,
    })))
}

fn set_msg(jobs: &Jobs, id: &str, msg: &str) {
    let mut g = jobs.lock().unwrap();
    if let Some(j) = g.get_mut(id) {
        j.message = msg.to_string();
    }
}

fn push_log(jobs: &Jobs, id: &str, line: String) {
    let mut g = jobs.lock().unwrap();
    if let Some(j) = g.get_mut(id) {
        j.log.push(line);
    }
}

async fn run_job(
    jobs: &Jobs,
    id: &str,
    input: PathBuf,
    output: PathBuf,
    preset: presets::Preset,
    spoof: bool,
    dovi: bool,
    encoder: String,
) -> Result<()> {
    let info = engine::probe(&input).await?;
    push_log(
        jobs,
        id,
        format!(
            "Source: {}x{} @ {:.2}fps, {}, {}, {:.1}s, {} Mb/s, {}",
            info.width,
            info.height,
            info.fps,
            info.codec,
            info.pix_fmt,
            info.duration,
            info.bitrate_kbps as f64 / 1000.0,
            if info.is_hdr() { "HDR" } else { "SDR" }
        ),
    );

    set_msg(jobs, id, "Encoding");
    let j2 = jobs.clone();
    let i2 = id.to_string();
    let progress: Arc<dyn Fn(f64) + Send + Sync> = Arc::new(move |pct| {
        let mut g = j2.lock().unwrap();
        if let Some(job) = g.get_mut(&i2) {
            job.percent = pct;
        }
    });

    engine::process(&input, &output, &preset, &info, &encoder, progress).await?;

    if dovi {
        set_msg(jobs, id, "Checking Dolby Vision RPU");
        let tmp = output
            .parent()
            .unwrap_or(Path::new("/tmp"))
            .join(format!(".revoad_{}", Uuid::new_v4()));
        tokio::fs::create_dir_all(&tmp).await?;
        match engine::detect_dovi(&input, &tmp).await? {
            Some(n) => push_log(
                jobs,
                id,
                format!("Dolby Vision RPU found in source ({n} bytes). It is not carried into a re-encode."),
            ),
            None => push_log(jobs, id, "No Dolby Vision RPU in source.".into()),
        }
        let _ = tokio::fs::remove_dir_all(&tmp).await;
    }

    if spoof {
        set_msg(jobs, id, "Writing camera metadata");
        match spoofer::spoof_apple(&output).await {
            Ok(()) => push_log(
                jobs,
                id,
                "Camera metadata set to Apple / iPhone 16 Pro Max (cosmetic only).".into(),
            ),
            Err(e) => push_log(jobs, id, format!("Metadata skipped: {e:#}")),
        }
    }

    let size = tokio::fs::metadata(&output).await.map(|m| m.len()).unwrap_or(0);
    push_log(
        jobs,
        id,
        format!("Output: {} ({:.1} MB)", output.display(), size as f64 / 1_048_576.0),
    );
    Ok(())
}

async fn create_job(
    State(st): State<AppState>,
    Json(req): Json<JobReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let preset = presets::get(&req.preset)
        .ok_or((StatusCode::BAD_REQUEST, "unknown preset".into()))?;
    let input = PathBuf::from(&req.input);
    if !input.is_file() {
        return Err((StatusCode::BAD_REQUEST, "input file not found".into()));
    }

    let stem = input.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let output = st.out_dir.join(format!("{stem}_{}.mp4", preset.id));
    let encoder = if req.encoder.is_empty() { "cpu".to_string() } else { req.encoder.clone() };
    let id = Uuid::new_v4().to_string();

    st.jobs.lock().unwrap().insert(
        id.clone(),
        Job {
            id: id.clone(),
            state: "running".into(),
            percent: 0.0,
            message: "Probing".into(),
            input: input.to_string_lossy().into_owned(),
            output: output.to_string_lossy().into_owned(),
            error: None,
            log: Vec::new(),
        },
    );

    let jobs = st.jobs.clone();
    let job_id = id.clone();
    tokio::spawn(async move {
        let result = run_job(&jobs, &job_id, input, output, preset, req.spoof, req.dovi, encoder).await;
        let mut g = jobs.lock().unwrap();
        if let Some(j) = g.get_mut(&job_id) {
            match result {
                Ok(()) => {
                    j.state = "done".into();
                    j.percent = 100.0;
                    j.message = "Finished".into();
                }
                Err(e) => {
                    j.state = "error".into();
                    j.message = "Failed".into();
                    j.error = Some(format!("{e:#}"));
                }
            }
        }
    });

    Ok(Json(json!({ "id": id })))
}

async fn job_status(
    State(st): State<AppState>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Job>, (StatusCode, String)> {
    let g = st.jobs.lock().unwrap();
    let job = g.get(&id).ok_or((StatusCode::NOT_FOUND, "no such job".into()))?;
    Ok(Json(job.clone()))
}

async fn job_file(
    State(st): State<AppState>,
    UrlPath(id): UrlPath<String>,
) -> Result<Response, (StatusCode, String)> {
    let path = {
        let g = st.jobs.lock().unwrap();
        let j = g.get(&id).ok_or((StatusCode::NOT_FOUND, "no such job".to_string()))?;
        if j.state != "done" {
            return Err((StatusCode::CONFLICT, "job not finished".into()));
        }
        PathBuf::from(&j.output)
    };

    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();

    Response::builder()
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))
        .body(axum::body::Body::from(bytes))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
        .map(IntoResponse::into_response)
}

#[derive(Serialize)]
struct ToolStatus {
    name: String,
    present: bool,
    required: bool,
}

async fn list_tools() -> Json<Vec<ToolStatus>> {
    let specs = [
        ("ffmpeg", "-version", true),
        ("ffprobe", "-version", true),
        ("exiftool", "-ver", false),
        ("dovi_tool", "--version", false),
    ];
    let mut out = Vec::new();
    for (name, flag, required) in specs {
        let present = tokio::process::Command::new(name)
            .arg(flag)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await
            .map(|s| s.success())
            .unwrap_or(false);
        out.push(ToolStatus { name: name.to_string(), present, required });
    }
    Json(out)
}

async fn list_jobs(State(st): State<AppState>) -> Json<Vec<Job>> {
    let mut v: Vec<Job> = {
        let g = st.jobs.lock().unwrap();
        g.values().cloned().collect()
    };
    v.sort_by(|a, b| a.output.cmp(&b.output));
    Json(v)
}

#[derive(Deserialize)]
struct RevealReq {
    path: String,
}

async fn reveal(
    State(st): State<AppState>,
    Json(req): Json<RevealReq>,
) -> Result<StatusCode, (StatusCode, String)> {
    let p = std::fs::canonicalize(&req.path)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    if !p.starts_with(&st.home) {
        return Err((StatusCode::FORBIDDEN, "path is outside your home directory".into()));
    }
    let dir = p.parent().unwrap_or(st.home.as_path());
    tokio::process::Command::new("xdg-open")
        .arg(dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_encoders() -> Json<Vec<crate::gpu::EncoderInfo>> {
    Json(crate::gpu::available().await)
}
