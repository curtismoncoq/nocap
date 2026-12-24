//! A local HTTP server standing in for the Hugging Face Hub, and the synthetic
//! cache it downloads into.
#![allow(dead_code)] // Each test file uses a different subset.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::support::{Run, Sandbox};

pub const NANO: &str = "cohere-transcribe-2.0-nano";
pub const REPO: &str = "models--handy-computer--cohere-transcribe-2.0-nano-gguf";
pub const WEIGHTS: &str = "tiny nano weights";
pub const SHA256: &str = "9f94a76cbf4cefc77f8d04b6c86b2b5b83fa9ef111ba541d5ca4ebcf39a43a22";
pub const PINNED: &str = "1111111111111111111111111111111111111111";
pub const OTHER: &str = "2222222222222222222222222222222222222222";
pub const FILE: &str = "cohere-transcribe-2.0-nano-Q8_0.gguf";

/// How to answer one download request.
#[derive(Clone, Copy)]
pub enum Get {
    /// The whole file, or the requested range of it.
    Full,
    /// The whole file even if a range was requested.
    IgnoreRange,
    /// Promise the whole response but hang up after this many bytes.
    Cut(usize),
    /// Send this many bytes, then nothing until released.
    Stall(usize),
    /// An error status, with a `Retry-After` in seconds.
    Status(u16, u64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub range: Option<String>,
}

struct State {
    /// What the Hub serves, and what it claims about it.
    body: Vec<u8>,
    etag: String,
    size: usize,
    head_status: u16,
    script: VecDeque<Get>,
    requests: Vec<Request>,
    released: bool,
}

pub struct StubHub {
    url: String,
    state: Arc<Mutex<State>>,
}

impl StubHub {
    pub fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State {
            body: WEIGHTS.into(),
            etag: SHA256.into(),
            size: WEIGHTS.len(),
            head_status: 302,
            script: VecDeque::new(),
            requests: Vec::new(),
            released: false,
        }));
        let shared = state.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let state = shared.clone();
                thread::spawn(move || serve(stream.unwrap(), &state));
            }
        });
        Self { url, state }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn serve(&self, body: &str) {
        let mut state = self.state.lock().unwrap();
        state.body = body.into();
    }

    pub fn claim(&self, etag: &str, size: usize) {
        let mut state = self.state.lock().unwrap();
        (state.etag, state.size) = (etag.into(), size);
    }

    pub fn head_status(&self, status: u16) {
        self.state.lock().unwrap().head_status = status;
    }

    /// Answers for the next downloads; after them, `Full`.
    pub fn script(&self, script: &[Get]) {
        self.state.lock().unwrap().script = script.iter().copied().collect();
    }

    pub fn release(&self) {
        self.state.lock().unwrap().released = true;
    }

    pub fn requests(&self) -> Vec<Request> {
        self.state.lock().unwrap().requests.clone()
    }

    /// How often the Hub was asked to describe a file.
    pub fn descriptions(&self) -> usize {
        self.requests()
            .iter()
            .filter(|r| r.method == "HEAD")
            .count()
    }

    pub fn downloads(&self) -> usize {
        self.ranges().len()
    }

    /// The `Range` of every download that reached the CDN, in order.
    pub fn ranges(&self) -> Vec<Option<String>> {
        self.requests()
            .into_iter()
            .filter(|r| r.method == "GET" && r.path.starts_with("/cdn/"))
            .map(|r| r.range)
            .collect()
    }

    /// The command under test, pointed at this Hub and the synthetic catalog.
    pub fn command(&self, sandbox: &Sandbox) -> Command {
        let mut command = sandbox.command();
        command
            .env(
                "NOCAP_TEST_CATALOG",
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/models/catalog.json"
                ),
            )
            .env("NOCAP_TEST_HUB", &self.url);
        command
    }

    pub fn run(&self, sandbox: &Sandbox, args: &[&str]) -> Run {
        finished(self.command(sandbox).args(args).output().unwrap())
    }
}

pub fn finished(output: std::process::Output) -> Run {
    Run {
        code: output.status.code().expect("nocap was killed by a signal"),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

fn serve(stream: TcpStream, state: &Mutex<State>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut stream = stream;
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut words = line.split_whitespace().map(str::to_owned);
    let (method, path) = (words.next().unwrap(), words.next().unwrap());
    let mut range = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("range")
        {
            range = Some(value.trim().to_owned());
        }
    }

    let (body, etag, size, head_status, get) = {
        let mut state = state.lock().unwrap();
        state.requests.push(Request {
            method: method.clone(),
            path: path.clone(),
            range: range.clone(),
        });
        let cdn = method == "GET" && path.starts_with("/cdn/");
        let get = cdn.then(|| state.script.pop_front().unwrap_or(Get::Full));
        (
            state.body.clone(),
            state.etag.clone(),
            state.size,
            state.head_status,
            get,
        )
    };
    let mut head = |status: u16, headers: &str| {
        let _ = write!(
            stream,
            "HTTP/1.1 {status} Stub\r\nConnection: close\r\n{headers}\r\n"
        );
    };

    let resolve = format!("/handy-computer/{NANO}-gguf/resolve/{PINNED}/{FILE}");
    let Some(get) = get else {
        if path != resolve {
            return head(404, "Content-Length: 0\r\n");
        }
        // Like the Hub: the file's identity on the first response, and a
        // redirect to a signed CDN address.
        let linked = if head_status == 302 {
            format!("X-Linked-Etag: \"{etag}\"\r\nX-Linked-Size: {size}\r\n")
        } else {
            String::new()
        };
        return head(
            head_status,
            &format!("{linked}Location: /cdn/blob?signature=secret\r\nContent-Length: 0\r\n"),
        );
    };

    if let Get::Status(status, retry_after) = get {
        let headers = format!("Retry-After: {retry_after}\r\nContent-Length: 0\r\n");
        return head(status, &headers);
    }
    let start = match (&range, get) {
        (Some(range), Get::Full | Get::Cut(_) | Get::Stall(_)) => {
            range["bytes=".len()..range.len() - 1].parse().unwrap()
        }
        _ => 0,
    };
    let rest = &body[start..];
    let mut headers = format!("Content-Length: {}\r\n", rest.len());
    if start > 0 {
        headers += &format!(
            "Content-Range: bytes {start}-{}/{}\r\n",
            body.len() - 1,
            body.len()
        );
    }
    head(if start > 0 { 206 } else { 200 }, &headers);
    let sent = match get {
        Get::Cut(sent) | Get::Stall(sent) => sent,
        _ => rest.len(),
    };
    let _ = stream.write_all(&rest[..sent]);
    let _ = stream.flush();
    if let Get::Stall(_) = get {
        wait_until("the stall is released", || state.lock().unwrap().released);
        let _ = stream.write_all(&rest[sent..]);
    }
}

pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "gave up waiting until {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

pub fn repo(sandbox: &Sandbox) -> PathBuf {
    sandbox.path("hf/hub").join(REPO)
}

pub fn snapshot_file(sandbox: &Sandbox) -> PathBuf {
    repo(sandbox).join("snapshots").join(PINNED).join(FILE)
}

pub fn blob(sandbox: &Sandbox) -> PathBuf {
    repo(sandbox).join("blobs").join(SHA256)
}

pub fn partial(sandbox: &Sandbox) -> PathBuf {
    repo(sandbox)
        .join("blobs")
        .join(format!("{SHA256}.nocap.incomplete"))
}

pub fn lock(sandbox: &Sandbox) -> PathBuf {
    sandbox
        .path("hf/hub/.locks")
        .join(REPO)
        .join(format!("{SHA256}.lock"))
}
