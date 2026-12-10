import { useState, useEffect, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  CheckCircle2,
  DownloadCloud,
  Loader2,
  MonitorDown,
  RefreshCw,
  ShieldCheck,
  XCircle,
} from "lucide-react";

import UrlInput from "./components/UrlInput";
import MediaSelector from "./components/MediaSelector";
import ProgressBar from "./components/ProgressBar";
import type {
  VideoInfo,
  ProgressPayload,
  DependencyStatus,
  ToolInstallProgress,
  DownloadType,
} from "./types";

function formatBytes(bytes: number): string {
  if (!bytes || bytes <= 0) return "";
  const mb = bytes / (1024 * 1024);
  if (mb >= 1) return `${mb.toFixed(1)} МБ`;
  return `${(bytes / 1024).toFixed(0)} КБ`;
}

interface ToolInstallBannerProps {
  toolName: string;
  repoLabel: string;
  installing: boolean;
  progress: ToolInstallProgress | null;
  error: string | null;
  justInstalledVersion: string | null;
  onRetry: () => void;
  onDismissSuccess: () => void;
}

function ToolInstallBanner({
  toolName,
  repoLabel,
  installing,
  progress,
  error,
  justInstalledVersion,
  onRetry,
  onDismissSuccess,
}: ToolInstallBannerProps) {
  if (installing) {
    return (
      <div className="mb-4 rounded-2xl border border-blue-700/50 bg-blue-950/30 p-4">
        <div className="flex items-start gap-2.5 text-sm text-blue-200">
          <DownloadCloud size={18} className="mt-0.5 shrink-0 text-blue-400" />
          <div className="flex-1 space-y-2">
            <div className="flex items-center justify-between gap-2">
              <p className="font-semibold flex items-center gap-2">
                <Loader2 size={14} className="animate-spin text-blue-400" />
                <span>
                  {progress?.message || `Автоматичне встановлення ${toolName}...`}
                </span>
              </p>
              {progress && progress.total_bytes > 0 && (
                <span className="text-xs font-mono text-blue-300">
                  {progress.percent.toFixed(0)}%
                </span>
              )}
            </div>

            <div className="h-2 w-full overflow-hidden rounded-full bg-zinc-800">
              <div
                className={`h-full rounded-full bg-blue-500 transition-all duration-200 ${
                  !progress || progress.total_bytes === 0 || progress.stage === "extracting"
                    ? "animate-pulse"
                    : ""
                }`}
                style={{
                  width:
                    progress && progress.total_bytes > 0
                      ? `${Math.min(Math.max(progress.percent, 0), 100)}%`
                      : "100%",
                }}
              />
            </div>

            <div className="flex items-center justify-between text-xs text-blue-300/80">
              <span className="flex items-center gap-1">
                <ShieldCheck size={13} className="text-emerald-400" />
                Офіційний реліз GitHub ({repoLabel}) + перевірка SHA-256
              </span>
              {progress && progress.downloaded_bytes > 0 && (
                <span className="font-mono">
                  {formatBytes(progress.downloaded_bytes)}
                  {progress.total_bytes > 0
                    ? ` / ${formatBytes(progress.total_bytes)}`
                    : ""}
                </span>
              )}
            </div>
          </div>
        </div>
      </div>
    );
  }

  if (error) {
    return (
      <div className="mb-4 rounded-2xl border border-red-700/50 bg-red-950/30 p-4">
        <div className="flex items-start justify-between gap-3 text-sm text-red-200">
          <div className="flex items-start gap-2.5">
            <AlertTriangle size={18} className="mt-0.5 shrink-0 text-red-400" />
            <div>
              <p className="font-semibold">
                Не вдалося автоматично встановити {toolName}
              </p>
              <p className="mt-1 text-xs text-red-300/90">{error}</p>
            </div>
          </div>
          <button
            type="button"
            onClick={onRetry}
            className="shrink-0 rounded-lg border border-red-700/60 bg-red-900/40 px-3 py-1.5 text-xs font-medium text-red-100 hover:bg-red-800/60 transition"
          >
            Повторити
          </button>
        </div>
      </div>
    );
  }

  if (justInstalledVersion) {
    return (
      <div className="mb-4 flex items-center justify-between rounded-xl border border-emerald-700/40 bg-emerald-950/25 px-3.5 py-2.5 text-xs text-emerald-300">
        <div className="flex items-center gap-2">
          <CheckCircle2 size={15} className="shrink-0 text-emerald-400" />
          <span>
            <strong>
              {toolName} {justInstalledVersion}
            </strong>{" "}
            встановлено з офіційного GitHub ({repoLabel}) та перевірено (SHA-256).
          </span>
        </div>
        <button
          type="button"
          onClick={onDismissSuccess}
          className="ml-2 text-emerald-400 hover:text-emerald-200"
        >
          <XCircle size={15} />
        </button>
      </div>
    );
  }

  return null;
}

