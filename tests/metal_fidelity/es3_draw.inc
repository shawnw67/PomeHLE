// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
static void probe_es3_draw(void) {
    EAGLContext *saved = [EAGLContext currentContext];
    EAGLContext *ctx = [[EAGLContext alloc] initWithAPI:kEAGLRenderingAPIOpenGLES3];
    if (!ctx || ![EAGLContext setCurrentContext:ctx]) return;
#define OBS(tag,a,b,c,d) gles3_result("draw_" #tag,(a),(b),(c),(d))
#define STATUS(tag) OBS(tag,0,0,0,0)
#define GUARD(data) NSCAssert((data)[0]==7 && (data)[5]==9, @"ES3 output bounds")
#define PIXEL(tag,x) do { \
    GLubyte rgba[6]={7,0,0,0,0,9}; \
    glReadBuffer(GL_COLOR_ATTACHMENT0); \
    glReadPixels(x,1,1,1,GL_RGBA,GL_UNSIGNED_BYTE,rgba+1); \
    GUARD(rgba); \
    OBS(tag,rgba[1],rgba[2],rgba[3],rgba[4]); \
} while (0)
#define UINT_PIXEL(tag,x) do { \
    GLuint rgba[6]={7,0,0,0,0,9}; \
    glReadBuffer(GL_COLOR_ATTACHMENT1); \
    glReadPixels(x,1,1,1,GL_RGBA_INTEGER,GL_UNSIGNED_INT,rgba+1); \
    GUARD(rgba); \
    OBS(tag,rgba[1],rgba[2],rgba[3],rgba[4]); \
} while (0)
    glDisable(GL_DITHER);
    glViewport(0,0,4,4);
    GLuint fb[2]={0}, tex[4]={0}, buf[3]={0}, vao=0, sampler=0;
    glGenFramebuffers(2,fb);
    glBindFramebuffer(GL_FRAMEBUFFER,fb[0]);
    glGenTextures(4,tex);
    const GLenum outputs[]={GL_COLOR_ATTACHMENT0,GL_COLOR_ATTACHMENT1};
    for (int i=0;i<2;i++) {
        glBindTexture(GL_TEXTURE_2D,tex[i]);
        glTexStorage2D(GL_TEXTURE_2D,1,i ? GL_RGBA8UI : GL_RGBA8,4,4);
        glFramebufferTexture2D(GL_FRAMEBUFFER,outputs[i],GL_TEXTURE_2D,tex[i],0);
    }
    glDrawBuffers(2,outputs);
    GLint meta[6]={7,0,0,0,0,9};
    GLint *m=meta+1;
    glGetFramebufferAttachmentParameteriv(GL_FRAMEBUFFER,outputs[0],GL_FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE,m);
    glGetFramebufferAttachmentParameteriv(GL_FRAMEBUFFER,outputs[1],GL_FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE,m+1);
    GLenum status=glCheckFramebufferStatus(GL_FRAMEBUFFER);
    OBS(fbo,status,m[0],m[1],glIsFramebuffer(fb[0]));
    NSCAssert(status==GL_FRAMEBUFFER_COMPLETE,@"ES3 draw FBO");
    glGetIntegerv(GL_DRAW_BUFFER0,m);
    glGetIntegerv(GL_DRAW_BUFFER1,m+1);
    glGetIntegerv(GL_DRAW_BUFFER2,m+2);
    glGetIntegerv(GL_READ_BUFFER,m+3);
    OBS(mrt,m[0],m[1],m[2],m[3]);
    const GLfloat green[]={0,1,0,1};
    const GLuint clear[]={5,11,17,23};
    glClearBufferfv(GL_COLOR,0,green);
    glClearBufferuiv(GL_COLOR,1,clear);
    PIXEL(clear_normalized,1);
    UINT_PIXEL(clear_uint,2);
    const GLenum invalid[]={GL_COLOR_ATTACHMENT0,GL_COLOR_ATTACHMENT0};
    glDrawBuffers(2,invalid);
    STATUS(bad_outputs);
    glGetIntegerv(GL_DRAW_BUFFER0,m);
    glGetIntegerv(GL_DRAW_BUFFER1,m+1);
    OBS(retained,m[0],m[1],0,0);
    glDrawBuffers(2,outputs);

    // Two instances cover disjoint halves. The integer attachment depends
    // on sampler wrap, whereas normalized color depends on the divisor.
    const GLchar *src[]={
        "#version 300 es\n"
        "layout(location=0) in ivec2 pos; layout(location=1) in uvec4 tint;"
        "flat out highp uvec4 v;"
        "void main(){gl_Position=vec4(float(pos.x)*0.5+float(gl_InstanceID)-0.5,float(pos.y),0.,1.);v=tint;}",
        "#version 300 es\n"
        "precision highp float; precision highp int;"
        "flat in highp uvec4 v; uniform highp usampler2D tex; uniform uvec4 bias;"
        "layout(location=0) out vec4 c; layout(location=1) out uvec4 u;"
        "void main(){c=vec4(v)/255.;u=texture(tex,vec2(1.25,0.5))+bias;}"
    };
    GLuint prog=glCreateProgram();
    for (int i=0;i<2;i++) {
        GLuint shader=glCreateShader(i ? GL_FRAGMENT_SHADER : GL_VERTEX_SHADER);
        glShaderSource(shader,1,src+i,NULL);
        glCompileShader(shader);
        glGetShaderiv(shader,GL_COMPILE_STATUS,m+i);
        glAttachShader(prog,shader);
        glDeleteShader(shader);
    }
    glLinkProgram(prog);
    glGetProgramiv(prog,GL_LINK_STATUS,m+2);
    OBS(shaders,m[0],m[1],m[2],glGetFragDataLocation(prog,"u"));
    NSCAssert(m[0] && m[1] && m[2],@"ES3 draw shaders");
    glUseProgram(prog);
    GLint bias=glGetUniformLocation(prog,"bias");
    glUniform1i(glGetUniformLocation(prog,"tex"),0);
    glUniform4ui(bias,1,2,3,4);
    GLuint out[6]={7,0,0,0,0,9};
    glGetUniformuiv(prog,bias,out+1);
    GUARD(out);
    OBS(uniform,out[1],out[2],out[3],out[4]);

    const GLubyte pixels[]={9,19,29,39,51,61,71,81};
    glBindTexture(GL_TEXTURE_2D,tex[2]);
    glTexStorage2D(GL_TEXTURE_2D,1,GL_RGBA8UI,2,1);
    glTexSubImage2D(GL_TEXTURE_2D,0,0,0,2,1,GL_RGBA_INTEGER,GL_UNSIGNED_BYTE,pixels);
    glGetTexParameteriv(GL_TEXTURE_2D,GL_TEXTURE_IMMUTABLE_FORMAT,m);
    glGetTexParameteriv(GL_TEXTURE_2D,GL_TEXTURE_IMMUTABLE_LEVELS,m+1);
    OBS(immutable,m[0],m[1],0,0);
    glTexStorage2D(GL_TEXTURE_2D,1,GL_RGBA8UI,2,1);
    STATUS(redefine);
    glGenSamplers(1,&sampler);
    glBindSampler(0,sampler);
    glSamplerParameteri(sampler,GL_TEXTURE_MIN_FILTER,GL_NEAREST);
    glSamplerParameteri(sampler,GL_TEXTURE_MAG_FILTER,GL_NEAREST);
    glSamplerParameteri(sampler,GL_TEXTURE_WRAP_S,GL_REPEAT);
    glGetIntegerv(GL_SAMPLER_BINDING,m);
    glGetSamplerParameteriv(sampler,GL_TEXTURE_MIN_FILTER,m+1);
    glGetSamplerParameteriv(sampler,GL_TEXTURE_WRAP_S,m+2);
    OBS(sampler,(GLuint)m[0]==sampler,m[1],m[2],glIsSampler(sampler));
    glSamplerParameteri(sampler,GL_TEXTURE_MAG_FILTER,GL_LINEAR_MIPMAP_LINEAR);
    STATUS(bad_sampler);
    glGetSamplerParameteriv(sampler,GL_TEXTURE_MAG_FILTER,m);
    OBS(sampler_retained,m[0],0,0,0);

    const GLshort quad[]={-1,-1,1,-1,-1,1,1,1};
    const GLubyte colors[]={7,7,7,7, 255,0,0,255, 0,0,255,255};
    const GLushort indices[]={3,0,1,2,3};
    glGenVertexArrays(1,&vao);
    glBindVertexArray(vao);
    glGenBuffers(3,buf);
    glBindBuffer(GL_ARRAY_BUFFER,buf[0]);
    glBufferData(GL_ARRAY_BUFFER,sizeof quad,quad,GL_STATIC_DRAW);
    glVertexAttribIPointer(0,2,GL_SHORT,0,NULL);
    glEnableVertexAttribArray(0);
    glBindBuffer(GL_ARRAY_BUFFER,buf[1]);
    glBufferData(GL_ARRAY_BUFFER,sizeof colors,colors,GL_STATIC_DRAW);
    glVertexAttribIPointer(1,4,GL_UNSIGNED_BYTE,4,(void *)4);
    glEnableVertexAttribArray(1);
    glVertexAttribDivisor(1,1);
    glBindBuffer(GL_ELEMENT_ARRAY_BUFFER,buf[2]);
    glBufferData(GL_ELEMENT_ARRAY_BUFFER,sizeof indices,indices,GL_STATIC_DRAW);
    glGetVertexAttribIiv(1,GL_VERTEX_ATTRIB_ARRAY_INTEGER,m);
    glGetVertexAttribiv(1,GL_VERTEX_ATTRIB_ARRAY_DIVISOR,m+1);
    glGetVertexAttribiv(1,GL_VERTEX_ATTRIB_ARRAY_STRIDE,m+2);
    void *ptr=NULL;
    glGetVertexAttribPointerv(1,GL_VERTEX_ATTRIB_ARRAY_POINTER,&ptr);
    OBS(attrib,m[0],m[1],m[2],ptr==(void *)4);
    glBindVertexArray(0);
    glGetVertexAttribiv(1,GL_VERTEX_ATTRIB_ARRAY_ENABLED,m);
    glGetVertexAttribiv(1,GL_VERTEX_ATTRIB_ARRAY_DIVISOR,m+1);
    glGetIntegerv(GL_ELEMENT_ARRAY_BUFFER_BINDING,m+2);
    OBS(default_vao,m[0],m[1],m[2],0);
    glBindVertexArray(vao);
    glGetIntegerv(GL_VERTEX_ARRAY_BINDING,m);
    glGetIntegerv(GL_ELEMENT_ARRAY_BUFFER_BINDING,m+1);
    glGetVertexAttribiv(1,GL_VERTEX_ATTRIB_ARRAY_BUFFER_BINDING,m+2);
    OBS(rebound,(GLuint)m[0]==vao,(GLuint)m[1]==buf[2],(GLuint)m[2]==buf[1],glIsVertexArray(vao));
    glVertexAttribI4ui(3,0x80000001u,0xffffffffu,19,7);
    glGetVertexAttribIuiv(3,GL_CURRENT_VERTEX_ATTRIB,out+1);
    GUARD(out);
    OBS(integer_value,out[1],out[2],out[3],out[4]);
    glDrawArraysInstanced(GL_TRIANGLE_STRIP,0,4,2);
    PIXEL(arrays_left,0);
    PIXEL(arrays_right,3);
    UINT_PIXEL(arrays_integer,0);
    glVertexAttribDivisor(1,2);
    glSamplerParameteri(sampler,GL_TEXTURE_WRAP_S,GL_CLAMP_TO_EDGE);
    glDrawElementsInstanced(GL_TRIANGLE_STRIP,4,GL_UNSIGNED_SHORT,(void *)2,2);
    PIXEL(elements_left,0);
    PIXEL(elements_right,3);
    UINT_PIXEL(elements_integer,3);
    glDrawBuffers(1,outputs);
    glClearBufferfv(GL_COLOR,0,green);
    glClearBufferuiv(GL_COLOR,1,clear);
    PIXEL(mask_clear,0);
    UINT_PIXEL(mask_preserve,0);
    glDrawBuffers(2,outputs);
    glUniform4uiv(bias,1,clear);
    glDrawRangeElements(GL_TRIANGLE_STRIP,0,3,4,GL_UNSIGNED_SHORT,(void *)2);
    PIXEL(range_left,0);
    PIXEL(range_right,3);
    UINT_PIXEL(range_integer,0);
    glGetIntegerv(GL_READ_BUFFER,m);
    OBS(read_buffer,m[0],0,0,0);

    glReadBuffer(GL_COLOR_ATTACHMENT0);
    glBindFramebuffer(GL_DRAW_FRAMEBUFFER,fb[1]);
    glBindTexture(GL_TEXTURE_2D,tex[3]);
    glTexStorage2D(GL_TEXTURE_2D,1,GL_RGBA8,4,4);
    glFramebufferTexture2D(GL_DRAW_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_TEXTURE_2D,tex[3],0);
    glGetIntegerv(GL_READ_FRAMEBUFFER_BINDING,m);
    glGetIntegerv(GL_DRAW_FRAMEBUFFER_BINDING,m+1);
    OBS(split,(GLuint)m[0]==fb[0],(GLuint)m[1]==fb[1],glCheckFramebufferStatus(GL_DRAW_FRAMEBUFFER),0);
    GUARD(meta);
    glBlitFramebuffer(0,0,4,4,4,0,0,4,GL_COLOR_BUFFER_BIT,GL_NEAREST);
    glBindFramebuffer(GL_READ_FRAMEBUFFER,fb[1]);
    PIXEL(blit_flip,0);
    glBindVertexArray(0);
    glBindSampler(0,0);
    glUseProgram(0);
    glDeleteProgram(prog);
    glDeleteSamplers(1,&sampler);
    glDeleteVertexArrays(1,&vao);
    glDeleteBuffers(3,buf);
    glDeleteFramebuffers(2,fb);
    glDeleteTextures(4,tex);
    STATUS(cleanup);
    [EAGLContext setCurrentContext:saved];
#undef UINT_PIXEL
#undef PIXEL
#undef GUARD
#undef STATUS
#undef OBS
}
#pragma clang diagnostic pop
