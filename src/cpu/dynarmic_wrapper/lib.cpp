/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <limits>

#include "dynarmic/interface/A32/a32.h"
#include "dynarmic/interface/A32/config.h"
#include "dynarmic/interface/A32/coprocessor.h"
#include "dynarmic/interface/exclusive_monitor.h"

namespace PomeHLE::cpu {

using VAddr = std::uint32_t;

// Types and functions defined in Rust
extern "C" {
struct PomeHLE_Mem;
#define DECLARE_MEMORY_CALLBACKS(N, T)                                         \
  T PomeHLE_cpu_read_u##N(PomeHLE_Mem *, VAddr, bool *error);                  \
  bool PomeHLE_cpu_write_u##N(PomeHLE_Mem *, VAddr, T);                        \
  bool PomeHLE_cpu_strex_u##N(PomeHLE_Mem *, VAddr, T value, T expected,       \
                              bool *error);
DECLARE_MEMORY_CALLBACKS(8, std::uint8_t)
DECLARE_MEMORY_CALLBACKS(16, std::uint16_t)
DECLARE_MEMORY_CALLBACKS(32, std::uint32_t)
DECLARE_MEMORY_CALLBACKS(64, std::uint64_t)
#undef DECLARE_MEMORY_CALLBACKS

struct PomeHLE_DynarmicContext {
  std::array<std::uint32_t, 16> regs;
  std::array<std::uint32_t, 64> extregs;
  std::uint32_t cpsr;
  std::uint32_t fpscr;
};
}

const auto HaltReasonSvc = Dynarmic::HaltReason::UserDefined1;
const auto HaltReasonUndefinedInstruction = Dynarmic::HaltReason::UserDefined2;
const auto HaltReasonBreakpoint = Dynarmic::HaltReason::UserDefined3;

class Environment final : public Dynarmic::A32::UserCallbacks {
public:
  Dynarmic::A32::Jit *cpu = nullptr;
  PomeHLE_Mem *mem = nullptr;
  std::uint64_t ticks_remaining;
  uint32_t halting_svc;

private:
  void check_memory_error(bool error) {
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }

#define MEMORY_CALLBACKS(N, T)                                                 \
  T MemoryRead##N(VAddr addr) override {                                       \
    bool error;                                                                \
    auto value = PomeHLE_cpu_read_u##N(mem, addr, &error);                     \
    check_memory_error(error);                                                 \
    return value;                                                              \
  }                                                                            \
  void MemoryWrite##N(VAddr addr, T value) override {                          \
    check_memory_error(PomeHLE_cpu_write_u##N(mem, addr, value));              \
  }                                                                            \
  bool MemoryWriteExclusive##N(VAddr addr, T value, T expected) override {     \
    bool error;                                                                \
    bool stored = PomeHLE_cpu_strex_u##N(mem, addr, value, expected, &error);  \
    check_memory_error(error);                                                 \
    return stored;                                                             \
  }
  MEMORY_CALLBACKS(8, std::uint8_t)
  MEMORY_CALLBACKS(16, std::uint16_t)
  MEMORY_CALLBACKS(32, std::uint32_t)
  MEMORY_CALLBACKS(64, std::uint64_t)
#undef MEMORY_CALLBACKS

  std::optional<std::uint32_t> MemoryReadCode(VAddr vaddr) override {
    bool error;
    auto value = PomeHLE_cpu_read_u32(mem, vaddr, &error);
    if (error) {
      return std::nullopt;
    } else {
      return value;
    }
  }

  void InterpreterFallback(std::uint32_t, size_t) override {
    abort(); // TODO
  }
  void CallSVC(std::uint32_t svc) override {
    halting_svc = svc;
    cpu->HaltExecution(HaltReasonSvc);
  }
  void ExceptionRaised(VAddr pc, Dynarmic::A32::Exception exception) override {
    // MemoryReadCode returned nullopt
    if (exception == Dynarmic::A32::Exception::NoExecuteFault) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    } else if (exception == Dynarmic::A32::Exception::UndefinedInstruction ||
               exception ==
                   Dynarmic::A32::Exception::UnpredictableInstruction ||
               exception == Dynarmic::A32::Exception::DecodeError) {
      cpu->HaltExecution(HaltReasonUndefinedInstruction);
    } else if (exception == Dynarmic::A32::Exception::Breakpoint) {
      cpu->HaltExecution(HaltReasonBreakpoint);
    } else {
      auto regs = cpu->Regs();
      std::uint32_t word = MemoryRead32(pc & ~3u);
      std::fprintf(stderr,
                   "ExceptionRaised: unexpected exception %u at %x (word=%08x "
                   "cpsr=%08x lr=%x sp=%x r0=%x r1=%x r2=%x r3=%x)\n",
                   unsigned(exception), pc, word, cpu->Cpsr(), regs[14],
                   regs[13], regs[0], regs[1], regs[2], regs[3]);
      abort();
    }
  }
  void AddTicks(std::uint64_t ticks) override {
    if (ticks > ticks_remaining) {
      ticks_remaining = 0;
      return;
    }
    ticks_remaining -= ticks;
  }
  std::uint64_t GetTicksRemaining() override { return ticks_remaining; }
};

