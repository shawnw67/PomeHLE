// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Two simultaneous producers. Only read peer data after publication and
// never bind a context on the next thread until the old owner releases it.
typedef struct {
    GLuint texture, fb, program;
    GLint color;
    GLsync fence;
    GLuint rows[10][5];
} RenderLane;

static BOOL meet(dispatch_semaphore_t signal, dispatch_semaphore_t wait) {
    dispatch_semaphore_signal(signal);
    return dispatch_semaphore_wait(wait, dispatch_time(DISPATCH_TIME_NOW, 8*NSEC_PER_SEC)) == 0;
}

static void lane_pixel(GLuint *row) {
    GLubyte px[4] = {0};
    glReadPixels(1,1,1,1,GL_RGBA,GL_UNSIGNED_BYTE,px);
    for (int j=0;j<4;j++) row[j]=px[j];
    row[4]=glGetError();
}

static BOOL render_lane(unsigned i, RenderLane *lanes, EAGLContext *a, EAGLContext *b,
                        dispatch_semaphore_t signal, dispatch_semaphore_t wait) {
    RenderLane *me=lanes+i, *peer=lanes+(1-i);
    GLuint (*r)[5]=me->rows;
    r[0][0]=[EAGLContext currentContext]==nil;
    if (!(r[0][1]=[EAGLContext setCurrentContext:a])) return NO;
    r[0][2]=[EAGLContext currentContext]==a;
    glGenTextures(1,&me->texture);
    glBindTexture(GL_TEXTURE_2D,me->texture);
    glTexStorage2D(GL_TEXTURE_2D,1,GL_RGBA8,4,4);
    glGenFramebuffers(1,&me->fb);
    glBindFramebuffer(GL_FRAMEBUFFER,me->fb);
    glFramebufferTexture2D(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_TEXTURE_2D,me->texture,0);
    r[0][3]=glCheckFramebufferStatus(GL_FRAMEBUFFER)==GL_FRAMEBUFFER_COMPLETE;
    const char *src[] = {
        "#version 300 es\nvoid main(){int i=gl_VertexID;gl_Position=vec4(2.0*vec2((i<<1)&2,i&2)-1.0,0.0,1.0);}",
        "#version 300 es\nprecision highp float;uniform vec4 color;out vec4 c;void main(){c=color;}"
    };
    me->program=glCreateProgram();
    for (int k=0;k<2;k++) {
        GLuint sh=glCreateShader(k?GL_FRAGMENT_SHADER:GL_VERTEX_SHADER);
        glShaderSource(sh,1,src+k,NULL); glCompileShader(sh);
        glAttachShader(me->program,sh); glDeleteShader(sh);
    }
    glLinkProgram(me->program);
    GLint linked=0;
    glGetProgramiv(me->program,GL_LINK_STATUS,&linked);
    if (!linked) return NO;
    glUseProgram(me->program);
    me->color=glGetUniformLocation(me->program,"color");
    glViewport(0,0,4,4);
    glPixelStorei(GL_UNPACK_ALIGNMENT,i?8:1);
    r[0][4]=glGetError();
    if (!meet(signal,wait)) return NO;
    for (int k=0;k<16;k++) {
        const GLfloat rgba[]={i==0,i==1,(k&1)==0,1};
        glUniform4fv(me->color,1,rgba);
        glDrawArrays(GL_TRIANGLES,0,3);
    }
    me->fence=glFenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE,0);
    glFlush();
    if (!meet(signal,wait) || !me->fence || !peer->fence) return NO;
    GLint condition=0,kind=0;
    GLsizei n=0;
    r[1][0]=glIsSync(peer->fence);
    glGetSynciv(peer->fence,GL_SYNC_CONDITION,1,&n,&condition);
    glGetSynciv(peer->fence,GL_OBJECT_TYPE,1,&n,&kind);
    glWaitSync(peer->fence,0,GL_TIMEOUT_IGNORED);
    r[1][1]=condition; r[1][2]=kind; r[1][3]=n; r[1][4]=glGetError();
    lane_pixel(r[2]);
    glFramebufferTexture2D(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_TEXTURE_2D,peer->texture,0);
    lane_pixel(r[3]);
    glFramebufferTexture2D(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_TEXTURE_2D,me->texture,0);
    glFinish();
    r[4][0]=glIsTexture(peer->texture);
    r[4][1]=[EAGLContext currentContext]==a;
    r[4][4]=glGetError();
    if (!i) glPixelStorei(GL_UNPACK_ALIGNMENT,3); // Pending error follows the context.
    r[4][2]=[EAGLContext setCurrentContext:nil];
    r[4][3]=[EAGLContext currentContext]==nil;
    if (!meet(signal,wait)) return NO;
    if (!(r[5][0]=[EAGLContext setCurrentContext:b])) return NO;
    r[5][1]=[EAGLContext currentContext]==b;
    GLint fb=0,tex=0,program=0,align=0,v[4]={0};
    glGetIntegerv(GL_FRAMEBUFFER_BINDING,&fb);
    glGetIntegerv(GL_TEXTURE_BINDING_2D,&tex);
    r[5][2]=(GLuint)fb==peer->fb; r[5][3]=(GLuint)tex==peer->texture; r[5][4]=glGetError();
    glGetIntegerv(GL_CURRENT_PROGRAM,&program);
    glGetIntegerv(GL_UNPACK_ALIGNMENT,&align);
    glGetIntegerv(GL_VIEWPORT,v);
    r[6][0]=(GLuint)program==peer->program; r[6][1]=align;
    r[6][2]=v[2]; r[6][3]=v[3]; r[6][4]=glGetError();
    lane_pixel(r[7]);
    const GLfloat next[]={i==0,i==1,1,1};
    glUniform4fv(peer->color,1,next);
    glDrawArrays(GL_TRIANGLES,0,3);
    lane_pixel(r[8]);
    glDeleteSync(peer->fence);
    glDeleteFramebuffers(1,&peer->fb);
    glDeleteTextures(1,&peer->texture);
    glUseProgram(0); glDeleteProgram(peer->program);
    r[9][0]=glIsTexture(peer->texture);
    r[9][1]=glIsFramebuffer(peer->fb);
    r[9][4]=glGetError();
    r[9][2]=[EAGLContext setCurrentContext:nil];
    r[9][3]=[EAGLContext currentContext]==nil;
    return YES;
}

