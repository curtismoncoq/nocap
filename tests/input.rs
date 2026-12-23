//! Which links and IDs are accepted, and what they normalize to.

mod support;

use support::Sandbox;

const ID: &str = "dQw4w9WgXcQ";
const URL: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";

#[test]
fn accepts_every_link_form_and_bare_ids() {
    for input in [
        ID,
        URL,
        "http://youtube.com/watch?v=dQw4w9WgXcQ",
        "youtube.com/watch?v=dQw4w9WgXcQ",
        "https://m.youtube.com/watch?v=dQw4w9WgXcQ",
        "https://youtu.be/dQw4w9WgXcQ",
        "youtu.be/dQw4w9WgXcQ?si=tracking",
        "https://www.youtube.com/embed/dQw4w9WgXcQ",
        "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ",
        "https://www.youtube.com/shorts/dQw4w9WgXcQ?feature=share",
        "https://www.youtube.com/live/dQw4w9WgXcQ",
        "https://www.youtube.com/watch?list=PL123&index=4&v=dQw4w9WgXcQ&pp=abc",
    ] {
        let sandbox = Sandbox::with_fixture("talk");

        let run = sandbox.run(&[input]);

        assert_eq!(run.code, 0, "{input}: {}", run.stderr);
        assert!(run.stdout.contains(&format!("- URL: {URL}\n")), "{input}");
        assert!(!run.stdout.contains("Linked time"), "{input}");
        assert_eq!(sandbox.calls()[0].last().unwrap(), URL, "{input}");
    }
}

#[test]
fn preserves_the_linked_time_and_returns_the_full_transcript() {
    for (input, time) in [
        ("https://youtu.be/dQw4w9WgXcQ?t=42", "0:42"),
        ("https://youtu.be/dQw4w9WgXcQ?t=90s", "1:30"),
        (
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=1h2m3s",
            "1:02:03",
        ),
        ("https://www.youtube.com/embed/dQw4w9WgXcQ?start=75", "1:15"),
        ("https://www.youtube.com/watch?v=dQw4w9WgXcQ#t=2m", "2:00"),
    ] {
        let sandbox = Sandbox::with_fixture("talk");

        let run = sandbox.run(&[input]);

        assert!(
            run.stdout.contains(&format!("- Linked time: {time}\n")),
            "{input}: {}",
            run.stdout
        );
        assert!(run.stdout.contains("The moon pulls"), "{input}");
    }
}

#[test]
fn rejects_non_video_inputs_without_running_anything() {
    for input in [
        "",
        "not a video",
        "tooShort",
        "https://vimeo.com/123456789",
        "https://notyoutube.com/watch?v=dQw4w9WgXcQ",
        "ftp://youtube.com/watch?v=dQw4w9WgXcQ",
        "https://www.youtube.com/",
        "https://www.youtube.com/@channel",
        "https://www.youtube.com/playlist?list=PL123",
        "https://www.youtube.com/watch?list=PL123",
        "https://www.youtube.com/watch?v=short",
        "https://www.youtube.com/embed/videoseries?list=PL123",
        "https://www.youtube.com/embed/live_stream?channel=UC123",
    ] {
        let sandbox = Sandbox::with_fixture("talk");

        let run = sandbox.run(&[input]);

        assert_eq!(run.code, 2, "{input}: {}", run.stderr);
        assert_eq!(run.stdout, "", "{input}");
        assert!(run.stderr.starts_with("error[INVALID_INPUT]: "), "{input}");
        assert!(sandbox.calls().is_empty(), "{input}");
    }
}

#[test]
fn an_existing_file_is_not_mistaken_for_a_video_id() {
    let sandbox = Sandbox::with_fixture("talk");
    std::fs::write(sandbox.path("work").join(ID), "").unwrap();

    let run = sandbox.run(&[ID]);

    // A local file then needs a model, or a platform that can run one.
    let apple_silicon = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    assert_eq!(run.code, if apple_silicon { 2 } else { 5 });
    assert!(sandbox.calls().is_empty());
}

#[test]
fn shell_syntax_in_a_link_is_never_interpreted() {
    let sandbox = Sandbox::with_fixture("talk");

    let run = sandbox.run(&["https://youtu.be/dQw4w9WgXcQ?x=$(touch pwned);`touch pwned`"]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(!sandbox.path("work/pwned").exists());
    assert_eq!(sandbox.calls()[0].last().unwrap(), URL);
}
