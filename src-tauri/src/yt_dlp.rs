use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const OFFICIAL_REPO_BASE: &str = "https://github.com/yt-dlp/yt-dlp";
const PROGRESS_EVENT: &str = "yt-dlp-install-progress";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YtDlpInstallProgress {
    pub stage: String, // "checking" | "downloading" | "verifying" | "done" | "error"
    pub message: String,
    pub percent: f64,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub version: String,
}

fn emit_progress(app: &AppHandle, payload: YtDlpInstallProgress) {
    let _ = app.emit(PROGRESS_EVENT, payload);
}

pub fn managed_yt_dlp_path(app: &AppHandle) -> Result<PathBuf, String> {
    let data_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| format!("Не вдалося визначити локальну папку додатку: {}", e))?;

    #[cfg(target_os = "windows")]
    let file_name = "yt-dlp.exe";
    #[cfg(not(target_os = "windows"))]
    let file_name = "yt-dlp";

    Ok(data_dir.join("bin").join(file_name))
}

/// Verifies that a yt-dlp binary executes cleanly and reports a non-empty version.
pub fn verify_yt_dlp_binary(program: &str) -> (bool, String) {
    let (ok, version) = crate::check_binary(program, "--version");
    if ok && !version.trim().is_empty() {
        (true, version)
    } else {
        (false, String::new())
    }
}

/// Resolves an already-installed yt-dlp binary (managed app copy first, then system PATH).
pub fn resolve_yt_dlp_binary(app: &AppHandle) -> Option<(String, String, &'static str)> {
    if let Ok(managed_path) = managed_yt_dlp_path(app) {
        if managed_path.is_file() {
            let path_str = managed_path.to_string_lossy().to_string();
            let (ok, version) = verify_yt_dlp_binary(&path_str);
            if ok {
                return Some((path_str, version, "managed"));
            }
        }
    }

    let (ok, version) = verify_yt_dlp_binary("yt-dlp");
    if ok {
        return Some(("yt-dlp".to_string(), version, "system"));
    }

    None
}

fn target_asset_name() -> Result<&'static str, String> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;

    match (os, arch) {
        ("windows", "x86_64") => Ok("yt-dlp.exe"),
        ("windows", "x86") => Ok("yt-dlp_x86.exe"),
        ("windows", "aarch64") => Ok("yt-dlp_arm64.exe"),
        ("linux", "x86_64") => {
            if cfg!(target_env = "musl") {
                Ok("yt-dlp_musllinux")
            } else {
                Ok("yt-dlp_linux")
            }
        }
        ("linux", "aarch64") => {
            if cfg!(target_env = "musl") {
                Ok("yt-dlp_musllinux_aarch64")
            } else {
                Ok("yt-dlp_linux_aarch64")
            }
        }
        ("macos", _) => Ok("yt-dlp_macos"),
        _ => Err(format!(
            "Автоматичне встановлення yt-dlp не підтримується для платформи {}-{}",
            os, arch
        )),
    }
}

fn is_trusted_github_url(url: &reqwest::Url) -> bool {
    if url.scheme() != "https" {
        return false;
    }
    match url.host_str() {
        Some(host) => host == "github.com" || host.ends_with(".githubusercontent.com"),
        None => false,
    }
}

fn build_trusted_client() -> Result<reqwest::Client, String> {
    let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() > 5 {
            return attempt.error("Забагато перенаправлень під час завантаження");
        }
        if !is_trusted_github_url(attempt.url()) {
            return attempt.error("Відхилено перенаправлення за межі офіційного джерела GitHub");
        }
        attempt.follow()
    });

    reqwest::Client::builder()
        .user_agent("yt-downloader")
        .connect_timeout(Duration::from_secs(15))
        .redirect(redirect_policy)
        .build()
        .map_err(|e| format!("Не вдалося ініціалізувати HTTP-клієнт: {}", e))
}

fn build_no_redirect_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("yt-downloader")
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("Не вдалося ініціалізувати HTTP-клієнт: {}", e))
}

fn extract_tag_from_release_url(url_str: &str) -> Option<String> {
    let prefix = "https://github.com/yt-dlp/yt-dlp/releases/tag/";
    let tag = url_str.strip_prefix(prefix)?.split(['?', '#']).next()?.trim();
    let valid = !tag.is_empty()
        && tag.len() <= 64
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_');
    if valid {
        Some(tag.to_string())
    } else {
        None
    }
}

