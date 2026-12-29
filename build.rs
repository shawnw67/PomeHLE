/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
use cargo_license::{get_dependencies_from_cargo_lock, GetDependenciesOpt};
use std::fmt::Write;
use std::path::{Path, PathBuf};

// The bindings crate executes its own main. Import its extension selection only.
#[allow(dead_code)]
#[path = "src/gles/gl_bindings/build.rs"]
mod gl_bindings;

fn rerun_if_changed(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.to_str().unwrap());
}

pub fn main() {
    generate_gles_dispatch();
    generate_gles_forwarders();
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap() == "macos" {
        println!("cargo:rerun-if-changed=src/audio/mic_macos.c");
        cc::Build::new()
            .file("src/audio/mic_macos.c")
            .compile("pomehle_mic_macos");
        cc::Build::new()
            .file("src/arm64_objc_guard.m")
            .flag("-fobjc-arc")
            .compile("pomehle_objc_guard");
        println!("cargo:rustc-link-lib=framework=CoreAudio");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=Metal");
    }

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let package_root = Path::new(env!("CARGO_MANIFEST_DIR"));

    // Generate a list of dependencies with license and author information.
    // This is used in license.rs

    let deps = get_dependencies_from_cargo_lock(
        Default::default(),
        GetDependenciesOpt {
            // The goal is to get a list of dependencies which are used in the
            // final binary, so we can comply with license terms for binary
            // distribution. Therefore, dev- and build-time dependencies don't
            // matter.
            avoid_dev_deps: true,
            avoid_build_deps: true,
            direct_deps_only: false,
            root_only: false,
        },
    )
    .unwrap();
    let mut deps_string = String::new();
    for dep in deps {
        // Exclude internal packages, they all use the same license and are
        // handled specially.
        if dep.name.starts_with("PomeHLE") {
            continue;
        }

        write!(&mut deps_string, "- {} version {}", dep.name, dep.version).unwrap();
        if let Some(authors) = dep.authors {
            let authors: Vec<&str> = authors.split('|').collect();
            write!(&mut deps_string, " by {}", authors.join(", ")).unwrap();
        } else {
            write!(&mut deps_string, " (author unspecified)").unwrap();
        }
        if let Some(license) = dep.license {
            write!(&mut deps_string, ", licensed under {license}").unwrap();
        } else {
            panic!("Dependency {} has an unspecified license!", dep.name);
        }
        writeln!(&mut deps_string).unwrap();
    }

    std::fs::write(out_dir.join("rust_dependencies.txt"), deps_string).unwrap();

    rerun_if_changed(&package_root.join("Cargo.lock"));

    // Summarise the licensing of Dynarmic

    let dynarmic_readme_path = package_root.join("vendor/dynarmic/README.md");
    let dynarmic_readme = std::fs::read_to_string(&dynarmic_readme_path).unwrap();
    rerun_if_changed(&dynarmic_readme_path);
    let dynarmic_license_path = package_root.join("vendor/dynarmic/LICENSE.txt");
    let dynarmic_license = std::fs::read_to_string(&dynarmic_license_path).unwrap();
    rerun_if_changed(&dynarmic_license_path);

    // Attempt to support Windows where git autocrlf may confuse things.
    let dynarmic_readme = dynarmic_readme.replace("\r\n", "\n");
    let (_, dynarmic_legal) = dynarmic_readme.split_once("\nLegal\n-----\n").unwrap();
    // Strip out the code block start and end lines. They're visual noise when
    // displayed in ASCII and there's one of these that ends up as its own page
    // in the license text viewer!
    let dynarmic_legal = dynarmic_legal.replace("\n```\n", "\n");
    let dynarmic_license_oneline =
        "dynarmic is under a 0BSD license. See LICENSE.txt for more details.";
    assert!(dynarmic_legal.contains(dynarmic_license_oneline));
    let dynarmic_summary = dynarmic_legal.replace(dynarmic_license_oneline, &dynarmic_license);
    std::fs::write(out_dir.join("dynarmic_license.txt"), dynarmic_summary).unwrap();

    // libc++_shared.so has to be copied into the APK. See README of cargo-ndk.
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap() == "android" {
        println!("cargo:rustc-link-lib=c++_shared");
        let sysroot_libs_path =
            PathBuf::from(std::env::var_os("CARGO_NDK_SYSROOT_LIBS_PATH").unwrap());
        let lib_path = sysroot_libs_path.join("libc++_shared.so");
        std::fs::copy(
            lib_path,
            // cargo-ndk as invoked by cargo-ndk-android-gradle actually
            // copies from the target directory, using this hacky path
            // concatenation approach. :(
            package_root
                .join("target")
                .join(std::env::var("TARGET").unwrap())
                .join(std::env::var("PROFILE").unwrap())
                .join("libc++_shared.so"),
        )
        .unwrap();
    }

    if std::env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows" {
        // Rust removed link to advapi32 here https://github.com/rust-lang/rust/pull/138233
        // but sdl2 still depends on it
        println!("cargo::rustc-link-lib=advapi32")
    }
}

