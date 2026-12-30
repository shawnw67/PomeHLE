// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Native counterpart of fidelity_metal and fidelity_color in gpu_tests.rs.
#import <Metal/Metal.h>
#import <UIKit/UIKit.h>
#import <TargetConditionals.h>

#include "arm64_probe.inc"
#include "format_probe.inc"
#include "gles_probe.inc"
#include "es1_extra.inc"
#include "es2_extra.inc"

extern void probe_es3(void);
extern uint64_t *pome_ops(uint64_t *, uint64_t, uint64_t);
extern const uint64_t pome_ops_inputs[8][2];
extern const char pome_ops_names[];
extern const uint32_t pome_ops_end[];

static void probe_instructions(void) {
    // One linear probe. Even if the label table is stale, each 4-byte
    // instruction can append at most one result. Guard the actual label count.
    const size_t bytes = (uintptr_t)pome_ops_end - (uintptr_t)pome_ops;
    NSCAssert(bytes && bytes <= 4096 && !(bytes % 4), @"Unexpected instruction span");
    size_t count = 1;
    for (const char *p = pome_ops_names; *p; ++p) count += *p == ',';
    NSCAssert(count <= bytes / 4, @"Too many instruction labels");
    uint64_t *out = calloc(bytes / 4 + 1, sizeof(*out));
    NSCAssert(out, @"ARM64 probe allocation");
    for (unsigned i=0; i<8; ++i) {
        out[count] = UINT64_MAX;
        uint64_t *end = pome_ops(out, pome_ops_inputs[i][0], pome_ops_inputs[i][1]);
        NSCAssert(end == out + count && out[count] == UINT64_MAX, @"ARM64 record count");
        const char *name = pome_ops_names;
        for (uint64_t *word = out; word < end; ++word) {
            size_t n = strcspn(name, ",");
            NSCAssert(n, @"Missing instruction label");
            printf("TRACE_IOS family=insn case=%.*s_%u value=%llx\n",
                   (int)n, name, i, (unsigned long long)*word);
            name += n;
            if (*name == ',') ++name;
        }
        NSCAssert(!*name, @"ARM64 probe record missing");
    }
    free(out);
}

static unsigned count, mismatches;
static void trace(const char *name, uint64_t value, uint64_t expected) {
    printf("TRACE_METAL case=%s value=%llu expected=%llu\n", name, value, expected);
    count++;
    mismatches += value != expected;
}

static void transfer(id<MTLTexture> t, NSUInteger level, MTLRegion r) {
    uint8_t src[192], dst[192], expected[192];
    memset(src, 0xa5, sizeof src);
    memset(dst, 0xa5, sizeof dst);
    memset(expected, 0xa5, sizeof expected);
    for (NSUInteger z = 0; z < r.size.depth; z++) {
        for (NSUInteger y = 0; y < r.size.height; y++) {
            int v = 17 + z * 7 + y + level * 10;
            memset(src + 48*z + 16*y, v, r.size.width * 4);
            memset(expected + 64*z + 24*y, v, r.size.width * 4);
        }
    }
    [t replaceRegion:r mipmapLevel:level slice:0 withBytes:src bytesPerRow:16 bytesPerImage:48];
    [t getBytes:dst bytesPerRow:24 bytesPerImage:64 fromRegion:r mipmapLevel:level slice:0];
    unsigned bad = 0;
    for (unsigned i = 0; i < sizeof dst; i++) bad += dst[i] != expected[i];
    trace(level ? "level3_bad_bytes" : "level0_bad_bytes", bad, 0);
    trace(level ? "after_level3_mips" : "after_level0_mips", t.mipmapLevelCount, 4);
}

static BOOL descriptors(id<MTLDevice> device) {
    MTLStencilDescriptor *st = [MTLStencilDescriptor new];
    MTLDepthStencilDescriptor *ds = [MTLDepthStencilDescriptor new];
    MTLRenderPipelineColorAttachmentDescriptor *b = [MTLRenderPipelineColorAttachmentDescriptor new];
#define CHECK(obj, key, expected) trace(#key, obj.key, expected)
    CHECK(st, stencilCompareFunction, 7);
    CHECK(st, readMask, 0xffffffff);
    CHECK(st, writeMask, 0xffffffff);
    CHECK(ds, depthCompareFunction, 7);
    CHECK(b, sourceRGBBlendFactor, 1);
    CHECK(b, sourceAlphaBlendFactor, 1);
    b.pixelFormat = MTLPixelFormatBGRA8Unorm;
    trace("color_format", b.pixelFormat, 80);
    st.depthFailureOperation = MTLStencilOperationReplace;
    st.depthStencilPassOperation = MTLStencilOperationIncrementClamp;
    st.stencilFailureOperation = MTLStencilOperationZero;
    CHECK(st, depthFailureOperation, 2);
    CHECK(st, depthStencilPassOperation, 3);
    CHECK(st, stencilFailureOperation, 1);

    MTLTextureDescriptor *d = [MTLTextureDescriptor new];
    CHECK(d, width, 1);
    CHECK(d, height, 1);
    CHECK(d, depth, 1);
    CHECK(d, pixelFormat, 70);
    CHECK(d, textureType, 2);
    CHECK(d, mipmapLevelCount, 1);
    CHECK(d, arrayLength, 1);
    CHECK(d, sampleCount, 1);
    const unsigned sizes[][4] = {{1,1,1,1}, {2,7,1,3}, {128,32,1,8}, {320,200,1,9}, {512,512,0,1}};
    for (unsigned i = 0; i < sizeof sizes / sizeof *sizes; i++) {
        const unsigned *s = sizes[i];
        MTLTextureDescriptor *m = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm
                                                            width:s[0] height:s[1] mipmapped:s[2]];
        char name[32];
        snprintf(name, sizeof name, "mip_%ux%u", s[0], s[1]);
        trace(name, m.mipmapLevelCount, s[3]);
    }
    MTLTextureDescriptor *cube = [MTLTextureDescriptor textureCubeDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm
                                                               size:32 mipmapped:YES];
    trace("cube_type", cube.textureType, 5);
    trace("cube_mips", cube.mipmapLevelCount, 6);
    d.resourceOptions = MTLResourceCPUCacheModeWriteCombined | MTLResourceHazardTrackingModeUntracked;
    CHECK(d, storageMode, 0);
    CHECK(d, cpuCacheMode, 1);
    CHECK(d, hazardTrackingMode, 1);
