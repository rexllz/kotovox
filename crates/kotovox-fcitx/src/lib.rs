//! C functions for the fcitx5 layer in `cpp/`, declared in `cpp/kotovox.h`.
//!
//! A panic must not take down fcitx5 and with it all typing, so every call that does real work is
//! guarded: the composition is dropped and the key goes to the application.

mod voice;
mod xim;

use kotovox_core::Converter;
use kotovox_core::config::{Config, Paths, Words};
use kotovox_core::lexicon::Lexicon;
use kotovox_core::memory::Memory;
use kotovox_core::scheme::{Rules, Scheme};
use kotovox_core::session::{Key, Session, Stroke, Surrounding};
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::SystemTime;

unsafe extern "C" {
    fn kotovox_factory() -> *mut c_void;
}

/// The symbol fcitx5 looks for when it loads the add-on.
#[unsafe(no_mangle)]
pub extern "C" fn fcitx_addon_factory_instance() -> *mut c_void {
    // SAFETY: returns a pointer to a static object.
    unsafe { kotovox_factory() }
}

#[repr(C)]
#[derive(Clone, Copy)]
/// Borrowed UTF-8 bytes valid until the next call on the owning object.
pub struct Text {
    data: *const u8,
    size: usize,
}

impl Text {
    fn new(s: &str) -> Self {
        Self { data: s.as_ptr(), size: s.len() }
    }
    /// # Safety
    /// `data` must point to `size` readable bytes that outlive the result.
    unsafe fn read<'a>(self) -> &'a str {
        if self.data.is_null() {
            return "";
        }
        // SAFETY: promised by the caller.
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(self.data, self.size) }).unwrap_or("")
    }
}

/// Shared model, configuration and speech process owned by the frontend.
pub struct Engine {
    paths: Paths,
    config: Config,
    converter: Option<Converter>,
    problem: String,
    changed: [Option<SystemTime>; 4],
    voice: voice::Voice,
}

/// Opaque state belonging to one fcitx5 input context.
pub struct Handle {
    session: Session,
    turn: u64,
    sample: u64,
    commit: String,
    preedit: String,
}

impl Engine {
    fn stamps(&self) -> [Option<SystemTime>; 4] {
        let p = &self.paths;
        [p.config.join("config.toml"), p.words(), p.dictionary(), p.typing_model()]
            .map(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok())
    }

    fn load(&mut self) {
        self.changed = self.stamps();
        let config = Config::load(&self.paths);
        // Turning off recording must take effect even if typing data cannot be reloaded.
        self.config.voice = config.voice;
        let load = || -> Result<Converter, Box<dyn std::error::Error>> {
            let lexicon = Lexicon::open(&self.paths.dictionary())?;
            let model = kotovox_lm::Llama::load(&self.paths.typing_model(), config.threads)?;
            let rules = if config.fuzzy { Rules::fuzzy() } else { Rules::default() };
            let scheme = Scheme::pinyin(lexicon.syllables(), rules);
            let memory = Memory::open(&self.paths.memory);
            let mut converter = Converter::new(lexicon, scheme, memory, Box::new(model));
            Words::load(&self.paths.words()).typed().for_each(|w| converter.latin.add_personal(w));
            Ok(converter)
        };
        match load() {
            Ok(c) => {
                self.config = config;
                self.converter = Some(c);
                self.problem.clear();
            }
            Err(e) => self.problem = format!("kotovox: {e}"),
        }
    }

    fn save(&mut self) -> bool {
        if let Some(Err(e)) = self.converter.as_mut().map(|c| c.memory.save()) {
            eprintln!("kotovox: cannot save remembered choices: {e}");
            return false;
        }
        true
    }
}

fn guard<T>(fallback: T, work: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or(fallback)
}

