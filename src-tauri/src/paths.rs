use std::path::Path;

/// Returns candidate executable names/paths for ffmpeg on the current platform.
/// Ordered by preference.
pub fn ffmpeg_candidates(configured: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let configured = configured.trim();
    if !configured.is_empty() {
        out.push(configured.to_string());
    }

    // Environment override (handy for packaged builds / power users).
    if let Ok(env) = std::env::var("PINGULIVE_FFMPEG") {
        let env = env.trim();
        if !env.is_empty() {
            out.push(env.to_string());
        }
    }

    // Default name (PATH).
    out.push("ffmpeg".to_string());

    // Common absolute locations per platform.
    #[cfg(target_os = "macos")]
    {
        out.extend([
            "/opt/homebrew/bin/ffmpeg".to_string(), // Apple Silicon Homebrew
            "/usr/local/bin/ffmpeg".to_string(),    // Intel Homebrew
            "/opt/local/bin/ffmpeg".to_string(),    // MacPorts
        ]);
        // Bundled app locations (Tauri resources / MacOS dir).
        if let Ok(exe) = std::env::current_exe() {
            if let Some(mac_os_dir) = exe.parent() {
                out.push(mac_os_dir.join("ffmpeg").display().to_string());
                if let Some(contents) = mac_os_dir.parent() {
                    out.push(contents.join("Resources/ffmpeg").display().to_string());
                    out.push(contents.join("Resources/bin/ffmpeg").display().to_string());
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        // Common install locations.
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let base = PathBuf::from(local);
            out.push(base.join("Microsoft/WinGet/Links/ffmpeg.exe").display().to_string());
            out.push(base.join("Programs/ffmpeg/bin/ffmpeg.exe").display().to_string());
        }
        out.extend([
            "C:/Program Files/ffmpeg/bin/ffmpeg.exe".to_string(),
            "C:/Program Files (x86)/ffmpeg/bin/ffmpeg.exe".to_string(),
            "C:/ffmpeg/bin/ffmpeg.exe".to_string(),
        ]);
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                out.push(dir.join("ffmpeg.exe").display().to_string());
                out.push(dir.join("bin/ffmpeg.exe").display().to_string());
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        out.extend([
            "/usr/bin/ffmpeg".to_string(),
            "/usr/local/bin/ffmpeg".to_string(),
            "/snap/bin/ffmpeg".to_string(),
            "/var/lib/flatpak/exports/bin/ffmpeg".to_string(),
        ]);
        // Flatpak: bundled ffmpeg from org.freedesktop.Platform.ffmpeg-full extension.
        out.push("/app/lib/ffmpeg/ffmpeg".to_string());
        out.push("/app/bin/ffmpeg".to_string());
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                out.push(dir.join("ffmpeg").display().to_string());
            }
        }
    }

    // Dedup while preserving order.
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert(p.clone()));
    out
}

/// Resolve an ffmpeg executable that actually runs (`-version`).
/// Falls back to the configured value if nothing can be executed (so the error
/// message still shows what the user asked for).
pub fn resolve_ffmpeg(configured: &str) -> String {
    let candidates = ffmpeg_candidates(configured);
    for candidate in &candidates {
        if ffmpeg_works(candidate) {
            return candidate.clone();
        }
    }
    candidates
        .into_iter()
        .next()
        .unwrap_or_else(|| "ffmpeg".to_string())
}

fn ffmpeg_works(path: &str) -> bool {
    // Avoid spawning a full path search for obvious non-existent absolute paths.
    let p = Path::new(path);
    if (p.is_absolute() || path.contains('/') || path.contains('\\')) && !p.exists() {
        return false;
    }
    std::process::Command::new(path)
        .arg("-version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::ffmpeg_candidates;

    #[test]
    fn configured_value_is_first() {
        let c = ffmpeg_candidates("/custom/ffmpeg");
        assert_eq!(c.first().map(String::as_str), Some("/custom/ffmpeg"));
    }

    #[test]
    fn always_includes_plain_ffmpeg() {
        let c = ffmpeg_candidates("");
        assert!(c.iter().any(|p| p == "ffmpeg"));
    }
}
