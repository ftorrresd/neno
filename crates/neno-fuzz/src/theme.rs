//! Theme files in the themes folder (`neno_theme`): neno's TOML format and
//! Ghostty's. Whatever a file says, the chrome text worked out for a Theme
//! read from it must be readable: only text the file states itself may have
//! less contrast, and then the reader warns.
//!
//! Input: a flags byte (bit 0: a TOML Theme, else a Ghostty theme file),
//! then the file. Only UTF-8 reaches the readers, as for the folder.

use neno_theme::{ChromeRole, LoadedTheme, MINIMUM_CONTRAST, read_ghostty_theme, read_toml_theme};

pub fn run(data: &[u8]) {
    let Some((&flags, file)) = data.split_first() else {
        return;
    };
    let Ok(text) = std::str::from_utf8(file) else {
        return;
    };
    let read = if flags & 1 != 0 {
        read_toml_theme("Fuzzed", text)
    } else {
        read_ghostty_theme("Fuzzed", text)
    };
    match read {
        Ok(LoadedTheme { theme, warnings }) => {
            let chrome = theme.chrome();
            for (text, background) in ChromeRole::TEXT_ON_BACKGROUND {
                let ratio = chrome.get(text).contrast_ratio(chrome.get(background));
                assert!(
                    ratio >= MINIMUM_CONTRAST || !warnings.is_empty(),
                    "{} on {}: {ratio:.2}:1 without a warning",
                    text.key(),
                    background.key()
                );
            }
            let _ = theme.appearance();
        }
        Err(error) => assert!(
            !error.errors.is_empty(),
            "a Theme file refused without errors"
        ),
    }
}

pub fn seeds() -> Vec<Vec<u8>> {
    let toml = [
        "background = \"#1a1b26\"\nforeground = \"#c0caf5\"\n\n[palette]\n1 = \"#f7768e\"\n",
        "appearance = \"light\"\nbackground = \"#fafafa\"\nforeground = \"#383a42\"\ncursor = \"#526eff\"\nselection-background = \"#e5e5e6\"\n\n[chrome]\naccent = \"#4078f2\"\n",
        "background = \"#808080\"\nforeground = \"#808080\"\n\n[palette]\n0 = \"#808080\"\n255 = \"#808080\"\n",
        "background = 12\n[palette]\n300 = \"#zzzzzz\"\n",
    ];
    let ghostty = [
        include_str!("../../neno-theme/catalogue/upstream/dracula/dracula"),
        include_str!("../../neno-theme/catalogue/upstream/rose-pine/dist/rose-pine-dawn"),
        "palette = 0=#000000\npalette = 15=#ffffff\nbackground = 282c34\nforeground = #abb2bf\ncursor-color = #528bff\nselection-background = #3e4451\n",
        "background = #nope\npalette = 999=#ffffff\nunknown-key = 1\n",
    ];
    toml.iter()
        .map(|text| [&[1][..], text.as_bytes()].concat())
        .chain(
            ghostty
                .iter()
                .map(|text| [&[0][..], text.as_bytes()].concat()),
        )
        .collect()
}
