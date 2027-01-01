// The fcitx5 side: receives keys, draws what the Rust session says. No input logic lives here.
#include <fcitx-utils/capabilityflags.h>
#include <fcitx-utils/event.h>
#include <fcitx-utils/keysym.h>
#include <fcitx-utils/utf8.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addonmanager.h>
#include <fcitx/candidatelist.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputcontextmanager.h>
#include <fcitx/inputmethodengine.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <fcitx/surroundingtext.h>
#include <fcitx/userinterface.h>
#include <algorithm>
#include <memory>
#include <string>

#include "kotovox.h"
#include "xim.h"

namespace {
std::string str(KvText t) { return {t.data, t.size}; }

struct State final : fcitx::InputContextProperty {
    explicit State(const KvEngine *engine) : session(kv_session_new(engine)) {}
    ~State() override { kv_session_free(session); }
    State(const State &) = delete;
    State &operator=(const State &) = delete;
    KvSession *session;
};

bool sensitive(fcitx::CapabilityFlags flags) {
    return flags.testAny(fcitx::CapabilityFlags{fcitx::CapabilityFlag::Password, fcitx::CapabilityFlag::Sensitive});
}

// Borrow the client's text only for the immediate Rust call. Limit each half
// independently so moving through a long field cannot cut a UTF-8 character.
KvField around(fcitx::InputContext *ic) {
    auto flags = ic->capabilityFlags();
    if (sensitive(flags)) return {KV_PRIVATE, {}, {}};
    // With XIM we cannot rely on an application reporting password fields.
    if (isXim(ic)) return {KV_TRANSIENT, {}, {}};
    const auto &around = ic->surroundingText();
    if (!flags.test(fcitx::CapabilityFlag::SurroundingText) || !around.isValid()) return {KV_UNKNOWN, {}, {}};
    const auto &text = around.text();
    auto length = fcitx::utf8::lengthValidated(text);
    if (length == fcitx::utf8::INVALID_LENGTH || around.cursor() > length) return {KV_UNKNOWN, {}, {}};
    constexpr size_t window = 1024;
    const auto cursor = static_cast<size_t>(fcitx::utf8::ncharByteLength(text.begin(), around.cursor()));
    auto start = cursor > window ? cursor - window : 0;
    auto end = cursor + std::min(window, text.size() - cursor);
    while (start < cursor && (static_cast<unsigned char>(text[start]) & 0xc0) == 0x80) ++start;
    while (end < text.size() && (static_cast<unsigned char>(text[end]) & 0xc0) == 0x80) --end;
    return {KV_KNOWN, {text.data() + start, cursor - start}, {text.data() + cursor, end - cursor}};
}

class Engine;
class Word final : public fcitx::CandidateWord {
  public:
    Word(Engine *engine, const fcitx::CandidateList *list, std::string text, uint32_t index)
        : CandidateWord(fcitx::Text(std::move(text))), engine_(engine), list_(list), index_(index) {}
    void select(fcitx::InputContext *ic) const override;

  private:
    Engine *engine_;
    const fcitx::CandidateList *list_;
    uint32_t index_;
};

class Engine final : public fcitx::InputMethodEngineV2 {
  public:
    explicit Engine(fcitx::Instance *instance)
        : instance_(instance), core_(kv_engine_new()),
          factory_([this](fcitx::InputContext &) { return new State(core_); }) {
        instance_->inputContextManager().registerProperty("kotovoxState", &factory_);
        // A field can become private without losing focus or sending another key.
        privacy_ = instance_->watchEvent(
            fcitx::EventType::InputContextCapabilityAboutToChange, fcitx::EventWatcherPhase::PreInputMethod, [this](fcitx::Event &base) {
                auto &event = static_cast<fcitx::CapabilityAboutToChangeEvent &>(base);
                if (!sensitive(event.oldFlags()) && sensitive(event.newFlags()))
                    enterPrivate(event.inputContext());
            });
        // A focus loss can happen while another input method owns this field.
        focus_ = instance_->watchEvent(
            fcitx::EventType::InputContextFocusOut, fcitx::EventWatcherPhase::PreInputMethod, [this](fcitx::Event &base) {
                auto &event = static_cast<fcitx::FocusOutEvent &>(base);
                if (suspended_.get() == event.inputContext()) clearSuspended();
            });
        // A user can switch keyboards to fix a name, then submit without switching
        // back. Check only an unhandled Return in the very same focused field.
        submit_ = instance_->watchEvent(
            fcitx::EventType::InputContextKeyEvent, fcitx::EventWatcherPhase::PostInputMethod, [this](fcitx::Event &base) {
                auto &event = static_cast<fcitx::KeyEvent &>(base);
                auto *ic = event.inputContext();
                if (suspended_.get() != ic || event.isRelease() || event.accepted()) return;
                auto key = event.key().sym();
                if (key != FcitxKey_Return && key != FcitxKey_KP_Enter) return;
                if (ic->hasFocus() && !sensitive(ic->capabilityFlags()))
                    kv_session_key(core_, session(ic), key, event.rawKey().states(), around(ic));
                clearSuspended();
            });
    }
    ~Engine() override {
        privacy_.reset();
        focus_.reset();
        submit_.reset();
        voiceEvents_.reset();
        factory_.unregister();
        kv_engine_free(core_);
    }

