/*
 * Stackful guest-thread contexts for the ARM64 experimental runtime.
 *
 * The emulator has one guest CPU and one address space, but guest pthreads
 * need independent host call stacks so a thread can block deep inside an HLE
 * call and later resume without unwinding the Rust frames of the other thread.
 * A tiny ucontext wrapper is enough on the macOS host; other hosts build the
 * same ABI as inert stubs so the crate still links.
 */
// Must be defined before any system header: macOS <sys/ucontext.h> only puts
// the machine context storage inside ucontext_t when _XOPEN_SOURCE is active,
// and libc's getcontext/makecontext write that full 880-byte layout.
#if defined(__APPLE__)
#define _XOPEN_SOURCE 700
#endif

#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>

#if defined(__APPLE__)
#include <ucontext.h>

struct PomeHLEContext {
  ucontext_t ctx;
  void *stack;
  std::size_t stack_size;
  void (*entry)(void *);
  void *arg;
  bool is_fiber;
};

/* Darwin's makecontext() passes variadic arguments as 32-bit ints, so a
   pointer argument is truncated to its low 32 bits. Pass the context pointer
   as two int halves and rebuild it here. */
static void pomehle_fiber_trampoline(int low, int high) {
  uintptr_t raw = static_cast<uintptr_t>(static_cast<uint32_t>(low)) |
                  (static_cast<uintptr_t>(static_cast<uint32_t>(high)) << 32);
  auto *context = reinterpret_cast<PomeHLEContext *>(raw);
  if (std::getenv("POMEHLE_ARM64_THREAD_TRACE")) {
    std::fprintf(stderr, "[fiber] trampoline ctx=%p entry=%p arg=%p sp=%p\n",
                 (void *)context, (void *)context->entry, context->arg,
                 (void *)&raw);
  }
  context->entry(context->arg);
  /* A guest-thread entry always yields to the scheduler before returning.
     If it ever does return, park here rather than corrupting the host stack. */
  for (;;) {
    // Do not spin: swap back to the scheduler through the saved pointer is not
    // available here, so aborting is safer than pretending the thread exited.
    std::abort();
  }
}

