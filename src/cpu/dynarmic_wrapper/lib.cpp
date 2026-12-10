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
std::uint8_t PomeHLE_cpu_read_u8(PomeHLE_Mem *mem, VAddr addr, bool *error);
std::uint16_t PomeHLE_cpu_read_u16(PomeHLE_Mem *mem, VAddr addr, bool *error);
std::uint32_t PomeHLE_cpu_read_u32(PomeHLE_Mem *mem, VAddr addr, bool *error);
std::uint64_t PomeHLE_cpu_read_u64(PomeHLE_Mem *mem, VAddr addr, bool *error);
bool PomeHLE_cpu_write_u8(PomeHLE_Mem *mem, VAddr addr, std::uint8_t value);
bool PomeHLE_cpu_write_u16(PomeHLE_Mem *mem, VAddr addr, std::uint16_t value);
bool PomeHLE_cpu_write_u32(PomeHLE_Mem *mem, VAddr addr, std::uint32_t value);
bool PomeHLE_cpu_write_u64(PomeHLE_Mem *mem, VAddr addr, std::uint64_t value);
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

namespace {

constexpr std::uint32_t kFpscrQcBit = 1u << 27;

std::uint64_t read_d_reg(const std::array<std::uint32_t, 64> &ext, unsigned d) {
  std::uint64_t lo = ext[d * 2];
  std::uint64_t hi = ext[d * 2 + 1];
  return lo | (hi << 32);
}

void write_d_reg(std::array<std::uint32_t, 64> &ext, unsigned d,
                 std::uint64_t val) {
  ext[d * 2] = static_cast<std::uint32_t>(val);
  ext[d * 2 + 1] = static_cast<std::uint32_t>(val >> 32);
}

std::array<std::uint64_t, 2>
read_q_reg(const std::array<std::uint32_t, 64> &ext, unsigned d_even) {
  return {read_d_reg(ext, d_even), read_d_reg(ext, d_even + 1)};
}

void write_q_reg(std::array<std::uint32_t, 64> &ext, unsigned d_even,
                 const std::array<std::uint64_t, 2> &val) {
  write_d_reg(ext, d_even, val[0]);
  write_d_reg(ext, d_even + 1, val[1]);
}

std::int32_t signed_sat_32(std::int64_t v, bool &sat) {
  if (v > std::numeric_limits<std::int32_t>::max()) {
    sat = true;
    return std::numeric_limits<std::int32_t>::max();
  }
  if (v < std::numeric_limits<std::int32_t>::min()) {
    sat = true;
    return std::numeric_limits<std::int32_t>::min();
  }
  return static_cast<std::int32_t>(v);
}

std::int64_t signed_sat_add_64(std::int64_t a, std::int64_t b, bool &sat) {
  constexpr auto kMax = std::numeric_limits<std::int64_t>::max();
  constexpr auto kMin = std::numeric_limits<std::int64_t>::min();
  if (b > 0 && a > kMax - b) {
    sat = true;
    return kMax;
  }
  if (b < 0 && a < kMin - b) {
    sat = true;
    return kMin;
  }
  return a + b;
}

std::int64_t signed_sat_sub_64(std::int64_t a, std::int64_t b, bool &sat) {
  constexpr auto kMax = std::numeric_limits<std::int64_t>::max();
  constexpr auto kMin = std::numeric_limits<std::int64_t>::min();
  if (b < 0 && a > kMax + b) {
    sat = true;
    return kMax;
  }
  if (b > 0 && a < kMin + b) {
    sat = true;
    return kMin;
  }
  return a - b;
}

std::int32_t qdmul_s16_to_s32(std::int16_t a, std::int16_t b, bool &sat) {
  std::int64_t p =
      2 * static_cast<std::int64_t>(a) * static_cast<std::int64_t>(b);
  return signed_sat_32(p, sat);
}

std::int64_t qdmul_s32_to_s64(std::int32_t a, std::int32_t b, bool &sat) {
  constexpr auto kMin32 = std::numeric_limits<std::int32_t>::min();
  if (a == kMin32 && b == kMin32) {
    sat = true;
    return std::numeric_limits<std::int64_t>::max();
  }
  std::int64_t p = static_cast<std::int64_t>(a) * static_cast<std::int64_t>(b);
  return static_cast<std::int64_t>(static_cast<std::uint64_t>(p) << 1);
}

// Software fallback for ARMv7-A Advanced SIMD (NEON) instructions that are
// commented out in Dynarmic's A32 decoder (asimd.inc):
//   - VADDHN / VRADDHN, VSUBHN / VRSUBHN
//   - VQDMLAL / VQDMLSL (three registers and by scalar)
//   - VQDMULL (three registers)
//   - VQRSHL (three registers of the same length)
// `insn` must be in normalized ARM32 encoding (0xF2xxxxxx / 0xF3xxxxxx).
bool emulate_unimplemented_asimd(std::uint32_t insn, Dynarmic::A32::Jit *cpu) {
  auto &ext = cpu->ExtRegs();
  bool sat = false;

  const unsigned u = (insn >> 24) & 1u;
  const unsigned d_bit = (insn >> 22) & 1u;
  const unsigned size = (insn >> 20) & 3u;
  const unsigned vn = (insn >> 16) & 0xFu;
  const unsigned vd = (insn >> 12) & 0xFu;
  const unsigned n_bit = (insn >> 7) & 1u;
  const unsigned m_bit = (insn >> 5) & 1u;
  const unsigned vm = insn & 0xFu;

  const unsigned d_reg = (d_bit << 4) | vd;
  const unsigned n_reg = (n_bit << 4) | vn;
  const unsigned m_reg = (m_bit << 4) | vm;

  // VADDHN / VRADDHN (opc=0100) and VSUBHN / VRSUBHN (opc=0110)
  // 1111 001 U 1 D zz nnnn dddd 01x0 N 0 M 0 mmmm
  if ((insn & 0xFE800D50u) == 0xF2800400u) {
    if (size == 3u || (vn & 1u) != 0 || (vm & 1u) != 0) {
      return false;
    }
    const bool is_sub = ((insn >> 9) & 1u) != 0;
    const bool round = u != 0;
    const auto qn = read_q_reg(ext, n_reg);
    const auto qm = read_q_reg(ext, m_reg);
    std::uint8_t n_bytes[16], m_bytes[16], out_bytes[8] = {};
    std::memcpy(n_bytes, qn.data(), 16);
    std::memcpy(m_bytes, qm.data(), 16);

    if (size == 0u) {
      for (unsigned i = 0; i < 8; ++i) {
        std::uint16_t a, b;
        std::memcpy(&a, n_bytes + i * 2, 2);
        std::memcpy(&b, m_bytes + i * 2, 2);
        std::uint16_t r = is_sub ? static_cast<std::uint16_t>(a - b)
                                 : static_cast<std::uint16_t>(a + b);
        if (round) {
          r = static_cast<std::uint16_t>(r + 0x80u);
        }
        out_bytes[i] = static_cast<std::uint8_t>(r >> 8);
      }
    } else if (size == 1u) {
      for (unsigned i = 0; i < 4; ++i) {
        std::uint32_t a, b;
        std::memcpy(&a, n_bytes + i * 4, 4);
        std::memcpy(&b, m_bytes + i * 4, 4);
        std::uint32_t r = is_sub ? (a - b) : (a + b);
        if (round) {
          r += 0x8000u;
        }
        std::uint16_t res = static_cast<std::uint16_t>(r >> 16);
        std::memcpy(out_bytes + i * 2, &res, 2);
      }
    } else {
      for (unsigned i = 0; i < 2; ++i) {
        std::uint64_t a, b;
        std::memcpy(&a, n_bytes + i * 8, 8);
        std::memcpy(&b, m_bytes + i * 8, 8);
        std::uint64_t r = is_sub ? (a - b) : (a + b);
        if (round) {
          r += 0x80000000ULL;
        }
        std::uint32_t res = static_cast<std::uint32_t>(r >> 32);
        std::memcpy(out_bytes + i * 4, &res, 4);
      }
    }
    std::uint64_t out_d = 0;
    std::memcpy(&out_d, out_bytes, 8);
    write_d_reg(ext, d_reg, out_d);
    return true;
  }

  // VQDMLAL / VQDMLSL (three registers of different lengths)
  // 1111 0010 1 D zz nnnn dddd 10o1 N 0 M 0 mmmm
  // VQDMULL (three registers of different lengths)
  // 1111 0010 1 D zz nnnn dddd 1101 N 0 M 0 mmmm
  // VQDMLAL / VQDMLSL (by scalar)
  // 1111 0010 1 D zz nnnn dddd 0o11 N 1 M 0 mmmm
  const bool is_vqdmlal_vec = (insn & 0xFF800D50u) == 0xF2800900u;
  const bool is_vqdmull_vec = (insn & 0xFF800F50u) == 0xF2800D00u;
  const bool is_vqdmlal_scalar = (insn & 0xFF800B50u) == 0xF2800340u;
  if (is_vqdmlal_vec || is_vqdmull_vec || is_vqdmlal_scalar) {
    if ((size != 1u && size != 2u) || (vd & 1u) != 0) {
      return false;
    }
    const bool accumulate = !is_vqdmull_vec;
    const bool is_sub =
        is_vqdmlal_vec
            ? (((insn >> 9) & 1u) != 0)
            : (is_vqdmlal_scalar ? (((insn >> 10) & 1u) != 0) : false);

    const std::uint64_t dn = read_d_reg(ext, n_reg);
    std::uint64_t dm = 0;
    unsigned scalar_index = 0;
    if (is_vqdmlal_scalar) {
      if (size == 1u) {
        dm = read_d_reg(ext, vm & 0x7u);
        scalar_index = (m_bit << 1) | ((vm >> 3) & 1u);
      } else {
        dm = read_d_reg(ext, vm);
        scalar_index = m_bit;
      }
    } else {
      dm = read_d_reg(ext, m_reg);
    }

    const auto qd = read_q_reg(ext, d_reg);
    std::uint8_t n_bytes[8], m_bytes[8], d_bytes[16], out_bytes[16] = {};
    std::memcpy(n_bytes, &dn, 8);
    std::memcpy(m_bytes, &dm, 8);
    std::memcpy(d_bytes, qd.data(), 16);

    if (size == 1u) {
      for (unsigned i = 0; i < 4; ++i) {
        std::int16_t a, b;
        std::memcpy(&a, n_bytes + i * 2, 2);
        std::memcpy(&b, m_bytes + (is_vqdmlal_scalar ? scalar_index : i) * 2,
                    2);
        std::int32_t prod = qdmul_s16_to_s32(a, b, sat);
        std::int32_t res = prod;
        if (accumulate) {
          std::int32_t acc;
          std::memcpy(&acc, d_bytes + i * 4, 4);
          std::int64_t sum = is_sub ? (static_cast<std::int64_t>(acc) - prod)
                                    : (static_cast<std::int64_t>(acc) + prod);
          res = signed_sat_32(sum, sat);
        }
        std::memcpy(out_bytes + i * 4, &res, 4);
      }
    } else {
      for (unsigned i = 0; i < 2; ++i) {
        std::int32_t a, b;
        std::memcpy(&a, n_bytes + i * 4, 4);
        std::memcpy(&b, m_bytes + (is_vqdmlal_scalar ? scalar_index : i) * 4,
                    4);
        std::int64_t prod = qdmul_s32_to_s64(a, b, sat);
        std::int64_t res = prod;
        if (accumulate) {
          std::int64_t acc;
          std::memcpy(&acc, d_bytes + i * 8, 8);
          res = is_sub ? signed_sat_sub_64(acc, prod, sat)
                       : signed_sat_add_64(acc, prod, sat);
        }
        std::memcpy(out_bytes + i * 8, &res, 8);
      }
    }

    std::array<std::uint64_t, 2> out_q{};
    std::memcpy(out_q.data(), out_bytes, 16);
    write_q_reg(ext, d_reg, out_q);
    if (sat) {
      cpu->SetFpscr(cpu->Fpscr() | kFpscrQcBit);
    }
    return true;
  }

  // VQRSHL (three registers of the same length)
  // 1111 001 U 0 D zz nnnn dddd 0101 N Q M 1 mmmm
  if ((insn & 0xFE800F10u) == 0xF2000510u) {
    const bool q = ((insn >> 6) & 1u) != 0;
    if (q && ((vd & 1u) != 0 || (vn & 1u) != 0 || (vm & 1u) != 0)) {
      return false;
    }
    const bool is_unsigned = u != 0;
    const unsigned esize = 8u << size;
    const unsigned bytes_total = q ? 16u : 8u;
    const unsigned lanes = bytes_total / (esize / 8u);

    std::uint8_t n_bytes[16] = {}, m_bytes[16] = {}, out_bytes[16] = {};
    if (q) {
      auto qn = read_q_reg(ext, n_reg);
      auto qm = read_q_reg(ext, m_reg);
      std::memcpy(n_bytes, qn.data(), 16);
      std::memcpy(m_bytes, qm.data(), 16);
    } else {
      auto dn = read_d_reg(ext, n_reg);
      auto dm = read_d_reg(ext, m_reg);
      std::memcpy(n_bytes, &dn, 8);
      std::memcpy(m_bytes, &dm, 8);
    }

    const unsigned elem_bytes = esize / 8u;
    for (unsigned i = 0; i < lanes; ++i) {
      std::int8_t shift = static_cast<std::int8_t>(n_bytes[i * elem_bytes]);
      std::uint64_t raw = 0;
      std::memcpy(&raw, m_bytes + i * elem_bytes, elem_bytes);

      std::uint64_t out_val = 0;
      if (is_unsigned) {
        const std::uint64_t max_u =
            (esize == 64u) ? ~0ULL : ((1ULL << esize) - 1ULL);
        if (shift >= 0) {
          unsigned lshift = static_cast<unsigned>(shift);
          if (raw == 0) {
            out_val = 0;
          } else if (lshift >= esize || (raw > (max_u >> lshift))) {
            sat = true;
            out_val = max_u;
          } else {
            out_val = raw << lshift;
          }
        } else {
          unsigned rshift = static_cast<unsigned>(-static_cast<int>(shift));
          if (rshift > esize) {
            out_val = 0;
          } else if (rshift == esize) {
            out_val = (raw >> (esize - 1u)) & 1ULL;
          } else {
            std::uint64_t round_bit = (raw >> (rshift - 1u)) & 1ULL;
            out_val = (raw >> rshift) + round_bit;
            if (out_val > max_u) {
              sat = true;
              out_val = max_u;
            }
          }
        }
      } else {
        // Sign-extend raw from esize to int64_t.
        std::int64_t sval = 0;
        if (esize == 64u) {
          sval = static_cast<std::int64_t>(raw);
        } else {
          std::uint64_t sign_bit = 1ULL << (esize - 1u);
          sval = static_cast<std::int64_t>((raw ^ sign_bit) - sign_bit);
        }
        const std::int64_t max_s =
            (esize == 64u)
                ? std::numeric_limits<std::int64_t>::max()
                : static_cast<std::int64_t>((1ULL << (esize - 1u)) - 1ULL);
        const std::int64_t min_s =
            (esize == 64u) ? std::numeric_limits<std::int64_t>::min()
                           : -static_cast<std::int64_t>(1ULL << (esize - 1u));

        std::int64_t sres = 0;
        if (shift >= 0) {
          unsigned lshift = static_cast<unsigned>(shift);
          if (sval == 0) {
            sres = 0;
          } else if (lshift >= esize) {
            sat = true;
            sres = (sval > 0) ? max_s : min_s;
          } else {
            std::int64_t min_allowed = min_s >> lshift;
            std::int64_t max_allowed = max_s >> lshift;
            if (sval > max_allowed) {
              sat = true;
              sres = max_s;
            } else if (sval < min_allowed) {
              sat = true;
              sres = min_s;
            } else {
              sres = static_cast<std::int64_t>(static_cast<std::uint64_t>(sval)
                                               << lshift);
            }
          }
        } else {
          unsigned rshift = static_cast<unsigned>(-static_cast<int>(shift));
          if (rshift >= esize) {
            sres = 0;
          } else {
            // Arithmetic right shift with round-to-nearest-up (+ 2^(rshift-1)).
            std::uint64_t round_bit =
                (static_cast<std::uint64_t>(sval) >> (rshift - 1u)) & 1ULL;
            std::int64_t shifted = sval >> rshift;
            sres = shifted + static_cast<std::int64_t>(round_bit);
          }
        }
        out_val = static_cast<std::uint64_t>(sres);
      }
      std::memcpy(out_bytes + i * elem_bytes, &out_val, elem_bytes);
    }

    if (q) {
      std::array<std::uint64_t, 2> out_q{};
      std::memcpy(out_q.data(), out_bytes, 16);
      write_q_reg(ext, d_reg, out_q);
    } else {
      std::uint64_t out_d = 0;
      std::memcpy(&out_d, out_bytes, 8);
      write_d_reg(ext, d_reg, out_d);
    }
    if (sat) {
      cpu->SetFpscr(cpu->Fpscr() | kFpscrQcBit);
    }
    return true;
  }

  return false;
}

} // namespace