// A logging wrapper must delegate even methods with default implementations.
// Derive the exceptions from the methods that actually log calls.
fn generate_gles_forwarders() {
    use quote::quote;
    use syn::{FnArg, ImplItem, Item, Pat, TraitItem, Type};

    let parse = |path: &str| {
        rerun_if_changed(Path::new(path));
        syn::parse_file(&std::fs::read_to_string(path).unwrap()).unwrap()
    };
    let wrapper = parse("src/gles.rs")
        .items
        .into_iter()
        .find_map(|item| match item {
            Item::Impl(imp)
                if imp
                    .trait_
                    .as_ref()
                    .is_some_and(|(_, t, _)| t.is_ident("GLES"))
                    && matches!(imp.self_ty.as_ref(), Type::Path(t)
                        if t.path.segments.last().is_some_and(|s| s.ident == "LoggingGLES")) =>
            {
                Some(imp)
            }
            _ => None,
        })
        .expect("missing impl GLES for LoggingGLES");
    let custom: std::collections::HashSet<_> = wrapper
        .items
        .into_iter()
        .filter_map(|item| match item {
            ImplItem::Fn(f) => Some(f.sig.ident),
            _ => None,
        })
        .collect();
    let interface = parse("src/gles/gles_generic.rs")
        .items
        .into_iter()
        .find_map(|item| match item {
            Item::Trait(t) if t.ident == "GLES" => Some(t),
            _ => None,
        })
        .expect("missing GLES trait");

    let mut out = String::from("macro_rules! forward_gles { () => {\n");
    for item in interface.items {
        let TraitItem::Fn(f) = item else {
            panic!("unsupported item in GLES trait");
        };
        let sig = &f.sig;
        let name = &sig.ident;
        if custom.contains(name) {
            continue;
        }
        let attrs = f.attrs.iter().filter(|attr| !attr.path().is_ident("doc"));
        assert!(
            sig.receiver().is_some(),
            "expected receiver in GLES::{name}"
        );
        let args = sig.inputs.iter().skip(1).map(|arg| match arg {
            FnArg::Typed(arg) => match &*arg.pat {
                Pat::Ident(p) => &p.ident,
                _ => panic!("expected named argument in GLES::{name}"),
            },
            _ => unreachable!(),
        });
        let call = quote!(self.inner.#name(#(#args),*));
        let body = if sig.unsafety.is_some() {
            quote!(unsafe { #call })
        } else {
            call
        };
        writeln!(out, "{}", quote!(#(#attrs)* #sig { #body })).unwrap();
    }
    out.push_str("} }");
    let dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(dir.join("gles_forward.rs"), out).unwrap();
}

// Generate the Darwin arm64 → native GLES call boundary from the same Khronos
// definitions used by gl_bindings. Darwin packs overflow arguments on the
// stack at natural alignment, unlike the 8-byte slots used by Android AAPCS64.
fn generate_gles_dispatch() {
    use gl_generator::{Api, Fallbacks, Profile, Registry};
    use std::collections::{BTreeMap, BTreeSet};
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    rerun_if_changed(Path::new("src/gles/gl_bindings/build.rs"));
    let desktop: BTreeSet<_> = if os == "macos" {
        Registry::new(
            Api::Gl,
            (2, 1),
            Profile::Compatibility,
            Fallbacks::None,
            ["GL_EXT_framebuffer_object"],
        )
        .cmds
        .into_iter()
        .map(|cmd| cmd.proto.ident)
        .collect()
    } else {
        BTreeSet::new()
    };
    let mut symbols = BTreeSet::new();
    let mut stack_reads = BTreeMap::new();
    for (api, version, extensions, file) in [
        (
            Api::Gles1,
            (1, 1),
            gl_bindings::GLES11_DISPATCH_EXTENSIONS,
            "gles11_dispatch.rs",
        ),
        (
            Api::Gles2,
            (3, 0),
            &["GL_OES_mapbuffer"],
            "gles_dispatch.rs",
        ),
    ] {
        let es1 = api == Api::Gles1;
        let mut out = String::from("match name {\n");
        let mut core = BTreeSet::new();
        let registry = Registry::new(api, version, Profile::Core, Fallbacks::None, extensions);
        for cmd in registry.cmds {
            let id = &cmd.proto.ident;
            let (mut reg, mut fp, mut offset) = (0, 0, 0usize);
            let mut params = vec![];
            let mut guard = String::new();
            for p in &cmd.params {
                let ty = p.ty.as_ref();
                if matches!(ty, "types::GLfloat" | "types::GLclampf") {
                    assert!(fp < 8);
                    params.push(format!("floats[{fp}]"));
                    fp += 1;
                    continue;
                }
                let raw = if reg < 8 {
                    reg += 1;
                    format!("args[{}]", reg - 1)
                } else {
                    let width = match ty {
                        "types::GLenum" | "types::GLint" | "types::GLsizei"
                        | "types::GLbitfield" | "types::GLuint" => 4,
                        t if t.contains('*') => 8,
                        _ => panic!("unhandled stack argument {id}: {ty}"),
                    };
                    offset = offset.next_multiple_of(width);
                    let adapter = if es1 {
                        ".ok_or(\"missing ES1 stack argument\")"
                    } else {
                        ""
                    };
                    let arg = format!("stack_arg(stack, {offset}, {width}){adapter}?");
                    offset += width;
                    assert!(offset <= 24);
                    arg
                };
                // Persistent array pointers and element indices can be VBO
                // offsets. Only validate immediate client-memory transfers.
                if es1 && ty.contains('*') && !id.ends_with("Pointer") && id != "DrawElements" {
                    let pname = cmd
                        .params
                        .iter()
                        .position(|p| p.ident == "pname")
                        .map_or_else(|| "0".into(), |i| format!("args[{i}] as u32"));
                    if id.starts_with("Get") || id.starts_with("Gen") || id.starts_with("Delete") {
                        writeln!(guard, "if {raw} == 0 {{return Ok(0);}}").unwrap();
                    }
                    writeln!(guard, "check_client(mem, name, args, {raw}, {pname})?;").unwrap();
                }
                params.push(format!("{raw} as _"));
            }
            let mut pattern = format!("\"gl{id}\"");
            if let Some(base) = id.strip_suffix("OES").filter(|_| es1) {
                write!(pattern, " | \"gl{base}\"").unwrap();
                if os == "android" || os == "macos" {
                    symbols.insert(format!("_gl{base}"));
                }
            } else if !id.ends_with("OES") {
                assert!(core.insert(id.clone()));
            }
            if os == "android" || es1 && os == "macos" {
                symbols.insert(format!("_gl{id}"));
            }
            if offset != 0 {
                if let Some(previous) = stack_reads.insert(format!("_gl{id}"), offset.div_ceil(8)) {
                    assert_eq!(previous, offset.div_ceil(8), "conflicting ABI for {id}");
                }
            }
            let host = if es1 && os == "macos" {
                // GL 2.1 has core blend operations but EXT framebuffer operations.
                match id.strip_suffix("OES") {
                    Some(base) if desktop.contains(base) => base.to_owned(),
                    Some(base) => format!("{base}EXT"),
                    None => id.clone(),
                }
            } else {
                id.clone()
            };
            // macOS has a desktop GL 2.1 context. Share the 32-bit backend
            // for the fixed-point and single-precision ES-only variants.
            let function = if es1 && os == "macos" && !desktop.contains(&host) {
                format!("compat.{id}")
            } else {
                write!(pattern, " if es::{host}::is_loaded()").unwrap();
                format!("es::{host}")
            };
            let call = format!("unsafe {{ {function}({}) }}", params.join(","));
            let result = if cmd.proto.ty == "()" {
                format!("{call}; 0")
            } else {
                format!("({call}) as u64")
            };
            writeln!(out, "{pattern} => {{ {guard}{result} }},").unwrap();
        }
        assert_eq!(
            core.len(),
            if es1 { 144 } else { 246 },
            "{api:?} command coverage"
        );
        out.push_str(if es1 {
            "_ => return self.unsupported_es1(name),\n}"
        } else {
            "_ => return None,\n}"
        });
        std::fs::write(out_dir.join(file), out).unwrap();
    }
    write_hle_index(symbols);
    let mut reads = String::from("match name {");
    for (symbol, words) in stack_reads {
        writeln!(reads, "\"{symbol}\" => {words},").unwrap();
    }
    reads.push_str("_ => 0, }");
    std::fs::write(out_dir.join("gles_stack.rs"), reads).unwrap();
}

// Derive diagnostics from actual string patterns, not from a parallel list
// which can silently drift. Wildcard fallbacks are deliberately not exports.
fn write_hle_index(mut symbols: std::collections::BTreeSet<String>) {
    use syn::{visit::Visit, Expr, Lit, Pat};
    struct Collect<'a> {
        symbols: &'a mut std::collections::BTreeSet<String>,
        constants: std::collections::HashMap<syn::Ident, String>,
        prefix: &'static str,
    }
    impl Collect<'_> {
        fn add(&mut self, pat: &Pat) {
            let name = match pat {
                Pat::Or(or) => {
                    for item in &or.cases {
                        self.add(item);
                    }
                    return;
                }
                Pat::Lit(syn::ExprLit {
                    lit: Lit::Str(s), ..
                }) => s.value(),
                // syn cannot distinguish a bare constant from a new binding.
                // Resolve only unadorned names declared in this source file.
                Pat::Ident(syn::PatIdent {
                    ident,
                    by_ref: None,
                    mutability: None,
                    subpat: None,
                    ..
                }) => {
                    let Some(value) = self.constants.get(ident) else {
                        return;
                    };
                    value.clone()
                }
                _ => return,
            };
            if name.starts_with(self.prefix) {
                self.symbols.insert(if self.prefix == "gl" {
                    format!("_{name}")
                } else {
                    name
                });
            }
        }
    }
    impl<'ast> Visit<'ast> for Collect<'_> {
        fn visit_expr_match(&mut self, m: &'ast syn::ExprMatch) {
            if matches!(m.expr.as_ref(), Expr::Path(p) if p.path.is_ident("name")) {
                for arm in &m.arms {
                    if arm.guard.is_none() {
                        self.add(&arm.pat)
                    }
                }
            }
            syn::visit::visit_expr_match(self, m);
        }
    }
    for (path, methods, prefix) in [
        (
            "src/arm64_session.rs",
            &["dispatch_svc", "dispatch_arm64_openal"][..],
            "_",
        ),
        ("src/arm64_sqlite.rs", &["dispatch_arm64_sqlite"][..], "_"),
        ("src/gles64.rs", &["handle"][..], "gl"),
    ] {
        rerun_if_changed(Path::new(path));
        let file = syn::parse_file(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut collector = Collect {
            symbols: &mut symbols,
            constants: std::collections::HashMap::new(),
            prefix,
        };
        for item in &file.items {
            let syn::Item::Const(c) = item else { continue };
            if let Expr::Lit(syn::ExprLit {
                lit: Lit::Str(s), ..
            }) = c.expr.as_ref()
            {
                collector.constants.insert(c.ident.clone(), s.value());
            }
        }
        for item in file.items {
            let syn::Item::Impl(imp) = item else { continue };
            for member in imp.items {
                let syn::ImplItem::Fn(f) = member else {
                    continue;
                };
                if methods.iter().any(|&m| f.sig.ident == m) {
                    collector.visit_block(&f.block);
                }
            }
        }
    }
    let names: Vec<_> = symbols.into_iter().collect();
    std::fs::write(
        PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("arm64_hle.rs"),
        format!("&{names:?}"),
    )
    .unwrap();
}