    void activate(const fcitx::InputMethodEntry &, fcitx::InputContextEvent &event) override {
        kv_engine_refresh(core_);
        auto *ic = event.inputContext();
        if (suspended_.get() == ic) suspended_.unwatch();
        else clearSuspended();
        auto problem = str(kv_engine_problem(core_));
        if (!problem.empty()) {
            ic->inputPanel().setAuxUp(fcitx::Text(problem));
            ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
        }
    }
    void deactivate(const fcitx::InputMethodEntry &entry, fcitx::InputContextEvent &event) override {
        auto *ic = event.inputContext();
        // Fcitx can deactivate us before the new password flags are visible.
        // Only an ordinary input method switch may submit unfinished text.
        if (event.type() == fcitx::EventType::InputContextSwitchInputMethod &&
            static_cast<const fcitx::InputContextSwitchInputMethodEvent &>(event).reason() !=
                fcitx::InputMethodSwitchedReason::CapabilityChanged &&
            ic->hasFocus() && !sensitive(ic->capabilityFlags())) {
            clearSuspended();
            if (kv_session_suspend(core_, session(ic), around(ic))) suspended_ = ic->watch();
            if (!kv_session_empty(session(ic))) ic->commitString(str(kv_session_preedit(session(ic))));
        }
        reset(entry, event);
        kv_engine_refresh(core_);
    }
    void reset(const fcitx::InputMethodEntry &, fcitx::InputContextEvent &event) override {
        auto *ic = event.inputContext();
        if (speaker_.get() == ic) stopVoice(true);
        const bool keep = event.type() == fcitx::EventType::InputContextReset ||
                          (event.type() == fcitx::EventType::InputContextSwitchInputMethod && suspended_.get() == ic);
        kv_session_reset(session(ic), !keep);
        draw(ic);
    }
    void save() override { kv_engine_refresh(core_); }

    void keyEvent(const fcitx::InputMethodEntry &, fcitx::KeyEvent &event) override {
        auto *ic = event.inputContext();
        if (sensitive(ic->capabilityFlags())) {
            enterPrivate(ic);
            return;
        }
        if (voiceKey(ic, event)) return;
        if (event.isRelease() || event.key().isModifier()) return;
        auto key = event.rawKey();
        bool used = kv_session_key(core_, session(ic), event.key().sym(), key.states(), around(ic));
        if (used) event.filterAndAccept();
        commit(ic);
        if (used) draw(ic);
    }

    void choose(fcitx::InputContext *ic, uint32_t index) {
        kv_session_choose(core_, session(ic), index, around(ic));
        commit(ic);
        draw(ic);
    }

  private:
    void clearSuspended() {
        if (auto *ic = suspended_.get()) kv_session_reset(session(ic), true);
        suspended_.unwatch();
    }

    void enterPrivate(fcitx::InputContext *ic) {
        if (suspended_.get() == ic) suspended_.unwatch();
        bool speaking = speaker_.get() == ic;
        if (speaking) stopVoice(true);
        auto *s = session(ic);
        bool redraw = speaking || !kv_session_empty(s);
        kv_session_private(core_, s);
        if (redraw) draw(ic);
    }

    KvSession *session(fcitx::InputContext *ic) { return ic->propertyFor(&factory_)->session; }

    void commit(fcitx::InputContext *ic) {
        auto text = str(kv_session_commit(session(ic)));
        if (!text.empty()) ic->commitString(text);
    }

    void draw(fcitx::InputContext *ic) {
        auto *s = session(ic);
        auto &panel = ic->inputPanel();
        panel.reset();
        bool candidates = false;
        if (!kv_session_empty(s)) {
            show(ic, str(kv_session_preedit(s)));
            if (uint32_t count = kv_session_count(s)) {
                auto list = std::make_unique<fcitx::CommonCandidateList>();
                list->setPageSize(static_cast<int>(kv_engine_page(core_)));
                list->setCursorPositionAfterPaging(fcitx::CursorPositionAfterPaging::ResetToFirst);
                for (uint32_t i = 0; i < count; ++i)
                    list->append<Word>(this, list.get(), str(kv_session_candidate(s, i)), i);
                auto highlighted = static_cast<int>(kv_session_highlighted(s));
                list->setGlobalCursorIndex(highlighted);
                list->setPage(highlighted / static_cast<int>(kv_engine_page(core_)));
                panel.setCandidateList(std::move(list));
                candidates = true;
            }
        }
        xim_.update(instance_, ic, candidates && !sensitive(ic->capabilityFlags()));
        ic->updatePreedit();
        ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
    }

    static void show(fcitx::InputContext *ic, const std::string &text,
                     fcitx::TextFormatFlags flags = fcitx::TextFormatFlag::Underline) {
        fcitx::Text preedit(text, flags);
        preedit.setCursor(static_cast<int>(text.size()));
        if (ic->capabilityFlags().test(fcitx::CapabilityFlag::Preedit))
            ic->inputPanel().setClientPreedit(preedit);
        else
            ic->inputPanel().setPreedit(preedit);
    }

