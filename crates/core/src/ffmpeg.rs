//! Detection and invocation of the optional external FFmpeg binary.

use serde::{Deserialize, Serialize};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FfmpegInfo {
    pub available: bool,
    pub binary_path: String,
    pub version_line: Option<String>,
}

/// A `Command` for FFmpeg that never flashes a console window on Windows.
///
/// The Studio is a GUI-subsystem process, so without this flag every spawned
/// console program opens its own black window.
pub(crate) fn ffmpeg_command(binary: &str) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(binary);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Detect whether `ffmpeg` is installed and read its version banner.
pub fn detect_ffmpeg(custom_binary: Option<&str>) -> FfmpegInfo {
    let binary = custom_binary.unwrap_or("ffmpeg");
    let version_line = ffmpeg_command(binary)
        .arg("-version")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_string()
        });
    FfmpegInfo {
        available: version_line.is_some(),
        binary_path: binary.to_string(),
        version_line,
    }
}
