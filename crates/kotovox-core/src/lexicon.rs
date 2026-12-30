//! Memory-mapped dictionary: a trie over syllables, in breadth-first order.
//!
//! Because nodes are breadth-first, children and words of consecutive nodes are consecutive too,
//! so one offset array each is enough. All words at one depth have the same length, so their text
//! needs no offsets at all. Characters are 16-bit indexes into a table, which a language model
//! maps to its own tokens once.

use crate::Error;
use memmap2::Mmap;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;

const MAGIC: &[u8; 8] = b"KOTOVOX1";
const HEADER: usize = 56;
const SYLLABLE: usize = 8;
const FREQUENCY_STEPS: f32 = 2900.0;

/// Index into the character table of one dictionary.
pub type CharId = u16;
/// Index into the syllable table of one dictionary.
pub type SyllableId = u16;

// The trie is sorted by sound. This reverse index is shared by revision,
// replay and topic checks, initialized only on the first character lookup.
// Use the dictionary's original frequency codes to preserve ties.
type Reading = (char, std::cmp::Reverse<u16>, SyllableId);

impl Lexicon {
    pub(crate) fn readings(&self, c: char) -> impl Iterator<Item = SyllableId> + '_ {
        let rows = self.by_character.get_or_init(|| {
            let count = self.depths.get(2).map_or(0, |&(n, _)| n as usize);
            let mut rows = Vec::with_capacity(count);
            for id in 0..self.syllables.len() {
                let Some(node) = self.child(0, id as u16) else { continue };
                let (first, _) = self.range(self.layout.word_starts, node);
                for (i, word) in self.words(node, 1).enumerate() {
                    let Some(ch) = word.chars().next() else { continue };
                    let at = self.layout.frequencies + 2 * (first as usize + i);
                    rows.push((
                        self.chars[ch as usize],
                        std::cmp::Reverse(u16_at(&self.file, at)),
                        id as u16,
                    ));
                }
            }
            rows.sort_unstable();
            rows
        });
        let start = rows.partition_point(|row| row.0 < c);
        rows[start..].iter().take_while(move |row| row.0 == c).map(|row| row.2)
    }

    fn nodes(&self, word: &str) -> Option<Vec<u32>> {
        let mut nodes = vec![0];
        for c in word.chars() {
            if c.is_ascii() {
                return None;
            }
            let mut next = Vec::new();
            for syllable in self.readings(c) {
                next.extend(nodes.iter().filter_map(|&node| self.child(node, syllable)));
            }
            if next.is_empty() {
                return None;
            }
            nodes = next;
        }
        Some(nodes)
    }

    pub(crate) fn frequency(&self, word: &str) -> Option<f32> {
        let nodes = self.nodes(word)?;
        let chars = self.chars();
        let same = |w: &crate::lexicon::Word<'_>| w.chars().map(|c| chars[usize::from(c)]).eq(word.chars());
        let length = word.chars().count();
        let words = nodes.into_iter().flat_map(|node| self.words(node, length));
        words.filter(same).map(|w| w.log_frequency).reduce(f32::max)
    }
}

/// Read-only mapping of a compiled dictionary and its lookup tables.
pub struct Lexicon {
    // A converter can be given another mapping. Never reuse its old word IDs.
    pub(crate) generation: u64,
    file: Mmap,
    syllables: Vec<String>,
    chars: Vec<char>,
    layout: Layout,
    /// For each depth: the first word index, and where the text of that word starts.
    depths: Vec<(u32, usize)>,
    by_character: OnceLock<Vec<Reading>>,
    short_names: OnceLock<Vec<(String, String)>>,
    /// Frequency summaries used to normalize search scores.
    pub stats: Stats,
}

#[derive(Clone, Copy, Default)]
struct Layout {
    nodes: usize,
    words: usize,
    children: usize,
    word_starts: usize,
    node_syllables: usize,
    frequencies: usize,
    text: usize,
    text_end: usize,
    latin: usize,
}

