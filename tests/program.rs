//! The program itself, started with environment variables as a container starts it.

use std::{
    net::TcpListener,
    process::{Command, Stdio},
    time::Duration,
};

fn ferret(settings: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ferret-mcp"));
    command.env_clear().stdout(Stdio::null()).stderr(Stdio::piped()).env("FERRET_SEARXNG", "http://searxng:8080").envs(settings.iter().copied());
    command
}

#[test]
fn it_starts_with_one_token_and_reports_its_health() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let listen = format!("0.0.0.0:{port}");
    // Compose passes settings that are not set as empty.
    let empty = ["FERRET_TOKENS", "FERRET_DATABASE", "FERRET_DATABASE_PASSWORD_FILE", "FERRET_ENGINES", "FERRET_DISCUSSIONS", "FERRET_LANGUAGE"];
    let mut settings = vec![("FERRET_LISTEN", listen.as_str()), ("FERRET_TOKEN", "0123456789abcdef")];
    settings.extend(empty.map(|name| (name, "")));
    let healthy = || ferret(&settings).arg("--health").output().unwrap().status.success();
    assert!(!healthy());
    let mut server = ferret(&settings).spawn().unwrap();
    let well = (0..50).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        healthy()
    });
    server.kill().unwrap();
    server.wait().unwrap();
    assert!(well);
}

#[test]
fn it_refuses_unsafe_or_wrong_settings_and_says_why() {
    let token = ("FERRET_TOKEN", "0123456789abcdef");
    let all = ("FERRET_LISTEN", "0.0.0.0:0");
    for (settings, why) in [
        (vec![], "set FERRET_TOKEN"),
        (vec![("FERRET_TOKEN", "short")], "shorter than 16"),
        (vec![("FERRET_OPEN", "true"), all], "only on a loopback address"),
        (vec![("FERRET_OPEN", "true"), token], "not both"),
        (vec![("FERRET_TOKENS", "/missing")], "cannot read /missing"),
        (vec![token, ("FERRET_RESULTS", "99")], "99 is not in 1..=20"),
        (vec![token, ("FERRET_DATABASE", "nonsense")], "database address is not valid"),
    ] {
        let output = ferret(&settings).output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && said.contains(why), "{settings:?}: {said}");
        assert!(!said.contains(token.1), "{said}");
    }
}
