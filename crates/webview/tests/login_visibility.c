#include "../src/login_visibility.h"
#include <assert.h>

int main(void) {
    LoginVisibility state = {0};

    // A silent redirect that returns to Teams cancels the pending window.
    assert(login_visibility_enter(&state));
    uint64_t first = state.generation;
    login_visibility_leave(&state);
    assert(!login_visibility_show(&state, first));

    // Redirects within the identity provider do not restart the timer.
    assert(login_visibility_enter(&state));
    uint64_t second = state.generation;
    assert(!login_visibility_enter(&state));
    assert(login_visibility_show(&state, second));
    assert(!login_visibility_show(&state, second));

    // Closing a sign-in window does not cause another activation for that chain.
    login_visibility_dismiss(&state);
    assert(!login_visibility_enter(&state));
    assert(!login_visibility_show(&state, second));

    // Redirects through Teams do not prove authentication or permit another prompt.
    login_visibility_leave(&state);
    assert(login_visibility_enter(&state));
    assert(!login_visibility_show(&state, second));
    assert(!login_visibility_show(&state, state.generation));
    // The user can explicitly reopen the window even after dismissing it.
    assert(login_visibility_requested(&state));
    assert(!login_visibility_show(&state, state.generation));
    // Confirmation while still on the identity page must not reset the latch.
    login_visibility_confirm(&state);
    assert(state.shown);
    login_visibility_leave(&state);
    login_visibility_confirm(&state);
    // A verified session allows a future genuine sign-in challenge.
    assert(login_visibility_enter(&state));
    login_visibility_dismiss(&state);
    assert(!login_visibility_show(&state, state.generation));
    assert(login_visibility_requested(&state));
    login_visibility_leave(&state);
    assert(!login_visibility_requested(&state));
    return 0;
}
