//! An input method's composing text (preedit), laid out in terminal cells
//! so the renderer can draw it over the grid at the cursor.

use neno_vt::{Cell, CellWidth, RenderState, Terminal};

/// Composing text from an input method, drawn underlined at the terminal's
/// cursor until the input method commits or clears it. The part it is
/// converting is drawn inverted; a caret is drawn as a bar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preedit {
    /// The cells, laid out by the terminal's own width rules.
    cells: Vec<Cell>,
    /// The caret's column within `cells`.
    caret: Option<u16>,
}

impl Preedit {
    /// Composing `text`, with `cursor` as the input method gives it: a byte
    /// range in `text`, empty for a caret, or `None` to show no caret.
    pub fn new(text: &str, cursor: Option<(usize, usize)>) -> Preedit {
        let owned: String = text.chars().filter(|c| !c.is_control()).collect();
        if owned.is_empty() {
            return Preedit::default();
        }
        let text = owned.as_bytes();
        let cursor = cursor.filter(|&(start, end)| {
            start <= end && owned.is_char_boundary(start) && owned.is_char_boundary(end)
        });
        // Room for every character to be wide, so nothing wraps.
        let cols = (owned.chars().count() * 2 + 1).min(usize::from(u16::MAX)) as u16;
        let (Ok(mut terminal), Ok(mut state)) = (Terminal::new(cols, 1), RenderState::new()) else {
            return Preedit::default();
        };
        terminal.write(b"\x1b[4m");
        let mut caret = None;
        match cursor {
            Some((start, end)) if start < end => {
                terminal.write(&text[..start]);
                terminal.write(b"\x1b[7m");
                terminal.write(&text[start..end]);
                terminal.write(b"\x1b[27m");
                terminal.write(&text[end..]);
            }
            Some((start, _)) => {
                terminal.write(&text[..start]);
                caret = cursor_x(&mut terminal, &mut state);
                terminal.write(&text[start..]);
            }
            None => terminal.write(text),
        }
        let width = cursor_x(&mut terminal, &mut state).unwrap_or(0);
        let mut cells = Vec::new();
        if let Ok(mut rows) = state.rows()
            && rows.next().is_some()
        {
            let _ = rows.cells(&mut cells);
        }
        cells.truncate(usize::from(width));
        Preedit { cells, caret }
    }

    /// Whether there is nothing to draw.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// The first column of the composing text in a row of `cols` cells
    /// with the terminal's cursor at `cursor`: there, or moved left as far
    /// as needed to fit.
    fn start(&self, cols: usize, cursor: u16) -> usize {
        usize::from(cursor).min(cols.saturating_sub(self.cells.len()))
    }

    /// The caret's column in a row of `cols` cells with the terminal's
    /// cursor at `cursor`.
    pub(crate) fn caret(&self, cols: u16, cursor: u16) -> Option<u16> {
        let cols = usize::from(cols);
        let caret = self.start(cols, cursor) + usize::from(self.caret?);
        u16::try_from(caret.min(cols.saturating_sub(1))).ok()
    }

    /// Lays the composing text over `row` from the terminal's cursor at
    /// column `cursor`.
    pub(crate) fn overlay(&self, row: &mut [Cell], cursor: u16) {
        let cols = row.len();
        let start = self.start(cols, cursor);
        // A wide character cut in half by the composing text is blanked.
        if start > 0
            && row
                .get(start)
                .is_some_and(|c| c.width == CellWidth::SpacerTail)
        {
            row[start - 1] = Cell::default();
        }
        let end = (start + self.cells.len()).min(cols);
        if row
            .get(end)
            .is_some_and(|c| c.width == CellWidth::SpacerTail)
        {
            row[end] = Cell::default();
        }
        for (slot, cell) in row[start..end].iter_mut().zip(&self.cells) {
            *slot = cell.clone();
        }
        // A wide character that doesn't fit at the end of the row.
        if end > start && row[end - 1].width == CellWidth::Wide {
            row[end - 1] = Cell::default();
        }
    }
}

/// The cursor's column after what was written so far.
fn cursor_x(terminal: &mut Terminal, state: &mut RenderState) -> Option<u16> {
    state.update(terminal).ok()?;
    Some(state.cursor().position?.x)
}
