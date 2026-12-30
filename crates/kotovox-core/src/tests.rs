//! Tests of search and session with a tiny dictionary and a model made of word pairs.

use crate::lexicon::{Builder, Lexicon};
use crate::lm::{LanguageModel, State, Token};
use crate::memory::Memory;
use crate::scheme::{Rules, Scheme};
use crate::session::{Key, Session, Stroke, Surrounding};
use crate::{Converter, Options};

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Claim an unused directory before creating, replacing or removing any fixtures.
pub(crate) fn workdir() -> std::path::PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("kotovox-core-{}-{n}", std::process::id()));
        match builder.create(&path) {
            Ok(()) => return path,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("could not create test directory: {e}"),
        }
    }
}

/// Every character is equally likely, except listed pairs.
struct Pairs {
    text: Vec<String>,
    likely: &'static [&'static str],
    waiting: bool,
    probes: Arc<AtomicUsize>,
}

impl LanguageModel for Pairs {
    fn features(&self, before: &str) -> Option<crate::context::Features> {
        let mut input = [0.0; crate::context::WIDTH];
        input[before.trim_end().chars().last()? as usize % crate::context::WIDTH] = 1.0;
        crate::context::Features::normalized(input)
    }

    fn token(&self, piece: &str) -> Option<Token> {
        let c = piece.chars().next()?;
        (c != '𠮷').then_some(c as Token)
    }
    fn vocab_size(&self) -> usize {
        1000
    }
    fn search_capacity(&self) -> usize {
        400
    }
    fn can_reuse_scores(&self, context: &str) -> bool {
        self.text.first().is_some_and(|old| old == context)
    }
    fn begin(&mut self, context: &str, reserve: usize) -> State {
        assert!(reserve <= self.search_capacity());
        self.text = vec![context.into()];
        0
    }
    fn append(&mut self, state: State, token: Option<Token>) -> State {
        let mut text = self.text[state as usize].clone();
        text.push(token.and_then(char::from_u32).unwrap_or('?'));
        self.text.push(text);
        assert!(self.text.len() <= self.search_capacity() + 1);
        self.waiting = true;
        (self.text.len() - 1) as State
    }
    fn evaluate(&mut self) {
        self.waiting = false;
    }
    fn log_probs(&mut self, state: State, tokens: &[Token], out: &mut Vec<f32>) {
        self.probes.fetch_add(1, Ordering::Relaxed);
        assert!(!self.waiting, "scores were read before evaluate()");
        let before = &self.text[state as usize];
        out.clear();
        out.extend(tokens.iter().map(|&t| {
            let mut text = before.clone();
            text.push(char::from_u32(t).unwrap());
            if self.likely.iter().any(|p| text.ends_with(p)) { -1.0 } else { -7.0 }
        }));
    }
    fn clear(&mut self) {
        self.text.clear();
    }
}

fn converter(likely: &'static [&'static str]) -> Converter {
    counting_converter(likely, Arc::default())
}

fn counting_converter(likely: &'static [&'static str], probes: Arc<AtomicUsize>) -> Converter {
    with_entries(likely, probes, |_| {})
}

fn with_entries(
    likely: &'static [&'static str],
    probes: Arc<AtomicUsize>,
    add: impl FnOnce(&mut Builder),
) -> Converter {
    let dir = workdir();
    let path = dir.join("test.kvd");
    let mut b = Builder::default();
    b.add_rime(
        "name: test\n...\n# note\n你\tni\t900\n泥\tni\t50\n好\thao\t800\n号\thao\t300\n西\txi\t200\n安\tan\t200\n\
         先\txian\t500\n现\txian\t400\n中\tzhong\t500\n国\tguo\t400\n果\tguo\t100\n的\tde\t9000\n𠮷\tji\t5\n用\tyong\t500\n\
         艾\tai\t50\n瑞\trui\t50\n\
         你好\tni hao\t700\n西安\txi an\t300\n中国\tzhong guo\t800\n泥号\tni hao\t0\n错\tbad\tline\n三个字\tsan ge\n",
    );
    for (word, weight) in [("config", 1), ("Docker", 1), ("women", 0), ("JavaScript", 1), ("bad-word", 1)] {
        b.add_latin(word, weight);
    }
    add(&mut b);
    assert_eq!(b.skipped, 1);
    b.write(&path).unwrap();
    let lexicon = Lexicon::open(&path).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    let scheme = Scheme::pinyin(lexicon.syllables(), Rules::default());
    let model = Pairs { text: Vec::new(), likely, waiting: false, probes };
    Converter::new(lexicon, scheme, Memory::default(), Box::new(model))
}

fn texts(c: &mut Converter, keys: &str, context: &str) -> Vec<String> {
    let result = c.convert(keys, context, Options::default(), &|| false).unwrap();
    for item in &result.candidates {
        assert_eq!(item.splits.last().map(|&s| usize::from(s)), Some(item.consumed), "{item:?}");
    }
    result.candidates.into_iter().map(|c| c.text).collect()
}

#[test]
fn converts_words_and_sentences() {
    let mut c = converter(&[]);
    assert_eq!(texts(&mut c, "nihao", "")[0], "你好");
    assert_eq!(texts(&mut c, "zhongguo", "")[0], "中国");
    assert_eq!(texts(&mut c, "zg", "")[0], "中国");
    assert_eq!(texts(&mut c, "zhogn", "")[0], "中");
    let both = texts(&mut c, "xian", "");
    assert!(both.contains(&"先".into()) && both.contains(&"西安".into()), "{both:?}");
    assert_eq!(texts(&mut c, "xi'an", "")[0], "西安");
    assert!(texts(&mut c, "", "").is_empty() && texts(&mut c, "ni!", "").is_empty());
    assert!(texts(&mut c, &"ni".repeat(60), "").is_empty());
}

#[test]
fn context_and_the_model_choose_between_homophones() {
    assert_eq!(texts(&mut converter(&[]), "xian", "")[0], "先");
    assert_eq!(texts(&mut converter(&["在现"]), "xian", "在")[0], "现");
}

#[test]
fn indexed_readings_keep_rare_pronunciations_and_break_ties_like_a_full_scan() {
    let c = with_entries(&[], Arc::default(), |b| {
        b.add("重", "chong", 50);
        b.add("重", "zhong", 500);
        b.add("行", "xing", 100);
        b.add("行", "hang", 100);
        b.add("重行", "chong xing", 20);
    });
    let l = &c.lexicon;
    let readings = |ch| l.readings(ch).map(|i| &*l.syllables()[usize::from(i)]).collect::<Vec<_>>();
    assert_eq!(readings('重'), ["zhong", "chong"]);
    assert_eq!(readings('行'), ["hang", "xing"]);
    assert!(l.frequency("重行").is_some());
    assert!(l.frequency("重好").is_none());
    let full = crate::sound::Readings::new(l);
    let short = crate::sound::Readings::within(l, &["重行𠮷"]);
    for c in "重行𠮷".chars() {
        assert_eq!(short.get(c), full.get(c));
    }
}

#[test]
fn latin_words_mix_with_chinese() {
    let mut c = converter(&[]);
    assert_eq!(texts(&mut c, "nideconfig", "")[0], "你的config");
    assert_eq!(texts(&mut c, "yongdockerhao", "")[0], "用Docker好");
    assert_eq!(texts(&mut c, "yongjavasc", "")[0], "用JavaScript");
    // A short word is not mistaken for initials, and unknown words leave Pinyin alone.
    c.latin.add_personal("mac");
    assert_eq!(texts(&mut c, "yongmachao", "")[0], "用mac好");
    c.latin.add_personal("nic");
    let all = texts(&mut c, "nic", "");
    assert!(all[0] == "nic" && all.contains(&"你".into()), "{all:?}");
    assert_eq!(texts(&mut c, "yongvinputhao", "")[0], "用vinput好");
    assert!(texts(&mut c, "yongvimuhao", "").iter().any(|t| t == "用vimu好"));
    c.latin.add_personal("niri");
    assert_eq!(texts(&mut c, "niride", "")[0], "niri的");
    assert_eq!(texts(&mut c, "DOCKER", "")[0], "DOCKER");
}

#[test]
fn unfamiliar_context_names_are_transient_and_keep_the_latest_case() {
    let mut c = converter(&[]);
    assert_eq!(texts(&mut c, "yongquenvoxhao", "quenvox QuenVox")[0], "用QuenVox好");
    assert!(!c.latin.contains("QuenVox") && c.memory.is_empty());
    assert!(!texts(&mut c, "yongquenvoxhao", "").contains(&"用QuenVox好".to_owned()));
    assert_eq!(texts(&mut c, "nihao", "NiHao")[0], "你好");
}

#[test]
fn a_rare_character_unknown_to_the_model_is_still_offered() {
    assert!(texts(&mut converter(&[]), "ji", "").contains(&"𠮷".into()));
}

#[test]
fn cancelling_stops_the_search() {
    assert!(converter(&[]).convert("nihao", "", Options::default(), &|| true).is_none());
}

fn typed(s: &mut Session, c: &mut Converter, keys: &str) -> String {
    keys.chars()
        .filter_map(|k| {
            let key = match k {
                ' ' => Key::Space,
                '\n' => Key::Enter,
                '<' => Key::Backspace,
                '>' => Key::Next,
                '~' => Key::Escape,
                k => Key::Char(k),
            };
            s.key(key, Surrounding::Unknown, c).commit
        })
        .collect()
}

