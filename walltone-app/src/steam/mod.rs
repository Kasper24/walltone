//! Talks to Steam's servers like its own program does, over a WebSocket. That
//! needs neither an API key nor an account to look around.
//!
//! Valve does not document any of this. The names of messages and their numbers
//! are those of <https://github.com/SteamDatabase/Protobufs>.

mod download;
pub mod login;
pub mod messages;

use crate::api::Problem;
use flate2::read::GzDecoder;
use login::Account;
use messages::{kind, Header, Hello, LogOn, LoggedOn, Multi, Place, PROTOCOL};
use prost::Message;
use serde_json::Value;
use std::collections::VecDeque;
use std::io::Read;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message as Frame, WebSocket};

const SERVERS: &str =
    "https://api.steampowered.com/ISteamDirectory/GetCMListForConnect/v1/?cellid=0&cmtype=websockets";
/// How many servers to try before giving up.
const TRIES: usize = 3;
/// How long Steam may take to answer.
const PATIENCE: Duration = Duration::from_secs(15);
/// Steam hangs up on those who are silent, so older connections are not worth a try.
const FRESH: Duration = Duration::from_secs(60);
/// Marks messages that have a [`Header`], which all of them do here.
const HAS_HEADER: u32 = 0x8000_0000;
/// Nothing that is asked for here is nearly as large.
const LARGEST: u64 = 64 << 20;
/// Somebody without an account: the public universe, and an anonymous user.
const GUEST: u64 = 1 << 56 | 10 << 52;
/// Somebody with an account, before Steam has said which one it is.
const SOMEBODY: u64 = 1 << 56 | 1 << 52 | 1 << 32;
/// Some Linux.
const SYSTEM: u32 = 203;

/// A connection that is made when it is needed, and shared by all clones.
#[derive(Clone, Default)]
pub struct Steam(Arc<Mutex<Option<Connection>>>);

#[derive(Debug, PartialEq)]
enum Failure {
    /// Another connection may do better.
    Lost(String),
    /// Steam has understood, but does not want to.
    Refused(String),
    /// The login is not good any more.
    LoggedOut,
}

impl From<Failure> for Problem {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::LoggedOut => Self::Login(failure.into_text()),
            _ => Self::Other(failure.into_text()),
        }
    }
}

impl Failure {
    fn lost(error: impl std::fmt::Display) -> Self {
        Self::Lost(error.to_string())
    }

    fn into_text(self) -> String {
        match self {
            Self::Lost(error) => format!("Could not reach Steam: {error}"),
            Self::Refused(error) => error,
            Self::LoggedOut => "Steam wants you to log in again.".into(),
        }
    }
}

impl Steam {
    /// Asks for something, such as `PublishedFile.QueryFiles#1`. Blocks until there is an answer.
    pub fn call<T: Message + Default>(
        &self,
        http: &ureq::Agent,
        method: &str,
        request: &impl Message,
    ) -> Result<T, String> {
        self.with(|| connect(http, None), |connection| connection.call(method, request))
            .map_err(Failure::into_text)
    }