/// Natural logs of dictionary totals.
#[derive(Clone, Copy, PartialEq)]
pub struct Stats {
    /// Log sum of frequencies across all entries.
    pub total: f32,
    /// Log sum of frequencies of single characters.
    pub characters: f32,
    /// Log mean frequency among single characters with positive frequency.
    pub character_mean: f32,
    /// Mean frequency of a word, not a log.
    pub mean: f32,
}

/// A dictionary entry borrowing its encoded characters from the mapping.
pub struct Word<'a> {
    text: &'a [u8],
    /// `ln(1 + frequency)`
    pub log_frequency: f32,
}

impl Word<'_> {
    /// Decode the character IDs of this entry in reading order.
    pub fn chars(&self) -> impl ExactSizeIterator<Item = CharId> {
        self.text.as_chunks::<2>().0.iter().map(|&b| CharId::from_le_bytes(b))
    }
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    data.get(offset..offset + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()))
}
fn u16_at(data: &[u8], offset: usize) -> u16 {
    data.get(offset..offset + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}

impl Lexicon {
    /// Map and validate a dictionary. Replace the file by rename while it is in use.
    pub fn open(path: &Path) -> Result<Self, Error> {
        let fail = |e: &str| Error(format!("{}: {e}", path.display()));
        let file = File::open(path).map_err(|e| fail(&e.to_string()))?;
        // SAFETY: dictionaries are replaced by renaming, never edited in place.
        let file = unsafe { Mmap::map(&file) }.map_err(|e| fail(&e.to_string()))?;
        let bad = || fail("damaged or incompatible dictionary, build it again");
        if file.len() < HEADER || &file[..8] != MAGIC {
            return Err(bad());
        }
        let field = |i: usize| u32_at(&file, 8 + i * 4) as usize;
        let [syllables, chars, nodes, words, depth_count, latin] = [0, 1, 2, 3, 4, 5].map(field);
        let real = |i: usize| f32::from_bits(u32_at(&file, 32 + i * 4));
        let stats = Stats { total: real(0), characters: real(1), character_mean: real(2), mean: real(3) };
        if nodes < 2 || words == 0 || !(2..=33).contains(&depth_count)
            || !(1..=65536).contains(&chars) || !(1..=65536).contains(&syllables)
            || !(0..4).all(|i| real(i).is_finite() && real(i) >= 0.0)
            // Bound section arithmetic before multiplying counts on 32-bit hosts.
            || nodes > file.len() / 8 || words > file.len() / 2
        {
            return Err(bad());
        }
        let mut at = HEADER;
        let mut section = |bytes: usize| -> Result<usize, Error> {
            let start = at;
            at = at.checked_add(bytes.next_multiple_of(4)).filter(|&n| n <= file.len()).ok_or_else(bad)?;
            Ok(start)
        };
        let syllable_table = section(syllables * SYLLABLE)?;
        let char_table = section(chars * 4)?;
        let depth_table = section((depth_count + 1) * 4)?;
        let mut layout = Layout {
            nodes,
            words,
            children: section((nodes + 1) * 4)?,
            word_starts: section((nodes + 1) * 4)?,
            node_syllables: section(nodes * 2)?,
            frequencies: section(words * 2)?,
            text: at,
            ..Default::default()
        };
        let mut depths = Vec::new();
        let mut text = layout.text;
        for d in 0..=depth_count {
            let first = u32_at(&file, depth_table + d * 4);
            if (d < 2 && first != 0) || (d == depth_count && first as usize != words) {
                return Err(bad());
            }
            if let Some(&(previous, _)) = depths.last() {
                let count = first.checked_sub(previous).ok_or_else(bad)? as usize;
                let bytes = count.checked_mul((d - 1) * 2).ok_or_else(bad)?;
                text = text.checked_add(bytes).filter(|&n| n <= file.len()).ok_or_else(bad)?;
            }
            depths.push((first, text));
        }
        layout.text_end = text;
        layout.latin = text.next_multiple_of(4);
        if layout.latin.checked_add(latin) != Some(file.len())
            || std::str::from_utf8(&file[layout.latin..]).is_err()
        {
            return Err(bad());
        }
        // Validate the two BFS offset tables once. A broken child range can otherwise
        // point back to its parent or make a short key traverse billions of words.
        let mut child = 1;
        let mut word = 0;
        let mut level_end = 1;
        let mut depth = 0;
        for i in 0..=nodes {
            let next_child = u32_at(&file, layout.children + i * 4) as usize;
            let next_word = u32_at(&file, layout.word_starts + i * 4) as usize;
            if next_child < child
                || next_child > nodes
                || next_word < word
                || next_word > words
                || (i == 0 && (next_child != 1 || next_word != 0))
                || (i > 0 && i < nodes && u16_at(&file, layout.node_syllables + i * 2) as usize >= syllables)
            {
                return Err(bad());
            }
            if i == level_end {
                depth += 1;
                if depths.get(depth).map(|d| d.0 as usize) != Some(next_word)
                    || (i < nodes && next_child <= i)
                {
                    return Err(bad());
                }
                level_end = next_child;
            }
            (child, word) = (next_child, next_word);
        }
        if depth != depth_count
            || child != nodes
            || word != words
            || file[layout.text..text]
                .as_chunks::<2>()
                .0
                .iter()
                .any(|&b| u16::from_le_bytes(b) as usize >= chars)
        {
            return Err(bad());
        }
        let syllables = file[syllable_table..][..syllables * SYLLABLE]
            .as_chunks::<SYLLABLE>()
            .0
            .iter()
            .map(|s| {
                let s = std::str::from_utf8(s).map_err(|_| bad())?.trim_end_matches('\0');
                if s.is_empty() || s.len() >= SYLLABLE || !s.bytes().all(|b| b.is_ascii_lowercase()) {
                    return Err(bad());
                }
                Ok(s.into())
            })
            .collect::<Result<_, Error>>()?;
        let chars = (0..chars)
            .map(|i| char::from_u32(u32_at(&file, char_table + i * 4)).ok_or_else(bad))
            .collect::<Result<_, Error>>()?;
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let generation = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(Self {
            generation,
            syllables,
            chars,
            layout,
            depths,
            stats,
            file,
            by_character: OnceLock::new(),
            short_names: OnceLock::new(),
        })
    }

    /// Syllable spellings indexed by syllable ID.
    pub fn syllables(&self) -> &[String] {
        &self.syllables
    }
    /// Unicode characters indexed by character ID.
    pub fn chars(&self) -> &[char] {
        &self.chars
    }
    /// Total number of entries across all readings.
    pub fn len(&self) -> usize {
        self.layout.words
    }
    /// Whether the dictionary contains no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The bundled Latin word list, see [`crate::latin`].
    pub fn latin(&self) -> &str {
        std::str::from_utf8(&self.file[self.layout.latin..]).unwrap_or("")
    }

    /// Possible two-character short forms of longer Chinese names, paired with
    /// a technical spelling. A Pinyin abbreviation alone never proves identity.
    pub fn short_names(&self) -> &[(String, String)] {
        self.short_names.get_or_init(|| self.find_short_names())
    }

    /// For an unknown three-character continuation, find a unique dictionary
    /// spelling with the same Pinyin and the same last two characters.
    pub fn homophone_head(&self, text: &str) -> Option<char> {
        if text.chars().count() != 3 {
            return None;
        }
        let mut only = None;
        for node in self.nodes(text)? {
            for word in self.words(node, 3) {
                let mut chars = word.chars().map(|id| self.chars[id as usize]);
                let first = chars.next()?;
                if chars.eq(text.chars().skip(1)) {
                    if text.starts_with(first) || only.is_some_and(|c| c != first) {
                        return None;
                    }
                    only = Some(first);
                }
            }
        }
        only
    }

    fn find_short_names(&self) -> Vec<(String, String)> {
        // A product may use only the first syllable's initial in Latin script.
        // Search only the last two syllables of four-character compounds. The
        // dictionary may contain the full name but lack the spoken short form.
        let mut endings = HashMap::new();
        for line in self.latin().lines() {
            let Some((word, weight)) = line.split_once('\t') else { continue };
            if weight == "0"
                || word.len() < 4
                || !word.as_bytes()[0].is_ascii_uppercase()
                || !word.as_bytes()[1..].iter().all(u8::is_ascii_lowercase)
            {
                continue;
            }
            let Some(last) = self.syllables.iter().position(|s| s == &word[1..]) else { continue };
            let initial = word.as_bytes()[0].to_ascii_lowercase();
            for (first, pinyin) in self.syllables.iter().enumerate() {
                if pinyin.as_bytes().first() == Some(&initial) {
                    endings.insert((first as u16, last as u16), word);
                }
            }
        }
        if endings.is_empty() || self.depths.len() < 6 {
            return Vec::new();
        }
        // Breadth-first node ranges let us visit just the two levels needed.
        let edge = |id| u16_at(&self.file, self.layout.node_syllables + id as usize * 2);
        let children = |id| self.range(self.layout.children, id);
        let mut start = 0;
        for _ in 0..3 {
            start = children(start).0;
        }
        let mut names = Vec::new();
        for parent in start..children(start).0 {
            let (low, high) = children(parent);
            for node in low..high {
                let Some(&latin) = endings.get(&(edge(parent), edge(node))) else { continue };
                let pair = self.child(0, edge(parent)).and_then(|n| self.child(n, edge(node)));
                for word in self.words(node, 4) {
                    // An independent word already competes on its own merits.
                    if pair.is_some_and(|p| self.words(p, 2).any(|w| w.chars().eq(word.chars().skip(2)))) {
                        continue;
                    }
                    let form: String = word.chars().skip(2).map(|id| self.chars[id as usize]).collect();
                    names.push((form, latin.to_owned()));
                }
            }
        }
        names.sort_unstable();
        names.dedup();
        names
    }

    /// Follows one syllable from a node. The root is node 0.
    pub fn child(&self, node: u32, syllable: SyllableId) -> Option<u32> {
        let (mut low, mut high) = self.range(self.layout.children, node);
        while low < high {
            let middle = low + (high - low) / 2;
            match u16_at(&self.file, self.layout.node_syllables + middle as usize * 2).cmp(&syllable) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => return Some(middle),
            }
        }
        None
    }

    /// Match the sorted readings against this node's children, starting each
    /// lookup at the end of the preceding one. Most deep nodes have few children.
    pub(crate) fn follow<'a>(
        &'a self,
        node: u32,
        readings: &'a [(SyllableId, f32)],
    ) -> impl Iterator<Item = (u32, f32)> + 'a {
        let (mut low, high) = self.range(self.layout.children, node);
        let mut remaining = readings;
        std::iter::from_fn(move || {
            while low < high {
                let (&(syllable, cost), rest) = remaining.split_first()?;
                remaining = rest;
                // A binary search still wins for the wide top of the trie.
                let mut hi = high;
                while hi - low > 8 {
                    let mid = low + (hi - low) / 2;
                    if u16_at(&self.file, self.layout.node_syllables + mid as usize * 2) < syllable {
                        low = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                while low < high {
                    let id = u16_at(&self.file, self.layout.node_syllables + low as usize * 2);
                    if id > syllable {
                        break;
                    }
                    low += 1;
                    if id == syllable {
                        return Some((low - 1, cost));
                    }
                }
            }
            None
        })
    }

    /// Whether a longer word can continue from this node.
    pub fn has_children(&self, node: u32) -> bool {
        let (low, high) = self.range(self.layout.children, node);
        low < high
    }

    /// Words spelled by the path to `node`, most frequent first.
    pub fn words(&self, node: u32, depth: usize) -> impl Iterator<Item = Word<'_>> {
        let (low, high) = self.range(self.layout.word_starts, node);
        let (first, text) = self.depths.get(depth).copied().unwrap_or((u32::MAX, 0));
        let valid =
            self.depths.get(depth.saturating_add(1)).is_some_and(|&(end, _)| low >= first && high <= end);
        let range = if valid { low..high } else { 0..0 };
        range.filter_map(move |w| {
            let start = text + (w - first) as usize * depth * 2;
            let end = start + depth * 2;
            (end <= self.layout.text_end).then(|| Word {
                text: &self.file[start..end],
                log_frequency: f32::from(u16_at(&self.file, self.layout.frequencies + w as usize * 2))
                    / FREQUENCY_STEPS,
            })
        })
    }

    fn range(&self, table: usize, node: u32) -> (u32, u32) {
        if node as usize >= self.layout.nodes {
            return (0, 0);
        }
        let at = table + node as usize * 4;
        (u32_at(&self.file, at), u32_at(&self.file, at + 4))
    }
}