#[test]
fn a_session_types_edits_and_commits() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    assert_eq!(typed(&mut s, &mut c, "nihao "), "你好");
    assert_eq!(typed(&mut s, &mut c, "nihao,"), "你好，");
    assert_eq!(typed(&mut s, &mut c, "nihaoo< "), "你好");
    assert_eq!(typed(&mut s, &mut c, "nihao~"), "");
    assert!(s.is_empty() && s.candidates().is_empty());
    assert_eq!(typed(&mut s, &mut c, "nihao\n"), "nihao");
    typed(&mut s, &mut c, "nihao");
    assert_eq!(s.preedit(), "ni hao");
    s.reset();
    assert!(!s.key(Key::Space, Surrounding::Unknown, &mut c).handled);
    assert!(!s.key(Key::Char('7'), Surrounding::Unknown, &mut c).handled);
    // A dot after a digit stays a dot.
    assert!(!s.key(Key::Char('.'), Surrounding::Unknown, &mut c).handled);
}

#[test]
fn choices_are_remembered_and_can_be_forgotten() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    typed(&mut s, &mut c, "nihao");
    let index = s.candidates().iter().position(|x| x.text == "泥").unwrap();
    s.choose(index, Surrounding::Unknown, &mut c);
    assert_eq!(s.preedit(), "泥hao");
    typed(&mut s, &mut c, "<");
    assert_eq!(s.preedit(), "泥ha");
    typed(&mut s, &mut c, "o");
    let index = s.candidates().iter().position(|x| x.text == "号").unwrap();
    assert_eq!(s.choose(index, Surrounding::Unknown, &mut c).commit.as_deref(), Some("泥号"));
    typed(&mut s, &mut c, "nihao");
    assert_eq!(s.candidates()[0].text, "泥号");
    s.key(Key::Forget, Surrounding::Unknown, &mut c);
    assert_eq!(s.candidates()[0].text, "你好");
}

#[test]
fn later_complete_sentences_keep_first_page_keys_and_can_be_selected() {
    let mut c = with_entries(&[], Arc::default(), |b| {
        for (i, ch) in ["妮", "拟", "尼", "腻", "逆", "倪", "呢"].into_iter().enumerate() {
            b.add(ch, "ni", 20 - i as u32);
        }
    });
    let keys = "nihaozhongguo";
    for page in [3, 5, 9] {
        let mut s = Session::default();
        s.options.page = page;
        let mut first_only = s.options;
        first_only.limit = page;
        let first = c.convert(keys, "", first_only, &|| false).unwrap();
        assert_eq!(first.candidates.len(), page);
        typed(&mut s, &mut c, keys);
        assert_eq!(&s.candidates()[..page], first.candidates);
        assert!(s.candidates()[..page].iter().any(|x| x.consumed < keys.len()));
        let whole = s.candidates()[page].clone();
        assert_eq!(whole.consumed, keys.len());
        assert_eq!(s.candidates().iter().filter(|x| x.text == whole.text).count(), 1);
        typed(&mut s, &mut c, "=");
        assert_eq!(s.highlighted(), page);
        typed(&mut s, &mut c, "-");
        assert_eq!(s.highlighted(), 0);
        assert_eq!(typed(&mut s, &mut c, "=1"), whole.text);
        assert!(s.candidates().is_empty());
        typed(&mut s, &mut c, keys);
        assert_eq!(s.candidates()[0], whole);
        s.key(Key::Forget, Surrounding::Unknown, &mut c);
        assert_eq!(&s.candidates()[..page], first.candidates);
    }
}

#[test]
fn new_latin_words_are_remembered_after_enter() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    assert_eq!(typed(&mut s, &mut c, "nihaox\n"), "nihaox");
    assert_eq!(texts(&mut c, "yongnihaox", "")[0], "用nihaox");
}

#[test]
fn password_fields_leave_no_trace() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    typed(&mut s, &mut c, "hao nihao");
    for k in
        "nihao".chars().map(Key::Char).chain([Key::Next, Key::Space, Key::Enter, Key::Forget, Key::Char(',')])
    {
        assert_eq!(s.key(k, Surrounding::Private, &mut c), Default::default());
        assert!(s.is_empty() && s.candidates().is_empty());
    }
    assert!(c.memory.is_empty() && s.recent_for_tests().is_empty());
    typed(&mut s, &mut c, "nihao");
    assert!(!s.choose(1, Surrounding::Private, &mut c).handled);
    assert!(s.is_empty() && c.memory.is_empty());
}

#[test]
fn transient_fields_can_compose_but_cannot_teach_or_review() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let field = Surrounding::Transient;
    let chars = |s: &mut Session, c: &mut Converter, text: &str| {
        for ch in text.chars() {
            s.key(Key::Char(ch), field, c);
        }
    };
    s.note_recording("Prior example", 1, 2, Surrounding::Unknown);
    chars(&mut s, &mut c, "nihao");
    assert_eq!(s.key(Key::Space, field, &mut c).commit.as_deref(), Some("你好"));
    chars(&mut s, &mut c, "nihao");
    let i = s.candidates().iter().position(|x| x.text == "泥").unwrap();
    assert!(s.choose(i, field, &mut c).handled);
    let i = s.candidates().iter().position(|x| x.text == "号").unwrap();
    assert_eq!(s.choose(i, field, &mut c).commit.as_deref(), Some("泥号"));
    chars(&mut s, &mut c, "nihaox");
    assert_eq!(s.key(Key::Enter, field, &mut c).commit.as_deref(), Some("nihaox"));
    assert!(c.memory.is_empty() && !c.latin.contains("nihaox"));
    s.note_recording("Fixture", 3, 4, field);
    chars(&mut s, &mut c, "1,");
    s.key(Key::Enter, field, &mut c);
    assert!(!s.suspend(field, &mut c));
    assert!(s.recent_for_tests().is_empty());
    assert!(s.take_feedback().is_empty() && s.take_reviews().is_empty());
    let hints = s.speech_hints(Surrounding::Unknown, &mut c);
    assert!(hints.before.is_empty() && hints.nearby.is_empty() && hints.topic.is_empty());
    // A non-XIM client with no surrounding text still supports correction and undo.
    assert_eq!(typed(&mut s, &mut c, "nihaox\n"), "nihaox");
    assert!(c.latin.contains("nihaox"));
    chars(&mut s, &mut c, "nihaox");
    s.key(Key::Forget, field, &mut c);
    assert!(c.latin.contains("nihaox"));
}

#[test]
fn transient_composition_is_independent_of_prior_personal_rankings() {
    let mut c = converter(&[]);
    let mut normal = Session::default();
    let mut temporary = Session::default();
    c.memory.learn("nihao", "泥号", &[2, 5]);
    c.latin.add_personal("CedarNest");
    c.memory.learn("quietbay", "QuietBay", &[8]);
    c.refresh_learned();
    let enter = |s: &mut Session, mode, c: &mut Converter, text: &str| {
        s.reset();
        for ch in text.chars() {
            s.key(Key::Char(ch), mode, c);
        }
        s.candidates().iter().map(|v| v.text.clone()).collect::<Vec<_>>()
    };
    // One converter serves all fields, including a still-open composition.
    for _ in 0..2 {
        let normal_page = enter(&mut normal, Surrounding::Unknown, &mut c, "nihao");
        assert_eq!(normal_page[0], "泥号");
        let public = enter(&mut temporary, Surrounding::Transient, &mut c, "nihao");
        assert_eq!(public[0], "你好");
        for (keys, name) in [("cedarnest", "CedarNest"), ("quietbay", "QuietBay")] {
            let page = enter(&mut normal, Surrounding::Unknown, &mut c, keys);
            assert!(page.iter().any(|v| v == name));
            for input in [keys, &keys[..5]] {
                let page = enter(&mut temporary, Surrounding::Transient, &mut c, input);
                assert!(!page.iter().any(|v| v == name));
            }
        }
        let public = enter(&mut temporary, Surrounding::Transient, &mut c, "docker");
        assert!(public.iter().any(|v| v == "Docker"));
    }
    // A stale click cannot select a personal candidate after a mode switch.
    enter(&mut normal, Surrounding::Unknown, &mut c, "nihao");
    assert!(normal.choose(0, Surrounding::Transient, &mut c).commit.is_none());
    assert!(normal.is_empty());
}

#[test]
fn cancelled_or_undone_selections_are_not_learned() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    for key in [Key::Escape, Key::Backspace] {
        typed(&mut s, &mut c, "nihao");
        let i = s.candidates().iter().position(|x| x.text == "泥").unwrap();
        s.choose(i, Surrounding::Unknown, &mut c);
        s.key(key, Surrounding::Unknown, &mut c);
        assert!(c.memory.is_empty());
        s.reset();
    }
}

#[test]
fn forgetting_a_learned_name_keeps_explicit_words() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    c.latin.add_personal("Velmor");
    typed(&mut s, &mut c, "nihaox\nnihaox");
    assert!(c.latin.contains("nihaox"));
    s.key(Key::Forget, Surrounding::Unknown, &mut c);
    assert!(!c.latin.contains("nihaox"));
    assert!(c.latin.contains("Velmor"));
}

#[test]
fn forgetting_a_word_also_forgets_how_it_was_heard() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    for (heard, meant) in [("code box", "Kotovox"), ("cloud code", "Claude Code"), ("泥号", "你好")] {
        s.note_dictation(&format!("我们说{heard}的项目"));
        s.speech_hints(Surrounding::Known(&format!("我们说{meant}的项目")), &mut c);
    }
    assert_eq!(misheard(&c).len(), 3, "{:?}", misheard(&c));
    for (keys, left) in [("kotovox", 2), ("claude", 1), ("nihao", 0)] {
        typed(&mut s, &mut c, keys);
        s.key(Key::Forget, Surrounding::Unknown, &mut c);
        assert_eq!(misheard(&c).len(), left, "{:?}", misheard(&c));
        s.reset();
    }
}

