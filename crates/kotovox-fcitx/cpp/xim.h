// Fcitx owns the X11 connection. Only borrow it while showing a new candidate
// panel. A normal GTK entry may already have a correctly placed child window.
#pragma once

#include "kotovox.h"
#include <fcitx/inputcontext.h>
#include <fcitx/instance.h>

// The frontend identity is available even on builds without XCB placement.
inline bool isXim(fcitx::InputContext *ic) { return ic->frontendName() == "xim"; }

#if defined(KOTOVOX_XCB) && !defined(FCITX_NO_XCB) && __has_include(<fcitx-module/xcb/xcb_public.h>)
#include <fcitx-module/xcb/xcb_public.h>
#include <fcitx-utils/misc.h>
#include <fcitx/addonmanager.h>
#include <sys/socket.h>
#include <utility>

namespace {
class XimPanel {
  public:
    void update(fcitx::Instance *instance, fcitx::InputContext *ic, bool visible) {
        if (!isXim(ic)) return;
        if (!visible || !ic->hasFocus()) {
            if (context_.get() == ic) clear();
            return;
        }
        if (context_.get() == ic) return;
        clear();
        context_ = ic->watch();
        source_ = ic->cursorRect();
        if (source_.width() || source_.height() || ic->scaleFactor() != 1 || !ic->focusGroup()) return;
        auto *xcb = instance->addonManager().addon("xcb");
        if (!xcb) return;
        // Registration visits existing connections synchronously. Never retain
        // a connection or subscribe to pointer events.
        auto visit = xcb->call<fcitx::IXCBModule::addConnectionCreatedCallback>(
            [&](const std::string &name, xcb_connection_t *conn, int screen, fcitx::FocusGroup *group) {
                if (group == ic->focusGroup()) locate(xcb, conn, name, screen);
            });
        if (!adjusted_) return;
        // Some clients repeat the original spot on every key release.
        changed_ = instance->watchEvent(
            fcitx::EventType::InputContextCursorRectChanged, fcitx::EventWatcherPhase::PreInputMethod, [this](fcitx::Event &base) {
                auto &event = static_cast<fcitx::CursorRectChangedEvent &>(base);
                auto *current = event.inputContext();
                if (context_.get() != current || !adjusted_ || current->cursorRect() == target_) return;
                if (current->cursorRect() == source_ && current->hasFocus() && current->scaleFactor() == 1)
                    current->setCursorRect(target_);
                else
                    adjusted_ = false;
            });
        ic->setCursorRect(target_);
    }

  private:
    void clear() {
        changed_.reset();
        auto *ic = context_.get();
        context_.unwatch();
        if (ic && adjusted_ && ic->cursorRect() == target_) ic->setCursorRect(source_);
        adjusted_ = false;
        source_ = target_ = fcitx::Rect();
    }

    void locate(fcitx::AddonInstance *xcb, xcb_connection_t *c, const std::string &name, int screen) {
        using fcitx::makeUniqueCPtr;
        // Never add network round trips to typing on a remote X display.
        sockaddr_storage peer{};
        socklen_t size = sizeof(peer);
        if (getpeername(xcb_get_file_descriptor(c), reinterpret_cast<sockaddr *>(&peer), &size) ||
            peer.ss_family != AF_UNIX) return;
        auto focus = makeUniqueCPtr(xcb_get_input_focus_reply(c, xcb_get_input_focus(c), nullptr));
        if (!focus || focus->focus <= XCB_INPUT_FOCUS_POINTER_ROOT) return;
        auto window = focus->focus;
        auto tree = makeUniqueCPtr(xcb_query_tree_reply(c, xcb_query_tree(c, window), nullptr));
        if (!tree || !tree->parent || tree->parent == tree->root) return;

        // Only a view filling its parent. Small subwindows already have a
        // physical origin close to the text, independent of toolkit scaling.
        auto childCookie = xcb_get_geometry(c, window);
        auto parentCookie = xcb_get_geometry(c, tree->parent);
        auto child = makeUniqueCPtr(xcb_get_geometry_reply(c, childCookie, nullptr));
        auto parent = makeUniqueCPtr(xcb_get_geometry_reply(c, parentCookie, nullptr));
        if (!child || !parent || child->x || child->y || child->width != parent->width ||
            child->height != parent->height) return;

        // XSettings uses one selection per screen and an 8-bit binary property.
        auto atom = [&](const std::string &key) { return xcb->call<fcitx::IXCBModule::atom>(name, key, true); };
        auto selection = atom("_XSETTINGS_S" + std::to_string(screen));
        auto settings = atom("_XSETTINGS_SETTINGS");
        if (!selection || !settings) return;
        auto owner = makeUniqueCPtr(xcb_get_selection_owner_reply(c, xcb_get_selection_owner(c, selection), nullptr));
        if (!owner || !owner->owner) return;
        // XCB counts 32-bit words. Bound the XSettings reply to 64 KiB.
        auto request = xcb_get_property(c, false, owner->owner, settings, settings, 0, 16384);
        auto property = makeUniqueCPtr(xcb_get_property_reply(c, request, nullptr));
        if (!property || property->format != 8 || property->type != settings || property->bytes_after) return;
        const auto *data = static_cast<const uint8_t *>(xcb_get_property_value(property.get()));
        auto scale = kv_xim_scale(data, property->value_len);
        if (scale <= 1) return;
        auto focusCookie = xcb_get_input_focus(c);
        auto pointerCookie = xcb_query_pointer(c, window);
        auto current = makeUniqueCPtr(xcb_get_input_focus_reply(c, focusCookie, nullptr));
        auto pointer = makeUniqueCPtr(xcb_query_pointer_reply(c, pointerCookie, nullptr));
        if (!current || current->focus != window || !pointer || !pointer->same_screen ||
            pointer->root != tree->root) return;
        int x = pointer->root_x - pointer->win_x, y = pointer->root_y - pointer->win_y;
        KvPoint spot{source_.left() - x, source_.top() - y};
        auto point = kv_xim_anchor(spot, {pointer->win_x, pointer->win_y}, {child->width, child->height}, scale);
        if (point.x == spot.x && point.y == spot.y) return;
        if (!std::in_range<int16_t>(x + point.x) || !std::in_range<int16_t>(y + point.y)) return;
        target_.setPosition(x + point.x, y + point.y).setSize(0, 0);
        adjusted_ = true;
    }

    fcitx::TrackableObjectReference<fcitx::InputContext> context_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> changed_;
    fcitx::Rect source_, target_;
    bool adjusted_ = false;
};
} // namespace
#else
namespace {
struct XimPanel {
    void update(fcitx::Instance *, fcitx::InputContext *, bool) {}
};
} // namespace
#endif
