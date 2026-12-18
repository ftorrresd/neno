//! Programs in a Session see the Theme of the Client in Control, never the
//! desktop's (themes spec, ADR 0006): its colours and its light/dark
//! answer, a colour-scheme report when it changes, and the colours they set
//! themselves on top until Recovery clears them.
//!
//! Driven through the client core's Session API (`neno_client_core::bridge`)
//! against real `neno-server bridge` processes started in a sandbox. A test
//! program (`programs/theme-probe.sh`) runs in the Session, asks the
//! terminal its colours and shows every reply and report on the screen,
//! which the Client's replica reads back.

mod common;

use std::time::Duration;

use common::{Sandbox, TIMEOUT};
use neno_client_core::bridge::{
    AttachOptions, AttachedSession, Bridge, BridgeOptions, ClientIdentity, Launcher, NewSession,
    SessionEvent,
};
use neno_proto::PresentationFacts;
use neno_theme::{Appearance, Theme};
use neno_vt::{DefaultColors, RenderState, Rgb};

const PROBE: &str = include_str!("programs/theme-probe.sh");

fn launcher(sandbox: &Sandbox) -> Launcher {
    Launcher::Local {
        program: common::server_bin().into(),
        env: sandbox
            .env()
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect(),
    }
}

async fn start(sandbox: &Sandbox, client: &str) -> Bridge {
    Bridge::start(
        launcher(sandbox),
        BridgeOptions {
            client: ClientIdentity::new(client),
            request_timeout: TIMEOUT,
            ..BridgeOptions::default()
        },
    )
    .await
    .expect("start the bridge")
}

async fn create(bridge: &Bridge, sandbox: &Sandbox) -> String {
    let session = bridge
        .create_session(&NewSession::default())
        .await
        .expect("create a Session");
    sandbox.track(&session.session_id);
    std::fs::write(sandbox.home.join("theme-probe.sh"), PROBE).unwrap();
    session.session_id
}

fn theme(name: &str) -> &'static Theme {
    neno_theme::bundled_theme(name).unwrap_or_else(|| panic!("no bundled Theme {name}"))
}

fn packed(colour: neno_theme::Rgb) -> u32 {
    u32::from(colour.r) << 16 | u32::from(colour.g) << 8 | u32::from(colour.b)
}

/// The presentation facts a Client using `theme` sends.
fn facts(theme: &Theme) -> PresentationFacts {
    PresentationFacts {
        background: packed(theme.background()),
        foreground: packed(theme.foreground()),
        cursor: packed(theme.cursor()),
        palette: theme.palette().iter().map(|c| packed(*c)).collect(),
        cell_width: 8,
        cell_height: 16,
        appearance: match theme.appearance() {
            Appearance::Light => neno_proto::Appearance::Light,
            Appearance::Dark => neno_proto::Appearance::Dark,
        } as i32,
    }
}

/// `theme`'s colours as a replica's defaults, as the Client's window sets
/// them.
fn default_colors(theme: &Theme) -> DefaultColors {
    let rgb = |c: neno_theme::Rgb| Rgb::new(c.r, c.g, c.b);
    let mut palette = [Rgb::default(); 256];
    for (slot, colour) in palette.iter_mut().zip(theme.palette()) {
        *slot = rgb(*colour);
    }
    DefaultColors {
        foreground: rgb(theme.foreground()),
        background: rgb(theme.background()),
        cursor: Some(rgb(theme.cursor())),
        palette: Some(palette),
    }
}

/// Attaches as a Client using `theme`: its replica draws in the Theme and
/// the worker gets its facts.
async fn attach(bridge: &Bridge, session: &str, theme: &Theme) -> AttachedSession {
    let mut attached = bridge
        .attach(
            session,
            AttachOptions {
                cols: 120,
                rows: 40,
                presentation: Some(facts(theme)),
                ..AttachOptions::default()
            },
        )
        .await
        .expect("attach");
    attached
        .terminal_mut()
        .unwrap()
        .set_default_colors(&default_colors(theme))
        .unwrap();
    attached
}