#[test]
fn repairs_one_bad_syllable_between_complete_ones() {
    let mut c = converter(&[]);
    for keys in ["niaho", "nihhao", "nohao", "zhongugo", "nihaodee"] {
        let want = match keys {
            "zhongugo" => "中国",
            "nihaodee" => "你好的",
            _ => "你好",
        };
        assert_eq!(texts(&mut c, keys, "")[0], want, "{keys}");
    }
}

#[test]
fn optional_spacing_separates_scripts() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    s.style.spacing = true;
    assert_eq!(typed(&mut s, &mut c, "nideconfig "), "你的 config");
    assert_eq!(typed(&mut s, &mut c, "hao "), " 好");
}

#[test]
fn a_damaged_dictionary_is_an_error() {
    let dir = workdir();
    let path = dir.join("bad.kvd");
    for data in [&b""[..], b"KOTOVOX1", &[b'K'; 300], &[&b"KOTOVOX1"[..], &[0xff; 200]].concat()] {
        std::fs::write(&path, data).unwrap();
        assert!(Lexicon::open(&path).is_err());
    }
    let mut builder = Builder::default();
    builder.add("月", "yue", 10);
    builder.write(&path).unwrap();
    let good = std::fs::read(&path).unwrap();
    // Header counts, statistics, syllable, BFS child/word ranges and final character id.
    for offset in [8, 12, 16, 20, 24, 28, 32, 56, 80, 92, good.len() - 4] {
        let mut damaged = good.clone();
        damaged[offset..offset + 4].fill(0xff);
        std::fs::write(&path, damaged).unwrap();
        assert!(Lexicon::open(&path).is_err(), "offset {offset}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn shared_search_prefix_avoids_probes_and_resets_on_private_input() {
    let probes = Arc::new(AtomicUsize::new(0));
    let mut c = counting_converter(&[], probes.clone());
    let input = "nihaonihaonihaonihaonihaonihao";
    let expected = texts(&mut c, input, "");
    let cold = probes.swap(0, Ordering::Relaxed);
    assert_eq!(texts(&mut c, input, ""), expected);
    let hot = probes.swap(0, Ordering::Relaxed);
    assert!(hot > 0 && hot < cold, "{hot} warm, {cold} cold");
    Session::default().enter_private(&mut c);
    assert_eq!(texts(&mut c, input, ""), expected);
    assert_eq!(probes.load(Ordering::Relaxed), cold);
}

#[test]
fn replay_matches_a_fresh_search_after_edits_cancellation_and_word_changes() {
    let mut warm = converter(&["在现"]);
    let mut cold = converter(&["在现"]);
    let mut check = |keys: &str, context: &str, width: usize, change: bool| {
        if change {
            for c in [&mut warm, &mut cold] {
                c.memory.learn("nihao", "泥号", &[2, 5]);
                c.latin.add_personal("Nivora");
            }
        }
        let options = Options { width, ..Options::default() };
        cold.clear_context();
        let expected = cold.convert(keys, context, options, &|| false).unwrap();
        let actual = warm.convert(keys, context, options, &|| false).unwrap();
        assert_eq!(actual.boundaries, expected.boundaries, "{keys}");
        assert_eq!(actual.candidates, expected.candidates, "{keys}");
    };
    for keys in
        ["nihao", "nihaoxi", "nihaoxian", "nihaoxi'an", "nihaoxi", "nihaodeconfig", "nihaodeconfighao"]
    {
        check(keys, "", 8, false);
    }
    // These cuts fall inside both complete words and alternative syllables.
    // Delete down through the cut, then change the spelling on its far side.
    for sequence in ["nihaonihaoxianzhongguonihao", "nideconfignihaodeDockerhao", "xianzhongguohao"] {
        for n in (1..=sequence.len()).chain((1..sequence.len()).rev()) {
            check(&sequence[..n], "", 8, false);
        }
    }
    for (keys, context, width) in [
        ("xianhaonihaozhongguo", "", 8),
        ("xianhaonihaozhongguo", "在", 8),
        ("xianhaonihaozhongguo", "在", 1),
        ("zhongguohaonihao", "", 8),
        ("zhongguohaonixian", "", 8),
        ("nihaodeconfighao", "", 8),
    ] {
        check(keys, context, width, false);
    }
    check("nihaodeconfighao", "", 8, true);
    check("nihaodeconfighao", "", 2, false);
    check("nihaodeNivora", "", 2, false);
    check("xianhao", "在", 8, false);
    check("xianhao", "", 8, false);
    check("xianhaozhongguo", "", 8, false);
    let polls = std::cell::Cell::new(0);
    assert!(
        warm.convert("xianhaozhongguo", "", Options::default(), &|| {
            polls.set(polls.get() + 1);
            polls.get() == 5
        })
        .is_none()
    );
    cold.clear_context();
    assert_eq!(texts(&mut warm, "xianhaozhongguo", ""), texts(&mut cold, "xianhaozhongguo", ""));
}

#[test]
fn matching_sorted_readings_preserves_the_single_lookup_order() {
    let c = converter(&[]);
    let dict = &c.lexicon;
    let readings: Vec<_> = (0..dict.syllables().len() as u16).map(|id| (id, id as f32 / 2.0)).collect();
    let mut nodes = vec![0];
    while let Some(node) = nodes.pop() {
        let by_id: Vec<_> = readings
            .iter()
            .filter_map(|&(id, cost)| dict.child(node, id).map(|child| (child, cost)))
            .collect();
        assert_eq!(dict.follow(node, &readings).collect::<Vec<_>>(), by_id);
        nodes.extend(by_id.into_iter().map(|(child, _)| child));
    }
}

/// What was learned from corrections, as `heard > meant`.
fn misheard(c: &Converter) -> Vec<String> {
    let words = c.memory.misheard(99).into_iter();
    words.flat_map(|w| w.heard.into_iter().map(move |h| format!("{h} > {}", w.meant))).collect()
}

fn press(s: &mut Session, c: &mut Converter, key: Key, times: usize) {
    for _ in 0..times {
        assert!(!s.key(key, Surrounding::Unknown, c).handled);
    }
}

#[test]
fn speech_borrows_a_line_and_keeps_only_confirmed_names() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let hints = s.speech_hints(Surrounding::Known("OlderTool\n我们使用EmberDrop。"), &mut c);
    assert_eq!(hints.nearby, ["EmberDrop"]);
    assert_eq!(hints.before, "OlderTool。我们使用EmberDrop。");
    assert!(hints.learned.is_empty());
    assert_eq!(s.speech_hints(Surrounding::Known(""), &mut c), Default::default());
    typed(&mut s, &mut c, "HollowLeaf~");
    assert!(s.speech_hints(Surrounding::Unknown, &mut c).learned.is_empty());
    assert_eq!(typed(&mut s, &mut c, "EmberDrop\n"), "EmberDrop");
    s.forget_context();
    assert_eq!(s.speech_hints(Surrounding::Unknown, &mut c).learned, ["EmberDrop"]);
    typed(&mut s, &mut c, "emberdrop");
    s.key(Key::Forget, Surrounding::Unknown, &mut c);
    assert!(s.speech_hints(Surrounding::Known(""), &mut c).learned.is_empty());
}

#[test]
fn a_pasted_edit_learns_the_prefix_at_the_word_even_when_the_cursor_is_elsewhere() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    s.note_dictation("请打开 code box 然后试用。");
    s.cursor_moved();
    let field = Surrounding::Field { before: "请", after: "打开 Kotovox 然后试用。" };
    s.key(Key::Enter, field, &mut c);
    let mut s = Session::default();
    s.note_dictation("英文 Kotovox 在这里。");
    s.cursor_moved();
    s.key(Key::Enter, Surrounding::Known("英文 code box 在这里。"), &mut c);
    let hints = s.speech_hints(Surrounding::Unknown, &mut c);
    assert_eq!(hints.misheard.len(), 1);
    let (source, rank) = &hints.misheard[0].ranks[0];
    assert_eq!(source, "code box");
    let score = |ch: char| {
        let mut input = [0.; crate::context::WIDTH];
        input[ch as usize % crate::context::WIDTH] = 1.0;
        rank.score(&crate::context::Features::normalized(input).unwrap())
    };
    assert!(score('开') > 0.90 && score('文') < -0.90);
    assert_eq!(score('请'), 0.);
    assert!(s.speech_hints(Surrounding::Private, &mut c).misheard.is_empty());
}

#[test]
fn a_pasted_edit_is_whole_at_every_cursor_position() {
    let corrected = "请打开 Kotovox 这个项目。";
    for at in corrected.char_indices().map(|p| p.0).chain([corrected.len()]) {
        let (mut s, mut c) = (Session::default(), converter(&[]));
        s.note_dictation("请打开 code box 这个项目。");
        s.cursor_moved(); // no keys are available for a mouse selection and paste
        let (before, after) = corrected.split_at(at);
        let field = Surrounding::Field { before, after };
        assert!(!s.key(Key::Enter, field, &mut c).handled);
        assert_eq!(misheard(&c), ["code box > Kotovox"], "cursor at {at}");
        assert!(c.memory.get("koto").is_empty());
    }
}

#[test]
fn a_second_recording_checks_the_edit_without_sending_the_suffix() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    s.note_dictation("请打开 code box 这个项目。");
    let field = Surrounding::Field {
        before: "请打开 Koto", after: "vox 这个项目。之后用 CedarDesk\n下一行"
    };
    for _ in 0..2 {
        let hints = s.speech_hints(field, &mut c);
        // Review sees the complete edit. The context only gets complete tokens on the left.
        assert_eq!(hints.before, "请打开 ");
        assert!(hints.nearby.is_empty());
        assert_eq!(hints.learned, ["Kotovox"]);
        assert!(!hints.request().contains("CedarDesk"));
        assert_eq!(misheard(&c), ["code box > Kotovox"]);
        assert_eq!(c.memory.get("~code box")[0].count, 9);
    }
    s.key(Key::Enter, field, &mut c);
    assert!(!s.speech_hints(Surrounding::Unknown, &mut c).before.contains("CedarDesk"));
    assert_eq!(c.memory.get("~code box")[0].count, 9);
}

