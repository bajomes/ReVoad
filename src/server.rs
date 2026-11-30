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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::{engine, gpu, presets, spoofer};
use presets::{Overrides, Spec};

type Jobs = Arc<Mutex<HashMap<String, Job>>>;
type Children = Arc<Mutex<HashMap<String, u32>>>;
type Cancels = Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>;

fn default_state() -> String { "done".to_string() }

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Job {
    id: String,
    #[serde(default = "default_state")]
    state: String,
    percent: f64,
    message: String,
    input: String,
    output: String,
    preset: String,
    encoder: String,
    created_at: u64,
    size_bytes: u64,
    quality_metric: Option<String>,
    quality_score: Option<f64>,
    error: Option<String>,
    log: Vec<String>,
}

impl Default for Job {
    fn default() -> Self {
        Job {
            id: String::new(), state: default_state(), percent: 0.0, message: String::new(),
            input: String::new(), output: String::new(), preset: String::new(),
            encoder: String::new(), created_at: 0, size_bytes: 0,
            quality_metric: None, quality_score: None, error: None, log: Vec::new(),
        }
    }
}

#[derive(Clone)]
struct AppState {
    jobs: Jobs,
    children: Children,
    cancels: Cancels,
    home: PathBuf,
    out_dir: PathBuf,
    state_file: PathBuf,
    sem: Arc<Semaphore>,
    vmaf: bool,
}

#[derive(Deserialize)]
struct JobReq {
    input: String,
    preset: String,
    #[serde(default)] encoder: String,
    #[serde(default)] spoof: bool,
    #[serde(default)] dovi: bool,
    #[serde(default)] quality: String,
    #[serde(default)] overrides: Overrides,
}

#[derive(Deserialize)]
struct RevealReq { path: String }

#[derive(Serialize)]
struct ToolStatus { name: String, present: bool, required: bool }

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs()).unwrap_or(0)
}

fn set_msg(j: &Jobs, id: &str, m: &str) {
    let mut g = j.lock().unwrap();
    if let Some(x) = g.get_mut(id) { x.message = m.to_string(); }
}

fn push_log(j: &Jobs, id: &str, l: String) {
    let mut g = j.lock().unwrap();
    if let Some(x) = g.get_mut(id) { x.log.push(l); }
}

fn persist(st: &AppState) {
    let mut v: Vec<Job> = {
        let g = st.jobs.lock().unwrap();
        g.values().cloned().collect()
    };
    v.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    v.truncate(100);
    if let Ok(s) = serde_json::to_string(&v) {
        let _ = std::fs::write(&st.state_file, s);
    }
}

fn load_jobs(file: &Path) -> HashMap<String, Job> {
    let mut map = HashMap::new();
    if let Ok(txt) = std::fs::read_to_string(file) {
        if let Ok(list) = serde_json::from_str::<Vec<Job>>(&txt) {
            for mut j in list {
                if j.state == "running" || j.state == "queued" {
                    j.state = "error".to_string();
                    j.error = Some("interrupted by restart".to_string());
                }
                if !j.id.is_empty() { map.insert(j.id.clone(), j); }
            }
        }
    }
    map
}

