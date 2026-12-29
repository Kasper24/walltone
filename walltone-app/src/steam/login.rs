//! Logging in by scanning a code with the Steam app, so that nobody has to type
//! a password here. Steam hands out a token for it, which only is of use for Steam.

use super::messages::{BeginLogin, Device, LoginBegun, LoginStatus, PollLogin, Revoke};
use crate::api::{Problem, Stop};
use base64::prelude::{Engine, BASE64_STANDARD};
use prost::Message;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const SERVICE: &str = "https://api.steampowered.com/IAuthenticationService";
/// Codes are replaced for this long, for those who first have to find their phone.
const LONGEST: Duration = Duration::from_secs(10 * 60);
/// How often in a row Steam may be out of reach.
const LAPSES: u32 = 3;

/// Somebody who has logged in.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub name: String,
    pub token: String,
}

/// The token is as good as a password, so it must not end up in some message.
impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("Account").field("name", &self.name).finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// What to show as a code. Replaces the one before.
    Code(String),
    /// Still has to be confirmed on the phone.
    Scanned,
}

#[derive(Debug, PartialEq)]
enum Failure {
    /// Trying again may help.
    Lost(String),
    /// The number is what Steam calls the reason.
    Refused(i32),
}

impl Failure {
    fn into_problem(self) -> Problem {
        Problem::Other(match self {
            Self::Lost(error) => format!("Could not reach Steam: {error}"),
            Self::Refused(84 | 87) => {
                "Steam allows no more logins for now. Try again in a while.".into()
            }
            Self::Refused(number) => format!("Steam refused the login (error {number})."),
        })
    }
}

/// Blocks until somebody has scanned a code and confirmed it, or `stop` is set.
pub fn log_in(
    http: &ureq::Agent,
    stop: &Stop,
    progress: &mut dyn FnMut(Step),
) -> Result<Account, Problem> {
    log_in_at(SERVICE, http, stop, progress)
}

fn log_in_at(
    service: &str,
    http: &ureq::Agent,
    stop: &Stop,
    progress: &mut dyn FnMut(Step),
) -> Result<Account, Problem> {
    let since = Instant::now();
    // Steam forgets about a code after a few minutes.
    while since.elapsed() < LONGEST {
        let begun: LoginBegun = call(service, http, "BeginAuthSessionViaQR", &begin())
            .map_err(Failure::into_problem)?;
        let interval = Duration::try_from_secs_f32(begun.interval).unwrap_or_default();
        let interval = interval.clamp(Duration::from_millis(100), Duration::from_secs(30));
        let mut poll = PollLogin { client: begun.client, request: begun.request };
        let mut scanned = false;
        let mut lapses = 0;
        progress(Step::Code(begun.code));
        loop {
            pause(interval, stop)?;
            let status: LoginStatus = match call(service, http, "PollAuthSessionStatus", &poll) {
                Ok(status) => status,
                Err(Failure::Lost(_)) if lapses < LAPSES => {
                    lapses += 1;
                    continue;
                }
                // Too late, or somebody has tapped on the wrong button.
                Err(Failure::Refused(_)) if scanned => {
                    let text = "The login was not confirmed on the phone.";
                    return Err(Problem::Login(text.into()));
                }
                // Expired.
                Err(Failure::Refused(9 | 27)) => break,
                Err(failure) => return Err(failure.into_problem()),
            };
            lapses = 0;
            if !status.token.is_empty() {
                let account = Account { name: status.account, token: status.token };
                if stop.is_set() {
                    let _ = log_out_at(service, http, &account);
                    return Err(Problem::Stopped);
                }
                return Ok(account);
            }
            if status.client != 0 {
                poll.client = status.client;
            }
            if status.scanned && !scanned {
                scanned = true;
                progress(Step::Scanned);
            } else if !status.code.is_empty() && !scanned {
                progress(Step::Code(status.code));
            }
        }
    }
    Err(Problem::Login("Nobody has scanned the code.".into()))
}

/// Makes the token useless.
pub fn log_out(http: &ureq::Agent, account: &Account) -> Result<(), String> {
    log_out_at(SERVICE, http, account).map_err(|failure| match failure {
        Failure::Lost(error) => error,
        Failure::Refused(number) => format!("error {number}"),
    })
}

