//! The palette's search: fuzzy matching, ranking with the recent list, and
//! grouping results by kind.

use std::cmp::Reverse;

use serde::{Deserialize, Serialize};

use crate::bindings::KeyBindings;
use crate::key::KeyCombo;
use crate::registry::{Availability, CommandId, Context, DisabledReason, Registry};

/// What a palette item is. Results are grouped in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    /// Runs a command.
    Command,
    /// Switches to one of the window's open Tabs.
    Tab,
    /// Attaches one of the Host's detached or Interrupted Sessions.
    Session,
    /// Opens or focuses another Host's window.
    Host,
}

/// Identifies a palette item across restarts, for the recent list. For a
/// command, `id` is its command ID. For Tabs, Sessions and Hosts, the Client
/// picks an ID that stays the same across restarts.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ItemKey {
    pub kind: ItemKind,
    pub id: String,
}

impl ItemKey {
    pub fn new(kind: ItemKind, id: impl Into<String>) -> ItemKey {
        ItemKey {
            kind,
            id: id.into(),
        }
    }

    /// The key of the command with this ID.
    pub fn command(id: &str) -> ItemKey {
        ItemKey::new(ItemKind::Command, id)
    }
}

/// One item the palette can find.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    key: ItemKey,
    texts: Vec<String>,
}

impl Candidate {
    /// An item matched on its title.
    pub fn new(key: ItemKey, title: impl Into<String>) -> Candidate {
        Candidate {
            key,
            texts: vec![title.into()],
        }
    }

    /// Adds another text the item matches on, such as a Tab's terminal title
    /// or a Host's alias.
    pub fn with_text(mut self, text: impl Into<String>) -> Candidate {
        self.texts.push(text.into());
        self
    }

    pub fn key(&self) -> &ItemKey {
        &self.key
    }

    pub fn title(&self) -> &str {
        &self.texts[0]
    }

    /// The title, then the other texts it matches on.
    pub fn texts(&self) -> &[String] {
        &self.texts
    }
}

/// A fuzzy match of a query in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuzzyMatch {
    /// Higher is better. Only comparable between matches of one query.
    pub score: i32,
    /// The byte offset in the text of each matched character, for
    /// highlighting.
    pub positions: Vec<usize>,
}

const SCORE_MATCH: i32 = 16;
/// A match at the start of the text or of a word.
const BONUS_WORD_START: i32 = 10;
/// A match at an upper-case letter after a lower-case one (camelCase).
const BONUS_CAMEL: i32 = 8;
/// A match right after the previous one.
const BONUS_CONSECUTIVE: i32 = 8;
/// Skipping characters between two matches: the first skipped character
/// costs `GAP_START`, each further one `GAP_EXTENSION`.
const GAP_START: i32 = -3;
const GAP_EXTENSION: i32 = -1;
/// The boost of the most recent item. It falls to 1 for the 50th, so a
/// recent item wins among similar matches but not against a much better one.
const RECENT_BOOST: i32 = 24;

fn is_separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, '-' | '_' | '.' | '/' | ':' | ',' | '(' | '[' | '…')
}

fn bonus(prev: Option<char>, c: char) -> i32 {
    match prev {
        None => BONUS_WORD_START,
        Some(p) if is_separator(p) && !is_separator(c) => BONUS_WORD_START,
        Some(p) if p.is_lowercase() && c.is_uppercase() => BONUS_CAMEL,
        _ => 0,
    }
}

/// `c` lower-cased, and a Latin letter with an accent as the plain letter,
/// so that "rose" finds "Rosé Pine" and "frappe" "Catppuccin Frappé".
fn fold(c: char) -> char {
    let mut lower = c.to_lowercase();
    let lower = match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    };
    match lower {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ì'..='ï' | 'ī' | 'į' => 'i',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ś' | 'š' => 's',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        other => other,
    }
}

/// Matches `query` against `text`: every character of the query, ignoring
/// case and whitespace, must appear in the text in order. The best
/// alignment wins, with bonuses for word starts and consecutive letters.
pub fn fuzzy_match(query: &str, text: &str) -> Option<FuzzyMatch> {
    let query: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(fold)
        .collect();
    if query.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            positions: Vec::new(),
        });
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let (n, m) = (query.len(), chars.len());
    if n > m {
        return None;
    }
    let folded: Vec<char> = chars.iter().map(|&(_, c)| fold(c)).collect();
    let bonuses: Vec<i32> = (0..m)
        .map(|j| bonus(j.checked_sub(1).map(|p| chars[p].1), chars[j].1))
        .collect();

    // score[i][j]: best score with query[i] matched at text position j.
    // from[i][j]: where query[i - 1] was matched on that best path.
    const NONE: i32 = i32::MIN / 2;
    let mut score = vec![vec![NONE; m]; n];
    let mut from = vec![vec![0usize; m]; n];
    for j in 0..m {
        if folded[j] == query[0] {
            score[0][j] = SCORE_MATCH + bonuses[j];
        }
    }
    for i in 1..n {
        // Best way to reach position j with a gap: (score, from).
        let mut gap: (i32, usize) = (NONE, 0);
        for j in i..m {
            if j >= 2 {
                let extended = gap.0.saturating_add(GAP_EXTENSION);
                let opened = score[i - 1][j - 2].saturating_add(GAP_START);
                gap = if opened >= extended {
                    (opened, j - 2)
                } else {
                    (extended, gap.1)
                };
            }
            if folded[j] != query[i] {
                continue;
            }
            let consecutive = score[i - 1][j - 1].saturating_add(BONUS_CONSECUTIVE);
            let (best, prev) = if consecutive >= gap.0 {
                (consecutive, j - 1)
            } else {
                gap
            };
            if best > NONE / 2 {
                score[i][j] = best + SCORE_MATCH + bonuses[j];
                from[i][j] = prev;
            }
        }
    }

    let (mut j, best) = score[n - 1]
        .iter()
        .enumerate()
        .filter(|&(_, &s)| s > NONE / 2)
        .max_by_key(|&(j, &s)| (s, Reverse(j)))
        .map(|(j, &s)| (j, s))?;
    let mut positions = vec![0; n];
    for i in (0..n).rev() {
        positions[i] = chars[j].0;
        j = from[i][j];
    }
    Some(FuzzyMatch {
        score: best,
        positions,
    })
}

