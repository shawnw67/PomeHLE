// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// One position-independent leaf. On iOS the signed binary executes it
// directly. Android copies only the instructions into the Mach-O fixture.
// x0 advances through a uint64_t output array. x1 and x2 hold the inputs.
.text
.p2align 2
.globl _pome_ops
_pome_ops:
    mrs x12, fpcr
    mrs x13, fpsr
    msr fpcr, xzr
    msr fpsr, xzr
    and x4, x12, #0x3c00000
    str x4, [x0], #8  // fp_mode
    adds x4, x1, x2
    str x4, [x0], #8  // adds
    mrs x4, nzcv
    str x4, [x0], #8  // adds_nzcv
    adcs x4, x2, x1
    str x4, [x0], #8  // adcs
    mrs x4, nzcv
    str x4, [x0], #8  // adcs_nzcv
    sbcs x4, x1, x2
    str x4, [x0], #8  // sbcs
    mrs x4, nzcv
    str x4, [x0], #8  // sbcs_nzcv
    csneg x4, x1, x2, hi
    str x4, [x0], #8  // csneg
    ccmp x1, x2, #5, mi
    mrs x4, nzcv
    str x4, [x0], #8  // ccmp
    smulh x4, x1, x2
    str x4, [x0], #8  // smulh
    umulh x4, x1, x2
    str x4, [x0], #8  // umulh
    sdiv x4, x1, x2
    str x4, [x0], #8  // sdiv
    udiv x4, x1, x2
    str x4, [x0], #8  // udiv
    ror x4, x1, x2
    str x4, [x0], #8  // rorv
    extr x4, x2, x1, #17
    str x4, [x0], #8  // extr
    cls x4, x1
    str x4, [x0], #8  // cls
    clz w4, w1
    str x4, [x0], #8  // clz
    rbit x4, x2
    str x4, [x0], #8  // rbit
    rev16 x4, x1
    str x4, [x0], #8  // rev16
    sbfx x4, x1, #11, #20
    str x4, [x0], #8  // sbfm
    mov x4, x2
    bfi x4, x1, #9, #31
    str x4, [x0], #8  // bfi
    smaddl x4, w1, w2, x2
    str x4, [x0], #8  // smaddl
    umaddl x4, w2, w1, x1
    str x4, [x0], #8  // umaddl
    stlr x1, [x0]
