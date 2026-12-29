// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
static void probe_es3_transfer(void) {
    EAGLContext *saved = [EAGLContext currentContext];
    EAGLContext *ctx = [[EAGLContext alloc] initWithAPI:kEAGLRenderingAPIOpenGLES3];
    if (!ctx || ![EAGLContext setCurrentContext:ctx]) return;
#define T3(tag,a,b,c,d) gles3_result("transfer_" #tag,(a),(b),(c),(d))
#define ERR3(tag) T3(tag,0,0,0,0)
#define PIXEL3(tag,x,y) do { \
    GLubyte p[6] = {1,0,0,0,0,2}; \
    glReadPixels(x,y,1,1,GL_RGBA,GL_UNSIGNED_BYTE,p+1); \
    T3(tag,p[1],p[2],p[3],p[4]); \
    NSCAssert(p[0]==1 && p[5]==2,@"ES3 transfer pixel guard"); \
} while (0)
#define LAYER3(texture,layer) glFramebufferTextureLayer(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,texture,0,layer)
    const GLenum rd = GL_COPY_READ_BUFFER, wr = GL_COPY_WRITE_BUFFER;
    const GLenum unpack = GL_PIXEL_UNPACK_BUFFER, pack = GL_PIXEL_PACK_BUFFER;
    const GLenum array = GL_TEXTURE_2D_ARRAY, volume = GL_TEXTURE_3D;
    GLubyte src[176], blank[176];
    for (int i=0; i<176; ++i) { src[i]=(GLubyte)(11+i); blank[i]=0xcc; }
    GLuint buf[2], textures[2], fb;
    GLint v[4] = {0};
    glGenBuffers(2,buf);
    glBindBuffer(rd,buf[0]);
    glBufferData(rd,sizeof src,src,GL_STATIC_DRAW);
    glBindBuffer(wr,buf[1]);
    glBufferData(wr,sizeof blank,blank,GL_DYNAMIC_COPY);
    glGetBufferParameteriv(rd,GL_BUFFER_SIZE,v);
    glGetBufferParameteriv(wr,GL_BUFFER_USAGE,v+1);
    T3(setup,glIsBuffer(buf[0]),glIsBuffer(buf[1]),v[0],v[1]);
    glCopyBufferSubData(rd,wr,8,16,32);
    ERR3(copy);

    GLubyte *out = glMapBufferRange(wr,24,16,GL_MAP_WRITE_BIT|GL_MAP_FLUSH_EXPLICIT_BIT);
    NSCAssert(out,@"ES3 write map");
    void *queried = NULL;
    glGetBufferPointerv(wr,GL_BUFFER_MAP_POINTER,&queried);
    glGetBufferParameteriv(wr,GL_BUFFER_MAPPED,v);
    glGetBufferParameteriv(wr,GL_BUFFER_ACCESS_FLAGS,v+1);
    T3(mapped_info,out!=NULL,queried==out,v[0],v[1]);
    GLint64 extent[4] = {71,0,0,83};
    glGetBufferParameteri64v(wr,GL_BUFFER_MAP_OFFSET,extent+1);
    glGetBufferParameteri64v(wr,GL_BUFFER_MAP_LENGTH,extent+2);
    T3(mapped_size,extent[0],extent[1],extent[2],extent[3]);
    for (int i=0; i<16; ++i) out[i]=(GLubyte)(0x90+i);
    // Flush offsets are relative to the mapped range.
    glFlushMappedBufferRange(wr,0,8);
    glFlushMappedBufferRange(wr,8,8);
    ERR3(map_write);
    GLboolean ok = glUnmapBuffer(wr);
    glGetBufferPointerv(wr,GL_BUFFER_MAP_POINTER,&queried);
    glGetBufferParameteriv(wr,GL_BUFFER_MAPPED,v);
    glGetBufferParameteriv(wr,GL_BUFFER_MAP_LENGTH,v+1);
    T3(unmapped,ok,queried==NULL,v[0],v[1]);
    const GLubyte *in = glMapBufferRange(wr,12,40,GL_MAP_READ_BIT);
    NSCAssert(in,@"ES3 copied data");
    T3(copy_prefix,in[0],in[4],in[11],in[12]);
    T3(copy_mid,in[16],in[17],in[18],in[19]);
    T3(copy_suffix,in[27],in[28],in[35],in[36]);
    T3(unmap_read,glUnmapBuffer(wr),0,0,0);
    glFlushMappedBufferRange(wr,0,4);
    ERR3(flush_unmapped);
    out=glMapBufferRange(wr,4,4,GL_MAP_READ_BIT|GL_MAP_FLUSH_EXPLICIT_BIT);
    T3(map_bad_flags,out==NULL,0,0,0);
    if (out) glUnmapBuffer(wr);
    out=glMapBufferRange(wr,172,8,GL_MAP_READ_BIT);
    T3(map_bad_bounds,out==NULL,0,0,0);
    if (out) glUnmapBuffer(wr);
    glCopyBufferSubData(rd,rd,0,4,8);
    ERR3(overlap);
    glCopyBufferSubData(rd,wr,0,172,8);
    ERR3(copy_bad_bounds);
    glGetBufferParameteriv(wr,GL_BUFFER_SIZE,v);
    glGetBufferParameteriv(wr,GL_BUFFER_MAPPED,v+1);
    T3(after_errors,v[0],v[1],0,0);

    glGenTextures(2,textures);
    glBindTexture(array,textures[0]);
    glTexStorage3D(array,1,GL_RGBA8,2,2,2);
    glGetTexParameteriv(array,GL_TEXTURE_IMMUTABLE_FORMAT,v);
    glGetTexParameteriv(array,GL_TEXTURE_IMMUTABLE_LEVELS,v+1);
    T3(tex_alloc,v[0],v[1],0,0);
    glBindBuffer(unpack,buf[0]);
    glPixelStorei(GL_UNPACK_ALIGNMENT,8);
    glPixelStorei(GL_UNPACK_ROW_LENGTH,4);
    glPixelStorei(GL_UNPACK_IMAGE_HEIGHT,3);
    glPixelStorei(GL_UNPACK_SKIP_IMAGES,1);
    glPixelStorei(GL_UNPACK_SKIP_ROWS,1);
    glPixelStorei(GL_UNPACK_SKIP_PIXELS,1);
    glGetIntegerv(GL_UNPACK_IMAGE_HEIGHT,v);
    glGetIntegerv(GL_UNPACK_ROW_LENGTH,v+1);
    glGetIntegerv(GL_UNPACK_SKIP_IMAGES,v+2);
    glGetIntegerv(GL_PIXEL_UNPACK_BUFFER_BINDING,v+3);
    T3(unpack_query,v[0],v[1],v[2],(GLuint)v[3]==buf[0]);
    // First texel of each layer starts at byte 84 and 132 respectively.
    glTexSubImage3D(array,0,0,0,0,2,2,2,GL_RGBA,GL_UNSIGNED_BYTE,(const void *)16);
    ERR3(array_upload);
    glPixelStorei(GL_UNPACK_ALIGNMENT,4);
    glPixelStorei(GL_UNPACK_ROW_LENGTH,0);
    glPixelStorei(GL_UNPACK_IMAGE_HEIGHT,0);
    glPixelStorei(GL_UNPACK_SKIP_IMAGES,0);
    glPixelStorei(GL_UNPACK_SKIP_ROWS,0);
    glPixelStorei(GL_UNPACK_SKIP_PIXELS,0);
    glGenFramebuffers(1,&fb);
    glBindFramebuffer(GL_FRAMEBUFFER,fb);
    LAYER3(textures[0],0);
    PIXEL3(layer0,0,0);
    PIXEL3(layer0_corner,1,1);
    LAYER3(textures[0],1);
    glGetFramebufferAttachmentParameteriv(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_FRAMEBUFFER_ATTACHMENT_TEXTURE_LAYER,v);
    glGetFramebufferAttachmentParameteriv(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_FRAMEBUFFER_ATTACHMENT_OBJECT_NAME,v+1);
    T3(layer1_info,v[0],(GLuint)v[1]==textures[0],glCheckFramebufferStatus(GL_FRAMEBUFFER),0);
    PIXEL3(layer1,0,0);
    PIXEL3(layer1_corner,1,1);
    glTexSubImage3D(array,0,1,1,1,1,1,1,GL_RGBA,GL_UNSIGNED_BYTE,(const void *)24);
    ERR3(sub_update);
    glBindBuffer(unpack,0);
    PIXEL3(sub_pixel,1,1);
    LAYER3(textures[0],0);
    PIXEL3(layer0_preserved,1,1);

    glBindBuffer(pack,buf[1]);
    glBufferData(pack,sizeof blank,blank,GL_STREAM_READ);
    glPixelStorei(GL_PACK_ALIGNMENT,8);
    glPixelStorei(GL_PACK_ROW_LENGTH,5);
    glPixelStorei(GL_PACK_SKIP_ROWS,1);
    glPixelStorei(GL_PACK_SKIP_PIXELS,1);
    glGetIntegerv(GL_PACK_ALIGNMENT,v);
    glGetIntegerv(GL_PACK_ROW_LENGTH,v+1);
    glGetIntegerv(GL_PACK_SKIP_ROWS,v+2);
    glGetIntegerv(GL_PACK_SKIP_PIXELS,v+3);
    T3(pack_setup,v[0],v[1],v[2],v[3]);
    // Byte offset 8, row stride 24, one skipped row and pixel.
    glReadPixels(0,0,2,2,GL_RGBA,GL_UNSIGNED_BYTE,(void *)8);
    ERR3(pack_read);
    in=glMapBufferRange(pack,0,sizeof blank,GL_MAP_READ_BIT);
    NSCAssert(in,@"ES3 pack map");
    T3(pack_border,in[8],in[35],in[44],in[68]);
    T3(pack_first,in[36],in[37],in[38],in[39]);
    T3(pack_last,in[64],in[65],in[66],in[67]);
    T3(pack_unmap,glUnmapBuffer(pack),0,0,0);
    glPixelStorei(GL_PACK_ALIGNMENT,4);
    glPixelStorei(GL_PACK_ROW_LENGTH,0);
    glPixelStorei(GL_PACK_SKIP_ROWS,0);
    glPixelStorei(GL_PACK_SKIP_PIXELS,0);
    glReadPixels(0,0,1,1,GL_RGBA,GL_UNSIGNED_BYTE,(void *)176);
    ERR3(pack_overrun);
    glBindBuffer(pack,0);
    glTexImage3D(array,0,GL_RGBA8,2,2,2,0,GL_RGBA,GL_UNSIGNED_BYTE,NULL);
    ERR3(immutable_resize);
    glGetIntegerv(GL_PIXEL_PACK_BUFFER_BINDING,v);
    glGetIntegerv(GL_PIXEL_UNPACK_BUFFER_BINDING,v+1);
    T3(release,v[0],v[1],0,0);

    glBindTexture(volume,textures[1]);
    glTexImage3D(volume,0,GL_RGBA8,2,2,2,0,GL_RGBA,GL_UNSIGNED_BYTE,src);
    ERR3(volume_image);
    LAYER3(textures[1],1);
    PIXEL3(volume_top,0,0);
    LAYER3(textures[0],0);
    glCopyTexSubImage3D(volume,0,1,1,1,0,0,1,1);
    ERR3(volume_copy);
    LAYER3(textures[1],1);
    PIXEL3(volume_patch,1,1);
    LAYER3(textures[1],0);
    PIXEL3(volume_old,1,1);
    glDeleteFramebuffers(1,&fb);
    glDeleteTextures(2,textures);
    glDeleteBuffers(2,buf);
    ERR3(cleanup);
    [EAGLContext setCurrentContext:saved];
#undef LAYER3
#undef PIXEL3
#undef ERR3
#undef T3
}
#pragma clang diagnostic pop
