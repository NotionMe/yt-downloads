use crate::installer::{
    app_bin_dir, build_no_redirect_client, build_trusted_client, cleanup_file,
    download_and_verify_sha256, emit_progress, fetch_expected_sha256, set_executable_if_unix,
    ToolInstallProgress,
};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;
use tauri::AppHandle;

const OFFICIAL_REPO_BASE: &str = "https://github.com/yt-dlp/yt-dlp";
const PROGRESS_EVENT: &str = "yt-dlp-install-progress";

pub fn managed_yt_dlp_path(app: &AppHandle) -> Result<PathBuf, String> {
    let bin_dir = app_bin_dir(app)?;

    #[cfg(target_os = "windows")]
    let file_name = "yt-dlp.exe";
    #[cfg(not(target_os = "windows"))]
    let file_name = "yt-dlp";

    Ok(bin_dir.join(file_name))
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
            PROGRESS_EVENT,
            ToolInstallProgress {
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

        if force && target_path.is_file() {
            let target_str = target_path.to_string_lossy().to_string();
            let (ok, current_ver) = verify_yt_dlp_binary(&target_str);
            if ok && current_ver.trim() == tag.trim() {
                emit_progress(
                    app,
                    PROGRESS_EVENT,
                    ToolInstallProgress {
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

        let sums_url = format!("{}/releases/download/{}/SHA2-256SUMS", OFFICIAL_REPO_BASE, tag);
        let expected_sha256 = fetch_expected_sha256(&trusted, &sums_url, asset_name).await?;

        let parent_dir = target_path
            .parent()
            .ok_or_else(|| "Некоректний шлях встановлення yt-dlp".to_string())?;
        let part_path = parent_dir.join(format!("{}.part", asset_name));
        let download_url = format!("{}/releases/download/{}/{}", OFFICIAL_REPO_BASE, tag, asset_name);

        let downloaded_bytes = download_and_verify_sha256(
            app,
            PROGRESS_EVENT,
            &trusted,
            &download_url,
            &part_path,
            &expected_sha256,
            &format!("Завантаження yt-dlp {} з GitHub...", tag),
            "Перевірка SHA-256 контрольної суми та запуску...",
            &tag,
        )
        .await?;

        if let Err(e) = set_executable_if_unix(&part_path) {
            cleanup_file(&part_path);
            return Err(e);
        }

        if target_path.exists() {
            let _ = fs::remove_file(&target_path);
        }

        if let Err(e) = fs::rename(&part_path, &target_path) {
            cleanup_file(&part_path);
            return Err(format!("Не вдалося встановити файл yt-dlp: {}", e));
        }

        let target_str = target_path.to_string_lossy().to_string();
        let (ok, actual_version) = verify_yt_dlp_binary(&target_str);
        if !ok {
            cleanup_file(&target_path);
            return Err("Встановлений yt-dlp не пройшов перевірку запуску (--version)".to_string());
        }

        emit_progress(
            app,
            PROGRESS_EVENT,
            ToolInstallProgress {
                stage: "done".to_string(),
                message: format!("yt-dlp {} успішно встановлено та перевірено", actual_version),
                percent: 100.0,
                downloaded_bytes,
                total_bytes: downloaded_bytes,
                version: actual_version.clone(),
            },
        );

        Ok((target_str, actual_version, "managed"))
    }
    .await;

    if let Err(ref err) = result {
        emit_progress(
            app,
            PROGRESS_EVENT,
            ToolInstallProgress {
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
