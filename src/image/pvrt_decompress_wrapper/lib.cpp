/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#include <algorithm>
#include <condition_variable>
#include <cstdint>
#include <cstring>
#include <mutex>
#include <thread>
#include <vector>

#if defined(__aarch64__) && !defined(POMEHLE_PVRTC_SCALAR)
#include <arm_neon.h>
#define POMEHLE_PVRTC_NEON 1
#endif

namespace {

constexpr uint8_t kMod0[4] = {0, 3, 5, 8};
constexpr uint8_t kMod1[4] = {0, 4, 4, 8};

struct DecodedWord4 {
  uint8_t a[4];
  uint8_t b[4];
  uint32_t mod;
  uint32_t mode;
};

struct DecodedWord2 {
  uint8_t a[4];
  uint8_t b[4];
  uint8_t mode;
  uint8_t rep[4][8];
};

inline void decode_colors(uint32_t c, uint8_t a[4], uint8_t b[4]) {
  if (c & 0x8000u) {
    uint32_t ab = c & 0x1eu;
    a[0] = (c >> 10) & 0x1fu;
    a[1] = (c >> 5) & 0x1fu;
    a[2] = ab | (ab >> 4);
    a[3] = 0xfu;
  } else {
    uint32_t ar = c & 0xf00u, ag = c & 0xf0u, ab = c & 0xeu;
    a[0] = (ar >> 7) | (ar >> 11);
    a[1] = (ag >> 3) | (ag >> 7);
    a[2] = (ab << 1) | (ab >> 2);
    a[3] = (c & 0x7000u) >> 11;
  }
  if (c & 0x80000000u) {
    b[0] = (c >> 26) & 0x1fu;
    b[1] = (c >> 21) & 0x1fu;
    b[2] = (c >> 16) & 0x1fu;
    b[3] = 0xfu;
  } else {
    uint32_t br = c & 0xf000000u, bg = c & 0xf00000u, bb = c & 0xf0000u;
    b[0] = (br >> 23) | (br >> 27);
    b[1] = (bg >> 19) | (bg >> 23);
    b[2] = (bb >> 15) | (bb >> 19);
    b[3] = (c & 0x70000000u) >> 27;
  }
}

inline void build_twiddle_luts(uint32_t nx, uint32_t ny,
                               std::vector<uint32_t> &tx,
                               std::vector<uint32_t> &ty) {
  tx.resize(nx);
  ty.resize(ny);
  uint32_t min_dim = std::min(nx, ny), shift = 0;
  while ((1u << shift) < min_dim) {
    shift++;
  }
  for (uint32_t x = 0; x < nx; x++) {
    uint32_t v = nx > ny ? ((x >> shift) << (2 * shift)) : 0;
    for (uint32_t b = 0; b < shift; b++) {
      v |= ((x >> b) & 1u) << (2 * b + 1);
    }
    tx[x] = v;
  }
  for (uint32_t y = 0; y < ny; y++) {
    uint32_t v = ny > nx ? ((y >> shift) << (2 * shift)) : 0;
    for (uint32_t b = 0; b < shift; b++) {
      v |= ((y >> b) & 1u) << (2 * b);
    }
    ty[y] = v;
  }
}

inline void decode_row4(const uint64_t *words, const uint32_t *tx,
                        uint32_t ty_y, uint32_t nx, DecodedWord4 *row) {
  for (uint32_t x = 0; x < nx; x++) {
    uint64_t w = words[tx[x] | ty_y];
    uint32_t col = static_cast<uint32_t>(w >> 32);
    decode_colors(col, row[x].a, row[x].b);
    row[x].mod = static_cast<uint32_t>(w);
    row[x].mode = col & 1u;
  }
}

inline void decode_row2(const uint64_t *words, const uint32_t *tx,
                        uint32_t ty_y, uint32_t nx, DecodedWord2 *row) {
  for (uint32_t x = 0; x < nx; x++) {
    uint64_t w = words[tx[x] | ty_y];
    uint32_t bits = static_cast<uint32_t>(w);
    uint32_t col = static_cast<uint32_t>(w >> 32);
    DecodedWord2 &d = row[x];
    decode_colors(col, d.a, d.b);
    if ((col & 1u) == 0) {
      d.mode = 0;
      for (uint32_t y = 0; y < 4; y++) {
        for (uint32_t lx = 0; lx < 8; lx++) {
          d.rep[y][lx] = (bits & 1u) ? 8 : 0;
          bits >>= 1;
        }
      }
    } else {
      uint8_t mode = 1;
      if (bits & 1u) {
        mode = (bits & (1u << 20)) ? 3 : 2;
        bits = (bits & (1u << 21)) ? (bits | (1u << 20)) : (bits & ~(1u << 20));
      }
      bits = (bits & 2u) ? (bits | 1u) : (bits & ~1u);
      d.mode = mode;
      for (uint32_t y = 0; y < 4; y++) {
        for (uint32_t lx = (y & 1u); lx < 8; lx += 2) {
          d.rep[y][lx] = kMod0[bits & 3u];
          bits >>= 2;
        }
      }
    }
  }
}

#if defined(POMEHLE_PVRTC_NEON)
inline void blend_pair_neon(uint16x8_t sA, uint16x8_t sB, int16x8_t sh1,
                            int16x8_t sh2, uint8_t w0, uint8_t w1,
                            uint16_t a_mask0, uint16_t a_mask1, uint8_t *dst) {
  uint16x8_t uA = vaddq_u16(vshlq_u16(sA, sh1), vshlq_u16(sA, sh2));
  uint16x8_t uB = vaddq_u16(vshlq_u16(sB, sh1), vshlq_u16(sB, sh2));
  uint16x8_t vw = vcombine_u16(vdup_n_u16(w0), vdup_n_u16(w1));
  uint16x8_t res = vshrq_n_u16(
      vmlaq_u16(vmulq_u16(uA, vsubq_u16(vdupq_n_u16(8), vw)), uB, vw), 3);
  uint16x8_t mask = {0xffff, 0xffff, 0xffff, a_mask0,
                     0xffff, 0xffff, 0xffff, a_mask1};
  vst1_u8(dst, vmovn_u16(vandq_u16(res, mask)));
}

inline uint16x8_t step_u16(uint16x8_t s, int16x8_t d) {
  return vreinterpretq_u16_s16(vaddq_s16(vreinterpretq_s16_u16(s), d));
}
inline int16x8_t diff_u16(uint16x8_t b, uint16x8_t a) {
  return vsubq_s16(vreinterpretq_s16_u16(b), vreinterpretq_s16_u16(a));
}
#else
template <uint32_t W>
inline void
blend_pixel_scalar(const uint8_t *pA, const uint8_t *qA, const uint8_t *rA,
                   const uint8_t *sA, const uint8_t *pB, const uint8_t *qB,
                   const uint8_t *rB, const uint8_t *sB, uint32_t ox,
                   uint32_t oy, uint32_t w, bool pt, uint8_t *dst) {
  constexpr uint32_t rs1 = (W == 4) ? 6 : 7, rs2 = (W == 4) ? 1 : 2;
  constexpr uint32_t as1 = (W == 4) ? 4 : 5, as2 = (W == 4) ? 0 : 1;
  uint32_t wl = W - ox, wt = 4 - oy;
  for (int ch = 0; ch < 4; ch++) {
    uint32_t aS =
        wt * (wl * pA[ch] + ox * qA[ch]) + oy * (wl * rA[ch] + ox * sA[ch]);
    uint32_t bS =
        wt * (wl * pB[ch] + ox * qB[ch]) + oy * (wl * rB[ch] + ox * sB[ch]);
    uint32_t uA =
        ch < 3 ? ((aS >> rs1) + (aS >> rs2)) : ((aS >> as1) + (aS >> as2));
    uint32_t uB =
        ch < 3 ? ((bS >> rs1) + (bS >> rs2)) : ((bS >> as1) + (bS >> as2));
    dst[ch] = (pt && ch == 3)
                  ? 0
                  : static_cast<uint8_t>((uA * (8 - w) + uB * w) >> 3);
  }
}
#endif

void decompress_rows_4bpp(const uint64_t *words, const uint32_t *tx,
                          const uint32_t *ty, uint8_t *out, uint32_t width,
                          uint32_t nx, uint32_t ny, int32_t y_begin,
                          int32_t y_end) {
  const uint32_t x_mask = nx - 1, y_mask = ny - 1;
  std::vector<DecodedWord4> row0(nx), row1(nx);
  DecodedWord4 *top = row0.data(), *bot = row1.data();
  decode_row4(words, tx, ty[(uint32_t)(y_begin + (int32_t)ny) & y_mask], nx,
              top);

#if defined(POMEHLE_PVRTC_NEON)
  const int16x8_t sh1 = {-6, -6, -6, -4, -6, -6, -6, -4};
  const int16x8_t sh2 = {-1, -1, -1, 0, -1, -1, -1, 0};
#endif

  for (int32_t wy = y_begin; wy < y_end; wy++) {
    const uint32_t wy0 = (uint32_t)(wy + (int32_t)ny) & y_mask;
    const uint32_t wy1 = (uint32_t)(wy + 1 + (int32_t)ny) & y_mask;
    decode_row4(words, tx, ty[wy1], nx, bot);

    uint8_t *row_p0 = out + (size_t)(wy0 * 4 + 2) * width * 4;
    uint8_t *row_p1 = row_p0 + (size_t)width * 4;
    uint8_t *row_r0 = out + (size_t)(wy1 * 4) * width * 4;
    uint8_t *row_r1 = row_r0 + (size_t)width * 4;

    for (int32_t wx = -1; wx < (int32_t)nx - 1; wx++) {
      const uint32_t wx0 = (uint32_t)(wx + (int32_t)nx) & x_mask;
      const uint32_t wx1 = (uint32_t)(wx + 1 + (int32_t)nx) & x_mask;
      const DecodedWord4 &P = top[wx0], &Q = top[wx1];
      const DecodedWord4 &R = bot[wx0], &S = bot[wx1];

      const size_t px_off = (size_t)(wx0 * 4 + 2) * 4;
      const size_t qx_off = (size_t)(wx1 * 4) * 4;
      uint8_t *dstL[4] = {row_p0 + px_off, row_p1 + px_off, row_r0 + px_off,
                          row_r1 + px_off};
      uint8_t *dstR[4] = {row_p0 + qx_off, row_p1 + qx_off, row_r0 + qx_off,
                          row_r1 + qx_off};
      const uint32_t modL[4] = {P.mod >> 20, P.mod >> 28, R.mod >> 4,
                                R.mod >> 12};
      const uint32_t modR[4] = {Q.mod >> 16, Q.mod >> 24, S.mod, S.mod >> 8};
      const uint32_t modeL[4] = {P.mode, P.mode, R.mode, R.mode};
      const uint32_t modeR[4] = {Q.mode, Q.mode, S.mode, S.mode};

#if defined(POMEHLE_PVRTC_NEON)
      uint16x8_t pAB = vmovl_u8(vld1_u8(P.a)), qAB = vmovl_u8(vld1_u8(Q.a));
      uint16x8_t rAB = vmovl_u8(vld1_u8(R.a)), sAB = vmovl_u8(vld1_u8(S.a));
      uint16x4_t pA = vget_low_u16(pAB), pB = vget_high_u16(pAB);
      uint16x4_t qA = vget_low_u16(qAB), qB = vget_high_u16(qAB);
      uint16x4_t rA = vget_low_u16(rAB), rB = vget_high_u16(rAB);
      uint16x4_t sA = vget_low_u16(sAB), sB = vget_high_u16(sAB);

      uint16x8_t hAL =
          vcombine_u16(vshl_n_u16(pA, 2), vadd_u16(vmul_n_u16(pA, 3), qA));
      uint16x8_t hAR = vcombine_u16(vshl_n_u16(vadd_u16(pA, qA), 1),
                                    vadd_u16(pA, vmul_n_u16(qA, 3)));
      uint16x8_t bAL =
          vcombine_u16(vshl_n_u16(rA, 2), vadd_u16(vmul_n_u16(rA, 3), sA));
      uint16x8_t bAR = vcombine_u16(vshl_n_u16(vadd_u16(rA, sA), 1),
                                    vadd_u16(rA, vmul_n_u16(sA, 3)));
      uint16x8_t hBL =
          vcombine_u16(vshl_n_u16(pB, 2), vadd_u16(vmul_n_u16(pB, 3), qB));
      uint16x8_t hBR = vcombine_u16(vshl_n_u16(vadd_u16(pB, qB), 1),
                                    vadd_u16(pB, vmul_n_u16(qB, 3)));
      uint16x8_t bBL =
          vcombine_u16(vshl_n_u16(rB, 2), vadd_u16(vmul_n_u16(rB, 3), sB));
      uint16x8_t bBR = vcombine_u16(vshl_n_u16(vadd_u16(rB, sB), 1),
                                    vadd_u16(rB, vmul_n_u16(sB, 3)));

      uint16x8_t sAL = vshlq_n_u16(hAL, 2), sAR = vshlq_n_u16(hAR, 2);
      uint16x8_t sBL = vshlq_n_u16(hBL, 2), sBR = vshlq_n_u16(hBR, 2);
      int16x8_t dAL = diff_u16(bAL, hAL), dAR = diff_u16(bAR, hAR);
      int16x8_t dBL = diff_u16(bBL, hBL), dBR = diff_u16(bBR, hBR);

      for (uint32_t oy = 0; oy < 4; oy++) {
        const uint8_t *tL = modeL[oy] ? kMod1 : kMod0;
        uint32_t c0 = modL[oy] & 3u, c1 = (modL[oy] >> 2) & 3u;
        blend_pair_neon(sAL, sBL, sh1, sh2, tL[c0], tL[c1],
                        (modeL[oy] && c0 == 2) ? 0 : 0xffff,
                        (modeL[oy] && c1 == 2) ? 0 : 0xffff, dstL[oy]);

        const uint8_t *tR = modeR[oy] ? kMod1 : kMod0;
        uint32_t c2 = modR[oy] & 3u, c3 = (modR[oy] >> 2) & 3u;
        blend_pair_neon(sAR, sBR, sh1, sh2, tR[c2], tR[c3],
                        (modeR[oy] && c2 == 2) ? 0 : 0xffff,
                        (modeR[oy] && c3 == 2) ? 0 : 0xffff, dstR[oy]);

        sAL = step_u16(sAL, dAL);
        sAR = step_u16(sAR, dAR);
        sBL = step_u16(sBL, dBL);
        sBR = step_u16(sBR, dBR);
      }
#else
      for (uint32_t oy = 0; oy < 4; oy++) {
        for (uint32_t ox = 0; ox < 4; ox++) {
          uint32_t c = (ox < 2) ? ((modL[oy] >> (ox * 2)) & 3u)
                                : ((modR[oy] >> ((ox - 2) * 2)) & 3u);
          uint32_t mode = ox < 2 ? modeL[oy] : modeR[oy];
          uint8_t *dst =
              ox < 2 ? (dstL[oy] + ox * 4) : (dstR[oy] + (ox - 2) * 4);
          blend_pixel_scalar<4>(P.a, Q.a, R.a, S.a, P.b, Q.b, R.b, S.b, ox, oy,
                                (mode ? kMod1 : kMod0)[c], mode && c == 2, dst);
        }
      }
#endif
    }
    std::swap(top, bot);
  }
}

inline uint8_t sample_rep2(const DecodedWord2 &P, const DecodedWord2 &Q,
                           const DecodedWord2 &R, const DecodedWord2 &S,
                           uint32_t gx, uint32_t gy) {
  const DecodedWord2 &w = (gy < 4) ? ((gx < 8) ? P : Q) : ((gx < 8) ? R : S);
  return w.rep[gy & 3u][gx & 7u];
}

inline uint8_t get_mod2(const DecodedWord2 &P, const DecodedWord2 &Q,
                        const DecodedWord2 &R, const DecodedWord2 &S,
                        uint32_t ox, uint32_t oy) {
  const uint32_t gx = ox + 4, gy = oy + 2;
  const DecodedWord2 &w = (gy < 4) ? ((gx < 8) ? P : Q) : ((gx < 8) ? R : S);
  if (w.mode == 0 || (((gx ^ gy) & 1u) == 0)) {
    return w.rep[gy & 3u][gx & 7u];
  }
  if (w.mode == 1) {
    return (sample_rep2(P, Q, R, S, gx, gy - 1) +
            sample_rep2(P, Q, R, S, gx, gy + 1) +
            sample_rep2(P, Q, R, S, gx - 1, gy) +
            sample_rep2(P, Q, R, S, gx + 1, gy) + 2) >>
           2;
  }
  if (w.mode == 2) {
    return (sample_rep2(P, Q, R, S, gx - 1, gy) +
            sample_rep2(P, Q, R, S, gx + 1, gy) + 1) >>
           1;
  }
  return (sample_rep2(P, Q, R, S, gx, gy - 1) +
          sample_rep2(P, Q, R, S, gx, gy + 1) + 1) >>
         1;
}

void decompress_rows_2bpp(const uint64_t *words, const uint32_t *tx,
                          const uint32_t *ty, uint8_t *out, uint32_t width,
                          uint32_t nx, uint32_t ny, int32_t y_begin,
                          int32_t y_end) {
  const uint32_t x_mask = nx - 1, y_mask = ny - 1;
  std::vector<DecodedWord2> row0(nx), row1(nx);
  DecodedWord2 *top = row0.data(), *bot = row1.data();
  decode_row2(words, tx, ty[(uint32_t)(y_begin + (int32_t)ny) & y_mask], nx,
              top);

#if defined(POMEHLE_PVRTC_NEON)
  const int16x8_t sh1 = {-7, -7, -7, -5, -7, -7, -7, -5};
  const int16x8_t sh2 = {-2, -2, -2, -1, -2, -2, -2, -1};
#endif

  for (int32_t wy = y_begin; wy < y_end; wy++) {
    const uint32_t wy0 = (uint32_t)(wy + (int32_t)ny) & y_mask;
    const uint32_t wy1 = (uint32_t)(wy + 1 + (int32_t)ny) & y_mask;
    decode_row2(words, tx, ty[wy1], nx, bot);

    uint8_t *row_p0 = out + (size_t)(wy0 * 4 + 2) * width * 4;
    uint8_t *row_p1 = row_p0 + (size_t)width * 4;
    uint8_t *row_r0 = out + (size_t)(wy1 * 4) * width * 4;
    uint8_t *row_r1 = row_r0 + (size_t)width * 4;

    for (int32_t wx = -1; wx < (int32_t)nx - 1; wx++) {
      const uint32_t wx0 = (uint32_t)(wx + (int32_t)nx) & x_mask;
      const uint32_t wx1 = (uint32_t)(wx + 1 + (int32_t)nx) & x_mask;
      const DecodedWord2 &P = top[wx0], &Q = top[wx1];
      const DecodedWord2 &R = bot[wx0], &S = bot[wx1];

      const size_t px_off = (size_t)(wx0 * 8 + 4) * 4;
      const size_t qx_off = (size_t)(wx1 * 8) * 4;
      uint8_t *dstL[4] = {row_p0 + px_off, row_p1 + px_off, row_r0 + px_off,
                          row_r1 + px_off};
      uint8_t *dstR[4] = {row_p0 + qx_off, row_p1 + qx_off, row_r0 + qx_off,
                          row_r1 + qx_off};

#if defined(POMEHLE_PVRTC_NEON)
      uint16x8_t pAB = vmovl_u8(vld1_u8(P.a)), qAB = vmovl_u8(vld1_u8(Q.a));
      uint16x8_t rAB = vmovl_u8(vld1_u8(R.a)), sAB = vmovl_u8(vld1_u8(S.a));
      uint16x4_t pA = vget_low_u16(pAB), pB = vget_high_u16(pAB);
      uint16x4_t qA = vget_low_u16(qAB), qB = vget_high_u16(qAB);
      uint16x4_t rA = vget_low_u16(rAB), rB = vget_high_u16(rAB);
      uint16x4_t sA = vget_low_u16(sAB), sB = vget_high_u16(sAB);

      uint16x8_t sAv[4], sBv[4];
      int16x8_t dAv[4], dBv[4];
      for (uint32_t p = 0; p < 4; p++) {
        uint16_t x0 = p * 2, x1 = p * 2 + 1;
        uint16x8_t hA =
            vcombine_u16(vmla_n_u16(vmul_n_u16(pA, 8 - x0), qA, x0),
                         vmla_n_u16(vmul_n_u16(pA, 8 - x1), qA, x1));
        uint16x8_t bA =
            vcombine_u16(vmla_n_u16(vmul_n_u16(rA, 8 - x0), sA, x0),
                         vmla_n_u16(vmul_n_u16(rA, 8 - x1), sA, x1));
        uint16x8_t hB =
            vcombine_u16(vmla_n_u16(vmul_n_u16(pB, 8 - x0), qB, x0),
                         vmla_n_u16(vmul_n_u16(pB, 8 - x1), qB, x1));
        uint16x8_t bB =
            vcombine_u16(vmla_n_u16(vmul_n_u16(rB, 8 - x0), sB, x0),
                         vmla_n_u16(vmul_n_u16(rB, 8 - x1), sB, x1));
        sAv[p] = vshlq_n_u16(hA, 2);
        sBv[p] = vshlq_n_u16(hB, 2);
        dAv[p] = diff_u16(bA, hA);
        dBv[p] = diff_u16(bB, hB);
      }
      for (uint32_t oy = 0; oy < 4; oy++) {
        for (uint32_t p = 0; p < 4; p++) {
          uint8_t *dst = p < 2 ? (dstL[oy] + p * 8) : (dstR[oy] + (p - 2) * 8);
          blend_pair_neon(
              sAv[p], sBv[p], sh1, sh2, get_mod2(P, Q, R, S, p * 2, oy),
              get_mod2(P, Q, R, S, p * 2 + 1, oy), 0xffff, 0xffff, dst);
          sAv[p] = step_u16(sAv[p], dAv[p]);
          sBv[p] = step_u16(sBv[p], dBv[p]);
        }
      }
#else
      for (uint32_t oy = 0; oy < 4; oy++) {
        for (uint32_t ox = 0; ox < 8; ox++) {
          uint8_t *dst =
              ox < 4 ? (dstL[oy] + ox * 4) : (dstR[oy] + (ox - 4) * 4);
          blend_pixel_scalar<8>(P.a, Q.a, R.a, S.a, P.b, Q.b, R.b, S.b, ox, oy,
                                get_mod2(P, Q, R, S, ox, oy), false, dst);
        }
      }
#endif
    }
    std::swap(top, bot);
  }
}

struct Job {
  const uint64_t *words;
  const uint32_t *tx, *ty;
  uint8_t *out;
  uint32_t width, nx, ny, num_threads;
  int32_t row_begin, row_end;
  bool is_2bit;
};

// Persistent worker pool avoids spawning OS threads on every texture upload.
struct ThreadPool {
  static constexpr uint32_t kMaxWorkers = 7;
  std::mutex call_mu, mu;
  std::condition_variable cv_start, cv_done;
  uint32_t worker_count = 0, active = 0;
  uint64_t epoch = 0;
  Job job{};

