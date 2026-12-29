// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;

const VS: &str = r#"
#include <metal_stdlib>
using namespace metal;
struct Mtl_VertexIn {
    float4 POSITION0 [[ attribute(0) ]];
    float4 COLOR0 [[ attribute(1) ]];
};
struct Mtl_VertexOut {
    float4 mtl_Position [[ position ]];
    float4 COLOR0 [[ user(COLOR0) ]];
};
vertex Mtl_VertexOut xlatMtlMain(Mtl_VertexIn input [[ stage_in ]]) {
    Mtl_VertexOut output;
    output.mtl_Position = input.POSITION0;
    output.COLOR0 = input.COLOR0;
    return output;
}
"#;

const FS: &str = r#"
#include <metal_stdlib>
using namespace metal;
struct Mtl_FragmentIn {
    float4 COLOR0 [[ user(COLOR0) ]];
};
struct Mtl_FragmentOut {
    float4 SV_Target0 [[ color(0) ]];
};
fragment Mtl_FragmentOut xlatMtlMain(Mtl_FragmentIn input [[ stage_in ]]) {
    Mtl_FragmentOut output;
    output.SV_Target0 = input.COLOR0;
    return output;
}
"#;

#[test]
fn translates_instanced_probe() {
    let mut host = HostMetal::new_disabled();
    let vertex = host.compile_shader(VS).unwrap();
    assert_eq!(vertex.stage.attributes.len(), 2);
    assert!(!vertex.uses_vertex_index && !vertex.uses_instance_index);
    assert!(!host.compile_shader(FS).unwrap().stage.is_vertex);
}

fn buffer(host: &mut HostMetal, bytes: Vec<u8>) -> u64 {
    host.new_obj(Obj::Buffer(BufferData {
        length: bytes.len(),
        inline: Some(bytes),
        guest_ptr: 0,
    }))
}

/// Uses real command recording, submission, fence and readback. No window or game assets.
#[test]
#[ignore = "requires a Vulkan device"]
fn vulkan_indexed_instanced_readback() -> Result<(), String> {
    draw_mask(15, false).map(|_| ())
}