export default function App() {
  const [videoInfo, setVideoInfo] = useState<VideoInfo | null>(null);
  const [loading, setLoading] = useState(false);
  const [downloading, setDownloading] = useState(false);
  const [progress, setProgress] = useState<ProgressPayload | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [deps, setDeps] = useState<DependencyStatus | null>(null);
  const [installingYtDlp, setInstallingYtDlp] = useState(false);
  const [ytDlpProgress, setYtDlpProgress] = useState<ToolInstallProgress | null>(null);
  const [ytDlpInstallError, setYtDlpInstallError] = useState<string | null>(null);
  const [ytDlpJustInstalled, setYtDlpJustInstalled] = useState<string | null>(null);
  const [installingFfmpeg, setInstallingFfmpeg] = useState(false);
  const [ffmpegProgress, setFfmpegProgress] = useState<ToolInstallProgress | null>(null);
  const [ffmpegInstallError, setFfmpegInstallError] = useState<string | null>(null);
  const [ffmpegJustInstalled, setFfmpegJustInstalled] = useState<string | null>(null);
  const [defaultOutputDir, setDefaultOutputDir] = useState("");
  const [activeOutputDir, setActiveOutputDir] = useState("");

  const runInstallYtDlp = useCallback(async (force: boolean) => {
    setInstallingYtDlp(true);
    setYtDlpInstallError(null);
    setYtDlpJustInstalled(null);
    try {
      const updatedDeps = await invoke<DependencyStatus>("install_yt_dlp", { force });
      setDeps(updatedDeps);
      if (updatedDeps.yt_dlp) {
        setYtDlpJustInstalled(updatedDeps.yt_dlp_version);
      }
    } catch (e) {
      setYtDlpInstallError(String(e));
    } finally {
      setInstallingYtDlp(false);
    }
  }, []);

  const runInstallFfmpeg = useCallback(async (force: boolean) => {
    setInstallingFfmpeg(true);
    setFfmpegInstallError(null);
    setFfmpegJustInstalled(null);
    try {
      const updatedDeps = await invoke<DependencyStatus>("install_ffmpeg", { force });
      setDeps(updatedDeps);
      if (updatedDeps.ffmpeg) {
        setFfmpegJustInstalled(updatedDeps.ffmpeg_version);
      }
    } catch (e) {
      setFfmpegInstallError(String(e));
    } finally {
      setInstallingFfmpeg(false);
    }
  }, []);

  // Check dependencies, auto-install yt-dlp & ffmpeg if missing, and get default Downloads folder
  useEffect(() => {
    let active = true;

    const refreshDeps = () => {
      invoke<DependencyStatus>("check_dependencies")
        .then((status) => {
          if (active) setDeps(status);
        })
        .catch(() => {});
    };

    const unlistenYtDlp = listen<ToolInstallProgress>(
      "yt-dlp-install-progress",
      (event) => {
        if (!active) return;
        setYtDlpProgress(event.payload);
        if (event.payload.stage === "done") {
          refreshDeps();
        }
      }
    );

    const unlistenFfmpeg = listen<ToolInstallProgress>(
      "ffmpeg-install-progress",
      (event) => {
        if (!active) return;
        setFfmpegProgress(event.payload);
        if (event.payload.stage === "done") {
          refreshDeps();
        }
      }
    );

    invoke<DependencyStatus>("check_dependencies")
      .then((status) => {
        if (!active) return;
        setDeps(status);
        if (!status.yt_dlp) {
          runInstallYtDlp(false);
        }
        if (!status.ffmpeg) {
          runInstallFfmpeg(false);
        }
      })
      .catch(() => {});

    invoke<string>("get_default_download_dir")
      .then((dir) => {
        if (!active) return;
        setDefaultOutputDir(dir);
        setActiveOutputDir(dir);
      })
      .catch(() => {});

    return () => {
      active = false;
      unlistenYtDlp.then((fn) => fn());
      unlistenFfmpeg.then((fn) => fn());
    };
  }, [runInstallYtDlp, runInstallFfmpeg]);

  // Listen for download progress events
  useEffect(() => {
    const unlisten = listen<ProgressPayload>("download-progress", (event) => {
      setProgress(event.payload);
      if (
        event.payload.status === "done" ||
        event.payload.status === "error" ||
        event.payload.status === "cancelled"
      ) {
        setDownloading(false);
      }
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  const handleAnalyze = async (url: string) => {
    setLoading(true);
    setError(null);
    setVideoInfo(null);
    setProgress(null);
    try {
      const info = await invoke<VideoInfo>("get_video_info", {
        url,
        browser: "",
      });
      setVideoInfo(info);
    } catch (e) {
      const msg = String(e);
      if (msg.includes("Video unavailable") || msg.includes("Private video")) {
        setError(
          "Відео недоступне, приватне або видалене. Перевірте посилання або використайте опцію cookies у налаштуваннях."
        );
      } else {
        setError(msg);
      }
    } finally {
      setLoading(false);
    }
  };

  const handleSelectFolder = async (): Promise<string | null> => {
    const selected = await open({ directory: true, multiple: false });
    return selected as string | null;
  };

  const handleOpenFolder = async (dir?: string) => {
    try {
      const target = dir || activeOutputDir || defaultOutputDir;
      await invoke("open_folder", { path: target });
    } catch (e) {
      console.error("Failed to open folder:", e);
    }
  };

  const handleCancel = async () => {
    try {
      await invoke("cancel_download");
    } catch (e) {
      console.error("Failed to cancel download:", e);
    }
  };

  const handleReset = () => {
    setVideoInfo(null);
    setProgress(null);
    setError(null);
    setDownloading(false);
  };

  const handleDownload = async (
    videoFormatId: string,
    audioFormatId: string,
    outputDir: string,
    allAudio: boolean,
    browser: string,
    downloadType: DownloadType,
    fileFormat: string,
    overwrite: boolean,
    title: string
  ) => {
    if (!videoInfo) return;
    const finalDir = outputDir || defaultOutputDir;
    setActiveOutputDir(finalDir);
    setDownloading(true);
    setProgress({
      percent: 0,
      speed: "",
      eta: "",
      downloaded: "",
      total: "",
      status: "downloading",
    });
    setError(null);

    try {
      await invoke("download_video", {
        url: `https://www.youtube.com/watch?v=${videoInfo.id}`,
        title: title || videoInfo.title,
        videoFormatId,
        audioFormatId,
        outputDir: finalDir,
        allAudio,
        browser,
        downloadType,
        fileFormat,
        overwrite,
      });
    } catch (e) {
      const msg = String(e);
      if (!msg.includes("скасовано")) {
        setError(msg);
      }
      setDownloading(false);
    }
  };

  return (
    <div className="mx-auto max-w-2xl px-4 py-8">
      {/* Header */}
      <div className="mb-6 flex items-center justify-between gap-2">
        <div className="flex items-center gap-3">
          <div className="flex h-10 w-10 items-center justify-center rounded-xl bg-blue-600/20 text-blue-500 border border-blue-500/30">
            <MonitorDown size={24} />
          </div>
          <div>
            <h1 className="text-xl font-bold tracking-tight text-zinc-100">
              YT Downloader
            </h1>
            <p className="text-xs text-zinc-400">
              Швидке та зручне завантаження відео й аудіо
            </p>
          </div>
        </div>

        <div className="flex items-center gap-2">
          {deps?.yt_dlp && (
            <button
              type="button"
              onClick={() => runInstallYtDlp(true)}
              disabled={installingYtDlp || downloading || loading}
              title={`Перевірити та оновити yt-dlp (джерело: ${
                deps.yt_dlp_source === "managed" ? "вбудований (GitHub)" : "системний PATH"
              })`}
              className="hidden sm:flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-400 hover:text-zinc-200 hover:border-zinc-700 transition disabled:opacity-50 disabled:cursor-not-allowed"
            >
              <RefreshCw
                size={12}
                className={installingYtDlp ? "animate-spin text-blue-400" : ""}
              />
              <span>yt-dlp {deps.yt_dlp_version}</span>
            </button>
          )}

          {deps?.ffmpeg && (
            <button
              type="button"
              onClick={() => runInstallFfmpeg(true)}
              disabled={installingFfmpeg || downloading || loading}
              title={`Перевірити та оновити ffmpeg ${deps.ffmpeg_version} (джерело: ${
                deps.ffmpeg_source === "managed" ? "вбудований (GitHub)" : "системний PATH"
              })`}
              className="hidden sm:flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-zinc-900 px-2.5 py-1.5 text-xs text-zinc-400 hover:text-zinc-200 hover:border-zinc-700 transition disabled:opacity-50 disabled:cursor-not-allowed"
            >
              <RefreshCw
                size={12}
                className={installingFfmpeg ? "animate-spin text-blue-400" : ""}
              />
              <span>ffmpeg</span>
            </button>
          )}

          {defaultOutputDir && (
            <button
              type="button"
              onClick={() => handleOpenFolder(defaultOutputDir)}
              title="Відкрити стандартну папку Downloads"
              className="hidden sm:flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-zinc-900 px-3 py-1.5 text-xs text-zinc-400 hover:text-zinc-200 hover:border-zinc-700 transition"
            >
              <span>Папка Downloads</span>
            </button>
          )}
        </div>
      </div>

      {/* Automatic tool installation & verification banners */}
      <ToolInstallBanner
        toolName="yt-dlp"
        repoLabel="github.com/yt-dlp/yt-dlp"
        installing={installingYtDlp}
        progress={ytDlpProgress}
        error={ytDlpInstallError}
        justInstalledVersion={ytDlpJustInstalled}
        onRetry={() => runInstallYtDlp(false)}
        onDismissSuccess={() => setYtDlpJustInstalled(null)}
      />

      <ToolInstallBanner
        toolName="ffmpeg"
        repoLabel="github.com/yt-dlp/FFmpeg-Builds"
        installing={installingFfmpeg}
        progress={ffmpegProgress}
        error={ffmpegInstallError}
        justInstalledVersion={ffmpegJustInstalled}
        onRetry={() => runInstallFfmpeg(false)}
        onDismissSuccess={() => setFfmpegJustInstalled(null)}
      />

      {/* URL Input */}
      <UrlInput onSubmit={handleAnalyze} loading={loading} />

      {/* Error display */}
      {error && (
        <div className="mt-4 flex items-start justify-between rounded-xl border border-red-800/50 bg-red-900/25 p-3.5 text-xs text-red-300 sm:text-sm">
          <span>{error}</span>
          <button
            type="button"
            onClick={() => setError(null)}
            className="ml-2 text-red-400 hover:text-red-200"
          >
            <XCircle size={16} />
          </button>
        </div>
      )}

      {/* Video info + selectors */}
      {videoInfo && (
        <div className="mt-6">
          <MediaSelector
            videoInfo={videoInfo}
            defaultOutputDir={defaultOutputDir}
            onDownload={handleDownload}
            onSelectFolder={handleSelectFolder}
            onOpenFolder={handleOpenFolder}
            downloading={downloading}
          />
        </div>
      )}

      {/* Progress bar */}
      {progress && (
        <div className="mt-5">
          <ProgressBar
            progress={progress}
            onCancel={handleCancel}
            onOpenFolder={() => handleOpenFolder(activeOutputDir || defaultOutputDir)}
            onReset={handleReset}
          />
        </div>
      )}
    </div>
  );
}
