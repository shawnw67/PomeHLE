// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// ETC2 individual mode, equal subblocks and zero selectors. One RGB8 block
// per layer. The deliberately oversized calls still fit the backing storage.
static void probe_es3_compressed(void) {
    EAGLContext *saved=EAGLContext.currentContext;
    EAGLContext *ctx=[[EAGLContext alloc] initWithAPI:3];
    if (!ctx || ![EAGLContext setCurrentContext:ctx]) return;
    const GLubyte blocks[10][8]={
        {0}, {255,0,0}, {0,255,0}, {0,0,255}, {255,255,0},
        {0,0,255}, {255,0,0}, {0,255,0}, {255,0,255}, {0}
    };
    const GLchar *src[]={
        "#version 300 es\nvoid main(){int i=gl_VertexID;gl_Position=vec4(2.0*vec2((i<<1)&2,i&2)-1.0,0.0,1.0);}",
        "#version 300 es\nprecision highp float;uniform highp sampler2DArray t;out vec4 c;void main(){c=texelFetch(t,ivec3(1,1,int(gl_FragCoord.x)),0);}"
    };
    GLuint program=glCreateProgram(), fb=0, target=0, unpack=0;
    for (int i=0; i<2; i++) {
        GLuint shader=glCreateShader(i?GL_FRAGMENT_SHADER:GL_VERTEX_SHADER);
        glShaderSource(shader,1,src+i,NULL);
        glCompileShader(shader);
        glAttachShader(program,shader);
        glDeleteShader(shader);
    }
    glLinkProgram(program);
    GLint linked=0;
    glGetProgramiv(program,GL_LINK_STATUS,&linked);
    NSCAssert(linked,@"ETC2 array shader");
    glUseProgram(program);
    glDisable(GL_DITHER);
    glViewport(0,0,3,1);
    glGenTextures(1,&target);
    glBindTexture(GL_TEXTURE_2D,target);
    glTexStorage2D(GL_TEXTURE_2D,1,GL_RGBA8,3,1);
    glGenFramebuffers(1,&fb);
    glBindFramebuffer(GL_FRAMEBUFFER,fb);
    glFramebufferTexture2D(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_TEXTURE_2D,target,0);
    NSCAssert(glCheckFramebufferStatus(GL_FRAMEBUFFER)==GL_FRAMEBUFFER_COMPLETE,@"ETC2 output");
    glGenBuffers(1,&unpack);
    glBindBuffer(GL_PIXEL_UNPACK_BUFFER,unpack);
    glBufferData(GL_PIXEL_UNPACK_BUFFER,sizeof blocks,blocks,GL_STATIC_DRAW);
    const GLenum array=GL_TEXTURE_2D_ARRAY, fmt=GL_COMPRESSED_RGB8_ETC2;
    const char *operations[]={"image","bad_image","sub","bad_sub"};
    for (int pbo=0;pbo<2;pbo++) {
        GLuint tex=0;
        glGenTextures(1,&tex);
        glBindTexture(array,tex);
        glTexParameteri(array,GL_TEXTURE_MIN_FILTER,GL_NEAREST);
        glTexParameteri(array,GL_TEXTURE_MAG_FILTER,GL_NEAREST);
        glBindBuffer(GL_PIXEL_UNPACK_BUFFER,pbo?unpack:0);
        NSCAssert(glGetError()==GL_NO_ERROR,@"ETC2 setup");
        for (int step=0;step<4;step++) {
            const int bad=step&1, index=bad?5:(step==0?1:4);
            const void *data=pbo?(const void *)(uintptr_t)(index*8):blocks[index];
            if (step<2) glCompressedTexImage3D(array,0,fmt,4,4,3,0,bad?32:24,data);
            else glCompressedTexSubImage3D(array,0,0,0,1,4,4,1,fmt,bad?16:8,data);
            GLenum upload=glGetError();
            glDrawArrays(GL_TRIANGLES,0,3);
            GLuint pixels[3]={0};
            glReadPixels(0,0,3,1,GL_RGBA,GL_UNSIGNED_BYTE,pixels);
            char label[80];
            snprintf(label,sizeof label,"compressed_%s_%s",pbo?"pbo":"client",operations[step]);
            gles3_result(label,pixels[0],pixels[1],pixels[2],upload);
        }
        glDeleteTextures(1,&tex);
    }
    glDeleteBuffers(1,&unpack);
    glDeleteFramebuffers(1,&fb);
    glDeleteTextures(1,&target);
    glUseProgram(0);
    glDeleteProgram(program);
    [EAGLContext setCurrentContext:saved];
}