    /// The next one makes a new connection.
    pub fn leave(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Asks once more if a connection turns out to be of no use any more.
    fn with<T>(
        &self,
        connect: impl Fn() -> Result<Connection, Failure>,
        ask: impl Fn(&mut Connection) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let mut shared = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // Only comes back if it can be used again.
        if let Some(mut connection) = shared.take().filter(|c| c.used.elapsed() < FRESH) {
            match ask(&mut connection) {
                Err(Failure::Lost(_)) => {}
                result => {
                    *shared = Some(connection);
                    return result;
                }
            }
        }
        let mut connection = connect()?;
        let result = ask(&mut connection);
        if !matches!(result, Err(Failure::Lost(_))) {
            *shared = Some(connection);
        }
        result
    }
}

/// Finds out whether Steam lets this account in.
pub fn greet(http: &ureq::Agent, account: &Account) -> Result<(), Problem> {
    let mut connection = connect(http, Some(account))?;
    let header = connection.header();
    let _ = connection.send(kind::LOG_OFF, &header, &());
    let _ = connection.socket.close(None);
    Ok(())
}

/// As a guest if there is no account.
fn connect(http: &ureq::Agent, account: Option<&Account>) -> Result<Connection, Failure> {
    let list: Value = http
        .get(SERVERS)
        .call()
        .and_then(|mut answer| answer.body_mut().read_json())
        .map_err(Failure::lost)?;
    let mut last = Failure::lost("it did not name any servers");
    for server in servers(&list).take(TRIES) {
        match open(&format!("wss://{server}/cmsocket/"), server, account) {
            Err(Failure::Lost(error)) => last = Failure::Lost(error),
            result => return result,
        }
    }
    Err(last)
}

/// Addresses with ports, the best one first.
fn servers(list: &Value) -> impl Iterator<Item = &str> {
    let all = list["response"]["serverlist"].as_array().into_iter().flatten();
    all.filter(|server| server["type"] == "websockets" && server["realm"] == "steamglobal")
        .filter_map(|server| server["endpoint"].as_str())
}

fn open(url: &str, server: &str, account: Option<&Account>) -> Result<Connection, Failure> {
    let mut last = Failure::lost("its address is unknown");
    for address in server.to_socket_addrs().map_err(Failure::lost)? {
        let stream = match TcpStream::connect_timeout(&address, PATIENCE / 2) {
            Ok(stream) => stream,
            Err(error) => {
                last = Failure::lost(error);
                continue;
            }
        };
        // Small messages should not wait for more.
        let _ = stream.set_nodelay(true);
        stream.set_read_timeout(Some(PATIENCE)).map_err(Failure::lost)?;
        stream.set_write_timeout(Some(PATIENCE)).map_err(Failure::lost)?;
        let (socket, _) = tungstenite::client_tls(url, stream).map_err(Failure::lost)?;
        let mut connection = Connection {
            socket,
            waiting: VecDeque::new(),
            steam_id: if account.is_some() { SOMEBODY } else { GUEST },
            session: 0,
            jobs: 0,
            used: Instant::now(),
        };
        connection.enter(account)?;
        return Ok(connection);
    }
    Err(last)
}

struct Connection {
    socket: WebSocket<MaybeTlsStream<TcpStream>>,
    /// Has arrived together with something else.
    waiting: VecDeque<Received>,
    steam_id: u64,
    session: i32,
    /// Counts questions, to recognize the answers.
    jobs: u64,
    used: Instant,
}

#[derive(Debug)]
struct Received {
    kind: u32,
    header: Header,
    body: Vec<u8>,
}

impl Connection {
    /// Introduces us.
    fn enter(&mut self, account: Option<&Account>) -> Result<(), Failure> {
        self.send(kind::HELLO, &Header::default(), &Hello { protocol: PROTOCOL })?;
        let mut who =
            LogOn { protocol: PROTOCOL, version: 1771, system: SYSTEM, ..LogOn::default() };
        if let Some(Account { name, token }) = account {
            (who.account, who.token, who.remember) = (name.clone(), token.clone(), true);
            // Steam's own program would be thrown out if it had the same number.
            let time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
            let number = time.map_or(1, |time| time.subsec_nanos());
            who.place = Some(Place { number: Some(number) });
        } else {
            (who.account, who.guest) = ("anonymous".into(), "anonymous".into());
        }
        let header = Header { steam_id: self.steam_id, ..Header::default() };
        self.send(kind::LOG_ON, &header, &who)?;
        let answer = self.wait(|received| received.kind == kind::LOGGED_ON)?;
        let LoggedOn { result } = decode(&answer.body)?;
        match result {
            // A wrong token, or one that was revoked or has expired.
            Some(5 | 15 | 26 | 27 | 63 | 65 | 85) if account.is_some() => {
                return Err(Failure::LoggedOut);
            }
            // One that is too busy says so here, but others are not.
            _ => check(result, "").map_err(|failure| Failure::Lost(failure.into_text()))?,
        }
        self.session = answer.header.session;
        self.steam_id = answer.header.steam_id;
        Ok(())
    }

    fn call<T: Message + Default>(
        &mut self,
        method: &str,
        request: &impl Message,
    ) -> Result<T, Failure> {
        let answer = self.ask((kind::CALL, kind::ANSWER), method, request)?;
        check(answer.header.result, &answer.header.error)?;
        decode(&answer.body)
    }

    fn ask(
        &mut self,
        (question, answer): (u32, u32),
        method: &str,
        request: &impl Message,
    ) -> Result<Received, Failure> {
        self.jobs += 1;
        let job = self.jobs;
        let header = Header { job, method: method.into(), realm: 1, ..self.header() };
        self.send(question, &header, request)?;
        let answer =
            self.wait(|received| received.kind == answer && received.header.answers == job)?;
        self.used = Instant::now();
        // It is only there to say that nothing has happened.
        let alive = self.header();
        let _ = self.send(kind::HEARTBEAT, &alive, &());
        Ok(answer)
    }

