// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

static void probe_es3_uniforms(void) {
    EAGLContext *saved = [EAGLContext currentContext];
    EAGLContext *ctx = [[EAGLContext alloc] initWithAPI:kEAGLRenderingAPIOpenGLES3];
    if (!ctx || ![EAGLContext setCurrentContext:ctx]) return;
#define OBS(tag,a,b,c,d) gles3_result("uniforms_" #tag,(a),(b),(c),(d))
    GLuint fb=0, tex=0;
    glGenTextures(1,&tex);
    glBindTexture(GL_TEXTURE_2D,tex);
    glTexStorage2D(GL_TEXTURE_2D,1,GL_RGBA8,4,4);
    glGenFramebuffers(1,&fb);
    glBindFramebuffer(GL_FRAMEBUFFER,fb);
    glFramebufferTexture2D(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_TEXTURE_2D,tex,0);
    NSCAssert(glCheckFramebufferStatus(GL_FRAMEBUFFER)==GL_FRAMEBUFFER_COMPLETE,@"Uniform framebuffer");
    glDisable(GL_DITHER);
    glViewport(0,0,4,4);
    const GLchar *src[]={
        "#version 300 es\n"
        "precision highp float;\n"
        "precision highp int;\n"
        "uniform mat2x3 a;\n"
        "uniform mat2x4 b;\n"
        "uniform mat3x2 c;\n"
        "uniform mat3x4 d;\n"
        "uniform mat4x2 e;\n"
        "uniform mat4x3 f;\n"
        "uniform uint x;\n"
        "uniform uvec2 y;\n"
        "uniform uvec3 z;\n"
        "layout(location=3) in ivec4 iv;\n"
        "layout(location=4) in uvec4 uv;\n"
        "flat out highp uvec3 rgb;\n"
        "void main(){\n"
        "    int i=gl_VertexID;\n"
        "    gl_Position=vec4(2.0*vec2((i<<1)&2,i&2)-1.0,0.0,1.0);\n"
        "    uint m=uint(a[1][2]+b[1][3]+c[2][1]+d[2][3]+e[3][1]+f[3][2]);\n"
        "    rgb=uvec3(m, x+y.x+y.y+z.x+z.y+z.z, uint(iv.z)+uv.y+uv.z);\n"
        "}\n",
        "#version 300 es\n"
        "precision highp float;\n"
        "flat in highp uvec3 rgb;\n"
        "layout(location=0) out vec4 color;\n"
        "void main() { color=vec4(vec3(rgb),255.0)/255.0; }\n"
    };
    GLuint p=glCreateProgram();
    GLint status[4]={0};
    for (int i=0;i<2;i++) {
        GLuint sh=glCreateShader(i?GL_FRAGMENT_SHADER:GL_VERTEX_SHADER);
        glShaderSource(sh,1,src+i,NULL);
        glCompileShader(sh);
        glGetShaderiv(sh,GL_COMPILE_STATUS,status+i);
        glAttachShader(p,sh);
        glDeleteShader(sh);
    }
    glProgramParameteri(p,GL_PROGRAM_BINARY_RETRIEVABLE_HINT,GL_TRUE);
    glLinkProgram(p);
    glGetProgramiv(p,GL_LINK_STATUS,status+2);
    glGetProgramiv(p,GL_ACTIVE_UNIFORMS,status+3);
    OBS(program,status[0],status[1],status[2],status[3]);
    NSCAssert(status[0] && status[1] && status[2],@"Uniform program");
    glUseProgram(p);
    // All components are small, exactly representable integers. Keep every
    // component of each column-major readback in the trace, including gaps.
    const GLfloat values[]={1,2,3,4,5,6,7,8,9,10,11,12};
#define MATRIX(tag,field,setter) do { \
    GLint loc=glGetUniformLocation(p,#field); \
    NSCAssert(loc>=0,@"Uniform missing"); \
    setter(loc,1,GL_FALSE,values); \
    GLfloat result[16]={0}; \
    glGetUniformfv(p,loc,result); \
    GLuint packed[4]={0}; \
    for (int j=0;j<16;j++) { \
        GLfloat v=result[j]; \
        GLuint n=v>=0 && v<=255 && v==(GLuint)v ? (GLuint)v : 255; \
        packed[j/4]|=n<<(8*(j%4)); \
    } \
    OBS(tag,packed[0],packed[1],packed[2],packed[3]); \
} while(0)
    MATRIX(m23,a,glUniformMatrix2x3fv);
    MATRIX(m24,b,glUniformMatrix2x4fv);
    MATRIX(m32,c,glUniformMatrix3x2fv);
    MATRIX(m34,d,glUniformMatrix3x4fv);
    MATRIX(m42,e,glUniformMatrix4x2fv);
    MATRIX(m43,f,glUniformMatrix4x3fv);
#undef MATRIX
    GLint x=glGetUniformLocation(p,"x"), y=glGetUniformLocation(p,"y"), z=glGetUniformLocation(p,"z");
    NSCAssert(x>=0 && y>=0 && z>=0,@"Unsigned uniforms missing");
#define READ(tag,loc) do { \
    GLuint u[4]={0}; \
    glGetUniformuiv(p,loc,u); \
    OBS(tag,u[0],u[1],u[2],u[3]); \
} while(0)
    glUniform1ui(x,0xffffffffu); READ(u1,x);
    glUniform2ui(y,0x80000000u,17); READ(u2,y);
    glUniform3ui(z,21,0x80000001u,0xfffffffeu); READ(u3,z);
    const GLuint vector[]={1,2,3,4,5,6};
    glUniform1uiv(x,1,vector); READ(u1v,x);
    glUniform2uiv(y,1,vector+1); READ(u2v,y);
    glUniform3uiv(z,1,vector+3); READ(u3v,z);
    glUniform2ui(x,42,43); READ(wrong_size,x);
    glUniform1ui(-1,44); READ(inactive,x);
