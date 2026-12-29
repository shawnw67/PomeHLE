// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
static void probe_es2_extra(void) {
    EAGLContext *saved=[EAGLContext currentContext];
    EAGLContext *ctx=[[EAGLContext alloc] initWithAPI:kEAGLRenderingAPIOpenGLES2];
    if (!ctx || ![EAGLContext setCurrentContext:ctx]) return;
#define REPORT(tag,a,b,c,d) gles_result(2,"extra_" #tag,(a),(b),(c),(d))
#define CHECK_GL(tag) REPORT(tag,0,0,0,0)
#define DRAW(tag) do { \
    GLubyte p[6]={1,0,0,0,0,2}; \
    glDrawArrays(GL_TRIANGLES,0,3); \
    glReadPixels(2,2,1,1,GL_RGBA,GL_UNSIGNED_BYTE,p+1); \
    REPORT(tag,p[1],p[2],p[3],p[4]); \
    NSCAssert(p[0]==1 && p[5]==2,@"GLES pixel guard"); \
} while (0)
    glDisable(GL_DITHER);
    glViewport(0,0,4,4);
    GLuint textures[2],fb,depth,vbo;
    glGenTextures(2,textures);
    glBindTexture(GL_TEXTURE_2D,textures[0]);
    glTexImage2D(GL_TEXTURE_2D,0,GL_RGBA,4,4,0,GL_RGBA,GL_UNSIGNED_BYTE,NULL);
    glGenFramebuffers(1,&fb);
    glBindFramebuffer(GL_FRAMEBUFFER,fb);
    glFramebufferTexture2D(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_TEXTURE_2D,textures[0],0);
    glGenRenderbuffers(1,&depth);
    glBindRenderbuffer(GL_RENDERBUFFER,depth);
    glRenderbufferStorage(GL_RENDERBUFFER,GL_DEPTH_COMPONENT16,4,4);
    glFramebufferRenderbuffer(GL_FRAMEBUFFER,GL_DEPTH_ATTACHMENT,GL_RENDERBUFFER,depth);
    GLint meta[4]={0};
    glGetFramebufferAttachmentParameteriv(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_FRAMEBUFFER_ATTACHMENT_OBJECT_NAME,meta);
    glGetFramebufferAttachmentParameteriv(GL_FRAMEBUFFER,GL_DEPTH_ATTACHMENT,GL_FRAMEBUFFER_ATTACHMENT_OBJECT_NAME,meta+1);
    glGetRenderbufferParameteriv(GL_RENDERBUFFER,GL_RENDERBUFFER_WIDTH,meta+2);
    glGetRenderbufferParameteriv(GL_RENDERBUFFER,GL_RENDERBUFFER_HEIGHT,meta+3);
    REPORT(attachments,(GLuint)meta[0]==textures[0],(GLuint)meta[1]==depth,meta[2],meta[3]);
    const GLchar *sources[]={
        "attribute vec2 p;uniform mat2 m;uniform float z;void main(){gl_Position=vec4(m*p,z,1.);}",
        "precision mediump float;uniform sampler2D s;uniform vec2 uv;uniform vec4 tint;void main(){gl_FragColor=texture2D(s,uv)*tint;}"
    };
    GLuint program=glCreateProgram();
    GLint ready[4]={0,0,0,glCheckFramebufferStatus(GL_FRAMEBUFFER)==GL_FRAMEBUFFER_COMPLETE};
    for (int i=0;i<2;i++) {
        GLuint part=glCreateShader(i ? GL_FRAGMENT_SHADER : GL_VERTEX_SHADER);
        glShaderSource(part,1,sources+i,NULL);
        glCompileShader(part);
        glGetShaderiv(part,GL_COMPILE_STATUS,ready+i);
        glAttachShader(program,part);
        glDeleteShader(part);
    }
    glBindAttribLocation(program,1,"p");
    glLinkProgram(program);
    glGetProgramiv(program,GL_LINK_STATUS,ready+2);
    REPORT(ready,ready[0],ready[1],ready[2],ready[3]);
    NSCAssert(ready[0]&&ready[1]&&ready[2]&&ready[3],@"ES2 setup");
    glUseProgram(program);
    const GLfloat tri[]={-1,-1,3,-1,-1,3};
    glGenBuffers(1,&vbo);
    glBindBuffer(GL_ARRAY_BUFFER,vbo);
    glBufferData(GL_ARRAY_BUFFER,sizeof tri,tri,GL_STATIC_DRAW);
    glVertexAttribPointer(1,2,GL_FLOAT,GL_FALSE,0,NULL);
    glEnableVertexAttribArray(1);
    GLint m=glGetUniformLocation(program,"m"),z=glGetUniformLocation(program,"z");
    GLint s=glGetUniformLocation(program,"s"),uv=glGetUniformLocation(program,"uv");
    GLint tint=glGetUniformLocation(program,"tint");
    REPORT(uniforms,m>=0&&z>=0,s>=0&&uv>=0,tint>=0,glGetUniformLocation(program,"absent")==-1);
    const GLfloat matrix[]={1,2,3,4},identity[]={1,0,0,1},white[]={1,1,1,1};
    GLfloat out[6]={9,0,0,0,0,8};
    glUniformMatrix2fv(m,1,GL_FALSE,matrix);
    glGetUniformfv(program,m,out+1);
    REPORT(matrix,out[1],out[2],out[3],out[4]);
    glUniformMatrix2fv(m,1,GL_FALSE,identity);
    glUniform1i(s,1);
    GLint sampler[3]={7,-1,9};
    glGetUniformiv(program,s,sampler+1);
    REPORT(guards,out[0]==9&&out[5]==8,sampler[0]==7,sampler[1],sampler[2]==9);
    glUniform4f(tint,1,0.5f,0.25f,0);
    glUniform2f(tint,1,1);
    CHECK_GL(wrong_shape);
    glUniform4f(-1,0,0,0,0);
    glGetUniformfv(program,tint,out+1);
    REPORT(tint_retained,out[1]*4,out[2]*4,out[3]*4,out[4]*4);
    glUniform4fv(tint,1,white);
    glActiveTexture(GL_TEXTURE1);
    glBindTexture(GL_TEXTURE_2D,textures[1]);
    glTexParameteri(GL_TEXTURE_2D,GL_TEXTURE_MIN_FILTER,GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D,GL_TEXTURE_MAG_FILTER,GL_NEAREST);
    glPixelStorei(GL_UNPACK_ALIGNMENT,8);
    // Second row starts at byte eight for every format. Use asymmetric data.
    const GLubyte texels[]={17,33,55,77,91,115,132,198, 43,83,127,171,187,211,245,255};
    const GLubyte patch[]={211,19,97,233};
