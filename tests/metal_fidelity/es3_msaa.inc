// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

static void probe_es3_msaa(void) {
    EAGLContext *saved=[EAGLContext currentContext];
    EAGLContext *ctx=[[EAGLContext alloc] initWithAPI:kEAGLRenderingAPIOpenGLES3];
    if (!ctx || ![EAGLContext setCurrentContext:ctx]) return;
#define OBS(tag,a,b,c,d) gles3_result("msaa_" #tag,(a),(b),(c),(d))
    GLint n=0, maximum=0, counts[17]={0};
    glGetIntegerv(GL_MAX_SAMPLES,&maximum);
    glGetInternalformativ(GL_RENDERBUFFER,GL_RGBA8,GL_NUM_SAMPLE_COUNTS,1,&n);
    glGetInternalformativ(GL_RENDERBUFFER,GL_RGBA8,GL_SAMPLES,16,counts);
    BOOL valid=n>0;
    for (int i=0;i<n && i<16;i++)
        valid &= counts[i]>0 && counts[i]<=maximum && (!i || counts[i-1]>counts[i]);
    OBS(list,maximum>=4,counts[0]>=4,valid,counts[16]==0);
    GLuint fb[2]={0}, rb[2]={0};
    glGenFramebuffers(2,fb);
    glGenRenderbuffers(2,rb);
    GLenum status[2]={0};
    GLint samples[2]={0};
    for (int i=0;i<2;i++) {
        glBindFramebuffer(GL_FRAMEBUFFER,fb[i]);
        glBindRenderbuffer(GL_RENDERBUFFER,rb[i]);
        glRenderbufferStorageMultisample(GL_RENDERBUFFER,i?0:4,GL_RGBA8,4,4);
        glGetRenderbufferParameteriv(GL_RENDERBUFFER,GL_RENDERBUFFER_SAMPLES,samples+i);
        glFramebufferRenderbuffer(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_RENDERBUFFER,rb[i]);
        status[i]=glCheckFramebufferStatus(GL_FRAMEBUFFER);
    }
    OBS(storage,samples[0]>=4,samples[1],status[0],status[1]);
    glBindFramebuffer(GL_FRAMEBUFFER,fb[0]);
    glDisable(GL_DITHER);
    const GLenum color=GL_COLOR_ATTACHMENT0;
    const GLfloat red[]={1,0,0,1}, green[]={0,1,0,1};
    glInvalidateFramebuffer(GL_FRAMEBUFFER,1,&color);
    glClearBufferfv(GL_COLOR,0,red);
    GLint active=0, buffers=0;
    glGetIntegerv(GL_SAMPLES,&active);
    glGetIntegerv(GL_SAMPLE_BUFFERS,&buffers);
    OBS(full,active==samples[0],buffers,0,0);
    // Rewrite the entire surface before sampling either side.
    glInvalidateSubFramebuffer(GL_DRAW_FRAMEBUFFER,1,&color,2,0,2,4);
    glClearBufferfv(GL_COLOR,0,red);
    glEnable(GL_SCISSOR_TEST);
    glScissor(2,0,2,4);
    glClearBufferfv(GL_COLOR,0,green);
    glDisable(GL_SCISSOR_TEST);
    OBS(sub,glCheckFramebufferStatus(GL_FRAMEBUFFER),glIsEnabled(GL_SCISSOR_TEST),0,0);
    glBindFramebuffer(GL_DRAW_FRAMEBUFFER,fb[1]);
    glBlitFramebuffer(0,0,4,4,0,0,4,4,GL_COLOR_BUFFER_BIT,GL_NEAREST);
    GLint read=0,draw=0;
    glGetIntegerv(GL_READ_FRAMEBUFFER_BINDING,&read);
    glGetIntegerv(GL_DRAW_FRAMEBUFFER_BINDING,&draw);
    OBS(blit,(GLuint)read==fb[0],(GLuint)draw==fb[1],0,0);
    glBindFramebuffer(GL_READ_FRAMEBUFFER,fb[1]);
    for (int i=0;i<2;i++) {
        GLubyte px[4]={0};
        glReadPixels(1+2*i,1,1,1,GL_RGBA,GL_UNSIGNED_BYTE,px);
        gles3_result(i?"msaa_right":"msaa_left",px[0],px[1],px[2],px[3]);
    }
    glBindFramebuffer(GL_FRAMEBUFFER,0);
    glDeleteRenderbuffers(2,rb);
    glDeleteFramebuffers(2,fb);
    glGetIntegerv(GL_READ_FRAMEBUFFER_BINDING,&read);
    glGetIntegerv(GL_DRAW_FRAMEBUFFER_BINDING,&draw);
    OBS(restore,read,draw,glIsFramebuffer(fb[0]),glIsRenderbuffer(rb[1]));
#undef OBS
    [EAGLContext setCurrentContext:saved];
}
