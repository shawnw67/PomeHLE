/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#![allow(dead_code)]
//! Minimal reader for UIKit's binary `NIBArchive` format, for the ARM64
//! prototype. This only decodes the object graph; turning objects into guest
//! objects is the session's job.

use nibarchive::{NIBArchive, ValueVariant};
use std::path::{Path, PathBuf};

/// Resolve a nib path to its `NIBArchive` file. Since iOS 6, Xcode can compile
/// a nib into a bundle directory containing `runtime.nib` (mirrors the 32-bit
/// loader in `ui_nib.rs`).
fn resolve_nib_archive_path(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.join("runtime.nib")
    } else {
        path.to_path_buf()
    }
}

#[derive(Debug, Clone)]
pub struct OutletConnection {
    pub label: String,
    pub source: u32,
    pub destination: u32,
}

pub struct Nib64 {
    archive: NIBArchive,
}

/// Compute `[x, y, w, h]` from a bounds rect and an optional center point.
pub fn frame_from_bounds_and_center(
    bounds: Option<[f64; 4]>,
    center: Option<[f64; 4]>,
) -> Option<[f64; 4]> {
    let b = bounds?;
    let (w, h) = (b[2], b[3]);
    if let Some(c) = center {
        return Some([c[0] - w / 2.0, c[1] - h / 2.0, w, h]);
    }
    Some([b[0], b[1], w, h])
}

impl Nib64 {
    pub fn from_path(path: &Path) -> Result<Self, String> {
        let file_path = resolve_nib_archive_path(path);
        let archive = NIBArchive::from_file(&file_path)
            .map_err(|e| format!("Could not parse nib {}: {e}", file_path.display()))?;
        Ok(Self { archive })
    }

    pub fn object_count(&self) -> usize {
        self.archive.objects().len()
    }

    pub fn class_name(&self, index: u32) -> Option<&str> {
        let object = self.archive.objects().get(index as usize)?;
        Some(object.class_name(self.archive.class_names()).name())
    }

    pub fn value(&self, index: u32, key: &str) -> Option<&ValueVariant> {
        let object = self.archive.objects().get(index as usize)?;
        object
            .values(self.archive.values())
            .iter()
            .find(|value| value.key(self.archive.keys()) == key)
            .map(|value| value.value())
    }

    pub fn string(&self, index: u32) -> Option<String> {
        let ValueVariant::Data(bytes) = self.value(index, "NS.bytes")? else {
            return None;
        };
        String::from_utf8(bytes.clone()).ok()
    }

    pub fn proxy_identifier(&self, index: u32) -> Option<String> {
        if self.class_name(index)? != "UIProxyObject" {
            return None;
        }
        let ValueVariant::ObjectRef(identifier) = self.value(index, "UIProxiedObjectIdentifier")?
        else {
            return None;
        };
        self.string(*identifier)
    }

    pub fn array_refs(&self, index: u32) -> Vec<u32> {
        let Some(object) = self.archive.objects().get(index as usize) else {
            return Vec::new();
        };
        let mut refs = Vec::new();
        for value in object.values(self.archive.values()) {
            if let ValueVariant::ObjectRef(target) = value.value() {
                if matches!(self.class_name(index), Some("NSArray" | "NSMutableArray")) {
                    refs.push(*target);
                }
            }
        }
        refs
    }

    /// `UIClassSwapper` resolves the class name the nib was authored with to
    /// the class the runtime should instantiate.
    pub fn class_swapper(&self, index: u32) -> Option<(String, String)> {
        if self.class_name(index)? != "UIClassSwapper" {
            return None;
        }
        let ValueVariant::ObjectRef(actual) = self.value(index, "UIClassName")? else {
            return None;
        };
        let ValueVariant::ObjectRef(original) = self.value(index, "UIOriginalClassName")? else {
            return None;
        };
        Some((self.string(*actual)?, self.string(*original)?))
    }