extern "C" {

void *PomeHLE_ctx_new_host() {
  auto *context =
      static_cast<PomeHLEContext *>(std::calloc(1, sizeof(PomeHLEContext)));
  if (context == nullptr)
    return nullptr;
  context->is_fiber = false;
  return context;
}

void *PomeHLE_ctx_new_fiber(std::size_t stack_size, void (*entry)(void *),
                            void *arg) {
  if (entry == nullptr)
    return nullptr;
  auto *context =
      static_cast<PomeHLEContext *>(std::calloc(1, sizeof(PomeHLEContext)));
  if (context == nullptr)
    return nullptr;
  void *stack = std::malloc(stack_size == 0 ? (1u << 20) : stack_size);
  if (stack == nullptr) {
    std::free(context);
    return nullptr;
  }
  if (getcontext(&context->ctx) != 0) {
    std::free(stack);
    std::free(context);
    return nullptr;
  }
  const std::size_t size = stack_size == 0 ? (1u << 20) : stack_size;
  context->stack = stack;
  context->stack_size = size;
  context->ctx.uc_stack.ss_sp = stack;
  context->ctx.uc_stack.ss_size = size;
  context->ctx.uc_link = nullptr;
  context->entry = entry;
  context->arg = arg;
  context->is_fiber = true;
  uintptr_t raw = reinterpret_cast<uintptr_t>(context);
  if (std::getenv("POMEHLE_ARM64_THREAD_TRACE")) {
    std::fprintf(stderr,
                 "[fiber] new_fiber ctx=%p entry=%p arg=%p stack=%p..%p\n",
                 (void *)context, (void *)entry, arg, stack,
                 (char *)stack + (stack_size == 0 ? (1u << 20) : stack_size));
  }
  makecontext(&context->ctx,
              reinterpret_cast<void (*)()>(pomehle_fiber_trampoline), 2,
              static_cast<int>(static_cast<uint32_t>(raw)),
              static_cast<int>(static_cast<uint32_t>(raw >> 32)));
  if (std::getenv("POMEHLE_ARM64_THREAD_TRACE")) {
    auto *mc = context->ctx.uc_mcontext;
    std::fprintf(stderr,
                 "[fiber] after makecontext ctx=%p uc_mc=%p pc=%llx sp=%llx "
                 "lr=%llx x0=%llx x1=%llx\n",
                 (void *)context, (void *)mc, (unsigned long long)mc->__ss.__pc,
                 (unsigned long long)mc->__ss.__sp,
                 (unsigned long long)mc->__ss.__lr,
                 (unsigned long long)mc->__ss.__x[0],
                 (unsigned long long)mc->__ss.__x[1]);
  }
  return context;
}

void PomeHLE_ctx_free(void *raw) {
  if (raw == nullptr)
    return;
  auto *context = static_cast<PomeHLEContext *>(raw);
  if (context->is_fiber && context->stack != nullptr) {
    // swapcontext() rewrites ucontext_t fields in place when saving the
    // current stack; free the allocation recorded at creation instead.
    std::free(context->stack);
    context->stack = nullptr;
  }
  std::free(context);
}

int PomeHLE_ctx_swap(void *from, void *to) {
  if (from == nullptr || to == nullptr)
    return -1;
  auto *from_context = static_cast<PomeHLEContext *>(from);
  auto *to_context = static_cast<PomeHLEContext *>(to);
  return swapcontext(&from_context->ctx, &to_context->ctx);
}

/* Metal blit copyFromBuffer has two 24-byte structs (MTLSize/MTLOrigin)
   passed by reference plus scalar arguments beyond x7 on the stack. Let the
   C++ compiler lay out the call according to AAPCS64 instead of hand-rolling
   a variadic objc_msgSend invocation from Rust. */
struct PomeHLEMtlSize {
  uint64_t width, height, depth;
};
struct PomeHLEMtlOrigin {
  uint64_t x, y, z;
};
typedef uint64_t (*PomeHLEBlitCopyFn)(uint64_t, uint64_t, uint64_t, uint64_t,
                                      uint64_t, uint64_t, PomeHLEMtlSize,
                                      uint64_t, uint64_t, uint64_t,
                                      PomeHLEMtlOrigin, uint64_t);

uint64_t PomeHLE_metal_blit_copy_from_buffer(
    uint64_t msg_send_addr, uint64_t self, uint64_t sel, uint64_t source_buffer,
    uint64_t source_offset, uint64_t source_bytes_per_row,
    uint64_t source_bytes_per_image, const uint64_t *source_size,
    uint64_t to_texture, uint64_t destination_slice, uint64_t destination_level,
    const uint64_t *destination_origin, uint64_t options) {
  PomeHLEMtlSize size{source_size[0], source_size[1], source_size[2]};
  PomeHLEMtlOrigin origin{destination_origin[0], destination_origin[1],
                          destination_origin[2]};
  auto fn = reinterpret_cast<PomeHLEBlitCopyFn>(msg_send_addr);
  return fn(self, sel, source_buffer, source_offset, source_bytes_per_row,
            source_bytes_per_image, size, to_texture, destination_slice,
            destination_level, origin, options);
}

typedef uint64_t (*PomeHLEBlitCopyTexToBufFn)(
    uint64_t, uint64_t, uint64_t source_texture, uint64_t source_slice,
    uint64_t source_level, PomeHLEMtlOrigin source_origin,
    PomeHLEMtlSize source_size, uint64_t to_buffer, uint64_t destination_offset,
    uint64_t destination_bytes_per_row, uint64_t destination_bytes_per_image);

uint64_t PomeHLE_metal_blit_copy_from_texture_to_buffer(
    uint64_t msg_send_addr, uint64_t self, uint64_t sel,
    uint64_t source_texture, uint64_t source_slice, uint64_t source_level,
    const uint64_t *source_origin, const uint64_t *source_size,
    uint64_t to_buffer, uint64_t destination_offset,
    uint64_t destination_bytes_per_row, uint64_t destination_bytes_per_image) {
  PomeHLEMtlOrigin origin{source_origin[0], source_origin[1], source_origin[2]};
  PomeHLEMtlSize size{source_size[0], source_size[1], source_size[2]};
  auto fn = reinterpret_cast<PomeHLEBlitCopyTexToBufFn>(msg_send_addr);
  return fn(self, sel, source_texture, source_slice, source_level, origin, size,
            to_buffer, destination_offset, destination_bytes_per_row,
            destination_bytes_per_image);
}

} // extern "C"

#elif defined(__ANDROID__) && defined(__aarch64__)

/*
 * Android's bionic does not provide getcontext()/makecontext()/swapcontext().
 * Implement the same tiny fiber ABI with a hand-written AArch64 context
 * switch: save/restore the AAPCS64 callee-saved GPRs and the low halves of
 * v8-v15 on the fiber's own stack, and swap the stack pointer.
 */
