use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolInstallProgress {
    pub stage: String, // "checking" | "downloading" | "extracting" | "verifying" | "done" | "error"
    pub message: String,
    pub percent: f64,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub version: String,
}

pub fn emit_progress(app: &AppHandle, event: &str, payload: ToolInstallProgress) {
    let _ = app.emit(event, payload);
}

pub fn app_bin_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let data_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| format!("Не вдалося визначити локальну папку додатку: {}", e))?;
    Ok(data_dir.join("bin"))
}

pub fn cleanup_file(path: &Path) {
    let _ = fs::remove_file(path);
}

pub fn set_executable_if_unix(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Не вдалося надати права на виконання: {}", e))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub fn is_trusted_github_url(url: &reqwest::Url) -> bool {
    if url.scheme() != "https" {
        return false;
    }
    match url.host_str() {
        Some(host) => host == "github.com" || host.ends_with(".githubusercontent.com"),
        None => false,
    }
}

pub fn build_trusted_client() -> Result<reqwest::Client, String> {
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

pub fn build_no_redirect_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("yt-downloader")
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("Не вдалося ініціалізувати HTTP-клієнт: {}", e))
}

pub async fn fetch_expected_sha256(
    client: &reqwest::Client,
    sums_url: &str,
    asset_name: &str,
) -> Result<String, String> {
    let resp = client
        .get(sums_url)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("Не вдалося завантажити контрольні суми: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!(
            "Не вдалося отримати контрольні суми: HTTP {}",
            resp.status()
        ));
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Помилка читання файлу контрольних сум: {}", e))?;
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
        "У файлі контрольних сум не знайдено запис для {}",
        asset_name
    ))
}

/// Downloads `url` to `part_path`, emits throttled progress events, and verifies SHA-256.
pub async fn download_and_verify_sha256(
    app: &AppHandle,
    event_name: &str,
    client: &reqwest::Client,
    url: &str,
    part_path: &Path,
    expected_sha256: &str,
    downloading_message: &str,
    verifying_message: &str,
    version: &str,
) -> Result<u64, String> {
    if let Some(parent) = part_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Не вдалося створити робочу папку: {}", e))?;
    }
    cleanup_file(part_path);

    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Помилка завантаження: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!(
            "Помилка завантаження з GitHub: HTTP {}",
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
        let file = fs::File::create(part_path)
            .map_err(|e| format!("Не вдалося створити тимчасовий файл: {}", e))?;
        let mut writer = BufWriter::new(file);

        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    if let Err(e) = writer.write_all(&chunk) {
                        drop(writer);
                        cleanup_file(part_path);
                        return Err(format!("Помилка запису файлу: {}", e));
                    }
                    hasher.update(&chunk);
                    downloaded_bytes += chunk.len() as u64;

                    if downloaded_bytes - last_reported_bytes >= 524_288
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
                            event_name,
                            ToolInstallProgress {
                                stage: "downloading".to_string(),
                                message: downloading_message.to_string(),
                                percent,
                                downloaded_bytes,
                                total_bytes,
                                version: version.to_string(),
                            },
                        );
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    drop(writer);
                    cleanup_file(part_path);
                    return Err(format!("Збій під час завантаження: {}", e));
                }
            }
        }

        if let Err(e) = writer.flush() {
            drop(writer);
            cleanup_file(part_path);
            return Err(format!("Не вдалося зберегти завантажений файл: {}", e));
        }
    }

    if downloaded_bytes == 0 {
        cleanup_file(part_path);
        return Err("Завантажений файл порожній".to_string());
    }

    emit_progress(
        app,
        event_name,
        ToolInstallProgress {
            stage: "verifying".to_string(),
            message: verifying_message.to_string(),
            percent: 100.0,
            downloaded_bytes,
            total_bytes,
            version: version.to_string(),
        },
    );

    let actual_sha256: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect();

    if actual_sha256 != expected_sha256 {
        cleanup_file(part_path);
        return Err(format!(
            "Перевірку цілісності SHA-256 не пройдено! Очікувалось {}, отримано {}",
            expected_sha256, actual_sha256
        ));
    }

    Ok(downloaded_bytes)
}
