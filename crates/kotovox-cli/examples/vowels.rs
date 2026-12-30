//! Compare clean typing with one repeated vowel from a public evaluation TSV.
//! Only the second column (reference text) is read. Print counts, never the prompts.

use kotovox_core::config::Paths;
use kotovox_core::lexicon::Lexicon;
use kotovox_core::memory::Memory;
use kotovox_core::scheme::{Rules, Scheme};
use kotovox_core::{Candidate, Converter, Options};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};

/// Avoid guessing the correct reading of a character with multiple dictionary entries.
fn readings(lex: &Lexicon) -> HashMap<char, usize> {
    let mut table = HashMap::new();
    for id in 0..lex.syllables().len() {
        let Some(node) = lex.child(0, id as u16) else { continue };
        for word in lex.words(node, 1) {
            let Some(&c) = word.chars().next().and_then(|x| lex.chars().get(x as usize)) else {
                continue;
            };
            let item = table.entry(c).or_insert(id);
            if *item != id {
                *item = usize::MAX;
            }
        }
    }
    table.retain(|c, index| {
        let Some(p) = lex.syllables().get(*index) else { return false };
        matches!(*c, '\u{4e00}'..='\u{9fff}') && p.len() >= 2 && p.bytes().all(|b| b.is_ascii_lowercase())
    });
    table
}

struct Probe {
    keys: String,
    extra: String,
    expected: String,
}

fn probe(text: &str, lookup: &HashMap<char, &str>, seen: &mut HashSet<String>) -> Option<Probe> {
    let chars: Vec<_> = text.chars().collect();
    for group in chars.windows(6) {
        let Some(pieces) = group.iter().map(|c| lookup.get(c).copied()).collect::<Option<Vec<_>>>() else {
            continue;
        };
        let vowels = ['a', 'e', 'o'];
        let Some(i) = (1..5).find(|&i| pieces[i].ends_with(vowels) && !pieces[i + 1].starts_with(vowels))
        else {
            continue;
        };
        let keys = pieces.concat();
        if keys.as_bytes().windows(2).any(|v| v[0] == v[1] && vowels.contains(&char::from(v[0])))
            || !seen.insert(keys.clone())
        {
            continue;
        }
        let end: usize = pieces[..=i].iter().map(|x| x.len()).sum();
        let mut extra = keys.clone();
        extra.insert(end, char::from(keys.as_bytes()[end - 1]));
        return Some(Probe { keys, extra, expected: group.iter().collect() });
    }
    None
}

#[derive(Default, Debug, PartialEq)]
struct Reach {
    first: usize,
    page: usize,
    two_pages: usize,
    any_start: usize,
}

impl Reach {
    fn add(&mut self, candidates: &[Candidate], page: usize, keys: &str, expected: &str) {
        let mut rows = candidates.iter().take(page * 2);
        if let Some(i) = rows.clone().position(|c| c.consumed == keys.len() && c.text == expected) {
            self.first += usize::from(i == 0);
            self.page += usize::from(i < page);
            self.two_pages += 1;
        }
        // This only checks whether some displayed text matches the beginning
        // of the reference. The remaining keys may still need correction.
        self.any_start += usize::from(rows.any(|c| !c.text.is_empty() && expected.starts_with(&c.text)));
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let files = std::env::args_os().skip(1);
    if files.len() == 0 {
        return Err("supply public TSV files in evaluation order (WAV path, reference text)".into());
    }
    let paths = Paths::from_env();
    let lex = Lexicon::open(&paths.dictionary())?;
    let spellings = lex.syllables().to_vec();
    let table = readings(&lex).into_iter().map(|(c, i)| (c, spellings[i].as_str())).collect();
    let model =
        kotovox_lm::Llama::load(&paths.typing_model(), kotovox_core::config::Config::default().threads)?;
    let scheme = Scheme::pinyin(lex.syllables(), Rules::default());
    let mut converter = Converter::new(lex, scheme, Memory::default(), Box::new(model));
    let mut previous = HashSet::new();
    let opts = Options::default();
    let mut out = std::io::stdout().lock();
    for (index, path) in files.enumerate() {
        let mut seen = HashSet::new();
        let mut count = 0;
        let mut hits = [Reach::default(), Reach::default()];
        for row in BufReader::new(std::fs::File::open(path)?).lines() {
            let row = row?;
            let text = row.split('\t').nth(1).ok_or("missing reference column")?;
            let Some(p) = probe(text, &table, &mut seen) else { continue };
            if !previous.insert(p.keys.clone()) {
                continue;
            }
            count += 1;
            for (keys, scores) in [&p.keys, &p.extra].into_iter().zip(&mut hits) {
                let result = converter.convert(keys, "", opts, &|| false).ok_or("cancelled")?;
                converter.clear_context();
                scores.add(&result.candidates, opts.page, keys, &p.expected);
            }
        }
        writeln!(
            out,
            "Set {}   Pairs {count}   First/page clean {}/{}   Doubled {}/{}",
            index + 1,
            hits[0].first,
            hits[0].page,
            hits[1].first,
            hits[1].page
        )?;
        writeln!(
            out,
            "Two pages   Full/any start clean {}/{}   Doubled {}/{}",
            hits[0].two_pages, hits[0].any_start, hits[1].two_pages, hits[1].any_start
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prefix_and_a_complete_choice_on_the_second_page_count_separately() {
        let item = |text: &str, consumed| Candidate { text: text.into(), consumed, splits: vec![] };
        let cases = [item("词", 2), item("山", 4), item("山水", 8), item("山上", 8), item("山下", 8)];
        let mut reach = Reach::default();
        for text in ["山水", "山下", "山", "天边"] {
            reach.add(&cases, 2, "shanshui", text);
        }
        assert_eq!(reach, Reach { first: 0, page: 0, two_pages: 1, any_start: 3 });
    }

    #[test]
    fn one_middle_slip_and_no_repeated_prompts() {
        let readings = HashMap::from([
            ('我', "wo"),
            ('坐', "zuo"),
            ('车', "che"),
            ('去', "qu"),
            ('上', "shang"),
            ('班', "ban"),
        ]);
        let mut seen = HashSet::new();
        let p = probe("我坐车去上班", &readings, &mut seen).unwrap();
        assert_eq!(p.keys, "wozuochequshangban");
        assert_eq!(p.extra, "wozuoochequshangban");
        assert!(probe("我坐车去上班", &readings, &mut seen).is_none());
        assert!(probe("我坐车，去上班", &readings, &mut seen).is_none());
    }
}