fn screen(session: &AttachedSession) -> String {
    session
        .terminal()
        .map(|terminal| terminal.text_with_scrollback().unwrap())
        .unwrap_or_default()
}

/// Applies events until the replica's screen (with scrollback) holds
/// `text`.
async fn wait_for_text(session: &mut AttachedSession, text: &str) {
    let mut seen = Vec::new();
    let found = tokio::time::timeout(TIMEOUT, async {
        while !screen(session).contains(text) {
            match session.next_event().await {
                Some(event) => seen.push(event),
                None => return,
            }
        }
    })
    .await;
    assert!(
        found.is_ok() && screen(session).contains(text),
        "{text:?} never showed up; events {seen:?}; the screen:\n{}",
        screen(session)
    );
}

async fn wait_for_event(
    session: &mut AttachedSession,
    what: &str,
    matches: impl Fn(&SessionEvent) -> bool,
) {
    let found = tokio::time::timeout(TIMEOUT, async {
        while let Some(event) = session.next_event().await {
            if matches(&event) {
                return true;
            }
        }
        false
    })
    .await;
    assert_eq!(found, Ok(true), "no {what}");
}

/// Starts the test program in the Session.
async fn start_probe(session: &mut AttachedSession) {
    session.input(b"bash theme-probe.sh\n".to_vec()).unwrap();
    wait_for_text(session, "probe ready").await;
}

/// Sends the test program a one-key command and waits for what it says.
async fn command(session: &mut AttachedSession, key: &str, says: &str) {
    session.input(key.as_bytes().to_vec()).unwrap();
    wait_for_text(session, says).await;
}

/// What a program learns when it asks, as the bytes of each reply.
#[derive(Debug, PartialEq, Eq)]
struct Answers {
    foreground: String,
    background: String,
    cursor: String,
    colour_1: String,
    colour_200: String,
    light_or_dark: String,
}

impl Answers {
    /// The answers for these colours and light/dark value, as the probe
    /// shows them (`^[` is ESC, `^G` BEL).
    fn of(
        foreground: u32,
        background: u32,
        cursor: u32,
        colour_1: u32,
        colour_200: u32,
        dark: bool,
    ) -> Answers {
        let reply = |code: &str, rgb: u32| {
            let [_, r, g, b] = rgb.to_be_bytes();
            format!("^[]{code};rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}^G")
        };
        Answers {
            foreground: reply("10", foreground),
            background: reply("11", background),
            cursor: reply("12", cursor),
            colour_1: reply("4;1", colour_1),
            colour_200: reply("4;200", colour_200),
            light_or_dark: format!("^[[?997;{}n", if dark { 1 } else { 2 }),
        }
    }

    /// What a program asking a terminal in `theme` learns.
    fn of_theme(theme: &Theme) -> Answers {
        let palette = theme.palette();
        Answers::of(
            packed(theme.foreground()),
            packed(theme.background()),
            packed(theme.cursor()),
            packed(palette[1]),
            packed(palette[200]),
            theme.appearance() == Appearance::Dark,
        )
    }
}

/// The colours the probe sets itself (`c`).
const PROGRAM_FOREGROUND: u32 = 0x102030;
const PROGRAM_BACKGROUND: u32 = 0x405060;
const PROGRAM_CURSOR: u32 = 0x708090;
const PROGRAM_COLOUR_1: u32 = 0xa0b0c0;
const PROGRAM_COLOUR_200: u32 = 0xd0e0f0;

fn program_colours(dark: bool) -> Answers {
    Answers::of(
        PROGRAM_FOREGROUND,
        PROGRAM_BACKGROUND,
        PROGRAM_CURSOR,
        PROGRAM_COLOUR_1,
        PROGRAM_COLOUR_200,
        dark,
    )
}

