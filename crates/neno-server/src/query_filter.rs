//! Keeps terminal queries away from the terminal that runs the debug attach
//! command.
//!
//! The Session's worker answers every query (ADR 0006). If the debug attach
//! command passed a query on to its own terminal, that terminal would answer
//! too, and its answer would arrive on stdin and be typed into the Session.
//! So [`QueryFilter`] drops the queries the worker answers and passes every
//! other byte through unchanged, in order.
//!
//! It holds back an escape sequence only until it knows whether it is a
//! query. Queries are short, so a sequence longer than [`MAX_HELD`] bytes
//! (an OSC 52 clipboard write, say) is passed on as it arrives.

/// The longest sequence held back to see whether it is a query.
const MAX_HELD: usize = 512;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

/// The kinds of sequence that can carry a query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// `ESC [ … final`
    Csi,
    /// `ESC ] … BEL` or `ESC ] … ESC \`
    Osc,
    /// `ESC P … ESC \`
    Dcs,
    /// `ESC _ … ESC \`
    Apc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Between sequences.
    Ground,
    /// After an ESC.
    Escape,
    /// Holding a sequence back. `after_esc`: the last byte was an ESC inside
    /// a string sequence, which may start its `ESC \` terminator.
    Holding { kind: Kind, after_esc: bool },
    /// Passing on a sequence too long to be a query until it ends.
    Passing { kind: Kind, after_esc: bool },
}

/// Removes queries from a stream of terminal output. Keep one per stream:
/// a sequence may be split across chunks.
#[derive(Debug)]
pub struct QueryFilter {
    state: State,
    held: Vec<u8>,
}

impl Default for QueryFilter {
    fn default() -> QueryFilter {
        QueryFilter {
            state: State::Ground,
            held: Vec::new(),
        }
    }
}

impl QueryFilter {
    /// The bytes of `chunk` to show, minus queries. Bytes of an unfinished
    /// sequence may be held until a later chunk.
    pub fn filter(&mut self, chunk: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(chunk.len());
        for &byte in chunk {
            self.push(byte, &mut out);
        }
        out
    }

    fn push(&mut self, byte: u8, out: &mut Vec<u8>) {
        match self.state {
            State::Ground => {
                if byte == ESC {
                    self.held.push(byte);
                    self.state = State::Escape;
                } else {
                    out.push(byte);
                }
            }
            State::Escape => {
                let kind = match byte {
                    b'[' => Some(Kind::Csi),
                    b']' => Some(Kind::Osc),
                    b'P' => Some(Kind::Dcs),
                    b'_' => Some(Kind::Apc),
                    _ => None,
                };
                match kind {
                    Some(kind) => {
                        self.held.push(byte);
                        self.state = State::Holding {
                            kind,
                            after_esc: false,
                        };
                    }
                    None => {
                        self.release(out);
                        self.push(byte, out);
                    }
                }
            }
            State::Holding { kind, after_esc } => match step(kind, after_esc, byte) {
                Step::Inside { after_esc } => {
                    self.held.push(byte);
                    if self.held.len() <= MAX_HELD {
                        self.state = State::Holding { kind, after_esc };
                        return;
                    }
                    // Too long for a query. A final ESC stays held: it may
                    // start the terminator or the next sequence.
                    if after_esc {
                        self.held.pop();
                    }
                    self.release(out);
                    if after_esc {
                        self.held.push(ESC);
                    }
                    self.state = State::Passing { kind, after_esc };
                }
                Step::Ended => {
                    self.held.push(byte);
                    if !is_query(kind, &self.held) {
                        out.extend_from_slice(&self.held);
                    }
                    self.held.clear();
                    self.state = State::Ground;
                }
                Step::Aborted => {
                    self.cut_off(after_esc, out);
                    self.push(byte, out);
                }
            },
            // `held` is empty here, or holds the ESC that `after_esc` means.
            State::Passing { kind, after_esc } => match step(kind, after_esc, byte) {
                Step::Inside { after_esc: true } => {
                    self.held.push(byte);
                    self.state = State::Passing {
                        kind,
                        after_esc: true,
                    };
                }
                Step::Inside { after_esc: false } => {
                    out.push(byte);
                    self.state = State::Passing {
                        kind,
                        after_esc: false,
                    };
                }
                Step::Ended => {
                    out.append(&mut self.held);
                    out.push(byte);
                    self.state = State::Ground;
                }
                Step::Aborted => {
                    self.cut_off(after_esc, out);
                    self.push(byte, out);
                }
            },
        }
    }

    /// Ends a cut-off sequence: passes on what was held, except a final
    /// ESC, which starts the next sequence.
    fn cut_off(&mut self, after_esc: bool, out: &mut Vec<u8>) {
        if after_esc {
            self.held.pop();
        }
        self.release(out);
        if after_esc {
            self.held.push(ESC);
            self.state = State::Escape;
        }
    }

