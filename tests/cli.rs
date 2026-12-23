//! Help, version and usage errors.

mod support;

use support::Sandbox;

#[test]
fn prints_help_and_version() {
    let sandbox = Sandbox::new();

    let help = sandbox.run(&["--help"]);
    assert_eq!((help.code, help.stderr.as_str()), (0, ""));
    assert!(
        help.stdout.contains("Usage: nocap [OPTIONS] <INPUT>"),
        "{}",
        help.stdout
    );

    let version = sandbox.run(&["--version"]);
    assert_eq!(version.code, 0);
    assert_eq!(
        version.stdout,
        format!("nocap {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn usage_errors_are_invalid_input() {
    let sandbox = Sandbox::new();

    for args in [&[] as &[&str], &["--nope"], &["one", "two"]] {
        let run = sandbox.run(args);

        assert_eq!(run.code, 2, "{args:?}");
        assert_eq!(run.stdout, "", "{args:?}");
        assert!(
            run.stderr.starts_with("error[INVALID_INPUT]: "),
            "{}",
            run.stderr
        );
    }
}