class ArmDynarmicCP15 : public Dynarmic::A32::Coprocessor {
  std::uint32_t addr = 0;

public:
  /// TPIDRURO, the user read-only thread ID register.
  std::uint32_t thread_id = 0;

  using CoprocReg = Dynarmic::A32::CoprocReg;

  CallbackOrAccessOneWord CompileSendOneWord(bool two, unsigned opc1,
                                             CoprocReg CRn, CoprocReg CRm,
                                             unsigned opc2) override {
    // Corresponds to `coproc_moveto_Data_Memory_Barrier(0)` according
    // to the Ghidra or `mcr p15,0x0,lr,cr7,cr10,0x5` in the assembly
    if (!two && CRn == CoprocReg::C7 && opc1 == 0 && CRm == CoprocReg::C10 &&
        opc2 == 5) {
      // just return the address to be used as storage
      return &addr;
    }
    return CallbackOrAccessOneWord{};
  }

  // TODO
  std::optional<Callback> CompileInternalOperation(bool, unsigned, CoprocReg,
                                                   CoprocReg, CoprocReg,
                                                   unsigned) override {
    return std::nullopt;
  }
  CallbackOrAccessTwoWords CompileSendTwoWords(bool, unsigned,
                                               CoprocReg) override {
    return CallbackOrAccessTwoWords{};
  }
  CallbackOrAccessOneWord CompileGetOneWord(bool two, unsigned opc1,
                                            CoprocReg CRn, CoprocReg CRm,
                                            unsigned opc2) override {
    // `mrc p15, 0, rN, c13, c0, 3`
    if (!two && CRn == CoprocReg::C13 && opc1 == 0 && CRm == CoprocReg::C0 &&
        opc2 == 3) {
      return &thread_id;
    }
    return CallbackOrAccessOneWord{};
  }
  CallbackOrAccessTwoWords CompileGetTwoWords(bool, unsigned,
                                              CoprocReg) override {
    return CallbackOrAccessTwoWords{};
  }
  std::optional<Callback>
  CompileLoadWords(bool, bool, CoprocReg,
                   std::optional<std::uint8_t>) override {
    return std::nullopt;
  }
  std::optional<Callback>
  CompileStoreWords(bool, bool, CoprocReg,
                    std::optional<std::uint8_t>) override {
    return std::nullopt;
  }
};

class DynarmicWrapper {
  Environment env;
  std::shared_ptr<ArmDynarmicCP15> cp15;
  std::unique_ptr<Dynarmic::A32::Jit> cpu;
  std::array<std::uint8_t *, Dynarmic::A32::UserConfig::NUM_PAGE_TABLE_ENTRIES>
      page_table;

public:
  DynarmicWrapper(void *direct_memory_access_ptr, size_t null_page_count,
                  size_t processor_id, bool fastmem) {
    Dynarmic::A32::UserConfig user_config;
    user_config.callbacks = &env;
    cp15 = std::make_shared<ArmDynarmicCP15>();
    user_config.coprocessors[15] = cp15;
    // Shared by all instances, since guest threads can run in parallel.
    static Dynarmic::ExclusiveMonitor monitor(8);
    user_config.global_monitor = &monitor;
    user_config.processor_id = processor_id;
    user_config.always_little_endian = true;
    user_config.unsafe_optimizations = true;
    user_config.optimizations =
        Dynarmic::all_safe_optimizations |
        Dynarmic::OptimizationFlag::Unsafe_ReducedErrorFP |
        Dynarmic::OptimizationFlag::Unsafe_InaccurateNaN |
        Dynarmic::OptimizationFlag::Unsafe_IgnoreStandardFPCRValue;
    user_config.check_halt_on_memory_access = true;
    const char *no_fastmem = getenv("MHP2G_NO_FASTMEM");
    if (direct_memory_access_ptr && !(no_fastmem && no_fastmem[0] == '1')) {
      // Allow fast accesses to all pages other than the null page, which will
      // fall back to a memory callback, which will then abort execution.
      page_table.fill((std::uint8_t *)direct_memory_access_ptr);
      // Note that the null page size is also defined in src/mem.rs.
      static_assert(1 << Dynarmic::A32::UserConfig::PAGE_BITS == 0x1000);

      if (null_page_count > page_table.size()) {
        printf("Too many null pages, %zu requested but maximum is %zu.",
               null_page_count, page_table.size());
        abort();
      }
      for (size_t i = 0; i < null_page_count; i++) {
        page_table[i] = nullptr;
      }
      user_config.page_table = &page_table;
      user_config.absolute_offset_page_table = true;
      if (fastmem) {
        // Accesses to the null pages fault, then the code is recompiled to use
        // the page table above, which aborts execution.
        user_config.fastmem_pointer =
            reinterpret_cast<std::uintptr_t>(direct_memory_access_ptr);
        user_config.fastmem_exclusive_access = true;
        user_config.check_halt_on_memory_access = false;
      }
    } else if (no_fastmem && no_fastmem[0] == '1') {
      printf("[MHP2G] fastmem disabled for write tracing\n");
    }
    cpu = std::make_unique<Dynarmic::A32::Jit>(user_config);
    env.cpu = cpu.get();
  }

