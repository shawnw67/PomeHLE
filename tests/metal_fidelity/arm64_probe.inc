// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#include <float.h>
#include <limits.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

// Keep the inputs ordered as in src/arm64_session/fidelity_math.rs.
// Ignore NaN payloads, but preserve subnormals and signed zero exactly.
static uint64_t arm_bits64(double x) {
    uint64_t bits;
    memcpy(&bits, &x, sizeof bits);
    return isnan(x) ? UINT64_C(0x7ff8000000000000) : bits;
}
static uint64_t arm_bits32(float x) {
    uint32_t bits;
    memcpy(&bits, &x, sizeof bits);
    return isnan(x) ? UINT32_C(0x7fc00000) : bits;
}
static void arm_sample(const char *symbol, unsigned i, unsigned j, uint64_t value, uint64_t out) {
    printf("TRACE_IOS family=arm64 case=%s_%u_%u value=%llx,%llx\n", symbol, i, j,
           (unsigned long long)value, (unsigned long long)out);
}

static void probe_arm64(void) {
    static const int powers[] = {INT_MIN, -1075, -1074, -1024, -150, -149, -128, -1, 0,
                                 1, 127, 128, 149, 150, 1024, 1074, 1075, INT_MAX};
    // Volatile function pointers force real library calls, including at -Os.
#define ARM_CALL(fn, ...) ({ __typeof__(&fn) volatile ptr = &fn; ptr(__VA_ARGS__); })
#define ARM_PRECISION(T, S, BITS, MIN_NORMAL, TINY, LARGEST_SUB, BEFORE_1024, MAXIMUM) do { \
    const T inputs[] = {0., -0., 1., -1., -1.25, 0.5, 2., MIN_NORMAL, TINY, \
                        LARGEST_SUB, BEFORE_1024, MAXIMUM, INFINITY, -INFINITY, NAN}; \
    for (unsigned i = 0; i < sizeof inputs / sizeof *inputs; ++i) { \
        T x = inputs[i]; \
        for (unsigned j = 0; j < sizeof powers / sizeof *powers; ++j) { \
            arm_sample("ldexp" #S, i, j, BITS(ARM_CALL(ldexp##S, x, powers[j])), 0); \
            arm_sample("scalbn" #S, i, j, BITS(ARM_CALL(scalbn##S, x, powers[j])), 0); \
        } \
        arm_sample("logb" #S, i, 0, BITS(ARM_CALL(logb##S, x)), 0); \
        T integral = 0, part = ARM_CALL(modf##S, x, &integral); \
        arm_sample("modf" #S, i, 0, BITS(part), BITS(integral)); \
        int exponent = 0; \
        part = ARM_CALL(frexp##S, x, &exponent); \
        arm_sample("frexp" #S, i, 0, BITS(part), isfinite(x) ? (uint32_t)exponent : 0); \
    } \
    const T ties[] = {0., -0., .5, -.5, 1.5, -1.5, 2.5, -2.5, 3.25, -3.75, 0x1p40, -0x1p40}; \
    for (unsigned i = 0; i < sizeof ties / sizeof *ties; ++i) { \
        T x = ties[i]; \
        arm_sample("round" #S, i, 0, BITS(ARM_CALL(round##S, x)), 0); \
        arm_sample("rint" #S, i, 0, BITS(ARM_CALL(rint##S, x)), 0); \
        arm_sample("nearbyint" #S, i, 0, BITS(ARM_CALL(nearbyint##S, x)), 0); \
        arm_sample("lround" #S, i, 0, (uint64_t)ARM_CALL(lround##S, x), 0); \
        arm_sample("llround" #S, i, 0, (uint64_t)ARM_CALL(llround##S, x), 0); \
        arm_sample("lrint" #S, i, 0, (uint64_t)ARM_CALL(lrint##S, x), 0); \
        arm_sample("llrint" #S, i, 0, (uint64_t)ARM_CALL(llrint##S, x), 0); \
    } \
    const T pairs[][2] = {{0.,-0.},{-0.,0.},{0.,-1.},{-0.,1.},{1.,2.},{1.,0.}, \
                          {-1.,-2.},{TINY,0.},{NAN,3.},{3.,NAN},{INFINITY,1.},{-5.25,2.}}; \
    for (unsigned i = 0; i < sizeof pairs / sizeof *pairs; ++i) { \
        T x = pairs[i][0], y = pairs[i][1]; \
        arm_sample("nextafter" #S, i, 0, BITS(ARM_CALL(nextafter##S, x, y)), 0); \
        arm_sample("copysign" #S, i, 0, BITS(ARM_CALL(copysign##S, x, y)), 0); \
        arm_sample("fmin" #S, i, 0, BITS(ARM_CALL(fmin##S, x, y)), 0); \
        arm_sample("fmax" #S, i, 0, BITS(ARM_CALL(fmax##S, x, y)), 0); \
        arm_sample("fmod" #S, i, 0, BITS(ARM_CALL(fmod##S, x, y)), 0); \
    } \
    for (unsigned i = 0; i < sizeof inputs / sizeof *inputs; ++i) { \
        arm_sample("ilogb" #S, i, 0, (uint32_t)ARM_CALL(ilogb##S, inputs[i]), 0); \
    } \
    for (unsigned i = 0; i < sizeof pairs / sizeof *pairs; ++i) { \
        arm_sample("fdim" #S, i, 0, BITS(ARM_CALL(fdim##S, pairs[i][0], pairs[i][1])), 0); \
    } \
    const T divisions[][2] = {{5,2},{7,2},{-7,2},{7,-2},{-5,-2},{33,2},{35,2},{-35,2}, \
                              {-0.,3},{TINY,MIN_NORMAL},{MIN_NORMAL,TINY},{MAXIMUM,3}}; \
    for (unsigned i = 0; i < sizeof divisions / sizeof *divisions; ++i) { \
        T x = divisions[i][0], y = divisions[i][1]; \
        arm_sample("remainder" #S, i, 0, BITS(ARM_CALL(remainder##S, x, y)), 0); \
        int q = 0; \
        T rem = ARM_CALL(remquo##S, x, y, &q); \
        arm_sample("remquo" #S, i, 0, BITS(rem), (uint32_t)(q % 8)); \
    } \
    const T delta = sizeof(T) == 4 ? 0x1p-13 : 0x1p-27; \
    const T triples[][3] = {{1+delta,1-delta,-1},{MAXIMUM,2,-MAXIMUM},{-0.,2,-0.}, \
                            {MIN_NORMAL,.5,TINY},{TINY,.5,TINY},{3,-2,6},{2,3,.5}, \
                            {INFINITY,0,1},{INFINITY,2,-INFINITY},{-INFINITY,1,2}, \
                            {1,2,NAN},{-1,2,-3}}; \
    for (unsigned i = 0; i < sizeof triples / sizeof *triples; ++i) { \
        T x = triples[i][0], y = triples[i][1], z = triples[i][2]; \
        arm_sample("fma" #S, i, 0, BITS(ARM_CALL(fma##S, x, y, z)), 0); \
    } \
} while (0)
    ARM_PRECISION(double, , arm_bits64, DBL_MIN, 0x1p-1074, 0x0.fffffffffffffp-1022,
                  0x1.fffffffffffffp9, DBL_MAX);
    ARM_PRECISION(float, f, arm_bits32, FLT_MIN, 0x1p-149f, 0x0.fffffep-126f, 0x1.fffffep9f, FLT_MAX);
#undef ARM_PRECISION
#undef ARM_CALL
}