/// Compiles dictionary sources into the format above.
#[derive(Default)]
pub struct Builder {
    ids: BTreeMap<String, u16>,
    entries: Vec<(Vec<u16>, String, u32)>,
    latin: BTreeMap<String, u8>,
    /// Number of entries rejected for an invalid spelling or character count.
    pub skipped: usize,
}

impl Builder {
    /// Adds one word with its space-separated reading.
    pub fn add(&mut self, text: &str, reading: &str, frequency: u32) {
        let parts: Vec<_> = reading.split_ascii_whitespace().collect();
        let valid = |p: &&str| p.len() < SYLLABLE && p.bytes().all(|b| b.is_ascii_lowercase());
        if parts.is_empty()
            || parts.len() > 32
            || parts.len() != text.chars().count()
            || !parts.iter().all(valid)
        {
            self.skipped += 1;
            return;
        }
        let code = parts
            .iter()
            .map(|p| {
                let next = self.ids.len() as u16;
                *self.ids.entry((*p).into()).or_insert(next)
            })
            .collect();
        self.entries.push((code, text.into(), frequency));
    }

    /// Adds a Latin word. Weight 0 is an ordinary word, 1 a technical term.
    pub fn add_latin(&mut self, word: &str, weight: u8) {
        if crate::latin::acceptable(word) {
            let w = self.latin.entry(word.into()).or_default();
            *w = (*w).max(weight);
        }
    }