#[test]
fn switching_methods_keeps_edits_only_while_this_field_has_focus() {
    let original = "我们正在做 Proto vox。";
    let corrected = Surrounding::Field { before: "我们正在做 ", after: "Kotovox。" };
    for edit_first in [true, false] {
        let (mut s, mut c) = (Session::default(), converter(&[]));
        s.note_dictation(original);
        let view = if edit_first { corrected } else { Surrounding::Known(original) };
        assert!(s.suspend(view, &mut c));
        assert_eq!(c.memory.is_empty(), !edit_first);
        s.reset();
        s.key(Key::Enter, corrected, &mut c);
        assert_eq!(misheard(&c), ["proto vox > Kotovox"]);
        assert_eq!(c.memory.get("~proto vox")[0].count, 9);
    }
    for field in [Surrounding::Known(original), Surrounding::Private, Surrounding::Unknown] {
        let (mut s, mut c) = (Session::default(), converter(&[]));
        s.note_dictation(original);
        if s.suspend(field, &mut c) {
            s.forget_context();
        }
        s.key(Key::Enter, corrected, &mut c);
        assert!(c.memory.is_empty());
    }
}

#[test]
fn unrelated_lines_are_not_corrections() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    s.note_dictation("请打开 code box 这个项目。");
    let field = Surrounding::Field {
        before: "请打开 Kiro 这个项目。\n",
        after: "\n请打开 Kotovox 这个项目。",
    };
    s.key(Key::Enter, field, &mut c);
    assert!(c.memory.is_empty());
}

#[test]
fn a_correction_reports_the_matching_voice_turn_once() {
    use crate::dictation::Feedback;
    let (mut s, mut c) = (Session::default(), converter(&[]));
    s.note_voice_turn("请打开code box这个项目。", 47);
    s.note_voice_turn("现在试试。", 48);
    assert!(s.take_feedback().is_empty());
    let after = Surrounding::Known("请打开Kotovox这个项目。现在试试。");
    s.speech_hints(after, &mut c);
    let feedback = s.take_feedback();
    assert_eq!(
        feedback,
        [Feedback { turn: 47, heard: "code box".into(), meant: "Kotovox".into(), offset: None }]
    );
    let line = feedback[0].message().unwrap();
    assert_eq!(line, "correct\t47\tcode box\tKotovox\n");
    assert_eq!(Feedback::read(line.trim_end()).as_ref(), Some(&feedback[0]));
    for bad in ["correct\t0\told\tnew", "correct\t1\told\tnew\textra", "correct\t1\told\tnew\nstop"] {
        assert!(Feedback::read(bad).is_none());
    }
    s.key(Key::Enter, after, &mut c);
    assert!(s.take_feedback().is_empty());
}

#[test]
fn one_confirmed_replacement_identifies_the_correct_spoken_occurrence() {
    use crate::dictation::Feedback;
    let original = "打开code box再看code box的选项。";
    for at in [original.find("code box").unwrap(), original.rfind("code box").unwrap()] {
        let (mut s, mut c) = (Session::default(), converter(&[]));
        s.note_voice_turn(original, 47);
        let mut corrected = original.to_owned();
        corrected.replace_range(at..at + "code box".len(), "Kotovox");
        let before = format!("外面的前缀{}", &corrected[..at + "Kotovox".len()]);
        let after = format!("{}外面的后缀", &corrected[at + "Kotovox".len()..]);
        s.key(Key::Enter, Surrounding::Field { before: &before, after: &after }, &mut c);
        let feedback = s.take_feedback();
        assert_eq!(feedback.len(), 1);
        let line = feedback[0].message().unwrap();
        assert_eq!(line, format!("correct\t47\tcode box\tKotovox\tat={at}\n"));
        assert_eq!(Feedback::read(line.trim_end()).as_ref(), Some(&feedback[0]));
    }
    for suffix in ["at=", "at=-1", "at=8191", "at=1234567890123456789012", "at=1\textra"] {
        assert!(Feedback::read(&format!("correct\t47\tcode box\tKotovox\t{suffix}")).is_none());
    }
}

#[test]
fn repeated_sounds_need_one_complete_unambiguous_submission() {
    let original = "打开code box再看code box的选项。";
    let edited = "打开Kotovox再看code box的选项。";
    for written in [
        "打开Kotovox再看code box的选项",
        "打开Kotovox再看Kotovox的选项。",
        "打开Kotovox再看code box的新选项。",
        &edited.repeat(2),
        &format!("{original}{edited}"),
    ] {
        let (mut s, mut c) = (Session::default(), converter(&[]));
        s.note_voice_turn(original, 47);
        s.key(Key::Enter, Surrounding::Known(written), &mut c);
        assert!(s.take_feedback().is_empty());
    }
    let (mut s, mut c) = (Session::default(), converter(&[]));
    s.note_voice_turn(original, 47);
    s.note_voice_turn("继续。", 48);
    s.key(Key::Enter, Surrounding::Known(&format!("{edited}继续。")), &mut c);
    assert!(s.take_feedback().is_empty());
}

#[test]
fn learning_requires_an_eligible_edit_in_the_original_field() {
    for (turn, leave, private) in [(0, false, false), (1, true, false), (2, false, true)] {
        let (mut s, mut c) = (Session::default(), converter(&[]));
        s.note_voice_turn("请打开code box这个项目。", turn);
        if leave {
            s.forget_context();
        }
        if private {
            s.speech_hints(Surrounding::Private, &mut c);
        }
        s.key(Key::Enter, Surrounding::Known("请打开Kotovox这个项目。"), &mut c);
        assert!(s.take_feedback().is_empty());
    }
    let (mut s, mut c) = (Session::default(), converter(&[]));
    s.note_voice_turn("请打开code box这个项目。", 88);
    s.key(Key::Enter, Surrounding::Known("请打开code box这个项目。"), &mut c);
    assert!(s.take_feedback().is_empty());

    // Spacing and case still teach the spelling without enrolling a pronunciation.
    s.note_voice_turn("请打开river leaf项目", 89);
    s.key(Key::Enter, Surrounding::Known("请打开RiverLeaf项目"), &mut c);
    assert!(s.take_feedback().is_empty());
}

#[test]
fn a_replaced_ending_can_be_reviewed_without_teaching_a_global_substitution() {
    let mut c = with_entries(&[], Arc::default(), |b| {
        for (w, p) in [("时", "shi"), ("是", "shi"), ("候", "hou"), ("吗", "ma")] {
            b.add(w, p, 2_000_000);
        }
    });
    let original = "下班以后走的时候。";
    for terminal in [true, false] {
        let mut s = Session::default();
        s.note_recording(original, 11, 11, Surrounding::Unknown);
        let field = if terminal {
            press(&mut s, &mut c, Key::Backspace, 4);
            s.note_commit("是吗");
            Surrounding::Unknown
        } else {
            s.cursor_moved();
            Surrounding::Field { before: "下班以后走是", after: "吗" }
        };
        assert!(s.take_reviews().is_empty());
        s.key(Key::Enter, field, &mut c);
        let reviews = s.take_reviews();
        assert_eq!(reviews.len(), 1);
        let r = &reviews[0];
        assert!(r.submitted);
        assert_eq!(r.turn, 11);
        assert_eq!(r.edits[0].original, "的时候");
        assert_eq!(r.edits[0].replacement, "是吗");
        assert_eq!(r.apply(original).unwrap(), "下班以后走是吗。");
        assert!(s.take_feedback().is_empty());
        assert!(c.memory.is_empty());
        s.key(Key::Enter, field, &mut c);
        assert!(s.take_reviews().is_empty());
    }
}

#[test]
fn replay_edits_belong_to_their_own_recording_and_exclude_other_text() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let first = "启动code box。";
    let second = "再试一次rain dock项目。";
    let field = |before| Surrounding::Field { before, after: "编辑区外" };
    s.note_recording(first, 0, 21, field("前面的字"));
    s.note_recording(second, 0, 22, field("前面的字启动code box。"));
    s.key(Key::Enter, field("前面的字启动Kotovox。再试一次RainDart项目。"), &mut c);
    let edits = s.take_reviews();
    assert_eq!(edits.len(), 2);
    assert_eq!((edits[0].turn, edits[1].turn), (21, 22));
    assert_eq!(edits[0].apply(first).unwrap(), "启动Kotovox。");
    assert_eq!(edits[1].apply(second).unwrap(), "再试一次RainDart项目。");
    assert!(edits[0].apply(second).is_none());
    for e in edits {
        let line = e.message().unwrap();
        assert!(!line.contains(['前', '外', '试']));
        assert_eq!(crate::review::Review::read(line.trim_end()), Some(e));
    }
    assert!(s.take_feedback().is_empty());
}

#[test]
fn a_single_clip_can_have_two_edits_but_an_edit_cannot_bridge_two_clips() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let original = "试试code box和rain dock";
    let written = "试试Kotovox和RainDart";
    s.note_recording(original, 0, 1, Surrounding::Unknown);
    s.key(Key::Enter, Surrounding::Known(written), &mut c);
    let reviews = s.take_reviews();
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0].edits.len(), 2);
    assert_eq!(reviews[0].apply(original).as_deref(), Some(written));

    let mut s = Session::default();
    s.note_recording("打开code", 0, 2, Surrounding::Unknown);
    s.note_recording(" box项目", 0, 3, Surrounding::Known("打开code"));
    s.key(Key::Enter, Surrounding::Known("打开Kotovox项目"), &mut c);
    assert!(s.take_reviews().is_empty());
}