#[unsafe(no_mangle)]
/// Allocate the engine. Inspect kv_engine_problem for model loading errors.
pub extern "C" fn kv_engine_new() -> *mut Engine {
    let mut engine = Engine {
        paths: Paths::from_env(),
        config: Config::default(),
        converter: None,
        problem: String::new(),
        changed: Default::default(),
        voice: voice::Voice::default(),
    };
    guard((), || engine.load());
    if engine.converter.is_none() && engine.problem.is_empty() {
        engine.problem = "kotovox: cannot start".into();
    }
    Box::into_raw(Box::new(engine))
}

/// # Safety
/// `engine` must come from [`kv_engine_new`] and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kv_engine_free(engine: *mut Engine) {
    // SAFETY: promised by the caller.
    let mut engine = unsafe { Box::from_raw(engine) };
    guard(false, || engine.save());
}

// SAFETY, for all functions below: the C++ layer passes pointers from the matching `_new`
// function, only before the matching `_free`, and only from the main thread. That makes the
// references valid and unique for the duration of a call.

#[unsafe(no_mangle)]
/// Return the latest loading error, or an empty string.
pub extern "C" fn kv_engine_problem(engine: &mut Engine) -> Text {
    Text::new(&engine.problem)
}

#[unsafe(no_mangle)]
/// Persist choices and reload changed settings and model files.
pub extern "C" fn kv_engine_refresh(engine: &mut Engine) {
    guard((), || {
        // Keep unsaved choices and the last working converter on failed refresh.
        if engine.save() && engine.stamps() != engine.changed {
            engine.load();
        }
    });
}

#[unsafe(no_mangle)]
/// Configured candidate page size.
pub extern "C" fn kv_engine_page(engine: &Engine) -> u32 {
    engine.config.page as u32
}

#[unsafe(no_mangle)]
/// Allocate an empty session for one input context.
pub extern "C" fn kv_session_new(_: &Engine) -> *mut Handle {
    Box::into_raw(Box::new(Handle {
        session: Session::default(),
        turn: 0,
        sample: 0,
        commit: String::new(),
        preedit: String::new(),
    }))
}

/// # Safety
/// `session` must come from [`kv_session_new`] and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kv_session_free(session: *mut Handle) {
    // SAFETY: promised by the caller.
    drop(unsafe { Box::from_raw(session) });
}

#[unsafe(no_mangle)]
/// Cancel composition and optionally forget previous commits.
pub extern "C" fn kv_session_reset(h: &mut Handle, forget_context: bool) {
    h.session.reset();
    h.commit.clear();
    h.preedit.clear();
    if forget_context {
        h.turn = 0;
        h.sample = 0;
        h.session.forget_context();
    }
}

/// Clear composition and model context before forwarding sensitive input.
#[unsafe(no_mangle)]
pub extern "C" fn kv_session_private(engine: &mut Engine, h: &mut Handle) {
    kv_session_reset(h, true);
    if let Some(c) = &mut engine.converter {
        guard((), || c.clear_context());
    }
}

const CONTROL: u32 = 1 << 2;
const ALT: u32 = 1 << 3;
const SUPER: u32 = 1 << 6 | 1 << 26 | 1 << 28;