/// Has the probe ask round `round` of its questions, and returns the
/// replies.
async fn ask(session: &mut AttachedSession, round: u32) -> Answers {
    let (start, done) = (format!("ask {round}"), format!("done {round}"));
    // A Recovered Session's saved screen may show an earlier probe's rounds.
    let count = |session: &AttachedSession| {
        let text = screen(session);
        text.lines().filter(|line| line.trim_end() == done).count()
    };
    let before = count(session);
    session.input(b"a".to_vec()).unwrap();
    let finished = tokio::time::timeout(TIMEOUT, async {
        while count(session) == before {
            if session.next_event().await.is_none() {
                return;
            }
        }
    })
    .await;
    assert!(
        finished.is_ok() && count(session) > before,
        "round {round} never finished; the screen:\n{}",
        screen(session)
    );
    let text = screen(session);
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let last = lines.iter().rposition(|line| *line == start).unwrap();
    let block: Vec<&str> = lines[last + 1..]
        .iter()
        .copied()
        .take_while(|line| *line != done)
        .map(|line| line.strip_prefix("reply ").unwrap_or(line))
        .collect();
    let find = |prefix: &str| {
        let found: Vec<&str> = block
            .iter()
            .copied()
            .filter(|line| line.starts_with(prefix))
            .collect();
        assert_eq!(found.len(), 1, "one {prefix} reply in {block:#?}");
        found[0].to_owned()
    };
    Answers {
        foreground: find("^[]10;"),
        background: find("^[]11;"),
        cursor: find("^[]12;"),
        colour_1: find("^[]4;1;"),
        colour_200: find("^[]4;200;"),
        light_or_dark: find("^[[?997;"),
    }
}

/// The unsolicited colour-scheme reports the probe received so far.
fn reports(session: &AttachedSession) -> Vec<String> {
    screen(session)
        .lines()
        .filter_map(|line| line.trim_end().strip_prefix("report "))
        .map(str::to_owned)
        .collect()
}

/// The default background the replica draws, program changes included.
fn drawn_background(session: &mut AttachedSession) -> Rgb {
    let mut state = RenderState::new().unwrap();
    state.update(session.terminal_mut().unwrap()).unwrap();
    state.colors().background
}

fn rgb(packed: u32) -> Rgb {
    let [_, r, g, b] = packed.to_be_bytes();
    Rgb::new(r, g, b)
}

#[tokio::test]
async fn replies_follow_the_theme_of_the_client_in_control_attached_and_detached() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox, "desk").await;
    let id = create(&bridge, &sandbox).await;
    let latte = theme("Catppuccin Latte");

    let mut session = attach(&bridge, &id, latte).await;
    start_probe(&mut session).await;
    let answers = ask(&mut session, 1).await;
    assert_eq!(answers, Answers::of_theme(latte));
    assert_eq!(answers.light_or_dark, "^[[?997;2n", "Latte is light");
    session.detach(TIMEOUT).await.unwrap();

    // While no Client is attached the worker keeps the last Theme sent. An
    // attach that sends no facts types into the probe without changing it.
    let mut keys = bridge
        .attach(
            &id,
            AttachOptions {
                cols: 120,
                rows: 40,
                ..AttachOptions::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(ask(&mut keys, 2).await, Answers::of_theme(latte));
}

#[tokio::test]
async fn keeping_a_new_theme_tells_programs_that_asked_on_every_colour_change() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox, "desk").await;
    let id = create(&bridge, &sandbox).await;
    let night = theme("Tokyo Night");
    let nord = theme("Nord");
    let latte = theme("Catppuccin Latte");
    assert_eq!(nord.appearance(), Appearance::Dark);

    let mut session = attach(&bridge, &id, night).await;
    start_probe(&mut session).await;
    command(&mut session, "r", "reports on").await;
    assert_eq!(ask(&mut session, 1).await, Answers::of_theme(night));
    assert!(reports(&session).is_empty());

    // Another dark Theme: still a report, so the program reads the colours
    // again.
    session.set_presentation(facts(nord)).unwrap();
    assert_eq!(ask(&mut session, 2).await, Answers::of_theme(nord));
    assert_eq!(reports(&session), ["^[[?997;1n"]);

    session.set_presentation(facts(latte)).unwrap();
    assert_eq!(ask(&mut session, 3).await, Answers::of_theme(latte));
    assert_eq!(reports(&session), ["^[[?997;1n", "^[[?997;2n"]);

    // The same Theme again changes nothing, so nothing is reported.
    session.set_presentation(facts(latte)).unwrap();
    assert_eq!(ask(&mut session, 4).await, Answers::of_theme(latte));
    assert_eq!(reports(&session).len(), 2);
}