static void probe_es3_threads(void) {
    EAGLContext *saved=EAGLContext.currentContext;
    [EAGLContext setCurrentContext:nil];
    EAGLContext *a=[[EAGLContext alloc] initWithAPI:3];
    EAGLContext *b=[[EAGLContext alloc] initWithAPI:3 sharegroup:a.sharegroup];
    if (!a || !b) return;
    RenderLane state[2]={0};
    RenderLane *lanes=state;
    dispatch_semaphore_t left=dispatch_semaphore_create(0),right=dispatch_semaphore_create(0);
    dispatch_group_t group=dispatch_group_create();
    __block BOOL worker=NO;
    dispatch_group_async(group,dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0),^{
        @autoreleasepool { worker=render_lane(1,lanes,b,a,right,left); }
    });
    BOOL main=render_lane(0,lanes,a,b,left,right);
    dispatch_group_wait(group,DISPATCH_TIME_FOREVER);
    [EAGLContext setCurrentContext:saved];
    if (!(worker && main)) return;
    const char *tags[]={"setup","sync","own","peer","release","acquire","state","kept","draw","end"};
    for (int i=0;i<2;i++) for (int j=0;j<10;j++) {
        GLuint *v=lanes[i].rows[j];
        printf("TRACE_IOS family=gles case=es3_threads_%s_%d value=%u,%u,%u,%u,%u\n",
               tags[j],i,v[0],v[1],v[2],v[3],v[4]);
    }
}
