// Functions implemented in Rust, see src/lib.rs. All text is UTF-8. Strings returned by a function
// stay valid until the next call for the same object. Only one thread may use an engine.
#pragma once

#include <cstddef>
#include <cstdint>
#include <fcitx/addonfactory.h>

extern "C" {
struct KvEngine;
struct KvSession;
struct KvText {
    const char *data;
    size_t size;
};
struct KvPoint {
    int32_t x;
    int32_t y;
};
// XSettings is a bounded binary property. Points are in window coordinates.
int32_t kv_xim_scale(const uint8_t *data, size_t size);
KvPoint kv_xim_anchor(KvPoint reported, KvPoint pointer, KvPoint extent, int32_t scale);
enum KvAround : uint32_t { KV_KNOWN = 0, KV_UNKNOWN = 1, KV_PRIVATE = 2, KV_TRANSIENT = 3 };
struct KvField {
    KvAround kind;
    KvText before;
    KvText after;
};
enum KvVoice : uint32_t { KV_VOICE_NONE = 0, KV_VOICE_PARTIAL = 1, KV_VOICE_FINAL = 2, KV_VOICE_ERROR = 3, KV_VOICE_CLOSED = 4, KV_VOICE_METER = 5 };

KvEngine *kv_engine_new();
void kv_engine_free(KvEngine *);
// Empty if ready, otherwise what is missing.
KvText kv_engine_problem(KvEngine *);
// Reads changed settings and word lists, and writes remembered choices.
void kv_engine_refresh(KvEngine *);
uint32_t kv_engine_page(const KvEngine *);

KvSession *kv_session_new(const KvEngine *);
void kv_session_free(KvSession *);
void kv_session_reset(KvSession *, bool forget_context);
void kv_session_private(KvEngine *, KvSession *);
bool kv_session_suspend(KvEngine *, KvSession *, KvField);

// Returns whether the key was used. Call kv_session_commit afterwards.
bool kv_session_key(KvEngine *, KvSession *, uint32_t keysym, uint32_t states, KvField);
void kv_session_choose(KvEngine *, KvSession *, uint32_t index, KvField);
KvText kv_session_commit(KvSession *);
KvText kv_session_preedit(KvSession *);
bool kv_session_empty(const KvSession *);
uint32_t kv_session_count(const KvSession *);
uint32_t kv_session_highlighted(const KvSession *);
KvText kv_session_candidate(const KvSession *, uint32_t index);
// The snapshot precedes commitString, which may invalidate it.
void kv_session_note(KvSession *, KvText, KvField);

// Voice input runs in its own process. Returns a descriptor to watch, or -1.
int kv_voice_start(KvEngine *, KvSession *, KvField);
void kv_voice_committed(KvEngine *);
void kv_voice_stop(KvEngine *, bool cancel);
// Reads one event, if there is one.
KvVoice kv_voice_read(KvEngine *, KvText *text);

fcitx::AddonFactory *kotovox_factory();
}
