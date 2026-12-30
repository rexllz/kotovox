//! Exercise the real edit, hint and search paths with fixed acoustic pieces.
//! The public model and dictionary are required. No microphone or personal files.
use kotovox_core::{
    Converter,
    config::Paths,
    dictation::Hints,
    lexicon::Lexicon,
    memory::Memory,
    scheme::{Rules, Scheme},
    session::{Key, Session, Surrounding},
    sound::Readings,
};
use kotovox_lm::Llama;
use kotovox_speech::{
    Error,
    decode::{Circumstances, Ear, Weights, decode},
    names::{Name, Names},
    page::Page,
    transducer::{Piece, PieceId},
};

// The emitter supplies one word piece and one blank in alternation.
// Both interpretations therefore start with exactly the same sounds.
struct Script {
    pieces: Vec<Piece>,
    prior: Vec<f32>,
}

impl Script {
    fn new(prefix: &str, alias: &str) -> Self {
        let mut pieces = vec![Piece::parse("<blk>")];
        pieces.extend(prefix.chars().map(|c| Piece::parse(&format!("▁{c}"))));
        pieces.extend(alias.split(' ').map(|s| Piece::parse(&format!("▁{s}"))));
        Self { prior: vec![-2.; pieces.len()], pieces }
    }
}

impl Ear for Script {
    fn pieces(&self) -> &[Piece] {
        &self.pieces
    }
    fn steps(&self) -> usize {
        (self.pieces.len() - 1) * 2
    }
    fn next(&mut self, at: usize, states: &[[PieceId; 2]]) -> Result<Vec<f32>, Error> {
        let mut row = vec![-40.; self.pieces.len()];
        row[if at.is_multiple_of(2) { 1 + at / 2 } else { 0 }] = 0.;
        Ok(row.repeat(states.len()))
    }
    fn habit(&mut self, _: [PieceId; 2]) -> Result<&[f32], Error> {
        Ok(&self.prior)
    }
}

const EDITS: [(&str, bool); 4] =
    [("帮我启动", true), ("输入的单词是", false), ("请用英文写下", false), ("现在查一下", true)];
const CHECKS: [(&str, bool); 12] = [
    ("今天启动", true),
    ("这两个单词是", false),
    ("用英文写下", false),
    ("麻烦查一下", true),
    ("正在下载", true),
    ("这是软件", true),
    ("写两个单词", false),
    ("帮我拼写", false),
    ("我要安装", true),
    ("请升级", true),
    ("这个英语短语是", false),
    ("保留空格写", false),
];

// Exercise the same plain-text protocol as the frontend and voice process.
fn transmit(hints: Hints) -> Hints {
    let mut remote = Hints::default();
    for line in hints.request().lines() {
        remote.read(line);
    }
    assert_eq!(hints, remote);
    remote
}

fn edit(c: &mut Converter, prefix: &str, heard: &str, meant: &str) {
    let mut field = Session::default();
    field.note_dictation(&format!("{prefix} {heard}。"));
    let text = format!("{prefix} {meant}。");
    let (before, after) = text.split_at(prefix.len() + 2);
    field.key(Key::Enter, Surrounding::Field { before, after }, c);
}

fn teach(c: &mut Converter, alias: &str, name: &str, readings: &Readings) -> Names {
    c.memory = Memory::default();
    for (prefix, prefer) in EDITS {
        let (heard, meant) = if prefer { (alias, name) } else { (name, alias) };
        edit(c, prefix, heard, meant);
    }
    remembered(c, readings)
}

fn remembered(c: &Converter, readings: &Readings) -> Names {
    let remote = transmit(Hints::from_memory(&c.memory));
    assert!(remote.misheard.iter().flat_map(|w| &w.ranks).any(|(_, r)| r.contested()));
    corrections(remote, readings)
}

