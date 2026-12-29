// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
#import <OpenGLES/EAGL.h>
#import <OpenGLES/ES1/gl.h>
#import <OpenGLES/ES1/glext.h>
#import <OpenGLES/ES2/gl.h>

static void gles_result(int api, const char *name, uint32_t a, uint32_t b, uint32_t c, uint32_t d) {
    printf("TRACE_IOS family=gles case=es%d_%s value=%u,%u,%u,%u,%u\n",
           api, name, a,b,c,d,glGetError());
}

static void probe_gles_api(int api) {
    EAGLContext *ctx = [[EAGLContext alloc] initWithAPI:api == 1 ? kEAGLRenderingAPIOpenGLES1 : kEAGLRenderingAPIOpenGLES2];
    if (!ctx || ![EAGLContext setCurrentContext:ctx]) return;
    GLint iv[16];
    GLfloat fv[16];
    GLboolean bv[4] = {0};
#define ONE(tag,x) gles_result(api,#tag,(uint32_t)(x),0,0,0)
#define FOUR(tag,x) gles_result(api,#tag,(x)[0],(x)[1],(x)[2],(x)[3])
#define INTS(tag,key) do { memset(iv,0,sizeof iv); glGetIntegerv(key,iv); FOUR(tag,iv); } while(0)
#define FLOATS(tag,key) do { memset(fv,0,sizeof fv); glGetFloatv(key,fv); \
    for(int i=0;i<4;i++) iv[i]=(int32_t)(fv[i]*65536); FOUR(tag,iv); } while(0)

    ONE(invalid_string,glGetString(0xffff)==NULL);
    ONE(error_consumed,glGetError());
    glViewport(2,4,12,18);
    INTS(viewport,GL_VIEWPORT);
    glViewport(0,0,-1,1);
    ONE(bad_viewport,0);
    INTS(viewport_retained,GL_VIEWPORT);
    glEnable(0xffff);
    ONE(bad_enable,0);
    glPixelStorei(GL_UNPACK_ALIGNMENT,3);
    ONE(bad_alignment,0);
    INTS(unpack,GL_UNPACK_ALIGNMENT);
    glSampleCoverage(0.25f, GL_TRUE);
    FLOATS(coverage,GL_SAMPLE_COVERAGE_VALUE);
    INTS(invert,GL_SAMPLE_COVERAGE_INVERT);
    glDepthRangef(1,0);
    FLOATS(range,GL_DEPTH_RANGE);
    glActiveTexture(GL_TEXTURE1);
    INTS(active,GL_ACTIVE_TEXTURE);
    glActiveTexture(GL_TEXTURE0);
    glColorMask(0,1,0,1);
    glGetBooleanv(GL_COLOR_WRITEMASK,bv);
    FOUR(mask,bv);
    glColorMask(1,1,1,1);
    glEnable(GL_SCISSOR_TEST);
    ONE(scissor_enabled,glIsEnabled(GL_SCISSOR_TEST));
    glScissor(1,0,1,1);
    INTS(scissor,GL_SCISSOR_BOX);
    GLuint buffer=0;
    glGenBuffers(1,&buffer);
    glBindBuffer(GL_ARRAY_BUFFER,buffer);
    glBufferData(GL_ARRAY_BUFFER,48,NULL,GL_STATIC_DRAW);
    GLint size=-1;
    glGetBufferParameteriv(GL_ARRAY_BUFFER,GL_BUFFER_SIZE,&size);
    ONE(buffer_size,size);
    glDeleteBuffers(1,&buffer);
    INTS(buffer_deleted,GL_ARRAY_BUFFER_BINDING);

    GLuint tex=0,fb=0;
    const GLubyte src[16]={11,22,33,255, 44,55,66,255, 77,88,99,255, 0,0,0,255};
    glGenTextures(1,&tex);
    glBindTexture(GL_TEXTURE_2D,tex);
    glTexImage2D(GL_TEXTURE_2D,0,GL_RGBA,2,2,0,GL_RGBA,GL_UNSIGNED_BYTE,src);
    if(api==1) {
        glGenFramebuffersOES(1,&fb);
        glBindFramebufferOES(GL_FRAMEBUFFER_OES,fb);
        glFramebufferTexture2DOES(GL_FRAMEBUFFER_OES,GL_COLOR_ATTACHMENT0_OES,GL_TEXTURE_2D,tex,0);
    } else {
        glGenFramebuffers(1,&fb);
        glBindFramebuffer(GL_FRAMEBUFFER,fb);
        glFramebufferTexture2D(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_TEXTURE_2D,tex,0);
    }
    GLenum status=api==1 ? glCheckFramebufferStatusOES(GL_FRAMEBUFFER_OES) : glCheckFramebufferStatus(GL_FRAMEBUFFER);
    ONE(framebuffer,status);
    glClearColor(1,0,0.5f,1);
    FLOATS(clear_color,GL_COLOR_CLEAR_VALUE);
    glClearColor(1,0,1,1);
    glClear(GL_COLOR_BUFFER_BIT);
    GLubyte pixel[12];
    memset(pixel,0xa5,sizeof pixel);
    glPixelStorei(GL_PACK_ALIGNMENT,8);
    glReadPixels(0,0,1,2,GL_RGBA,GL_UNSIGNED_BYTE,pixel);
    FOUR(source,pixel);
    FOUR(padding,pixel+4);
    FOUR(row2,pixel+8);
    glReadPixels(1,0,1,1,GL_RGBA,GL_UNSIGNED_BYTE,pixel);
    FOUR(clear,pixel);
    if(api==1) glDeleteFramebuffersOES(1,&fb); else glDeleteFramebuffers(1,&fb);
    glDeleteTextures(1,&tex);
    INTS(texture_deleted,GL_TEXTURE_BINDING_2D);
    if(api==1) {
        glNormal3f(1,0,0);
        FLOATS(normal,GL_CURRENT_NORMAL);
        glMultiTexCoord4f(GL_TEXTURE0,0.5f,1,2,3);
        FLOATS(texcoord,GL_CURRENT_TEXTURE_COORDS);
        glPointParameterf(GL_POINT_SIZE_MIN,2);
        FLOATS(point_min,GL_POINT_SIZE_MIN);
        const GLfloat factors[]={1,2,3};
        glPointParameterfv(GL_POINT_DISTANCE_ATTENUATION,factors);
        FLOATS(attenuation,GL_POINT_DISTANCE_ATTENUATION);
        glLogicOp(GL_INVERT);
        INTS(logic_op,GL_LOGIC_OP_MODE);
        const GLfloat plane[]={1,-1,0,1};
        glClipPlanef(GL_CLIP_PLANE0,plane);
        GLfixed equation[4]={0};
        glGetClipPlanex(GL_CLIP_PLANE0,equation);
        FOUR(clip,equation);
        glColor4x(16384,32768,49152,65536);
        FLOATS(color_fixed,GL_CURRENT_COLOR);
        glMatrixMode(GL_MODELVIEW);
        glPushMatrix();
        INTS(stack_push,GL_MODELVIEW_STACK_DEPTH);
        glPopMatrix();
        glPopMatrix();
        ONE(underflow,0);
        INTS(stack_pop,GL_MODELVIEW_STACK_DEPTH);
    }

    glScissor(0,0,-1,1);
    ONE(bad_scissor,0);
    INTS(scissor_retained,GL_SCISSOR_BOX);
    glDisable(GL_SCISSOR_TEST);
    ONE(scissor_off,glIsEnabled(GL_SCISSOR_TEST));
    glEnable(GL_BLEND);
    ONE(blend_enabled,glIsEnabled(GL_BLEND));
    glBlendFunc(GL_SRC_ALPHA,GL_ONE_MINUS_SRC_ALPHA);
    INTS(blend_source,api==1 ? GL_BLEND_SRC : GL_BLEND_SRC_RGB);
    INTS(blend_dest,api==1 ? GL_BLEND_DST : GL_BLEND_DST_RGB);
    glDepthFunc(GL_GEQUAL);
    INTS(depth_func,GL_DEPTH_FUNC);
    glDepthMask(GL_FALSE);
    INTS(depth_write,GL_DEPTH_WRITEMASK);
    glClearDepthf(0.25f);
    FLOATS(depth_clear,GL_DEPTH_CLEAR_VALUE);
    glPolygonOffset(2.5f,-1.25f);
    FLOATS(offset_factor,GL_POLYGON_OFFSET_FACTOR);
    FLOATS(offset_units,GL_POLYGON_OFFSET_UNITS);
    glCullFace(GL_FRONT);
    INTS(cull_mode,GL_CULL_FACE_MODE);
    glFrontFace(GL_CW);
    INTS(winding,GL_FRONT_FACE);
    glFrontFace(0xffff);
    ONE(bad_winding,0);
    INTS(winding_retained,GL_FRONT_FACE);
    glActiveTexture(0xffff);
    ONE(bad_unit,0);
    INTS(unit_retained,GL_ACTIVE_TEXTURE);

    glGenBuffers(1,&buffer);
    glBindBuffer(GL_ELEMENT_ARRAY_BUFFER,buffer);
    ONE(element_bound,glIsBuffer(buffer));
    glBufferData(GL_ELEMENT_ARRAY_BUFFER,sizeof src,src,GL_DYNAMIC_DRAW);
    size=-1;
    glGetBufferParameteriv(GL_ELEMENT_ARRAY_BUFFER,GL_BUFFER_USAGE,&size);
    ONE(element_usage,size);
    glDeleteBuffers(1,&buffer);
    ONE(element_deleted,glIsBuffer(buffer));
    INTS(element_binding,GL_ELEMENT_ARRAY_BUFFER_BINDING);

    glGenTextures(1,&tex);
    glBindTexture(GL_TEXTURE_2D,tex);
    ONE(texture_bound,glIsTexture(tex));
    glTexParameteri(GL_TEXTURE_2D,GL_TEXTURE_MIN_FILTER,GL_NEAREST);
    size=-1;
    glGetTexParameteriv(GL_TEXTURE_2D,GL_TEXTURE_MIN_FILTER,&size);
    ONE(min_filter,size);
    glTexParameteri(GL_TEXTURE_2D,GL_TEXTURE_WRAP_S,GL_CLAMP_TO_EDGE);
    size=-1;
    glGetTexParameteriv(GL_TEXTURE_2D,GL_TEXTURE_WRAP_S,&size);
    ONE(wrap_s,size);
    glTexParameteri(GL_TEXTURE_2D,GL_TEXTURE_MAG_FILTER,GL_NEAREST_MIPMAP_NEAREST);
    ONE(bad_mag,0);
    size=-1;
    glGetTexParameteriv(GL_TEXTURE_2D,GL_TEXTURE_MAG_FILTER,&size);
    ONE(mag_retained,size);
    glActiveTexture(GL_TEXTURE1);
    INTS(other_binding,GL_TEXTURE_BINDING_2D);
    glActiveTexture(GL_TEXTURE0);

    glTexImage2D(GL_TEXTURE_2D,0,GL_RGBA,2,2,0,GL_RGBA,GL_UNSIGNED_BYTE,src);
    if(api==1) {
        glGenFramebuffersOES(1,&fb);
        glBindFramebufferOES(GL_FRAMEBUFFER_OES,fb);
        glFramebufferTexture2DOES(GL_FRAMEBUFFER_OES,GL_COLOR_ATTACHMENT0_OES,GL_TEXTURE_2D,tex,0);
    } else {
        glGenFramebuffers(1,&fb);
        glBindFramebuffer(GL_FRAMEBUFFER,fb);
        glFramebufferTexture2D(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_TEXTURE_2D,tex,0);
    }
    ONE(mask_framebuffer,api==1 ? glCheckFramebufferStatusOES(GL_FRAMEBUFFER_OES) : glCheckFramebufferStatus(GL_FRAMEBUFFER));
    glColorMask(1,0,1,0);
    glClearColor(1,0,1,0);
    glClear(GL_COLOR_BUFFER_BIT);
    memset(pixel,0xa5,sizeof pixel);
    glReadPixels(0,0,1,1,GL_RGBA,GL_UNSIGNED_BYTE,pixel);
    FOUR(masked_clear,pixel);
    glColorMask(1,1,1,1);
    glEnable(GL_SCISSOR_TEST);
    glScissor(0,1,2,1);
    glClearColor(0,1,0,1);
    glClear(GL_COLOR_BUFFER_BIT);
    memset(pixel,0xa5,sizeof pixel);
    glReadPixels(0,0,1,1,GL_RGBA,GL_UNSIGNED_BYTE,pixel);
    FOUR(scissor_outside,pixel);
    memset(pixel,0xa5,sizeof pixel);
    glReadPixels(0,1,1,1,GL_RGBA,GL_UNSIGNED_BYTE,pixel);
    FOUR(scissor_inside,pixel);
    if(api==1) glDeleteFramebuffersOES(1,&fb); else glDeleteFramebuffers(1,&fb);
    glDeleteTextures(1,&tex);
    ONE(is_texture_after_delete,glIsTexture(tex));

    if(api==1) {
        glMatrixMode(GL_PROJECTION);
        glLoadIdentity();
        glTranslatef(2,-1,3);
        glScalef(2,4,8);
        GLfixed projection[16]={0};
        glGetFixedv(GL_PROJECTION_MATRIX,projection);
        FOUR(projection_x,projection);
        memset(projection,0,sizeof projection);
        glGetFixedv(GL_PROJECTION_MATRIX,projection);
        FOUR(projection_origin,projection+12);
        glClientActiveTexture(GL_TEXTURE1);
        INTS(client_active,GL_CLIENT_ACTIVE_TEXTURE);
        glEnableClientState(GL_TEXTURE_COORD_ARRAY);
        ONE(client_array_on,glIsEnabled(GL_TEXTURE_COORD_ARRAY));
        glClientActiveTexture(GL_TEXTURE0);
        ONE(client_array_other,glIsEnabled(GL_TEXTURE_COORD_ARRAY));
        glClientActiveTexture(GL_TEXTURE1);
        glDisableClientState(GL_TEXTURE_COORD_ARRAY);
        ONE(client_array_off,glIsEnabled(GL_TEXTURE_COORD_ARRAY));
        glAlphaFunc(GL_GREATER,0.5f);
        INTS(alpha_test_func,GL_ALPHA_TEST_FUNC);
    } else {
        glBlendFuncSeparate(GL_ONE,GL_ZERO,GL_DST_ALPHA,GL_ONE_MINUS_DST_ALPHA);
        INTS(blend_src_alpha,GL_BLEND_SRC_ALPHA);
        INTS(blend_dst_alpha,GL_BLEND_DST_ALPHA);
        glBlendEquationSeparate(GL_FUNC_SUBTRACT,GL_FUNC_REVERSE_SUBTRACT);
        INTS(equation_rgb,GL_BLEND_EQUATION_RGB);
        INTS(equation_alpha,GL_BLEND_EQUATION_ALPHA);
        glVertexAttrib4f(2,1,-1,0.5f,2);
        memset(fv,0,sizeof fv);
        glGetVertexAttribfv(2,GL_CURRENT_VERTEX_ATTRIB,fv);
        for(int i=0;i<4;i++) iv[i]=(int32_t)(fv[i]*65536);
        FOUR(attrib_value,iv);
    }

    // Compare pointer identity locally. A guest address is never a trace value.
    GLfloat vertices[16]={0};
