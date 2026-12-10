use crate::installer::{
    app_bin_dir, build_trusted_client, cleanup_file, download_and_verify_sha256, emit_progress,
    fetch_expected_sha256, set_executable_if_unix, ToolInstallProgress,
};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

const OFFICIAL_FFMPEG_REPO: &str = "https://github.com/yt-dlp/FFmpeg-Builds";
const PROGRESS_EVENT: &str = "ffmpeg-install-progress";

pub fn managed_ffmpeg_path(app: &AppHandle) -> Result<PathBuf, String> {
    let bin_dir = app_bin_dir(app)?;

    #[cfg(target_os = "windows")]
    let file_name = "ffmpeg.exe";
    #[cfg(not(target_os = "windows"))]
    let file_name = "ffmpeg";

    Ok(bin_dir.join(file_name))
}

fn format_ffmpeg_version(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("ffmpeg version ") {
        rest.split_whitespace().next().unwrap_or(trimmed).to_string()
    } else {
        trimmed.to_string()
    }
}

/// Verifies that an ffmpeg binary executes cleanly and reports a non-empty version.
pub fn verify_ffmpeg_binary(program: &str) -> (bool, String) {
    let (ok, raw_version) = crate::check_binary(program, "-version");
    if ok && !raw_version.trim().is_empty() {
        (true, format_ffmpeg_version(&raw_version))
    } else {
        (false, String::new())
    }
}

/// Resolves an already-installed ffmpeg binary (managed app copy first, then system PATH).
pub fn resolve_ffmpeg_binary(app: &AppHandle) -> Option<(String, String, &'static str)> {
    if let Ok(managed_path) = managed_ffmpeg_path(app) {
        if managed_path.is_file() {
            let path_str = managed_path.to_string_lossy().to_string();
            let (ok, version) = verify_ffmpeg_binary(&path_str);
            if ok {
                return Some((path_str, version, "managed"));
            }
        }
    }

    let (ok, version) = verify_ffmpeg_binary("ffmpeg");
    if ok {
        return Some(("ffmpeg".to_string(), version, "system"));
    }

    None
}

fn target_asset_name() -> Result<&'static str, String> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;

    match (os, arch) {
        ("windows", "x86_64") => Ok("ffmpeg-master-latest-win64-gpl.zip"),
        ("windows", "x86") => Ok("ffmpeg-master-latest-win32-gpl.zip"),
        ("windows", "aarch64") => Ok("ffmpeg-master-latest-winarm64-gpl.zip"),
        ("linux", "x86_64") => Ok("ffmpeg-master-latest-linux64-gpl.tar.xz"),
        ("linux", "aarch64") => Ok("ffmpeg-master-latest-linuxarm64-gpl.tar.xz"),
        _ => Err(format!(
            "Автоматичне встановлення ffmpeg не підтримується для платформи {}-{}",
            os, arch
        )),
    }
}

fn match_bin_tool_name(archive_entry_path: &str) -> Option<&'static str> {
    let normalized = archive_entry_path.replace('\\', "/");

    #[cfg(target_os = "windows")]
    let targets = [
        ("bin/ffmpeg.exe", "ffmpeg.exe"),
        ("bin/ffprobe.exe", "ffprobe.exe"),
    ];
    #[cfg(not(target_os = "windows"))]
    let targets = [("bin/ffmpeg", "ffmpeg"), ("bin/ffprobe", "ffprobe")];

    for (suffix, out_name) in targets {
        if normalized == suffix || normalized.ends_with(&format!("/{}", suffix)) {
            return Some(out_name);
        }
    }
    None
}

fn install_extracted_entry<R: std::io::Read>(
    reader: &mut R,
    bin_dir: &Path,
    out_name: &str,
) -> Result<(), String> {
    let part_path = bin_dir.join(format!("{}.part", out_name));
    let final_path = bin_dir.join(out_name);
    cleanup_file(&part_path);

    {
        let mut out_file = fs::File::create(&part_path)
            .map_err(|e| format!("Не вдалося створити {}: {}", out_name, e))?;
        if let Err(e) = std::io::copy(reader, &mut out_file) {
            drop(out_file);
            cleanup_file(&part_path);
            return Err(format!("Помилка розпакування {}: {}", out_name, e));
        }
    }

    if let Err(e) = set_executable_if_unix(&part_path) {
        cleanup_file(&part_path);
        return Err(e);
    }

    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }

    fs::rename(&part_path, &final_path).map_err(|e| {
        cleanup_file(&part_path);
        format!("Не вдалося встановити {}: {}", out_name, e)
    })
}