fn translate(keysym: u32, states: u32, composing: bool) -> Option<Key> {
    if states & SUPER != 0 {
        return None;
    }
    let letter = u8::try_from(keysym).map_or(0, |b| b.to_ascii_lowercase());
    if states & ALT != 0 {
        return match keysym {
            _ if states & CONTROL != 0 => None,
            0x5b => Some(Key::PageUp),
            0x5d => Some(Key::PageDown),
            0xff08 => Some(Key::Edit(Stroke::EraseWord)),
            _ => match letter {
                b'b' => Some(Key::Edit(Stroke::WordLeft)),
                b'f' => Some(Key::Edit(Stroke::WordRight)),
                b'd' => Some(Key::Edit(Stroke::EraseNextWord)),
                _ => None,
            },
        };
    }
    if states & CONTROL != 0 {
        if composing {
            return (keysym == 0xffff).then_some(Key::Forget);
        }
        // What shells and other programs in a terminal understand. They have to be followed
        // there, because a terminal does not report its text.
        return Some(match keysym {
            // Many editors submit on Ctrl+Return. Always pass the key through.
            0xff0d | 0xff8d => Key::Enter,
            0xff08 => Key::Edit(Stroke::EraseWord),
            0xff51 => Key::Edit(Stroke::WordLeft),
            0xff53 => Key::Edit(Stroke::WordRight),
            _ => match letter {
                b'a' => Key::Edit(Stroke::Home),
                b'e' => Key::Edit(Stroke::End),
                b'b' => Key::Left,
                b'f' => Key::Right,
                b'h' => Key::Backspace,
                b'd' => Key::Edit(Stroke::Delete),
                b'w' => Key::Edit(Stroke::EraseWord),
                b'u' => Key::Edit(Stroke::EraseToStart),
                b'k' => Key::Edit(Stroke::EraseToEnd),
                _ => return None,
            },
        });
    }
    Some(match keysym {
        0x20 => Key::Space,
        0x21..=0x7e => Key::Char(char::from_u32(keysym)?),
        0xffb0..=0xffb9 => Key::Char(char::from_u32(keysym - 0xffb0 + 0x30)?),
        0xff08 => Key::Backspace,
        0xff0d | 0xff8d => Key::Enter,
        0xff1b => Key::Escape,
        0xff09 => Key::Next,
        0xfe20 => Key::Previous,
        0xff51 | 0xff96 => Key::Left,
        0xff53 | 0xff98 => Key::Right,
        0xff50 | 0xff95 => Key::Edit(Stroke::Home),
        0xff57 | 0xff9c => Key::Edit(Stroke::End),
        0xffff | 0xff9f => Key::Edit(Stroke::Delete),
        0xff54 | 0xff56 => Key::PageDown,
        0xff52 | 0xff55 => Key::PageUp,
        _ => return None,
    })
}

/// A borrowed cursor snapshot. Neither slice is retained by the engine.
#[repr(C)]
pub struct Field {
    kind: u32,
    before: Text,
    after: Text,
}

impl Field {
    /// # Safety
    /// Both slices must stay readable for the lifetime of the borrow.
    unsafe fn read(&self) -> Surrounding<'_> {
        match self.kind {
            // SAFETY: both slices are borrowed from the calling input context.
            0 => unsafe { Surrounding::Field { before: self.before.read(), after: self.after.read() } },
            1 => Surrounding::Unknown,
            3 => Surrounding::Transient,
            _ => Surrounding::Private,
        }
    }
}

/// Review a completed edit when switching methods in the same field.
///
/// # Safety
/// Both non-null field slices must be readable for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kv_session_suspend(engine: &mut Engine, h: &mut Handle, field: Field) -> bool {
    // SAFETY: promised by the caller.
    let around = unsafe { field.read() };
    if around == Surrounding::Private {
        kv_session_private(engine, h);
        return false;
    }
    guard(false, || {
        let keep = engine.converter.as_mut().is_some_and(|c| h.session.suspend(around, c));
        engine.voice.feedback(&mut h.session, &engine.paths);
        keep
    })
}

fn act(
    engine: &mut Engine,
    h: &mut Handle,
    work: impl FnOnce(&mut Session, &mut Converter) -> kotovox_core::session::Reaction,
) -> bool {
    h.commit.clear();
    let Some(converter) = &mut engine.converter else { return false };
    h.session.options.page = engine.config.page;
    h.session.style.spacing = engine.config.spacing;
    h.session.style.punctuation = engine.config.punctuation;
    match catch_unwind(AssertUnwindSafe(|| work(&mut h.session, converter))) {
        Ok(reaction) => {
            engine.voice.feedback(&mut h.session, &engine.paths);
            h.commit = reaction.commit.unwrap_or_default();
            reaction.handled
        }
        Err(_) => {
            // The model may be half way through an update. Loading again is quick.
            kv_session_reset(h, true);
            h.session = Session::default();
            engine.converter = None;
            guard((), || engine.load());
            false
        }
    }
}