#[test]
fn skip_incomplete_or_extended_phrases_and_require_matching_measurements() {
    let c = converter(&[]);
    let edits = |a, b| crate::revision::replacements(a, b, &c.lexicon);
    for (a, b) in [
        ("请打开Kotovox", "请打开Kotovo"),
        ("请打开Kotovox", "请打开otovox"),
        ("打开code box", "打开Kotovox ok"),
        ("打开code box", "打开Kotovox了"),
        ("日期是周四", "日期是周五"),
        ("单位是一百九十二K个字", "单位是96kHz"),
        ("单位是一百九十二K个字", "单位是192MHz"),
    ] {
        assert!(edits(a, b).is_empty(), "{b}");
    }
    for old in ["一百九十二K个字", "192K个字"] {
        let changed = edits(old, "192kHz");
        assert_eq!(changed.len(), 1, "{old}");
        assert_eq!(changed[0].original, old);
        assert_eq!(changed[0].replacement, "192kHz");
    }
}

#[test]
fn rechecking_against_the_original_handles_undo_and_layout_changes() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let original = "打开code box";
    let revised = Surrounding::Known("打开Kotovox");
    s.note_recording(original, 61, 61, Surrounding::Unknown);
    assert!(s.suspend(revised, &mut c));
    assert!(s.take_reviews().is_empty());
    s.speech_hints(revised, &mut c);
    let drafts = s.take_reviews();
    assert_eq!(drafts.len(), 1);
    assert!(!drafts[0].submitted);
    s.note_recording("看看", 62, 62, revised);
    s.key(Key::Enter, Surrounding::Known("打开code box看看"), &mut c);
    let undo = s.take_reviews();
    assert_eq!(undo, [crate::review::Review { turn: 61, submitted: true, edits: vec![] }]);
}

#[test]
fn samples_require_consent_intact_boundaries_and_a_live_field() {
    let mut c = converter(&[]);
    for case in 0..9 {
        let mut s = Session::default();
        let id = if case == 0 { 0 } else { 77 };
        s.note_recording("打开code box", 77, id, Surrounding::Known("保留"));
        let mut line = Surrounding::Known("保留打开Kotovox");
        match case {
            0 => {}
            1 => s.forget_context(),
            2 => s.enter_private(&mut c),
            3 => line = Surrounding::Private,
            4 => line = Surrounding::Known("别处打开Kotovox"),
            5 => line = Surrounding::Known("保留打开code box和新内容"),
            6 => line = Surrounding::Known("保留打开"),
            7 => line = Surrounding::Known("保留打开/tmp/Kotovox"),
            _ => line = Surrounding::Known("保留打开Kotovox@example.org"),
        }
        s.key(Key::Enter, line, &mut c);
        assert!(s.take_reviews().is_empty(), "case {case}");
    }
}

#[test]
fn losing_a_terminal_edit_cannot_teach_an_unrelated_spelling_or_pronunciation() {
    for sample in [0, 11] {
        for extra_backspace in [false, true] {
            let (mut s, mut c) = (Session::default(), converter(&[]));
            s.note_recording("code box", 11, sample, Surrounding::Unknown);
            if extra_backspace {
                press(&mut s, &mut c, Key::Backspace, 9);
            } else {
                s.cursor_moved();
            }
            s.note_commit("Kotovox");
            s.key(Key::Enter, Surrounding::Unknown, &mut c);
            assert!(s.take_reviews().is_empty());
            assert!(s.take_feedback().is_empty());
            assert!(c.memory.is_empty());

            // A fresh recording can be edited and reviewed normally.
            s.note_recording("code box", 12, if sample == 0 { 0 } else { 12 }, Surrounding::Unknown);
            press(&mut s, &mut c, Key::Backspace, 8);
            s.note_commit("Kotovox");
            s.key(Key::Enter, Surrounding::Unknown, &mut c);
            assert_eq!(misheard(&c), ["code box > Kotovox"]);
            let reviews = s.take_reviews();
            assert_eq!(reviews.len(), usize::from(sample != 0));
            assert_eq!(s.take_feedback()[0].turn, 12);
        }
    }
}

#[test]
fn a_corrected_dictation_teaches_typing_and_speech() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    s.note_dictation("请打开code box这个项目。");
    assert!(c.memory.is_empty());
    let after = Surrounding::Known("请打开Kotovox这个项目。");
    let hints = s.speech_hints(after, &mut c);
    assert_eq!(hints.learned, ["Kotovox"]);
    assert_eq!(texts(&mut c, "kotovox", "")[0], "Kotovox");
    assert_eq!(misheard(&c), ["code box > Kotovox"]);
    // One correction counts once, however often the text is looked at.
    assert_eq!(s.speech_hints(after, &mut c).learned, ["Kotovox"]);
    assert_eq!((c.memory.len(), c.memory.get("kotovox")[0].count), (2, 1));
    s.note_dictation("更新艾瑞这个项目。");
    s.cursor_moved();
    let key = s.key(Key::Enter, Surrounding::Known("更新Iris这个项目。"), &mut c);
    assert!(!key.handled);
    assert_eq!(c.memory.speech_names(), ["Iris", "Kotovox"]);
}

#[test]
fn corrections_in_a_terminal_are_followed_key_by_key() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    typed(&mut s, &mut c, "ni ");
    s.note_dictation("打开code box项目。");
    press(&mut s, &mut c, Key::Left, 3);
    press(&mut s, &mut c, Key::Backspace, 8);
    assert_eq!(typed(&mut s, &mut c, "kotovox\n"), "kotovox");
    assert_eq!(s.recent_for_tests(), "你打开kotovox");
    assert!(misheard(&c).is_empty());
    // The cursor does not have to go back to the end first.
    press(&mut s, &mut c, Key::Enter, 1);
    assert_eq!(misheard(&c), ["code box > kotovox"]);
    s.note_dictation("让cloud code看看");
    press(&mut s, &mut c, Key::Backspace, 2);
    press(&mut s, &mut c, Key::Edit(Stroke::EraseWord), 1);
    assert_eq!(s.recent_for_tests(), "让cloud ");
    press(&mut s, &mut c, Key::Backspace, 6);
    typed(&mut s, &mut c, "Claude\n Code\n");
    press(&mut s, &mut c, Key::Edit(Stroke::Home), 1);
    press(&mut s, &mut c, Key::Edit(Stroke::End), 1);
    assert_eq!(s.recent_for_tests(), "让Claude Code");
    press(&mut s, &mut c, Key::Enter, 1);
    assert_eq!(misheard(&c), ["cloud code > Claude Code", "code box > kotovox"]);
    // Saying the rest again is a correction, too.
    s.note_dictation("用米诺斯看看");
    press(&mut s, &mut c, Key::Backspace, 5);
    s.note_dictation("Minos看看");
    press(&mut s, &mut c, Key::Escape, 1);
    assert_eq!(s.recent_for_tests(), "");
    s.note_dictation("用River Fall打开");
    press(&mut s, &mut c, Key::Edit(Stroke::EraseToStart), 1);
    s.note_dictation("用RiverFall打开");
    press(&mut s, &mut c, Key::Enter, 1);
    assert_eq!(c.memory.speech_names(), ["RiverFall", "Code", "Claude", "kotovox"]);
}

#[test]
fn an_application_that_never_reports_its_text_is_treated_like_a_terminal() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let silent = Surrounding::Known("");
    s.note_dictation("打开code box");
    (0..8).for_each(|_| drop(s.key(Key::Backspace, silent, &mut c)));
    "kotovox".chars().for_each(|k| drop(s.key(Key::Char(k), silent, &mut c)));
    s.key(Key::Enter, silent, &mut c);
    let hints = s.speech_hints(silent, &mut c);
    assert_eq!(hints.before, "打开kotovox");
    assert_eq!(misheard(&c), ["code box > kotovox"]);
    // Once it has reported something, an empty field is an empty field.
    s.key(Key::Left, Surrounding::Known("打"), &mut c);
    assert_eq!(s.speech_hints(silent, &mut c).before, "");
}

#[test]
fn what_was_sent_before_is_context_for_speech_only_in_the_same_field() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let before = |s: &mut Session, c: &mut Converter| s.speech_hints(Surrounding::Unknown, c).before;
    s.note_dictation("线程有问题");
    press(&mut s, &mut c, Key::Enter, 1);
    assert_eq!(before(&mut s, &mut c), "线程有问题。");
    s.note_dictation("再看");
    assert_eq!(before(&mut s, &mut c), "线程有问题。再看");
    s.cursor_moved();
    assert_eq!(before(&mut s, &mut c), "线程有问题。");
    s.note_dictation("好");
    press(&mut s, &mut c, Key::Enter, 1);
    assert_eq!(before(&mut s, &mut c), "线程有问题。好。");
    s.forget_context();
    assert_eq!(before(&mut s, &mut c), "");
    s.note_dictation("再说");
    press(&mut s, &mut c, Key::Enter, 1);
    s.speech_hints(Surrounding::Private, &mut c);
    assert_eq!(before(&mut s, &mut c), "");
    s.note_dictation(&"长".repeat(500));
    assert_eq!(before(&mut s, &mut c).chars().count(), crate::dictation::BEFORE);
}

