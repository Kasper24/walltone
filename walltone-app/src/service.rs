//! The connection to the wallpaper daemon.

use crate::events::{Event, Jobs};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;
use walltone_protocol::{Client, ClientError, Request, Status};

enum Command {
    Send(Box<Request>),
    Refresh,
}

#[derive(Clone)]
pub struct Service {
    commands: Sender<Command>,
    watching: Arc<AtomicBool>,
}

impl Service {
    pub fn new(jobs: Jobs) -> Self {
        let (commands, receiver) = channel();
        let watching = Arc::new(AtomicBool::new(true));
        let service = Self { commands, watching: Arc::clone(&watching) };
        std::thread::spawn(move || {
            Worker { jobs, watching, client: None, last: None, expecting: 0 }.run(&receiver);
        });
        service
    }

    /// Starts the daemon if necessary.
    pub fn send(&self, request: Request) {
        let _ = self.commands.send(Command::Send(Box::new(request)));
    }

    pub fn refresh(&self) {
        let _ = self.commands.send(Command::Refresh);
    }

    /// There is no need to keep up to date while nobody is looking.
    pub fn watch(&self, watching: bool) {
        if self.watching.swap(watching, Ordering::Relaxed) != watching && watching {
            self.refresh();
        }
    }
}

struct Worker {
    jobs: Jobs,
    watching: Arc<AtomicBool>,
    client: Option<Client>,
    /// To only report news. The outer option is empty before the first report.
    last: Option<Option<Value>>,
    /// How many times to look again soon, for what a request has set off.
    expecting: u8,
}

impl Worker {
    fn run(&mut self, commands: &Receiver<Command>) {
        loop {
            self.report();
            let pause = match self.expecting {
                1.. => Duration::from_millis(250),
                0 if self.watching.load(Ordering::Relaxed) => Duration::from_secs(2),
                // The window may still be visible beside another one.
                0 if self.has_playlist() => Duration::from_secs(5),
                0 => Duration::from_secs(3600),
            };
            self.expecting = self.expecting.saturating_sub(1);
            match commands.recv_timeout(pause) {
                Ok(Command::Send(request)) => {
                    self.expecting = 6;
                    let stopping = matches!(*request, Request::Shutdown);
                    if let Err(error) = self.send(*request) {
                        self.jobs.send(Event::Problem(crate::apply::sentence(error)));
                    }
                    if stopping {
                        self.client = None;
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
                Ok(Command::Refresh) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn send(&mut self, request: Request) -> Result<Value, ClientError> {
        if let Some(client) = &mut self.client {
            match client.request(request.clone()) {
                // It was restarted in the meantime.
                Err(ClientError::Io(_)) => self.client = None,
                result => return result,
            }
        }
        let mut client = Client::connect_or_start()?;
        let result = client.request(request);
        self.client = Some(client);
        result
    }

    fn status(&mut self) -> Option<Value> {
        for _ in 0..2 {
            if self.client.is_none() {
                self.client = Client::connect().ok();
            }
            match self.client.as_mut()?.request(Request::Status) {
                Ok(status) => return Some(status),
                Err(_) => self.client = None,
            }
        }
        None
    }

    fn has_playlist(&self) -> bool {
        let status = self.last.iter().flatten().next();
        status.is_some_and(|status| !status["playlist"].is_null())
    }

    fn report(&mut self) {
        let mut status = self.status();
        // This changes all the time, and nothing here uses it.
        let outputs = status.as_mut().and_then(|status| status["outputs"].as_array_mut());
        for output in outputs.into_iter().flatten() {
            output["frames"] = 0.into();
        }
        if self.last.as_ref() == Some(&status) {
            return;
        }
        let parsed: Option<Status> =
            status.clone().and_then(|status| serde_json::from_value(status).ok());
        self.jobs.send(Event::Status(parsed.map(Box::new)));
        self.last = Some(status);
    }
}