    /// Passes on what was held and returns to ground.
    fn release(&mut self, out: &mut Vec<u8>) {
        out.append(&mut self.held);
        self.state = State::Ground;
    }
}

/// What a byte does to a sequence of `kind`.
enum Step {
    /// The sequence goes on.
    Inside { after_esc: bool },
    /// The byte ends the sequence.
    Ended,
    /// The sequence was cut off; the byte is not part of it.
    Aborted,
}

fn step(kind: Kind, after_esc: bool, byte: u8) -> Step {
    match kind {
        Kind::Csi => match byte {
            0x40..=0x7e => Step::Ended,
            ESC | CAN | SUB => Step::Aborted,
            _ => Step::Inside { after_esc: false },
        },
        Kind::Osc | Kind::Dcs | Kind::Apc => match byte {
            b'\\' if after_esc => Step::Ended,
            BEL if kind == Kind::Osc && !after_esc => Step::Ended,
            CAN | SUB => Step::Aborted,
            // ESC followed by anything but `\` starts a new sequence; hold
            // the ESC until the next byte shows which.
            _ if after_esc => Step::Aborted,
            ESC => Step::Inside { after_esc: true },
            _ => Step::Inside { after_esc: false },
        },
    }
}

/// Whether a complete sequence (from its ESC to its terminator) is a query
/// the worker answers.
fn is_query(kind: Kind, sequence: &[u8]) -> bool {
    match kind {
        Kind::Csi => is_csi_query(&sequence[2..]),
        Kind::Osc => is_osc_query(string_body(sequence)),
        Kind::Dcs => {
            // DECRQSS (`DCS $ q`) and XTGETTCAP (`DCS + q`).
            let body = string_body(sequence);
            body.starts_with(b"$q") || body.starts_with(b"+q")
        }
        Kind::Apc => {
            // A kitty graphics query: `APC G … a=q …`.
            let body = string_body(sequence);
            body.first() == Some(&b'G')
                && body
                    .split(|&b| b == b',' || b == b';')
                    .any(|f| f == b"Ga=q" || f == b"a=q")
        }
    }
}

/// The bytes between a string sequence's introducer and its terminator.
fn string_body(sequence: &[u8]) -> &[u8] {
    let body = &sequence[2..];
    body.strip_suffix(b"\x1b\\")
        .or_else(|| body.strip_suffix(&[BEL]))
        .unwrap_or(body)
}

/// `rest` is a CSI sequence after `ESC [`: private marker, parameters,
/// intermediates, final byte.
fn is_csi_query(rest: &[u8]) -> bool {
    let Some((&last, rest)) = rest.split_last() else {
        return false;
    };
    let (marker, rest) = match rest.first() {
        Some(&m @ (b'<' | b'=' | b'>' | b'?')) => (Some(m), &rest[1..]),
        _ => (None, rest),
    };
    let params_len = rest
        .iter()
        .position(|b| !matches!(b, b'0'..=b'9' | b';' | b':'))
        .unwrap_or(rest.len());
    let (params, intermediates) = rest.split_at(params_len);
    let first_param = params
        .split(|&b| b == b';')
        .next()
        .and_then(|p| std::str::from_utf8(p).ok()?.parse::<u32>().ok());
    match (marker, intermediates, last) {
        // Device attributes: DA1, DA2, DA3.
        (None | Some(b'>') | Some(b'='), b"", b'c') => true,
        // Device status reports, cursor position included.
        (None | Some(b'?'), b"", b'n') => true,
        // XTWINOPS reports: window state, position and sizes, titles.
        (None, b"", b't') => matches!(
            first_param,
            Some(11 | 13 | 14 | 15 | 16 | 18 | 19 | 20 | 21)
        ),
        // Kitty keyboard flags, XTQMODKEYS, XTVERSION.
        (Some(b'?'), b"", b'u' | b'm') | (Some(b'>'), b"", b'q') => true,
        // DECRQM, ANSI and DEC modes.
        (_, b"$", b'p') => true,
        _ => false,
    }
}

