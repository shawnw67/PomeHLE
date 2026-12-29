// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

static void probe_es3_feedback(void) {
    EAGLContext *saved = [EAGLContext currentContext];
    EAGLContext *ctx = [[EAGLContext alloc] initWithAPI:kEAGLRenderingAPIOpenGLES3];
    if (!ctx || ![EAGLContext setCurrentContext:ctx]) return;
#define OBS(tag,a,b,c,d) gles3_result("feedback_" #tag,(a),(b),(c),(d))
    GLuint fb=0, tex=0, buf[2]={0}, tf=0, q=0;
    glDisable(GL_DITHER);
    glViewport(0,0,4,4);
    glGenFramebuffers(1,&fb);
    glBindFramebuffer(GL_FRAMEBUFFER,fb);
    glGenTextures(1,&tex);
    glBindTexture(GL_TEXTURE_2D,tex);
    glTexStorage2D(GL_TEXTURE_2D,1,GL_RGBA8,4,4);
    glFramebufferTexture2D(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_TEXTURE_2D,tex,0);
    NSCAssert(glCheckFramebufferStatus(GL_FRAMEBUFFER)==GL_FRAMEBUFFER_COMPLETE,@"Feedback FBO");
    const GLchar *src[]={
        "#version 300 es\nlayout(std140) uniform Params { uvec4 seed; uvec4 delta; };flat out highp uvec4 rec;void main(){int i=gl_VertexID;gl_Position=vec4(2.0*vec2((i<<1)&2,i&2)-1.0,0.0,1.0);gl_PointSize=1.0;rec=seed+uint(i)*delta;}",
        "#version 300 es\nprecision highp float;flat in highp uvec4 rec;layout(location=0) out vec4 c;void main(){c=vec4(rec)/255.0;}"
    };
    GLint m[4]={0};
    GLuint p=glCreateProgram();
    for (int i=0;i<2;++i) {
        GLuint sh=glCreateShader(i ? GL_FRAGMENT_SHADER : GL_VERTEX_SHADER);
        glShaderSource(sh,1,src+i,NULL);
        glCompileShader(sh);
        glGetShaderiv(sh,GL_COMPILE_STATUS,m+i);
        glAttachShader(p,sh);
        glDeleteShader(sh);
    }
    const GLchar *varying="rec";
    glTransformFeedbackVaryings(p,1,&varying,GL_INTERLEAVED_ATTRIBS);
    glLinkProgram(p);
    glGetProgramiv(p,GL_LINK_STATUS,m+2);
    glGetProgramiv(p,GL_TRANSFORM_FEEDBACK_VARYINGS,m+3);
    OBS(shaders,m[0],m[1],m[2],m[3]);
    NSCAssert(m[0] && m[1] && m[2],@"Feedback program");
    glUseProgram(p);
    GLuint block=glGetUniformBlockIndex(p,"Params");
    glGetActiveUniformBlockiv(p,block,GL_UNIFORM_BLOCK_DATA_SIZE,m);
    glGetActiveUniformBlockiv(p,block,GL_UNIFORM_BLOCK_ACTIVE_UNIFORMS,m+1);
    glGetActiveUniformBlockiv(p,block,GL_UNIFORM_BLOCK_REFERENCED_BY_VERTEX_SHADER,m+2);
    glGetActiveUniformBlockiv(p,block,GL_UNIFORM_BLOCK_REFERENCED_BY_FRAGMENT_SHADER,m+3);
    OBS(block,m[0],m[1],m[2],m[3]);
    GLchar name[32]={0};
    GLsizei len=0;
    glGetActiveUniformBlockName(p,block,sizeof name,&len,name);
    OBS(block_name,len,strcmp(name,"Params")==0,block!=GL_INVALID_INDEX,
        glGetUniformBlockIndex(p,"Missing")==GL_INVALID_INDEX);
    const GLchar *fields[]={"seed","delta"};
    GLuint indices[2]={GL_INVALID_INDEX,GL_INVALID_INDEX};
    glGetUniformIndices(p,2,fields,indices);
    glGetActiveUniformsiv(p,2,indices,GL_UNIFORM_OFFSET,m);
    glGetActiveUniformsiv(p,2,indices,GL_UNIFORM_TYPE,m+2);
    OBS(fields,m[0],m[1],m[2],m[3]);
    const GLuint values[]={17,33,65,255,1,2,3,0};
    glGenBuffers(2,buf);
    glBindBuffer(GL_UNIFORM_BUFFER,buf[0]);
    glBufferData(GL_UNIFORM_BUFFER,sizeof values,values,GL_DYNAMIC_DRAW);
    glBindBufferRange(GL_UNIFORM_BUFFER,2,buf[0],0,sizeof values);
    glUniformBlockBinding(p,block,2);
    glGetActiveUniformBlockiv(p,block,GL_UNIFORM_BLOCK_BINDING,m);
    glGetIntegeri_v(GL_UNIFORM_BUFFER_BINDING,2,m+1);
    glGetIntegeri_v(GL_UNIFORM_BUFFER_START,2,m+2);
    glGetIntegeri_v(GL_UNIFORM_BUFFER_SIZE,2,m+3);
    OBS(ubo_binding,m[0],(GLuint)m[1]==buf[0],m[2],m[3]);
    GLenum ty=0;
    glGetTransformFeedbackVarying(p,0,sizeof name,&len,m,&ty,name);
    OBS(varying,len,strcmp(name,"rec")==0,m[0],ty);

    // Capture vertices 0 and 3, skipping 1 and 2 while paused. Guards
    // surround the bound range to expose writes outside the capture.
    GLuint data[48]={0};
    data[3]=713; data[12]=827;
    glGenTransformFeedbacks(1,&tf);
    glBindTransformFeedback(GL_TRANSFORM_FEEDBACK,tf);
    glBindBuffer(GL_TRANSFORM_FEEDBACK_BUFFER,buf[1]);
    glBufferData(GL_TRANSFORM_FEEDBACK_BUFFER,sizeof data,data,GL_DYNAMIC_READ);
    glBindBufferRange(GL_TRANSFORM_FEEDBACK_BUFFER,0,buf[1],16,32);
    glGetIntegeri_v(GL_TRANSFORM_FEEDBACK_BUFFER_BINDING,0,m);
    glGetIntegeri_v(GL_TRANSFORM_FEEDBACK_BUFFER_START,0,m+1);
    glGetIntegeri_v(GL_TRANSFORM_FEEDBACK_BUFFER_SIZE,0,m+2);
    OBS(range,(GLuint)m[0]==buf[1],m[1],m[2],glIsTransformFeedback(tf));
    glGenQueries(1,&q);
    const GLenum written=GL_TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN;
    glEnable(GL_RASTERIZER_DISCARD);
    glBeginQuery(written,q);
    glBeginTransformFeedback(GL_POINTS);
#define STATE(tag) do { \
    glGetIntegerv(GL_TRANSFORM_FEEDBACK_ACTIVE,m); \
    glGetIntegerv(GL_TRANSFORM_FEEDBACK_PAUSED,m+1); \
    glGetQueryiv(written,GL_CURRENT_QUERY,m+2); \
    OBS(tag,m[0],m[1],(GLuint)m[2]==q,glIsEnabled(GL_RASTERIZER_DISCARD)); \
} while (0)
    STATE(active);
    glDrawArrays(GL_POINTS,0,1);
    glPauseTransformFeedback();
    STATE(paused);
    glDrawArrays(GL_POINTS,1,2);
    glResumeTransformFeedback();
    STATE(resumed);
    glDrawArrays(GL_POINTS,3,1);
    glEndTransformFeedback();
    glEndQuery(written);
    glDisable(GL_RASTERIZER_DISCARD);
    GLuint count=0, ready=0;
    glGetQueryObjectuiv(q,GL_QUERY_RESULT,&count);
    glGetQueryObjectuiv(q,GL_QUERY_RESULT_AVAILABLE,&ready);
    glGetIntegerv(GL_TRANSFORM_FEEDBACK_ACTIVE,m);
    glGetIntegerv(GL_TRANSFORM_FEEDBACK_PAUSED,m+1);
    OBS(finished,count,ready,m[0],m[1]);
    const void *map=glMapBufferRange(GL_TRANSFORM_FEEDBACK_BUFFER,0,sizeof data,GL_MAP_READ_BIT);
    NSCAssert(map,@"Feedback readback");
    memcpy(data,map,sizeof data);
    GLboolean ok=glUnmapBuffer(GL_TRANSFORM_FEEDBACK_BUFFER);
    OBS(first,data[4],data[5],data[6],data[7]);
    OBS(second,data[8],data[9],data[10],data[11]);
    OBS(guards,data[3],data[12],ok,0);

    // Each draw sequence emits exactly two points. Vary only the
    // glDrawArrays first index, pause sequence, range offset and capacity.
    // Retain extra guarded backing even beyond the largest requested range.
    const struct { const char *label; GLint mode, first, offset, capacity; } cases[]={
        {"single0",0,0,1,2},
        {"single3",0,3,1,6},
        {"split00",1,0,1,6},
        {"split01",1,1,1,6},
        {"split03",1,3,1,6},
        {"pause03",2,3,1,6},
        {"gap03",3,3,1,6},
        {"gap01",3,1,1,6},
        {"gap00",3,0,1,6},
        {"gap03_short",3,3,1,2},
        {"gap03_zero",3,3,0,6},
        {"gap03_zero_short",3,3,0,2},
    };
    glEnable(GL_RASTERIZER_DISCARD);
    for (size_t n=0;n<sizeof cases/sizeof cases[0];++n) {
        const GLint mode=cases[n].mode, first=cases[n].first;
        const GLint start=cases[n].offset, end=start+cases[n].capacity;
        GLuint slots[12][4]={0};
        glBufferData(GL_TRANSFORM_FEEDBACK_BUFFER,sizeof slots,slots,GL_DYNAMIC_READ);
        glBindBufferRange(GL_TRANSFORM_FEEDBACK_BUFFER,0,buf[1],start*16,(end-start)*16);
        glBeginQuery(written,q);
        glBeginTransformFeedback(GL_POINTS);
        if (mode==0) {
            glDrawArrays(GL_POINTS,first,2);
        } else {
            glDrawArrays(GL_POINTS,0,1);
            if (mode>=2) {
                glPauseTransformFeedback();
                if (mode==3) glDrawArrays(GL_POINTS,1,2);
                glResumeTransformFeedback();
            }
            glDrawArrays(GL_POINTS,first,1);
        }
        glEndTransformFeedback();
        glEndQuery(written);
        GLuint total=0;
        glGetQueryObjectuiv(q,GL_QUERY_RESULT,&total);
        const void *mapped=glMapBufferRange(GL_TRANSFORM_FEEDBACK_BUFFER,0,sizeof slots,GL_MAP_READ_BIT);
        NSCAssert(mapped,@"Feedback matrix readback");
        memcpy(slots,mapped,sizeof slots);
        GLboolean unmapped=glUnmapBuffer(GL_TRANSFORM_FEEDBACK_BUFFER);
        GLuint packed[4]={0}, mask=0, guards=1;
        for (GLint j=0;j<12;++j) {
            const GLuint *v=slots[j];
            if (!(v[0]|v[1]|v[2]|v[3])) continue;
            mask|=1u<<j;
            if (j<start || j>=end) guards=0;
            if (j>=start && j<start+4)
                packed[j-start]=v[0]|(v[1]<<8)|(v[2]<<16)|(v[3]<<24);
        }
        char tag[80];
        snprintf(tag,sizeof tag,"feedback_matrix_%s_data",cases[n].label);
        gles3_result(tag,packed[0],packed[1],packed[2],packed[3]);
        snprintf(tag,sizeof tag,"feedback_matrix_%s_meta",cases[n].label);
        gles3_result(tag,total,mask,guards,unmapped);
    }
    glDisable(GL_RASTERIZER_DISCARD);

    const GLuint updated[]={31,81,147,255,0,0,0,0};
    glBufferSubData(GL_UNIFORM_BUFFER,0,sizeof updated,updated);
    glDrawArrays(GL_TRIANGLES,0,3);
    GLubyte pixel[4]={0};
    glReadPixels(1,1,1,1,GL_RGBA,GL_UNSIGNED_BYTE,pixel);
    OBS(pixel,pixel[0],pixel[1],pixel[2],pixel[3]);
    glDeleteQueries(1,&q);
    glDeleteTransformFeedbacks(1,&tf);
    glDeleteBuffers(2,buf);
    glDeleteTextures(1,&tex);
    glDeleteFramebuffers(1,&fb);
    glUseProgram(0);
    glDeleteProgram(p);
    OBS(cleanup,glIsProgram(p),glIsQuery(q),glIsTransformFeedback(tf),glIsBuffer(buf[0]));
#undef STATE
#undef OBS
    [EAGLContext setCurrentContext:saved];
}