fn log_out_at(service: &str, http: &ureq::Agent, account: &Account) -> Result<(), Failure> {
    // The second one means that it is not to be used again.
    let request = Revoke { token: account.token.clone(), action: Some(1) };
    call::<()>(service, http, "RevokeToken", &request)
}

fn begin() -> BeginLogin {
    /// Tokens for browsers and phones cannot be used to download anything.
    const STEAM_CLIENT: i32 = 1;
    // This is what the phone and the list of devices in the account show.
    let name = "Walltone";
    let device = Device { name: name.into(), platform: STEAM_CLIENT, system: super::SYSTEM as i32 };
    let website = "Client".into();
    BeginLogin { name: name.into(), platform: STEAM_CLIENT, device: Some(device), website }
}

fn pause(time: Duration, stop: &Stop) -> Result<(), Problem> {
    let until = Instant::now() + time;
    loop {
        if stop.is_set() {
            return Err(Problem::Stopped);
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(250)));
    }
}

fn call<T: Message + Default>(
    service: &str,
    http: &ureq::Agent,
    method: &str,
    request: &impl Message,
) -> Result<T, Failure> {
    let lost = |error: ureq::Error| Failure::Lost(error.to_string());
    let request = BASE64_STANDARD.encode(request.encode_to_vec());
    let mut answer = http
        .post(format!("{service}/{method}/v1/"))
        .send_form([("input_protobuf_encoded", request)])
        .map_err(lost)?;
    let result =
        answer.headers().get("x-eresult").and_then(|result| result.to_str().ok()?.parse().ok());
    match result {
        Some(1) => {}
        // Steam has too much to do.
        Some(2 | 3 | 10 | 16 | 20) => return Err(Failure::Lost("it is busy right now".into())),
        Some(number) => return Err(Failure::Refused(number)),
        None => {
            let status = answer.status().as_u16();
            return Err(Failure::Lost(format!("it answered with error {status}")));
        }
    }
    let body = answer.body_mut().read_to_vec().map_err(lost)?;
    T::decode(&body[..]).map_err(|_| Failure::Lost("it sent something unexpected".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    type Answer = (i32, Vec<u8>);
    /// A method, and what it was given.
    type Asked = Vec<(String, Vec<u8>)>;

    /// Gives these answers, and returns what it was asked.
    fn stand_in(answers: Vec<Answer>) -> (String, std::thread::JoinHandle<Asked>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let service = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for (result, body) in answers {
                let mut stream = BufReader::new(listener.accept().unwrap().0);
                let mut line = String::new();
                stream.read_line(&mut line).unwrap();
                let method = line.split('/').nth(1).unwrap().to_string();
                let mut length = 0;
                loop {
                    line.clear();
                    stream.read_line(&mut line).unwrap();
                    match line.trim().to_lowercase().split_once(": ") {
                        Some(("content-length", value)) => length = value.parse().unwrap(),
                        Some(_) => {}
                        None => break,
                    }
                }
                let mut form = vec![0; length];
                stream.read_exact(&mut form).unwrap();
                let form = String::from_utf8(form).unwrap();
                let value = form.strip_prefix("input_protobuf_encoded=").unwrap();
                let value = value.replace("%2B", "+").replace("%2F", "/").replace("%3D", "=");
                asked.push((method, BASE64_STANDARD.decode(value).unwrap()));
                let head = format!(
                    "HTTP/1.1 200 OK\r\nx-eresult: {result}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                stream.get_mut().write_all(&[head.as_bytes(), &body].concat()).unwrap();
            }
            asked
        });
        (service, server)
    }

    fn begun(client: u64, code: &str) -> Answer {
        let request = vec![1, 2, 3];
        (1, LoginBegun { client, code: code.into(), request, interval: 0.1 }.encode_to_vec())
    }

    fn status(change: impl FnOnce(&mut LoginStatus)) -> Answer {
        let mut status = LoginStatus::default();
        change(&mut status);
        (1, status.encode_to_vec())
    }

    /// Without the proxy that other tests set.
    fn http() -> ureq::Agent {
        ureq::Agent::config_builder().proxy(None).http_status_as_error(false).build().into()
    }

    fn run(answers: Vec<Answer>) -> (Result<Account, Problem>, Vec<Step>, Asked) {
        let (service, server) = stand_in(answers);
        let mut steps = Vec::new();
        let stop = Stop::default();
        let result = log_in_at(&service, &http(), &stop, &mut |step| steps.push(step));
        (result, steps, server.join().unwrap())
    }

    #[test]
    fn scanning_a_code() {
        let (result, steps, asked) = run(vec![
            begun(5, "first"),
            status(|_| ()),
            status(|s| (s.client, s.code) = (6, "second".into())),
            // Busy for a moment.
            (20, Vec::new()),
            status(|s| s.scanned = true),
            status(|s| s.scanned = true),
            status(|s| (s.token, s.account) = ("t0ken".into(), "me".into())),
        ]);
        let account = result.unwrap();
        assert_eq!((account.name.as_str(), account.token.as_str()), ("me", "t0ken"));
        assert!(!format!("{account:?}").contains("t0ken"));
        assert_eq!(steps, [Step::Code("first".into()), Step::Code("second".into()), Step::Scanned]);
        assert_eq!(asked[0].0, "BeginAuthSessionViaQR");
        let begin = BeginLogin::decode(&asked[0].1[..]).unwrap();
        assert_eq!((begin.platform, begin.website.as_str()), (1, "Client"));
        let polls = asked[1..].iter().map(|(method, body)| {
            assert_eq!(method, "PollAuthSessionStatus");
            let poll = PollLogin::decode(&body[..]).unwrap();
            assert_eq!(poll.request, [1, 2, 3]);
            poll.client
        });
        assert_eq!(polls.collect::<Vec<_>>(), [5, 5, 6, 6, 6, 6]);
    }

    #[test]
    fn codes_that_nobody_confirms() {
        // A new code if the old one has expired.
        let (result, steps, _) = run(vec![
            begun(5, "first"),
            (9, Vec::new()),
            begun(6, "second"),
            status(|s| s.scanned = true),
            (9, Vec::new()),
        ]);
        assert!(matches!(result, Err(Problem::Login(why)) if why.contains("not confirmed")));
        assert_eq!(steps, [Step::Code("first".into()), Step::Code("second".into()), Step::Scanned]);

        let (result, steps, _) = run(vec![(84, Vec::new())]);
        assert!(matches!(result, Err(Problem::Other(why)) if why.contains("no more logins")));
        assert!(steps.is_empty());
    }

    #[test]
    fn changing_ones_mind() {
        let (service, server) = stand_in(vec![begun(5, "first")]);
        let stop = Stop::default();
        let result = log_in_at(&service, &http(), &stop, &mut |_| stop.set());
        assert_eq!(result, Err(Problem::Stopped));
        server.join().unwrap();
    }

    #[test]
    fn logging_out() {
        let (service, server) = stand_in(vec![(1, Vec::new())]);
        let account = Account { name: "me".into(), token: "t0ken".into() };
        assert_eq!(log_out_at(&service, &http(), &account), Ok(()));
        let asked = server.join().unwrap();
        assert_eq!(asked[0].0, "RevokeToken");
        assert_eq!(Revoke::decode(&asked[0].1[..]).unwrap().token, "t0ken");
    }

    /// `cargo test -p walltone-app really -- --ignored --nocapture`
    #[test]
    #[ignore = "asks the real Steam"]
    fn really_get_a_code() {
        let stop = Stop::default();
        let mut polls = 0;
        let result = log_in(&http(), &stop, &mut |step| {
            let Step::Code(code) = step else { panic!("nobody has seen it") };
            assert!(code.starts_with("https://s.team/q/"), "{code}");
            polls += 1;
            stop.set();
        });
        assert_eq!((result, polls), (Err(Problem::Stopped), 1));
        // Nobody has this token.
        let account = Account { name: String::new(), token: "nothing".into() };
        println!("{:?}", log_out_at(SERVICE, &http(), &account));
        println!("{:?}", super::super::greet(&http(), &account));
    }
}