pub async fn serve(port: u16) -> Result<()> {
    let home = std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/"));
    let home = std::fs::canonicalize(&home).unwrap_or(home);
    let base = home.join("Videos/ReVoad");
    let out_dir = base.join("output");
    tokio::fs::create_dir_all(&out_dir).await?;
    let state_file = base.join("jobs.json");
    let vmaf = engine::has_libvmaf().await;

    let st = AppState {
        jobs: Arc::new(Mutex::new(load_jobs(&state_file))),
        children: Arc::new(Mutex::new(HashMap::new())),
        cancels: Arc::new(Mutex::new(HashMap::new())),
        home, out_dir, state_file,
        sem: Arc::new(Semaphore::new(1)),
        vmaf,
    };

    let app = Router::new()
        .route("/", get(index))
        .route("/api/presets", get(list_presets))
        .route("/api/encoders", get(list_encoders))
        .route("/api/tools", get(list_tools))
        .route("/api/files", get(list_files))
        .route("/api/jobs", post(create_job).get(list_jobs))
        .route("/api/jobs/:id", get(job_status))
        .route("/api/jobs/:id/file", get(job_file))
        .route("/api/jobs/:id/cancel", post(cancel_job))
        .route("/api/reveal", post(reveal))
        .route("/api/look", get(look_preview))
        .route("/api/lookclip", get(look_clip))
        .with_state(st);

    let addr = format!("127.0.0.1:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    let url = format!("http://{addr}");
    println!("ReVoad UI -> {url}   (Ctrl+C to stop)");
    let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
    axum::serve(listener, app).await?;
    Ok(())
}

async fn index() -> Html<&'static str> { Html(include_str!("ui.html")) }
async fn list_presets() -> Json<serde_json::Value> { Json(json!(presets::all())) }
async fn list_encoders() -> Json<Vec<gpu::EncoderInfo>> { Json(gpu::available().await) }

async fn list_tools(State(st): State<AppState>) -> Json<serde_json::Value> {
    let specs = [("ffmpeg", "-version", true), ("ffprobe", "-version", true),
                 ("exiftool", "-ver", false), ("dovi_tool", "--version", false)];
    let mut out = Vec::new();
    for (name, flag, required) in specs {
        let present = tokio::process::Command::new(name).arg(flag)
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
            .status().await.map(|s| s.success()).unwrap_or(false);
        out.push(ToolStatus { name: name.to_string(), present, required });
    }
    Json(json!({ "tools": out, "vmaf": st.vmaf }))
}

async fn list_files(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let req = q.get("dir").map(PathBuf::from).unwrap_or_else(|| st.home.join("Videos"));
    let dir = std::fs::canonicalize(&req).unwrap_or_else(|_| st.home.clone());
    if !dir.starts_with(&st.home) {
        return Err((StatusCode::FORBIDDEN, "outside home directory".into()));
    }
    let mut entries = Vec::new();
    let mut rd = tokio::fs::read_dir(&dir).await.map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    while let Some(e) = rd.next_entry().await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))? {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') { continue; }
        let p = e.path();
        let is_dir = p.is_dir();
        if !is_dir {
            let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
            if !matches!(ext.as_str(), "mp4"|"mov"|"mkv"|"webm"|"m4v"|"avi"|"ts") { continue; }
        }
        let size = tokio::fs::metadata(&p).await.map(|m| m.len()).unwrap_or(0);
        entries.push(json!({"name":name,"path":p.to_string_lossy(),"is_dir":is_dir,"size":size}));
    }
    entries.sort_by(|a, b| {
        let ad = a["is_dir"].as_bool().unwrap_or(false);
        let bd = b["is_dir"].as_bool().unwrap_or(false);
        bd.cmp(&ad).then(a["name"].as_str().unwrap_or("").cmp(b["name"].as_str().unwrap_or("")))
    });
    let parent = dir.parent().filter(|p| p.starts_with(&st.home)).map(|p| p.to_string_lossy().to_string());
    Ok(Json(json!({"dir":dir.to_string_lossy(),"parent":parent,"entries":entries})))
}