/// Colour queries (OSC 4, 5, 10–19, kitty's 21) and clipboard reads
/// (OSC 52) carry a `?` where a value would go.
fn is_osc_query(body: &[u8]) -> bool {
    let mut fields = body.split(|&b| b == b';');
    let number = fields
        .next()
        .and_then(|n| std::str::from_utf8(n).ok()?.parse::<u32>().ok());
    matches!(number, Some(4 | 5 | 10..=19 | 21 | 52))
        && fields.any(|field| field == b"?" || field.ends_with(b"=?"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filtered(input: &[u8]) -> Vec<u8> {
        QueryFilter::default().filter(input)
    }

    #[test]
    fn queries_are_removed() {
        let queries: [&[u8]; 18] = [
            b"\x1b[c",
            b"\x1b[0c",
            b"\x1b[>c",
            b"\x1b[=c",
            b"\x1b[5n",
            b"\x1b[6n",
            b"\x1b[?6n",
            b"\x1b[?996n",
            b"\x1b[14t",
            b"\x1b[16t",
            b"\x1b[18t",
            b"\x1b[?u",
            b"\x1b[?4m",
            b"\x1b[>q",
            b"\x1b[?2004$p",
            b"\x1b[4$p",
            b"\x1bP$qm\x1b\\",
            b"\x1bP+q544e\x1b\\",
        ];
        for query in queries {
            assert_eq!(
                filtered(&[b"a", query, b"b"].concat()),
                b"ab",
                "{:?}",
                String::from_utf8_lossy(query)
            );
        }
    }

    #[test]
    fn colour_and_clipboard_queries_are_removed_with_either_terminator() {
        let queries: [&[u8]; 7] = [
            b"\x1b]11;?\x07",
            b"\x1b]10;?\x1b\\",
            b"\x1b]4;1;?\x07",
            b"\x1b]10;?;?\x07",
            b"\x1b]21;foreground=?;background=?\x1b\\",
            b"\x1b]52;c;?\x07",
            b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\",
        ];
        for query in queries {
            assert_eq!(filtered(&[b"a", query, b"b"].concat()), b"ab");
        }
    }

    #[test]
    fn everything_else_passes_unchanged() {
        let others: [&[u8]; 14] = [
            b"plain text \xe2\x9c\x93 and \xc3\x9b",
            b"\x1b[1;31mred\x1b[0m",
            b"\x1b[5;7H\x1b[2J\x1b[K",
            b"\x1b[?1049h\x1b[?2004l",
            b"\x1b[>1u\x1b[<u",
            b"\x1b[>4;2m",
            b"\x1b[2 q",
            b"\x1b[8;24;80t",
            b"\x1b]0;title\x07",
            b"\x1b]11;#102030\x07",
            b"\x1b]4;1;rgb:ff/00/00\x1b\\",
            b"\x1b]52;c;aGVsbG8=\x07",
            b"\x1b7\x1b8\x1b(B\x1bM",
            b"\x1bPq#0;2;0;0;0#0~~@@\x1b\\",
        ];
        for other in others {
            assert_eq!(
                filtered(other),
                other,
                "{:?}",
                String::from_utf8_lossy(other)
            );
        }
    }

    #[test]
    fn a_query_split_across_chunks_is_still_removed() {
        let stream = b"one\x1b]11;?\x1b\\two\x1b[6ntree";
        for split in 0..=stream.len() {
            let mut filter = QueryFilter::default();
            let mut out = filter.filter(&stream[..split]);
            out.extend(filter.filter(&stream[split..]));
            assert_eq!(out, b"onetwotree", "split at {split}");
        }
    }

    #[test]
    fn a_long_sequence_passes_as_it_arrives() {
        let mut write = b"\x1b]52;c;".to_vec();
        write.extend(std::iter::repeat_n(b'A', 4 * MAX_HELD));
        write.extend(b"\x07after");
        let mut filter = QueryFilter::default();

        let first = filter.filter(&write[..2 * MAX_HELD]);
        let rest = filter.filter(&write[2 * MAX_HELD..]);

        assert_eq!(first, &write[..2 * MAX_HELD], "not held back");
        assert_eq!([first, rest].concat(), write);
    }

    #[test]
    fn a_query_right_after_a_long_sequence_is_still_removed() {
        let mut stream = b"\x1b]8;;".to_vec();
        stream.extend(std::iter::repeat_n(b'u', 2 * MAX_HELD));
        let link_end = stream.len();
        stream.extend(b"\x1b\\\x1b[6n\x1b]2;");
        stream.extend(std::iter::repeat_n(b't', 2 * MAX_HELD));
        stream.extend(b"\x1b[c");
        for split in [MAX_HELD, link_end, link_end + 1, stream.len() - 2] {
            let mut filter = QueryFilter::default();
            let mut out = filter.filter(&stream[..split]);
            out.extend(filter.filter(&stream[split..]));
            let mut expected = stream[..link_end + 2].to_vec();
            expected.extend(&stream[link_end + 6..stream.len() - 3]);
            assert!(out == expected, "split at {split}");
        }
    }

    #[test]
    fn a_cut_off_sequence_passes_and_the_next_one_is_still_read() {
        assert_eq!(filtered(b"\x1b[12\x1b[6nx"), b"\x1b[12x");
        assert_eq!(filtered(b"\x1b]11;?\x18\x1b[c"), b"\x1b]11;?\x18");
        assert_eq!(filtered(b"\x1b]11;?\x1b[6n"), b"\x1b]11;?");
    }
}