    /// Geometry values are `type byte + N floats (type 6) or doubles (type 7)`.
    /// `NSFrame`/`UIBounds` carry 4 numbers while `UICenter`/`UICGSize` carry 2.
    pub fn geometry(&self, index: u32, key: &str) -> Option<[f64; 4]> {
        let ValueVariant::Data(bytes) = self.value(index, key)? else {
            return None;
        };
        let mut numbers = [0.0; 4];
        let (kind, stride): (u8, usize) = match *bytes.first()? {
            6 => (6, 4),
            7 => (7, 8),
            _ => return None,
        };
        let count = (bytes.len().saturating_sub(1) / stride).min(4);
        if count < 2 {
            return None;
        }
        for (i, number) in numbers.iter_mut().take(count).enumerate() {
            let start = 1 + i * stride;
            *number = if kind == 6 {
                f32::from_le_bytes(bytes.get(start..start + 4)?.try_into().ok()?) as f64
            } else {
                f64::from_le_bytes(bytes.get(start..start + 8)?.try_into().ok()?)
            };
        }
        Some(numbers)
    }

    pub fn object_ref(&self, index: u32, key: &str) -> Option<u32> {
        match self.value(index, key)? {
            ValueVariant::ObjectRef(target) => Some(*target),
            _ => None,
        }
    }

    /// In a `NIBArchive`, a view controller's root view is stored under the
    /// `UIView` key on the controller object rather than an outlet connection.
    pub fn view_controller_view(&self, index: u32) -> Option<u32> {
        self.object_ref(index, "UIView")
    }

    pub fn subview_array_refs(&self, index: u32) -> Vec<u32> {
        for key in ["subviews", "NSSubviews"] {
            if let Some(array) = self.object_ref(index, key) {
                let refs = self.array_refs(array);
                if !refs.is_empty() {
                    return refs;
                }
            }
        }
        Vec::new()
    }

    /// Resolve a view's initial frame from `NSFrame`, or `UICenter` + `UIBounds`.
    pub fn view_frame(&self, index: u32) -> Option<[f64; 4]> {
        if let Some(frame) = self.geometry(index, "NSFrame") {
            return Some(frame);
        }
        frame_from_bounds_and_center(
            self.geometry(index, "UIBounds"),
            self.geometry(index, "UICenter"),
        )
    }

    pub fn top_level_objects(&self) -> Vec<u32> {
        let Some(ValueVariant::ObjectRef(array)) = self.value(0, "UINibTopLevelObjectsKey") else {
            return Vec::new();
        };
        self.array_refs(*array)
    }

    pub fn outlet_connections(&self) -> Vec<OutletConnection> {
        let mut connections = Vec::new();
        for index in 0..self.object_count() as u32 {
            if self.class_name(index) != Some("UIRuntimeOutletConnection") {
                continue;
            }
            let Some(ValueVariant::ObjectRef(label)) = self.value(index, "UILabel") else {
                continue;
            };
            let Some(ValueVariant::ObjectRef(source)) = self.value(index, "UISource") else {
                continue;
            };
            let Some(ValueVariant::ObjectRef(destination)) = self.value(index, "UIDestination")
            else {
                continue;
            };
            let Some(label) = self.string(*label) else {
                continue;
            };
            connections.push(OutletConnection {
                label,
                source: *source,
                destination: *destination,
            });
        }
        connections
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn frame_from_bounds_and_center_uses_center_when_present() {
        let b = Some([0.0, 0.0, 480.0, 320.0]);
        assert_eq!(
            super::frame_from_bounds_and_center(b, Some([240.0, 160.0, 0.0, 0.0])),
            Some([0.0, 0.0, 480.0, 320.0])
        );
        assert_eq!(
            super::frame_from_bounds_and_center(b, Some([300.0, 200.0, 0.0, 0.0])),
            Some([60.0, 40.0, 480.0, 320.0])
        );
        assert_eq!(
            super::frame_from_bounds_and_center(b, None),
            Some([0.0, 0.0, 480.0, 320.0])
        );
        assert_eq!(super::frame_from_bounds_and_center(None, None), None);
    }
    use super::resolve_nib_archive_path;
    use std::fs;

    #[test]
    fn resolves_compiled_nib_bundle_directory_to_runtime_nib() {
        let dir =
            std::env::temp_dir().join(format!("pomehle-nib64-resolve-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let bundle = dir.join("ViewController.nib");
        fs::create_dir_all(&bundle).unwrap();
        fs::write(bundle.join("runtime.nib"), b"NIBArchive").unwrap();
        assert_eq!(
            resolve_nib_archive_path(&bundle),
            bundle.join("runtime.nib")
        );
        let plain = dir.join("Other.nib");
        fs::write(&plain, b"NIBArchive").unwrap();
        assert_eq!(resolve_nib_archive_path(&plain), plain);
        let _ = fs::remove_dir_all(&dir);
    }
}