async fn run_job(
    st: AppState, id: String, input: PathBuf, output: PathBuf, spec: Spec,
    encoder: String, spoof: bool, dovi: bool, quality: String, cancel: Arc<AtomicBool>,
) -> Result<()> {
    let jobs = st.jobs.clone();
    let info = engine::probe(&input).await?;
    push_log(&jobs, &id, format!(
        "Source: {}x{} @ {:.2}fps, {}, {}, {:.1}s, {:.1} Mb/s, {}",
        info.width, info.height, info.fps, info.codec, info.pix_fmt, info.duration,
        info.bitrate_kbps as f64 / 1000.0, if info.is_hdr() { "HDR" } else { "SDR" }));
    push_log(&jobs, &id, format!(
        "Target: {}x{} @ {}fps, {} q{}, fit={}, {}{}",
        spec.width, spec.height, spec.fps, encoder, spec.crf, spec.fit,
        if spec.loudnorm { "loudnorm -14 LUFS, " } else { "" },
        if spec.trim_dur > 0.0 { format!("trim {:.2}s +{:.2}s", spec.trim_start, spec.trim_dur) }
        else if spec.trim_start > 0.0 { format!("trim from {:.2}s", spec.trim_start) }
        else { "full clip".to_string() }));

    set_msg(&jobs, &id, "Encoding");
    let j2 = jobs.clone(); let i2 = id.clone();
    let progress: Arc<dyn Fn(f64) + Send + Sync> = Arc::new(move |p| {
        let mut g = j2.lock().unwrap();
        if let Some(x) = g.get_mut(&i2) { x.percent = p; }
    });

    let ch = st.children.clone(); let i3 = id.clone();
    let register: Arc<dyn Fn(u32) + Send + Sync> = Arc::new(move |pid| {
        let mut g = ch.lock().unwrap();
        if pid == 0 { g.remove(&i3); } else { g.insert(i3.clone(), pid); }
    });

    let res = engine::process(&input, &output, &spec, &info, &encoder,
                              progress, register.clone(), cancel.clone()).await;
    if let Err(e) = res {
        if e.to_string().contains("cancelled") {
            let _ = tokio::fs::remove_file(&output).await;
            return Err(anyhow::anyhow!("cancelled"));
        }
        return Err(e);
    }

    if dovi && !cancel.load(Ordering::SeqCst) {
        set_msg(&jobs, &id, "Checking Dolby Vision RPU");
        let tmp = st.out_dir.join(format!(".rv_{}", Uuid::new_v4()));
        tokio::fs::create_dir_all(&tmp).await.ok();
        match engine::detect_dovi(&input, &tmp).await {
            Ok(Some(n)) => push_log(&jobs, &id, format!("Dolby Vision RPU in source ({n} bytes). Not carried into a re-encode.")),
            Ok(None) => push_log(&jobs, &id, "No Dolby Vision RPU in source.".into()),
            Err(e) => push_log(&jobs, &id, format!("RPU check skipped: {e:#}")),
        }
        let _ = tokio::fs::remove_dir_all(&tmp).await;
    }

    if (quality == "ssim" || quality == "vmaf") && !cancel.load(Ordering::SeqCst) && spec.fit != "pad" {
        push_log(&jobs, &id, "Quality measurement skipped: only valid with fit=pad. Crop/blur change framing, so the padded reference would not match the output.".into());
    }

    if (quality == "ssim" || quality == "vmaf") && !cancel.load(Ordering::SeqCst) && spec.fit == "pad" {
        set_msg(&jobs, &id, "Measuring quality (CPU)");
        let tmp = st.out_dir.join(format!(".rv_{}", Uuid::new_v4()));
        match engine::measure(&input, &output, &spec, &quality, &tmp, register.clone(), cancel.clone()).await {
            Ok((label, score)) => {
                let mut g = jobs.lock().unwrap();
                if let Some(x) = g.get_mut(&id) {
                    x.quality_metric = Some(label.clone());
                    x.quality_score = Some(score);
                    x.log.push(format!("{label}: {score:.4}"));
                    if info.is_hdr() {
                        x.log.push("HDR source: metric computed after 8-bit 4:2:0 conversion. Relative indicator only.".into());
                    }
                }
            }
            Err(e) => {
                let m = format!("{e:#}");
                if m.contains("cancelled") {
                    push_log(&jobs, &id, "Quality measurement cancelled. Encode output kept.".into());
                } else {
                    push_log(&jobs, &id, format!("quality measurement failed: {m}"));
                }
            }
        }
        let _ = tokio::fs::remove_dir_all(&tmp).await;
    }

    if spoof && !cancel.load(Ordering::SeqCst) {
        set_msg(&jobs, &id, "Writing camera metadata");
        match spoofer::spoof_apple(&output).await {
            Ok(()) => push_log(&jobs, &id, "Camera metadata set to Apple / iPhone 16 Pro Max (cosmetic).".into()),
            Err(e) => push_log(&jobs, &id, format!("metadata skipped: {e:#}")),
        }
    }

    let size = tokio::fs::metadata(&output).await.map(|m| m.len()).unwrap_or(0);
    {
        let mut g = jobs.lock().unwrap();
        if let Some(x) = g.get_mut(&id) {
            x.size_bytes = size;
            x.log.push(format!("Output: {} ({:.1} MB)", output.display(), size as f64 / 1048576.0));
        }
    }
    Ok(())
}