    fn header(&self) -> Header {
        Header { steam_id: self.steam_id, session: self.session, ..Header::default() }
    }

    fn send(&mut self, kind: u32, header: &Header, body: &impl Message) -> Result<(), Failure> {
        let message = encode(kind, header, &body.encode_to_vec());
        self.socket.send(Frame::binary(message)).map_err(Failure::lost)
    }

    /// Skips everything else, which nobody has asked for.
    fn wait(&mut self, wanted: impl Fn(&Received) -> bool) -> Result<Received, Failure> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            while let Some(received) = self.waiting.pop_front() {
                if wanted(&received) {
                    return Ok(received);
                }
                if received.kind == kind::LOGGED_OFF {
                    return Err(Failure::lost("it has ended the connection"));
                }
            }
            if Instant::now() > deadline {
                return Err(Failure::lost("it takes too long to answer"));
            }
            match self.socket.read().map_err(Failure::lost)? {
                Frame::Binary(message) => unpack(&message, &mut self.waiting)?,
                Frame::Close(_) => return Err(Failure::lost("it has ended the connection")),
                _ => {}
            }
        }
    }
}

fn encode(kind: u32, header: &Header, body: &[u8]) -> Vec<u8> {
    let header = header.encode_to_vec();
    let mut message = Vec::with_capacity(8 + header.len() + body.len());
    message.extend((kind | HAS_HEADER).to_le_bytes());
    message.extend((header.len() as u32).to_le_bytes());
    message.extend(header);
    message.extend(body);
    message
}

fn decode<T: Message + Default>(body: &[u8]) -> Result<T, Failure> {
    T::decode(body).map_err(|_| garbled())
}

fn garbled() -> Failure {
    Failure::lost("it sent something unexpected")
}

/// Takes the first four bytes off as a number.
fn number(from: &mut &[u8]) -> Option<u32> {
    let (first, rest) = from.split_first_chunk()?;
    *from = rest;
    Some(u32::from_le_bytes(*first))
}

/// Adds a message to the others, or all of those that are inside of it.
fn unpack(message: &[u8], into: &mut VecDeque<Received>) -> Result<(), Failure> {
    let mut rest = message;
    let kind = number(&mut rest).ok_or_else(garbled)?;
    if kind & HAS_HEADER == 0 {
        // Very old ones, none of which matter here.
        return Ok(());
    }
    let kind = kind & !HAS_HEADER;
    let length = number(&mut rest).ok_or_else(garbled)? as usize;
    let (header, body) = rest.split_at_checked(length).ok_or_else(garbled)?;
    if kind != kind::MULTI {
        into.push_back(Received { kind, header: decode(header)?, body: body.into() });
        return Ok(());
    }

    let Multi { unpacked, body } = decode(body)?;
    let body = if unpacked == 0 {
        body
    } else {
        let mut all = Vec::new();
        let mut from = GzDecoder::new(&body[..]).take(LARGEST);
        from.read_to_end(&mut all).map_err(|_| garbled())?;
        all
    };
    let mut rest = &body[..];
    while !rest.is_empty() {
        let length = number(&mut rest).ok_or_else(garbled)? as usize;
        let (message, others) = rest.split_at_checked(length).ok_or_else(garbled)?;
        // They are never inside of each other, which could go on forever.
        if message.first_chunk().map(|kind| u32::from_le_bytes(*kind))
            != Some(kind::MULTI | HAS_HEADER)
        {
            unpack(message, into)?;
        }
        rest = others;
    }
    Ok(())
}

/// Steam reports how something went as a number, 1 being the only good one.
fn check(result: Option<i32>, details: &str) -> Result<(), Failure> {
    let text = match result.unwrap_or(1) {
        1 => return Ok(()),
        // The server is about to be restarted, or has too much to do.
        3 | 20 | 21 | 48 => return Err(Failure::lost("this server is not available right now")),
        10 | 16 => "Steam is busy right now. Try again in a while.".into(),
        84 | 87 => "Steam allows no more requests for now. Try again in a while.".into(),
        number if details.is_empty() => format!("Steam refused the request (error {number})."),
        number => format!("Steam refused the request (error {number}: {details})."),
    };
    Err(Failure::Refused(text))
}

