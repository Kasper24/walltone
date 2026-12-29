//! Timestamped messages on stderr, which the client redirects to a file when
//! it starts the daemon in the background.

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(format_args!($($arg)*)) };
}

pub fn write(message: std::fmt::Arguments) {
    use std::io::Write;
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (h, m, s) = (seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    // Not `eprintln!`: that panics if whoever started us closed the pipe.
    let _ = writeln!(std::io::stderr(), "[{h:02}:{m:02}:{s:02}Z] {message}");
}