async fn create_job(
    State(st): State<AppState>,
    Json(req): Json<JobReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let preset = presets::get(&req.preset).ok_or((StatusCode::BAD_REQUEST, "unknown preset".into()))?;
    let input = PathBuf::from(&req.input);
    if !input.is_file() { return Err((StatusCode::BAD_REQUEST, "input file not found".into())); }
    let spec = Spec::resolve(&preset, &req.overrides);
    let encoder = if req.encoder.is_empty() { "nvenc".to_string() } else { req.encoder.clone() };
    if req.quality == "vmaf" && !st.vmaf {
        return Err((StatusCode::BAD_REQUEST, "this ffmpeg has no libvmaf".into()));
    }

    let stem = input.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let id = Uuid::new_v4().to_string();
    let short = &id[..8];
    let output = st.out_dir.join(format!("{stem}_{}_{short}.mp4", preset.id));
    let cancel = Arc::new(AtomicBool::new(false));

    {
        let mut g = st.jobs.lock().unwrap();
        g.insert(id.clone(), Job {
            id: id.clone(), state: "queued".into(), percent: 0.0, message: "Queued".into(),
            input: input.to_string_lossy().into_owned(),
            output: output.to_string_lossy().into_owned(),
            preset: preset.id.to_string(), encoder: encoder.clone(), created_at: now(),
            size_bytes: 0, quality_metric: None, quality_score: None, error: None, log: Vec::new(),
        });
        let mut ids: Vec<(u64, String)> = g.values()
            .filter(|j| j.state != "running" && j.state != "queued")
            .map(|j| (j.created_at, j.id.clone())).collect();
        ids.sort();
        while g.len() > 100 {
            match ids.first() { Some((_, old)) => { let o = old.clone(); g.remove(&o); ids.remove(0); }, None => break }
        }
    }
    st.cancels.lock().unwrap().insert(id.clone(), cancel.clone());
    persist(&st);

    let st2 = st.clone();
    let jid = id.clone();
    let qual = req.quality.clone();
    tokio::spawn(async move {
        let permit = st2.sem.clone().acquire_owned().await;
        if cancel.load(Ordering::SeqCst) {
            let mut g = st2.jobs.lock().unwrap();
            if let Some(x) = g.get_mut(&jid) {
                x.state = "cancelled".into(); x.message = "Cancelled".into();
            }
            drop(g); persist(&st2); return;
        }
        {
            let mut g = st2.jobs.lock().unwrap();
            if let Some(x) = g.get_mut(&jid) { x.state = "running".into(); x.message = "Probing".into(); }
        }
        persist(&st2);

        let result = run_job(st2.clone(), jid.clone(), input, output, spec, encoder,
                             req.spoof, req.dovi, qual, cancel.clone()).await;
        {
            let mut g = st2.jobs.lock().unwrap();
            if let Some(x) = g.get_mut(&jid) {
                match result {
                    Ok(()) => { x.state = "done".into(); x.percent = 100.0; x.message = "Finished".into(); }
                    Err(e) => {
                        let m = format!("{e:#}");
                        if m.contains("cancelled") { x.state = "cancelled".into(); x.message = "Cancelled".into(); }
                        else { x.state = "error".into(); x.message = "Failed".into(); x.error = Some(m); }
                    }
                }
            }
        }
        st2.children.lock().unwrap().remove(&jid);
        st2.cancels.lock().unwrap().remove(&jid);
        persist(&st2);
        drop(permit);
    });

    Ok(Json(json!({ "id": id })))
}

