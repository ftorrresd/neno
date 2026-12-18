//! Clipboard smoke test (spec, Seam 3; ticket 24): a window puts text on
//! the clipboard and the primary selection and reads it back through the
//! display server.
//!
//! On X11 both must come back as written. On Wayland a write needs an
//! input event first (the display server wants its serial), which a test
//! can't make, so there it checks that reading answers and that the write
//! waits instead of failing. A paste (`read_paste`, ticket 34) answers
//! too: with the text on X11; on Wayland with whatever the clipboard holds
//! (only its kind is printed).
//!
//! Skipped unless `NENO_DISPLAY_TESTS=1`. X11 under Xvfb:
//! `Xvfb :93 -nolisten tcp & DISPLAY=:93 WAYLAND_DISPLAY= NENO_DISPLAY_TESTS=1 cargo test -p neno-platform --test clipboard`

use std::time::Duration;

use neno_platform::{App, Clipboard, Event, Platform, WindowId, WindowOptions};

fn main() {
    if std::env::var_os("NENO_DISPLAY_TESTS").is_none_or(|v| v != "1") {
        println!("clipboard: skipped (set NENO_DISPLAY_TESTS=1 to run)");
        return;
    }
    let pid = std::process::id();
    let test = Test {
        standard: format!("neno clipboard ✓ {pid}"),
        primary: format!("neno primary ✓ {pid}"),
        answers: Vec::new(),
        pasted: None,
        timed_out: false,
    };
    if let Err(e) = neno_platform::run(test) {
        panic!("clipboard: {e}");
    }
}

struct Test {
    standard: String,
    primary: String,
    answers: Vec<(Clipboard, Option<String>)>,
    /// The paste's answer.
    pasted: Option<Event>,
    timed_out: bool,
}

impl App for Test {
    fn started(&mut self, platform: &mut Platform<'_>) {
        let options = WindowOptions {
            title: "neno clipboard test".to_owned(),
            width: 300.0,
            height: 100.0,
            ..WindowOptions::default()
        };
        let id = platform.open_window(&options).expect("open a window");
        let window = platform.window(id).unwrap();
        window.set_clipboard(Clipboard::Standard, self.standard.clone());
        window.set_clipboard(Clipboard::Primary, self.primary.clone());
        window.read_clipboard(Clipboard::Standard);
        window.read_clipboard(Clipboard::Primary);
        window.read_paste();
        let waker = platform.waker();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(5));
            waker.wake();
        });
    }

    fn event(&mut self, platform: &mut Platform<'_>, _: WindowId, event: Event) {
        match event {
            // The two reads come first, then the paste.
            Event::ClipboardText { clipboard, text } if self.answers.len() < 2 => {
                self.answers.push((clipboard, text));
            }
            Event::ClipboardText { .. } | Event::ClipboardImage { .. } => {
                self.pasted = Some(event);
            }
            _ => return,
        }
        if self.answers.len() == 2 && self.pasted.is_some() {
            self.finish(platform);
        }
    }

    fn woken(&mut self, platform: &mut Platform<'_>) {
        self.timed_out = true;
        self.finish(platform);
    }
}

impl Test {
    fn finish(&mut self, platform: &mut Platform<'_>) {
        platform.exit();
        let wayland = platform.is_wayland();
        let answer = |which| {
            self.answers
                .iter()
                .find(|(clipboard, _)| *clipboard == which)
                .map(|(_, text)| text.clone())
        };
        let (standard, primary) = (answer(Clipboard::Standard), answer(Clipboard::Primary));
        println!(
            "clipboard: {}: clipboard read {standard:?}, primary selection read {primary:?}",
            if wayland { "Wayland" } else { "X11" }
        );
        let pasted = match &self.pasted {
            Some(Event::ClipboardText { text: Some(_), .. }) => "text",
            Some(Event::ClipboardText { text: None, .. }) => "nothing",
            Some(Event::ClipboardImage { image: Ok(_) }) => "a PNG image",
            Some(Event::ClipboardImage { image: Err(_) }) => "an image refused",
            _ => "no answer",
        };
        println!("clipboard: a paste took {pasted}");
        assert!(
            !self.timed_out || standard.is_some(),
            "clipboard: reading the clipboard never answered"
        );
        assert!(self.pasted.is_some(), "clipboard: a paste never answered");
        if !wayland {
            assert_eq!(standard, Some(Some(self.standard.clone())));
            assert_eq!(primary, Some(Some(self.primary.clone())));
            assert_eq!(
                self.pasted,
                Some(Event::ClipboardText {
                    clipboard: Clipboard::Standard,
                    text: Some(self.standard.clone())
                })
            );
        }
        std::process::exit(0);
    }
}
