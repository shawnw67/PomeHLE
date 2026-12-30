// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The ES3 headers and the legacy ES1/2 headers must live in separate units.
#import <Foundation/Foundation.h>
#import <OpenGLES/EAGL.h>
#import <OpenGLES/ES3/gl.h>
#import <OpenGLES/ES3/glext.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
static void gles3_result(const char *name, uint32_t a, uint32_t b, uint32_t c, uint32_t d) {
    printf("TRACE_IOS family=gles case=es3_%s value=%u,%u,%u,%u,%u\n",
           name, a, b, c, d, glGetError());
}

#include "es3_draw.inc"
#include "es3_transfer.inc"
#include "es3_layers.inc"
#include "es3_feedback.inc"
#include "es3_threads.inc"
#include "es3_sharing.inc"
#include "es3_uniforms.inc"
#include "es3_msaa.inc"
#include "es3_queries.inc"
#include "es3_values.inc"
#include "es3_compressed.inc"

static void probe_context(void) {
    EAGLContext *saved = [EAGLContext currentContext];
    EAGLContext *a = [[EAGLContext alloc] initWithAPI:kEAGLRenderingAPIOpenGLES3];
    EAGLContext *b = [[EAGLContext alloc] initWithAPI:kEAGLRenderingAPIOpenGLES2];
    if (!a || !b || ![EAGLContext setCurrentContext:a]) return;
    gles3_result("context_apis", a.API, b.API, [EAGLContext currentContext] == a,
                 [EAGLContext currentContext].API);
    EAGLSharegroup *group = a.sharegroup;
    gles3_result("context_groups", group != nil, b.sharegroup != nil,
                 group == a.sharegroup, group != b.sharegroup);
    EAGLContext *c = [[EAGLContext alloc] initWithAPI:kEAGLRenderingAPIOpenGLES3
                                         sharegroup:group];
    gles3_result("context_shared", c != nil, c.API, c.sharegroup != nil && c.sharegroup == group,
                 b.API);
    // Check version components only. Driver and build strings are device-specific.
    GLint major = -1, minor = -1;
    glGetIntegerv(GL_MAJOR_VERSION, &major);
    glGetIntegerv(GL_MINOR_VERSION, &minor);
    const char *version = (const char *)glGetString(GL_VERSION);
    const char *sl = (const char *)glGetString(GL_SHADING_LANGUAGE_VERSION);
    gles3_result("context_version", major, minor,
                 version && strstr(version, "OpenGL ES 3.0") != NULL,
                 sl && strstr(sl, "GLSL ES 3.00") != NULL);
    GLint64 minor64 = -1;
    GLfloat minorF = -1;
    GLboolean minorB = 255;
    glGetInteger64v(GL_MINOR_VERSION, &minor64);
    glGetFloatv(GL_MINOR_VERSION, &minorF);
    glGetBooleanv(GL_MINOR_VERSION, &minorB);
    gles3_result("context_typed", (uint32_t)minor64, (uint32_t)minorF, minorB,
                 version == (const char *)glGetString(GL_VERSION));
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    __block BOOL empty = NO, bound = NO, cleared = NO;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        @autoreleasepool {
            empty = [EAGLContext currentContext] == nil;
            bound = [EAGLContext setCurrentContext:c] && [EAGLContext currentContext] == c;
            cleared = [EAGLContext setCurrentContext:nil] && [EAGLContext currentContext] == nil;
        }
        dispatch_semaphore_signal(done);
    });
    if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC))) return;
    gles3_result("context_thread", empty, bound, cleared, [EAGLContext currentContext] == a);
    BOOL set = [EAGLContext setCurrentContext:b];
    gles3_result("context_switch", set, [EAGLContext currentContext] == b,
                 [EAGLContext currentContext].API, a.API);
    version = (const char *)glGetString(GL_VERSION);
    sl = (const char *)glGetString(GL_SHADING_LANGUAGE_VERSION);
    major = 77;
    glGetIntegerv(GL_MAJOR_VERSION, &major);
    gles3_result("context_legacy", major, version && strstr(version, "OpenGL ES 2.0") != NULL,
                 sl && strstr(sl, "GLSL ES 1.00") != NULL, b.API);
    BOOL reset = [EAGLContext setCurrentContext:nil] && ![EAGLContext currentContext];
    set = [EAGLContext setCurrentContext:a];
    gles3_result("context_restore", reset, set, [EAGLContext currentContext] == a, b.API);
    [EAGLContext setCurrentContext:saved];
}