/// # Safety
/// Both non-null field slices must be readable for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kv_session_key(
    engine: &mut Engine,
    h: &mut Handle,
    keysym: u32,
    states: u32,
    field: Field,
) -> bool {
    // SAFETY: promised by the caller.
    let around = unsafe { field.read() };
    if around == Surrounding::Private {
        kv_session_private(engine, h);
        return false;
    }
    let Some(key) = translate(keysym, states, !h.session.is_empty()) else {
        h.commit.clear();
        if h.session.is_empty() {
            h.session.cursor_moved();
        }
        return false;
    };
    act(engine, h, |s, c| s.key(key, around, c))
}

/// # Safety
/// Both non-null field slices must be readable for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kv_session_choose(engine: &mut Engine, h: &mut Handle, index: u32, field: Field) {
    // SAFETY: promised by the caller.
    let around = unsafe { field.read() };
    // A delayed click can arrive after the field changed. Clear the
    // frontend buffers even if the converter is temporarily unavailable.
    if around == Surrounding::Private {
        kv_session_private(engine, h);
        return;
    }
    act(engine, h, |s, c| s.choose(index as usize, around, c));
}

#[unsafe(no_mangle)]
/// Return the text produced by the last action.
pub extern "C" fn kv_session_commit(h: &mut Handle) -> Text {
    Text::new(&h.commit)
}

#[unsafe(no_mangle)]
/// Return the current preedit, including selected parts.
pub extern "C" fn kv_session_preedit(h: &mut Handle) -> Text {
    h.preedit = h.session.preedit();
    Text::new(&h.preedit)
}

#[unsafe(no_mangle)]
/// Whether the frontend can hide its composition panel.
pub extern "C" fn kv_session_empty(h: &Handle) -> bool {
    h.session.is_empty()
}

#[unsafe(no_mangle)]
/// Total number of candidates on all pages.
pub extern "C" fn kv_session_count(h: &Handle) -> u32 {
    h.session.candidates().len() as u32
}

#[unsafe(no_mangle)]
/// Global index of the highlighted choice.
pub extern "C" fn kv_session_highlighted(h: &Handle) -> u32 {
    h.session.highlighted() as u32
}

#[unsafe(no_mangle)]
/// Borrow a candidate by global index, or an empty string if out of bounds.
pub extern "C" fn kv_session_candidate(h: &Handle, index: u32) -> Text {
    Text::new(h.session.candidates().get(index as usize).map_or("", |c| &c.text))
}

/// # Safety
/// Both field slices and the submitted text must be readable for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kv_session_note(h: &mut Handle, text: Text, field: Field) {
    // SAFETY: promised by the caller.
    let around = unsafe { field.read() };
    if matches!(around, Surrounding::Private | Surrounding::Transient) {
        kv_session_reset(h, true);
        return;
    }
    // SAFETY: the submitted text stays readable for this call.
    let text = unsafe { text.read() };
    guard((), || {
        h.session.note_recording(text, std::mem::take(&mut h.turn), std::mem::take(&mut h.sample), around)
    });
}

