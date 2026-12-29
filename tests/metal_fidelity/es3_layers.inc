// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
static void probe_es3_layers(void) {
    EAGLContext *saved = [EAGLContext currentContext];
    EAGLContext *ctx = [[EAGLContext alloc] initWithAPI:kEAGLRenderingAPIOpenGLES3];
    if (!ctx || ![EAGLContext setCurrentContext:ctx]) return;
#define LAYER3(texture,layer) glFramebufferTextureLayer(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,texture,0,layer)
    const GLenum unpack = GL_PIXEL_UNPACK_BUFFER;
    GLuint buf, fb;
    glGenBuffers(1,&buf);
    glGenFramebuffers(1,&fb);
    glBindFramebuffer(GL_FRAMEBUFFER,fb);
    // Separate the first-image offset from the stride between successive layers.
    // Base 8 + 4 skipped bytes. Even at 4 rows per layer and one skipped
    // layer, the final 4-byte pixel ends at byte 228 (exclusive).
    GLubyte labels[256];
    for (int i=0; i<256; ++i) labels[i]=(GLubyte)i;
    glBindBuffer(unpack,buf);
    glBufferData(unpack,sizeof labels,labels,GL_STATIC_DRAW);
    glBindBuffer(unpack,0);
    glPixelStorei(GL_UNPACK_ALIGNMENT,8);
    glPixelStorei(GL_UNPACK_ROW_LENGTH,4);
    glPixelStorei(GL_UNPACK_SKIP_ROWS,0);
    glPixelStorei(GL_UNPACK_SKIP_PIXELS,1);
    for (int shape=0; shape<2; ++shape) {
        GLenum target = shape ? GL_TEXTURE_3D : GL_TEXTURE_2D_ARRAY;
        for (int sub=0; sub<2; ++sub) {
            GLuint tex;
            glGenTextures(1,&tex);
            glBindTexture(target,tex);
            if (sub) glTexStorage3D(target,1,GL_RGBA8,2,2,3);
            for (int pbo=0; pbo<2; ++pbo) {
                glBindBuffer(unpack,pbo ? buf : 0);
                const void *src_pixels = pbo ? (const void *)8 : labels+8;
                for (int index=0; index<4; ++index) {
                    GLint image_rows = index < 2 ? 2 : 4;
                    GLint skip = index % 2;
                    glPixelStorei(GL_UNPACK_IMAGE_HEIGHT,image_rows);
                    glPixelStorei(GL_UNPACK_SKIP_IMAGES,skip);
                    if (sub) glTexSubImage3D(target,0,0,0,0,2,2,3,GL_RGBA,GL_UNSIGNED_BYTE,src_pixels);
                    else glTexImage3D(target,0,GL_RGBA8,2,2,3,0,GL_RGBA,GL_UNSIGNED_BYTE,src_pixels);
                    GLubyte samples[4][4]={0};
                    for (int k=0; k<4; ++k) {
                        LAYER3(tex,k==3 ? 2 : k);
                        glReadPixels(k==3,k==3,1,1,GL_RGBA,GL_UNSIGNED_BYTE,samples[k]);
                    }
                    char tag[96];
                    snprintf(tag,sizeof tag,"layers_%s_%s_%s_h%d_s%d",
                             shape?"3d":"array",sub?"sub":"image",pbo?"pbo":"client",image_rows,skip);
                    gles3_result(tag,samples[0][0],samples[1][0],samples[2][0],samples[3][0]);
                }
            }
            glBindBuffer(unpack,0);
            glDeleteTextures(1,&tex);
        }
    }
    glDeleteFramebuffers(1,&fb);
    glDeleteBuffers(1,&buf);
    [EAGLContext setCurrentContext:saved];
#undef LAYER3
}
#pragma clang diagnostic pop
