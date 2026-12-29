//! Bringing the wallpaper back when the user logs in.

#[cfg(unix)]
use std::path::Path;

/// The command that the system should run.
fn command() -> Result<String, String> {
    // Where the package put it. The program itself can be somewhere that
    // changes with every update, as on NixOS or in an AppImage.
    let program = ["WALLTONE_LAUNCHER", "APPIMAGE"]
        .into_iter()
        .find_map(std::env::var_os)
        .map_or_else(std::env::current_exe, |path| Ok(path.into()))
        .map_err(|e| e.to_string())?;
    Ok(quote(&program.to_string_lossy()))
}

fn quote(program: &str) -> String {
    if cfg!(windows) || program.contains([' ', '"', '\'', '\\', '$', '`', '%']) {
        let escaped = if cfg!(windows) {
            program.to_string()
        } else {
            // As the desktop entry specification has it.
            let mut escaped = String::new();
            for c in program.chars() {
                match c {
                    '"' | '`' | '$' => escaped.extend(['\\', '\\', c]),
                    '\\' => escaped.push_str("\\\\\\\\"),
                    '%' => escaped.push_str("%%"),
                    _ => escaped.push(c),
                }
            }
            escaped
        };
        return format!("\"{escaped}\"");
    }
    program.to_string()
}

#[cfg(unix)]
fn replace(path: &Path, contents: Option<&str>) -> Result<(), String> {
    let failed = |e| format!("{}: {e}", path.display());
    match contents {
        Some(contents) => {
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder).map_err(failed)?;
            }
            std::fs::write(path, contents).map_err(failed)
        }
        None => match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(failed(error)),
            _ => Ok(()),
        },
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod system {
    use std::path::PathBuf;

    fn path() -> PathBuf {
        dirs::config_dir().unwrap_or_default().join("autostart/walltone.desktop")
    }

    pub fn is_enabled() -> bool {
        path().exists()
    }

    pub fn set(enabled: bool) -> Result<(), String> {
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Walltone\n\
             Comment=Brings back the wallpaper\nExec={} restore\nIcon=walltone\n\
             Terminal=false\nNoDisplay=true\n",
            super::command()?
        );
        super::replace(&path(), enabled.then_some(&entry))
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::path::PathBuf;

    fn path() -> PathBuf {
        dirs::home_dir().unwrap_or_default().join("Library/LaunchAgents/com.walltone.restore.plist")
    }

    pub fn is_enabled() -> bool {
        path().exists()
    }

    pub fn set(enabled: bool) -> Result<(), String> {
        let command = super::command()?;
        let program = command
            .trim_matches('"')
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let entry = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>com.walltone.restore</string>
<key>ProgramArguments</key><array><string>{program}</string><string>restore</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
"#
        );
        super::replace(&path(), enabled.then_some(&entry))
    }
}

#[cfg(windows)]
mod system {
    use std::process::Command;

    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

    fn reg(arguments: &[&str]) -> Result<std::process::Output, String> {
        let mut command = Command::new("reg");
        crate::thumbnails::hide_window(&mut command);
        command.args(arguments).output().map_err(|e| e.to_string())
    }

    pub fn is_enabled() -> bool {
        reg(&["query", KEY, "/v", "Walltone"]).is_ok_and(|output| output.status.success())
    }

    pub fn set(enabled: bool) -> Result<(), String> {
        let command = format!("{} restore", super::command()?);
        let output = if enabled {
            reg(&["add", KEY, "/v", "Walltone", "/t", "REG_SZ", "/d", &command, "/f"])?
        } else {
            reg(&["delete", KEY, "/v", "Walltone", "/f"])?
        };
        if output.status.success() || !enabled {
            return Ok(());
        }
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

pub use system::{is_enabled, set};

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn unusual_paths_are_quoted() {
        assert_eq!(quote("/usr/bin/walltone"), "/usr/bin/walltone");
        assert_eq!(quote("/my apps/walltone"), "\"/my apps/walltone\"");
        assert_eq!(quote("/a$b/w"), "\"/a\\\\$b/w\"");
        assert_eq!(quote("/100%/w"), "\"/100%%/w\"");
    }
}
