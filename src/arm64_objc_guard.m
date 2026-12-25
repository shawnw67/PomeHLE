// Objective-C exception guard for host API calls made from the ARM64 HLE
// bridge. An NSException thrown by Metal validation must not unwind into
// Rust (which aborts with "Rust cannot catch foreign exceptions").
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <stdint.h>
#include <stdio.h>

int pomehle_objc_get_bytes_guarded(void *tex, void *out,
                                   NSUInteger bytes_per_row,
                                   const void *region_ptr, NSUInteger level,
                                   char *err, size_t err_len) {
  @try {
    MTLRegion region = *(const MTLRegion *)region_ptr;
    id<MTLTexture> texture = (__bridge id<MTLTexture>)tex;
    [texture getBytes:out
          bytesPerRow:bytes_per_row
           fromRegion:region
          mipmapLevel:level];
    return 0;
  } @catch (NSException *e) {
    snprintf(err, err_len, "%s: %s", e.name ? [e.name UTF8String] : "?",
             e.reason ? [e.reason UTF8String] : "?");
    return 1;
  }
}

/* Metal blit copyFromBuffer has two 24-byte structs (MTLSize/MTLOrigin)
 * passed by reference plus scalar arguments beyond x7 on the stack. Let the
 * C compiler lay out the call according to AAPCS64 instead of hand-rolling
 * a variadic objc_msgSend invocation from Rust. */
typedef struct {
  uint64_t width, height, depth;
} PomeHLEMtlSize;
typedef struct {
  uint64_t x, y, z;
} PomeHLEMtlOrigin;
typedef uint64_t (*PomeHLEBlitCopyFn)(uint64_t, uint64_t, uint64_t, uint64_t,
                                      uint64_t, uint64_t, PomeHLEMtlSize,
                                      uint64_t, uint64_t, uint64_t,
                                      PomeHLEMtlOrigin, uint64_t);

uint64_t PomeHLE_metal_blit_copy_from_buffer(
    uint64_t msg_send_addr, uint64_t self, uint64_t sel, uint64_t source_buffer,
    uint64_t source_offset, uint64_t source_bytes_per_row,
    uint64_t source_bytes_per_image, const uint64_t *source_size,
    uint64_t to_texture, uint64_t destination_slice, uint64_t destination_level,
    const uint64_t *destination_origin, uint64_t options) {
  PomeHLEMtlSize size = {source_size[0], source_size[1], source_size[2]};
  PomeHLEMtlOrigin origin = {destination_origin[0], destination_origin[1],
                             destination_origin[2]};
  PomeHLEBlitCopyFn fn = (PomeHLEBlitCopyFn)(uintptr_t)msg_send_addr;
  return fn(self, sel, source_buffer, source_offset, source_bytes_per_row,
            source_bytes_per_image, size, to_texture, destination_slice,
            destination_level, origin, options);
}

typedef uint64_t (*PomeHLEBlitCopyTexToBufFn)(
    uint64_t, uint64_t, uint64_t source_texture, uint64_t source_slice,
    uint64_t source_level, PomeHLEMtlOrigin source_origin,
    PomeHLEMtlSize source_size, uint64_t to_buffer, uint64_t destination_offset,
    uint64_t destination_bytes_per_row, uint64_t destination_bytes_per_image);

uint64_t PomeHLE_metal_blit_copy_from_texture_to_buffer(
    uint64_t msg_send_addr, uint64_t self, uint64_t sel,
    uint64_t source_texture, uint64_t source_slice, uint64_t source_level,
    const uint64_t *source_origin, const uint64_t *source_size,
    uint64_t to_buffer, uint64_t destination_offset,
    uint64_t destination_bytes_per_row, uint64_t destination_bytes_per_image) {
  PomeHLEMtlOrigin origin = {source_origin[0], source_origin[1],
                             source_origin[2]};
  PomeHLEMtlSize size = {source_size[0], source_size[1], source_size[2]};
  PomeHLEBlitCopyTexToBufFn fn =
      (PomeHLEBlitCopyTexToBufFn)(uintptr_t)msg_send_addr;
  return fn(self, sel, source_texture, source_slice, source_level, origin, size,
            to_buffer, destination_offset, destination_bytes_per_row,
            destination_bytes_per_image);
}