#undef CHECK
    d.storageMode = MTLStorageModePrivate;
    trace("packed_after_storage", d.resourceOptions, 0x121);
    d.cpuCacheMode = MTLCPUCacheModeDefaultCache;
    trace("packed_after_cache", d.resourceOptions, 0x120);
    d.hazardTrackingMode = MTLHazardTrackingModeTracked;
    trace("packed_after_hazards", d.resourceOptions, 0x220);

    d = [MTLTextureDescriptor new];
    d.width = 4;
    d.height = 3;
    d.depth = 8;
    d.textureType = MTLTextureType3D;
    d.pixelFormat = MTLPixelFormatRGBA8Unorm;
    d.mipmapLevelCount = 4;
    d.storageMode = MTLStorageModeShared;
    d.usage = MTLTextureUsageShaderRead;
    id<MTLTexture> t = [device newTextureWithDescriptor:d];
    if (!t) return NO;
    d.width = 8;
    trace("texture_width", t.width, 4);
    trace("texture_height", t.height, 3);
    trace("texture_depth", t.depth, 8);
    trace("texture_arrayLength", t.arrayLength, 1);
    trace("texture_usage", t.usage, 1);
    transfer(t, 0, MTLRegionMake3D(1, 1, 2, 2, 2, 3));
    transfer(t, 3, MTLRegionMake3D(0, 0, 0, 1, 1, 1));
    return YES;
}