#undef READ
    GLint iv[4]={0};
    glVertexAttribI4i(3,-1,-300,5,6);
    glGetVertexAttribIiv(3,GL_CURRENT_VERTEX_ATTRIB,iv);
    OBS(i4,iv[0],iv[1],iv[2],iv[3]);
    const GLint si[]={-2,19,7,-4};
    glVertexAttribI4iv(3,si);
    glGetVertexAttribIiv(3,GL_CURRENT_VERTEX_ATTRIB,iv);
    OBS(i4v,iv[0],iv[1],iv[2],iv[3]);
    const GLuint ui[]={0xffffffffu,8,9,0x80000001u};
    GLuint uv[4]={0};
    glVertexAttribI4uiv(4,ui);
    glGetVertexAttribIuiv(4,GL_CURRENT_VERTEX_ATTRIB,uv);
    OBS(u4v,uv[0],uv[1],uv[2],uv[3]);
    glDrawArrays(GL_TRIANGLES,0,3);
    GLubyte px[4]={0};
    glReadPixels(1,1,1,1,GL_RGBA,GL_UNSIGNED_BYTE,px);
    OBS(pixel,px[0],px[1],px[2],px[3]);
    // Never export driver binaries. Reload this device's own linked program
    // in the same context and check the initial uniform state after linking.
    GLint formats=0, capacity=0, hint=0;
    glGetIntegerv(GL_NUM_PROGRAM_BINARY_FORMATS,&formats);
    glGetProgramiv(p,GL_PROGRAM_BINARY_LENGTH,&capacity);
    glGetProgramiv(p,GL_PROGRAM_BINARY_RETRIEVABLE_HINT,&hint);
    OBS(binary_support,formats>0,capacity>0,hint,0);
    GLint written=0, linked=0, active=0, loc=-1;
    GLuint initial=~0u;
    if (formats>0 && capacity>0) {
        NSCAssert(capacity<(64<<20),@"Unexpected program binary length");
        GLubyte *binary=calloc((size_t)capacity+1,1);
        NSCAssert(binary,@"Binary allocation");
        binary[capacity]=0xa5;
        GLenum format=0;
        glGetProgramBinary(p,capacity,&written,&format,binary);
        NSCAssert(written>0 && written<=capacity && binary[capacity]==0xa5,@"Program binary bounds");
        GLuint copy=glCreateProgram();
        glProgramBinary(copy,format,binary,written);
        free(binary);
        glGetProgramiv(copy,GL_LINK_STATUS,&linked);
        if (linked) {
            glGetProgramiv(copy,GL_ACTIVE_UNIFORMS,&active);
            loc=glGetUniformLocation(copy,"x");
            if (loc>=0) glGetUniformuiv(copy,loc,&initial);
        }
        glDeleteProgram(copy);
    }
    OBS(binary_restore,linked,active,loc>=0,initial);
    glUseProgram(0);
    glDeleteProgram(p);
    glDeleteFramebuffers(1,&fb);
    glDeleteTextures(1,&tex);
    OBS(cleanup,glIsProgram(p),glIsFramebuffer(fb),glIsTexture(tex),0);
#undef OBS
    [EAGLContext setCurrentContext:saved];
}
