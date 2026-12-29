// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
static void probe_es1_extra(void) {
    EAGLContext *saved = [EAGLContext currentContext];
    EAGLContext *ctx = [[EAGLContext alloc] initWithAPI:kEAGLRenderingAPIOpenGLES1];
    if (!ctx || ![EAGLContext setCurrentContext:ctx]) return;
    const GLfixed matrix[16] = {
        65536,0,0,0, 0,131072,0,0, 0,0,65536,0, 65536,131072,196608,65536
    };
    const GLfloat scale[16] = {1,0,0,0, 0,2,0,0, 0,0,4,0, 0,0,0,1};
    const GLfloat color[] = {0,1,0,1}, position[] = {1,2,3,1}, direction[] = {0,-1,0};
    const GLfixed fixed_color[] = {65536,0,65536,65536};

    // Guard both sides of each query; report dyadic float fields as 16.16.
#define CHECK_QUERY(tag,type,mul,count,offset,expr) do { \
    type data[18]; for (int j=0; j<18; ++j) data[j] = 1234; \
    expr; \
    NSCAssert(data[0]==1234 && data[(count)+1]==1234, @"ES1 query overrun"); \
    uint32_t v[4] = {0}; \
    for (int j=0; j<4 && j+(offset)<(count); ++j) \
        v[j]=(uint32_t)(int32_t)(data[1+j+(offset)]*(mul)); \
    gles_result(1, "extra_" #tag, v[0], v[1], v[2], v[3]); \
} while (0)
#define GET_F(tag,n,i,expr) CHECK_QUERY(tag,GLfloat,65536,n,i,expr)
#define GET_I(tag,n,i,expr) CHECK_QUERY(tag,GLint,1,n,i,expr)
#define ERROR_CASE(tag) gles_result(1,"extra_" #tag,0,0,0,0)
    glMatrixMode(GL_MODELVIEW);
    glLoadMatrixx(matrix);
    glPushMatrix();
    glTranslatex(65536, -65536, 32768);
    GET_I(mv_x, 16, 0, glGetFixedv(GL_MODELVIEW_MATRIX, data+1));
    GET_F(mv_t, 16, 12, glGetFloatv(GL_MODELVIEW_MATRIX, data+1));
    glPopMatrix();
    GET_I(mv_restored, 16, 12, glGetFixedv(GL_MODELVIEW_MATRIX, data+1));
    glMultMatrixf(scale);
    GET_F(mv_product, 16, 4, glGetFloatv(GL_MODELVIEW_MATRIX, data+1));
    glMatrixMode(GL_PROJECTION);
    glLoadIdentity();
    glOrthox(-65536, 65536, -131072, 131072, 65536, 196608);
    GET_I(ortho_y, 16, 4, glGetFixedv(GL_PROJECTION_MATRIX, data+1));
    GET_F(ortho_t, 16, 12, glGetFloatv(GL_PROJECTION_MATRIX, data+1));
    glLoadIdentity();
    glFrustumf(-1, 1, -1, 1, 1, 3);
    GET_F(frustum_z, 16, 8, glGetFloatv(GL_PROJECTION_MATRIX, data+1));
    GET_I(frustum_t, 16, 12, glGetFixedv(GL_PROJECTION_MATRIX, data+1));
    glFrustumf(0, 0, -1, 1, 1, 3);
    ERROR_CASE(bad_frustum);
    GET_F(frustum_retained, 16, 8, glGetFloatv(GL_PROJECTION_MATRIX, data+1));
    glMatrixMode(GL_TEXTURE);
    glActiveTexture(GL_TEXTURE1);
    glPushMatrix();
    glScalex(131072, 65536, 65536);
    glTranslatef(1, 2, 3);
    GET_I(texture1_depth, 1, 0, glGetIntegerv(GL_TEXTURE_STACK_DEPTH, data+1));
    GET_I(texture1_t, 16, 12, glGetFixedv(GL_TEXTURE_MATRIX, data+1));
    glActiveTexture(GL_TEXTURE0);
    GET_I(texture0_depth, 1, 0, glGetIntegerv(GL_TEXTURE_STACK_DEPTH, data+1));
    GET_F(texture0_t, 16, 12, glGetFloatv(GL_TEXTURE_MATRIX, data+1));
    glActiveTexture(GL_TEXTURE1);
    glPopMatrix();
    GET_I(texture1_restored, 16, 12, glGetFixedv(GL_TEXTURE_MATRIX, data+1));
    glMultiTexCoord4x(GL_TEXTURE1, 16384, 32768, -65536, 65536);
    GET_I(texture1_current, 4, 0, glGetFixedv(GL_CURRENT_TEXTURE_COORDS, data+1));
    glTexEnvxv(GL_TEXTURE_ENV, GL_TEXTURE_ENV_COLOR, fixed_color);
    GET_F(env_color, 4, 0, glGetTexEnvfv(GL_TEXTURE_ENV, GL_TEXTURE_ENV_COLOR, data+1));
    glTexEnvx(GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_COMBINE);
    glTexEnvi(GL_TEXTURE_ENV, GL_COMBINE_RGB, GL_INTERPOLATE);
    glTexEnvi(GL_TEXTURE_ENV, GL_SRC0_RGB, GL_CONSTANT);
    glTexEnvf(GL_TEXTURE_ENV, GL_RGB_SCALE, 2);
    GET_I(env_mode, 1, 0, glGetTexEnviv(GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, data+1));
    GET_I(env_combine, 1, 0, glGetTexEnviv(GL_TEXTURE_ENV, GL_COMBINE_RGB, data+1));
    GET_I(env_src, 1, 0, glGetTexEnviv(GL_TEXTURE_ENV, GL_SRC0_RGB, data+1));
    GET_F(env_scale, 1, 0, glGetTexEnvfv(GL_TEXTURE_ENV, GL_RGB_SCALE, data+1));
    glTexEnvf(GL_TEXTURE_ENV, GL_RGB_SCALE, 3);
    ERROR_CASE(bad_env_scale);
    GET_F(env_scale_retained, 1, 0, glGetTexEnvfv(GL_TEXTURE_ENV, GL_RGB_SCALE, data+1));
    glActiveTexture(GL_TEXTURE0);
    GET_I(env_other, 1, 0, glGetTexEnviv(GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, data+1));
    GET_F(texture0_current, 4, 0, glGetFloatv(GL_CURRENT_TEXTURE_COORDS, data+1));

    glMatrixMode(GL_MODELVIEW);
    glLoadIdentity();
    glTranslatef(1, -2, 3);
    glLightfv(GL_LIGHT0, GL_POSITION, position);
    glLoadIdentity();
    GET_F(light_position, 4, 0, glGetLightfv(GL_LIGHT0, GL_POSITION, data+1));
    glLightxv(GL_LIGHT0, GL_DIFFUSE, fixed_color);
    GET_I(light_diffuse, 4, 0, glGetLightxv(GL_LIGHT0, GL_DIFFUSE, data+1));
    glLightfv(GL_LIGHT0, GL_SPOT_DIRECTION, direction);
    GET_F(spot_direction, 3, 0, glGetLightfv(GL_LIGHT0, GL_SPOT_DIRECTION, data+1));
    glLightx(GL_LIGHT0, GL_SPOT_CUTOFF, 2949120);
    GET_F(spot_cutoff, 1, 0, glGetLightfv(GL_LIGHT0, GL_SPOT_CUTOFF, data+1));
    glLightf(GL_LIGHT0, GL_CONSTANT_ATTENUATION, 2);
    GET_I(attenuation, 1, 0, glGetLightxv(GL_LIGHT0, GL_CONSTANT_ATTENUATION, data+1));
    glLightf(GL_LIGHT0, GL_CONSTANT_ATTENUATION, -1);
    ERROR_CASE(bad_attenuation);
    GET_F(attenuation_retained, 1, 0, glGetLightfv(GL_LIGHT0, GL_CONSTANT_ATTENUATION, data+1));
    glLightModelfv(GL_LIGHT_MODEL_AMBIENT, color);
    GET_I(ambient, 4, 0, glGetFixedv(GL_LIGHT_MODEL_AMBIENT, data+1));
    glLightModelx(GL_LIGHT_MODEL_TWO_SIDE, 65536);
    GET_I(two_side, 1, 0, glGetIntegerv(GL_LIGHT_MODEL_TWO_SIDE, data+1));
    glMaterialfv(GL_FRONT_AND_BACK, GL_AMBIENT_AND_DIFFUSE, color);
    GET_F(material_ambient, 4, 0, glGetMaterialfv(GL_FRONT, GL_AMBIENT, data+1));
    GET_I(material_diffuse, 4, 0, glGetMaterialxv(GL_FRONT, GL_DIFFUSE, data+1));
    glMaterialxv(GL_FRONT_AND_BACK, GL_SPECULAR, fixed_color);
    GET_F(material_specular, 4, 0, glGetMaterialfv(GL_FRONT, GL_SPECULAR, data+1));
    glMaterialx(GL_FRONT_AND_BACK, GL_SHININESS, 1048576);
    GET_I(shininess, 1, 0, glGetMaterialxv(GL_FRONT, GL_SHININESS, data+1));
    glMaterialf(GL_FRONT_AND_BACK, GL_SHININESS, 129);
    ERROR_CASE(bad_shininess);
    GET_F(shininess_retained, 1, 0, glGetMaterialfv(GL_FRONT, GL_SHININESS, data+1));

    glFogx(GL_FOG_MODE, GL_LINEAR);
    glFogxv(GL_FOG_COLOR, fixed_color);
    glFogf(GL_FOG_START, -2);
    glFogx(GL_FOG_END, 262144);
    GET_I(fog_mode, 1, 0, glGetIntegerv(GL_FOG_MODE, data+1));
    GET_I(fog_color, 4, 0, glGetFixedv(GL_FOG_COLOR, data+1));
    GET_F(fog_start, 1, 0, glGetFloatv(GL_FOG_START, data+1));
    GET_I(fog_end, 1, 0, glGetFixedv(GL_FOG_END, data+1));
    glFogf(GL_FOG_DENSITY, 0.5);
    GET_F(fog_density, 1, 0, glGetFloatv(GL_FOG_DENSITY, data+1));
    glFogx(GL_FOG_DENSITY, -65536);
    ERROR_CASE(bad_fog);
    GET_F(fog_retained, 1, 0, glGetFloatv(GL_FOG_DENSITY, data+1));
    glShadeModel(GL_FLAT);
    GET_I(flat, 1, 0, glGetIntegerv(GL_SHADE_MODEL, data+1));
    glAlphaFuncx(GL_GEQUAL, 16384);
    GET_F(alpha_ref, 1, 0, glGetFloatv(GL_ALPHA_TEST_REF, data+1));
    glDepthRangex(-65536, 32768);
    GET_I(depth_clamp, 2, 0, glGetFixedv(GL_DEPTH_RANGE, data+1));
    glPolygonOffsetx(32768, -131072);
    GET_I(offset_factor, 1, 0, glGetFixedv(GL_POLYGON_OFFSET_FACTOR, data+1));
    GET_I(offset_units, 1, 0, glGetFixedv(GL_POLYGON_OFFSET_UNITS, data+1));

    glBlendEquationOES(GL_FUNC_SUBTRACT_OES);
    GET_I(blend_unified, 1, 0, glGetIntegerv(GL_BLEND_EQUATION_OES, data+1));
    glBlendEquationSeparateOES(GL_FUNC_REVERSE_SUBTRACT_OES, GL_FUNC_ADD_OES);
    GET_I(blend_rgb, 1, 0, glGetIntegerv(GL_BLEND_EQUATION_RGB_OES, data+1));
    GET_I(blend_alpha, 1, 0, glGetIntegerv(GL_BLEND_EQUATION_ALPHA_OES, data+1));
    glBlendEquationSeparateOES(GL_FUNC_ADD_OES, 0xffff);
    ERROR_CASE(bad_blend);
    GET_I(blend_retained, 1, 0, glGetIntegerv(GL_BLEND_EQUATION_RGB_OES, data+1));
    glBlendFuncSeparateOES(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA, GL_ONE, GL_ONE);
    GET_I(blend_src_rgb, 1, 0, glGetIntegerv(GL_BLEND_SRC_RGB_OES, data+1));
    GET_I(blend_dst_rgb, 1, 0, glGetIntegerv(GL_BLEND_DST_RGB_OES, data+1));
    GET_I(blend_src_alpha, 1, 0, glGetIntegerv(GL_BLEND_SRC_ALPHA_OES, data+1));
    GET_I(blend_dst_alpha, 1, 0, glGetIntegerv(GL_BLEND_DST_ALPHA_OES, data+1));
    GLuint fb, color_rb, depth_rb;
    glGenFramebuffersOES(1,&fb);
    glBindFramebufferOES(GL_FRAMEBUFFER_OES,fb);
    glGenRenderbuffersOES(1,&color_rb);
    glGenRenderbuffersOES(1,&depth_rb);
    glBindRenderbufferOES(GL_RENDERBUFFER_OES,color_rb);
    glRenderbufferStorageOES(GL_RENDERBUFFER_OES,GL_RGB565_OES,4,4);
    glFramebufferRenderbufferOES(GL_FRAMEBUFFER_OES,GL_COLOR_ATTACHMENT0_OES,GL_RENDERBUFFER_OES,color_rb);
    glBindRenderbufferOES(GL_RENDERBUFFER_OES,depth_rb);
    glRenderbufferStorageOES(GL_RENDERBUFFER_OES,GL_DEPTH_COMPONENT16_OES,4,4);
    glFramebufferRenderbufferOES(GL_FRAMEBUFFER_OES,GL_DEPTH_ATTACHMENT_OES,GL_RENDERBUFFER_OES,depth_rb);
    NSCAssert(glCheckFramebufferStatusOES(GL_FRAMEBUFFER_OES)==GL_FRAMEBUFFER_COMPLETE_OES,@"ES1 FBO");
    // Never sample a discarded attachment. Only color must survive depth discard.
    const GLenum depth_tag = GL_DEPTH_ATTACHMENT_OES, invalid_tag = 0xffff, default_tag = GL_COLOR_EXT;
    glClearColor(1,0,1,1);
    glClear(GL_COLOR_BUFFER_BIT);
    glDiscardFramebufferEXT(GL_FRAMEBUFFER_OES, 1, &depth_tag);
    ERROR_CASE(discard_depth);
    GLubyte retained[4] = {0};
    glReadPixels(0,0,1,1,GL_RGBA,GL_UNSIGNED_BYTE,retained);
    gles_result(1,"extra_discard_color_kept",retained[0],retained[1],retained[2],retained[3]);
    glDiscardFramebufferEXT(GL_FRAMEBUFFER_OES, 0, NULL);
    ERROR_CASE(discard_empty);
    glDiscardFramebufferEXT(GL_FRAMEBUFFER_OES, -1, &depth_tag);
    ERROR_CASE(discard_count);
    glDiscardFramebufferEXT(0xffff, 1, &depth_tag);
    ERROR_CASE(discard_target);
    glDiscardFramebufferEXT(GL_FRAMEBUFFER_OES, 1, &invalid_tag);
    ERROR_CASE(discard_attachment);
    glDiscardFramebufferEXT(GL_FRAMEBUFFER_OES, 1, &default_tag);
    ERROR_CASE(discard_default_token);
    ERROR_CASE(discard_error_cleared);
    glDeleteFramebuffersOES(1,&fb);
    glDeleteRenderbuffersOES(1,&depth_rb);
    glDeleteRenderbuffersOES(1,&color_rb);
#undef ERROR_CASE
#undef GET_F
#undef GET_I
#undef CHECK_QUERY
    [EAGLContext setCurrentContext:saved];
}
#pragma clang diagnostic pop
