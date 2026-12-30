/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#include "dynarmic/common/spin_lock.h"
#include <sched.h>

namespace Dynarmic {

// Use the same acquire/release semantics as LDAXR/STLR without relying on
// event instructions that Android's ARM translation may not implement.
void SpinLock::Lock() {
    while (__atomic_exchange_n(&storage, 1, __ATOMIC_ACQUIRE)) {
        while (__atomic_load_n(&storage, __ATOMIC_RELAXED))
            sched_yield();
    }
}

void SpinLock::Unlock() {
    __atomic_store_n(&storage, 0, __ATOMIC_RELEASE);
}

}  // namespace Dynarmic
