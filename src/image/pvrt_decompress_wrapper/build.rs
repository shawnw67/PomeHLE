/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
use std::path::Path;

fn rerun_if_changed(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.to_str().unwrap());
}

fn main() {
    let package_root = Path::new(env!("CARGO_MANIFEST_DIR"));

    cc::Build::new()
        .file(package_root.join("lib.cpp"))
        .cpp(true)
        .opt_level(3)
        .compile("pvrt_decompress_wrapper");
    rerun_if_changed(&package_root.join("lib.cpp"));
}
