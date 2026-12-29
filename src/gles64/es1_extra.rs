// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use crate::gles::gles11_raw as es;

#[test]
#[ignore = "requires Android EGL and a physical iPhone ES1 trace"]
fn fidelity_es1_extra() {
    with_egl(1, || unsafe {
        es::load_with(|name| eglGetProcAddress(CString::new(name).unwrap().as_ptr().cast()));
        let mut mem = Mem64::new_native();
        let mut gles = Gles64::new(&mut mem).unwrap();
        gles.enable_native_gles();
        gles.resize(32, 32);
        let matrix = [
            65536i32, 0, 0, 0, 0, 131072, 0, 0, 0, 0, 65536, 0, 65536, 131072, 196608, 65536,
        ];
        let scale = [
            1f32, 0., 0., 0., 0., 2., 0., 0., 0., 0., 4., 0., 0., 0., 0., 1.,
        ];
        let color = [0f32, 1., 0., 1.];
        let position = [1f32, 2., 3., 1.];
        let direction = [0f32, -1., 0.];
        let fixed_color = [65536i32, 0, 65536, 65536];

        let mut missing = false;
        macro_rules! call {
            ($id:ident, [$($x:expr),*] $(, [$($v:expr),*])?) => {{
                let mut x = [0u64; 8];
                let mut v = [0f32; 8];
                let words: &[u64] = &[$($x as u64),*];
                let scalars: &[f32] = &[$($($v),*)?];
                x[..words.len()].copy_from_slice(words);
                v[..scalars.len()].copy_from_slice(scalars);
                let value = gles.handle(concat!("gl", stringify!($id)), &x, &v, &[], &mut mem);
                missing |= gles.unknown.iter().any(|s| s == concat!("gl", stringify!($id)));
                value.unwrap_or_else(|_| { missing = true; 0 })
            }};
        }
        macro_rules! sample {
            ($name:ident,$values:expr) => {{
                let v: [u32; 4] = $values;
                let err = call!(GetError, []);
                let value = if std::mem::take(&mut missing) {
                    "missing".to_owned()
                } else {
                    format!("{},{},{},{},{}", v[0], v[1], v[2], v[3], err)
                };
                println!(
                    "TRACE_IOS family=gles case=es1_extra_{} value={}",
                    stringify!($name),
                    value
                );
            }};
        }
        macro_rules! query {
            ($name:ident,$ty:ty,$mul:expr,$n:expr,$offset:expr,$id:ident,$($x:expr),+) => {{
                let mut data = [1234 as $ty;18];
                call!($id, [$($x,)* data.as_mut_ptr().add(1)]);
                assert_eq!((data[0], data[$n+1]), (1234 as $ty, 1234 as $ty), stringify!($name));
                let mut values = [0u32;4];
                for (dst,&x) in values.iter_mut().zip(&data[1+$offset..1+$n]) {
                    *dst = (x * $mul) as i32 as u32;
                }
                sample!($name,values);
            }};
        }
        let ext = call!(GetString, [es::EXTENSIONS]);
        assert_ne!(ext, 0);
        let names = CStr::from_ptr(ext as *const std::ffi::c_char)
            .to_str()
            .unwrap();
        for required in [
            "GL_EXT_discard_framebuffer",
            "GL_OES_blend_subtract",
            "GL_OES_blend_equation_separate",
            "GL_OES_blend_func_separate",
        ] {
            assert!(
                names.split_ascii_whitespace().any(|name| name == required),
                "{required}"
            );
        }
        call!(MatrixMode, [es::MODELVIEW]);
        call!(LoadMatrixx, [matrix.as_ptr()]);
        call!(PushMatrix, []);
        call!(Translatex, [65536, (-65536i32), 32768]);
        query!(mv_x, i32, 1, 16, 0, GetFixedv, es::MODELVIEW_MATRIX);
        query!(mv_t, f32, 65536., 16, 12, GetFloatv, es::MODELVIEW_MATRIX);
        call!(PopMatrix, []);
        query!(mv_restored, i32, 1, 16, 12, GetFixedv, es::MODELVIEW_MATRIX);
        call!(MultMatrixf, [scale.as_ptr()]);
        query!(
            mv_product,
            f32,
            65536.,
            16,
            4,
            GetFloatv,
            es::MODELVIEW_MATRIX
        );
        call!(MatrixMode, [es::PROJECTION]);
        call!(LoadIdentity, []);
        call!(
            Orthox,
            [(-65536i32), 65536, (-131072i32), 131072, 65536, 196608]
        );
        query!(ortho_y, i32, 1, 16, 4, GetFixedv, es::PROJECTION_MATRIX);
        query!(
            ortho_t,
            f32,
            65536.,
            16,
            12,
            GetFloatv,
            es::PROJECTION_MATRIX
        );
        call!(LoadIdentity, []);
        call!(Frustumf, [], [-1., 1., -1., 1., 1., 3.]);
        query!(
            frustum_z,
            f32,
            65536.,
            16,
            8,
            GetFloatv,
            es::PROJECTION_MATRIX
        );
        query!(frustum_t, i32, 1, 16, 12, GetFixedv, es::PROJECTION_MATRIX);
        call!(Frustumf, [], [0., 0., -1., 1., 1., 3.]);
        sample!(bad_frustum, [0; 4]);
        query!(
            frustum_retained,
            f32,
            65536.,
            16,
            8,
            GetFloatv,
            es::PROJECTION_MATRIX
        );
        call!(MatrixMode, [es::TEXTURE]);
        call!(ActiveTexture, [es::TEXTURE1]);
        call!(PushMatrix, []);
        call!(Scalex, [131072, 65536, 65536]);
        call!(Translatef, [], [1., 2., 3.]);
        query!(
            texture1_depth,
            i32,
            1,
            1,
            0,
            GetIntegerv,
            es::TEXTURE_STACK_DEPTH
        );
        query!(texture1_t, i32, 1, 16, 12, GetFixedv, es::TEXTURE_MATRIX);
        call!(ActiveTexture, [es::TEXTURE0]);
        query!(
            texture0_depth,
            i32,
            1,
            1,
            0,
            GetIntegerv,
            es::TEXTURE_STACK_DEPTH
        );
        query!(
            texture0_t,
            f32,
            65536.,
            16,
            12,
            GetFloatv,
            es::TEXTURE_MATRIX
        );
        call!(ActiveTexture, [es::TEXTURE1]);
        call!(PopMatrix, []);
        query!(
            texture1_restored,
            i32,
            1,
            16,
            12,
            GetFixedv,
            es::TEXTURE_MATRIX
        );
        call!(
            MultiTexCoord4x,
            [es::TEXTURE1, 16384, 32768, (-65536i32), 65536]
        );
        query!(
            texture1_current,
            i32,
            1,
            4,
            0,
            GetFixedv,
            es::CURRENT_TEXTURE_COORDS
        );
        call!(
            TexEnvxv,
            [es::TEXTURE_ENV, es::TEXTURE_ENV_COLOR, fixed_color.as_ptr()]
        );
        query!(
            env_color,
            f32,
            65536.,
            4,
            0,
            GetTexEnvfv,
            es::TEXTURE_ENV,
            es::TEXTURE_ENV_COLOR
        );
        call!(
            TexEnvx,
            [es::TEXTURE_ENV, es::TEXTURE_ENV_MODE, es::COMBINE]
        );
        call!(TexEnvi, [es::TEXTURE_ENV, es::COMBINE_RGB, es::INTERPOLATE]);
        call!(TexEnvi, [es::TEXTURE_ENV, es::SRC0_RGB, es::CONSTANT]);
        call!(TexEnvf, [es::TEXTURE_ENV, es::RGB_SCALE], [2.]);
        query!(
            env_mode,
            i32,
            1,
            1,
            0,
            GetTexEnviv,
            es::TEXTURE_ENV,
            es::TEXTURE_ENV_MODE
        );
        query!(
            env_combine,
            i32,
            1,
            1,
            0,
            GetTexEnviv,
            es::TEXTURE_ENV,
            es::COMBINE_RGB
        );
        query!(
            env_src,
            i32,
            1,
            1,
            0,
            GetTexEnviv,
            es::TEXTURE_ENV,
            es::SRC0_RGB
        );
        query!(
            env_scale,
            f32,
            65536.,
            1,
            0,
            GetTexEnvfv,
            es::TEXTURE_ENV,
            es::RGB_SCALE
        );
        call!(TexEnvf, [es::TEXTURE_ENV, es::RGB_SCALE], [3.]);
        sample!(bad_env_scale, [0; 4]);
        query!(
            env_scale_retained,
            f32,
            65536.,
            1,
            0,
            GetTexEnvfv,
            es::TEXTURE_ENV,
            es::RGB_SCALE
        );
        call!(ActiveTexture, [es::TEXTURE0]);
        query!(
            env_other,
            i32,
            1,
            1,
            0,
            GetTexEnviv,
            es::TEXTURE_ENV,
            es::TEXTURE_ENV_MODE
        );
        query!(
            texture0_current,
            f32,
            65536.,
            4,
            0,
            GetFloatv,
            es::CURRENT_TEXTURE_COORDS
        );

        call!(MatrixMode, [es::MODELVIEW]);
        call!(LoadIdentity, []);
        call!(Translatef, [], [1., -2., 3.]);
        call!(Lightfv, [es::LIGHT0, es::POSITION, position.as_ptr()]);
        call!(LoadIdentity, []);
        query!(
            light_position,
            f32,
            65536.,
            4,
            0,
            GetLightfv,
            es::LIGHT0,
            es::POSITION
        );
        call!(Lightxv, [es::LIGHT0, es::DIFFUSE, fixed_color.as_ptr()]);
        query!(
            light_diffuse,
            i32,
            1,
            4,
            0,
            GetLightxv,
            es::LIGHT0,
            es::DIFFUSE
        );
        call!(
            Lightfv,
            [es::LIGHT0, es::SPOT_DIRECTION, direction.as_ptr()]
        );
        query!(
            spot_direction,
            f32,
            65536.,
            3,
            0,
            GetLightfv,
            es::LIGHT0,
            es::SPOT_DIRECTION
        );
        call!(Lightx, [es::LIGHT0, es::SPOT_CUTOFF, 2949120]);
        query!(
            spot_cutoff,
            f32,
            65536.,
            1,
            0,
            GetLightfv,
            es::LIGHT0,
            es::SPOT_CUTOFF
        );
        call!(Lightf, [es::LIGHT0, es::CONSTANT_ATTENUATION], [2.]);
        query!(
            attenuation,
            i32,
            1,
            1,
            0,
            GetLightxv,
            es::LIGHT0,
            es::CONSTANT_ATTENUATION
        );
        call!(Lightf, [es::LIGHT0, es::CONSTANT_ATTENUATION], [-1.]);
        sample!(bad_attenuation, [0; 4]);
        query!(
            attenuation_retained,
            f32,
            65536.,
            1,
            0,
            GetLightfv,
            es::LIGHT0,
            es::CONSTANT_ATTENUATION
        );
        call!(LightModelfv, [es::LIGHT_MODEL_AMBIENT, color.as_ptr()]);
        query!(ambient, i32, 1, 4, 0, GetFixedv, es::LIGHT_MODEL_AMBIENT);
        call!(LightModelx, [es::LIGHT_MODEL_TWO_SIDE, 65536]);
        query!(
            two_side,
            i32,
            1,
            1,
            0,
            GetIntegerv,
            es::LIGHT_MODEL_TWO_SIDE
        );
        call!(
            Materialfv,
            [es::FRONT_AND_BACK, es::AMBIENT_AND_DIFFUSE, color.as_ptr()]
        );
        query!(
            material_ambient,
            f32,
            65536.,
            4,
            0,
            GetMaterialfv,
            es::FRONT,
            es::AMBIENT
        );
        query!(
            material_diffuse,
            i32,
            1,
            4,
            0,
            GetMaterialxv,
            es::FRONT,
            es::DIFFUSE
        );
        call!(
            Materialxv,
            [es::FRONT_AND_BACK, es::SPECULAR, fixed_color.as_ptr()]
        );
        query!(
            material_specular,
            f32,
            65536.,
            4,
            0,
            GetMaterialfv,
            es::FRONT,
            es::SPECULAR
        );
        call!(Materialx, [es::FRONT_AND_BACK, es::SHININESS, 1048576]);
        query!(
            shininess,
            i32,
            1,
            1,
            0,
            GetMaterialxv,
            es::FRONT,
            es::SHININESS
        );
        call!(Materialf, [es::FRONT_AND_BACK, es::SHININESS], [129.]);
        sample!(bad_shininess, [0; 4]);
        query!(
            shininess_retained,
            f32,
            65536.,
            1,
            0,
            GetMaterialfv,
            es::FRONT,
            es::SHININESS
        );

        call!(Fogx, [es::FOG_MODE, es::LINEAR]);
        call!(Fogxv, [es::FOG_COLOR, fixed_color.as_ptr()]);
        call!(Fogf, [es::FOG_START], [-2.]);
        call!(Fogx, [es::FOG_END, 262144]);
        query!(fog_mode, i32, 1, 1, 0, GetIntegerv, es::FOG_MODE);
        query!(fog_color, i32, 1, 4, 0, GetFixedv, es::FOG_COLOR);
        query!(fog_start, f32, 65536., 1, 0, GetFloatv, es::FOG_START);
        query!(fog_end, i32, 1, 1, 0, GetFixedv, es::FOG_END);
        call!(Fogf, [es::FOG_DENSITY], [0.5]);
        query!(fog_density, f32, 65536., 1, 0, GetFloatv, es::FOG_DENSITY);
        call!(Fogx, [es::FOG_DENSITY, (-65536i32)]);
        sample!(bad_fog, [0; 4]);
        query!(fog_retained, f32, 65536., 1, 0, GetFloatv, es::FOG_DENSITY);
        call!(ShadeModel, [es::FLAT]);
        query!(flat, i32, 1, 1, 0, GetIntegerv, es::SHADE_MODEL);
        call!(AlphaFuncx, [es::GEQUAL, 16384]);
        query!(alpha_ref, f32, 65536., 1, 0, GetFloatv, es::ALPHA_TEST_REF);
        call!(DepthRangex, [(-65536i32), 32768]);
        query!(depth_clamp, i32, 1, 2, 0, GetFixedv, es::DEPTH_RANGE);
        call!(PolygonOffsetx, [32768, (-131072i32)]);
        query!(
            offset_factor,
            i32,
            1,
            1,
            0,
            GetFixedv,
            es::POLYGON_OFFSET_FACTOR
        );
        query!(
            offset_units,
            i32,
            1,
            1,
            0,
            GetFixedv,
            es::POLYGON_OFFSET_UNITS
        );

        call!(BlendEquationOES, [0x800a]);
        query!(blend_unified, i32, 1, 1, 0, GetIntegerv, 0x8009);
        call!(BlendEquationSeparateOES, [0x800b, 0x8006]);
        query!(blend_rgb, i32, 1, 1, 0, GetIntegerv, 0x8009);
        query!(blend_alpha, i32, 1, 1, 0, GetIntegerv, 0x883d);
        call!(BlendEquationSeparateOES, [0x8006, 0xffff]);
        sample!(bad_blend, [0; 4]);
        query!(blend_retained, i32, 1, 1, 0, GetIntegerv, 0x8009);
        call!(
            BlendFuncSeparateOES,
            [es::SRC_ALPHA, es::ONE_MINUS_SRC_ALPHA, es::ONE, es::ONE]
        );
        query!(blend_src_rgb, i32, 1, 1, 0, GetIntegerv, 0x80c9);
        query!(blend_dst_rgb, i32, 1, 1, 0, GetIntegerv, 0x80c8);
        query!(blend_src_alpha, i32, 1, 1, 0, GetIntegerv, 0x80cb);
        query!(blend_dst_alpha, i32, 1, 1, 0, GetIntegerv, 0x80ca);
        let (mut fb, mut color_rb, mut depth_rb) = (0u32, 0u32, 0u32);
        call!(GenFramebuffersOES, [1, &raw mut fb]);
        call!(BindFramebufferOES, [0x8d40, fb]);
        call!(GenRenderbuffersOES, [1, &raw mut color_rb]);
        call!(GenRenderbuffersOES, [1, &raw mut depth_rb]);
        for (rb, format, attachment) in [(color_rb, 0x8d62, 0x8ce0), (depth_rb, 0x81a5, 0x8d00)] {
            call!(BindRenderbufferOES, [0x8d41, rb]);
            call!(RenderbufferStorageOES, [0x8d41, format, 4, 4]);
            call!(FramebufferRenderbufferOES, [0x8d40, attachment, 0x8d41, rb]);
        }
        assert_eq!(call!(CheckFramebufferStatusOES, [0x8d40]), 0x8cd5);
        verify_discard(&mut gles, &mut mem, 1);
        call!(DeleteFramebuffersOES, [1, &raw const fb]);
        call!(DeleteRenderbuffersOES, [1, &raw const depth_rb]);
        call!(DeleteRenderbuffersOES, [1, &raw const color_rb]);
        assert!(!missing);
    });
}
