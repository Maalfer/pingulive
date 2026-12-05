use anyhow::{anyhow, Context, Result};
use std::process::Command;

pub fn list_devices(ffmpeg_path: &str) -> Result<String> {
    let output = Command::new(ffmpeg_path)
        .args([
            "-hide_banner",
            "-f",
            "avfoundation",
            "-list_devices",
            "true",
            "-i",
            "",
        ])
        .output()
        .with_context(|| format!("No se pudo ejecutar FFmpeg ({ffmpeg_path})"))?;

    let devices = combine_output(&output.stdout, &output.stderr);
    if devices.trim().is_empty() {
        return Err(anyhow!(
            "FFmpeg no enumeró dispositivos AVFoundation (estado {})",
            output.status
        ));
    }
    if !devices.contains("AVFoundation video devices")
        && !devices.contains("AVFoundation audio devices")
    {
        return Err(anyhow!(
            "FFmpeg no pudo enumerar dispositivos AVFoundation: {}",
            devices.trim()
        ));
    }

    Ok(devices)
}

fn combine_output(stdout: &[u8], stderr: &[u8]) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(stdout),
        String::from_utf8_lossy(stderr)
    )
}

pub fn parse_video_devices(output: &str) -> Vec<(u32, String)> {
    parse_devices_in_section(output, "video devices")
}

pub fn parse_audio_devices(output: &str) -> Vec<(u32, String)> {
    parse_devices_in_section(output, "audio devices")
}

fn parse_devices_in_section(output: &str, section: &str) -> Vec<(u32, String)> {
    let mut devices = Vec::new();
    let mut in_section = false;
    for line in output.lines() {
        let line = line.trim();
        if line.contains("video devices") || line.contains("audio devices") {
            in_section = line.contains(section);
            continue;
        }
        if !in_section {
            continue;
        }

        let Some((_, device)) = line.split_once("] [") else {
            continue;
        };
        let Some(close) = device.find(']') else {
            continue;
        };
        let Ok(index) = device[..close].trim().parse::<u32>() else {
            continue;
        };
        let name = device[close + 1..].trim();
        if !name.is_empty() {
            devices.push((index, name.to_string()));
        }
    }
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    const FFMPEG_DEVICE_OUTPUT: &str = "\
[AVFoundation indev @ 0x1234] AVFoundation video devices:
[AVFoundation indev @ 0x1234] [0] FaceTime HD Camera
[AVFoundation indev @ 0x1234] [1] Capture screen 0
[AVFoundation indev @ 0x1234] AVFoundation audio devices:
[AVFoundation indev @ 0x1234] [0] MacBook Pro Microphone
[AVFoundation indev @ 0x1234] [1] BlackHole 2ch
";

    #[test]
    fn parses_video_and_audio_devices_from_ffmpeg_stderr() {
        let output = combine_output(&[], FFMPEG_DEVICE_OUTPUT.as_bytes());
        assert_eq!(
            parse_video_devices(&output),
            vec![
                (0, "FaceTime HD Camera".to_string()),
                (1, "Capture screen 0".to_string())
            ]
        );
        assert_eq!(
            parse_audio_devices(&output),
            vec![
                (0, "MacBook Pro Microphone".to_string()),
                (1, "BlackHole 2ch".to_string())
            ]
        );
    }
}