fn corrections(remote: Hints, readings: &Readings) -> Names {
    Names::new(remote.misheard.iter().map(|word| Name::correction(word, &remote)), readings)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths = Paths::from_env();
    let dictionary = Lexicon::open(&paths.dictionary())?;
    let scheme = Scheme::pinyin(dictionary.syllables(), Rules::default());
    let readings = Readings::new(&dictionary);
    let typing = Llama::load(&paths.typing_model(), 4)?;
    let mut editor = Converter::new(dictionary, scheme, Memory::default(), Box::new(typing));
    let mut reader = Llama::load(&paths.typing_model(), 4)?;
    let weights = Weights { verbatim: true, ..Weights::default() };
    let mut outcomes = [[0; 2]; 10];
    for (alias, name) in [
        ("code box", "Kotovox"),
        ("high tide", "HiTide"),
        ("rain dock", "RainDart"),
        ("birch sail", "BirchSale"),
    ] {
        let mut check = |heard: &str,
                         names: &mut Names,
                         before: &str,
                         spoken: &str,
                         expected: &str,
                         group: usize|
         -> Result<(), Error> {
            let mut page = Page::new(before, Some(&mut reader));
            let context = Circumstances { names, readings: &readings, weights: &weights };
            let result = decode(&mut Script::new(spoken, heard), &mut page, context)?;
            let row = &mut outcomes[group];
            row[0] += usize::from(result.text.strip_prefix(spoken).map(str::trim) == Some(expected));
            row[1] += 1;
            Ok(())
        };
        let mut names = teach(&mut editor, alias, name, &readings);
        for (prefix, prefer) in CHECKS {
            let expected = if prefer { name } else { alias };
            check(alias, &mut names, prefix, "", expected, 0)?;
            check(alias, &mut names, "", prefix, expected, 1)?;
            // Reverse the direction of the acoustic evidence too. The
            // speaker can use an ordinary phrase after teaching the name.
            let group = if prefer { 6 } else { 8 };
            check(name, &mut names, prefix, "", expected, group)?;
            check(name, &mut names, "", prefix, expected, group + 1)?;
        }
        // Say the same two words in isolation, switching topics twice
        // through typed submissions. The spelling memory stays unchanged.
        let mut field = Session::default();
        for word in [name, alias, name] {
            for _ in 0..2 {
                field.key(Key::Enter, Surrounding::Known(word), &mut editor);
            }
            let hints = transmit(field.speech_hints(Surrounding::Known(""), &mut editor));
            names.expect_topics(&hints.before, hints.topics());
            check(alias, &mut names, &hints.before, "", word, 2)?;
        }
        field.forget_context();
        let clean = transmit(field.speech_hints(Surrounding::Known(""), &mut editor));
        assert_eq!(clean, Hints::from_memory(&editor.memory));
        // Reverse one confirmed decision, then switch it back. A fresh
        // field must get the choice through the learned pair alone.
        for (changed, usual) in EDITS {
            teach(&mut editor, alias, name, &readings);
            for desired in [!usual, usual] {
                let (from, to) = if desired { (alias, name) } else { (name, alias) };
                edit(&mut editor, changed, from, to);
                let mut names = remembered(&editor, &readings);
                for (prefix, original) in EDITS {
                    let (index, prefer) = match (prefix == changed, desired == usual) {
                        (true, false) => (3, desired),
                        (true, true) => (4, desired),
                        (false, _) => (5, original),
                    };
                    let expected = if prefer { name } else { alias };
                    check(alias, &mut names, prefix, "", expected, index)?;
                    check(alias, &mut names, "", prefix, expected, index)?;
                }
            }
        }
    }
    for (label, [hits, n]) in [
        "Field prefix",
        "Spoken prefix",
        "Topic changes",
        "Reversals",
        "Changed back",
        "Other uses",
        "Keep name, field prefix",
        "Keep name, spoken prefix",
        "Restore phrase, field prefix",
        "Restore phrase, spoken prefix",
    ]
    .iter()
    .zip(outcomes)
    {
        println!("{label} {hits}/{n}");
    }
    // A correction to a phrase must not apply to one shared word.
    editor.memory = Memory::default();
    edit(&mut editor, "我们在用", "web coding", "vibe coding");
    let replay = transmit(Hints::from_memory(&editor.memory));
    assert!(
        replay.misheard.iter().any(|n| n.meant == "vibe coding" && n.heard.iter().any(|h| h == "web coding"))
    );
    let mut phrase = |names: &mut Names, prefix: &str, heard: &str, target: &str| -> Result<(), Error> {
        let mut page = Page::new(prefix, Some(&mut reader));
        let context = Circumstances { names, readings: &readings, weights: &weights };
        let result = decode(&mut Script::new("", heard), &mut page, context)?;
        assert_eq!(result.text.trim(), target);
        Ok(())
    };
    let mut names = corrections(replay, &readings);
    for (heard, target) in [
        ("web coding", "vibe coding"),
        ("vibe coding", "vibe coding"),
        ("web development", "web development"),
        ("web", "web"),
        ("coding", "coding"),
    ] {
        phrase(&mut names, "我们在用", heard, target)?;
        phrase(&mut names, "", heard, target)?;
    }
    edit(&mut editor, "保留原文", "vibe coding", "web coding");
    let mut names = remembered(&editor, &readings);
    phrase(&mut names, "我们在用", "web coding", "vibe coding")?;
    phrase(&mut names, "保留原文", "web coding", "web coding")?;
    phrase(&mut names, "我们在用", "web development", "web development")?;
    println!("Learned phrase and controls 13/13");

    // The full multiword alias still works on its own after a single
    // edit. Without a prefix, neither a fragment nor a close spelling
    // should insert the project name into another discussion.
    editor.memory = Memory::default();
    edit(&mut editor, "我们在讨论", "code box", "Kotovox");
    let mut names = corrections(transmit(Hints::from_memory(&editor.memory)), &readings);
    for (heard, expected) in [
        ("code box", "Kotovox"),
        ("code", "code"),
        ("box", "box"),
        ("code base", "code base"),
        ("code bot", "code bot"),
    ] {
        phrase(&mut names, "", heard, expected)?;
    }
    println!("One project edit and controls 5/5");

    // Use the actual prefix model and the frontend protocol. A repeated
    // case edit must reinforce a spelling without adding a rival reading.
    editor.memory = Memory::default();
    let prefix = "今天启动";
    for _ in 0..2 {
        edit(&mut editor, prefix, "livemap", "LiveMap");
        for _ in 0..3 {
            edit(&mut editor, prefix, "LiveMap", "LiveMap");
        }
    }
    let hints = transmit(Hints::from_memory(&editor.memory));
    assert_eq!(hints.learned, ["LiveMap"]);
    assert_eq!(hints.misheard.len(), 1);
    let learned = &hints.misheard[0];
    assert_eq!(learned.reinforced, ["livemap"]);
    assert_eq!(learned.ranks.len(), 1);
    assert!(!learned.ranks[0].1.contested());
    let mut names = corrections(hints, &readings);
    phrase(&mut names, prefix, "livemap", "LiveMap")?;
    phrase(&mut names, "", "livemap", "LiveMap")?;
    phrase(&mut names, "", "livemaps", "livemaps")?;
    edit(&mut editor, prefix, "LiveMap", "LIVEMAP");
    let hints = transmit(Hints::from_memory(&editor.memory));
    assert_eq!(hints.learned, ["LIVEMAP"]);
    assert_eq!(hints.misheard[0].meant, "LIVEMAP");
    let mut names = corrections(hints, &readings);
    phrase(&mut names, prefix, "livemap", "LIVEMAP")?;
    println!("Capitalization and controls 4/4");
    Ok(())
}
