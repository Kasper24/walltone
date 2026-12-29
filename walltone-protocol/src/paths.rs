//! Where the daemon keeps its socket and state.

use std::path::PathBuf;

/// Address of the daemon's socket. `WALLTONE_SOCKET` overrides it.
pub fn socket() -> PathBuf {
    if let Some(path) = std::env::var_os("WALLTONE_SOCKET") {
        return path.into();
    }
    #[cfg(windows)]
    {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
        PathBuf::from(format!(r"\\.\pipe\walltone-{user}"))
    }
    #[cfg(not(windows))]
    {
        dirs::runtime_dir().unwrap_or_else(state_dir).join("walltone.sock")
    }
}

/// Remembered wallpapers and the log.
pub fn state_dir() -> PathBuf {
    dirs::state_dir()
        .or_else(dirs::data_local_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("walltone")
}

pub fn state_file() -> PathBuf {
    state_dir().join("daemon.json")
}

pub fn log_file() -> PathBuf {
    state_dir().join("daemon.log")
}