async fn list_jobs(State(st): State<AppState>) -> Json<Vec<Job>> {
    let mut v: Vec<Job> = { let g = st.jobs.lock().unwrap(); g.values().cloned().collect() };
    v.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
    Json(v)
}

async fn job_status(
    State(st): State<AppState>, UrlPath(id): UrlPath<String>,
) -> Result<Json<Job>, (StatusCode, String)> {
    let g = st.jobs.lock().unwrap();
    let j = g.get(&id).ok_or((StatusCode::NOT_FOUND, "no such job".into()))?;
    Ok(Json(j.clone()))
}

async fn cancel_job(
    State(st): State<AppState>, UrlPath(id): UrlPath<String>,
) -> Result<StatusCode, (StatusCode, String)> {
    let state = {
        let g = st.jobs.lock().unwrap();
        g.get(&id).map(|j| j.state.clone()).ok_or((StatusCode::NOT_FOUND, "no such job".to_string()))?
    };
    if state != "running" && state != "queued" {
        return Err((StatusCode::CONFLICT, "job is not active".into()));
    }
    if let Some(c) = st.cancels.lock().unwrap().get(&id) { c.store(true, Ordering::SeqCst); }
    let pid = st.children.lock().unwrap().get(&id).copied();
    if let Some(p) = pid {
        if p > 1 { unsafe { libc::kill(-(p as i32), libc::SIGKILL); } }
    }
    set_msg(&st.jobs, &id, "Cancelling");
    Ok(StatusCode::NO_CONTENT)
}

async fn job_file(
    State(st): State<AppState>, UrlPath(id): UrlPath<String>,
) -> Result<Response, (StatusCode, String)> {
    let path = {
        let g = st.jobs.lock().unwrap();
        let j = g.get(&id).ok_or((StatusCode::NOT_FOUND, "no such job".to_string()))?;
        if j.state != "done" { return Err((StatusCode::CONFLICT, "not finished".into())); }
        PathBuf::from(&j.output)
    };
    let bytes = tokio::fs::read(&path).await.map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
    Response::builder()
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))
        .body(axum::body::Body::from(bytes))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
        .map(IntoResponse::into_response)
}