/// One search result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// The candidate's index in the slice given to [`search`].
    pub index: usize,
    /// Which of the candidate's texts matched best (0 is the title).
    pub text: usize,
    /// The fuzzy score plus the recent boost.
    pub score: i32,
    /// Byte offsets of the matched characters in that text.
    pub positions: Vec<usize>,
}

/// Searches the candidates. Results are grouped by kind (commands, Tabs,
/// Sessions, Hosts) and, within a group, best first: fuzzy score plus a
/// boost for recently used items, then the more recent item, then the given
/// order. With an empty query every candidate matches, so recent items come
/// first, most recent first, then the rest in the given order.
pub fn search(query: &str, candidates: &[Candidate], recent: &RecentItems) -> Vec<Hit> {
    let mut hits: Vec<(Hit, ItemKind, usize)> = Vec::new();
    for (index, candidate) in candidates.iter().enumerate() {
        let best = candidate
            .texts
            .iter()
            .enumerate()
            .filter_map(|(text, t)| fuzzy_match(query, t).map(|m| (text, m)))
            .max_by_key(|(text, m)| (m.score, Reverse(*text)));
        let Some((text, found)) = best else {
            continue;
        };
        let rank = recent.rank(&candidate.key);
        let hit = Hit {
            index,
            text,
            score: found.score + rank.map_or(0, recent_boost),
            positions: found.positions,
        };
        hits.push((hit, candidate.key.kind, rank.unwrap_or(usize::MAX)));
    }
    hits.sort_by_key(|(hit, kind, rank)| (*kind, Reverse(hit.score), *rank, hit.index));
    hits.into_iter().map(|(hit, _, _)| hit).collect()
}

fn recent_boost(rank: usize) -> i32 {
    let last = RECENT_CAPACITY - 1;
    let rank = rank.min(last);
    1 + (RECENT_BOOST - 1) * (last - rank) as i32 / last as i32
}

/// How many items the recent list keeps.
pub const RECENT_CAPACITY: usize = 50;

/// The items most recently run from the palette, most recent first, at most
/// [`RECENT_CAPACITY`]. It is kept in the Workspace state file: it serializes
/// as a list of `{ kind, id }`, and loading skips entries it doesn't
/// understand, repeated entries and entries beyond the capacity.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<StoredEntry>", into = "Vec<ItemKey>")]
pub struct RecentItems {
    items: Vec<ItemKey>,
}

impl RecentItems {
    pub fn new() -> RecentItems {
        RecentItems::default()
    }

    /// Records that the item was just used: it moves to the front, and the
    /// oldest item drops off beyond the capacity.
    pub fn record(&mut self, key: ItemKey) {
        self.items.retain(|k| *k != key);
        self.items.insert(0, key);
        self.items.truncate(RECENT_CAPACITY);
    }

    /// How recently the item was used: 0 for the most recent.
    pub fn rank(&self, key: &ItemKey) -> Option<usize> {
        self.items.iter().position(|k| k == key)
    }

    /// The items, most recent first.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &ItemKey> {
        self.items.iter()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// An entry as stored, which may come from a newer neno.
#[derive(Deserialize)]
#[serde(untagged)]
enum StoredEntry {
    Known(ItemKey),
    Unknown(serde::de::IgnoredAny),
}

impl From<Vec<StoredEntry>> for RecentItems {
    fn from(stored: Vec<StoredEntry>) -> RecentItems {
        let mut items: Vec<ItemKey> = Vec::new();
        for entry in stored {
            if let StoredEntry::Known(key) = entry
                && !items.contains(&key)
                && items.len() < RECENT_CAPACITY
            {
                items.push(key);
            }
        }
        RecentItems { items }
    }
}

impl From<RecentItems> for Vec<ItemKey> {
    fn from(recent: RecentItems) -> Vec<ItemKey> {
        recent.items
    }
}

/// A command as the palette lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteCommand {
    pub id: CommandId,
    /// The title for the current window state.
    pub title: String,
    /// The command's first key in the current bindings, shown beside it.
    pub key: Option<KeyCombo>,
    /// Why it can't run right now; `None` when it can.
    pub disabled: Option<DisabledReason>,
}

impl PaletteCommand {
    /// The search candidate for this command, keyed by its command ID.
    pub fn candidate(&self) -> Candidate {
        Candidate::new(ItemKey::command(self.id.as_str()), self.title.clone())
    }
}

impl Registry {
    /// The commands the palette lists in this window state, in registry
    /// order: those that apply, each with its first bound key, and disabled
    /// with the reason when it needs the Host and the Host isn't connected.
    pub fn palette_commands(&self, ctx: &Context, bindings: &KeyBindings) -> Vec<PaletteCommand> {
        self.commands()
            .filter_map(|command| {
                let disabled = match command.availability(ctx) {
                    Availability::Hidden => return None,
                    Availability::Disabled(reason) => Some(reason),
                    Availability::Enabled => None,
                };
                Some(PaletteCommand {
                    id: command.id().clone(),
                    title: command.title_in(ctx).into_owned(),
                    key: bindings.shown_key(command.id().as_str()),
                    disabled,
                })
            })
            .collect()
    }
}
