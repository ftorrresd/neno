//! A Local Host Session's environment (ADR 0019): which of the Client's
//! variables a Session gets, how big they may be, and how they travel in
//! create, attach and Move requests.

use neno_proto::environment::{
    EnvVar, MAX_ENVIRONMENT_LEN, check_environment, environment_len, session_environment,
};
use neno_proto::{
    Attach, Body, CreateSession, Envelope, MoveSession, decode_payload, encode_frame,
};

fn var(name: &str, value: &str) -> (std::ffi::OsString, std::ffi::OsString) {
    (name.into(), value.into())
}

fn env_var(name: &str, value: &str) -> EnvVar {
    EnvVar {
        name: name.as_bytes().to_vec(),
        value: value.as_bytes().to_vec(),
    }
}

#[test]
fn a_session_gets_the_clients_variables_but_not_nenos_own() {
    let environment = session_environment([
        var("DISPLAY", ":0"),
        var("TERM", "xterm-ghostty"),
        var("COLORTERM", "truecolor"),
        var("NENO_SERVER_BIN", "/x"),
        var("NENO_SESSION_ID", "abc"),
        var("WAYLAND_DISPLAY", "wayland-1"),
        var("NENOX", "kept: not neno's prefix"),
    ]);

    assert_eq!(
        environment,
        [
            env_var("DISPLAY", ":0"),
            env_var("WAYLAND_DISPLAY", "wayland-1"),
            env_var("NENOX", "kept: not neno's prefix"),
        ]
    );
    check_environment(&environment).expect("a valid environment");
}

#[test]
fn variables_that_would_go_over_the_limit_stay_behind() {
    let big = "x".repeat(MAX_ENVIRONMENT_LEN / 2);
    let environment = session_environment([var("A", &big), var("B", &big), var("C", "small")]);

    let names: Vec<&[u8]> = environment.iter().map(|v| &v.name[..]).collect();
    assert_eq!(names, [&b"A"[..], b"C"]);
    assert!(environment_len(&environment) <= MAX_ENVIRONMENT_LEN);
}

#[test]
fn an_environment_a_shell_could_not_be_given_is_refused() {
    let too_big = vec![env_var("A", &"x".repeat(MAX_ENVIRONMENT_LEN))];
    let bad_names = [
        vec![env_var("", "empty")],
        vec![env_var("A=B", "equals")],
        vec![EnvVar {
            name: b"A\0".to_vec(),
            value: b"nul".to_vec(),
        }],
        vec![EnvVar {
            name: b"A".to_vec(),
            value: b"nul\0".to_vec(),
        }],
    ];

    assert!(check_environment(&too_big).is_err());
    for environment in bad_names {
        assert!(check_environment(&environment).is_err(), "{environment:?}");
    }
}

#[test]
fn create_attach_and_move_requests_carry_the_environment_in_field_180() {
    let environment = vec![env_var("DISPLAY", ":1")];
    let requests = [
        Body::CreateSession(CreateSession {
            cols: 80,
            rows: 24,
            environment: environment.clone(),
            ..CreateSession::default()
        }),
        Body::Attach(Attach {
            session_id: "s".into(),
            environment: environment.clone(),
            ..Attach::default()
        }),
        Body::MoveSession(MoveSession {
            session_id: "s".into(),
            environment: environment.clone(),
        }),
    ];
    for body in requests {
        let sent = Envelope::request(3, body);
        let frame = encode_frame(&sent).unwrap();
        // Field 180, length-delimited: the varint of (180 << 3) | 2, then a
        // 13-byte EnvVar of name = 1 and value = 2.
        let field = [0xa2, 0x0b, 13, 0x0a, 7];
        assert!(frame.windows(field.len()).any(|w| w == field), "{frame:x?}");
        assert_eq!(decode_payload(&frame[4..]).unwrap(), sent);
    }
}

#[test]
fn debug_output_names_variables_but_never_shows_their_values() {
    let request = CreateSession {
        environment: vec![env_var("GITHUB_TOKEN", "ghp_secret")],
        ..CreateSession::default()
    };

    let shown = format!("{request:?}");

    assert!(shown.contains("GITHUB_TOKEN"), "{shown}");
    assert!(!shown.contains("ghp_secret"), "{shown}");
}