async fn reveal(
    State(st): State<AppState>, Json(req): Json<RevealReq>,
) -> Result<StatusCode, (StatusCode, String)> {
    let p = std::fs::canonicalize(&req.path).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    if !p.starts_with(&st.home) { return Err((StatusCode::FORBIDDEN, "outside home".into())); }
    let dir = p.parent().unwrap_or(st.home.as_path());
    tokio::process::Command::new("xdg-open").arg(dir)
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .spawn().map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn look_preview(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Response, (StatusCode, String)> {
    let path = q.get("path").ok_or((StatusCode::BAD_REQUEST, "path required".into()))?;
    let p = PathBuf::from(path);
    if !p.starts_with(&st.home) { return Err((StatusCode::FORBIDDEN, "outside home".into())); }
    if !p.is_file() { return Err((StatusCode::BAD_REQUEST, "not a file".into())); }
    let gf = |k: &str, d: f64| q.get(k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(d);
    let gu = |k: &str, d: u32| q.get(k).and_then(|v| v.parse::<u32>().ok()).unwrap_or(d);
    let ov = Overrides {
        width: Some(gu("w", 2160)), height: Some(gu("h", 3840)), fps: Some(gu("fps", 30)),
        fit: Some(q.get("fit").cloned().unwrap_or_else(|| "pad".into())),
        sat: Some(gf("sat", 1.0)), con: Some(gf("con", 1.0)), gam: Some(gf("gam", 1.0)),
        ..Default::default()
    };
    let preset = presets::get("tiktok").ok_or((StatusCode::INTERNAL_SERVER_ERROR, "preset".into()))?;
    let spec = Spec::resolve(&preset, &ov);
    let vf = format!("{}{},scale=480:-2", engine::geometry(&spec, "yuv420p"), engine::look(&spec));
    let out = tokio::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-y", "-v", "error", "-ss", "0", "-i"])
        .arg(&p)
        .args(["-vf", &vf, "-frames:v", "1", "-c:v", "mjpeg", "-f", "image2", "pipe:1"])
        .output().await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if !out.status.success() {
        return Err((StatusCode::INTERNAL_SERVER_ERROR, String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    Response::builder()
        .header(header::CONTENT_TYPE, "image/jpeg")
        .header(header::CACHE_CONTROL, "no-store")
        .body(axum::body::Body::from(out.stdout))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
        .map(IntoResponse::into_response)
}

async fn look_clip(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Response, (StatusCode, String)> {
    let path = q.get("path").ok_or((StatusCode::BAD_REQUEST, "path required".into()))?;
    let p = PathBuf::from(path);
    if !p.starts_with(&st.home) { return Err((StatusCode::FORBIDDEN, "outside home".into())); }
    if !p.is_file() { return Err((StatusCode::BAD_REQUEST, "not a file".into())); }
    let gf = |k: &str, d: f64| q.get(k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(d);
    let gu = |k: &str, d: u32| q.get(k).and_then(|v| v.parse::<u32>().ok()).unwrap_or(d);
    let ov = Overrides {
        width: Some(gu("w", 2160)), height: Some(gu("h", 3840)), fps: Some(gu("fps", 30)),
        fit: Some(q.get("fit").cloned().unwrap_or_else(|| "pad".into())),
        sat: Some(gf("sat", 1.0)), con: Some(gf("con", 1.0)), gam: Some(gf("gam", 1.0)),
        ..Default::default()
    };
    let preset = presets::get("tiktok").ok_or((StatusCode::INTERNAL_SERVER_ERROR, "preset".into()))?;
    let spec = Spec::resolve(&preset, &ov);
    let vf = format!("{}{},scale=480:-2", engine::geometry(&spec, "yuv420p"), engine::look(&spec));
    let meta = tokio::fs::metadata(&p).await.map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    let mt = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hasher.write(path.as_bytes());
    hasher.write_u64(meta.len());
    hasher.write_u64(mt);
    for k in ["w", "h", "fps", "fit", "sat", "con", "gam"] {
        hasher.write(q.get(k).map(|s| s.as_str()).unwrap_or("").as_bytes());
    }
    let key = format!("{:016x}", hasher.finish());
    let cache_dir = st.home.join(".cache/revoad/preview");
    let _ = tokio::fs::create_dir_all(&cache_dir).await;
    let cache_file = cache_dir.join(format!("{key}.mp4"));
    if let Ok(bytes) = tokio::fs::read(&cache_file).await {
        return Response::builder()
            .header(header::CONTENT_TYPE, "video/mp4")
            .header(header::CACHE_CONTROL, "no-store")
            .body(axum::body::Body::from(bytes))
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
            .map(IntoResponse::into_response);
    }
    let out = tokio::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-y", "-v", "error", "-ss", "0", "-t", "12", "-i"])
        .arg(&p)
        .args(["-vf", &vf, "-c:v", "libx264", "-preset", "veryfast", "-crf", "23",
               "-pix_fmt", "yuv420p", "-an", "-movflags", "+faststart"])
        .arg(&cache_file)
        .output().await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if !out.status.success() {
        return Err((StatusCode::INTERNAL_SERVER_ERROR, String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    let bytes = tokio::fs::read(&cache_file).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Response::builder()
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::CACHE_CONTROL, "no-store")
        .body(axum::body::Body::from(bytes))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
        .map(IntoResponse::into_response)
}