#[cfg(test)]
mod tests {
    use super::messages::{Files, QueryFiles};
    use super::*;
    use flate2::{write::GzEncoder, Compression};
    use serde_json::json;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn answer(job: u64, total: u32) -> Vec<u8> {
        let header = Header { answers: job, result: Some(1), ..Header::default() };
        encode(kind::ANSWER, &header, &Files { total, files: Vec::new() }.encode_to_vec())
    }

    /// Several in one, as Steam likes to send them.
    fn together(messages: &[Vec<u8>], compress: bool) -> Vec<u8> {
        let mut all = Vec::new();
        for message in messages {
            all.extend((message.len() as u32).to_le_bytes());
            all.extend(message);
        }
        let unpacked = if compress { all.len() as u32 } else { 0 };
        if compress {
            let mut to = GzEncoder::new(Vec::new(), Compression::fast());
            to.write_all(&all).unwrap();
            all = to.finish().unwrap();
        }
        encode(kind::MULTI, &Header::default(), &Multi { unpacked, body: all }.encode_to_vec())
    }

    /// Makes the answer to a job.
    type Answer = fn(u64) -> Vec<u8>;

    fn next(socket: &mut WebSocket<TcpStream>) -> Received {
        loop {
            let mut all = VecDeque::new();
            unpack(&socket.read().unwrap().into_data(), &mut all).unwrap();
            let received = all.pop_front().unwrap();
            if received.kind != kind::HEARTBEAT {
                return received;
            }
        }
    }