async fn resolve_latest_tag(
    no_redirect: &reqwest::Client,
    trusted: &reqwest::Client,
) -> Result<String, String> {
    let latest_url = format!("{}/releases/latest", OFFICIAL_REPO_BASE);

    if let Ok(head_resp) = no_redirect
        .head(&latest_url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
    {
        if head_resp.status().is_redirection() {
            if let Some(loc) = head_resp.headers().get(reqwest::header::LOCATION) {
                if let Ok(loc_str) = loc.to_str() {
                    if let Some(tag) = extract_tag_from_release_url(loc_str) {
                        return Ok(tag);
                    }
                }
            }
        }
    }

    let resp = trusted
        .get(&latest_url)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("Не вдалося зв'язатися з GitHub для перевірки yt-dlp: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!(
            "GitHub повернув помилку під час перевірки релізу yt-dlp: HTTP {}",
            resp.status()
        ));
    }

    extract_tag_from_release_url(resp.url().as_str())
        .ok_or_else(|| "Не вдалося визначити версію останнього релізу yt-dlp".to_string())
}

async fn fetch_expected_sha256(
    client: &reqwest::Client,
    tag: &str,
    asset_name: &str,
) -> Result<String, String> {
    let sums_url = format!("{}/releases/download/{}/SHA2-256SUMS", OFFICIAL_REPO_BASE, tag);
    let resp = client
        .get(&sums_url)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("Не вдалося завантажити SHA2-256SUMS: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!(
            "Не вдалося отримати контрольні суми SHA2-256SUMS: HTTP {}",
            resp.status()
        ));
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Помилка читання SHA2-256SUMS: {}", e))?;
    let content = String::from_utf8_lossy(&bytes);

    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(raw_name) = parts.next() else {
            continue;
        };
        let clean_name = raw_name.trim_start_matches('*');
        if clean_name == asset_name {
            let is_valid_hex = hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit());
            if !is_valid_hex {
                return Err(format!(
                    "Отримано некоректну SHA-256 контрольну суму для {}",
                    asset_name
                ));
            }
            return Ok(hash.to_ascii_lowercase());
        }
    }

    Err(format!(
        "У файлі SHA2-256SUMS не знайдено запис для {}",
        asset_name
    ))
}

fn cleanup_file(path: &Path) {
    let _ = fs::remove_file(path);
}

async fn download_and_verify(
    app: &AppHandle,
    client: &reqwest::Client,
    tag: &str,
    asset_name: &str,
    expected_sha256: &str,
    target_path: &Path,
) -> Result<String, String> {
    let parent_dir = target_path
        .parent()
        .ok_or_else(|| "Некоректний шлях встановлення yt-dlp".to_string())?;
    fs::create_dir_all(parent_dir)
        .map_err(|e| format!("Не вдалося створити папку для yt-dlp: {}", e))?;

    let part_path = parent_dir.join(format!("{}.part", asset_name));
    cleanup_file(&part_path);

    let download_url = format!("{}/releases/download/{}/{}", OFFICIAL_REPO_BASE, tag, asset_name);

    let mut resp = client
        .get(&download_url)
        .send()
        .await
        .map_err(|e| format!("Помилка завантаження yt-dlp: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!(
            "Помилка завантаження yt-dlp з GitHub: HTTP {}",
            resp.status()
        ));
    }

    if !is_trusted_github_url(resp.url()) {
        return Err("Завантаження перервано: неперевірене джерело файлу".to_string());
    }

    let total_bytes = resp.content_length().unwrap_or(0);
    let mut downloaded_bytes: u64 = 0;
    let mut last_reported_bytes: u64 = 0;
    let mut hasher = Sha256::new();

    {
        let file = fs::File::create(&part_path)
            .map_err(|e| format!("Не вдалося створити тимчасовий файл yt-dlp: {}", e))?;
        let mut writer = BufWriter::new(file);

        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    if let Err(e) = writer.write_all(&chunk) {
                        drop(writer);
                        cleanup_file(&part_path);
                        return Err(format!("Помилка запису файлу yt-dlp: {}", e));
                    }
                    hasher.update(&chunk);
                    downloaded_bytes += chunk.len() as u64;

                    if downloaded_bytes - last_reported_bytes >= 262_144
                        || (total_bytes > 0 && downloaded_bytes == total_bytes)
                    {
                        last_reported_bytes = downloaded_bytes;
                        let percent = if total_bytes > 0 {
                            (downloaded_bytes as f64 / total_bytes as f64) * 100.0
                        } else {
                            0.0
                        };
                        emit_progress(
                            app,
                            YtDlpInstallProgress {
                                stage: "downloading".to_string(),
                                message: format!("Завантаження yt-dlp {} з GitHub...", tag),
                                percent,
                                downloaded_bytes,
                                total_bytes,
                                version: tag.to_string(),
                            },
                        );
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    drop(writer);
                    cleanup_file(&part_path);
                    return Err(format!("Збій під час завантаження yt-dlp: {}", e));
                }
            }
        }

        if let Err(e) = writer.flush() {
            drop(writer);
            cleanup_file(&part_path);
            return Err(format!("Не вдалося зберегти файл yt-dlp: {}", e));
        }
    }

    if downloaded_bytes == 0 {
        cleanup_file(&part_path);
        return Err("Завантажений файл yt-dlp порожній".to_string());
    }

    emit_progress(
        app,
        YtDlpInstallProgress {
            stage: "verifying".to_string(),
            message: "Перевірка SHA-256 контрольної суми та запуску...".to_string(),
            percent: 100.0,
            downloaded_bytes,
            total_bytes,
            version: tag.to_string(),
        },
    );

    let actual_sha256: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect();

    if actual_sha256 != expected_sha256 {
        cleanup_file(&part_path);
        return Err(format!(
            "Перевірку цілісності SHA-256 не пройдено! Очікувалось {}, отримано {}",
            expected_sha256, actual_sha256
        ));
    }

    #[cfg(unix)]
    {
        if let Err(e) = fs::set_permissions(&part_path, fs::Permissions::from_mode(0o755)) {
            cleanup_file(&part_path);
            return Err(format!("Не вдалося надати права на виконання yt-dlp: {}", e));
        }
    }

    // Replace existing binary if present (Windows rename fails when destination is locked/exists in some setups)
    if target_path.exists() {
        let _ = fs::remove_file(target_path);
    }

    if let Err(e) = fs::rename(&part_path, target_path) {
        cleanup_file(&part_path);
        return Err(format!("Не вдалося встановити файл yt-dlp: {}", e));
    }

    let target_str = target_path.to_string_lossy().to_string();
    let (ok, actual_version) = verify_yt_dlp_binary(&target_str);
    if !ok {
        cleanup_file(target_path);
        return Err("Встановлений yt-dlp не пройшов перевірку запуску (--version)".to_string());
    }

    emit_progress(
        app,
        YtDlpInstallProgress {
            stage: "done".to_string(),
            message: format!("yt-dlp {} успішно встановлено та перевірено", actual_version),
            percent: 100.0,
            downloaded_bytes,
            total_bytes,
            version: actual_version.clone(),
        },
    );

    Ok(actual_version)
}

