//! Accepts requests from clients and runs the engine.

use crate::engine::{Engine, Reply};
use crate::platform::{self, Waker};
use interprocess::local_socket::{prelude::*, GenericFilePath, ListenerOptions, Stream};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use walltone_protocol::{paths, Request, RequestEnvelope, ResponseEnvelope};

struct Command {
    request: Request,
    reply: Reply,
}

pub fn run() -> Result<(), String> {
    crate::memory::configure();
    let socket = paths::socket();
    // Held until the process ends, however that happens.
    let _lock = lock(&socket)?;

    // Listen before connecting to the desktop: requests simply queue up until
    // the engine is ready, and clients know that we are alive.
    let (commands_tx, commands) = channel();
    let listener = listen(&socket)?;
    let platform = platform::connect()?;
    let waker = platform.waker();

    let stop = Arc::new(AtomicBool::new(false));
    {
        let (stop, waker) = (stop.clone(), waker.clone());
        let handler = move || {
            stop.store(true, Ordering::Release);
            waker();
        };
        if let Err(error) = ctrlc::set_handler(handler) {
            crate::log!("signals will not be handled: {error}");
        }
    }

    let answering = Arc::new(AtomicUsize::new(0));
    {
        let (answering, waker) = (answering.clone(), waker.clone());
        std::thread::spawn(move || {
            for connection in listener.incoming() {
                match connection {
                    Ok(stream) => {
                        let (tx, waker) = (commands_tx.clone(), waker.clone());
                        let answering = answering.clone();
                        std::thread::spawn(move || serve(stream, &tx, &waker, &answering));
                    }
                    // Out of file descriptors, most likely. Do not spin.
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        });
    }

    crate::log!("listening on {} ({})", socket.display(), platform.name());
    let mut engine = Engine::new(platform, paths::state_file());
    let result = loop {
        while let Ok(command) = commands.try_recv() {
            engine.handle(command.request, command.reply);
        }
        if engine.finished || stop.load(Ordering::Acquire) {
            break Ok(());
        }
        let until = engine.tick();
        if let Err(error) = engine.wait(until) {
            break Err(error);
        }
    };
    engine.shut_down();
    // Fails whoever is still waiting for a wallpaper to load.
    drop(engine);
    drop(commands);

    // Let the last replies out before the process goes away.
    let deadline = Instant::now() + Duration::from_millis(500);
    while answering.load(Ordering::Acquire) > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    #[cfg(unix)]
    let _ = std::fs::remove_file(&socket);
    result
}

fn lock(socket: &Path) -> Result<File, String> {
    let path = if cfg!(windows) {
        paths::state_dir().join("daemon.lock")
    } else {
        let mut name = socket.as_os_str().to_owned();
        name.push(".lock");
        PathBuf::from(name)
    };
    let describe = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| describe(&e))?;
    }
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| describe(&e))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => {
            Err("The wallpaper daemon is already running.".into())
        }
        Err(std::fs::TryLockError::Error(error)) => Err(describe(&error)),
    }
}

fn listen(socket: &Path) -> Result<LocalSocketListener, String> {
    // We hold the lock, so whatever is there was left by a crash.
    #[cfg(unix)]
    let _ = std::fs::remove_file(socket);
    let bind = || {
        let name = socket.as_os_str().to_fs_name::<GenericFilePath>()?;
        ListenerOptions::new().name(name).create_sync()
    };
    let listener =
        bind().map_err(|error| format!("Could not listen on {}: {error}", socket.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600));
    }
    Ok(listener)
}

/// Answers one client until it disconnects.
fn serve(stream: Stream, commands: &Sender<Command>, waker: &Waker, answering: &AtomicUsize) {
    let mut stream = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        line.clear();
        if !stream.read_until(b'\n', &mut line).is_ok_and(|read| read > 0) {
            return;
        }
        if line.trim_ascii().is_empty() {
            continue;
        }
        answering.fetch_add(1, Ordering::AcqRel);
        let response = answer(&line, commands, waker);
        let mut text = serde_json::to_vec(&response).expect("responses are always valid JSON");
        text.push(b'\n');
        let sent = stream.get_mut().write_all(&text).and_then(|()| stream.get_mut().flush());
        answering.fetch_sub(1, Ordering::AcqRel);
        if sent.is_err() {
            return;
        }
    }
}

fn answer(line: &[u8], commands: &Sender<Command>, waker: &Waker) -> ResponseEnvelope {
    let failed = |id: String, error: String| ResponseEnvelope {
        id,
        ok: false,
        error: Some(error),
        result: serde_json::Value::Null,
    };
    let envelope: RequestEnvelope = match serde_json::from_slice(line) {
        Ok(envelope) => envelope,
        Err(error) => {
            // Echo the id if there is one, so the client can tell what failed.
            let id = serde_json::from_slice::<serde_json::Value>(line)
                .ok()
                .and_then(|value| value.get("id")?.as_str().map(String::from))
                .unwrap_or_default();
            return failed(id, format!("Bad request: {error}"));
        }
    };
    let (reply, result) = channel();
    if commands.send(Command { request: envelope.request, reply }).is_err() {
        return failed(envelope.id, "The wallpaper daemon is shutting down.".into());
    }
    waker();
    match result.recv() {
        Ok(Ok(result)) => ResponseEnvelope { id: envelope.id, ok: true, error: None, result },
        Ok(Err(error)) => failed(envelope.id, error),
        Err(_) => failed(envelope.id, "The wallpaper daemon is shutting down.".into()),
    }
}