#[test]
#[ignore = "requires a Vulkan device"]
fn fidelity_color() -> Result<(), String> {
    let mut failures = Vec::new();
    for mask in [0, 1, 2, 4, 8, 15] {
        let actual = draw_mask(mask, true)?;
        let expected = [8, 4, 2, 1].map(|bit| if mask & bit != 0 { 255 } else { 0 });
        println!(
            "TRACE_METAL case=color_{mask} value={} expected={}",
            u32::from_be_bytes(actual),
            u32::from_be_bytes(expected)
        );
        if actual != expected {
            failures.push(mask);
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
    Ok(())
}

fn draw_mask(mask: u32, color_test: bool) -> Result<[u8; 4], String> {
    let mut host = HostMetal::try_new()?;
    let mem = Mem64::new();
    let vertex = host.compile_shader(VS)?;
    let fragment = host.compile_shader(FS)?;
    let state = PipelineState {
        vertex,
        fragment,
        attrs: (0..2)
            .map(|i| VertexAttrBinding {
                location: i,
                format: 31,
                offset: 0,
                buffer_index: i,
            })
            .collect(),
        layouts: (0..2)
            .map(|i| {
                (
                    i,
                    VertexLayoutDesc {
                        stride: 16,
                        step_function: i + 1,
                        step_rate: 1,
                    },
                )
            })
            .collect(),
        blend: BlendState {
            write_mask: mask,
            ..Default::default()
        },
        depth_format: 0,
        stencil_format: 0,
        sample_count: 1,
    };
    // Force the existing untrimmed path for a paired control draw without
    // changing the SPIR-V, bind offsets, indices or output image.
    let mut control = state.clone();
    let stage = Arc::make_mut(&mut control.vertex);
    stage.uses_vertex_index = true;
    stage.uses_instance_index = true;
    let untrimmed = host.new_obj(Obj::RenderPipeline(Arc::new(control)));
    let pipeline = host.new_obj(Obj::RenderPipeline(Arc::new(state)));
    let target = host.drawable_texture(32, 32, 70);
    host.ensure_texture_token(target)?;
    let mut image = host.get_texture_clone(target)?;
    let key = RenderPassKey {
        color_format: image.vk_format,
        color_load: map_load_op(2),
        depth_format: 0,
        depth_load: map_load_op(0),
        stencil_load: map_load_op(0),
    };
    let mut reference = None;
    for (first, base, instance, prefix) in [
        (0u16, 0i64, 0u32, false),
        (7, 495, 13, true),
        (7, 495, 13, false),
        (7, -4, 1, false),
    ] {
        let mut vertices = vec![0; (i64::from(first) + base) as usize * 16];
        for v in [-1f32, -1., 0., 1., 3., -1., 0., 1., -1., 3., 0., 1.] {
            vertices.extend(v.to_le_bytes());
        }
        let mut colors = vec![0; instance as usize * 16];
        for c in [1f32, if color_test { 1. } else { 0. }, 1., 1.] {
            colors.extend(c.to_le_bytes());
        }
        let mut enc = EncoderData::new(0, target, 32, 32);
        enc.pipeline = if prefix { untrimmed } else { pipeline };
        enc.vb_binds[0] = (buffer(&mut host, vertices), 0);
        enc.vb_binds[1] = (buffer(&mut host, colors), 0);
        let index_buf = buffer(
            &mut host,
            [first, first + 1, first + 2]
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect(),
        );
        let vk = host.vk.as_mut().unwrap();
        let bp = vk.begin_render_pass(
            &key,
            &image,
            None,
            [0., 0., 0., if color_test { 0. } else { 1. }],
            1.,
            0,
            32,
            32,
        )?;
        image.vk_layout = vk.render_pass_layouts(&key).0;
        enc.vk_cmd = bp.cmd;
        enc.vk_render_pass = bp.render_pass;
        enc.vk_color_format = bp.color_format;
        enc.vk_depth_format = bp.depth_format;
        enc.pass_active = true;
        vk.take_profile_counters();
        unsafe {
            host.draw_indexed_inner(
                &mem,
                &mut enc,
                &[3, 3, 0, index_buf, 0, 1, base as u64, instance as u64],
                0,
                true,
            )?;
        }
        let vk = host.vk.as_mut().unwrap();
        let bytes = vk.take_profile_counters().4;
        vk.end_render_pass_raw(bp.cmd);
        vk.end_command_buffer_raw(bp.cmd);
        unsafe {
            let slot = vk.submit_async(&[vk::CommandBuffer::from_raw(bp.cmd)], vec![])?;
            vk.wait_slot(slot)?;
        }
        let previous = vk.readback_submissions;
        let pixels = vk.read_texture_rgba_top_down(&mut image, 32, 32)?;
        assert_eq!(vk.readback_submissions, previous + 1, "new render pass");
        assert_eq!(vk.read_texture_rgba_top_down(&mut image, 32, 32)?, pixels);
        assert_eq!(vk.readback_submissions, previous + 1, "unchanged image");
        let center = &pixels[2112..2116];
        println!("Vulkan {} prefix={prefix} first={first} baseVertex={base} baseInstance={instance} dynamic={bytes} RGBA={center:?}",vk.device_name);
        if color_test {
            return Ok(center.try_into().unwrap());
        }
        assert_eq!(center, &[255, 0, 255, 255]);
        let records = if prefix {
            (i64::from(first) + base) as u64 + 3 + u64::from(instance) + 1
        } else {
            4
        };
        assert_eq!(bytes, 6 + records * 16);
        assert_eq!(reference.get_or_insert_with(|| pixels.clone()), &pixels);
    }
    Ok(reference.unwrap()[2112..2116].try_into().unwrap())
}

/// Measure blocking GPU readback only. Build input in stripes to avoid a
/// second full-size CPU image. Validate coordinates and row padding off-clock.
#[test]
#[ignore = "requires a Vulkan device with 4096x4096 BGRA8 support"]
fn bench_region_readback() -> Result<(), String> {
    const N: usize = 4096;
    const STRIPE: usize = 128;
    const RUNS: usize = 9;
    fn pixel(x: usize, y: usize) -> [u8; 4] {
        [x as u8, y as u8, ((x >> 8) | ((y >> 8) << 4)) as u8, 255]
    }
    let mut vk = VkState::new(false)?;
    let mut texture = TextureData::from_desc(&TexDesc {
        width: N as u32,
        height: N as u32,
        pixel_format: 80,
        ..TexDesc::default()
    });
    let region = |x: usize, y: usize, w: usize, h: usize| Region {
        origin: [x as u64, y as u64, 0],
        size: [w as u64, h as u64, 1],
    };
    let mut stripe = vec![0u8; N * 4 * STRIPE];
    for y in (0..N).step_by(STRIPE) {
        for (i, p) in stripe.chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(&pixel(i % N, y + i / N));
        }
        let r = region(0, y, N, STRIPE);
        let rows = r.layout(&texture, 0, 0)?;
        vk.upload_texture_region(&mut texture, 0, 0, r, &stripe, rows)?;
    }
    drop(stripe);
    for (x, y, w, h, pad) in [
        (N - 8, N - 8, 8, 8, 16),
        (997, 1583, 256, 256, 32),
        (0, 0, N, N, 0),
    ] {
        let rect = region(x, y, w, h);
        let pitch = w * 4 + pad;
        let mut out = vec![0u8; pitch * h];
        let mut times = Vec::with_capacity(RUNS);
        for run in 0..RUNS + 2 {
            out.fill(0xa5);
            let start = Instant::now();
            vk.read_texture_region(&mut texture, rect, pitch, &mut out)?;
            let ns = start.elapsed().as_nanos();
            if run >= 2 {
                times.push(ns);
            }
            for (dy, row) in out.chunks_exact(pitch).enumerate() {
                for (dx, p) in row[..w * 4].chunks_exact(4).enumerate() {
                    assert_eq!(p, pixel(x + dx, y + dy), "readback ({dx},{dy})");
                }
                assert!(row[w * 4..].iter().all(|&b| b == 0xa5));
            }
        }
        times.sort_unstable();
        println!("REGION_READBACK gpu={:?} texture={N}x{N} origin={x},{y} size={w}x{h} pitch={pitch} warmup=2 runs={RUNS} median_ns={} samples_ns={times:?}",vk.device_name,times[RUNS/2]);
    }
    let rgba = vk.read_texture_rgba_top_down(&mut texture, 13, 9)?;
    for (i, p) in rgba.chunks_exact(4).enumerate() {
        let [b, g, r, a] = pixel(i % 13, i / 13);
        assert_eq!(p, [r, g, b, a]);
    }
    unsafe {
        vk.destroy_texture(&texture);
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan"]
fn transfer_reuse_keeps_guest_padding_and_subresources() -> Result<(), String> {
    let mut host = HostMetal::try_new()?;
    let mut mem = Mem64::new();
    let mut bytes = vec![0xa5; 4096];
    for (i, x) in [0u64, 0, 0, 4, 2, 1].into_iter().enumerate() {
        bytes[8 * i..8 * i + 8].copy_from_slice(&x.to_le_bytes());
    }
    mem.map(0x10000, &bytes).unwrap();
    let tex = host.new_obj(Obj::Texture(TextureData::from_desc(&TexDesc {
        width: 8,
        height: 4,
        array_length: 2,
        mip_levels: 2,
        texture_type: 3,
        pixel_format: 70,
        ..TexDesc::default()
    })));
    let region = read_region(&mem, 0x10000)?;
    let values = [(1, 1, 0x76), (0, 1, 0x42), (0, 0, 0x88)];
    let counters = |h: &mut HostMetal| h.vk.as_mut().unwrap().take_profile_counters();
    counters(&mut host);
    for (slice, mip, color) in values {
        let mut src = [color; 40];
        src[16..20].fill(0xee);
        mem.write_bytes(0x10100, &src).unwrap();
        unsafe {
            host.dispatch_texture(
                &mut mem,
                tex,
                "replaceRegion:mipmapLevel:slice:withBytes:bytesPerRow:bytesPerImage:",
                &[0x10000, mip, slice, 0x10100, 20, 40],
                0,
            )?;
        }
    }
    for (slice, mip, color) in values {
        unsafe {
            host.dispatch_texture(
                &mut mem,
                tex,
                "getBytes:bytesPerRow:bytesPerImage:fromRegion:mipmapLevel:slice:",
                &[0x10200, 24, 48, 0x10000, mip, slice],
                0,
            )?;
        }
        for row in mem.read_bytes(0x10200, 48).unwrap().chunks_exact(24) {
            assert_eq!(row[..16], [color; 16]);
            assert_eq!(row[16..], [0xa5; 8]);
        }
    }
    let (_, _, allocations, commands, _) = counters(&mut host);
    assert_eq!(allocations, 1);
    assert_eq!(commands, 0, "synchronous transfers reuse the same command");
    let alpha = host.new_obj(Obj::Texture(TextureData::from_desc(&TexDesc {
        width: 4,
        height: 2,
        pixel_format: 1,
        ..TexDesc::default()
    })));
    // A8 has a native one-byte stride even when Vulkan expands it to RGBA.
    // The last four bytes lie exactly at the end of the mapped guest page.
    mem.write_bytes(0x10ff7, &[3, 4, 5, 6, 99, 7, 8, 9, 10])
        .unwrap();
    unsafe {
        host.dispatch_texture(
            &mut mem,
            alpha,
            "replaceRegion:mipmapLevel:withBytes:bytesPerRow:",
            &[0x10000, 0, 0x10ff7, 5],
            0,
        )?;
        host.dispatch_texture(
            &mut mem,
            alpha,
            "getBytes:bytesPerRow:fromRegion:mipmapLevel:",
            &[0x10400, 5, 0x10000, 0],
            0,
        )?;
    }
    assert_eq!(
        mem.read_bytes(0x10400, 10).unwrap(),
        [3, 4, 5, 6, 0xa5, 7, 8, 9, 10, 0xa5]
    );
    let mut a8 = TextureData::from_desc(&TexDesc {
        width: 4,
        height: 2,
        pixel_format: 1,
        ..TexDesc::default()
    });
    let vk = host.vk.as_mut().unwrap();
    let rows = region.layout(&a8, 5, 0)?;
    vk.upload_texture_region(&mut a8, 0, 0, region, &[3, 4, 5, 6, 99, 7], rows)?;
    let mut out = [0u8; 32];
    vk.read_texture_region(&mut a8, region, 16, &mut out)?;
    for (pixel, alpha) in out.chunks_exact(4).zip([3, 4, 5, 6, 7, 0, 0, 0]) {
        assert_eq!(pixel, [0, 0, 0, alpha]);
    }
    unsafe {
        vk.destroy_texture(&a8);
        if let Some(Obj::Texture(t)) = host.objects.remove(&alpha) {
            vk.destroy_texture(&t);
        }
        if let Some(Obj::Texture(t)) = host.objects.remove(&tex) {
            vk.destroy_texture(&t);
        }
    }
    Ok(())
}

// Exercise the actual guest selectors, not a second copy of their arithmetic.
// The device probe in tests/metal_fidelity emits matching case names.
#[test]
#[ignore = "requires Vulkan"]
fn fidelity_metal() -> Result<(), String> {
    let mut host = HostMetal::try_new()?;
    let mut mem = Mem64::new();
    let mut objc = Objc64Runtime::new(&mut mem)?;
    let class = host.resolve_class("MTLTextureDescriptor").unwrap();
    let device = host.create_default_device();
    let mut mismatches = Vec::new();
    let mut check = |name: &str, value: u64, expected: u64| {
        println!("TRACE_METAL case={name} value={value} expected={expected}");
        if value != expected {
            mismatches.push(name.to_owned());
        }
    };
    let sc = host.resolve_class("MTLStencilDescriptor").unwrap();
    let dc = host.resolve_class("MTLDepthStencilDescriptor").unwrap();
    let bc = host
        .resolve_class("MTLRenderPipelineColorAttachmentDescriptor")
        .unwrap();
    let mut call = |obj, sel: &str, args: &[u64]| unsafe {
        host.dispatch_host(&mut objc, &mut mem, obj, sel, args, &[[0; 2]; 8], 0)
            .map(|r| r.x0)
    };
    let st = call(sc, "new", &[])?;
    let dep = call(dc, "new", &[])?;
    let blend = call(bc, "new", &[])?;
    for (obj, key, expected) in [
        (st, "stencilCompareFunction", 7),
        (st, "readMask", 0xffffffff),
        (st, "writeMask", 0xffffffff),
        (dep, "depthCompareFunction", 7),
        (blend, "sourceRGBBlendFactor", 1),
        (blend, "sourceAlphaBlendFactor", 1),
    ] {
        check(key, call(obj, key, &[])?, expected);
    }
    call(blend, "setPixelFormat:", &[80])?;
    check("color_format", call(blend, "pixelFormat", &[])?, 80);
    call(st, "setDepthFailureOperation:", &[2])?;
    call(st, "setDepthStencilPassOperation:", &[3])?;
    call(st, "setStencilFailureOperation:", &[1])?;
    for (key, expected) in [
        ("depthFailureOperation", 2),
        ("depthStencilPassOperation", 3),
        ("stencilFailureOperation", 1),
    ] {
        check(key, call(st, key, &[])?, expected);
    }
    let d = call(class, "new", &[])?;
    for (key, expected) in [
        ("width", 1),
        ("height", 1),
        ("depth", 1),
        ("pixelFormat", 70),
        ("textureType", 2),
        ("mipmapLevelCount", 1),
        ("arrayLength", 1),
        ("sampleCount", 1),
    ] {
        check(key, call(d, key, &[])?, expected);
    }
    for (w, h, m, expected) in [
        (1, 1, 1, 1),
        (2, 7, 1, 3),
        (128, 32, 1, 8),
        (320, 200, 1, 9),
        (512, 512, 0, 1),
    ] {
        let desc = call(
            class,
            "texture2DDescriptorWithPixelFormat:width:height:mipmapped:",
            &[70, w, h, m],
        )?;
        check(
            &format!("mip_{w}x{h}"),
            call(desc, "mipmapLevelCount", &[])?,
            expected,
        );
    }
    let cube = call(
        class,
        "textureCubeDescriptorWithPixelFormat:size:mipmapped:",
        &[70, 32, 1],
    )?;
    check("cube_type", call(cube, "textureType", &[])?, 5);
    check("cube_mips", call(cube, "mipmapLevelCount", &[])?, 6);
    call(d, "setResourceOptions:", &[0x101])?;
    for (key, expected) in [
        ("storageMode", 0),
        ("cpuCacheMode", 1),
        ("hazardTrackingMode", 1),
    ] {
        check(key, call(d, key, &[])?, expected);
    }
    call(d, "setStorageMode:", &[2])?;
    check(
        "packed_after_storage",
        call(d, "resourceOptions", &[])?,
        0x121,
    );
    call(d, "setCpuCacheMode:", &[0])?;
    check(
        "packed_after_cache",
        call(d, "resourceOptions", &[])?,
        0x120,
    );
    call(d, "setHazardTrackingMode:", &[2])?;
    check(
        "packed_after_hazards",
        call(d, "resourceOptions", &[])?,
        0x220,
    );
    let d = call(class, "new", &[])?;
    for (sel, arg) in [
        ("setWidth:", 4),
        ("setHeight:", 3),
        ("setDepth:", 8),
        ("setTextureType:", 7),
        ("setPixelFormat:", 70),
        ("setMipmapLevelCount:", 4),
        ("setStorageMode:", 0),
        ("setUsage:", 1),
    ] {
        call(d, sel, &[arg])?;
    }
    let texture = call(device, "newTextureWithDescriptor:", &[d])?;
    call(d, "setWidth:", &[8])?;
    for (key, expected) in [
        ("width", 4),
        ("height", 3),
        ("depth", 8),
        ("arrayLength", 1),
        ("usage", 1),
    ] {
        check(
            &format!("texture_{key}"),
            call(texture, key, &[])?,
            expected,
        );
    }
    mem.map(0x10000, &[0xa5; 4096]).unwrap();
    let put = "replaceRegion:mipmapLevel:slice:withBytes:bytesPerRow:bytesPerImage:";
    let get = "getBytes:bytesPerRow:bytesPerImage:fromRegion:mipmapLevel:slice:";
    for (level, region) in [(0, [1u64, 1, 2, 2, 2, 3]), (3, [0, 0, 0, 1, 1, 1])] {
        for (i, n) in region.iter().enumerate() {
            mem.write_u64(0x10000 + 8 * i as u64, *n).unwrap();
        }
        let [_, _, _, w, h, depth] = region;
        let mut expected = [0xa5u8; 192];
        for z in 0..depth {
            for y in 0..h {
                let value = (17 + z * 7 + y + level * 10) as u8;
                let row = vec![value; w as usize * 4];
                mem.write_bytes(0x10100 + 48 * z + 16 * y, &row).unwrap();
                let i = (64 * z + 24 * y) as usize;
                expected[i..i + row.len()].copy_from_slice(&row);
            }
        }
        mem.write_bytes(0x10200, &[0xa5; 192]).unwrap();
        let result = unsafe {
            host.dispatch_texture(
                &mut mem,
                texture,
                put,
                &[0x10000, level, 0, 0x10100, 16, 48],
                0,
            )
            .and_then(|_| {
                host.dispatch_texture(
                    &mut mem,
                    texture,
                    get,
                    &[0x10200, 24, 64, 0x10000, level, 0],
                    0,
                )
            })
        };
        if let Err(e) = result {
            println!("METAL_TRANSFER level={level} {e}");
        }
        let output = mem.read_bytes(0x10200, 192).unwrap();
        check(
            &format!("level{level}_bad_bytes"),
            output
                .iter()
                .zip(expected)
                .filter(|(a, b)| **a != *b)
                .count() as u64,
            0,
        );
        let levels = unsafe {
            host.dispatch_texture(&mut mem, texture, "mipmapLevelCount", &[], 0)?
                .x0
        };
        check(&format!("after_level{level}_mips"), levels, 4);
    }
    if let Some(Obj::Texture(t)) = host.objects.remove(&texture) {
        unsafe {
            host.vk.as_mut().unwrap().destroy_texture(&t);
        }
    }
    assert!(mismatches.is_empty(), "{mismatches:?}");
    Ok(())
}

#[test]
fn stencil_faces_and_encoded_state_are_independent() -> Result<(), String> {
    let mut host = HostMetal::new_disabled();
    let mut mem = Mem64::new();
    let mut objc = Objc64Runtime::new(&mut mem)?;
    let device = host.new_obj(Obj::Device);
    let d = host.new_obj(Obj::DepthStencilDesc(DepthDesc::default()));
    let s = host.new_obj(Obj::StencilDesc(StencilDesc::default()));
    let e = host.new_obj(Obj::Encoder(EncoderData::new(0, 1, 1, 1)));
    let mut call = |obj, sel: &str, args: &[u64]| unsafe {
        host.dispatch_host(&mut objc, &mut mem, obj, sel, args, &[[0; 2]; 8], 0)
            .map(|r| r.x0)
    };
    call(s, "setDepthFailureOperation:", &[2])?;
    call(d, "setFrontFaceStencil:", &[s])?;
    call(s, "setDepthFailureOperation:", &[3])?;
    call(d, "setBackFaceStencil:", &[s])?;
    let face = call(d, "frontFaceStencil", &[])?;
    assert_ne!(face, s);
    assert_eq!(call(face, "depthFailureOperation", &[])?, 2);
    let state = call(device, "newDepthStencilStateWithDescriptor:", &[d])?;
    call(face, "setDepthFailureOperation:", &[4])?;
    call(d, "setBackFaceStencil:", &[0])?;
    call(e, "setDepthStencilState:", &[state])?;
    call(
        e,
        "setStencilFrontReferenceValue:backReferenceValue:",
        &[11, 17],
    )?;
    for obj in [s, d, state] {
        call(obj, "release", &[])?;
    }
    host.cleanup_released_objects();
    host.cleanup_released_objects();
    for obj in [s, d, state, face] {
        assert!(!host.objects.contains_key(&obj));
    }
    let Obj::Encoder(encoder) = &host.objects[&e] else {
        unreachable!()
    };
    assert_eq!(encoder.stencil_ref, [11, 17]);
    assert_eq!(
        encoder
            .depth_state
            .unwrap()
            .faces
            .map(|f| f.unwrap().depth_failure),
        [2, 3]
    );
    Ok(())
}

#[test]
fn image_span_omits_trailing_padding_and_checks_overflow() {
    let t = TexDesc {
        texture_type: 7,
        ..Default::default()
    };
    let r = Region {
        origin: [0; 3],
        size: [2, 2, 3],
    };
    let rows = r.layout(&t, 16, 48).unwrap();
    assert_eq!(rows.span, 120);
    assert_eq!(rows.offset(5, 2), 112);
    assert_eq!(r.layout(&t, 0, 0).unwrap().span, 48);
    assert!(r.layout(&t, u64::MAX, 0).is_err());
    assert!(r.layout(&t, 16, u64::MAX).is_err());
    assert!(r.layout(&t, 16, 23).is_err());
    assert_eq!(
        Region {
            size: [2, 2, 0],
            ..r
        }
        .layout(&t, 0, 0)
        .unwrap()
        .span,
        0
    );
}

#[test]
#[ignore = "requires Vulkan"]
fn blit_to_volume_uses_guest_image_pitch() -> Result<(), String> {
    let mut host = HostMetal::try_new()?;
    let mut mem = Mem64::new();
    let mut objc = Objc64Runtime::new(&mut mem)?;
    mem.map(0x10000, &[0x55; 4096]).unwrap();
    let encoder = host.new_obj(Obj::Encoder(EncoderData::new(0, 0, 0, 0)));
    let tex = host.new_obj(Obj::Texture(TextureData::from_desc(&TexDesc {
        texture_type: 7,
        width: 4,
        height: 4,
        depth: 4,
        ..Default::default()
    })));
    // Source offset 3, row spacing 12, image spacing 32. No final padding.
    let source = buffer(&mut host, (0..55).collect());
    for (i, v) in [0, 0, 0x10030, 0, 0, 0, 1, 1, 1, 2, 2, 2]
        .into_iter()
        .enumerate()
    {
        mem.write_u64(0x10000 + 8 * i as u64, v).unwrap();
    }
    unsafe {
        host.dispatch_encoder(&mut objc,&mut mem,encoder,
            "copyFromBuffer:sourceOffset:sourceBytesPerRow:sourceBytesPerImage:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:",
            &[source,3,12,32,0x10048,tex],&[[0;2];8],0x10000)?;
        host.dispatch_texture(
            &mut mem,
            tex,
            "getBytes:bytesPerRow:bytesPerImage:fromRegion:mipmapLevel:slice:",
            &[0x10100, 8, 16, 0x10030, 0, 0],
            0,
        )?;
    }
    let expected: Vec<u8> = [3, 15, 35, 47]
        .into_iter()
        .flat_map(|start| start..start + 8)
        .collect();
    assert_eq!(mem.read_bytes(0x10100, 32).unwrap(), expected);
    if let Some(Obj::Texture(t)) = host.objects.remove(&tex) {
        unsafe {
            host.vk.as_mut().unwrap().destroy_texture(&t);
        }
    }
    Ok(())
}

/// Independent workloads. Time only readback. Every row, including guest
/// padding, must agree with the last write, even on alternating regions.
#[test]
#[ignore = "requires Vulkan"]
fn bench_readback_workloads() -> Result<(), String> {
    const RUNS: usize = 41;
    const WARM: usize = 5;
    let mut vk = VkState::new(false)?;
    let mut texture = TextureData::from_desc(&TexDesc {
        width: 512,
        height: 256,
        ..Default::default()
    });
    for n in [8usize, 256] {
        let rect = |i: usize| Region {
            origin: [(i * n) as u64, 0, 0],
            size: [n as u64, n as u64, 1],
        };
        let pitch = n * 4 + 16;
        let mut dst = vec![0xa5; pitch * n];
        let rows = rect(0).layout(&texture, 0, 0)?;
        let mut src = vec![0; rows.span];
        for mode in ["repeat", "alternate", "overwrite"] {
            for tile in 0..2 {
                src.fill(0x30 + tile as u8);
                vk.upload_texture_region(&mut texture, 0, 0, rect(tile), &src, rows)?;
            }
            let mut times = Vec::with_capacity(RUNS);
            let mut start_count = 0;
            for i in 0..RUNS + WARM {
                let tile = if mode == "alternate" { i % 2 } else { 0 };
                let expected = if mode == "overwrite" {
                    src.fill(0x70 + i as u8);
                    vk.upload_texture_region(&mut texture, 0, 0, rect(tile), &src, rows)?;
                    src[0]
                } else {
                    0x30 + tile as u8
                };
                dst.fill(0xa5);
                if i == WARM {
                    start_count = vk.readback_submissions;
                }
                let start = Instant::now();
                vk.read_texture_region(&mut texture, rect(tile), pitch, &mut dst)?;
                let elapsed = start.elapsed().as_nanos();
                if i >= WARM {
                    times.push(elapsed);
                }
                for row in dst.chunks_exact(pitch) {
                    assert!(
                        row[..n * 4].iter().all(|&b| b == expected),
                        "{mode} iteration {i}"
                    );
                    assert_eq!(row[n * 4..], [0xa5; 16]);
                }
            }
            let reads = vk.readback_submissions - start_count;
            assert_eq!(
                reads,
                if mode == "overwrite" { RUNS } else { 0 },
                "{mode} {n}"
            );
            times.sort_unstable();
            println!("READ_CASE mode={mode} n={n} submissions={reads} runs={RUNS} median_ns={} samples_ns={times:?}",times[RUNS/2]);
        }
    }
    unsafe {
        vk.destroy_texture(&texture);
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan"]
fn readback_invalidation() -> Result<(), String> {
    let mut vk = VkState::new(false)?;
    let mut image = TextureData::from_desc(&TexDesc {
        width: 2048,
        height: 1024,
        ..Default::default()
    });
    let small = Region {
        origin: [0; 3],
        size: [3, 2, 1],
    };
    let large = Region {
        origin: [0; 3],
        size: [2048, 1024, 1],
    };
    // This second upload uses a temporary allocation larger than the retained
    // buffer. The old allocation must no longer count as a valid snapshot.
    for (area, byte) in [(small, 42u8), (large, 93)] {
        let rows = area.layout(&image, 0, 0)?;
        vk.upload_texture_region(&mut image, 0, 0, area, &vec![byte; rows.span], rows)?;
        let before = vk.readback_submissions;
        let mut packed = [0; 24];
        vk.read_texture_region(&mut image, small, 12, &mut packed)?;
        assert_eq!(packed, [byte; 24]);
        let mut padded = [0xaa; 32];
        vk.read_texture_region(&mut image, small, 16, &mut padded)?;
        for row in padded.chunks_exact(16) {
            assert_eq!(&row[..12], &[byte; 12]);
            assert_eq!(&row[12..], &[0xaa; 4]);
        }
        assert_eq!(vk.readback_submissions, before + 1);
    }
    let key = RenderPassKey {
        color_format: image.vk_format,
        color_load: map_load_op(2),
        depth_format: 0,
        depth_load: map_load_op(0),
        stencil_load: map_load_op(0),
    };
    for (name, action, color, expected) in [
        ("pass_red", 2, [1., 0., 0., 1.], [255, 0, 0, 255]),
        ("pass_load", 1, [0., 0., 1., 1.], [255, 0, 0, 255]),
        ("pass_green", 2, [0., 1., 0., 1.], [0, 255, 0, 255]),
    ] {
        let key = RenderPassKey {
            color_load: map_load_op(action),
            ..key
        };
        let bp = vk.begin_render_pass(&key, &image, None, color, 1., 0, 2048, 1024)?;
        image.vk_layout = vk.render_pass_layouts(&key).0;
        vk.end_render_pass_raw(bp.cmd);
        vk.end_command_buffer_raw(bp.cmd);
        let slot = unsafe { vk.submit_async(&[vk::CommandBuffer::from_raw(bp.cmd)], vec![])? };
        // The read must see the submitted clear without a CPU wait on that slot.
        let mut bytes = [0; 24];
        vk.read_texture_region(&mut image, small, 12, &mut bytes)?;
        unsafe {
            vk.wait_slot(slot)?;
        }
        println!(
            "TRACE_METAL case={name} value={} expected={}",
            u32::from_be_bytes(bytes[..4].try_into().unwrap()),
            u32::from_be_bytes(expected)
        );
        for pixel in bytes.chunks_exact(4) {
            assert_eq!(pixel, expected, "load action {action}, clear {color:?}");
        }
    }
    unsafe {
        vk.destroy_texture(&image);
    }
    // Odd-length R8 copies need aligned buffer offsets. Wrap the staging
    // window repeatedly and verify that no evicted bytes are reused.
    let mut r8 = TextureData::from_desc(&TexDesc {
        width: 48,
        height: 1,
        pixel_format: 10,
        ..Default::default()
    });
    let all = Region {
        origin: [0; 3],
        size: [48, 1, 1],
    };
    let rows = all.layout(&r8, 0, 0)?;
    let src: Vec<u8> = (0..48).collect();
    vk.upload_texture_region(&mut r8, 0, 0, all, &src, rows)?;
    for x in (0..=45).step_by(3).chain([0, 45, 0]) {
        let roi = Region {
            origin: [x as u64, 0, 0],
            size: [3, 1, 1],
        };
        let mut bytes = [0; 3];
        vk.read_texture_region(&mut r8, roi, 3, &mut bytes)?;
        assert_eq!(bytes, src[x..x + 3]);
    }
    unsafe {
        vk.destroy_texture(&r8);
    }
    Ok(())
}

#[test]
#[ignore = "requires Vulkan"]
fn render_pass_attachment_actions() -> Result<(), String> {
    let mut host = HostMetal::try_new()?;
    let mut mem = Mem64::new();
    let target = host.drawable_texture(8, 8, 70);
    let color = host.new_obj(Obj::Attachment(AttachmentData {
        texture: target,
        load_action: 2,
        store_action: 1,
        ..Default::default()
    }));
    let color_array = host.new_obj(Obj::ObjectArray(vec![color]));
    let region = Region {
        origin: [0; 3],
        size: [4, 1, 1],
    };
    // Pass through the guest descriptor and command buffer path. A second
    // pass with Load must ignore the different clear value.
    for format in [252, 253] {
        let texture = host.new_obj(Obj::Texture(TextureData::from_desc(&TexDesc {
            width: 8,
            height: 8,
            pixel_format: format,
            ..Default::default()
        })));
        let stencil = format == 253;
        for (action, depth, mask) in [(2, 0.25, 0x53), (1, 0.75, 0x91)] {
            let attachment = host.new_obj(Obj::Attachment(AttachmentData {
                texture,
                kind: if stencil { 2 } else { 1 },
                load_action: action,
                store_action: 1,
                clear_depth: depth,
                clear_stencil: mask,
                ..Default::default()
            }));
            let pass = host.new_obj(Obj::RenderPassDesc(RenderPassData {
                color_array,
                depth_attachment: if stencil { 0 } else { attachment },
                stencil_attachment: if stencil { attachment } else { 0 },
            }));
            let cb = host.new_obj(Obj::CommandBuffer(CommandBufferData::new()));
            unsafe {
                host.create_render_encoder(&mut mem, cb, pass)?;
                host.commit_command_buffer(cb, 0)?;
            }
            let Some(Obj::Texture(image)) = host.objects.get_mut(&texture) else {
                panic!("missing attachment")
            };
            let mut bytes = [0; 16];
            host.vk
                .as_mut()
                .unwrap()
                .read_texture_region(image, region, 16, &mut bytes)?;
            if stencil {
                assert_eq!(bytes[..4], [0x53; 4], "stencil action {action}");
            } else {
                for pixel in bytes.chunks_exact(4) {
                    assert_eq!(pixel, 0.25f32.to_le_bytes(), "depth action {action}");
                }
            }
        }
    }
    Ok(())
}