#[test]
fn dictation_cannot_reinforce_its_own_mistakes() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    s.note_dictation("测试FakeBridge。");
    let names = |h: crate::dictation::Hints| (h.nearby, h.learned, h.misheard.len());
    assert_eq!(names(s.speech_hints(Surrounding::Unknown, &mut c)), Default::default());
    let before = Surrounding::Known("先用SkyDock。测试FakeBridge。再试MintForge");
    for _ in 0..2 {
        let h = s.speech_hints(before, &mut c);
        assert_eq!(h.nearby, ["MintForge", "SkyDock"]);
        assert!(h.learned.is_empty());
    }
    let h = s.speech_hints(Surrounding::Known("先用SkyDock。测试LakeBridge。"), &mut c);
    assert_eq!((h.nearby, h.learned), (vec!["SkyDock".into()], vec!["LakeBridge".into()]));
}

#[test]
fn a_stale_snapshot_after_an_untracked_edit_cannot_unteach_a_spelling() {
    for more in [false, true] {
        let (mut s, mut c) = (Session::default(), converter(&[]));
        c.memory.mishear("cloud", "Claude", false);
        c.memory.mishear("cloud", "Claude", false);
        s.note_dictation("请打开 cloud。");
        s.cursor_moved(); // A paste, with the old surrounding text still in the client.
        let mut text = String::from("请打开 cloud。");
        if more {
            s.speech_hints(Surrounding::Known(&text), &mut c);
            s.note_dictation("继续。");
            text.push_str("继续。");
        }
        s.key(Key::Enter, Surrounding::Known(&text), &mut c);
        assert_eq!(misheard(&c), ["cloud > Claude"]);

        // An ordinary, unchanged submission on the next line still counts.
        s.note_dictation("用cloud部署");
        s.key(Key::Enter, Surrounding::Known("用cloud部署"), &mut c);
        assert!(misheard(&c).is_empty());
    }
}

#[test]
fn a_new_turn_in_a_terminal_does_not_recover_a_lost_edit() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    s.note_voice_turn("请打开 code box。", 1);
    s.cursor_moved();
    s.note_voice_turn("请打开 Kotovox。", 2);
    s.key(Key::Enter, Surrounding::Unknown, &mut c);
    assert!(c.memory.is_empty());
    assert!(s.take_feedback().is_empty());
}

#[test]
fn a_word_that_is_sent_as_it_was_heard_is_no_mistake() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    c.memory.mishear("cloud", "Claude", false);
    c.memory.mishear("cloud", "Claude", false);
    assert_eq!(misheard(&c), ["cloud > Claude"]);
    // A new dictation says nothing yet, because this one can still be corrected.
    s.note_dictation("用cloud部署");
    s.speech_hints(Surrounding::Unknown, &mut c);
    assert_eq!(misheard(&c), ["cloud > Claude"]);
    press(&mut s, &mut c, Key::Enter, 1);
    assert!(misheard(&c).is_empty());
}

#[test]
fn private_or_new_fields_cannot_learn_from_an_earlier_dictation() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let edited = Surrounding::Known("打开AxonKey这个项目");
    s.note_dictation("打开ax on key这个项目");
    s.forget_context();
    assert!(s.speech_hints(edited, &mut c).learned.is_empty());
    s.note_dictation("打开ax on key这个项目");
    assert_eq!(s.speech_hints(Surrounding::Private, &mut c), Default::default());
    assert!(s.recent_for_tests().is_empty());
    assert!(s.speech_hints(edited, &mut c).learned.is_empty());
    assert!(c.memory.is_empty());
    typed(&mut s, &mut c, "TideRunner\n");
    assert_eq!(s.speech_hints(Surrounding::Private, &mut c), Default::default());
}

#[test]
fn a_mixed_commit_keeps_exactly_typed_names_but_not_autocompletions() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let before = Surrounding::Known("用QuenVox");
    for k in "yongQuenVoxhao".chars() {
        s.key(Key::Char(k), before, &mut c);
    }
    assert!(c.memory.is_empty());
    assert_eq!(s.key(Key::Space, before, &mut c).commit.as_deref(), Some("用QuenVox好"));
    assert_eq!(c.memory.speech_names(), ["QuenVox"]);
    assert_eq!(typed(&mut s, &mut c, "yongjavasc "), "用JavaScript");
    assert_eq!(c.memory.speech_names(), ["QuenVox"]);
}

#[test]
fn repeated_technical_spellings_count_once_per_commit() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    assert_eq!(typed(&mut s, &mut c, "Docker\n"), "Docker");
    assert_eq!(typed(&mut s, &mut c, "Docker "), "Docker");
    assert_eq!(typed(&mut s, &mut c, "yongDockerhao "), "用Docker好");
    assert_eq!(c.memory.get("docker")[0].count, 3);
    assert_eq!(typed(&mut s, &mut c, "yongjavasc "), "用JavaScript");
    assert_eq!(c.memory.speech_names(), ["Docker"]);
}

#[test]
fn only_a_unique_homophone_can_complete_the_next_word() {
    let c = with_entries(&[], Arc::default(), |b| {
        for (word, syllable) in [
            ("达", "da"),
            ("大", "da"),
            ("答", "da"),
            ("模", "mo"),
            ("型", "xing"),
            ("数", "shu"),
            ("据", "ju"),
        ] {
            b.add(word, syllable, 100);
        }
        b.add("大模型", "da mo xing", 100);
        b.add("大数据", "da shu ju", 100);
        b.add("答数据", "da shu ju", 100);
    });
    assert_eq!(c.lexicon.homophone_head("达模型"), Some('大'));
    for preserve in ["大模型", "达数据", "达模", "达模形", "abc", "达模型吗"] {
        assert_eq!(c.lexicon.homophone_head(preserve), None);
    }
}

#[test]
fn a_word_learned_at_a_boundary_survives_a_change_of_field() {
    let mut c = with_entries(&[], Arc::default(), |b| {
        for (word, pinyin) in [("公", "gong"), ("司", "si"), ("基", "ji"), ("机", "ji"), ("房", "fang")]
        {
            b.add(word, pinyin, 100);
        }
        b.add("公司", "gong si", 900_000);
        b.add("司机", "si ji", 90_000);
        b.add("机房", "ji fang", 5_000);
    });
    let mut s = Session::default();
    s.note_dictation("去公司基房");
    s.key(Key::Enter, Surrounding::Known("去公司机房"), &mut c);
    let same = s.speech_hints(Surrounding::Known(""), &mut c);
    assert_eq!(same.topic, ["机房"]);
    s.forget_context();
    let next = s.speech_hints(Surrounding::Known(""), &mut c);
    assert!(next.topic.is_empty());
    assert_eq!(next.misheard.len(), 1);
    assert_eq!(next.misheard[0].heard, ["基房"]);
    assert_eq!(next.misheard[0].meant, "机房");
    assert!(s.speech_hints(Surrounding::Private, &mut c).misheard.is_empty());
}

#[test]
fn a_short_name_can_be_confirmed_by_one_edit_or_repeated_in_a_field() {
    let mut c = with_entries(&[], Arc::default(), |b| {
        b.add_latin("Qwen", 1);
        b.add_latin("Llan", 1);
        for (word, pinyin) in [
            ("千", "qian"),
            ("万", "wan"),
            ("问", "wen"),
            ("天", "tian"),
            ("灵", "ling"),
            ("蓝", "lan"),
            ("澜", "lan"),
        ] {
            b.add(word, pinyin, 9_000_000);
        }
        b.add("通义千问", "tong yi qian wen", 100);
        b.add("千万", "qian wan", 200_000);
        b.add("天问", "tian wen", 6_000);
        b.add("星河灵蓝", "xing he ling lan", 100);
        b.add("灵澜", "ling lan", 5_000);
        // A standalone entry already has a chance in the normal beam.
        b.add("星河灵澜", "xing he ling lan", 100);
        b.add("青山流蓝", "qing shan liu lan", 100);
        b.add("流蓝", "liu lan", 100);
        // Ordinary Latin words are not product names.
        b.add_latin("Mlan", 0);
        b.add("星河明蓝", "xing he ming lan", 100);
    });
    assert_eq!(c.lexicon.short_names(), &[("千问".into(), "Qwen".into()), ("灵蓝".into(), "Llan".into())]);
    for (old, new) in [("千万", "千问"), ("天问", "千问"), ("灵澜", "灵蓝")] {
        let mut s = Session::default();
        c.memory = Memory::default();
        s.note_dictation(&format!("正在使用{old}模型。"));
        s.key(Key::Enter, Surrounding::Known(&format!("正在使用{new}模型。")), &mut c);
        let hints = s.speech_hints(Surrounding::Known(""), &mut c);
        assert_eq!(hints.topic.first().map(String::as_str), Some(new));
        assert!(!hints.topic.iter().any(|s| s == old));
        assert!(hints.misheard.iter().any(|m| m.meant == new && m.heard.iter().any(|s| s == old)));
    }
    c.memory = Memory::default();
    let mut s = Session::default();
    for text in ["我想用千问", "还是千问吗"] {
        s.note_dictation(text);
        s.key(Key::Enter, Surrounding::Known(text), &mut c);
    }
    assert!(s.speech_hints(Surrounding::Known(""), &mut c).topic.contains(&"千问".into()));
    assert!(c.memory.is_empty());
    assert!(Session::default().speech_hints(Surrounding::Known(""), &mut c).topic.is_empty());
}

