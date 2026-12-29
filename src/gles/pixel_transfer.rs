/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Guest memory touched by uncompressed GL pixel transfers.

#[derive(Clone, Copy)]
pub(crate) enum Direction {
    Pack,
    Unpack2D,
    Unpack3D,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Transfer {
    pub(crate) buffer_bound: bool,
    alignment: i32,
    row_length: i32,
    skip_rows: i32,
    skip_pixels: i32,
    image_height: i32,
    skip_images: i32,
}

pub(crate) struct Layout {
    pub(crate) len: usize,
    start: usize,
    stride: usize,
    row_bytes: usize,
    rows: usize,
    bgra_2d: bool,
}

impl Transfer {
    pub(crate) fn query(direction: Direction, es3: bool, mut get: impl FnMut(u32) -> i32) -> Self {
        let binding = if matches!(direction, Direction::Pack) {
            0x88ED
        } else {
            0x88EF
        };
        if es3 && get(binding) != 0 {
            return Self {
                buffer_bound: true,
                ..Self::default()
            };
        }
        Self::client(direction, es3, get)
    }

    /// Layout for CPU access to client bytes or a mapped buffer range.
    pub(crate) fn client(direction: Direction, es3: bool, mut get: impl FnMut(u32) -> i32) -> Self {
        // PACK/UNPACK_ROW_LENGTH, SKIP_ROWS, SKIP_PIXELS, ALIGNMENT are consecutive.
        let base = if matches!(direction, Direction::Pack) {
            0x0D02
        } else {
            0x0CF2
        };
        let mut state = Self::default();
        if es3 {
            state.row_length = get(base);
            state.skip_rows = get(base + 1);
            state.skip_pixels = get(base + 2);
            if matches!(direction, Direction::Unpack3D) {
                state.skip_images = get(0x806D);
                state.image_height = get(0x806E);
            }
        }
        state.alignment = get(base + 3);
        state
    }