/// Begin recording and return the event descriptor, or a negative value on failure.
///
/// # Safety
/// Both non-null field slices must be readable for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kv_voice_start(engine: &mut Engine, h: &mut Handle, field: Field) -> i32 {
    // SAFETY: promised by the caller.
    let around = unsafe { field.read() };
    if around == Surrounding::Private {
        kv_session_private(engine, h);
        return -1;
    }
    if !engine.config.voice || !engine.paths.voice_model().is_dir() {
        return -1;
    }
    guard(-1, || {
        if around == Surrounding::Transient {
            // An explicit empty prefix also prevents older helpers from
            // falling back to saved choices. Never send can-commit or a turn.
            kv_session_private(engine, h);
            let mode = kotovox_core::dictation::TRANSIENT;
            return engine.voice.start(&format!("before\t\n{mode}\nstart\n"), 0, voice::Consent::default());
        }
        let hints = engine.converter.as_mut().map(|c| h.session.speech_hints(around, c)).unwrap_or_default();
        engine.voice.feedback(&mut h.session, &engine.paths);
        // Neither field identity nor any part of its text is used as an identifier.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let consent = voice::Consent::current(&engine.paths);
        let (learn, edits) = (consent.learn(), consent.edits());
        let id = if learn || edits { NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) } else { 0 };
        h.turn = if learn { id } else { 0 };
        h.sample = if edits { id } else { 0 };
        let mut request = String::from("can-commit\n");
        if id != 0 {
            request.push_str(&format!("turn\t{id}\n"));
        }
        request.push_str(&hints.request());
        engine.voice.start(&request, id, consent)
    })
}

#[unsafe(no_mangle)]
/// Finish recording or cancel it and discard the eventual reply.
pub extern "C" fn kv_voice_stop(engine: &mut Engine, cancel: bool) {
    guard((), || engine.voice.stop(cancel));
}

/// # Safety
/// `text` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kv_voice_read(engine: &mut Engine, text: *mut Text) -> u32 {
    let kind = guard(4, || engine.voice.read());
    // SAFETY: promised by the caller.
    unsafe { *text = Text::new(engine.voice.text()) };
    kind
}

