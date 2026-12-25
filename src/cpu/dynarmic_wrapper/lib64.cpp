/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Experimental AArch64 (arm64) CPU backend.
//
// This is deliberately separate from lib.cpp: the 32-bit path must keep its
// existing behaviour, and the 64-bit path has a different address width,
// register file and exception model. Shared memory access goes through a bus
// vtable supplied by Rust so this file does not depend on the 32-bit Mem type.

#include <array>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <optional>

#include "dynarmic/interface/A64/a64.h"
#include "dynarmic/interface/A64/config.h"
#include "dynarmic/interface/exclusive_monitor.h"

namespace PomeHLE::cpu64 {

std::uint64_t g_last_a64_code_read = 0;

using VAddr = std::uint64_t;

// All reads through the code callback are 4-byte aligned. Memory must be
// interpreted as little endian, matching iOS on arm64.
struct A64Bus {
  void *ctx;
  std::uint8_t (*read8)(void *, VAddr, bool *);
  std::uint16_t (*read16)(void *, VAddr, bool *);
  std::uint32_t (*read32)(void *, VAddr, bool *);
  std::uint64_t (*read64)(void *, VAddr, bool *);
  bool (*write8)(void *, VAddr, std::uint8_t);
  bool (*write16)(void *, VAddr, std::uint16_t);
  bool (*write32)(void *, VAddr, std::uint32_t);
  bool (*write64)(void *, VAddr, std::uint64_t);
};

namespace {

const auto HaltReasonSvc = Dynarmic::HaltReason::UserDefined1;
const auto HaltReasonUndefinedInstruction = Dynarmic::HaltReason::UserDefined2;
const auto HaltReasonBreakpoint = Dynarmic::HaltReason::UserDefined3;
const auto HaltReasonInterpreterFallback = Dynarmic::HaltReason::UserDefined4;

enum class RunStatus : std::int32_t {
  StepDone = -1,
  MemoryAbort = -2,
  UndefinedInstruction = -3,
  Breakpoint = -4,
  InterpreterFallback = -5,
};

class Environment final : public Dynarmic::A64::UserCallbacks {
public:
  Dynarmic::A64::Jit *cpu = nullptr;
  const A64Bus *bus = nullptr;
  std::uint64_t ticks_remaining = 0;
  std::uint32_t halting_svc = 0;
  std::uint64_t cntpct = 0;

private:
  std::uint8_t MemoryRead8(VAddr vaddr) override {
    bool error = false;
    auto value = bus->read8(bus->ctx, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }
  std::uint16_t MemoryRead16(VAddr vaddr) override {
    bool error = false;
    auto value = bus->read16(bus->ctx, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }
  std::uint32_t MemoryRead32(VAddr vaddr) override {
    bool error = false;
    auto value = bus->read32(bus->ctx, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }
  std::uint64_t MemoryRead64(VAddr vaddr) override {
    bool error = false;
    auto value = bus->read64(bus->ctx, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }
  Dynarmic::A64::Vector MemoryRead128(VAddr vaddr) override {
    bool error = false;
    Dynarmic::A64::Vector value{};
    value[0] = bus->read64(bus->ctx, vaddr, &error);
    value[1] = bus->read64(bus->ctx, vaddr + 8, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }

  std::optional<std::uint32_t> MemoryReadCode(VAddr vaddr) override {
    g_last_a64_code_read = vaddr;
    bool error = false;
    auto value = bus->read32(bus->ctx, vaddr, &error);
    if (error) {
      return std::nullopt;
    }
    return value;
  }

  void MemoryWrite8(VAddr vaddr, std::uint8_t value) override {
    if (bus->write8(bus->ctx, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }
  void MemoryWrite16(VAddr vaddr, std::uint16_t value) override {
    if (bus->write16(bus->ctx, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }
  void MemoryWrite32(VAddr vaddr, std::uint32_t value) override {
    if (bus->write32(bus->ctx, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }
  void MemoryWrite64(VAddr vaddr, std::uint64_t value) override {
    if (bus->write64(bus->ctx, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }
  void MemoryWrite128(VAddr vaddr, Dynarmic::A64::Vector value) override {
    if (bus->write64(bus->ctx, vaddr, value[0]) ||
        bus->write64(bus->ctx, vaddr + 8, value[1])) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }

  // Single-threaded compare-and-store. Returning false lets dynarmic model a
  // failed store-exclusive, which is what would happen with contention.
  bool MemoryWriteExclusive8(VAddr addr, std::uint8_t value,
                             std::uint8_t expected) override {
    bool error = false;
    if (bus->read8(bus->ctx, addr, &error) != expected || error) {
      return false;
    }
    bus->write8(bus->ctx, addr, value);
    return true;
  }
  bool MemoryWriteExclusive16(VAddr addr, std::uint16_t value,
                              std::uint16_t expected) override {
    bool error = false;
    if (bus->read16(bus->ctx, addr, &error) != expected || error) {
      return false;
    }
    bus->write16(bus->ctx, addr, value);
    return true;
  }
  bool MemoryWriteExclusive32(VAddr addr, std::uint32_t value,
                              std::uint32_t expected) override {
    bool error = false;
    if (bus->read32(bus->ctx, addr, &error) != expected || error) {
      return false;
    }
    bus->write32(bus->ctx, addr, value);
    return true;
  }
  bool MemoryWriteExclusive64(VAddr addr, std::uint64_t value,
                              std::uint64_t expected) override {
    bool error = false;
    if (bus->read64(bus->ctx, addr, &error) != expected || error) {
      return false;
    }
    bus->write64(bus->ctx, addr, value);
    return true;
  }
  bool MemoryWriteExclusive128(VAddr addr, Dynarmic::A64::Vector value,
                               Dynarmic::A64::Vector expected) override {
    bool error = false;
    const std::uint64_t current0 = bus->read64(bus->ctx, addr, &error);
    const std::uint64_t current1 = bus->read64(bus->ctx, addr + 8, &error);
    if (error || current0 != expected[0] || current1 != expected[1]) {
      return false;
    }
    if (bus->write64(bus->ctx, addr, value[0]) ||
        bus->write64(bus->ctx, addr + 8, value[1])) {
      return false;
    }
    return true;
  }

  void InterpreterFallback(VAddr, size_t) override {
    cpu->HaltExecution(HaltReasonInterpreterFallback);
  }
  void CallSVC(std::uint32_t swi) override {
    halting_svc = swi;
    cpu->HaltExecution(HaltReasonSvc);
  }
  void ExceptionRaised(VAddr, Dynarmic::A64::Exception exception) override {
    switch (exception) {
    case Dynarmic::A64::Exception::Breakpoint:
      cpu->HaltExecution(HaltReasonBreakpoint);
      break;
    case Dynarmic::A64::Exception::NoExecuteFault:
      // MemoryReadCode returned nullopt: this is an unmapped fetch, which the
      // host reports as a memory fault, not as an undefined instruction.
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
      break;
    default:
      cpu->HaltExecution(HaltReasonUndefinedInstruction);
      break;
    }
  }

  void AddTicks(std::uint64_t ticks) override {
    if (ticks >= ticks_remaining) {
      ticks_remaining = 0;
    } else {
      ticks_remaining -= ticks;
    }
  }
  std::uint64_t GetTicksRemaining() override { return ticks_remaining; }
  std::uint64_t GetCNTPCT() override { return cntpct++; }
};

} // namespace

class DynarmicWrapper64 {
  Environment env;
  void **page_table = nullptr;
  // Dynarmic emits direct host loads/stores through these pointers when
  // translating MRS/MSR TPIDR_EL0 and TPIDRRO_EL0. Leaving them null makes
  // the emitted host code fault instead of reaching a guest memory callback.
  std::uint64_t tpidr_el0 = 0;
  std::uint64_t tpidrro_el0 = 0;
  std::unique_ptr<Dynarmic::A64::Jit> cpu;

public:
  explicit DynarmicWrapper64(size_t processor_id,
                             void **flat_page_table = nullptr) {
    page_table = flat_page_table;
    Dynarmic::A64::UserConfig user_config;
    user_config.callbacks = &env;
    if (page_table) {
      // Guest space covered by Mem64's flat page table is 36 bits (64 GiB).
      user_config.page_table = page_table;
      user_config.page_table_address_space_bits = 36;
      user_config.silently_mirror_page_table = false;
      user_config.absolute_offset_page_table = false;
      // Accesses that straddle a 4 KiB page (or are otherwise misaligned)
      // must go through the callbacks so they cross page objects correctly.
      user_config.detect_misaligned_access_via_page_table =
          8 | 16 | 32 | 64 | 128;
      user_config.only_detect_misalignment_via_page_table_on_page_boundary =
          true;
    }
    // Shared by all instances so guest threads see coherent exclusives.
    // PomeHLE runs one guest CPU at a time (guest threads are cooperatively
    // scheduled on that CPU), so a single monitor slot is sufficient and
    // avoids the multi-processor spinlock path on every ldxr/stxr pair.
    static Dynarmic::ExclusiveMonitor monitor(1);
    user_config.global_monitor = &monitor;
    user_config.processor_id = processor_id;
    // Inline page-table accesses cannot abort, so only callback fallbacks need
    // an immediate memory-abort check. Keeping check_halt_on_memory_access
    // false lets dynarmic run register get/set elimination and DCE, which is a
    // significant speedup for interpreter-heavy guest code.
    user_config.check_halt_on_memory_access = false;
    user_config.check_halt_on_memory_fallback = true;
    if (std::getenv("POMEHLE_ARM64_NO_GETSET_ELIM") != nullptr) {
      user_config.optimizations &=
          ~Dynarmic::OptimizationFlag::GetSetElimination;
    }
    if (std::getenv("POMEHLE_ARM64_STRICT_JIT") == nullptr) {
      // Guest threads are cooperatively scheduled on a single CPU and
      // rendering/gameplay math does not depend on strict NaN payloads or
      // dynamic FPCR rounding modes; let Dynarmic emit direct host FP/SIMD
      // instructions and skip global-monitor bookkeeping on ldxr/stxr.
      user_config.unsafe_optimizations = true;
      user_config.optimizations |=
          Dynarmic::OptimizationFlag::Unsafe_ReducedErrorFP |
          Dynarmic::OptimizationFlag::Unsafe_InaccurateNaN |
          Dynarmic::OptimizationFlag::Unsafe_IgnoreStandardFPCRValue |
          Dynarmic::OptimizationFlag::Unsafe_IgnoreGlobalMonitor;
    }
    user_config.enable_cycle_counting = true;
    // Guest timing uses HLE mach_absolute_time/clock_gettime rather than
    // CNTPCT, and FPCR rounding modes are not used for rendering-critical
    // math here; skip the extra cycle bookkeeping on CNTPCT reads and allow
    // dynarmic's accuracy-for-speed FP simplifications.
    user_config.tpidr_el0 = &tpidr_el0;
    user_config.tpidrro_el0 = &tpidrro_el0;
    cpu = std::make_unique<Dynarmic::A64::Jit>(user_config);
    env.cpu = cpu.get();
  }

  void set_tpidr(std::uint64_t value) {
    tpidr_el0 = value;
    tpidrro_el0 = value;
  }
  std::uint64_t get_tpidrro() const { return tpidrro_el0; }

  const Dynarmic::A64::Jit *jit() const { return cpu.get(); }
  Dynarmic::A64::Jit *jit() { return cpu.get(); }

  void get_registers(std::uint64_t out[31]) const {
    auto regs = cpu->GetRegisters();
    std::memcpy(out, regs.data(), sizeof(std::uint64_t) * 31);
  }
  void set_registers(const std::uint64_t in[31]) {
    std::array<std::uint64_t, 31> regs;
    std::memcpy(regs.data(), in, sizeof(std::uint64_t) * 31);
    cpu->SetRegisters(regs);
  }
  std::uint64_t get_register(std::size_t index) const {
    return cpu->GetRegister(index);
  }
  void set_register(std::size_t index, std::uint64_t value) {
    cpu->SetRegister(index, value);
  }

  std::int32_t run_or_step(const A64Bus *bus, std::uint64_t *ticks) {
    env.bus = bus;
    Dynarmic::HaltReason hr;
    if (ticks) {
      env.ticks_remaining = *ticks;
      hr = cpu->Run();
    } else {
      hr = cpu->Step();
    }
    std::int32_t res;
    if ((!hr && ticks) || (hr == Dynarmic::HaltReason::Step && !ticks)) {
      res = static_cast<std::int32_t>(RunStatus::StepDone);
    } else if (Dynarmic::Has(hr, Dynarmic::HaltReason::MemoryAbort)) {
      res = static_cast<std::int32_t>(RunStatus::MemoryAbort);
    } else if (Dynarmic::Has(hr, HaltReasonUndefinedInstruction)) {
      res = static_cast<std::int32_t>(RunStatus::UndefinedInstruction);
    } else if (Dynarmic::Has(hr, HaltReasonBreakpoint)) {
      res = static_cast<std::int32_t>(RunStatus::Breakpoint);
    } else if (Dynarmic::Has(hr, HaltReasonInterpreterFallback)) {
      res = static_cast<std::int32_t>(RunStatus::InterpreterFallback);
    } else if (Dynarmic::Has(hr, HaltReasonSvc)) {
      res = static_cast<std::int32_t>(env.halting_svc);
    } else {
      std::printf("unhandled A64 halt reason %u\n", unsigned(hr));
      std::abort();
    }
    env.bus = nullptr;
    if (ticks) {
      *ticks = env.ticks_remaining;
    }
    return res;
  }
};

extern "C" {

DynarmicWrapper64 *PomeHLE_A64_new(size_t processor_id) {
  return new DynarmicWrapper64(processor_id);
}
DynarmicWrapper64 *PomeHLE_A64_new_with_page_table(size_t processor_id,
                                                   void **page_table) {
  return new DynarmicWrapper64(processor_id, page_table);
}
void PomeHLE_A64_delete(DynarmicWrapper64 *cpu) { delete cpu; }

void PomeHLE_A64_set_tpidr(DynarmicWrapper64 *cpu, std::uint64_t value) {
  cpu->set_tpidr(value);
}

std::uint64_t PomeHLE_A64_get_tpidrro(const DynarmicWrapper64 *cpu) {
  return cpu->get_tpidrro();
}

void PomeHLE_A64_get_registers(const DynarmicWrapper64 *cpu,
                               std::uint64_t out[31]) {
  cpu->get_registers(out);
}
void PomeHLE_A64_set_registers(DynarmicWrapper64 *cpu,
                               const std::uint64_t in[31]) {
  cpu->set_registers(in);
}
std::uint64_t PomeHLE_A64_get_register(const DynarmicWrapper64 *cpu,
                                       std::size_t index) {
  return cpu->get_register(index);
}
void PomeHLE_A64_set_register(DynarmicWrapper64 *cpu, std::size_t index,
                              std::uint64_t value) {
  cpu->set_register(index, value);
}
void PomeHLE_A64_get_vector_register(const DynarmicWrapper64 *cpu,
                                     std::size_t index, std::uint64_t out[2]) {
  auto value = cpu->jit()->GetVector(index);
  out[0] = value[0];
  out[1] = value[1];
}
void PomeHLE_A64_set_vector_register(DynarmicWrapper64 *cpu, std::size_t index,
                                     const std::uint64_t value[2]) {
  cpu->jit()->SetVector(index, {value[0], value[1]});
}

std::uint64_t PomeHLE_A64_get_pc(const DynarmicWrapper64 *cpu) {
  return cpu->jit()->GetPC();
}
void PomeHLE_A64_set_pc(DynarmicWrapper64 *cpu, std::uint64_t value) {
  cpu->jit()->SetPC(value);
}
std::uint64_t PomeHLE_A64_get_sp(const DynarmicWrapper64 *cpu) {
  return cpu->jit()->GetSP();
}
void PomeHLE_A64_set_sp(DynarmicWrapper64 *cpu, std::uint64_t value) {
  cpu->jit()->SetSP(value);
}
std::uint32_t PomeHLE_A64_get_pstate(const DynarmicWrapper64 *cpu) {
  return cpu->jit()->GetPstate();
}
void PomeHLE_A64_set_pstate(DynarmicWrapper64 *cpu, std::uint32_t value) {
  cpu->jit()->SetPstate(value);
}
std::uint32_t PomeHLE_A64_get_fpcr(const DynarmicWrapper64 *cpu) {
  return cpu->jit()->GetFpcr();
}
void PomeHLE_A64_set_fpcr(DynarmicWrapper64 *cpu, std::uint32_t value) {
  cpu->jit()->SetFpcr(value);
}
std::uint32_t PomeHLE_A64_get_fpsr(const DynarmicWrapper64 *cpu) {
  return cpu->jit()->GetFpsr();
}
void PomeHLE_A64_set_fpsr(DynarmicWrapper64 *cpu, std::uint32_t value) {
  cpu->jit()->SetFpsr(value);
}

void PomeHLE_A64_invalidate_cache_range(DynarmicWrapper64 *cpu,
                                        std::uint64_t start,
                                        std::uint64_t size) {
  cpu->jit()->InvalidateCacheRange(start, size);
}

std::int32_t PomeHLE_A64_run_or_step(DynarmicWrapper64 *cpu, const A64Bus *bus,
                                     std::uint64_t *ticks) {
  return cpu->run_or_step(bus, ticks);
}
}

} // namespace PomeHLE::cpu64