#[test]
fn topic_vocabulary_needs_distinct_turns_and_stays_in_the_field() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let speak = |s: &mut Session, c: &mut Converter, text: &str| {
        s.note_dictation(text);
        s.key(Key::Enter, Surrounding::Known(text), c);
        s.speech_hints(Surrounding::Known(""), c).topic
    };
    let text = "请用 River Loom 和 PineForge，西安。";
    assert!(speak(&mut s, &mut c, &text.repeat(3)).is_empty());
    assert!(s.speech_hints(Surrounding::Known(""), &mut c).topic.is_empty());
    let topics = speak(&mut s, &mut c, "再看看 river loom，PineForge 以及西安。");
    for term in ["river loom", "PineForge", "西安"] {
        assert!(topics.iter().any(|s| s == term), "{topics:?}");
    }
    assert!(c.memory.is_empty());
    assert!(Session::default().speech_hints(Surrounding::Unknown, &mut c).topic.is_empty());
    for _ in 0..4 {
        speak(&mut s, &mut c, "另一个话题。");
    }
    assert!(s.speech_hints(Surrounding::Known(""), &mut c).topic.is_empty());
    speak(&mut s, &mut c, text);
    assert!(!s.speech_hints(Surrounding::Known(""), &mut c).topic.is_empty());
    s.forget_context();
    assert!(s.speech_hints(Surrounding::Known(""), &mut c).topic.is_empty());
    speak(&mut s, &mut c, text);
    speak(&mut s, &mut c, text);
    s.enter_private(&mut c);
    assert_eq!(s.speech_hints(Surrounding::Unknown, &mut c), Default::default());
}

#[test]
fn temporary_initials_require_two_complete_uppercase_mentions() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let mut speak = |text: &str| {
        s.note_dictation(text);
        s.key(Key::Enter, Surrounding::Known(text), &mut c);
        s.speech_hints(Surrounding::Known(""), &mut c)
    };
    assert!(speak("说到 QX，QX。还有 at、Ok 和 /tmp/MR。").topic.is_empty());
    let hints = speak("再提 QX，还有 at、Ok 和 /tmp/MR。");
    assert!(hints.topic.iter().any(|t| t == "QX"));
    assert!(!hints.topic.iter().any(|t| matches!(t.as_str(), "at" | "Ok" | "MR")));
    let mut received = crate::dictation::Hints::default();
    for line in hints.request().lines() {
        received.read(line);
    }
    assert_eq!(received.topic, hints.topic);
    assert_eq!(received.strengths, hints.strengths);
    assert!(c.memory.is_empty());
}

#[test]
fn capitalized_names_in_a_sentence_need_whole_words_in_each_turn() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let mut speak = |text: &str| {
        s.note_dictation(text);
        s.key(Key::Enter, Surrounding::Known(text), &mut c);
        s.speech_hints(Surrounding::Known(""), &mut c).topic
    };
    assert!(speak("Build QX and MapleBay with QX in /tmp/ZX at tool.BK using some_AP and Ah.").is_empty());
    let hints = speak("今天 try MapleBay and QX in /tmp/ZX at tool.BK using some_AP and Ah.");
    assert_eq!(hints, ["MapleBay", "QX"]);
    assert!(c.memory.is_empty());
}

#[test]
fn topic_history_is_bounded_and_cannot_recover_expired_votes() {
    use crate::topic::{LIMIT, TURNS, Topic};
    use std::time::{Duration, Instant};

    let c = converter(&[]);
    let ttl = Duration::from_secs(600);
    let mut history = Topic::default();
    let now = Instant::now();
    let read = |history: &mut Topic| history.hints(ttl, &c.lexicon, &c.latin).0;
    let sample = "再看 DewDrop，/team/MapleKit，Slug_Name，hello@host.com，two or three。";
    history.observe(now - ttl, sample);
    history.observe(now, sample);
    assert!(read(&mut history).is_empty());
    for _ in 0..TURNS - 2 {
        history.observe(now, "别的事。");
    }
    history.observe(now, sample);
    assert_eq!(read(&mut history), ["DewDrop"]);
    history.observe(now, "接着说。");
    assert!(read(&mut history).is_empty());
    let list: String = ('a'..='z').map(|c| format!("Orbit{c}，")).collect();
    history.observe(now, &list);
    history.observe(now, &list);
    assert_eq!(read(&mut history).len(), LIMIT);
}

#[test]
fn a_confirmed_edit_precedes_topic_votes_and_retires_the_wrong_phrase() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let input = "请打开 code box 这个项目。";
    for _ in 0..2 {
        s.note_dictation(input);
        s.key(Key::Enter, Surrounding::Known(input), &mut c);
    }
    assert!(s.speech_hints(Surrounding::Known(""), &mut c).topic.contains(&"code box".into()));
    s.note_dictation(input);
    s.key(Key::Enter, Surrounding::Known("请打开 Kotovox 这个项目。"), &mut c);
    let hints = s.speech_hints(Surrounding::Known(""), &mut c);
    assert_eq!(hints.topic.first().map(String::as_str), Some("Kotovox"));
    assert!(!hints.topic.contains(&"code box".into()));
    assert_eq!(misheard(&c), ["code box > Kotovox"]);
}

#[test]
fn capitalizing_a_name_keeps_unchanged_neighbours_out_of_personal_memory() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    s.note_voice_turn("打开javascript config看看。", 1);
    s.key(Key::Enter, Surrounding::Known("打开JavaScript config看看。"), &mut c);
    assert_eq!(c.memory.speech_names(), ["JavaScript"]);
    assert_eq!(misheard(&c), ["javascript > JavaScript"]);
    assert!(c.memory.get("config").is_empty());
    assert!(s.take_feedback().is_empty());
    s.note_voice_turn("打开JavaScript config看看。", 2);
    s.key(Key::Enter, Surrounding::Known("打开javascript config看看。"), &mut c);
    assert_eq!(c.memory.speech_names(), ["javascript"]);
    assert_eq!(misheard(&c), ["javascript > javascript"]);
    assert!(s.take_feedback().is_empty());
}

#[test]
fn a_sentence_capital_is_not_a_new_personal_phrase() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    for turn in 1..4 {
        s.note_voice_turn("例句是women work。", turn);
        s.key(Key::Enter, Surrounding::Known("例句是Women work。"), &mut c);
    }
    assert!(c.memory.speech_names().is_empty());
    assert!(c.memory.misheard(8).is_empty());
    assert!(s.take_feedback().is_empty());
}

#[test]
fn accepting_the_caps_you_taught_does_not_vote_against_them() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let heard = "这个项目叫livemap。";
    let written = "这个项目叫LiveMap。";
    s.note_voice_turn(heard, 1);
    s.key(Key::Enter, Surrounding::Known(written), &mut c);
    assert_eq!(misheard(&c), ["livemap > LiveMap"]);
    for turn in 2..6 {
        s.note_voice_turn(written, turn);
        s.key(Key::Enter, Surrounding::Known(written), &mut c);
    }
    assert_eq!(misheard(&c), ["livemap > LiveMap"]);
    s.note_voice_turn(heard, 6);
    s.key(Key::Enter, Surrounding::Known(written), &mut c);
    assert!(c.memory.misheard(1)[0].ranks.iter().all(|(_, r)| !r.contested()));
    s.note_voice_turn(written, 7);
    s.key(Key::Enter, Surrounding::Known("这个项目叫LIVEMAP。"), &mut c);
    assert_eq!(misheard(&c), ["livemap > LIVEMAP"]);
    assert_eq!(c.memory.speech_names(), ["LIVEMAP"]);
    s.note_voice_turn("这个项目叫LIVEMAP。", 8);
    s.key(Key::Enter, Surrounding::Known(written), &mut c);
    assert_eq!(misheard(&c), ["livemap > LiveMap"]);
    assert_eq!(c.memory.speech_names(), ["LiveMap"]);
    assert!(s.take_feedback().is_empty());
}

#[test]
fn standalone_reverse_edit_changes_the_topic_without_flipping_the_global_pair() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    for (heard, written) in [("code box", "Kotovox"), ("Kotovox", "code box")] {
        s.note_dictation(heard);
        s.key(Key::Enter, Surrounding::Known(written), &mut c);
        let next = s.speech_hints(Surrounding::Known(""), &mut c);
        assert_eq!(next.topic, [written]);
        assert_eq!(next.strengths, [12]);
        assert_eq!(misheard(&c), ["code box > Kotovox"]);
    }
    let words = c.memory.misheard(1);
    assert!(words[0].ranks[0].1.contested());
    assert!(!c.memory.confirmed("code box", "Kotovox"));
}

fn short_words() -> Converter {
    with_entries(&[], Arc::default(), |b| {
        for (text, reading) in [
            ("商", "shang"),
            ("常", "chang"),
            ("厂", "chang"),
            ("长", "zhang"),
            ("场", "chang"),
            ("他", "ta"),
            ("她", "ta"),
            ("今", "jin"),
            ("明", "ming"),
            ("六", "liu"),
            ("日", "ri"),
        ] {
            b.add(text, reading, 9_000_000);
        }
        for (text, reading) in [
            ("商用", "shang yong"),
            ("厂商", "chang shang"),
            ("场用", "chang yong"),
            ("他的", "ta de"),
            ("周六", "zhou liu"),
            ("明用", "ming yong"),
        ] {
            b.add(text, reading, 300);
        }
        for (text, reading) in [
            ("常用", "chang yong"),
            ("厂长", "chang zhang"),
            ("她的", "ta de"),
            ("今天", "jin tian"),
            ("明天", "ming tian"),
            ("周日", "zhou ri"),
        ] {
            b.add(text, reading, 900_000);
        }
    })
}