static void probe_scope(void) {
    EAGLContext *saved = EAGLContext.currentContext;
    EAGLContext *a = [[EAGLContext alloc] initWithAPI:3];
    EAGLContext *shared = [[EAGLContext alloc] initWithAPI:3 sharegroup:a.sharegroup];
    EAGLContext *other = [[EAGLContext alloc] initWithAPI:3];
    if (!a || !shared || !other || ![EAGLContext setCurrentContext:a]) return;
    GLuint tex, buf, sampler, vao, tf, q;
    glGenTextures(1,&tex); glBindTexture(GL_TEXTURE_2D,tex);
    glGenBuffers(1,&buf); glBindBuffer(GL_UNIFORM_BUFFER,buf);
    glBufferData(GL_UNIFORM_BUFFER,256,NULL,GL_STATIC_DRAW);
    glBindBufferBase(GL_UNIFORM_BUFFER,1,buf);
    glGenSamplers(1,&sampler); glBindSampler(0,sampler);
    glGenVertexArrays(1,&vao); glBindVertexArray(vao);
    glGenTransformFeedbacks(1,&tf); glBindTransformFeedback(GL_TRANSFORM_FEEDBACK,tf);
    glGenQueries(1,&q); glBeginQuery(GL_ANY_SAMPLES_PASSED,q); glEndQuery(GL_ANY_SAMPLES_PASSED);
    glPixelStorei(GL_UNPACK_ALIGNMENT,1);
    GLsync fence = glFenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE,0);
    glFinish();
    if (glGetError() != GL_NO_ERROR) return;
    unsigned i=0;
    for (EAGLContext *ctx in @[a,shared,other,a]) {
        if (![EAGLContext setCurrentContext:ctx]) return;
        char tag[48];
        snprintf(tag,sizeof tag,"scope_objects_%u",i);
        gles3_result(tag,glIsTexture(tex),glIsBuffer(buf),glIsSampler(sampler),glIsSync(fence));
        snprintf(tag,sizeof tag,"scope_containers_%u",i);
        gles3_result(tag,glIsVertexArray(vao),glIsTransformFeedback(tf),glIsQuery(q),0);
        GLint align=-1, bound=-1, base=-1; GLint64 size=-1;
        glGetIntegerv(GL_UNPACK_ALIGNMENT,&align);
        glGetIntegerv(GL_TEXTURE_BINDING_2D,&bound);
        glGetIntegeri_v(GL_UNIFORM_BUFFER_BINDING,1,&base);
        glGetInteger64i_v(GL_UNIFORM_BUFFER_SIZE,1,&size);
        snprintf(tag,sizeof tag,"scope_state_%u",i++);
        gles3_result(tag,align,(GLuint)bound==tex,(GLuint)base==buf,(uint32_t)size);
    }
    glDeleteSync(fence); glDeleteQueries(1,&q); glDeleteTransformFeedbacks(1,&tf);
    glDeleteVertexArrays(1,&vao); glDeleteSamplers(1,&sampler);
    glDeleteBuffers(1,&buf); glDeleteTextures(1,&tex);
    [EAGLContext setCurrentContext:saved];
}

void probe_es3(void) {
    probe_scope();
    probe_context();
    probe_es3_draw();
    probe_es3_transfer();
    probe_es3_layers();
    probe_es3_feedback();
    probe_es3_threads();
    probe_es3_sharing();
    probe_es3_uniforms();
    probe_es3_msaa();
    probe_es3_queries();
    probe_es3_values();
    probe_es3_compressed();
}
#pragma clang diagnostic pop