#include <sys/mman.h>
#include <unistd.h>

struct PomeHLEContext {
  uint64_t sp; /* points at the 160-byte saved-register frame on our stack */
  void *stack;
  size_t stack_size;
  void (*entry)(void *);
  void *arg;
  bool is_fiber;
};

extern "C" void pomehle_ctx_switch_asm(void **from_sp_out, uint64_t to_sp)
    __attribute__((naked));
asm(".text\n"
    ".global pomehle_ctx_switch_asm\n"
    ".type pomehle_ctx_switch_asm, %function\n"
    "pomehle_ctx_switch_asm:\n"
    "  sub sp, sp, #160\n"
    "  stp x19, x20, [sp, #0]\n"
    "  stp x21, x22, [sp, #16]\n"
    "  stp x23, x24, [sp, #32]\n"
    "  stp x25, x26, [sp, #48]\n"
    "  stp x27, x28, [sp, #64]\n"
    "  stp x29, x30, [sp, #80]\n"
    "  stp d8, d9, [sp, #96]\n"
    "  stp d10, d11, [sp, #112]\n"
    "  stp d12, d13, [sp, #128]\n"
    "  stp d14, d15, [sp, #144]\n"
    "  mov x2, sp\n"
    "  str x2, [x0]\n"
    "  mov sp, x1\n"
    "  ldp x19, x20, [sp, #0]\n"
    "  ldp x21, x22, [sp, #16]\n"
    "  ldp x23, x24, [sp, #32]\n"
    "  ldp x25, x26, [sp, #48]\n"
    "  ldp x27, x28, [sp, #64]\n"
    "  ldp x29, x30, [sp, #80]\n"
    "  ldp d8, d9, [sp, #96]\n"
    "  ldp d10, d11, [sp, #112]\n"
    "  ldp d12, d13, [sp, #128]\n"
    "  ldp d14, d15, [sp, #144]\n"
    "  add sp, sp, #160\n"
    "  mov x0, #0\n"
    "  ret\n"
    ".size pomehle_ctx_switch_asm, .-pomehle_ctx_switch_asm\n");

extern "C" __attribute__((used)) void
pomehle_fiber_start_c(PomeHLEContext *context) {
  if (std::getenv("POMEHLE_ARM64_THREAD_TRACE")) {
    std::fprintf(stderr, "[fiber] trampoline ctx=%p entry=%p arg=%p\n",
                 (void *)context, (void *)context->entry, context->arg);
  }
  context->entry(context->arg);
  for (;;) {
    std::abort();
  }
}

extern "C" void pomehle_fiber_start_asm() __attribute__((naked));
asm(".text\n"
    ".global pomehle_fiber_start_asm\n"
    ".type pomehle_fiber_start_asm, %function\n"
    "pomehle_fiber_start_asm:\n"
    "  mov x0, x20\n"
    "  bl pomehle_fiber_start_c\n"
    "  brk #0\n"
    ".size pomehle_fiber_start_asm, .-pomehle_fiber_start_asm\n");