class Environment final : public Dynarmic::A32::UserCallbacks {
public:
  Dynarmic::A32::Jit *cpu = nullptr;
  PomeHLE_Mem *mem = nullptr;
  std::uint64_t ticks_remaining;
  uint32_t halting_svc;

private:
  std::uint8_t MemoryRead8(VAddr vaddr) override {
    bool error;
    auto value = PomeHLE_cpu_read_u8(mem, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }
  std::uint16_t MemoryRead16(VAddr vaddr) override {
    bool error;
    auto value = PomeHLE_cpu_read_u16(mem, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }
  std::uint32_t MemoryRead32(VAddr vaddr) override {
    bool error;
    auto value = PomeHLE_cpu_read_u32(mem, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }
  std::uint64_t MemoryRead64(VAddr vaddr) override {
    bool error;
    auto value = PomeHLE_cpu_read_u64(mem, vaddr, &error);
    if (error) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
    return value;
  }

  std::optional<std::uint32_t> MemoryReadCode(VAddr vaddr) override {
    bool error;
    auto value = PomeHLE_cpu_read_u32(mem, vaddr, &error);
    if (error) {
      return std::nullopt;
    } else {
      return value;
    }
  }

  void MemoryWrite8(VAddr vaddr, std::uint8_t value) override {
    if (PomeHLE_cpu_write_u8(mem, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }
  void MemoryWrite16(VAddr vaddr, std::uint16_t value) override {
    if (PomeHLE_cpu_write_u16(mem, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }
  void MemoryWrite32(VAddr vaddr, std::uint32_t value) override {
    if (PomeHLE_cpu_write_u32(mem, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }
  void MemoryWrite64(VAddr vaddr, std::uint64_t value) override {
    if (PomeHLE_cpu_write_u64(mem, vaddr, value)) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    }
  }

  bool MemoryWriteExclusive8(VAddr, std::uint8_t, std::uint8_t) override {
    std::fprintf(stderr, "MemoryWriteExclusive8: TODO");
    abort();
  }
  bool MemoryWriteExclusive16(VAddr, std::uint16_t, std::uint16_t) override {
    std::fprintf(stderr, "MemoryWriteExclusive16: TODO");
    abort();
  }
  bool MemoryWriteExclusive32(VAddr addr, std::uint32_t value,
                              std::uint32_t expected) override {
    // As long as we stay single threaded on the host side,
    // this implementation is OK
    // TODO: revisit once (if) we switch to a host multi-threading
    if (MemoryRead32(addr) != expected) {
      // TODO: implement CAS mechanism or similar
      // (be aware that implementation may need to be platform specific!)
      std::fprintf(stderr, "MemoryWriteExclusive32: expected %u, got %u\n",
                   expected, MemoryRead32(addr));
      abort();
    }
    MemoryWrite32(addr, value);
    return true;
  }
  bool MemoryWriteExclusive64(VAddr, std::uint64_t, std::uint64_t) override {
    std::fprintf(stderr, "MemoryWriteExclusive64: TODO");
    abort();
  }

  void InterpreterFallback(std::uint32_t, size_t) override {
    abort(); // TODO
  }
  void CallSVC(std::uint32_t svc) override {
    halting_svc = svc;
    cpu->HaltExecution(HaltReasonSvc);
  }
  bool try_emulate_unimplemented_asimd(VAddr pc) {
    std::uint32_t insn = 0;
    const bool is_thumb = (cpu->Cpsr() & (1u << 5)) != 0;
    if (!is_thumb) {
      auto word = MemoryReadCode(pc);
      if (!word) {
        return false;
      }
      insn = *word;
    } else {
      auto w1 = MemoryReadCode(pc & ~3u);
      auto w2 = MemoryReadCode((pc + 2u) & ~3u);
      if (!w1 || !w2) {
        return false;
      }
      std::uint32_t hw1 = (pc & 2u) ? (*w1 >> 16) : (*w1 & 0xFFFFu);
      std::uint32_t hw2 = ((pc + 2u) & 2u) ? (*w2 >> 16) : (*w2 & 0xFFFFu);
      std::uint32_t thumb32 = (hw1 << 16) | hw2;
      if ((thumb32 & 0xEF000000u) != 0xEF000000u) {
        return false;
      }
      std::uint32_t u_bit = (thumb32 >> 28) & 1u;
      insn = 0xF2000000u | (u_bit << 24) | (thumb32 & 0x00FFFFFFu);
    }
    return emulate_unimplemented_asimd(insn, cpu);
  }
  void ExceptionRaised(VAddr pc, Dynarmic::A32::Exception exception) override {
    // MemoryReadCode returned nullopt
    if (exception == Dynarmic::A32::Exception::NoExecuteFault) {
      cpu->HaltExecution(Dynarmic::HaltReason::MemoryAbort);
    } else if (exception == Dynarmic::A32::Exception::UndefinedInstruction ||
               exception ==
                   Dynarmic::A32::Exception::UnpredictableInstruction ||
               exception == Dynarmic::A32::Exception::DecodeError) {
      if (try_emulate_unimplemented_asimd(pc)) {
        return;
      }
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
    // TODO: only do this in debug builds? it's probably expensive
    user_config.check_halt_on_memory_access = true;
    const char *no_fastmem = getenv("MHP2G_NO_FASTMEM");
    if (direct_memory_access_ptr && !(no_fastmem && no_fastmem[0] == '1')) {
      // Allow fast accesses to all pages other than the null page, which will
      // fall back to a memory callback, which will then abort execution.
      // TODO: Eventually we should use dynarmic's true fastmem mode, but that
      // requires using mmap/mprotect/etc on the host OS so we can still catch
      // null pointer accesses.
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