    /// Lets people in like Steam does, then answers with these. Hangs up after the last.
    fn stand_in(visits: Vec<Vec<Answer>>) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            for answers in visits {
                let mut socket = tungstenite::accept(listener.accept().unwrap().0).unwrap();
                assert_eq!(next(&mut socket).kind, kind::HELLO);
                let guest = next(&mut socket);
                assert_eq!((guest.kind, guest.header.steam_id), (kind::LOG_ON, GUEST));
                let header = Header { steam_id: 77, session: 5, ..Header::default() };
                let body = LoggedOn { result: Some(1) }.encode_to_vec();
                socket.send(Frame::binary(encode(kind::LOGGED_ON, &header, &body))).unwrap();
                for answer in answers {
                    let question = next(&mut socket);
                    assert_eq!(question.kind, kind::CALL);
                    assert_eq!((question.header.steam_id, question.header.session), (77, 5));
                    assert_eq!(question.header.method, "PublishedFile.QueryFiles#1");
                    let request = QueryFiles::decode(&question.body[..]).unwrap();
                    assert_eq!(request.text, "rain");
                    socket.send(Frame::binary(answer(question.header.job))).unwrap();
                }
            }
        });
        (address, server)
    }

    fn ask(steam: &Steam, address: &str, visits: &AtomicUsize) -> Result<u32, Failure> {
        let connect = || {
            visits.fetch_add(1, Ordering::Relaxed);
            open(&format!("ws://{address}/cmsocket/"), address, None)
        };
        let request = QueryFiles { text: "rain".into(), ..QueryFiles::default() };
        steam
            .with(connect, |c| c.call::<Files>("PublishedFile.QueryFiles#1", &request))
            .map(|files| files.total)
    }

    #[test]
    fn questions_and_answers() {
        let (address, server) = stand_in(vec![
            vec![
                |job| answer(job, 10),
                // The answer to something else comes first.
                |job| together(&[answer(job + 1, 0), answer(job, 20)], true),
                |job| together(&[answer(job, 30)], false),
                |job| {
                    let header = Header { answers: job, result: Some(84), ..Header::default() };
                    encode(kind::ANSWER, &header, &[])
                },
                // Has to be asked again over another connection.
                |_| encode(kind::LOGGED_OFF, &Header::default(), &[]),
            ],
            vec![|job| answer(job, 40)],
        ]);
        let (steam, visits) = (Steam::default(), AtomicUsize::new(0));
        for total in [10, 20, 30] {
            assert_eq!(ask(&steam, &address, &visits), Ok(total));
        }
        let refused = ask(&steam, &address, &visits);
        assert!(matches!(&refused, Err(Failure::Refused(why)) if why.contains("no more")));
        assert_eq!(visits.load(Ordering::Relaxed), 1, "one connection is enough");
        assert_eq!(ask(&steam, &address, &visits), Ok(40));
        assert_eq!(visits.load(Ordering::Relaxed), 2);
        server.join().unwrap();
    }

    #[test]
    fn nobody_there() {
        // Other tests never get this port.
        let result = ask(&Steam::default(), "127.0.0.1:1", &AtomicUsize::new(0));
        assert!(result.unwrap_err().into_text().starts_with("Could not reach Steam: "));
    }

    #[test]
    fn garbled_messages_are_refused() {
        let good = together(&[answer(1, 2), answer(2, 3)], true);
        let mut all = VecDeque::new();
        unpack(&good, &mut all).unwrap();
        assert_eq!(all.iter().map(|m| m.header.answers).collect::<Vec<_>>(), [1, 2]);
        for length in 0..good.len() {
            // With nothing after its start, it is one without any messages.
            let fine = length == 8;
            let mut all = VecDeque::new();
            assert_eq!(unpack(&good[..length], &mut all).is_ok(), fine, "{length}");
            assert!(all.is_empty());
        }
        // Lengths that lead out of the message.
        let mut bad = answer(1, 2);
        bad[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(unpack(&bad, &mut VecDeque::new()), Err(garbled()));
        // One that has itself inside, and so on.
        let mut nested = together(&[good], false);
        for _ in 0..3 {
            nested = together(&[nested], false);
        }
        let mut all = VecDeque::new();
        unpack(&nested, &mut all).unwrap();
        assert!(all.is_empty());
    }

    #[test]
    fn picking_servers() {
        let server = |endpoint: &str, kind: &str, realm: &str| json!({ "endpoint": endpoint, "type": kind, "realm": realm });
        let list = json!({ "response": { "serverlist": [
            server("a:1", "netfilter", "steamglobal"),
            server("b:2", "websockets", "steamchina"),
            server("c:3", "websockets", "steamglobal"),
            { "endpoint": 5 },
        ]}});
        assert_eq!(servers(&list).collect::<Vec<_>>(), ["c:3"]);
        assert_eq!(servers(&json!(null)).count(), 0);
    }

    /// `cargo test -p walltone-app really -- --ignored --nocapture`
    #[test]
    #[ignore = "asks the real Steam"]
    fn really_ask_steam() {
        let http = crate::api::Http::default();
        for text in ["", "lake", "rain"] {
            let mut query = crate::api::Query { text: text.into(), page: 1, ..Default::default() };
            query.chosen.insert("genre", vec!["Nature".into()]);
            let provider = crate::api::Provider::Workshop;
            provider.adapt(&mut query);
            let since = Instant::now();
            let page = provider.search(&http, &query, "").unwrap();
            println!("{text:?}: {} of {} in {:?}", page.items.len(), page.total, since.elapsed());
            println!("  {:?}", page.items[0]);
            assert!(page.items.len() > 50 && page.next == Some(2));
            assert!(page.items.iter().all(|item| item.tags.contains(&"Nature".into())));
            assert!(page.items.iter().filter(|i| i.facts.as_ref().unwrap().bytes > 0).count() > 50);
        }
    }

    /// Something for a game that lets guests do this.
    #[test]
    #[ignore = "downloads from the real Steam"]
    fn really_download() {
        let folder = std::env::temp_dir().join(format!("walltone-guest-{}", std::process::id()));
        let http = ureq::Agent::new_with_defaults();
        let mut shares = Vec::new();
        let since = Instant::now();
        let id = std::env::var("ITEM").map_or(104_691_717, |id| id.parse().unwrap());
        let result = Steam::default().download(
            &http,
            None,
            (4000, id),
            &folder,
            &crate::api::Stop::default(),
            &mut |share| shares.push(share),
        );
        println!("{result:?} in {:?}, {} steps", since.elapsed(), shares.len());
        for file in std::fs::read_dir(&folder).unwrap().flatten() {
            println!("{:?} {}", file.file_name(), file.metadata().unwrap().len());
        }
        assert_eq!((result, shares.last()), (Ok(()), Some(&1.0)));
        std::fs::remove_dir_all(&folder).unwrap();
        // Nobody gives this one to guests.
        let result = Steam::default().download(
            &http,
            None,
            (431_960, 2_583_499_659),
            &folder,
            &crate::api::Stop::default(),
            &mut |_| (),
        );
        assert!(matches!(result, Err(Problem::Other(why)) if why.contains("has to own")));
    }
}