extern "C" {

void *PomeHLE_ctx_new_host() {
  auto *context =
      static_cast<PomeHLEContext *>(std::calloc(1, sizeof(PomeHLEContext)));
  if (context == nullptr)
    return nullptr;
  context->is_fiber = false;
  return context;
}

void *PomeHLE_ctx_new_fiber(std::size_t stack_size, void (*entry)(void *),
                            void *arg) {
  if (entry == nullptr)
    return nullptr;
  const std::size_t size = stack_size == 0 ? (1u << 20) : stack_size;
  auto *context =
      static_cast<PomeHLEContext *>(std::calloc(1, sizeof(PomeHLEContext)));
  if (context == nullptr)
    return nullptr;
  void *stack = std::malloc(size);
  if (stack == nullptr) {
    std::free(context);
    return nullptr;
  }
  context->stack = stack;
  context->stack_size = size;
  context->entry = entry;
  context->arg = arg;
  context->is_fiber = true;
  uintptr_t top =
      (reinterpret_cast<uintptr_t>(stack) + size) & ~static_cast<uintptr_t>(15);
  uint64_t *frame = reinterpret_cast<uint64_t *>(top - 160);
  std::memset(frame, 0, 160);
  /* x20 carries the context pointer to pomehle_fiber_start_asm; x30 returns
     into it directly (no valid caller frame exists). */
  frame[20 - 19] = reinterpret_cast<uintptr_t>(context);
  frame[30 - 19] = reinterpret_cast<uintptr_t>(&pomehle_fiber_start_asm);
  context->sp = reinterpret_cast<uintptr_t>(frame);
  if (std::getenv("POMEHLE_ARM64_THREAD_TRACE")) {
    std::fprintf(
        stderr, "[fiber] new_fiber ctx=%p entry=%p arg=%p stack=%p..%p\n",
        (void *)context, (void *)entry, arg, stack, (char *)stack + size);
  }
  return context;
}

void PomeHLE_ctx_free(void *raw) {
  if (raw == nullptr)
    return;
  auto *context = static_cast<PomeHLEContext *>(raw);
  if (context->is_fiber && context->stack != nullptr) {
    std::free(context->stack);
    context->stack = nullptr;
  }
  std::free(context);
}

int PomeHLE_ctx_swap(void *from, void *to) {
  if (from == nullptr || to == nullptr)
    return -1;
  auto *from_context = static_cast<PomeHLEContext *>(from);
  auto *to_context = static_cast<PomeHLEContext *>(to);
  pomehle_ctx_switch_asm(reinterpret_cast<void **>(&from_context->sp),
                         to_context->sp);
  return 0;
}

/* Metal blit copy helper: same AAPCS64 wrapper as the Apple branch. */
struct PomeHLEMtlSize {
  uint64_t width, height, depth;
};
struct PomeHLEMtlOrigin {
  uint64_t x, y, z;
};
typedef uint64_t (*PomeHLEBlitCopyFn)(uint64_t, uint64_t, uint64_t, uint64_t,
                                      uint64_t, uint64_t, PomeHLEMtlSize,
                                      uint64_t, uint64_t, uint64_t,
                                      PomeHLEMtlOrigin, uint64_t);

uint64_t PomeHLE_metal_blit_copy_from_buffer(
    uint64_t msg_send_addr, uint64_t self, uint64_t sel, uint64_t source_buffer,
    uint64_t source_offset, uint64_t source_bytes_per_row,
    uint64_t source_bytes_per_image, const uint64_t *source_size,
    uint64_t to_texture, uint64_t destination_slice, uint64_t destination_level,
    const uint64_t *destination_origin, uint64_t options) {
  PomeHLEMtlSize size{source_size[0], source_size[1], source_size[2]};
  PomeHLEMtlOrigin origin{destination_origin[0], destination_origin[1],
                          destination_origin[2]};
  auto fn = reinterpret_cast<PomeHLEBlitCopyFn>(msg_send_addr);
  return fn(self, sel, source_buffer, source_offset, source_bytes_per_row,
            source_bytes_per_image, size, to_texture, destination_slice,
            destination_level, origin, options);
}

typedef uint64_t (*PomeHLEBlitCopyTexToBufFn)(
    uint64_t, uint64_t, uint64_t source_texture, uint64_t source_slice,
    uint64_t source_level, PomeHLEMtlOrigin source_origin,
    PomeHLEMtlSize source_size, uint64_t to_buffer, uint64_t destination_offset,
    uint64_t destination_bytes_per_row, uint64_t destination_bytes_per_image);

uint64_t PomeHLE_metal_blit_copy_from_texture_to_buffer(
    uint64_t msg_send_addr, uint64_t self, uint64_t sel,
    uint64_t source_texture, uint64_t source_slice, uint64_t source_level,
    const uint64_t *source_origin, const uint64_t *source_size,
    uint64_t to_buffer, uint64_t destination_offset,
    uint64_t destination_bytes_per_row, uint64_t destination_bytes_per_image) {
  PomeHLEMtlOrigin origin{source_origin[0], source_origin[1], source_origin[2]};
  PomeHLEMtlSize size{source_size[0], source_size[1], source_size[2]};
  auto fn = reinterpret_cast<PomeHLEBlitCopyTexToBufFn>(msg_send_addr);
  return fn(self, sel, source_texture, source_slice, source_level, origin, size,
            to_buffer, destination_offset, destination_bytes_per_row,
            destination_bytes_per_image);
}

} // extern "C"

#else

extern "C" {

void *PomeHLE_ctx_new_host() { return nullptr; }
void *PomeHLE_ctx_new_fiber(std::size_t, void (*)(void *), void *) {
  return nullptr;
}
void PomeHLE_ctx_free(void *) {}
int PomeHLE_ctx_swap(void *, void *) { return -1; }

} // extern "C"

#endif