#define UPLOAD(tag,fmt) do { \
    glTexImage2D(GL_TEXTURE_2D,0,fmt,2,2,0,fmt,GL_UNSIGNED_BYTE,texels); \
    glUniform2f(uv,0.75f,0.75f); DRAW(tag##_row); \
    glTexSubImage2D(GL_TEXTURE_2D,0,0,0,1,1,fmt,GL_UNSIGNED_BYTE,patch); \
    glUniform2f(uv,0.25f,0.25f); DRAW(tag##_patch); \
    glUniform2f(uv,0.25f,0.75f); DRAW(tag##_retained); \
} while (0)
    UPLOAD(alpha,GL_ALPHA);
    UPLOAD(luminance,GL_LUMINANCE);
    UPLOAD(la,GL_LUMINANCE_ALPHA);
    UPLOAD(rgb,GL_RGB);
    UPLOAD(rgba,GL_RGBA);
#undef UPLOAD
    glGetIntegerv(GL_UNPACK_ALIGNMENT,meta);
    REPORT(unpack,meta[0],0,0,0);
    glTexImage2D(GL_TEXTURE_2D,0,GL_RGBA,2,2,0,GL_ALPHA,GL_UNSIGNED_BYTE,texels);
    CHECK_GL(mixed_format);
    DRAW(mixed_retained);
    glTexImage2D(GL_TEXTURE_2D,0,GL_LUMINANCE,2,2,1,GL_LUMINANCE,GL_UNSIGNED_BYTE,texels);
    CHECK_GL(nonzero_border);
    DRAW(border_retained);
    glTexImage2D(GL_TEXTURE_2D,0,GL_LUMINANCE_ALPHA,2,2,0,GL_LUMINANCE_ALPHA,GL_UNSIGNED_BYTE,NULL);
    glTexSubImage2D(GL_TEXTURE_2D,0,0,0,2,2,GL_LUMINANCE_ALPHA,GL_UNSIGNED_BYTE,texels);
    GLenum uploadError=glGetError();
    REPORT(allocate_then_write,uploadError,0,0,0);
    if (uploadError==GL_NO_ERROR) { DRAW(allocated_pixel); }
    else { REPORT(allocated_pixel,0,0,0,uploadError); } // No sampling uninitialized storage.
    glClearColor(0,1,0,1);
    glClear(GL_COLOR_BUFFER_BIT);
    glCopyTexImage2D(GL_TEXTURE_2D,0,GL_RGBA,0,0,2,2,0);
    glGenerateMipmap(GL_TEXTURE_2D);
    glClearColor(0,0,1,1);
    glClear(GL_COLOR_BUFFER_BIT);
    glCopyTexSubImage2D(GL_TEXTURE_2D,0,1,0,0,0,1,1);
    const GLfloat coord[]={0.75f,0.25f};
    glUniform2fv(uv,1,coord);
    DRAW(copy_patch);
    glUniform2f(uv,0.25f,0.25f);
    DRAW(copy_original);
    glEnable(GL_BLEND);
    glBlendFuncSeparate(GL_ONE,GL_ONE,GL_ZERO,GL_ONE);
    glClearColor(1,0,0,0);
    glClear(GL_COLOR_BUFFER_BIT);
    DRAW(blend_add);
    glBlendEquationSeparate(GL_FUNC_REVERSE_SUBTRACT,GL_FUNC_ADD);
    DRAW(blend_reverse);
    glDisable(GL_BLEND);
    glEnable(GL_DEPTH_TEST);
    glClearDepthf(0.5f);
    glClear(GL_COLOR_BUFFER_BIT|GL_DEPTH_BUFFER_BIT);
    glUniform1f(z,0.5f);
    DRAW(depth_fail);
    glUniform1f(z,-0.5f);
    DRAW(depth_pass);
    glUniform2fv(uv,1,coord);
    DRAW(depth_equal_blocked);
    glDepthFunc(GL_LEQUAL);
    DRAW(depth_equal_pass);
    // Never sample a discarded attachment. Only color must survive depth discard.
    const GLenum depth_tag = GL_DEPTH_ATTACHMENT, invalid_tag = 0xffff, default_tag = GL_COLOR_EXT;
    glClearColor(1,0,1,1);
    glClear(GL_COLOR_BUFFER_BIT);
    glDiscardFramebufferEXT(GL_FRAMEBUFFER, 1, &depth_tag);
    CHECK_GL(discard_depth);
    GLubyte retained[4] = {0};
    glReadPixels(0,0,1,1,GL_RGBA,GL_UNSIGNED_BYTE,retained);
    REPORT(discard_color_kept,retained[0],retained[1],retained[2],retained[3]);
    glDiscardFramebufferEXT(GL_FRAMEBUFFER, 0, NULL);
    CHECK_GL(discard_empty);
    glDiscardFramebufferEXT(GL_FRAMEBUFFER, -1, &depth_tag);
    CHECK_GL(discard_count);
    glDiscardFramebufferEXT(0xffff, 1, &depth_tag);
    CHECK_GL(discard_target);
    glDiscardFramebufferEXT(GL_FRAMEBUFFER, 1, &invalid_tag);
    CHECK_GL(discard_attachment);
    glDiscardFramebufferEXT(GL_FRAMEBUFFER, 1, &default_tag);
    CHECK_GL(discard_default_token);
    CHECK_GL(discard_error_cleared);
    glUseProgram(0);
    glDeleteProgram(program);
    glDeleteBuffers(1,&vbo);
    glDeleteFramebuffers(1,&fb);
    glDeleteRenderbuffers(1,&depth);
    glDeleteTextures(2,textures);
    CHECK_GL(cleanup);
    [EAGLContext setCurrentContext:saved];
#undef DRAW
#undef REPORT
#undef CHECK_GL
}
#pragma clang diagnostic pop
