//! Compare the dictionary index with a full scan and time the return key on
//! changing prefixes. Uses only the public dictionary and typing model.
use kotovox_core::{
    Converter,
    config::Paths,
    context::WINDOW,
    latin::LatinWords,
    lexicon::Lexicon,
    lm::LanguageModel,
    memory::Memory,
    scheme::{Rules, Scheme},
    session::{Key, Session, Surrounding},
    sound::Readings,
};
use kotovox_lm::Llama;
use std::time::Instant;

fn check_readings(model: &mut Llama) {
    let tokens = ["我", "们", "说", "开"].map(|s| model.token(s).unwrap());
    let scores = |model: &mut Llama, text: &str| {
        let state = model.begin(text, 1);
        let mut out = Vec::new();
        model.log_probs(state, &tokens, &mut out);
        (model.prefix_features(text, Some(state)), out)
    };
    for n in 0..64 {
        let text = format!("打开第{n}个项目。讨论 Rust 的类型和所有权，再按回车");
        let prefix = text.chars().take(n % 27 + 1).collect::<String>();
        let tail = prefix.char_indices().rev().nth(WINDOW - 1).map_or(0, |(i, _)| i);
        let text = &prefix[tail..];
        model.clear();
        let fast = model.correction_features(&prefix);
        assert!(fast == model.correction_features(&prefix));
        let (full, next) = scores(model, text);
        assert!(fast == full, "reading mismatch at prefix {n}");
        model.clear();
        let (cold, expected) = scores(model, text);
        assert!(fast == cold && next == expected, "cache mismatch at prefix {n}");
    }
    println!("64 edit contexts and subsequent typing scores checked against full evaluation");
}

fn check_paths(c: &mut Converter) {
    let cases = [
        ("这是一个用例的时候。", "这是一个用例是吗", Some(("的时候", "是吗"))),
        ("启动code box。", "启动Kotovox", Some(("code box", "Kotovox"))),
        ("这个是千万大模型", "这个是千问大模型", Some(("万", "问"))),
        ("研究升学模型", "研究声学模型", Some(("升", "声"))),
        ("会议安排在周四。", "会议安排在周五。", None),
        ("我要去开会了呃。", "我要去开会了", None),
        ("参数是一百九十二K个字。", "参数是192kHz。", Some(("一百九十二K个字", "192kHz"))),
    ];
    for (original, corrected, pair) in cases {
        for action in ["field", "backspace", "next", "late"] {
            let mut control = None;
            for enabled in [false, true] {
                let mut session = Session::default();
                c.memory = Memory::default();
                c.latin = LatinWords::parse(c.lexicon.latin());
                c.clear_context();
                session.note_recording(original, 1, u64::from(enabled), Surrounding::Unknown);
                let field = Surrounding::Field { before: corrected, after: "" };
                match action {
                    "next" => {
                        session.speech_hints(field, c);
                    }
                    "backspace" => {
                        let kept =
                            original.chars().zip(corrected.chars()).take_while(|(a, b)| a == b).count();
                        for _ in original.chars().skip(kept) {
                            session.key(Key::Backspace, Surrounding::Unknown, c);
                        }
                        session.note_commit(&corrected.chars().skip(kept).collect::<String>());
                        session.key(Key::Enter, Surrounding::Unknown, c);
                    }
                    _ => {
                        if action == "late" {
                            session.key(Key::Enter, Surrounding::Known(original), c);
                        }
                        session.key(Key::Enter, field, c);
                    }
                }
                let result = (c.memory.len(), c.memory.misheard(64), session.take_feedback());
                if let Some(previous) = control.take() {
                    assert_eq!(previous, result);
                } else {
                    control = Some(result);
                }
                let reviews = session.take_reviews();
                if let Some(expected) = pair.filter(|_| enabled && action != "late") {
                    assert_eq!(reviews.len(), 1);
                    assert_eq!(reviews[0].submitted, action != "next");
                    assert_eq!(reviews[0].edits.len(), 1);
                    let edit = &reviews[0].edits[0];
                    assert_eq!((edit.original.as_str(), edit.replacement.as_str()), expected);
                } else {
                    assert!(reviews.is_empty());
                }
            }
        }
    }
    println!("{} editing scenarios checked with sampling off and on", cases.len() * 4);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths = Paths::from_env();
    let lexicon = Lexicon::open(&paths.dictionary())?;
    let text = lexicon.chars().iter().collect::<String>();
    let all = Readings::new(&lexicon);
    let lookup = Readings::within(&lexicon, &[&text]);
    for c in text.chars() {
        assert_eq!(lookup.get(c), all.get(c));
    }
    println!("{} character readings checked", lexicon.chars().len());
    let scheme = Scheme::pinyin(lexicon.syllables(), Rules::default());
    let mut model = Llama::load(&paths.typing_model(), 4)?;
    check_readings(&mut model);
    let mut c = Converter::new(lexicon, scheme, Memory::default(), Box::new(model));
    check_paths(&mut c);
    // Use a fixed known name in both arms, including warm-up.
    c.latin.add_personal("Kotovox");
    for (case, original, corrected) in [
        ("unchanged", "一份计划", "一份计划"),
        ("ending", "开会的时候。", "开会是吗"),
        ("name", "使用code box写代码", "使用Kotovox写代码"),
    ] {
        let mut times = [vec![], vec![]];
        for n in 0..170 {
            let prefix = format!("我们正在讨论第{n}个问题，接下来");
            let heard = format!("{prefix}{original}");
            let after = format!("{prefix}{corrected}");
            // Alternate execution order and evict the prefix before each comparison.
            for enabled in [n % 2 == 0, n % 2 != 0] {
                let mut session = Session::default();
                c.memory = Memory::default();
                c.clear_context();
                session.note_recording(&heard, 1, u64::from(enabled), Surrounding::Unknown);
                let start = Instant::now();
                session.key(Key::Enter, Surrounding::Known(&after), &mut c);
                let edits = session.take_reviews();
                for edit in &edits {
                    std::hint::black_box(edit.message().unwrap());
                }
                std::hint::black_box(session.take_feedback());
                let elapsed = start.elapsed().as_micros();
                assert_eq!(edits.len(), usize::from(enabled && original != corrected));
                if n >= 10 {
                    times[usize::from(enabled)].push(elapsed);
                }
            }
        }
        for (label, mut runs) in ["off", "on"].into_iter().zip(times) {
            runs.sort_unstable();
            println!("{case} {label}: median {} us, p95 {} us", runs[79], runs[151]);
        }
    }
    Ok(())
}