#[cfg(target_os = "windows")]
fn extract_ffmpeg_archive(archive_path: &Path, bin_dir: &Path) -> Result<(), String> {
    let file = fs::File::open(archive_path)
        .map_err(|e| format!("Не вдалося відкрити архів ffmpeg: {}", e))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("Некоректний ZIP-архів ffmpeg: {}", e))?;

    let mut found_ffmpeg = false;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Помилка читання запису архіву ffmpeg: {}", e))?;
        if !entry.is_file() {
            continue;
        }
        if let Some(out_name) = match_bin_tool_name(entry.name()) {
            install_extracted_entry(&mut entry, bin_dir, out_name)?;
            if out_name == "ffmpeg.exe" {
                found_ffmpeg = true;
            }
        }
    }

    if !found_ffmpeg {
        return Err("В архіві не знайдено виконуваний файл ffmpeg.exe".to_string());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn extract_ffmpeg_archive(archive_path: &Path, bin_dir: &Path) -> Result<(), String> {
    let file = fs::File::open(archive_path)
        .map_err(|e| format!("Не вдалося відкрити архів ffmpeg: {}", e))?;
    let decoder = xz2::read::XzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);

    let entries = archive
        .entries()
        .map_err(|e| format!("Некоректний tar.xz-архів ffmpeg: {}", e))?;

    let mut found_ffmpeg = false;
    for entry_res in entries {
        let mut entry = entry_res.map_err(|e| format!("Помилка читання запису tar.xz: {}", e))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path_str = entry
            .path()
            .map_err(|e| format!("Помилка шляху в архіві ffmpeg: {}", e))?
            .to_string_lossy()
            .to_string();

        if let Some(out_name) = match_bin_tool_name(&path_str) {
            install_extracted_entry(&mut entry, bin_dir, out_name)?;
            if out_name == "ffmpeg" {
                found_ffmpeg = true;
            }
        }
    }

    if !found_ffmpeg {
        return Err("В архіві не знайдено виконуваний файл ffmpeg".to_string());
    }
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn extract_ffmpeg_archive(_archive_path: &Path, _bin_dir: &Path) -> Result<(), String> {
    Err("Автоматичне розпакування архіву ffmpeg не підтримується на цій ОС".to_string())
}

/// Ensures a verified ffmpeg binary is available, automatically downloading it from
/// official yt-dlp/FFmpeg-Builds GitHub releases if missing (or updating when `force` is true).
pub async fn ensure_ffmpeg(
    app: &AppHandle,
    state: &crate::AppState,
    force: bool,
) -> Result<(String, String, &'static str), String> {
    let _guard = state.ffmpeg_install_lock.lock().await;

    if !force {
        if let Some(resolved) = resolve_ffmpeg_binary(app) {
            return Ok(resolved);
        }
    }

    let result: Result<(String, String, &'static str), String> = async {
        emit_progress(
            app,
            PROGRESS_EVENT,
            ToolInstallProgress {
                stage: "checking".to_string(),
                message: "Перевірка офіційної збірки ffmpeg на GitHub...".to_string(),
                percent: 0.0,
                downloaded_bytes: 0,
                total_bytes: 0,
                version: String::new(),
            },
        );

        let asset_name = target_asset_name()?;
        let target_path = managed_ffmpeg_path(app)?;
        let bin_dir = target_path
            .parent()
            .ok_or_else(|| "Некоректний шлях встановлення ffmpeg".to_string())?
            .to_path_buf();

        let trusted = build_trusted_client()?;
        let sums_url = format!("{}/releases/download/latest/checksums.sha256", OFFICIAL_FFMPEG_REPO);
        let expected_sha256 = fetch_expected_sha256(&trusted, &sums_url, asset_name).await?;

        let archive_part_path = bin_dir.join(format!("{}.part", asset_name));
        let download_url = format!("{}/releases/download/latest/{}", OFFICIAL_FFMPEG_REPO, asset_name);

        let downloaded_bytes = download_and_verify_sha256(
            app,
            PROGRESS_EVENT,
            &trusted,
            &download_url,
            &archive_part_path,
            &expected_sha256,
            "Завантаження ffmpeg з офіційного yt-dlp/FFmpeg-Builds...",
            "Перевірка SHA-256 контрольної суми архіву ffmpeg...",
            "",
        )
        .await?;

        emit_progress(
            app,
            PROGRESS_EVENT,
            ToolInstallProgress {
                stage: "extracting".to_string(),
                message: "Розпакування ffmpeg та ffprobe...".to_string(),
                percent: 100.0,
                downloaded_bytes,
                total_bytes: downloaded_bytes,
                version: String::new(),
            },
        );

        let archive_clone = archive_part_path.clone();
        let bin_dir_clone = bin_dir.clone();
        let extract_res = tauri::async_runtime::spawn_blocking(move || {
            let res = extract_ffmpeg_archive(&archive_clone, &bin_dir_clone);
            cleanup_file(&archive_clone);
            res
        })
        .await
        .map_err(|e| format!("Помилка задачі розпакування ffmpeg: {}", e))?;

        extract_res?;

        let target_str = target_path.to_string_lossy().to_string();
        let (ok, actual_version) = verify_ffmpeg_binary(&target_str);
        if !ok {
            cleanup_file(&target_path);
            return Err("Встановлений ffmpeg не пройшов перевірку запуску (-version)".to_string());
        }

        emit_progress(
            app,
            PROGRESS_EVENT,
            ToolInstallProgress {
                stage: "done".to_string(),
                message: format!("ffmpeg {} успішно встановлено та перевірено", actual_version),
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