#[tokio::test]
async fn colours_a_program_set_survive_a_theme_switch() {
    let sandbox = Sandbox::new();
    let bridge = start(&sandbox, "desk").await;
    let id = create(&bridge, &sandbox).await;
    let night = theme("Tokyo Night");
    let latte = theme("Catppuccin Latte");

    let mut session = attach(&bridge, &id, night).await;
    start_probe(&mut session).await;
    command(&mut session, "c", "set").await;
    assert_eq!(ask(&mut session, 1).await, program_colours(true));
    assert_eq!(drawn_background(&mut session), rgb(PROGRAM_BACKGROUND));

    session.set_presentation(facts(latte)).unwrap();
    session
        .terminal_mut()
        .unwrap()
        .set_default_colors(&default_colors(latte))
        .unwrap();
    // The light/dark answer is the Theme's; the colours stay the program's,
    // in the worker and in the replica.
    assert_eq!(ask(&mut session, 2).await, program_colours(false));
    assert_eq!(drawn_background(&mut session), rgb(PROGRAM_BACKGROUND));
}

#[tokio::test]
async fn each_client_draws_in_its_own_theme_and_replies_follow_control() {
    let sandbox = Sandbox::new();
    let desk_bridge = start(&sandbox, "desk").await;
    let laptop_bridge = start(&sandbox, "laptop").await;
    let id = create(&desk_bridge, &sandbox).await;
    let night = theme("Tokyo Night");
    let latte = theme("Catppuccin Latte");

    let mut desk = attach(&desk_bridge, &id, night).await;
    start_probe(&mut desk).await;
    command(&mut desk, "r", "reports on").await;
    assert_eq!(ask(&mut desk, 1).await, Answers::of_theme(night));

    // The laptop attaches and takes Control: the program hears of its
    // Theme and its replies switch to it.
    let mut laptop = attach(&laptop_bridge, &id, latte).await;
    assert!(laptop.in_control());
    assert_eq!(ask(&mut laptop, 2).await, Answers::of_theme(latte));
    assert_eq!(reports(&laptop), ["^[[?997;2n"]);
    wait_for_text(&mut desk, "done 2").await;
    assert!(!desk.in_control());

    // Each Client draws the Session in its own Theme.
    assert_eq!(drawn_background(&mut desk), rgb(packed(night.background())));
    assert_eq!(
        drawn_background(&mut laptop),
        rgb(packed(latte.background()))
    );

    // Control moves back to the desk: another report, the desk's Theme.
    desk.take_control().unwrap();
    wait_for_event(&mut desk, "Control back", |event| {
        matches!(
            event,
            SessionEvent::Control {
                in_control: true,
                ..
            }
        )
    })
    .await;
    assert_eq!(ask(&mut desk, 3).await, Answers::of_theme(night));
    assert_eq!(reports(&desk), ["^[[?997;2n", "^[[?997;1n"]);
}

#[tokio::test]
async fn recovery_clears_the_colours_programs_set() {
    let sandbox = Sandbox::booted();
    let bridge = start(&sandbox, "desk").await;
    let id = create(&bridge, &sandbox).await;
    let night = theme("Tokyo Night");

    let mut session = attach(&bridge, &id, night).await;
    start_probe(&mut session).await;
    command(&mut session, "c", "set").await;
    assert_eq!(ask(&mut session, 1).await, program_colours(true));
    drop(session);
    drop(bridge);

    sandbox.reboot();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let bridge = start(&sandbox, "desk").await;
    let mut recovered = attach(&bridge, &id, night).await;
    assert_eq!(recovered.generation(), 2, "Recovered");
    assert_eq!(
        drawn_background(&mut recovered),
        rgb(packed(night.background())),
        "the replica draws the Theme again"
    );
    start_probe(&mut recovered).await;
    assert_eq!(ask(&mut recovered, 1).await, Answers::of_theme(night));
}
