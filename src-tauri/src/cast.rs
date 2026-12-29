//! Cast, which this program has become a part of.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use tauri::{AppHandle, Manager};

const PAGE: &str = "https://github.com/thanakorn-official/Cast/releases/latest";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Where its installer puts it.
pub fn program(app: &AppHandle) -> Option<PathBuf> {
    let local = app.path().local_data_dir().ok()?;
    let program = local.join("Programs").join("CastNoah").join("castnoah.exe");
    program.exists().then_some(program)
}

/// Returns whether it was started.
pub fn open(program: &Path) -> bool {
    Command::new(program).spawn().is_ok()
}

pub fn download() {
    let _ = Command::new("rundll32.exe")
        .args(["url.dll,FileProtocolHandler", PAGE])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}