    pub(crate) fn layout(
        self,
        width: i32,
        height: i32,
        depth: i32,
        format: u32,
        ty: u32,
    ) -> Option<Layout> {
        if self.buffer_bound {
            return None;
        }
        // Empty transfers have no address to translate. Let GL validate dimensions.
        if width <= 0 || height <= 0 || depth <= 0 {
            return Some(Layout {
                len: 0,
                start: 0,
                stride: 0,
                row_bytes: 0,
                rows: 0,
                bgra_2d: false,
            });
        }
        let (width, height, depth) = (width as usize, height as usize, depth as usize);
        let bpp = pixel_bytes(format, ty)?;
        let alignment = match self.alignment {
            1 | 2 | 4 | 8 => self.alignment as usize,
            _ => return None,
        };
        let row_length = if self.row_length == 0 {
            width
        } else {
            usize::try_from(self.row_length).ok()?
        };
        let image_height = if self.image_height == 0 {
            height
        } else {
            usize::try_from(self.image_height).ok()?
        };
        let stride = row_length
            .checked_mul(bpp)?
            .checked_next_multiple_of(alignment)?;
        let skip_rows = usize::try_from(self.skip_images)
            .ok()?
            .checked_mul(image_height)?
            .checked_add(usize::try_from(self.skip_rows).ok()?)?;
        let start = skip_rows
            .checked_mul(stride)?
            .checked_add(usize::try_from(self.skip_pixels).ok()?.checked_mul(bpp)?)?;
        let row_bytes = width.checked_mul(bpp)?;
        // No trailing padding after the last row is required.
        let last_row = (depth - 1)
            .checked_mul(image_height)?
            .checked_add(height - 1)?;
        let len = start
            .checked_add(last_row.checked_mul(stride)?)?
            .checked_add(row_bytes)?;
        if len > isize::MAX as usize {
            return None;
        }
        Some(Layout {
            len,
            start,
            stride,
            row_bytes,
            rows: height,
            bgra_2d: format == 0x80E1 && ty == 0x1401 && depth == 1,
        })
    }
}

impl Layout {
    pub(crate) fn bgra_to_rgba(&self, source: &[u8]) -> Option<Vec<u8>> {
        if !self.bgra_2d {
            return None;
        }
        let source = source.get(..self.len)?;
        let mut out = Vec::new();
        out.try_reserve_exact(source.len()).ok()?;
        out.extend_from_slice(source);
        // Row length can be shorter than width. Swap overlapping texels only once.
        let mut converted_end = self.start;
        for row in 0..self.rows {
            let start = self.start + row * self.stride;
            let end = start + self.row_bytes;
            for pixel in out[start.max(converted_end)..end].chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            converted_end = end;
        }
        Some(out)
    }
}

fn pixel_bytes(format: u32, ty: u32) -> Option<usize> {
    let component = match ty {
        0x1400 | 0x1401 => 1,                   // byte
        0x1402 | 0x1403 | 0x140B | 0x8D61 => 2, // short, half float, half float OES
        0x1404..=0x1406 => 4,                   // int, uint, float
        // Packed types describe a whole texel.
        0x8033 | 0x8034 | 0x8363..=0x8366 | 0x85BA | 0x85BB => return Some(2),
        0x8035 | 0x8036 | 0x8367 | 0x8368 | 0x84FA | 0x8C3B | 0x8C3E | 0x8D9F => return Some(4),
        0x8DAD => return Some(8), // FLOAT_32_UNSIGNED_INT_24_8_REV
        _ => return None,
    };
    let components = match format {
        0x1901..=0x1906 | 0x1909 | 0x8D94 => 1, // stencil, depth, red, green, blue, alpha, luminance, red integer
        0x190A | 0x8227 | 0x8228 => 2,          // luminance alpha, RG, RG integer
        0x1907 | 0x80E0 | 0x8D98 | 0x8C40 => 3, // RGB, BGR, RGB integer, sRGB
        0x1908 | 0x80E1 | 0x8D99 | 0x8C42 => 4, // RGBA, BGRA, RGBA integer, sRGB alpha
        _ => return None,
    };
    Some(component * components)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn es1_and_es2_only_query_alignment_and_omit_final_padding() {
        for (direction, name) in [(Direction::Pack, 0x0D05), (Direction::Unpack2D, 0x0CF5)] {
            for alignment in [1, 2, 4, 8] {
                let state = Transfer::query(direction, false, |pname| {
                    assert_eq!(pname, name);
                    alignment
                });
                for width in 1..=8 {
                    for height in 1..=5 {
                        let layout = state.layout(width, height, 1, 0x1907, 0x1401).unwrap();
                        let row = 3 * width;
                        let stride = (row + alignment - 1) / alignment * alignment;
                        assert_eq!(layout.len, ((height - 1) * stride + row) as usize);
                    }
                }
            }
        }
    }

    #[test]
    fn bgra_cube_faces_preserve_alignment_skips_and_overlapping_rows() {
        for (row_length, skip_rows, skip_pixels, starts) in [
            (0, 0, 0, [0, 16, 32]),
            (5, 2, 1, [52, 76, 100]),
            (2, 0, 0, [0, 8, 16]),
        ] {
            let state = Transfer::query(Direction::Unpack2D, true, |name| match name {
                0x88EF => 0,
                0x0CF2 => row_length,
                0x0CF3 => skip_rows,
                0x0CF4 => skip_pixels,
                0x0CF5 => 8,
                _ => panic!("unexpected 2D query {name:#x}"),
            });
            let layout = state.layout(3, 3, 1, 0x80E1, 0x1401).unwrap();
            assert_eq!(layout.len, starts[2] + 12);
            let source: Vec<u8> = (0..layout.len as u8).collect();
            assert!(layout.bgra_to_rgba(&source[..source.len() - 1]).is_none());
            let mut expected = source.clone();
            for start in starts {
                for i in [start, start + 4, start + 8] {
                    expected[i] = source[i + 2];
                    expected[i + 2] = source[i];
                }
            }
            assert_eq!(layout.bgra_to_rgba(&source).unwrap(), expected);
        }
    }

    #[test]
    fn es3_pack_and_3d_unpack_use_independent_pixel_store_fields() {
        let pack = Transfer::query(Direction::Pack, true, |name| match name {
            0x88ED => 0,
            0x0D02 => 7,
            0x0D03 => 2,
            0x0D04 => 1,
            0x0D05 => 4,
            _ => panic!("unexpected pack query {name:#x}"),
        });
        // RGB565, 16-byte row stride, skip 2 rows and one texel.
        assert_eq!(pack.layout(3, 2, 1, 0x1907, 0x8363).unwrap().len, 56);
        let unpack = Transfer::query(Direction::Unpack3D, true, |name| match name {
            0x88EF => 0,
            0x0CF2 => 6,
            0x0CF3 => 2,
            0x0CF4 => 1,
            0x0CF5 => 4,
            0x806D => 1,
            0x806E => 5,
            _ => panic!("unexpected unpack query {name:#x}"),
        });
        // RG half floats, image stride 120, last row index 5 + 2 + 5 + 1.
        assert_eq!(unpack.layout(3, 2, 2, 0x8227, 0x140B).unwrap().len, 328);
    }

    #[test]
    fn unknown_types_and_overflow_have_no_host_span() {
        let state = Transfer::query(Direction::Unpack2D, false, |_| 4);
        for (format, ty, size) in [
            (0x1903, 0x1401, 1),
            (0x1908, 0x1406, 16),
            (0x84F9, 0x8DAD, 8),
            (0x8D99, 0x1405, 16),
        ] {
            assert_eq!(state.layout(2, 1, 1, format, ty).unwrap().len, 2 * size);
        }
        for (format, ty) in [(0, 0x1401), (0x1908, 0)] {
            assert!(state.layout(2, 1, 1, format, ty).is_none());
        }
        assert!(state
            .layout(i32::MAX, i32::MAX, 2, 0x1908, 0x1406)
            .is_none());
    }
}
