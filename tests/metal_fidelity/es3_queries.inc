// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Compare support and writeback, not vendor-specific limits. Each query
// starts with a sentinel and consumes its own error before the next type.
static BOOL same_extension(const GLubyte *first, const GLubyte *next) {
    return first && next && *first && !strcmp((const char *)first,(const char *)next);
}

static void probe_es3_queries(void) {
    EAGLContext *saved = EAGLContext.currentContext;
    const GLenum keys[] = {
        GL_NUM_EXTENSIONS,
        GL_MAX_3D_TEXTURE_SIZE,
        GL_MAX_ARRAY_TEXTURE_LAYERS,
        GL_MAX_UNIFORM_BUFFER_BINDINGS,
        GL_MAX_TRANSFORM_FEEDBACK_SEPARATE_ATTRIBS,
        GL_UNIFORM_BUFFER_BINDING,
        GL_TRANSFORM_FEEDBACK_BINDING,
        GL_TRANSFORM_FEEDBACK_ACTIVE,
        GL_TRANSFORM_FEEDBACK_PAUSED,
        GL_SAMPLER_BINDING,
        GL_PIXEL_PACK_BUFFER_BINDING,
        GL_COPY_READ_BUFFER_BINDING,
        GL_RASTERIZER_DISCARD,
        GL_MAX_DRAW_BUFFERS,
        GL_MAX_SAMPLES,
        GL_VERTEX_ARRAY_BINDING,
        GL_MAX_TEXTURE_LOD_BIAS,
        GL_MAX_COLOR_ATTACHMENTS,
    };
    for (int api=2; api<=3; ++api) {
        EAGLContext *ctx = [[EAGLContext alloc] initWithAPI:(EAGLRenderingAPI)api];
        if (!ctx || ![EAGLContext setCurrentContext:ctx]) {
            [EAGLContext setCurrentContext:saved];
            return;
        }
        for (unsigned i=0; i<sizeof keys/sizeof keys[0]; ++i) {
            GLint n=-1;
            GLfloat f=-1;
            GLboolean b=255;
            glGetIntegerv(keys[i], &n);
            GLenum ei=glGetError();
            glGetFloatv(keys[i], &f);
            GLenum ef=glGetError();
            glGetBooleanv(keys[i], &b);
            char tag[48];
            snprintf(tag,sizeof tag,"queries_api%d_%02u",api,i);
            BOOL single=api==2 && keys[i]==GL_MAX_COLOR_ATTACHMENTS;
            gles3_result(tag,single ? n : n<0 ? 2 : n>0,single ? (int)f : f<0 ? 2 : f>0,
                         b,(ei<<16)|ef);
            if (keys[i]==GL_MAX_COLOR_ATTACHMENTS || keys[i]==GL_MAX_TEXTURE_LOD_BIAS) {
                GLint64 wide=-1;
                glGetInteger64v(keys[i],&wide);
                snprintf(tag,sizeof tag,"queries_wide%d_%02u",api,i);
                gles3_result(tag,single ? (GLuint)wide : wide>0,wide<0,0,0);
            }
        }
    }
    GLint count=0;
    glGetIntegerv(GL_NUM_EXTENSIONS,&count);
    const GLubyte *first=glGetStringi(GL_EXTENSIONS,0);
    const GLubyte *last=glGetStringi(GL_EXTENSIONS,(GLuint)count-1);
    gles3_result("queries_indexed",count>0,first!=NULL,last!=NULL,
                 same_extension(first,glGetStringi(GL_EXTENSIONS,0)));
    gles3_result("queries_index_end",glGetStringi(GL_EXTENSIONS,count)==NULL,0,0,0);
    gles3_result("queries_index_name",glGetStringi(GL_VENDOR,0)==NULL,0,0,0);
    gles3_result("queries_recover",same_extension(first,glGetStringi(GL_EXTENSIONS,0)),0,0,0);
    [EAGLContext setCurrentContext:saved];
}
