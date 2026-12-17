//! Commands and the keys that run them (ADR 0016): which key presses a
//! window takes for neno, and which reach the program in the terminal.

use std::sync::Arc;

use neno_client_core::config::Config;
use neno_commands::{CommandId, KeyBindings, KeyRoute, Registry};
use neno_render::ui::KeyInput;
use neno_vt::{Key, KeyAction, KeyEvent};

/// Every command a window can run, and the keys bound to them: the
/// built-in commands and the config file's Recipes, with the config file's
/// `[keys]` on top of the default keys. Cheap to clone; every window
/// shares the same ones.
#[derive(Clone, Debug)]
pub struct Commands {
    registry: Arc<Registry>,
    bindings: Arc<KeyBindings>,
}

impl Commands {
    /// The commands and keys of a configuration that was checked.
    pub fn from_config(config: &Config) -> Commands {
        Commands {
            registry: Arc::new(config.commands()),
            bindings: Arc::new(config.key_bindings()),
        }
    }

    /// Every command.
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// The keys in effect.
    pub fn bindings(&self) -> &KeyBindings {
        &self.bindings
    }
}

/// The built-in commands with their default keys.
impl Default for Commands {
    fn default() -> Commands {
        Commands::from_config(&Config::default())
    }
}

/// Where a key event goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum KeyTarget {
    /// The key runs this command.
    Command(CommandId),
    /// The release of a key that ran a command: neno's too.
    Taken,
    /// The program in the terminal gets it.
    Terminal,
}

/// Sends a window's key events to neno's commands or to the terminal. A
/// key bound to a command never reaches the terminal, whether or not the
/// command can run right now; every other key does. The key's release
/// stays with neno too, so that a program asking for releases (Kitty
/// keyboard protocol) never sees one without its press.
#[derive(Debug, Default)]
pub(crate) struct KeyRouter {
    /// The keys whose last press ran a command.
    taken: Vec<Key>,
}

impl KeyRouter {
    /// Keeps a key press for the window (a dialog or menu took it): its
    /// release won't reach the terminal either.
    pub fn keep(&mut self, event: &KeyEvent) {
        if event.action != KeyAction::Release && !self.taken.contains(&event.key) {
            self.taken.push(event.key);
        }
    }

    /// Forgets a key's press when its release comes: `true` if the window
    /// kept the press, so the release is the window's too.
    pub fn released(&mut self, event: &KeyEvent) -> bool {
        match self.taken.iter().position(|key| *key == event.key) {
            Some(index) => {
                self.taken.swap_remove(index);
                true
            }
            None => false,
        }
    }

    pub fn route(&mut self, event: &KeyEvent, commands: &Commands) -> KeyTarget {
        let taken = self.taken.iter().position(|key| *key == event.key);
        if event.action == KeyAction::Release {
            return match taken {
                Some(index) => {
                    self.taken.swap_remove(index);
                    KeyTarget::Taken
                }
                None => KeyTarget::Terminal,
            };
        }
        let route = KeyInput::from_vt(event)
            .and_then(|input| input.event)
            .map(|key| commands.bindings().route(&key, false));
        match route {
            Some(KeyRoute::Command(id)) => {
                if taken.is_none() {
                    self.taken.push(event.key);
                }
                KeyTarget::Command(id)
            }
            _ => {
                // A press the window missed the release of (it lost focus
                // meanwhile) no longer holds the key.
                if let Some(index) = taken {
                    self.taken.swap_remove(index);
                }
                KeyTarget::Terminal
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use neno_vt::Mods;

    use super::*;

    fn press(key: Key, unshifted: char, mods: Mods) -> KeyEvent {
        KeyEvent {
            action: KeyAction::Press,
            key,
            mods,
            consumed_mods: Mods::empty(),
            composing: false,
            text: String::new(),
            unshifted: Some(unshifted),
        }
    }

    fn with(event: &KeyEvent, action: KeyAction) -> KeyEvent {
        KeyEvent {
            action,
            ..event.clone()
        }
    }

    #[test]
    fn a_bound_keys_press_repeats_and_release_are_neno_s() {
        let commands = Commands::default();
        let mut router = KeyRouter::default();
        let new_tab = press(Key::T, 't', Mods::CTRL | Mods::SHIFT);
        let id = CommandId::new("tab.new").unwrap();

        assert_eq!(
            router.route(&new_tab, &commands),
            KeyTarget::Command(id.clone())
        );
        assert_eq!(
            router.route(&with(&new_tab, KeyAction::Repeat), &commands),
            KeyTarget::Command(id)
        );
        // The release comes without Shift, if Shift went up first.
        let mut up = with(&new_tab, KeyAction::Release);
        up.mods = Mods::CTRL;
        assert_eq!(router.route(&up, &commands), KeyTarget::Taken);
        assert_eq!(router.route(&up, &commands), KeyTarget::Terminal);
    }

    #[test]
    fn a_binding_matches_the_character_the_key_types_on_the_layout() {
        let text = "[keys]\n\"tab.new\" = \"Ctrl+Shift+Y\"\n";
        let config = Config::parse(text, &Default::default()).unwrap().config;
        let commands = Commands::from_config(&config);
        let mut router = KeyRouter::default();
        // On a German keyboard, the key where US keyboards have Z types Y.
        let german_y = press(Key::Z, 'y', Mods::CTRL | Mods::SHIFT);
        let german_z = press(Key::Y, 'z', Mods::CTRL | Mods::SHIFT);

        assert_eq!(
            router.route(&german_y, &commands),
            KeyTarget::Command(CommandId::new("tab.new").unwrap())
        );
        assert_eq!(router.route(&german_z, &commands), KeyTarget::Terminal);
    }

    #[test]
    fn other_keys_and_their_releases_reach_the_terminal() {
        let commands = Commands::default();
        let mut router = KeyRouter::default();
        let previous = press(Key::P, 'p', Mods::CTRL);

        assert_eq!(router.route(&previous, &commands), KeyTarget::Terminal);
        assert_eq!(
            router.route(&with(&previous, KeyAction::Release), &commands),
            KeyTarget::Terminal
        );
    }

    #[test]
    fn a_key_whose_release_was_missed_reaches_the_terminal_again() {
        let commands = Commands::default();
        let mut router = KeyRouter::default();
        let new_tab = press(Key::T, 't', Mods::CTRL | Mods::SHIFT);
        let plain_t = press(Key::T, 't', Mods::empty());
        router.route(&new_tab, &commands);

        assert_eq!(router.route(&plain_t, &commands), KeyTarget::Terminal);
        assert_eq!(
            router.route(&with(&plain_t, KeyAction::Release), &commands),
            KeyTarget::Terminal
        );
    }
}