  void run_slice(uint32_t tid) {
    int32_t total = job.row_end - job.row_begin;
    int32_t chunk =
        (total + (int32_t)job.num_threads - 1) / (int32_t)job.num_threads;
    int32_t b = job.row_begin + (int32_t)tid * chunk;
    int32_t e = std::min(b + chunk, job.row_end);
    if (b >= e) {
      return;
    }
    if (job.is_2bit) {
      decompress_rows_2bpp(job.words, job.tx, job.ty, job.out, job.width,
                           job.nx, job.ny, b, e);
    } else {
      decompress_rows_4bpp(job.words, job.tx, job.ty, job.out, job.width,
                           job.nx, job.ny, b, e);
    }
  }

  void worker_loop(uint32_t id) {
    for (uint64_t seen = 0;;) {
      {
        std::unique_lock<std::mutex> lk(mu);
        cv_start.wait(lk, [&] { return epoch != seen; });
        seen = epoch;
      }
      if (id < job.num_threads) {
        run_slice(id);
        std::lock_guard<std::mutex> lk(mu);
        if (--active == 0) {
          cv_done.notify_one();
        }
      }
    }
  }

  void dispatch(const Job &j) {
    std::lock_guard<std::mutex> call_lk(call_mu);
    uint32_t needed = std::min(j.num_threads - 1, kMaxWorkers);
    while (worker_count < needed) {
      uint32_t id = ++worker_count;
      std::thread([this, id] { worker_loop(id); }).detach();
    }
    {
      std::lock_guard<std::mutex> lk(mu);
      job = j;
      active = needed;
      epoch++;
    }
    cv_start.notify_all();
    run_slice(0);
    std::unique_lock<std::mutex> lk(mu);
    cv_done.wait(lk, [&] { return active == 0; });
  }
};

uint32_t decompress_impl(const void *pvrtc_data, bool is_2bit, uint32_t width,
                         uint32_t height, uint8_t *rgba_data,
                         uint32_t max_threads) {
  const uint32_t word_width = is_2bit ? 8u : 4u;
  const uint32_t true_w = std::max(width, is_2bit ? 16u : 8u);
  const uint32_t true_h = std::max(height, 8u);
  const uint32_t nx = true_w / word_width, ny = true_h / 4u;

  std::vector<uint8_t> tmp;
  uint8_t *dst = rgba_data;
  if (true_w != width || true_h != height) {
    tmp.resize((size_t)true_w * true_h * 4);
    dst = tmp.data();
  }

  std::vector<uint32_t> tx, ty;
  build_twiddle_luts(nx, ny, tx, ty);
  const auto *words = static_cast<const uint64_t *>(pvrtc_data);

  const uint32_t threads =
      std::min<uint32_t>({max_threads, ny, ThreadPool::kMaxWorkers + 1});
  if (threads > 1 && ny >= 8 && (uint64_t)true_w * true_h >= 64 * 64) {
    static auto *pool = new ThreadPool();
    pool->dispatch(Job{words, tx.data(), ty.data(), dst, true_w, nx, ny,
                       threads, -1, (int32_t)ny - 1, is_2bit});
  } else if (is_2bit) {
    decompress_rows_2bpp(words, tx.data(), ty.data(), dst, true_w, nx, ny, -1,
                         (int32_t)ny - 1);
  } else {
    decompress_rows_4bpp(words, tx.data(), ty.data(), dst, true_w, nx, ny, -1,
                         (int32_t)ny - 1);
  }

  if (dst != rgba_data) {
    for (uint32_t y = 0; y < height; y++) {
      std::memcpy(rgba_data + (size_t)y * width * 4,
                  dst + (size_t)y * true_w * 4, (size_t)width * 4);
    }
  }
  return true_w * true_h / (word_width / 2);
}

} // namespace

extern "C" {

uint32_t PomeHLE_decompress_pvrtc(const void *pvrtc_data, bool is_2bit,
                                  uint32_t width, uint32_t height,
                                  uint8_t *rgba_data) {
  return decompress_impl(pvrtc_data, is_2bit, width, height, rgba_data, 1);
}

uint32_t PomeHLE_decompress_pvrtc_mt(const void *pvrtc_data, bool is_2bit,
                                     uint32_t width, uint32_t height,
                                     uint8_t *rgba_data, uint32_t max_threads) {
  return decompress_impl(pvrtc_data, is_2bit, width, height, rgba_data,
                         max_threads);
}

} // extern "C"