    /// Adds a Rime `*.dict.yaml` file with `text<TAB>pinyin[<TAB>weight]` lines.
    pub fn add_rime(&mut self, source: &str) {
        for (text, rest) in rime_lines(source) {
            let mut parts = rest.split('\t');
            let reading = parts.next().unwrap_or("");
            let default = if text.chars().count() == 1 { 0 } else { 100 };
            let frequency = parts.next().and_then(|w| w.trim().parse().ok()).unwrap_or(default);
            self.add(text, reading, frequency);
        }
    }

    /// Import ordinary Latin names from the first column of a Rime dictionary.
    pub fn add_rime_latin(&mut self, source: &str) {
        for (text, _) in rime_lines(source) {
            self.add_latin(text, 0);
        }
    }

    /// Writes the dictionary next to `path`, then renames it into place.
    pub fn write(mut self, path: &Path) -> Result<usize, Error> {
        if self.entries.is_empty() {
            return Err(Error("no dictionary entries".into()));
        }
        if self.ids.len() > usize::from(u16::MAX) + 1 {
            return Err(Error("too many different syllables".into()));
        }
        // Renumber syllables alphabetically.
        let mut order = vec![0u16; self.ids.len()];
        for (new, &old) in self.ids.values().enumerate() {
            order[old as usize] = new as u16;
        }
        for (code, ..) in &mut self.entries {
            code.iter_mut().for_each(|id| *id = order[*id as usize]);
        }
        self.entries.sort_by(|a, b| (&a.0, b.2, &a.1).cmp(&(&b.0, a.2, &b.1)));

        let mut chars: Vec<char> = Vec::new();
        let mut char_ids: HashMap<char, u16> = HashMap::new();
        let (mut children, mut word_starts) = (Vec::new(), Vec::new());
        let (mut node_syllables, mut frequencies) = (vec![0u16], Vec::new());
        let (mut text, mut depths) = (Vec::new(), vec![0u32]);
        let (mut total, mut character_total, mut weighted) = (0u64, 0u64, 0u64);
        let root = 0..self.entries.len();
        let mut level = Vec::from([root]);
        let mut depth = 0;
        while !level.is_empty() {
            let mut next = Vec::new();
            for range in level {
                word_starts.push(frequencies.len() as u32);
                children.push(node_syllables.len() as u32);
                let mut seen = HashSet::new();
                let mut i = range.start;
                while i < range.end && self.entries[i].0.len() == depth {
                    let (_, word, frequency) = &self.entries[i];
                    i += 1;
                    if !seen.insert(word) {
                        continue;
                    }
                    total += u64::from(*frequency);
                    if depth == 1 && *frequency > 0 {
                        character_total += u64::from(*frequency);
                        weighted += 1;
                    }
                    let log = (*frequency as f32).ln_1p() * FREQUENCY_STEPS;
                    frequencies.push(log.round().min(65535.0) as u16);
                    for c in word.chars() {
                        let id = *char_ids.entry(c).or_insert_with(|| {
                            chars.push(c);
                            (chars.len() - 1) as u16
                        });
                        text.push(id);
                    }
                }
                while i < range.end {
                    let syllable = self.entries[i].0[depth];
                    let start = i;
                    while i < range.end && self.entries[i].0[depth] == syllable {
                        i += 1;
                    }
                    node_syllables.push(syllable);
                    next.push(start..i);
                }
            }
            level = next;
            depth += 1;
            depths.push(frequencies.len() as u32);
        }
        if chars.len() > 65535 {
            return Err(Error("too many different characters".into()));
        }
        children.push(node_syllables.len() as u32);
        word_starts.push(frequencies.len() as u32);
        let latin: String = self.latin.iter().map(|(w, k)| format!("{w}\t{k}\n")).collect();

        let mut out = Vec::new();
        out.extend(MAGIC);
        let counts = [
            self.ids.len(),
            chars.len(),
            node_syllables.len(),
            frequencies.len(),
            depths.len() - 1,
            latin.len(),
        ];
        counts.iter().for_each(|&n| out.extend((n as u32).to_le_bytes()));
        let character_mean = character_total.max(1) as f32 / weighted.max(1) as f32;
        let stats = [
            (total.max(1) as f32).ln(),
            (character_total.max(1) as f32).ln(),
            character_mean.ln(),
            total as f32 / frequencies.len() as f32,
        ];
        stats.iter().for_each(|v| out.extend(v.to_bits().to_le_bytes()));
        out.resize(HEADER, 0);
        let pad = |out: &mut Vec<u8>| out.resize(out.len().next_multiple_of(4), 0);
        for s in self.ids.keys() {
            let start = out.len();
            out.extend(s.as_bytes());
            out.resize(start + SYLLABLE, 0);
        }
        chars.iter().for_each(|&c| out.extend((c as u32).to_le_bytes()));
        for table in [&depths, &children, &word_starts] {
            table.iter().for_each(|v| out.extend(v.to_le_bytes()));
        }
        for table in [&node_syllables, &frequencies, &text] {
            table.iter().for_each(|v| out.extend(v.to_le_bytes()));
            pad(&mut out);
        }
        out.extend(latin.as_bytes());
        crate::storage::replace(path, |f| f.write_all(&out))
            .map_err(|e| Error(format!("{}: {e}", path.display())))?;
        Ok(frequencies.len())
    }
}

fn rime_lines(source: &str) -> impl Iterator<Item = (&str, &str)> {
    source
        .lines()
        .skip_while(|l| l.trim_end() != "...")
        .skip(1)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('\t'))
}
