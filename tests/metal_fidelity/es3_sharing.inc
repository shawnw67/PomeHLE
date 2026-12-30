// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// One sharegroup, two simultaneous bindings. CPU signals publish only handles.
// The consumer waits for GPU completion before accessing the shared objects.
typedef struct {
    GLuint buf, sampler, program;
    GLint loc;
    GLsync publish, reply, retire;
    GLuint rows[16][5];
} SharedExchange;

static void sharing_row(GLuint *row, GLuint a, GLuint b, GLuint c, GLuint d) {
    row[0]=a; row[1]=b; row[2]=c; row[3]=d; row[4]=glGetError();
}

static GLuint sharing_integer(GLenum key) {
    GLint n=0;
    glGetIntegerv(key,&n);
    return (GLuint)n;
}

static GLsync sharing_fence(void) {
    GLsync f=glFenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE,0);
    glFlush();
    return f;
}

static BOOL sharing_wait(GLsync f, GLuint *row) {
    if (!f) {
        fprintf(stderr,"GPU sharing: missing fence, error=%#x\n",glGetError());
        return NO;
    }
    GLuint valid=glIsSync(f);
    GLenum result=glClientWaitSync(f,0,5000000000ULL);
    BOOL ok=result==GL_ALREADY_SIGNALED || result==GL_CONDITION_SATISFIED;
    glDeleteSync(f);
    sharing_row(row,valid,ok,result==GL_TIMEOUT_EXPIRED,result==GL_WAIT_FAILED);
    if (!ok) fprintf(stderr,"GPU sharing: wait=%#x error=%#x\n",result,row[4]);
    return ok;
}

static BOOL sharing_bytes(GLuint *row) {
    GLuint v[4];
    const void *p=glMapBufferRange(GL_ARRAY_BUFFER,0,sizeof v,GL_MAP_READ_BIT);
    if (!p) return NO;
    memcpy(v,p,sizeof v);
    if (!glUnmapBuffer(GL_ARRAY_BUFFER)) return NO;
    sharing_row(row,v[0],v[1],v[2],v[3]);
    return YES;
}

static void sharing_params(const SharedExchange *s, GLuint *row) {
    GLint filter=0, size=0;
    GLuint value=0;
    glGetSamplerParameteriv(s->sampler,GL_TEXTURE_MIN_FILTER,&filter);
    glGetBufferParameteriv(GL_ARRAY_BUFFER,GL_BUFFER_SIZE,&size);
    glGetUniformuiv(s->program,s->loc,&value);
    sharing_row(row,value,filter,size,sharing_integer(GL_SAMPLER_BINDING)==s->sampler);
}

static void sharing_bind(const SharedExchange *s) {
    glBindBuffer(GL_ARRAY_BUFFER,s->buf);
    glBindSampler(0,s->sampler);
    glUseProgram(s->program);
}

static BOOL sharing_consume(SharedExchange *s, EAGLContext *ctx,
                            dispatch_semaphore_t reply, dispatch_semaphore_t retire) {
    if (![EAGLContext setCurrentContext:ctx]) return NO;
    GLuint (*r)[5]=s->rows;
    sharing_row(r[1],sharing_integer(GL_ARRAY_BUFFER_BINDING),
                sharing_integer(GL_SAMPLER_BINDING),sharing_integer(GL_CURRENT_PROGRAM),
                EAGLContext.currentContext==ctx);
    if (!sharing_wait(s->publish,r[2])) return NO;
    sharing_row(r[3],glIsBuffer(s->buf),glIsSampler(s->sampler),glIsProgram(s->program),
                glGetUniformLocation(s->program,"token")==s->loc);
    sharing_bind(s);
    if (!sharing_bytes(r[4])) return NO;
    sharing_params(s,r[5]);
    const GLuint update[]={0x12345678,0x98765432};
    glBufferSubData(GL_ARRAY_BUFFER,4,sizeof update,update);
    glSamplerParameteri(s->sampler,GL_TEXTURE_MIN_FILTER,GL_LINEAR);
    glUniform1ui(s->loc,0xa1b2c3d4);
    sharing_params(s,r[6]);
    // A failed UseProgram must leave the current shared binding intact.
    GLuint invalid=glCreateProgram();
    glUseProgram(invalid);
    GLenum err=glGetError();
    GLuint current=sharing_integer(GL_CURRENT_PROGRAM);
    glDeleteProgram(invalid);
    if (err!=GL_INVALID_OPERATION || current!=s->program) {
        fprintf(stderr,"GPU sharing: invalid bind error=%#x kept=%d\n",err,current==s->program);
        return NO;
    }
    s->reply=sharing_fence();
    dispatch_semaphore_signal(reply);
    if (dispatch_semaphore_wait(retire,dispatch_time(DISPATCH_TIME_NOW,12*NSEC_PER_SEC))) return NO;
    if (!sharing_wait(s->retire,r[11])) return NO;
    // The creator deleted the names. Do not rebind them in the consumer.
    sharing_row(r[12],sharing_integer(GL_ARRAY_BUFFER_BINDING)==s->buf,
                sharing_integer(GL_SAMPLER_BINDING)==s->sampler,
                sharing_integer(GL_CURRENT_PROGRAM)==s->program,glIsProgram(s->program));
    if (!sharing_bytes(r[13])) return NO;
    GLint size=0, pending=0;
    GLuint value=0;
    glGetProgramiv(s->program,GL_DELETE_STATUS,&pending);
    glGetUniformuiv(s->program,s->loc,&value);
    glGetBufferParameteriv(GL_ARRAY_BUFFER,GL_BUFFER_SIZE,&size);
    sharing_row(r[14],pending,value,size,glIsBuffer(s->buf));
    glUseProgram(0);
    glBindSampler(0,0);
    glBindBuffer(GL_ARRAY_BUFFER,0);
    sharing_row(r[15],sharing_integer(GL_ARRAY_BUFFER_BINDING),
                sharing_integer(GL_SAMPLER_BINDING),sharing_integer(GL_CURRENT_PROGRAM),
                glIsProgram(s->program));
    return YES;
}

