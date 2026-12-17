//! Presentation facts: the colours, light/dark value and cell size the
//! worker answers programs' queries from (ADR 0006).
//!
//! The worker can't see the Client's Theme or font, so the attacher in
//! Control sends them in a `PresentationFacts` message. Until one arrives,
//! the worker uses [`Presentation::fallback`]: neno's default Theme, so
//! programs started before any Client attached still get colour replies
//! (libghostty-vt answers nothing while no default background is set).

use neno_proto::PresentationFacts;
use neno_vt::{Appearance, CellSize, DefaultColors, Rgb, Terminal};

use crate::record::{AppearanceRecord, PresentationRecord};

/// The largest cell, in pixels, a Client may report.
const MAX_CELL_PX: u32 = 1024;

/// Everything programs can learn about how the Session is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Presentation {
    pub colors: DefaultColors,
    pub cell: CellSize,
    pub appearance: Appearance,
}

impl Presentation {
    /// What the worker answers before any Client sent facts: the Client's
    /// default Theme, Tokyo Night (dark), and a guessed 8×16-pixel cell.
    pub fn fallback() -> Presentation {
        const TOKYO_NIGHT_ANSI: [u32; 16] = [
            0x363b54, 0xf7768e, 0x73daca, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0x787c99,
            0x363b54, 0xf7768e, 0x73daca, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xacb0d0,
        ];
        Presentation {
            colors: DefaultColors {
                foreground: rgb_of(0xa9b1d6),
                background: rgb_of(0x1a1b26),
                cursor: Some(rgb_of(0xc0caf5)),
                palette: Some(xterm_palette(TOKYO_NIGHT_ANSI)),
            },
            cell: CellSize {
                width: 8,
                height: 16,
            },
            appearance: Appearance::Dark,
        }
    }

    /// Checks facts from an attacher: colours within `0xFFFFFF`, exactly
    /// 256 palette entries, a cell of 1 to 1024 pixels each way, and a
    /// light/dark value.
    pub fn from_facts(facts: &PresentationFacts) -> Result<Presentation, String> {
        let colour = |name: &str, value: u32| {
            if value > 0xff_ffff {
                Err(format!("the {name} colour {value:#x} is not 0xRRGGBB"))
            } else {
                Ok(rgb_of(value))
            }
        };
        if facts.palette.len() != 256 {
            return Err(format!(
                "the palette has {} colours, not 256",
                facts.palette.len()
            ));
        }
        let mut palette = [Rgb::default(); 256];
        for (index, (entry, &value)) in palette.iter_mut().zip(&facts.palette).enumerate() {
            *entry = colour(&format!("palette {index}"), value)?;
        }
        let cell = CellSize {
            width: facts.cell_width,
            height: facts.cell_height,
        };
        if !(1..=MAX_CELL_PX).contains(&cell.width) || !(1..=MAX_CELL_PX).contains(&cell.height) {
            return Err(format!(
                "a cell of {}x{} pixels is outside 1x1 to {MAX_CELL_PX}x{MAX_CELL_PX}",
                cell.width, cell.height
            ));
        }
        let appearance = match facts.appearance() {
            neno_proto::Appearance::Light => Appearance::Light,
            neno_proto::Appearance::Dark => Appearance::Dark,
            neno_proto::Appearance::Unspecified => {
                return Err("the facts don't say whether the Theme is light or dark".to_owned());
            }
        };
        Ok(Presentation {
            colors: DefaultColors {
                foreground: colour("foreground", facts.foreground)?,
                background: colour("background", facts.background)?,
                cursor: Some(colour("cursor", facts.cursor)?),
                palette: Some(palette),
            },
            cell,
            appearance,
        })
    }

    /// Makes `terminal` answer from these facts.
    pub fn apply(&self, terminal: &mut Terminal) -> Result<(), neno_vt::Error> {
        self.apply_colors(terminal)?;
        terminal.set_cell_size(Some(self.cell))
    }

    /// Sets only the colours and the light/dark value.
    pub fn apply_colors(&self, terminal: &mut Terminal) -> Result<(), neno_vt::Error> {
        terminal.set_default_colors(&self.colors)?;
        terminal.set_appearance(Some(self.appearance));
        Ok(())
    }

    /// Whether the colours or the light/dark value differ, which programs
    /// that asked (mode 2031) are told about.
    pub fn colors_differ(&self, other: &Presentation) -> bool {
        self.colors != other.colors || self.appearance != other.appearance
    }

    /// The form stored in `session.json`.
    pub fn to_record(&self) -> PresentationRecord {
        PresentationRecord {
            background: hex(self.colors.background),
            foreground: hex(self.colors.foreground),
            cursor: hex(self.colors.cursor.unwrap_or(self.colors.foreground)),
            palette: self
                .colors
                .palette
                .iter()
                .flatten()
                .copied()
                .map(hex)
                .collect(),
            cell_width: self.cell.width,
            cell_height: self.cell.height,
            appearance: match self.appearance {
                Appearance::Light => AppearanceRecord::Light,
                Appearance::Dark => AppearanceRecord::Dark,
            },
        }
    }
}

fn rgb_of(value: u32) -> Rgb {
    let [_, r, g, b] = value.to_be_bytes();
    Rgb::new(r, g, b)
}

fn hex(rgb: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb.r, rgb.g, rgb.b)
}

/// A 256-colour palette: `system` for the first 16, then xterm's 6×6×6
/// cube and 24-step grey ramp.
fn xterm_palette(system: [u32; 16]) -> [Rgb; 256] {
    const LEVELS: [u8; 6] = [0x00, 0x5f, 0x87, 0xaf, 0xd7, 0xff];
    let mut palette = [Rgb::default(); 256];
    for (index, entry) in palette.iter_mut().enumerate() {
        *entry = match index {
            0..=15 => rgb_of(system[index]),
            16..=231 => {
                let cube = index - 16;
                Rgb::new(LEVELS[cube / 36], LEVELS[cube / 6 % 6], LEVELS[cube % 6])
            }
            _ => {
                let grey = 8 + 10 * (index - 232) as u8;
                Rgb::new(grey, grey, grey)
            }
        };
    }
    palette
}
