#ifndef RUSTY_TEAMS_LOGIN_VISIBILITY_H
#define RUSTY_TEAMS_LOGIN_VISIBILITY_H

#include <stdbool.h>
#include <stdint.h>

// A sign-in can briefly redirect through Microsoft while renewing silently.
// Keep one pending timer for the entire identity navigation chain.
typedef struct {
    uint64_t generation;
    bool pending;
    bool dismissed;
    bool shown;
} LoginVisibility;

static inline bool login_visibility_enter(LoginVisibility *state) {
    if (state->pending) return false;
    state->pending = true;
    state->generation++;
    return true;
}

static inline void login_visibility_leave(LoginVisibility *state) {
    state->generation++;
    state->pending = false;
}

// Only a verified session permits another automatic prompt after a redirect loop.
static inline void login_visibility_confirm(LoginVisibility *state) {
    if (state->pending) return;
    state->dismissed = false;
    state->shown = false;
}

static inline bool login_visibility_show(LoginVisibility *state, uint64_t generation) {
    if (!state->pending || state->generation != generation || state->dismissed || state->shown)
        return false;
    state->shown = true;
    return true;
}

static inline void login_visibility_dismiss(LoginVisibility *state) {
    state->dismissed = true;
}

static inline bool login_visibility_requested(LoginVisibility *state) {
    if (!state->pending) return false;
    state->dismissed = false;
    state->shown = true;
    return true;
}

#endif