static void probe_es3_sharing(void) {
    EAGLContext *saved=EAGLContext.currentContext;
    EAGLContext *a=[[EAGLContext alloc] initWithAPI:3];
    EAGLContext *b=[[EAGLContext alloc] initWithAPI:3 sharegroup:a.sharegroup];
    EAGLContext *separate=[[EAGLContext alloc] initWithAPI:3];
    if (!a || !b || !separate || ![EAGLContext setCurrentContext:a]) return;
    SharedExchange state={0}, *s=&state;
    GLuint (*r)[5]=s->rows;
    const GLuint initial[]={0x03020100,0x07060504,0x0b0a0908,0x0f0e0d0c};
    glGenBuffers(1,&s->buf);
    glBindBuffer(GL_ARRAY_BUFFER,s->buf);
    glBufferData(GL_ARRAY_BUFFER,sizeof initial,initial,GL_DYNAMIC_DRAW);
    glGenSamplers(1,&s->sampler);
    glBindSampler(0,s->sampler);
    glSamplerParameteri(s->sampler,GL_TEXTURE_MIN_FILTER,GL_NEAREST);
    const GLchar *src[]={
        "#version 300 es\nuniform highp uint token;void main(){gl_Position=vec4(float(token),0.,0.,1.);}",
        "#version 300 es\nprecision highp float;out vec4 c;void main(){c=vec4(1.);}"
    };
    s->program=glCreateProgram();
    for (int i=0;i<2;i++) {
        GLuint shader=glCreateShader(i?GL_FRAGMENT_SHADER:GL_VERTEX_SHADER);
        glShaderSource(shader,1,src+i,NULL);
        glCompileShader(shader);
        glAttachShader(s->program,shader);
        glDeleteShader(shader);
    }
    GLint linked=0;
    glLinkProgram(s->program);
    glGetProgramiv(s->program,GL_LINK_STATUS,&linked);
    glUseProgram(s->program);
    s->loc=glGetUniformLocation(s->program,"token");
    glUniform1ui(s->loc,0x87654321);
    glUseProgram(0);
    sharing_row(r[0],glIsBuffer(s->buf),glIsSampler(s->sampler),linked,s->loc>=0);
    s->publish=sharing_fence();
    dispatch_semaphore_t reply=dispatch_semaphore_create(0),retire=dispatch_semaphore_create(0);
    dispatch_group_t group=dispatch_group_create();
    __block BOOL worker=NO;
    dispatch_group_async(group,dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0),^{
        @autoreleasepool {
            worker=sharing_consume(s,b,reply,retire);
            // Unblock the producer even if the worker could not bind or read.
            if (!s->reply) dispatch_semaphore_signal(reply);
            [EAGLContext setCurrentContext:nil];
        }
    });
    BOOL ok=!dispatch_semaphore_wait(reply,dispatch_time(DISPATCH_TIME_NOW,12*NSEC_PER_SEC))
        && sharing_wait(s->reply,r[7]);
    if (ok) {
        sharing_bind(s);
        ok=sharing_bytes(r[8]);
        sharing_params(s,r[9]);
        glUseProgram(0);
        glDeleteBuffers(1,&s->buf);
        glDeleteSamplers(1,&s->sampler);
        glDeleteProgram(s->program);
        GLint pending=0;
        glGetProgramiv(s->program,GL_DELETE_STATUS,&pending);
        sharing_row(r[10],sharing_integer(GL_ARRAY_BUFFER_BINDING),
                    sharing_integer(GL_SAMPLER_BINDING),pending,glIsProgram(s->program));
        if (![EAGLContext setCurrentContext:separate] || glIsProgram(s->program) ||
            glGetError()!=GL_NO_ERROR || ![EAGLContext setCurrentContext:a]) {
            fprintf(stderr,"GPU sharing: failed namespace isolation\n");
            ok=NO;
        } else {
            s->retire=sharing_fence();
        }
    }
    dispatch_semaphore_signal(retire);
    if (dispatch_group_wait(group,dispatch_time(DISPATCH_TIME_NOW,12*NSEC_PER_SEC))) {
        // The worker may still reference the stack-allocated exchange.
        fprintf(stderr,"GPU sharing: worker did not finish\n");
        abort();
    }
    if (worker && ok && (glIsProgram(s->program) || glGetError()!=GL_NO_ERROR)) {
        fprintf(stderr,"GPU sharing: program still live after last unbind\n");
        ok=NO;
    }
    [EAGLContext setCurrentContext:saved];
    if (!(worker && ok)) {
        fprintf(stderr,"GPU sharing: exchange incomplete (worker=%d producer=%d)\n",worker,ok);
        return;
    }
    const char *names[]={"created","local","publish","visible","initial","params","update",
                         "reply","roundtrip","changed","delete","retire","held","contents",
                         "pending","released"};
    for (unsigned i=0;i<16;i++)
        printf("TRACE_IOS family=gles case=es3_sharing_%s value=%u,%u,%u,%u,%u\n",
               names[i],r[i][0],r[i][1],r[i][2],r[i][3],r[i][4]);
}
