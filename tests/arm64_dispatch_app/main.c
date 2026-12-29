// Guest-side ABI test for libdispatch semaphore primitives on iOS ARM64.
// Compiled with the real iOS ARM64 SDK so the imports resolve through the
// experimental ARM64 dyld/HLE path instead of a host libdispatch.
//
// Covers: negative-count creation failure, zero/non-zero initial counts,
// signal -> wait ordering, timeout on an empty wait, independence of distinct
// semaphores, and 64-bit `long` count arguments.

#include <stdint.h>

typedef void *dispatch_semaphore_t;
typedef uint64_t dispatch_time_t;

extern uint64_t mach_absolute_time(void);
extern dispatch_time_t dispatch_time(dispatch_time_t base, int64_t delta);
extern dispatch_semaphore_t dispatch_semaphore_create(long value);
extern long dispatch_semaphore_signal(dispatch_semaphore_t dsema);
extern long dispatch_semaphore_wait(dispatch_semaphore_t dsema,
                                    dispatch_time_t timeout);
typedef void (^PomeDispatchBlock)(void);
extern void *dispatch_get_global_queue(long identifier, unsigned long flags);
extern void dispatch_async(void *queue, PomeDispatchBlock block);

#define DISPATCH_TIME_NOW ((dispatch_time_t)0)
#define DISPATCH_TIME_FOREVER ((dispatch_time_t)~0ull)

int main(void) {
    // Negative initial counts must return NULL, not a usable object.
    if (dispatch_semaphore_create(-1) != 0) return 10;
    if (dispatch_semaphore_create((long)0x8000000000000000ULL) != 0) return 11;

    dispatch_semaphore_t s = dispatch_semaphore_create(0);
    if (s == 0) return 12;

    // Empty semaphore with NOW times out (non-zero); signal-then-wait succeeds.
    if (dispatch_semaphore_wait(s, DISPATCH_TIME_NOW) == 0) return 13;
    if (dispatch_semaphore_signal(s) != 0) return 14;
    if (dispatch_semaphore_wait(s, DISPATCH_TIME_NOW) != 0) return 15;
    if (dispatch_semaphore_wait(s, DISPATCH_TIME_NOW) == 0) return 16;

    if (dispatch_semaphore_signal(s) != 0) return 17;
    if (dispatch_semaphore_wait(s, DISPATCH_TIME_FOREVER) != 0) return 18;

    // A 64-bit initial count must survive the guest ABI and decrement per wait.
    dispatch_semaphore_t big = dispatch_semaphore_create(0x100000001L);
    if (big == 0) return 20;
    if (big == s) return 21;
    if (dispatch_semaphore_wait(big, DISPATCH_TIME_FOREVER) != 0) return 22;
    if (dispatch_semaphore_wait(big, DISPATCH_TIME_NOW) != 0) return 23;
    if (dispatch_semaphore_wait(big, DISPATCH_TIME_NOW) != 0) return 24;
    if (dispatch_semaphore_signal(big) != 0) return 25;
    if (dispatch_semaphore_wait(big, DISPATCH_TIME_FOREVER) != 0) return 26;

    // Distinct semaphore objects keep independent counters.
    if (dispatch_semaphore_wait(s, DISPATCH_TIME_NOW) == 0) return 27;
    dispatch_semaphore_t s2 = dispatch_semaphore_create(2);
    if (s2 == 0 || s2 == s || s2 == big) return 28;
    if (dispatch_semaphore_wait(s2, DISPATCH_TIME_FOREVER) != 0) return 29;
    if (dispatch_semaphore_wait(s2, DISPATCH_TIME_FOREVER) != 0) return 30;
    if (dispatch_semaphore_wait(s2, DISPATCH_TIME_NOW) == 0) return 31;
    if (dispatch_semaphore_signal(s2) != 0) return 32;

    // Indefinite wait on this single-CPU prototype must run queued async work
    // that can signal the semaphore instead of deadlocking the host.
    dispatch_semaphore_t async_s = dispatch_semaphore_create(0);
    if (async_s == 0) return 40;
    void *queue = dispatch_get_global_queue(0, 0);
    if (queue == 0) return 41;
    dispatch_async(queue, ^{
        dispatch_semaphore_signal(async_s);
    });
    if (dispatch_semaphore_wait(async_s, DISPATCH_TIME_FOREVER) != 0) return 42;
    if (dispatch_semaphore_wait(async_s, DISPATCH_TIME_NOW) == 0) return 43;

    // A finite wait must not expire at the first 16 ms work-queue poll.
    dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, 35000000);
    if (dispatch_semaphore_wait(async_s, deadline) == 0) return 44;
    if (mach_absolute_time() < deadline) return 45;
    return 0;
}