  const std::uint32_t *regs() const { return &cpu->Regs().front(); }
  std::uint32_t *regs() { return &cpu->Regs().front(); }

  std::uint32_t cpsr() const { return cpu->Cpsr(); }
  void set_cpsr(std::uint32_t cpsr) { cpu->SetCpsr(cpsr); }
  std::uint32_t fpscr() const { return cpu->Fpscr(); }
  void set_fpscr(std::uint32_t fpscr) { cpu->SetFpscr(fpscr); }

  void invalidate_cache_range(VAddr start, std::uint32_t size) {
    cpu->InvalidateCacheRange(start, size);
  }

  void set_thread_id(std::uint32_t thread_id) { cp15->thread_id = thread_id; }

  void swap_context(PomeHLE_DynarmicContext *context) {
    // The local exclusive monitor belongs to the processor, not the thread.
    // A resumed thread must retry a sequence interrupted after LDREX.
    cpu->ClearExclusiveState();
    PomeHLE_DynarmicContext tmp = {cpu->Regs(), cpu->ExtRegs(), cpu->Cpsr(),
                                   cpu->Fpscr()};
    cpu->Regs() = context->regs;
    cpu->ExtRegs() = context->extregs;
    cpu->SetCpsr(context->cpsr);
    cpu->SetFpscr(context->fpscr);
    *context = tmp;
  }

  std::int32_t run_or_step(PomeHLE_Mem *mem, std::uint64_t *ticks) {
    env.mem = mem;
    Dynarmic::HaltReason hr;
    if (ticks) {
      env.ticks_remaining = *ticks;
      hr = cpu->Run();
    } else {
      hr = cpu->Step();
    }
    std::int32_t res;
    if ((!hr && ticks) || (hr == Dynarmic::HaltReason::Step && !ticks)) {
      res = -1;
    } else if (Dynarmic::Has(hr, Dynarmic::HaltReason::MemoryAbort)) {
      res = -2;
    } else if (Dynarmic::Has(hr, HaltReasonUndefinedInstruction)) {
      res = -3;
    } else if (Dynarmic::Has(hr, HaltReasonBreakpoint)) {
      res = -4;
    } else if (Dynarmic::Has(hr, HaltReasonSvc)) {
      res = std::int32_t(env.halting_svc);
    } else {
      printf("unhandled halt reason %u\n", unsigned(hr));
      abort();
    }
    env.mem = nullptr;
    if (ticks) {
      *ticks = env.ticks_remaining;
    }
    return res;
  }
};

extern "C" {

DynarmicWrapper *PomeHLE_DynarmicWrapper_new(void *direct_memory_access_ptr,
                                             size_t null_page_count,
                                             size_t processor_id,
                                             bool fastmem) {
  return new DynarmicWrapper(direct_memory_access_ptr, null_page_count,
                             processor_id, fastmem);
}
void PomeHLE_DynarmicWrapper_delete(DynarmicWrapper *cpu) { delete cpu; }

const std::uint32_t *
PomeHLE_DynarmicWrapper_regs_const(const DynarmicWrapper *cpu) {
  return cpu->regs();
}
std::uint32_t *PomeHLE_DynarmicWrapper_regs_mut(DynarmicWrapper *cpu) {
  return cpu->regs();
}

std::uint32_t PomeHLE_DynarmicWrapper_cpsr(const DynarmicWrapper *cpu) {
  return cpu->cpsr();
}
void PomeHLE_DynarmicWrapper_set_cpsr(DynarmicWrapper *cpu,
                                      std::uint32_t cpsr) {
  cpu->set_cpsr(cpsr);
}
std::uint32_t PomeHLE_DynarmicWrapper_fpscr(const DynarmicWrapper *cpu) {
  return cpu->fpscr();
}
void PomeHLE_DynarmicWrapper_set_fpscr(DynarmicWrapper *cpu,
                                       std::uint32_t fpscr) {
  cpu->set_fpscr(fpscr);
}

void PomeHLE_DynarmicWrapper_swap_context(DynarmicWrapper *cpu,
                                          PomeHLE_DynarmicContext *context) {
  cpu->swap_context(context);
}

void PomeHLE_DynarmicWrapper_set_thread_id(DynarmicWrapper *cpu,
                                           std::uint32_t thread_id) {
  cpu->set_thread_id(thread_id);
}

void PomeHLE_DynarmicWrapper_invalidate_cache_range(DynarmicWrapper *cpu,
                                                    VAddr start,
                                                    std::uint32_t size) {
  cpu->invalidate_cache_range(start, size);
}

std::int32_t PomeHLE_DynarmicWrapper_run_or_step(DynarmicWrapper *cpu,
                                                 PomeHLE_Mem *mem,
                                                 std::uint64_t *ticks) {
  return cpu->run_or_step(mem, ticks);
}
}

} // namespace PomeHLE::cpu
