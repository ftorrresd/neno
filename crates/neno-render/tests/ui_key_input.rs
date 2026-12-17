//! Converting the platform layer's key events into what the widgets and
//! key bindings use: the key without modifiers for bindings, and the text
//! it types only when it isn't a shortcut.

use neno_commands::{Key, KeyEvent, Modifiers, NamedKey};
use neno_render::ui::KeyInput;
use neno_vt::{KeyAction, Mods};

fn vt(
    key: neno_vt::Key,
    mods: Mods,
    consumed: Mods,
    text: &str,
    unshifted: Option<char>,
) -> neno_vt::KeyEvent {
    neno_vt::KeyEvent {
        action: KeyAction::Press,
        key,
        mods,
        consumed_mods: consumed,
        composing: false,
        text: text.to_owned(),
        unshifted,
    }
}

#[test]
fn a_shortcut_keeps_its_key_and_types_nothing() {
    let event = vt(
        neno_vt::Key::P,
        Mods::CTRL | Mods::SHIFT,
        Mods::SHIFT,
        "P",
        Some('p'),
    );
    let input = KeyInput::from_vt(&event).unwrap();
    assert_eq!(
        input.event,
        Some(KeyEvent::new(
            Modifiers::CTRL | Modifiers::SHIFT,
            Key::Char('p')
        ))
    );
    assert_eq!(input.text, "");
}

#[test]
fn shifted_and_altgr_characters_type_their_text() {
    let shifted = vt(neno_vt::Key::A, Mods::SHIFT, Mods::SHIFT, "A", Some('a'));
    let input = KeyInput::from_vt(&shifted).unwrap();
    assert_eq!(input.text, "A");
    assert_eq!(
        input.event,
        Some(KeyEvent::new(Modifiers::SHIFT, Key::Char('a')))
    );

    // AltGr+Q on a German layout: Alt chose the character.
    let altgr = vt(
        neno_vt::Key::Q,
        Mods::ALT | Mods::ALT_RIGHT,
        Mods::ALT,
        "@",
        Some('q'),
    );
    assert_eq!(KeyInput::from_vt(&altgr).unwrap().text, "@");
}

#[test]
fn named_keys_come_from_the_physical_key() {
    let cases = [
        (neno_vt::Key::ArrowUp, NamedKey::Up),
        (neno_vt::Key::NumpadEnter, NamedKey::Enter),
        (neno_vt::Key::Escape, NamedKey::Escape),
        (neno_vt::Key::PageDown, NamedKey::PageDown),
        (neno_vt::Key::F12, NamedKey::F(12)),
        (neno_vt::Key::Tab, NamedKey::Tab),
    ];
    for (key, named) in cases {
        let input = KeyInput::from_vt(&vt(key, Mods::empty(), Mods::empty(), "", None)).unwrap();
        assert_eq!(
            input.event,
            Some(KeyEvent::new(Modifiers::NONE, Key::Named(named)))
        );
    }
    let space = vt(
        neno_vt::Key::Space,
        Mods::empty(),
        Mods::empty(),
        " ",
        Some(' '),
    );
    let input = KeyInput::from_vt(&space).unwrap();
    assert_eq!(input.event.unwrap().key, Key::Named(NamedKey::Space));
    assert_eq!(input.text, " ");
}

#[test]
fn releases_lone_modifiers_and_dead_keys_give_nothing() {
    let mut release = vt(neno_vt::Key::A, Mods::empty(), Mods::empty(), "", Some('a'));
    release.action = KeyAction::Release;
    assert_eq!(KeyInput::from_vt(&release), None);
    let shift = vt(
        neno_vt::Key::ShiftLeft,
        Mods::SHIFT,
        Mods::empty(),
        "",
        None,
    );
    assert_eq!(KeyInput::from_vt(&shift), None);
    let mut dead = vt(neno_vt::Key::Quote, Mods::empty(), Mods::empty(), "", None);
    dead.composing = true;
    assert_eq!(KeyInput::from_vt(&dead), None);
}