/// Ensures a verified yt-dlp binary is available, automatically downloading it from
/// official GitHub releases if missing (or updating when `force` is true).
pub async fn ensure_yt_dlp(
    app: &AppHandle,
    state: &crate::AppState,
    force: bool,
) -> Result<(String, String, &'static str), String> {
    let _guard = state.yt_dlp_install_lock.lock().await;

    if !force {
        if let Some(resolved) = resolve_yt_dlp_binary(app) {
            return Ok(resolved);
        }
    }

    let result: Result<(String, String, &'static str), String> = async {
        emit_progress(
            app,
            YtDlpInstallProgress {
                stage: "checking".to_string(),
                message: "Перевірка офіційного релізу yt-dlp на GitHub...".to_string(),
                percent: 0.0,
                downloaded_bytes: 0,
                total_bytes: 0,
                version: String::new(),
            },
        );

        let asset_name = target_asset_name()?;
        let target_path = managed_yt_dlp_path(app)?;
        let no_redirect = build_no_redirect_client()?;
        let trusted = build_trusted_client()?;

        let tag = resolve_latest_tag(&no_redirect, &trusted).await?;

        // Avoid redundant re-download if managed copy already matches the latest official release
        if force && target_path.is_file() {
            let target_str = target_path.to_string_lossy().to_string();
            let (ok, current_ver) = verify_yt_dlp_binary(&target_str);
            if ok && current_ver.trim() == tag.trim() {
                emit_progress(
                    app,
                    YtDlpInstallProgress {
                        stage: "done".to_string(),
                        message: format!("Вже встановлено актуальну версію yt-dlp {}", current_ver),
                        percent: 100.0,
                        downloaded_bytes: 0,
                        total_bytes: 0,
                        version: current_ver.clone(),
                    },
                );
                return Ok((target_str, current_ver, "managed"));
            }
        }

        let expected_sha256 = fetch_expected_sha256(&trusted, &tag, asset_name).await?;
        let installed_ver =
            download_and_verify(app, &trusted, &tag, asset_name, &expected_sha256, &target_path)
                .await?;

        Ok((
            target_path.to_string_lossy().to_string(),
            installed_ver,
            "managed",
        ))
    }
    .await;

    if let Err(ref err) = result {
        emit_progress(
            app,
            YtDlpInstallProgress {
                stage: "error".to_string(),
                message: err.clone(),
                percent: 0.0,
                downloaded_bytes: 0,
                total_bytes: 0,
                version: String::new(),
            },
        );
    }

    result
}
