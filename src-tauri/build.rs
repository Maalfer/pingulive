fn main() {
    // Keep macOS builds aligned with tauri.conf.json (minimumSystemVersion = 12.3).
    // This also helps Swift-bridged crates (screencapturekit) link consistently.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        if std::env::var_os("MACOSX_DEPLOYMENT_TARGET").is_none() {
            println!("cargo:rustc-env=MACOSX_DEPLOYMENT_TARGET=12.3");
        }

        // Swift compatibility/static libs are required by screencapturekit's Swift
        // bridges. Xcode/CLT install locations vary across machines.
        let mut candidates = vec![
            "/usr/lib/swift".to_string(),
            "/Library/Developer/CommandLineTools/usr/lib/swift/macosx".to_string(),
            "/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/macosx".to_string(),
        ];
        // Also try the active developer dir's toolchain.
        if let Ok(output) = std::process::Command::new("xcode-select").arg("-p").output() {
            if output.status.success() {
                let dev = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !dev.is_empty() {
                    candidates.push(format!("{dev}/usr/lib/swift/macosx"));
                    candidates.push(format!("{dev}/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/macosx"));
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        for dir in candidates {
            if seen.insert(dir.clone()) && std::path::Path::new(&dir).exists() {
                println!("cargo:rustc-link-search=native={dir}");
            }
        }
    }

    tauri_build::build()
}
