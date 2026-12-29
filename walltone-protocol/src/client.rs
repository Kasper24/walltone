use crate::{paths, Request, RequestEnvelope, ResponseEnvelope};
use interprocess::local_socket::{prelude::*, GenericFilePath, Stream};
use serde::de::DeserializeOwned;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum ClientError {
    /// Nothing is listening.
    NotRunning,
    /// The daemon could not be started.
    Start(String),
    Io(io::Error),
    /// The daemon understood the request and refused it.
    Refused(String),
    Protocol(String),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning => write!(f, "the wallpaper daemon is not running"),
            Self::Start(reason) => write!(f, "could not start the wallpaper daemon: {reason}"),
            Self::Io(error) => write!(f, "lost the connection to the wallpaper daemon: {error}"),
            Self::Refused(reason) => write!(f, "{reason}"),
            Self::Protocol(reason) => write!(f, "unexpected reply from the daemon: {reason}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<io::Error> for ClientError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// A connection to the daemon. Requests on one client run one at a time.
pub struct Client {
    stream: BufReader<Stream>,
    next_id: u64,
}

impl Client {
    pub fn connect() -> Result<Self, ClientError> {
        let path = paths::socket();
        let name = path.as_os_str().to_fs_name::<GenericFilePath>()?;
        let stream = Stream::connect(name).map_err(|_| ClientError::NotRunning)?;
        Ok(Self { stream: BufReader::new(stream), next_id: 1 })
    }

    /// Connects, starting the daemon in the background if necessary.
    pub fn connect_or_start() -> Result<Self, ClientError> {
        if let Ok(client) = Self::connect() {
            return Ok(client);
        }
        let mut child = spawn_daemon()?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(client) = Self::connect() {
                return Ok(client);
            }
            if let Ok(Some(status)) = child.try_wait() {
                // Losing a race against another client starting it is fine.
                return Self::connect().map_err(|_| {
                    let log = paths::log_file();
                    let reason = last_words(&log).unwrap_or_else(|| status.to_string());
                    ClientError::Start(format!("{reason} (see {})", log.display()))
                });
            }
            if Instant::now() > deadline {
                return Err(ClientError::Start("it did not respond in time".into()));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn request(&mut self, request: Request) -> Result<serde_json::Value, ClientError> {
        let id = self.next_id.to_string();
        self.next_id += 1;
        let mut line = serde_json::to_vec(&RequestEnvelope { id: id.clone(), request })
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        line.push(b'\n');
        self.stream.get_mut().write_all(&line)?;

        let mut reply = String::new();
        if self.stream.read_line(&mut reply)? == 0 {
            return Err(ClientError::Io(io::ErrorKind::UnexpectedEof.into()));
        }
        let reply: ResponseEnvelope = serde_json::from_str(&reply)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        if reply.id != id {
            return Err(ClientError::Protocol("reply to a different request".into()));
        }
        if reply.ok {
            Ok(reply.result)
        } else {
            Err(ClientError::Refused(reply.error.unwrap_or_else(|| "unknown error".into())))
        }
    }

    pub fn query<T: DeserializeOwned>(&mut self, request: Request) -> Result<T, ClientError> {
        serde_json::from_value(self.request(request)?)
            .map_err(|error| ClientError::Protocol(error.to_string()))
    }
}

/// Why the daemon gave up, which it writes at the end of its log.
fn last_words(log: &Path) -> Option<String> {
    let text = fs::read_to_string(log).ok()?;
    text.lines().next_back()?.strip_prefix("walltone-runtime: ").map(str::to_owned)
}

/// `WALLTONE_RUNTIME_BIN`, then next to the current executable, then `PATH`.
pub fn daemon_binary() -> PathBuf {
    if let Some(path) = std::env::var_os("WALLTONE_RUNTIME_BIN") {
        return path.into();
    }
    let name = format!("walltone-runtime{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(&name)))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| name.into())
}

/// Child processes get a copy of our output even if they are given another one.
/// Whoever reads ours would then wait for the daemon to finish as well.
#[cfg(windows)]
fn keep_output_to_ourselves() {
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    for name in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: fails harmlessly if there is no such handle.
        unsafe { SetHandleInformation(GetStdHandle(name), HANDLE_FLAG_INHERIT, 0) };
    }
}

fn spawn_daemon() -> Result<std::process::Child, ClientError> {
    let log = paths::log_file();
    let stderr = log
        .parent()
        .and_then(|dir| fs::create_dir_all(dir).ok())
        .and_then(|()| OpenOptions::new().create(true).write(true).truncate(true).open(&log).ok())
        .map_or_else(Stdio::null, Stdio::from);

    let binary = daemon_binary();
    let mut command = Command::new(&binary);
    command.arg("daemon").stdin(Stdio::null()).stdout(Stdio::null()).stderr(stderr);

    // Outlive whoever started us: closing the UI or its terminal must not take
    // the wallpaper down.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        keep_output_to_ourselves();
    }

    command.spawn().map_err(|error| ClientError::Start(format!("{}: {error}", binary.display())))
}