#define PTR_CASE(tag,key,expected) do { \
    struct { uintptr_t left; void *ptr; uintptr_t right; } out={0x1234,vertices,0x5678}; \
    if(api==1) glGetPointerv(key,&out.ptr); \
    else glGetVertexAttribPointerv(3,key,&out.ptr); \
    gles_result(api,#tag,out.ptr==(void *)(expected),out.left==0x1234,out.right==0x5678,0); \
} while(0)
#define ATTR_CASE(tag,key,expected) do { \
    GLint out[3]={123,-1,456}; \
    glGetVertexAttribiv(3,key,out+1); \
    gles_result(api,#tag,(GLuint)out[1]==(GLuint)(expected),out[0]==123,out[2]==456,0); \
} while(0)
    glGenBuffers(1,&buffer);
    glBindBuffer(GL_ARRAY_BUFFER,buffer);
    glBufferData(GL_ARRAY_BUFFER,sizeof vertices,vertices,GL_STATIC_DRAW);
    ONE(array_storage,glIsBuffer(buffer));
    if(api==1) {
        glVertexPointer(2,GL_SHORT,8,(void *)4);
        PTR_CASE(vertex_offset,GL_VERTEX_ARRAY_POINTER,4);
        glClientActiveTexture(GL_TEXTURE1);
        glTexCoordPointer(2,GL_FLOAT,16,(void *)8);
        PTR_CASE(texcoord_offset,GL_TEXTURE_COORD_ARRAY_POINTER,8);
        glClientActiveTexture(GL_TEXTURE0);
        glTexCoordPointer(2,GL_FLOAT,16,(void *)16);
        PTR_CASE(texcoord_offset_zero_unit,GL_TEXTURE_COORD_ARRAY_POINTER,16);
        glClientActiveTexture(0xffff);
        ONE(bad_client_unit,0);
        INTS(client_unit_retained,GL_CLIENT_ACTIVE_TEXTURE);
        PTR_CASE(texcoord_retained,GL_TEXTURE_COORD_ARRAY_POINTER,16);
        glClientActiveTexture(GL_TEXTURE1);
        PTR_CASE(texcoord_restored,GL_TEXTURE_COORD_ARRAY_POINTER,8);
        glBindBuffer(GL_ARRAY_BUFFER,0);
        PTR_CASE(vertex_unbound,GL_VERTEX_ARRAY_POINTER,4);
        glVertexPointer(3,GL_FLOAT,16,vertices+1);
        PTR_CASE(vertex_client,GL_VERTEX_ARRAY_POINTER,vertices+1);
        glVertexPointer(1,GL_FLOAT,16,vertices+2);
        ONE(bad_vertex_size,0);
        PTR_CASE(vertex_retained,GL_VERTEX_ARRAY_POINTER,vertices+1);
        glNormalPointer(GL_FLOAT,16,vertices+3);
        PTR_CASE(normal_client,GL_NORMAL_ARRAY_POINTER,vertices+3);
        glColorPointer(4,GL_FLOAT,16,vertices+4);
        PTR_CASE(color_client,GL_COLOR_ARRAY_POINTER,vertices+4);
        PTR_CASE(bad_pointer_key,0xffff,vertices);
        glColor4x(65536,0,32768,16384);
        GLfixed color[6]={123,0,0,0,0,456};
        glGetFixedv(GL_CURRENT_COLOR,color+1);
        FOUR(color_roundtrip,color+1);
        ONE(color_guards,color[0]==123 && color[5]==456);
    } else {
        glVertexAttribPointer(3,2,GL_SHORT,GL_TRUE,8,(void *)4);
        PTR_CASE(attrib_offset,GL_VERTEX_ATTRIB_ARRAY_POINTER,4);
        glBindBuffer(GL_ARRAY_BUFFER,0);
        PTR_CASE(attrib_unbound,GL_VERTEX_ATTRIB_ARRAY_POINTER,4);
        ATTR_CASE(attrib_vbo,GL_VERTEX_ATTRIB_ARRAY_BUFFER_BINDING,buffer);
        glVertexAttribPointer(3,3,GL_FLOAT,GL_FALSE,16,vertices+1);
        PTR_CASE(attrib_client,GL_VERTEX_ATTRIB_ARRAY_POINTER,vertices+1);
        ATTR_CASE(attrib_client_binding,GL_VERTEX_ATTRIB_ARRAY_BUFFER_BINDING,0);
        ATTR_CASE(attrib_client_size,GL_VERTEX_ATTRIB_ARRAY_SIZE,3);
        ATTR_CASE(attrib_client_type,GL_VERTEX_ATTRIB_ARRAY_TYPE,GL_FLOAT);
        ATTR_CASE(attrib_client_stride,GL_VERTEX_ATTRIB_ARRAY_STRIDE,16);
        ATTR_CASE(attrib_client_normalized,GL_VERTEX_ATTRIB_ARRAY_NORMALIZED,GL_FALSE);
        glVertexAttribPointer(3,5,GL_FLOAT,GL_FALSE,16,vertices+2);
        ONE(bad_attrib_size,0);
        PTR_CASE(attrib_retained,GL_VERTEX_ATTRIB_ARRAY_POINTER,vertices+1);
        PTR_CASE(bad_pointer_key,0xffff,vertices);
        glBindBuffer(GL_ARRAY_BUFFER,buffer);
        glVertexAttribPointer(3,2,GL_SHORT,GL_TRUE,8,(void *)12);
        PTR_CASE(attrib_rebound,GL_VERTEX_ATTRIB_ARRAY_POINTER,12);
        ATTR_CASE(attrib_rebound_binding,GL_VERTEX_ATTRIB_ARRAY_BUFFER_BINDING,buffer);
        glBindBuffer(GL_ARRAY_BUFFER,0);

        GLuint shader=glCreateShader(GL_VERTEX_SHADER);
        const GLchar *parts[]={"void main(){!", "gl_Position=vec4(1.0);}"};
        const GLint lengths[]={12,-1};
        glShaderSource(shader,2,parts,lengths);
        ONE(shader_created,glIsShader(shader));
        GLchar code[10];
        memset(code,0x5a,sizeof code);
        GLsizei written[3]={123,-1,456};
        glGetShaderSource(shader,8,written+1,code+1);
        gles_result(api,"shader_prefix",written[1],!memcmp(code+1,"void ma",8),
                    code[0]==0x5a && code[9]==0x5a,written[0]==123 && written[2]==456);
        glCompileShader(shader);
        GLint compiled[3]={123,-1,456};
        glGetShaderiv(shader,GL_COMPILE_STATUS,compiled+1);
        ONE(shader_compiled,compiled[1]==GL_TRUE && compiled[0]==123 && compiled[2]==456);
        glDeleteShader(shader);
        ONE(shader_deleted,glIsShader(shader));
    }
    glDeleteBuffers(1,&buffer);
    ONE(array_released,glIsBuffer(buffer));

    if(api==2) {
        glDisable(GL_BLEND);
        glDisable(GL_SCISSOR_TEST);
        glDisable(GL_CULL_FACE);
        glColorMask(1,1,1,1);
        glPixelStorei(GL_PACK_ALIGNMENT,4);
        glViewport(0,0,4,4);
        glClearColor(0,0,0,1);
        glGenTextures(1,&tex);
        glBindTexture(GL_TEXTURE_2D,tex);
        glTexParameteri(GL_TEXTURE_2D,GL_TEXTURE_MIN_FILTER,GL_NEAREST);
        glTexImage2D(GL_TEXTURE_2D,0,GL_RGBA,4,4,0,GL_RGBA,GL_UNSIGNED_BYTE,NULL);
        glGenFramebuffers(1,&fb);
        glBindFramebuffer(GL_FRAMEBUFFER,fb);
        glFramebufferTexture2D(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_TEXTURE_2D,tex,0);
        GLint ready[4]={0,0,0,glCheckFramebufferStatus(GL_FRAMEBUFFER)==GL_FRAMEBUFFER_COMPLETE};
        GLuint program=glCreateProgram();
        const GLchar *sources[]={
            "attribute vec2 xy;void main(){gl_Position=vec4(xy,0.,1.);}",
            "precision mediump float;void main(){gl_FragColor=vec4(1.,0.,1.,1.);}"
        };
        for(int i=0;i<2;i++) {
            GLuint part=glCreateShader(i==0 ? GL_VERTEX_SHADER : GL_FRAGMENT_SHADER);
            glShaderSource(part,1,sources+i,NULL);
            glCompileShader(part);
            glGetShaderiv(part,GL_COMPILE_STATUS,ready+i);
            glAttachShader(program,part);
            glDeleteShader(part);
        }
        glBindAttribLocation(program,3,"xy");
        glLinkProgram(program);
        glGetProgramiv(program,GL_LINK_STATUS,ready+2);
        FOUR(draw_ready,ready);
        NSCAssert(ready[0] && ready[1] && ready[2] && ready[3],@"GLES draw setup failed");
        glUseProgram(program);

        // Only vertices 1,2,3 cover the center. Either off-by-one is degenerate.
        const GLfloat points[][3]={{99,-1,-1},{99,-1,-1},{99,3,-1},{99,-1,3},{99,-1,3}};
        const GLushort indices[]={0,1,2,3,0};
        GLuint ebo=0;
        glGenBuffers(1,&buffer);
        glBindBuffer(GL_ARRAY_BUFFER,buffer);
        glBufferData(GL_ARRAY_BUFFER,sizeof points,points,GL_STATIC_DRAW);
        glVertexAttribPointer(3,2,GL_FLOAT,GL_FALSE,12,(void *)16);
        glBindBuffer(GL_ARRAY_BUFFER,0);
        glVertexAttribPointer(3,2,GL_FLOAT,GL_FALSE,12,&points[0][1]);
        glEnableVertexAttribArray(3);
        glBindBuffer(GL_ARRAY_BUFFER,buffer);
        glBindBuffer(GL_ELEMENT_ARRAY_BUFFER,0);
#define DRAW_PIXEL(tag) do { \
    memset(pixel,0xa5,sizeof pixel); \
    glReadPixels(2,2,1,1,GL_RGBA,GL_UNSIGNED_BYTE,pixel+4); \
    FOUR(tag,pixel+4); \
    NSCAssert(pixel[3]==0xa5 && pixel[8]==0xa5,@"GLES readback bounds"); \
} while(0)
        glClear(GL_COLOR_BUFFER_BIT);
        DRAW_PIXEL(draw_clear);
        glEnable(0xffff);
        glDrawArrays(GL_TRIANGLES,1,3);
        ONE(draw_pending_error,glGetError());
        DRAW_PIXEL(draw_client_first);
        PTR_CASE(draw_client_pointer,GL_VERTEX_ATTRIB_ARRAY_POINTER,&points[0][1]);
        ATTR_CASE(draw_client_binding,GL_VERTEX_ATTRIB_ARRAY_BUFFER_BINDING,0);

        glClear(GL_COLOR_BUFFER_BIT);
        glDrawElements(GL_TRIANGLES,3,GL_UNSIGNED_SHORT,indices+1);
        DRAW_PIXEL(draw_client_indices);
        PTR_CASE(draw_index_pointer,GL_VERTEX_ATTRIB_ARRAY_POINTER,&points[0][1]);

        glGenBuffers(1,&ebo);
        glBindBuffer(GL_ELEMENT_ARRAY_BUFFER,ebo);
        glBufferData(GL_ELEMENT_ARRAY_BUFFER,sizeof indices,indices,GL_STATIC_DRAW);
        glClear(GL_COLOR_BUFFER_BIT);
        glDrawElements(GL_TRIANGLES,3,GL_UNSIGNED_SHORT,(void *)2);
        DRAW_PIXEL(draw_ebo);
        PTR_CASE(draw_ebo_pointer,GL_VERTEX_ATTRIB_ARRAY_POINTER,&points[0][1]);
        iv[0]=iv[1]=0;
        glGetIntegerv(GL_ARRAY_BUFFER_BINDING,iv);
        glGetIntegerv(GL_ELEMENT_ARRAY_BUFFER_BINDING,iv+1);
        gles_result(api,"draw_bindings",(GLuint)iv[0]==buffer,(GLuint)iv[1]==ebo,0,0);

        glBindBuffer(GL_ARRAY_BUFFER,buffer);
        glVertexAttribPointer(3,2,GL_FLOAT,GL_FALSE,12,(void *)16);
        glBindBuffer(GL_ARRAY_BUFFER,0);
        glClear(GL_COLOR_BUFFER_BIT);
        glDrawArrays(GL_TRIANGLES,0,3);
        DRAW_PIXEL(draw_vbo);
        PTR_CASE(draw_vbo_pointer,GL_VERTEX_ATTRIB_ARRAY_POINTER,16);
        ATTR_CASE(draw_vbo_binding,GL_VERTEX_ATTRIB_ARRAY_BUFFER_BINDING,buffer);
#undef DRAW_PIXEL
        glDisableVertexAttribArray(3);
        glBindBuffer(GL_ELEMENT_ARRAY_BUFFER,0);
        glDeleteBuffers(1,&ebo);
        glDeleteBuffers(1,&buffer);
        glUseProgram(0);
        glDeleteProgram(program);
        glBindFramebuffer(GL_FRAMEBUFFER,0);
        glDeleteFramebuffers(1,&fb);
        glDeleteTextures(1,&tex);
        ONE(draw_cleanup,glGetError());
    }
#undef PTR_CASE
#undef ATTR_CASE
#undef ONE
#undef FOUR
#undef INTS
#undef FLOATS
}
static void probe_gles(void) {
    EAGLContext *saved=[EAGLContext currentContext];
    probe_gles_api(1);
    probe_gles_api(2);
    [EAGLContext setCurrentContext:saved];
}
#pragma clang diagnostic pop