#[test]
fn only_an_explicit_whole_word_submission_can_teach_a_common_character() {
    let mut c = short_words();
    for (old, now, expected) in [
        ("商用。", "常用", true),
        ("厂商", "厂长？", true),
        ("商用", "常用", true),
        ("商用", "商用", false),
        ("场用", "常用", false),
        ("他的", "她的", false),
        ("今天", "明天", false),
        ("周六", "周日", false),
        ("明用", "常用", false),
        ("常用", "商用", false),
        ("商用。", "常用！别的", false),
        ("请商用。", "请常用。", false),
        ("商，用。", "常用。", false),
        ("商用。", "常用2", false),
        ("商用？", "常用……", false),
    ] {
        let mut s = Session::default();
        s.note_voice_turn(old, 1);
        assert!(s.speech_hints(Surrounding::Known(now), &mut c).whole.is_none());
        s.key(Key::Enter, Surrounding::Known(now), &mut c);
        let h = s.speech_hints(Surrounding::Known(""), &mut c);
        assert_eq!(h.whole.is_some(), expected, "{old} {now}");
        assert!(h.misheard.is_empty() && s.take_feedback().is_empty());
    }
    assert_eq!(c.memory.len(), 0);
    let mut s = Session::default();
    s.note_dictation("商");
    s.note_dictation("用");
    s.key(Key::Enter, Surrounding::Known("常用"), &mut c);
    assert!(s.speech_hints(Surrounding::Known(""), &mut c).whole.is_none());
}

#[test]
fn correcting_a_repeated_word_retires_its_old_topic_votes() {
    let mut c = short_words();
    let mut s = Session::default();
    for sent in ["商用。", "商用。"] {
        s.note_dictation("商用。");
        s.key(Key::Enter, Surrounding::Known(sent), &mut c);
    }
    let voted = |s: &mut Session, c: &mut Converter| {
        s.speech_hints(Surrounding::Known(""), c).topic.iter().any(|t| t == "商用")
    };
    assert!(voted(&mut s, &mut c));
    s.note_dictation("商用。");
    s.key(Key::Enter, Surrounding::Known("常用。"), &mut c);
    assert!(!voted(&mut s, &mut c));
    for expected in [false, true] {
        s.key(Key::Enter, Surrounding::Known("商用。"), &mut c);
        assert_eq!(voted(&mut s, &mut c), expected);
    }
}

#[test]
fn a_literal_word_a_new_field_or_expiry_ends_the_preference() {
    let mut c = short_words();
    let teach = |c: &mut Converter| {
        let mut s = Session::default();
        s.note_dictation("商用。");
        s.key(Key::Enter, Surrounding::Field { before: "常", after: "用。" }, c);
        let mut text = "商用？".to_owned();
        s.speech_hints(Surrounding::Known(""), c).whole.unwrap().apply(&mut text);
        assert_eq!(text, "常用？");
        s
    };
    let active =
        |s: &mut Session, c: &mut Converter| s.speech_hints(Surrounding::Known(""), c).whole.is_some();
    for old in ["", "常用。", "商用。"] {
        let mut s = teach(&mut c);
        if !old.is_empty() {
            s.note_dictation(old)
        }
        s.key(Key::Enter, Surrounding::Known("商用。"), &mut c);
        assert!(!active(&mut s, &mut c));
    }
    for (before, after, remains) in [
        ("商", "用。", false),
        ("", "商用。", false),
        ("商用", "产品。", true),
        ("前文\n商", "用！\n后文", false),
    ] {
        let mut s = teach(&mut c);
        s.key(Key::Enter, Surrounding::Field { before, after }, &mut c);
        assert_eq!(active(&mut s, &mut c), remains, "{before}|{after}");
    }
    let mut history = crate::topic::Topic::default();
    let at = std::time::Instant::now();
    let word = teach(&mut c).speech_hints(Surrounding::Known(""), &mut c).whole.unwrap();
    history.observe(at, "商用。");
    history.prefer(at, word);
    history.hints(std::time::Duration::ZERO, &c.lexicon, &c.latin);
    assert!(history.whole().is_none());
    let mut s = teach(&mut c);
    s.forget_context();
    assert!(!active(&mut s, &mut c));
    for restricted in [Surrounding::Private, Surrounding::Transient] {
        let mut s = teach(&mut c);
        assert!(s.speech_hints(restricted, &mut c).whole.is_none());
        assert!(!active(&mut s, &mut c));
    }
    let mut s = teach(&mut c);
    for n in 1..=crate::topic::TURNS {
        s.key(Key::Enter, Surrounding::Known("别的话"), &mut c);
        assert_eq!(active(&mut s, &mut c), n < crate::topic::TURNS);
    }
}

#[test]
fn typed_and_spoken_turns_share_one_decaying_topic() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let typed = "用 LakeCedar。";
    s.key(Key::Enter, Surrounding::Known(typed), &mut c);
    for _ in 0..10 {
        assert!(s.speech_hints(Surrounding::Known(""), &mut c).topic.is_empty());
    }
    s.note_dictation(typed);
    s.key(Key::Enter, Surrounding::Known(typed), &mut c);
    let hints = |s: &mut Session, c: &mut Converter| s.speech_hints(Surrounding::Known(""), c);
    assert_eq!(hints(&mut s, &mut c).strengths, [8]);
    s.key(Key::Enter, Surrounding::Known("换一个话题。"), &mut c);
    assert_eq!(hints(&mut s, &mut c).strengths, [5]);
    for _ in 0..2 {
        s.key(Key::Enter, Surrounding::Known("再看 NightMixer。"), &mut c);
    }
    let h = hints(&mut s, &mut c);
    assert_eq!(h.topic, ["NightMixer", "LakeCedar"]);
    assert_eq!(h.strengths, [8, 3]);
    assert!(!h.before.contains("LakeCedar"));
    s.key(Key::Enter, Surrounding::Known("好。"), &mut c);
    assert_eq!(hints(&mut s, &mut c).topic, ["NightMixer"]);
    assert!(c.memory.is_empty());
}

#[test]
fn a_cursor_inside_a_token_cannot_teach_the_left_half_as_a_topic() {
    for (before, after) in [
        ("看 LakeCedar", "Plus，稍后再看 BirchDesk。"),
        ("看 LakeCedar", "/logs"),
        ("看 LakeCedar", "_data"),
        ("看 LakeCedar", ".log"),
        ("看 LakeCedar", "@example.test"),
        ("看 48kHz", "Preview"),
        ("看 48kHz", "/log.txt"),
    ] {
        let (mut s, mut c) = (Session::default(), converter(&[]));
        let around = Surrounding::Field { before, after };
        for _ in 0..2 {
            let hints = s.speech_hints(around, &mut c);
            assert!(hints.nearby.is_empty(), "{before}|{after}");
            assert!(hints.before.trim_end().ends_with('看'));
            assert!(!hints.before.contains("48kHz") && !hints.before.contains("LakeCedar"));
            assert!(!hints.before.contains("BirchDesk"));
            s.key(Key::Enter, around, &mut c);
        }
        let h = s.speech_hints(Surrounding::Known(""), &mut c);
        assert!(h.topic.is_empty(), "{before}|{after}");
        assert!(!h.request().contains("LakeCedar") && !h.request().contains("48kHz"));
        assert!(!h.request().contains("BirchDesk"));
    }
    for after in ["", "。", "，其他", " 后文", "\nother", ". Next", ": 片段"] {
        let (mut s, mut c) = (Session::default(), converter(&[]));
        for _ in 0..2 {
            s.key(Key::Enter, Surrounding::Field { before: "用 LakeCedar", after }, &mut c);
        }
        assert_eq!(s.speech_hints(Surrounding::Known(""), &mut c).topic, ["LakeCedar"], "{after}");
    }
}

#[test]
fn a_tracked_suffix_only_disqualifies_a_fragment_while_in_sync() {
    for (around, expected) in [
        (Surrounding::Unknown, "打开 "),
        (Surrounding::Known("打开 LakeCedar"), "打开 "),
        (Surrounding::Known("打开 OtherTool"), "打开 OtherTool"),
    ] {
        let (mut s, mut c) = (Session::default(), converter(&[]));
        s.note_commit("打开 LakeCedarPlus");
        for _ in 0..4 {
            s.key(Key::Left, Surrounding::Unknown, &mut c);
        }
        assert_eq!(s.speech_hints(around, &mut c).before, expected);
    }
}

#[test]
fn clipping_a_path_cannot_make_it_a_measurement() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    let text = format!("/project/32kHz{}", "字".repeat(crate::dictation::BEFORE - 5));
    let line = Surrounding::Known(&text);
    assert!(!s.speech_hints(line, &mut c).before.contains("32kHz"));
    s.key(Key::Enter, line, &mut c);
    let h = s.speech_hints(Surrounding::Known(""), &mut c);
    assert!(!h.before.contains("32kHz"));
    assert!(h.topic.is_empty());
}

#[test]
fn an_edited_specification_outlasts_the_line_and_stays_in_its_field() {
    let (mut s, mut c) = (Session::default(), converter(&[]));
    s.note_dictation("设备显示九十六K个字。");
    s.key(Key::Enter, Surrounding::Field { before: "设备显示96", after: "kHz。" }, &mut c);
    let other = |s: &mut Session, c: &mut Converter| {
        s.note_dictation("我们接着讨论。");
        s.key(Key::Enter, Surrounding::Known("我们接着讨论。"), c);
        s.speech_hints(Surrounding::Known(""), c)
    };
    other(&mut s, &mut c);
    let h = other(&mut s, &mut c);
    assert!(!h.before.contains("96kHz"));
    assert_eq!(h.topics().collect::<Vec<_>>(), [("96kHz", 1.)]);
    for _ in 0..5 {
        assert_eq!(other(&mut s, &mut c).topic, ["96kHz"]);
    }
    assert!(other(&mut s, &mut c).topic.is_empty());
    s.key(Key::Enter, Surrounding::Known("24bit/88.2kHz。"), &mut c);
    assert!(s.speech_hints(Surrounding::Known(""), &mut c).topic.contains(&"88.2kHz".into()));
    s.enter_private(&mut c);
    assert_eq!(s.speech_hints(Surrounding::Known(""), &mut c), Default::default());
    assert!(c.memory.is_empty());
}