/// Acknowledge only a final result submitted to the focused field.
#[unsafe(no_mangle)]
pub extern "C" fn kv_voice_committed(engine: &mut Engine) {
    guard((), || engine.voice.committed());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_engine() -> Engine {
        // A failed model load must not disable privacy transitions.
        Engine {
            paths: Paths {
                data: "/dev/null/models".into(),
                config: "/dev/null/config".into(),
                memory: "/dev/null/memory".into(),
            },
            config: Config::default(),
            converter: None,
            problem: String::new(),
            changed: Default::default(),
            voice: voice::Voice::default(),
        }
    }

    fn field(kind: u32) -> Field {
        Field { kind, before: Text::new(""), after: Text::new("") }
    }

    fn cleared(h: &Handle) {
        assert!(kv_session_empty(h));
        assert_eq!(kv_session_count(h), 0);
        assert!(h.commit.is_empty() && h.preedit.is_empty());
        assert_eq!((h.turn, h.sample), (0, 0));
    }

    #[test]
    fn a_private_transition_clears_pending_frontend_state_on_every_path() {
        let mut engine = fixture_engine();
        for kind in [2, u32::MAX] {
            for event in ["key", "candidate", "suspend", "result", "start"] {
                let mut h = Handle {
                    session: Session::default(),
                    turn: 17,
                    sample: 42,
                    commit: "old".into(),
                    preedit: "draft".into(),
                };
                // SAFETY: field() and the submitted text borrow static strings.
                unsafe {
                    match event {
                        "key" => assert!(!kv_session_key(&mut engine, &mut h, 0x61, 0, field(kind))),
                        "candidate" => kv_session_choose(&mut engine, &mut h, 0, field(kind)),
                        "suspend" => assert!(!kv_session_suspend(&mut engine, &mut h, field(kind))),
                        "result" => kv_session_note(&mut h, Text::new("test"), field(kind)),
                        "start" => assert_eq!(kv_voice_start(&mut engine, &mut h, field(kind)), -1),
                        _ => unreachable!(),
                    }
                }
                cleared(&h);
            }
        }
    }

    fn installed_engine() -> Engine {
        let mut engine = fixture_engine();
        engine.paths.data = std::env::var_os("KOTOVOX_DATA").expect("model directory").into();
        engine.load();
        assert!(engine.problem.is_empty(), "could not load test models");
        engine
    }

    #[test]
    #[ignore = "requires the pinned dictionary and typing model in KOTOVOX_DATA"]
    fn installed_model_distinguishes_extra_keys_from_real_vowels() {
        let mut engine = installed_engine();
        // SAFETY: take ownership of the new handle exactly once.
        let mut h = unsafe { Box::from_raw(kv_session_new(&engine)) };
        for (keys, expected) in [
            ("baisezhuoozi", "白色桌子"),
            ("ditieezhanchukou", "地铁站出口"),
            ("wobuxihuanxieedeshi", "我不喜欢邪恶的事"),
            ("woxiangmaixieejiao", "我想买些阿胶"),
            ("wozaizhaozhexieezi", "我在找这些蛾子"),
            ("nizhenhaooqingchifan", "你真好哦请吃饭"),
            ("tazhenke'e'ya", "他真可恶呀"),
            ("gaichengdaan", "改成答案"),
        ] {
            // Rebuild the suffix after a backspace to exercise incremental
            // spelling and cached search as well as first composition.
            let last = u32::from(keys.as_bytes()[keys.len() - 1]);
            for key in keys.bytes().map(u32::from).chain([0xff08, last, 0x20]) {
                // SAFETY: static empty snapshots. The transient field
                // exercises normal conversion without learning fixtures.
                assert!(unsafe { kv_session_key(&mut engine, &mut h, key, 0, field(3)) });
            }
            // SAFETY: the handle outlives this borrowed slice.
            assert_eq!(unsafe { kv_session_commit(&mut h).read() }, expected);
            assert!(kv_session_empty(&h));
        }
        assert!(engine.converter.as_ref().unwrap().memory.is_empty());
    }

    #[test]
    #[ignore = "requires the pinned dictionary and typing model in KOTOVOX_DATA"]
    fn installed_model_can_commit_a_complete_alternative_on_page_two() {
        let mut engine = installed_engine();
        // SAFETY: take ownership of the new handle exactly once.
        let mut h = unsafe { Box::from_raw(kv_session_new(&engine)) };
        for key in b"chufanglidelanbeizisuile" {
            // SAFETY: static empty snapshots in a transient field.
            assert!(unsafe { kv_session_key(&mut engine, &mut h, u32::from(*key), 0, field(3)) });
        }
        let page = engine.config.page as u32;
        let expected = "厨房里的蓝杯子碎了";
        // SAFETY: the handle outlives the borrowed strings. Read each
        // before the next key and supply no surrounding text.
        unsafe {
            assert!(kv_session_key(&mut engine, &mut h, 0xff56, 0, field(3)));
            assert_eq!(kv_session_highlighted(&h), page);
            assert_eq!(kv_session_candidate(&h, page).read(), expected);
            assert!(kv_session_key(&mut engine, &mut h, 0x20, 0, field(3)));
            assert_eq!(kv_session_commit(&mut h).read(), expected);
        }
        assert!(kv_session_empty(&h));
        assert!(engine.converter.as_ref().unwrap().memory.is_empty());
    }

    #[test]
    #[ignore = "requires the pinned dictionary and typing model in KOTOVOX_DATA"]
    fn installed_model_needs_a_visible_edit_after_paste() {
        let mut engine = installed_engine();
        // SAFETY: take ownership of the new handle exactly once.
        let mut h = unsafe { Box::from_raw(kv_session_new(&engine)) };
        let original = "我们在用 code box。";
        let snapshot = |before, after| Field { kind: 0, before: Text::new(before), after: Text::new(after) };
        // Submit a real change, then simulate a client returning the old text.
        // Neither an unchanged snapshot after Ctrl+V nor a private field can
        // change what the first correction taught.
        for final_field in [snapshot("我们在用 Koto", "vox。"), snapshot(original, ""), field(2)] {
            // SAFETY: all snapshots and the transcript borrow static strings.
            unsafe {
                kv_session_note(&mut h, Text::new(original), field(0));
                assert!(!kv_session_key(&mut engine, &mut h, 0x76, CONTROL, snapshot(original, "")));
                assert!(!kv_session_key(&mut engine, &mut h, 0xff0d, 0, final_field));
            }
            let memory = &engine.converter.as_ref().unwrap().memory;
            let pair = &memory.get("~code box")[0];
            assert_eq!(pair.text, "Kotovox");
            assert_eq!(pair.count, 9);
            assert!(h.commit.is_empty());
        }
    }

    #[test]
    #[ignore = "set KOTOVOX_DATA to a directory with the installed dictionary and typing model"]
    fn installed_model_survives_field_changes_through_the_frontend() {
        let mut engine = installed_engine();
        // SAFETY: take ownership of the new handle exactly once.
        let mut h = unsafe { Box::from_raw(kv_session_new(&engine)) };
        for kind in [0, 3] {
            for key in b"nihao" {
                // SAFETY: the cursor snapshots use static, empty slices.
                assert!(unsafe { kv_session_key(&mut engine, &mut h, u32::from(*key), 0, field(kind)) });
            }
            assert!(!kv_session_empty(&h));
            assert!(kv_session_count(&h) > 0);
            // SAFETY: read borrowed strings before the next action and pass
            // only static inputs. There is no live input context in this test.
            unsafe {
                assert_eq!(kv_session_candidate(&h, 0).read(), "你好");
                assert!(!kv_session_preedit(&mut h).read().is_empty());
                if kind == 0 {
                    // The app marked the field private before the click.
                    kv_session_choose(&mut engine, &mut h, 0, field(2));
                    cleared(&h);
                } else {
                    kv_session_choose(&mut engine, &mut h, 0, field(3));
                    assert_eq!(kv_session_commit(&mut h).read(), "你好");
                    kv_session_note(&mut h, Text::new("SampleWord"), field(3));
                    cleared(&h);
                }
            }
        }
        assert!(engine.converter.as_ref().unwrap().memory.is_empty());
    }

    #[test]
    fn only_explicit_field_modes_allow_context() {
        for (kind, expected) in [
            (1, Surrounding::Unknown),
            (2, Surrounding::Private),
            (3, Surrounding::Transient),
            (u32::MAX, Surrounding::Private),
        ] {
            let field = Field { kind, before: Text::new("fixture"), after: Text::new("fixture") };
            // SAFETY: both strings are static.
            assert_eq!(unsafe { field.read() }, expected);
        }
    }

    #[test]
    fn keys_are_translated() {
        assert_eq!(translate(0x61, 0, true), Some(Key::Char('a')));
        assert_eq!(translate(0x5b, ALT, true), Some(Key::PageUp));
        assert_eq!(translate(0x5d, ALT, true), Some(Key::PageDown));
        assert_eq!(translate(0x63, CONTROL, true), None);
        assert_eq!(translate(0x20, SUPER, true), None);
        assert_eq!(translate(0xffff, CONTROL, true), Some(Key::Forget));
        assert_eq!(translate(0xffb3, 0, true), Some(Key::Char('3')));
        assert_eq!(translate(0xffbe, 0, true), None);
        // Editing keys only matter between words. While composing, they are none of our business.
        assert_eq!(translate(0x61, CONTROL, true), None);
        assert_eq!(translate(0x61, CONTROL, false), Some(Key::Edit(Stroke::Home)));
        assert_eq!(translate(0xff0d, CONTROL, false), Some(Key::Enter));
        assert_eq!(translate(0xff8d, CONTROL, false), Some(Key::Enter));
        assert_eq!(translate(0xff0d, CONTROL, true), None);
        assert_eq!(translate(0x57, CONTROL, false), Some(Key::Edit(Stroke::EraseWord)));
        assert_eq!(translate(0x62, ALT, false), Some(Key::Edit(Stroke::WordLeft)));
        assert_eq!(translate(0xff51, 0, false), Some(Key::Left));
        assert_eq!(translate(0xffff, 0, false), Some(Key::Edit(Stroke::Delete)));
        assert_eq!(translate(0x76, CONTROL, false), None);
        assert_eq!(translate(0x3b1, CONTROL, false), None);
    }
}
