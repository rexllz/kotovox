// A real Fcitx input context, without a desktop, display server or keyboard.
#include <fcitx-utils/event.h>
#include <fcitx-utils/keysym.h>
#include <fcitx/addonmanager.h>
#include <fcitx/candidatelist.h>
#include <fcitx/event.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <cstdlib>
#include <iostream>
#include <stdexcept>
#include <string>

void check(bool ok, const char *what) {
    if (!ok) throw std::runtime_error(what);
}

class Entry final : public fcitx::InputContext {
  public:
    Entry(fcitx::Instance &instance, const char *name)
        : InputContext(instance.inputContextManager()), name_(name) {
        created();
        focusIn();
        instance.setCurrentInputMethod(this, "kotovox", false);
        check(instance.inputMethod(this) == "kotovox", "plugin not selected");
    }
    ~Entry() override { destroy(); }
    const char *frontend() const override { return name_; }
    void commitStringImpl(const std::string &text) override { submitted += text; }
    void deleteSurroundingTextImpl(int, unsigned) override {}
    void forwardKeyImpl(const fcitx::ForwardKeyEvent &) override {}
    void updatePreeditImpl() override {}

    bool send(fcitx::KeySym sym) {
        fcitx::KeyEvent event(this, fcitx::Key(sym));
        const bool used = keyEvent(event);
        fcitx::KeyEvent release(this, fcitx::Key(sym), true);
        keyEvent(release);
        return used;
    }

    auto letters(const std::string &keys) {
        for (char c : keys) check(send(static_cast<fcitx::KeySym>(c)), "letters bypassed plugin");
        auto list = inputPanel().candidateList();
        check(list && list->size() != 0, "no candidates");
        return list;
    }
    std::string submitted;

  private:
    const char *name_;
};

// The plugin starts this fixture again without arguments. Reply only to a
// transient request with no field contents, personal hints or storage grant.
int preview() {
    std::string line;
    for (const char *expected : {"before\t", "transient", "start"}) {
        if (!std::getline(std::cin, line) || line != expected) return 1;
    }
    std::cout << "partial\tdraft" << std::endl;
    std::getline(std::cin, line);
    return 0;
}

int main(int argc, char **argv) {
    if (argc == 1) {
        const char *helper = std::getenv("KOTOVOX_VOICE");
        return helper && std::string(helper) == argv[0] ? preview() : 1;
    }
    try {
        check(setenv("KOTOVOX_VOICE", argv[0], 1) == 0, "could not select test helper");
        fcitx::Instance instance(argc, argv);
        instance.addonManager().registerDefaultLoader(nullptr);
        instance.initialize();
        Entry e(instance, "example");

        // Retain the old list just as an asynchronous panel can do.
        auto past = e.letters("nihao");
        check(e.send(FcitxKey_Escape), "cancel failed");
        auto current = e.letters("zhongguo");
        past->candidate(0).select(&e);
        check(e.submitted.empty(), "old candidate selected from new list");
        current->candidate(0).select(&e);
        check(e.submitted == "中国", "current candidate failed");

        for (auto flag : {fcitx::CapabilityFlag::Password, fcitx::CapabilityFlag::Sensitive}) {
            e.submitted.clear();
            auto list = e.letters("nihao");
            check(e.submitted.empty(), "letters committed too early");
            e.setCapabilityFlags(flag);
            check(e.submitted.empty(), "commit on private transition");
            check(!e.inputPanel().candidateList(), "private field kept candidates");
            list->candidate(0).select(&e);
            check(e.submitted.empty(), "late click in private field");
            check(!e.send(FcitxKey_a) && e.submitted.empty(), "private field intercepted input");
            e.setCapabilityFlags(fcitx::CapabilityFlags{});
        }
        auto personal = e.letters("nihao");
        check(personal->candidate(0).text().toString() == "泥号", "missing personal spelling");
        e.focusOut();
        personal->candidate(0).select(&e);
        check(e.submitted.empty(), "commit after focus loss");

        // Same installed dictionary, no personal spelling on the transient frontend.
        Entry xim(instance, "xim");
        auto plain = xim.letters("nihao");
        personal->candidate(0).select(&xim);
        check(xim.submitted.empty(), "candidate crossed fields");
        plain->candidate(0).select(&xim);
        check(xim.submitted == "你好", "XIM used personal spelling");

        // Both Fcitx and some clients can submit preedit before deactivate.
        // A partial transcript must stay visible but never be submittable.
        xim.submitted.clear();
        xim.setCapabilityFlags(fcitx::CapabilityFlag::Preedit);
        fcitx::KeyEvent hold(&xim, fcitx::Key(FcitxKey_Alt_R));
        check(xim.keyEvent(hold), "voice key failed");
        auto &loop = instance.eventLoop();
        auto deadline = loop.addTimeEvent(
            CLOCK_MONOTONIC, fcitx::now(CLOCK_MONOTONIC) + 5'000'000, 0,
            [&](auto *, auto) { loop.exit(); return false; });
        auto watch = loop.addPostEvent([&](auto *) {
            if (!xim.inputPanel().clientPreedit().empty()) loop.exit();
            return true;
        });
        loop.exec();
        const auto &draft = xim.inputPanel().clientPreedit();
        check(draft.toString() == "draft", "missing transient preview");
        check(draft.toStringForCommit().empty(), "client could commit a preview");
        xim.focusOut();
        check(xim.submitted.empty(), "server committed a preview");
    } catch (const std::exception &error) {
        std::cerr << error.what() << '\n';
        return 1;
    }
}