static BOOL colors(id<MTLDevice> device) {
    NSString *source =
        @"#include <metal_stdlib>\nusing namespace metal;\n"
         "struct In { float4 p [[attribute(0)]]; float4 c [[attribute(1)]]; };\n"
         "struct Out { float4 p [[position]]; float4 c; };\n"
         "vertex Out vs(In i [[stage_in]]) { return Out{i.p, i.c}; }\n"
         "fragment float4 fs(Out i [[stage_in]]) { return i.c; }\n";
    NSError *error = nil;
    id<MTLLibrary> lib = [device newLibraryWithSource:source options:nil error:&error];
    if (!lib) { NSLog(@"MSL: %@", error); return NO; }
    MTLRenderPipelineDescriptor *p = [MTLRenderPipelineDescriptor new];
    p.vertexFunction = [lib newFunctionWithName:@"vs"];
    p.fragmentFunction = [lib newFunctionWithName:@"fs"];
    p.colorAttachments[0].pixelFormat = MTLPixelFormatRGBA8Unorm;
    MTLVertexDescriptor *v = [MTLVertexDescriptor new];
    for (int i = 0; i < 2; i++) {
        v.attributes[i].format = MTLVertexFormatFloat4;
        v.attributes[i].bufferIndex = i;
        v.layouts[i].stride = 16;
        v.layouts[i].stepFunction = i ? MTLVertexStepFunctionPerInstance : MTLVertexStepFunctionPerVertex;
    }
    p.vertexDescriptor = v;
    MTLTextureDescriptor *d = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm
                                                           width:32 height:32 mipmapped:NO];
    d.storageMode = MTLStorageModeShared;
    d.usage = MTLTextureUsageRenderTarget;
    id<MTLTexture> target = [device newTextureWithDescriptor:d];
    const float positions[] = {-1,-1,0,1, 3,-1,0,1, -1,3,0,1}, white[] = {1,1,1,1};
    const uint16_t indices[] = {0,1,2};
    id<MTLBuffer> index = [device newBufferWithBytes:indices length:sizeof indices options:MTLResourceStorageModeShared];
    id<MTLCommandQueue> queue = [device newCommandQueue];
    if (!target || !queue || !index) return NO;
    MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
    pass.colorAttachments[0].texture = target;
    pass.colorAttachments[0].loadAction = MTLLoadActionClear;
    pass.colorAttachments[0].storeAction = MTLStoreActionStore;
    pass.colorAttachments[0].clearColor = MTLClearColorMake(0, 0, 0, 0);
    const unsigned masks[] = {0, 1, 2, 4, 8, 15};
    for (unsigned i = 0; i < sizeof masks / sizeof *masks; i++) {
        unsigned mask = masks[i];
        p.colorAttachments[0].writeMask = mask;
        id<MTLRenderPipelineState> state = [device newRenderPipelineStateWithDescriptor:p error:&error];
        if (!state) { NSLog(@"Pipeline: %@", error); return NO; }
        id<MTLCommandBuffer> cmd = [queue commandBuffer];
        id<MTLRenderCommandEncoder> e = [cmd renderCommandEncoderWithDescriptor:pass];
        if (!e) return NO;
        [e setRenderPipelineState:state];
        [e setVertexBytes:positions length:sizeof positions atIndex:0];
        [e setVertexBytes:white length:sizeof white atIndex:1];
        [e drawIndexedPrimitives:MTLPrimitiveTypeTriangle indexCount:3 indexType:MTLIndexTypeUInt16
                     indexBuffer:index indexBufferOffset:0 instanceCount:1];
        [e endEncoding];
        [cmd commit];
        [cmd waitUntilCompleted];
        if (cmd.status != MTLCommandBufferStatusCompleted) { NSLog(@"Draw: %@", cmd.error); return NO; }
        uint8_t pixels[32][32][4];
        [target getBytes:pixels bytesPerRow:sizeof pixels[0] fromRegion:MTLRegionMake2D(0, 0, 32, 32) mipmapLevel:0];
        uint32_t value = 0, expected = 0;
        for (unsigned c = 0; c < 4; c++) {
            value = (value << 8) | pixels[16][16][c];
            expected = (expected << 8) | ((mask & (8 >> c)) ? 255 : 0);
        }
        char name[24];
        snprintf(name, sizeof name, "color_%u", mask);
        trace(name, value, expected);
    }
    // A Load between two clears must retain the old pixels, even with
    // a different clearColor. Perform no draws that could hide load errors.
    const struct {
        const char *name;
        MTLLoadAction action;
        MTLClearColor clear;
        uint32_t expected;
    } checks[] = {
        {"pass_red", MTLLoadActionClear, {1,0,0,1}, 0xff0000ff},
        {"pass_load", MTLLoadActionLoad, {0,0,1,1}, 0xff0000ff},
        {"pass_green", MTLLoadActionClear, {0,1,0,1}, 0x00ff00ff},
    };
    for (unsigned i = 0; i < sizeof checks / sizeof *checks; i++) {
        pass.colorAttachments[0].loadAction = checks[i].action;
        pass.colorAttachments[0].clearColor = checks[i].clear;
        id<MTLCommandBuffer> cmd = [queue commandBuffer];
        id<MTLRenderCommandEncoder> e = [cmd renderCommandEncoderWithDescriptor:pass];
        if (!e) return NO;
        [e endEncoding];
        [cmd commit];
        [cmd waitUntilCompleted];
        if (cmd.status != MTLCommandBufferStatusCompleted) return NO;
        uint8_t pixels[2][3][4] = {0};
        [target getBytes:pixels bytesPerRow:sizeof pixels[0] fromRegion:MTLRegionMake2D(0, 0, 3, 2) mipmapLevel:0];
        uint32_t pixel;
        memcpy(&pixel, pixels, sizeof pixel);
        trace(checks[i].name, CFSwapInt32BigToHost(pixel), checks[i].expected);
        for (unsigned j = 1; j < 6; j++)
            if (memcmp((const uint8_t *)pixels + j * 4, &pixel, sizeof pixel)) return NO;
    }
    return YES;
}

@interface ProbeApp : UIResponder <UIApplicationDelegate>
@end
@implementation ProbeApp
@end

@interface ProbeScene : UIResponder <UIWindowSceneDelegate>
@property(nonatomic, strong) UIWindow *window;
@end
@implementation ProbeScene
- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session
      options:(UISceneConnectionOptions *)options {
    self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
    self.window.rootViewController = [UIViewController new];
    [self.window makeKeyAndVisible];
}
- (void)sceneDidBecomeActive:(UIScene *)scene {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        setvbuf(stdout, NULL, _IONBF, 0);
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        printf("TRACE_METAL_SOURCE platform=%s os=%s gpu=\"%s\"\n",
               TARGET_OS_SIMULATOR ? "ios-simulator" : "ios-device",
               UIDevice.currentDevice.systemVersion.UTF8String, device ? device.name.UTF8String : "none");
        BOOL ok = device && descriptors(device) && colors(device) && count == 49;
        probe_arm64();
        probe_format();
        probe_gles();
        probe_instructions();
        probe_es1_extra();
        probe_es2_extra();
        probe_es3();
        printf("TRACE_METAL_END completed=%d cases=%u mismatches=%u\n", ok, count, mismatches);
    });
}
@end

int main(int argc, char **argv) {
    @autoreleasepool { return UIApplicationMain(argc, argv, nil, NSStringFromClass(ProbeApp.class)); }
}

