// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

static void probe_es3_values(void) {
    EAGLContext *saved=[EAGLContext currentContext];
    EAGLContext *ctx=[[EAGLContext alloc] initWithAPI:kEAGLRenderingAPIOpenGLES3];
    if (!ctx || ![EAGLContext setCurrentContext:ctx]) return;
#define OBS(tag,a,b,c,d) gles3_result("values_" #tag,(a),(b),(c),(d))
    GLuint sampler=0;
    glGenSamplers(1,&sampler);
    glBindSampler(1,sampler);
    const GLfloat hi=6.25f;
    glSamplerParameterf(sampler,GL_TEXTURE_MIN_LOD,-2.75f);
    glSamplerParameterfv(sampler,GL_TEXTURE_MAX_LOD,&hi);
    GLfloat lod[2]={0};
    GLuint bits[2]={0};
    glGetSamplerParameterfv(sampler,GL_TEXTURE_MIN_LOD,lod);
    glGetSamplerParameterfv(sampler,GL_TEXTURE_MAX_LOD,lod+1);
    memcpy(bits,lod,sizeof bits);
    OBS(lod,bits[0],bits[1],glIsSampler(sampler),0);
    const GLint wrap=GL_MIRRORED_REPEAT;
    glSamplerParameteriv(sampler,GL_TEXTURE_WRAP_R,&wrap);
    glSamplerParameterf(sampler,GL_TEXTURE_MAG_FILTER,GL_NEAREST);
    GLfloat state[2]={0};
    glGetSamplerParameterfv(sampler,GL_TEXTURE_WRAP_R,state);
    glGetSamplerParameterfv(sampler,GL_TEXTURE_MAG_FILTER,state+1);
    OBS(sampler,state[0]==wrap,state[1]==GL_NEAREST,0,0);

    GLuint fb=0,rb[2]={0};
    glGenFramebuffers(1,&fb);
    glBindFramebuffer(GL_FRAMEBUFFER,fb);
    glGenRenderbuffers(2,rb);
    glBindRenderbuffer(GL_RENDERBUFFER,rb[0]);
    glRenderbufferStorage(GL_RENDERBUFFER,GL_RGBA8I,4,4);
    glFramebufferRenderbuffer(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_RENDERBUFFER,rb[0]);
    glBindRenderbuffer(GL_RENDERBUFFER,rb[1]);
    glRenderbufferStorage(GL_RENDERBUFFER,GL_DEPTH24_STENCIL8,4,4);
    glFramebufferRenderbuffer(GL_FRAMEBUFFER,GL_DEPTH_STENCIL_ATTACHMENT,GL_RENDERBUFFER,rb[1]);
    glViewport(0,0,4,4);
    GLenum status=glCheckFramebufferStatus(GL_FRAMEBUFFER);
    OBS(framebuffer,status,0,0,0);
    NSCAssert(status==GL_FRAMEBUFFER_COMPLETE,@"Integer surface");
#define PIXEL(tag) do { \
    GLint px[4]={0}; \
    glReadPixels(1,1,1,1,GL_RGBA_INTEGER,GL_INT,px); \
    OBS(tag,px[0],px[1],px[2],px[3]); \
} while(0)
    const GLint initial[]={-128,65,-1,42};
    glClearBufferiv(GL_COLOR,0,initial);
    PIXEL(signed_clear);
    const GLchar *src[]={
        "#version 300 es\nvoid main(){int i=gl_VertexID;gl_Position=vec4(2.0*vec2((i<<1)&2,i&2)-1.0,0.0,1.0);}",
        "#version 300 es\nlayout(location=0) out highp ivec4 c;void main(){c=ivec4(-7,19,-99,127);}"
    };
    GLint linked=0;
    GLuint p=glCreateProgram();
    for (int i=0;i<2;i++) {
        GLuint sh=glCreateShader(i?GL_FRAGMENT_SHADER:GL_VERTEX_SHADER);
        glShaderSource(sh,1,src+i,NULL);
        glCompileShader(sh);
        glAttachShader(p,sh);
        glDeleteShader(sh);
    }
    glLinkProgram(p);
    glGetProgramiv(p,GL_LINK_STATUS,&linked);
    OBS(link,linked,0,0,0);
    NSCAssert(linked,@"Integer program");
    glUseProgram(p);
    glEnable(GL_DEPTH_TEST);
    glDepthFunc(GL_LESS);
    glEnable(GL_STENCIL_TEST);
    glStencilFunc(GL_EQUAL,75,255);
    // The triangle has depth 0.5. Fail one test at a time, then pass both.
    glClearBufferfi(GL_DEPTH_STENCIL,0,0.25f,75);
    glDrawArrays(GL_TRIANGLES,0,3);
    PIXEL(depth_reject);
    glClearBufferfi(GL_DEPTH_STENCIL,0,0.75f,76);
    glDrawArrays(GL_TRIANGLES,0,3);
    PIXEL(stencil_reject);
    glClearBufferfi(GL_DEPTH_STENCIL,0,0.75f,75);
    glDrawArrays(GL_TRIANGLES,0,3);
    PIXEL(pass);
    glClearBufferfi(GL_DEPTH_STENCIL,1,0.25f,75);
    PIXEL(bad_index);
    glUseProgram(0);
    glDeleteProgram(p);
    glDeleteFramebuffers(1,&fb);
    glDeleteRenderbuffers(2,rb);
    glDeleteSamplers(1,&sampler);
    OBS(cleanup,glIsProgram(p),glIsFramebuffer(fb),glIsRenderbuffer(rb[1]),glIsSampler(sampler));
#undef PIXEL
#undef OBS
    [EAGLContext setCurrentContext:saved];
}