    // Hold right Alt to speak. Any other key while it is held means it was meant as a modifier.
    bool voiceKey(fcitx::InputContext *ic, fcitx::KeyEvent &event) {
        auto sym = event.rawKey().sym();
        bool right = sym == FcitxKey_Alt_R || sym == FcitxKey_ISO_Level3_Shift;
        if (!right) {
            if (recording_ && !event.isRelease()) {
                stopVoice(true);
                draw(ic);
                if (sym == FcitxKey_Escape) {
                    event.filterAndAccept();
                    return true;
                }
            }
            return false;
        }
        if (event.isRelease()) {
            if (!recording_) return false;
            recording_ = false;
            kv_voice_stop(core_, false);
            status(ic, "…");
            event.filterAndAccept();
            return true;
        }
        if (recording_) {
            event.filterAndAccept();
            return true;
        }
        if (speaker_.isValid() && speaker_.get() != ic) {
            auto *old = speaker_.get();
            stopVoice(true);
            draw(old);
        }
        int fd = kv_voice_start(core_, session(ic), around(ic));
        if (fd < 0) return false;
        if (!kv_session_empty(session(ic))) choose(ic, kv_session_highlighted(session(ic)));
        speaker_ = ic->watch();
        recording_ = true;
        // One descriptor can only be watched once, so the old watch has to go first.
        voiceEvents_.reset();
        voiceEvents_ = instance_->eventLoop().addIOEvent(
            fd, fcitx::IOEventFlag::In, [this](fcitx::EventSourceIO *, int, fcitx::IOEventFlags) { return readVoice(); });
        // The first device buffers may still contain only startup silence.
        meter_ = "○ …";
        status(ic, meter_);
        event.filterAndAccept();
        return true;
    }

    void status(fcitx::InputContext *ic, const std::string &mark, const std::string &heard = {}) {
        auto &panel = ic->inputPanel();
        panel.reset();
        // A client or Fcitx can commit preedit on focus loss before our reset.
        // Only a final reply for the focused field may submit dictation.
        if (!heard.empty())
            show(ic, heard, {fcitx::TextFormatFlag::Underline, fcitx::TextFormatFlag::DontCommit});
        panel.setAuxUp(fcitx::Text(mark));
        ic->updatePreedit();
        ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
    }

    bool readVoice() {
        KvText raw{};
        while (auto kind = kv_voice_read(core_, &raw)) {
            auto text = str(raw);
            auto *ic = speaker_.get();
            if (ic && (!ic->hasFocus() || sensitive(ic->capabilityFlags()))) {
                stopVoice(true);
                ic = nullptr;
            }
            if (kind == KV_VOICE_METER) {
                if (ic && recording_) {
                    meter_ = text;
                    ic->inputPanel().setAuxUp(fcitx::Text(meter_));
                    ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
                }
                continue;
            }
            if (kind == KV_VOICE_PARTIAL) {
                if (ic && recording_) status(ic, meter_, text);
                continue;
            }
            recording_ = false;
            speaker_.unwatch();
            if (ic) {
                draw(ic);
                if (kind == KV_VOICE_FINAL && !text.empty()) {
                    kv_session_note(session(ic), {text.data(), text.size()}, around(ic));
                    ic->commitString(text);
                    kv_voice_committed(core_);
                } else if (kind == KV_VOICE_ERROR) {
                    status(ic, text);
                }
            }
            if (kind == KV_VOICE_CLOSED) {
                // This source is running, so it can only be switched off here. The next start
                // replaces it.
                voiceEvents_->setEnabled(false);
                return true;
            }
        }
        return true;
    }

    void stopVoice(bool cancel) {
        if (speaker_.isValid() || recording_) kv_voice_stop(core_, cancel);
        recording_ = false;
        speaker_.unwatch();
    }

    fcitx::Instance *instance_;
    XimPanel xim_;
    KvEngine *core_;
    fcitx::LambdaInputContextPropertyFactory<State> factory_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> privacy_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> focus_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> submit_;
    fcitx::TrackableObjectReference<fcitx::InputContext> suspended_;
    fcitx::TrackableObjectReference<fcitx::InputContext> speaker_;
    std::unique_ptr<fcitx::EventSourceIO> voiceEvents_;
    std::string meter_;
    bool recording_ = false;
};

void Word::select(fcitx::InputContext *ic) const {
    // A UI may keep a list alive after cancellation or a change of field.
    // The same index on a replacement list can refer to a different word.
    if (!ic || !ic->hasFocus()) return;
    auto current = ic->inputPanel().candidateList();
    if (current.get() == list_) engine_->choose(ic, index_);
}

class Factory final : public fcitx::AddonFactory {
    fcitx::AddonInstance *create(fcitx::AddonManager *manager) override { return new Engine(manager->instance()); }
};
} // namespace

fcitx::AddonFactory *kotovox_factory() {
    static Factory factory;
    return &factory;
}