1:  ldaxr x4, [x0]
    eor x4, x4, x2
    stlxr w5, x4, [x0]
    cbnz w5, 1b
    ldar x4, [x0]
    str x4, [x0], #8  // ldaxr_stlxr
    fmov d0, x1
    fmov d1, x2
    frintn d2, d0
    str d2, [x0], #8  // frintn
    frinta d2, d0
    str d2, [x0], #8  // frinta
    frintm d2, d0
    str d2, [x0], #8  // frintm
    frintp d2, d0
    str d2, [x0], #8  // frintp
    frintz d2, d0
    str d2, [x0], #8  // frintz
    frintx d2, d0
    str d2, [x0], #8  // frintx
    fcvtas x4, d0
    str x4, [x0], #8  // fcvtas
    fcvtns x4, d0
    str x4, [x0], #8  // fcvtns
    fcvtms x4, d0
    str x4, [x0], #8  // fcvtms
    fcvtps x4, d0
    str x4, [x0], #8  // fcvtps
    fcvtzs x4, d0
    str x4, [x0], #8  // fcvtzs
    fcvtzu x4, d0
    str x4, [x0], #8  // fcvtzu
    fcmp d0, d1
    mrs x4, nzcv
    str x4, [x0], #8  // fcmp
    fcsel d2, d1, d0, gt
    str d2, [x0], #8  // fcsel
    fmadd d2, d0, d1, d0
    str d2, [x0], #8  // fmadd
    fmsub d2, d0, d1, d1
    str d2, [x0], #8  // fmsub
    mrs x4, fpsr
    and x4, x4, #0x1f
    str x4, [x0], #8  // fpsr
    ins v0.d[1], x2
    rev64 v1.16b, v0.16b
    msr fpsr, xzr
    sqadd v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // sqadd
    umov x4, v2.d[1]
    str x4, [x0], #8  // sqadd_hi
    uqsub v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // uqsub
    umov x4, v2.d[1]
    str x4, [x0], #8  // uqsub_hi
    sqrdmulh v2.4s, v0.4s, v1.4s
    str d2, [x0], #8  // sqrdmulh
    umov x4, v2.d[1]
    str x4, [x0], #8  // sqrdmulh_hi
    sshl v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // sshl
    umov x4, v2.d[1]
    str x4, [x0], #8  // sshl_hi
    tbl v2.16b, {v0.16b}, v1.16b
    str d2, [x0], #8  // tbl
    umov x4, v2.d[1]
    str x4, [x0], #8  // tbl_hi
    ext v2.16b, v0.16b, v1.16b, #5
    str d2, [x0], #8  // ext
    umov x4, v2.d[1]
    str x4, [x0], #8  // ext_hi
    zip2 v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // zip2
    umov x4, v2.d[1]
    str x4, [x0], #8  // zip2_hi
    uzp1 v2.4s, v0.4s, v1.4s
    str d2, [x0], #8  // uzp1
    umov x4, v2.d[1]
    str x4, [x0], #8  // uzp1_hi
    trn2 v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // trn2
    umov x4, v2.d[1]
    str x4, [x0], #8  // trn2_hi
    cnt v2.16b, v0.16b
    str d2, [x0], #8  // cnt
    umov x4, v2.d[1]
    str x4, [x0], #8  // cnt_hi
    sqrshrn v2.4h, v0.4s, #7
    str d2, [x0], #8  // sqrshrn
    uaddlv h2, v0.16b
    str d2, [x0], #8  // uaddlv
    mrs x4, fpsr
    and x4, x4, #0x8000000
    str x4, [x0], #8  // qc
    // Darwin leaf functions may use all 128 bytes below SP. MRS must
    // leave them intact, even if a guest implementation calls a helper.
    mov x16, x1
    mov x17, x2
    mov v16.16b, v0.16b
    mov v31.16b, v1.16b
    mov x14, x30
    cmp x1, x2
    stp x1, x2, [sp, #-16]
    stp x1, x2, [sp, #-32]
    stp x1, x2, [sp, #-48]
    stp x1, x2, [sp, #-64]
    stp x1, x2, [sp, #-80]
    stp x1, x2, [sp, #-96]
    stp x1, x2, [sp, #-112]
    stp x1, x2, [sp, #-128]
    mrs x9, tpidrro_el0
    mrs x4, nzcv
    str x4, [x0], #8  // mrs_nzcv
    str x16, [x0], #8  // mrs_x16
    str x17, [x0], #8  // mrs_x17
    str d16, [x0], #8  // mrs_q16
    umov x4, v31.d[1]
    str x4, [x0], #8  // mrs_q31
    mrs x4, fpcr
    str x4, [x0], #8  // mrs_fpcr
    mrs x4, fpsr
    and x4, x4, #0x8000000
    str x4, [x0], #8  // mrs_fpsr
    mrs x16, tpidrro_el0
    cmp x9, x16
    cset x4, eq
    str x4, [x0], #8  // mrs_rd16
    mrs x17, tpidrro_el0
    cmp x9, x17
    cset x4, eq
    str x4, [x0], #8  // mrs_rd17
    mrs x30, tpidrro_el0
    cmp x9, x30
    cset x4, eq
    str x4, [x0], #8  // mrs_rd30
    mrs x10, tpidr_el0
    mrs x11, tpidr_el0
    cmp x10, x11
    cset x4, eq
    str x4, [x0], #8  // mrs_rw
    sub x5, sp, #128
    mov x4, #0
2:  ldp x6, x7, [x5], #16
    cmp x6, x1
    cinc x4, x4, eq
    cmp x7, x2
    cinc x4, x4, eq
    cmp sp, x5
    b.ne 2b
    str x4, [x0], #8  // mrs_red_zone

    // A thread-register read is also transparent with non-default FP
    // control, sticky exception flags, and a live saturation bit.
    mov x4, #0x2800000       // default NaN, round toward minus infinity
    msr fpcr, x4
    mov x4, #0x11
    orr x4, x4, #0x8000000   // IOC, IXC, QC
    msr fpsr, x4
    mrs x3, tpidr_el0
    mrs x4, fpcr
    str x4, [x0], #8  // mrs_keep_fpcr
    mrs x4, fpsr
    str x4, [x0], #8  // mrs_keep_fpsr
    cmp x3, x11
    cset x4, eq
    str x4, [x0], #8  // mrs_rd3

    msr fpsr, xzr
    fmov d0, x1
    fmov d1, x2
    frinti d2, d0
    str d2, [x0], #8  // frinti_down
    scvtf d2, x1, #7
    str d2, [x0], #8  // scvtf_fixed
    ucvtf d2, x2, #13
    str d2, [x0], #8  // ucvtf_fixed
    cmp x1, x2
    fccmp d0, d1, #5, ne
    mrs x4, nzcv
    str x4, [x0], #8  // fccmp
    mov x4, #0x7ff8000000000000
    fmov d3, x4
    fminnm d2, d0, d3
    str d2, [x0], #8  // fminnm_nan
    fmaxnm d2, d0, d1
    str d2, [x0], #8  // fmaxnm
    fsqrt d2, d0
    str d2, [x0], #8  // fsqrt_down
    fnmadd d2, d0, d1, d1
    str d2, [x0], #8  // fnmadd
    fnmsub d2, d0, d1, d0
    str d2, [x0], #8  // fnmsub
    fdiv d2, d0, d1
    str d2, [x0], #8  // fdiv_down
    mrs x4, fpsr
    and x4, x4, #0x1f
    str x4, [x0], #8  // fp_down_flags
    msr fpcr, xzr

    smsubl x4, w1, w2, x1
    str x4, [x0], #8  // smsubl
    umsubl x4, w2, w1, x2
    str x4, [x0], #8  // umsubl
    madd w4, w1, w2, w1
    str x4, [x0], #8  // madd_w
    msub x4, x2, x1, x2
    str x4, [x0], #8  // msub
    subs x4, x1, w2, sxtw #3
    str x4, [x0], #8  // subs_sxtw
    csinc w4, w1, w2, hs
    str x4, [x0], #8  // csinc_w
    csinv x4, x2, x1, lt
    str x4, [x0], #8  // csinv
    ccmn x1, x2, #9, pl
    mrs x4, nzcv
    str x4, [x0], #8  // ccmn
    asr x4, x2, x1
    str x4, [x0], #8  // asrv
    lsl w4, w2, w1
    str x4, [x0], #8  // lslv_w
    lsr x4, x1, x2
    str x4, [x0], #8  // lsrv
    ubfx x4, x2, #22, #41
    str x4, [x0], #8  // ubfx
    rev32 x4, x1
    str x4, [x0], #8  // rev32

    // Use only the next one or two output slots as scratch. Do not
    // depend on the address of the buffer or on prior runs' contents.
    str x1, [x0]
    mov w5, #7
    ldrsb x4, [x0, w5, uxtw]
    str x4, [x0], #8  // ldrsb_indexed
    stp x1, x2, [x0]
    ldursh x4, [x0, #7]
    str x4, [x0], #8  // ldursh_unaligned
    str x2, [x0]
    mov w5, #1
    ldrsw x4, [x0, w5, sxtw #2]
    str x4, [x0], #8  // ldrsw_scaled
    stp w2, w1, [x0]
    mov x6, x0
    ldpsw x4, x5, [x6], #8
    eor x4, x4, x5, ror #13
    sub x6, x6, x0
    add x4, x4, x6
    str x4, [x0], #8  // ldpsw_post

    // Exclusive operations report the final value, never the retry count.
    stlrb w1, [x0]
3:  ldaxrb w4, [x0]
    add w4, w4, w2
    stlxrb w5, w4, [x0]
    cbnz w5, 3b
    ldarb w4, [x0]
    str x4, [x0], #8  // ldaxrb_stlxrb
    strh w2, [x0]
4:  ldxrh w4, [x0]
    sub w4, w4, w1
    stxrh w5, w4, [x0]
    cbnz w5, 4b
    ldrh w4, [x0]
    str x4, [x0], #8  // ldxrh_stxrh
    stp w2, w1, [x0]
5:  ldaxp w4, w5, [x0]
    eor w4, w4, w1
    add w5, w5, w2
    stlxp w6, w4, w5, [x0]
    cbnz w6, 5b
    ldar x4, [x0]
    str x4, [x0], #8  // ldaxp_stlxp_w
    str x1, [x0]
    ldxr x4, [x0]
    clrex
    stxr w5, x2, [x0]
    str x5, [x0], #8  // clrex_stxr

    fmov d0, x1
    ins v0.d[1], x2
    rev64 v1.16b, v0.16b
    xtn v2.8b, v0.8h
    str d2, [x0], #8  // xtn
    xtn2 v2.16b, v1.8h
    umov x4, v2.d[1]
    str x4, [x0], #8  // xtn2
    sqxtun v2.4h, v0.4s
    str d2, [x0], #8  // sqxtun
    uqrshrn v2.4h, v1.4s, #11
    str d2, [x0], #8  // uqrshrn
    ushll2 v2.8h, v0.16b, #4
    str d2, [x0], #8  // ushll2
    smull2 v2.4s, v0.8h, v1.8h
    str d2, [x0], #8  // smull2
    smlal v2.4s, v0.4h, v1.4h
    str d2, [x0], #8  // smlal
    sadalp v2.4s, v1.8h
    str d2, [x0], #8  // sadalp
    addp v2.4s, v2.4s, v0.4s
    str d2, [x0], #8  // addp
    tbx v2.16b, {v0.16b, v1.16b}, v1.16b
    str d2, [x0], #8  // tbx_pair
    bsl v2.16b, v1.16b, v0.16b
    umov x4, v2.d[1]
    str x4, [x0], #8  // bsl_hi
    // Convert integer lanes first so even arbitrary input bits produce
    // finite operands for vector multiply-add and horizontal maximum.
    scvtf v3.4s, v0.4s
    ucvtf v4.4s, v1.4s
    movi v2.4s, #0
    fmla v2.4s, v3.4s, v4.4s
    str d2, [x0], #8  // fmla_vec
    fmaxnmv s3, v2.4s
    fmov w4, s3
    str x4, [x0], #8  // fmaxnmv
    cmeq v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // cmeq
    cmge v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // cmge
    cmgt v2.4s, v0.4s, v1.4s
    str d2, [x0], #8  // cmgt
    cmhi v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // cmhi
    cmhs v2.4s, v0.4s, v1.4s
    str d2, [x0], #8  // cmhs
    cmtst v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // cmtst
    sshr v2.16b, v0.16b, #3
    str d2, [x0], #8  // sshr
    ushr v2.8h, v0.8h, #7
    str d2, [x0], #8  // ushr
    srshr v2.8h, v0.8h, #5
    str d2, [x0], #8  // srshr
    urshr v2.4s, v0.4s, #9
    str d2, [x0], #8  // urshr
    shl v2.8h, v0.8h, #3
    str d2, [x0], #8  // shl
    ushl v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // ushl
    srshl v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // srshl
    urshl v2.4s, v0.4s, v1.4s
    str d2, [x0], #8  // urshl
    trn1 v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // trn1
    zip1 v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // zip1
    uzp2 v2.4s, v0.4s, v1.4s
    str d2, [x0], #8  // uzp2
    rev32 v2.16b, v0.16b
    str d2, [x0], #8  // rev32_vec
    rev64 v2.16b, v0.16b
    str d2, [x0], #8  // rev64
    dup v2.8h, v0.h[5]
    str d2, [x0], #8  // dup

    // Additional baseline ARMv8.0 SIMD coverage. Use a 64-byte-aligned
    // region of a temporary stack allocation initialized from x1 and x2.
    sub sp, sp, #128
    add x6, sp, #63
    and x6, x6, #-64
    stp x1, x2, [x6]
    stp x1, x2, [x6, #16]
    stp x1, x2, [x6, #32]
    stp x1, x2, [x6, #48]
    ld2 {v2.16b, v3.16b}, [x6]
    str d2, [x0], #8  // ld2
    ld3 {v2.8h, v3.8h, v4.8h}, [x6]
    str d2, [x0], #8  // ld3
    ld4 {v2.4s, v3.4s, v4.4s, v5.4s}, [x6]
    str d2, [x0], #8  // ld4
    add sp, sp, #128
    sabd v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // sabd
    uabd v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // uabd
    mov v2.16b, v1.16b
    saba v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // saba
    mov v2.16b, v0.16b
    uaba v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // uaba
    shadd v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // shadd
    uhadd v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // uhadd
    srhadd v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // srhadd
    urhadd v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // urhadd
    shsub v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // shsub
    uhsub v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // uhsub
    sabdl v2.8h, v0.8b, v1.8b
    str d2, [x0], #8  // sabdl
    uabdl v2.8h, v0.8b, v1.8b
    str d2, [x0], #8  // uabdl
    ssubl v2.4s, v0.4h, v1.4h
    str d2, [x0], #8  // ssubl
    usubl v2.4s, v0.4h, v1.4h
    str d2, [x0], #8  // usubl
    sqdmulh v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // sqdmulh
    sqdmull v2.4s, v0.4h, v1.4h
    str d2, [x0], #8  // sqdmull
    sqdmull2 v2.4s, v0.8h, v1.8h
    str d2, [x0], #8  // sqdmull2
    mov v2.16b, v0.16b
    sqdmlal v2.4s, v0.4h, v1.4h
    str d2, [x0], #8  // sqdmlal
    umull v2.4s, v0.4h, v1.4h
    str d2, [x0], #8  // umull
    umull2 v2.4s, v0.8h, v1.8h
    str d2, [x0], #8  // umull2
    mov v2.16b, v1.16b
    umlal v2.4s, v0.4h, v1.4h
    str d2, [x0], #8  // umlal
    mov v2.16b, v0.16b
    smlal2 v2.4s, v0.8h, v1.8h
    str d2, [x0], #8  // smlal2
    movi v2.16b, #0
    addv h2, v0.8h
    str d2, [x0], #8  // addv
    movi v2.16b, #0
    saddlv h2, v0.16b
    str d2, [x0], #8  // saddlv
    smax v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // smax
    umin v2.4s, v0.4s, v1.4s
    str d2, [x0], #8  // umin
    mul v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // mul
    mov v2.16b, v0.16b
    mla v2.8h, v0.8h, v1.8h
    str d2, [x0], #8  // mla
    abs v2.16b, v0.16b
    str d2, [x0], #8  // abs

    // Logical and conditional operations, narrowing, saturating arithmetic and reductions.
    cmp x1, x2
    adc x4, x1, x2
    str x4, [x0], #8  // adc
    cmp x1, x2
    sbc x4, x1, x2
    str x4, [x0], #8  // sbc
    orn x4, x1, x2
    str x4, [x0], #8  // orn
    eon x4, x1, x2
    str x4, [x0], #8  // eon
    bic x4, x1, x2
    str x4, [x0], #8  // bic
    ands x4, x1, x2
    str x4, [x0], #8  // ands
    cmp x1, x2
    csneg w4, w1, w2, eq
    str x4, [x0], #8  // csneg_w
    cmp x1, x2
    cinc x4, x1, eq
    str x4, [x0], #8  // cinc
    ubfiz x4, x1, #8, #16
    str x4, [x0], #8  // ubfiz
    mov x4, x2
    bfxil x4, x1, #8, #16
    str x4, [x0], #8  // bfxil
    smnegl x4, w1, w2
    str x4, [x0], #8  // smnegl
    umnegl x4, w1, w2
    str x4, [x0], #8  // umnegl
    sqabs v2.16b, v0.16b
    str d2, [x0], #8  // sqabs
    sqneg v2.16b, v0.16b
    str d2, [x0], #8  // sqneg
    sqsub v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // sqsub
    uqadd v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // uqadd
    sqshl v2.16b, v0.16b, #1
    str d2, [x0], #8  // sqshl
    uqshl v2.16b, v0.16b, #1
    str d2, [x0], #8  // uqshl
    sqshlu v2.16b, v0.16b, #1
    str d2, [x0], #8  // sqshlu
    sqxtn v2.8b, v0.8h
    str d2, [x0], #8  // sqxtn
    uqxtn v2.8b, v0.8h
    str d2, [x0], #8  // uqxtn
    shrn v2.8b, v0.8h, #3
    str d2, [x0], #8  // shrn
    rshrn v2.8b, v0.8h, #3
    str d2, [x0], #8  // rshrn
    movi v2.16b, #0
    smaxv b2, v0.16b
    str d2, [x0], #8  // smaxv
    movi v2.16b, #0
    sminv b2, v0.16b
    str d2, [x0], #8  // sminv
    movi v2.16b, #0
    umaxv b2, v0.16b
    str d2, [x0], #8  // umaxv
    movi v2.16b, #0
    uminv b2, v0.16b
    str d2, [x0], #8  // uminv
    umaxp v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // umaxp
    sminp v2.16b, v0.16b, v1.16b
    str d2, [x0], #8  // sminp
    addhn v2.8b, v0.8h, v1.8h
    str d2, [x0], #8  // addhn
    raddhn v2.8b, v0.8h, v1.8h
    str d2, [x0], #8  // raddhn
    subhn v2.8b, v0.8h, v1.8h
    str d2, [x0], #8  // subhn
    mov x30, x14
    msr fpcr, x12
    msr fpsr, x13
    ret
.globl _pome_ops_end
_pome_ops_end:

// Both executables read the same ordered names and bit-exact input pairs.
.data
.p2align 3
.globl _pome_ops_inputs
_pome_ops_inputs:
    .quad 0x0000000000000000, 0x0000000000000000
    .quad 0x8000000000000000, 0xbff0000000000000
    .quad 0x3ff8000000000000, 0x4004000000000000
    .quad 0xc004000000000000, 0xbfe0000000000000
    .quad 0x0000000000000001, 0x0010000000000000
    .quad 0x7fefffffffffffff, 0x4000000000000000
    .quad 0xfedcba9876543210, 0x0123456789abcdef
    .quad 0x8000000000000001, 0x0001020304050607
.globl _pome_ops_names
_pome_ops_names:
    .asciz "fp_mode,adds,adds_nzcv,adcs,adcs_nzcv,sbcs,sbcs_nzcv,csneg,ccmp,smulh,umulh,sdiv,udiv,rorv,extr,cls,clz,rbit,rev16,sbfm,bfi,smaddl,umaddl,ldaxr_stlxr,frintn,frinta,frintm,frintp,frintz,frintx,fcvtas,fcvtns,fcvtms,fcvtps,fcvtzs,fcvtzu,fcmp,fcsel,fmadd,fmsub,fpsr,sqadd,sqadd_hi,uqsub,uqsub_hi,sqrdmulh,sqrdmulh_hi,sshl,sshl_hi,tbl,tbl_hi,ext,ext_hi,zip2,zip2_hi,uzp1,uzp1_hi,trn2,trn2_hi,cnt,cnt_hi,sqrshrn,uaddlv,qc,mrs_nzcv,mrs_x16,mrs_x17,mrs_q16,mrs_q31,mrs_fpcr,mrs_fpsr,mrs_rd16,mrs_rd17,mrs_rd30,mrs_rw,mrs_red_zone,mrs_keep_fpcr,mrs_keep_fpsr,mrs_rd3,frinti_down,scvtf_fixed,ucvtf_fixed,fccmp,fminnm_nan,fmaxnm,fsqrt_down,fnmadd,fnmsub,fdiv_down,fp_down_flags,smsubl,umsubl,madd_w,msub,subs_sxtw,csinc_w,csinv,ccmn,asrv,lslv_w,lsrv,ubfx,rev32,ldrsb_indexed,ldursh_unaligned,ldrsw_scaled,ldpsw_post,ldaxrb_stlxrb,ldxrh_stxrh,ldaxp_stlxp_w,clrex_stxr,xtn,xtn2,sqxtun,uqrshrn,ushll2,smull2,smlal,sadalp,addp,tbx_pair,bsl_hi,fmla_vec,fmaxnmv,cmeq,cmge,cmgt,cmhi,cmhs,cmtst,sshr,ushr,srshr,urshr,shl,ushl,srshl,urshl,trn1,zip1,uzp2,rev32_vec,rev64,dup,ld2,ld3,ld4,sabd,uabd,saba,uaba,shadd,uhadd,srhadd,urhadd,shsub,uhsub,sabdl,uabdl,ssubl,usubl,sqdmulh,sqdmull,sqdmull2,sqdmlal,umull,umull2,umlal,smlal2,addv,saddlv,smax,umin,mul,mla,abs,adc,sbc,orn,eon,bic,ands,csneg_w,cinc,ubfiz,bfxil,smnegl,umnegl,sqabs,sqneg,sqsub,uqadd,sqshl,uqshl,sqshlu,sqxtn,uqxtn,shrn,rshrn,smaxv,sminv,umaxv,uminv,umaxp,sminp,addhn,raddhn,subhn"
