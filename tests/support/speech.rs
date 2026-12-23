//! A sandbox that can transcribe: substitute media tools and inference, and
//! tiny weights for two models. For debug builds, where the overrides exist.

use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Run, Sandbox};

pub const URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
pub const NANO: &str = "cohere-transcribe-2.0-nano";
pub const WHISPER: &str = "whisper-large-v3-turbo";
/// Weights in the fixture catalog, by model.
const WEIGHTS: [(&str, &str, &str); 2] = [
    (
        NANO,
        "1111111111111111111111111111111111111111",
        "tiny nano weights",
    ),
    (
        WHISPER,
        "1111111111111111111111111111111111111111",
        "tiny turbo weights",
    ),
];
/// How long anything may take before a test fails.
const DEADLINE: Duration = Duration::from_secs(20);

/// Seconds of loud 16 kHz mono `f32`, which the substitute ffmpeg passes on.
pub fn audio(seconds: usize) -> Vec<u8> {
    0.25f32.to_le_bytes().repeat(seconds * 16000)
}

/// An audio-only format of a video.
pub fn format(id: &str, language: &str, original: bool) -> Value {
    json!({
        "format_id": id, "vcodec": "none", "acodec": "opus", "abr": 50,
        "language": language, "protocol": "https",
        "language_preference": if original { 10 } else { -1 },
    })
}

/// A four second video in English with a German dub, two chapters and no
/// captions.
pub fn video() -> Value {
    json!({
        "title": "How Tides Work", "duration": 4, "language": "en",
        "chapters": [
            { "start_time": 0, "end_time": 2, "title": "The moon" },
            { "start_time": 2, "end_time": 4, "title": "The sun" },
        ],
        "formats": [format("251", "en", true), format("251-de", "de", false)],
    })
}

/// `video()` with these fields replaced.
pub fn video_with(fields: Value) -> Value {
    let mut video = video();
    for (name, value) in fields.as_object().unwrap() {
        video[name] = value.clone();
    }
    video
}

/// What the engine says: one piece from each start, a second long.
pub fn said(language: Option<&str>, pieces: &[(f64, &str)]) -> Value {
    let pieces: Vec<Value> = pieces
        .iter()
        .map(|(start, text)| json!({ "start": start, "end": start + 1.0, "text": text, "words": [] }))
        .collect();
    json!({ "language": language, "pieces": pieces })
}

/// Tools, weights, the video `URL` names and the local file `talk.m4a`.
pub fn sandbox(video: &Value) -> Sandbox {
    let sandbox = Sandbox::new();
    for tool in ["ffmpeg", "ffprobe"] {
        symlink(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/support/fake-{tool}")),
            sandbox.path(&format!("bin/{tool}")),
        )
        .unwrap();
    }
    for (model, revision, contents) in WEIGHTS {
        let file = match model {
            NANO => "cohere-transcribe-2.0-nano-Q8_0.gguf",
            _ => "whisper-large-v3-turbo-Q8_0.gguf",
        };
        let snapshot = sandbox.path(&format!(
            "hf/hub/models--handy-computer--{model}-gguf/snapshots/{revision}"
        ));
        fs::create_dir_all(&snapshot).unwrap();
        fs::write(snapshot.join(file), contents).unwrap();
    }
    sandbox.fake("info.json", &video.to_string());
    for format in video["formats"].as_array().unwrap() {
        let id = format["format_id"].as_str().unwrap();
        fs::write(sandbox.path(&format!("fake/media.{id}")), audio(4)).unwrap();
    }
    fs::write(sandbox.path("work/talk.m4a"), audio(4)).unwrap();
    engine(&sandbox, said(Some("en"), &[(0.5, "Heard words.")]));
    sandbox
}

pub fn engine(sandbox: &Sandbox, script: Value) {
    sandbox.fake("engine.json", &script.to_string());
}

pub fn configure(sandbox: &Sandbox, toml: &str) {
    fs::create_dir_all(sandbox.path("config/nocap")).unwrap();
    fs::write(sandbox.path("config/nocap/config.toml"), toml).unwrap();
}

pub fn command(sandbox: &Sandbox) -> Command {
    let mut command = sandbox.command();
    command
        .env(
            "NOCAP_TEST_CATALOG",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/models/catalog.json"),
        )
        .env("NOCAP_TEST_INFERENCE", sandbox.path("fake/engine.json"));
    command
}

pub fn run(sandbox: &Sandbox, args: &[&str]) -> Run {
    Running::start(sandbox, args).finish()
}

/// The JSON transcript of a successful, silent run.
pub fn document(sandbox: &Sandbox, args: &[&str]) -> Value {
    let run = run(sandbox, &[&["--quiet", "--json"], args].concat());
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{args:?}");
    serde_json::from_str(&run.stdout).unwrap()
}

/// How many transcriptions have started.
pub fn inferences(sandbox: &Sandbox) -> usize {
    fs::read_to_string(sandbox.path("fake/engine.json.runs")).map_or(0, |runs| runs.lines().count())
}

/// How many yt-dlp runs asked for audio.
pub fn downloads(sandbox: &Sandbox) -> usize {
    sandbox
        .calls()
        .iter()
        .filter(|call| call.iter().any(|arg| arg == "--format"))
        .count()
}

pub fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + DEADLINE;
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Make the engine wait, or let it go.
pub fn hold(sandbox: &Sandbox) {
    sandbox.fake("engine.json.hold", "");
}

pub fn release(sandbox: &Sandbox) {
    fs::remove_file(sandbox.path("fake/engine.json.hold")).unwrap();
}

/// A running nocap, killed if the test ends first.
pub struct Running {
    child: Child,
    lines: mpsc::Receiver<String>,
    stderr: String,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Running {
    pub fn start(sandbox: &Sandbox, args: &[&str]) -> Self {
        let mut command = command(sandbox);
        command.args(args);
        Self::spawn(command)
    }

    pub fn spawn(mut command: Command) -> Self {
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = child.stderr.take().unwrap();
        let (send, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let _ = send.send(line.unwrap_or_default() + "\n");
            }
        });
        Self {
            child,
            lines,
            stderr: String::new(),
        }
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn running(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    /// Return once a line of stderr says `text`.
    pub fn says(&mut self, text: &str) {
        while !self.stderr.contains(text) {
            let line = self.lines.recv_timeout(DEADLINE);
            self.stderr += &line.unwrap_or_else(|_| panic!("no {text:?} in {:?}", self.stderr));
        }
    }

    /// Send a signal, to the whole group if it leads one.
    pub fn signal(&self, name: &str, group: bool) {
        let target = format!("{}{}", if group { "-" } else { "" }, self.id());
        let kill = Command::new("/bin/kill")
            .args(["-s", name, "--", &target])
            .status()
            .unwrap();
        assert!(kill.success());
    }

    /// Wait for it to end by a signal or otherwise.
    pub fn ended(&mut self) {
        let child = &mut self.child;
        until("the process to end", || child.try_wait().unwrap().is_some());
    }

    pub fn finish(mut self) -> Run {
        // Read while waiting, so that a full pipe cannot stall it.
        let mut stdout = self.child.stdout.take().unwrap();
        let reader = thread::spawn(move || {
            let mut text = String::new();
            stdout.read_to_string(&mut text).unwrap();
            text
        });
        self.ended();
        let status = self.child.wait().unwrap();
        while let Ok(line) = self.lines.recv_timeout(DEADLINE) {
            self.stderr += &line;
        }
        Run {
            code: status.code().expect("nocap was killed by a signal"),
            stdout: reader.join().unwrap(),
            stderr: std::mem::take(&mut self.stderr),
        }
    }
}
