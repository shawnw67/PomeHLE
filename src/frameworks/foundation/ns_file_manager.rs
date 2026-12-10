/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSFileManager` etc.

use super::{ns_array, ns_string, NSInteger, NSUInteger};
use crate::dyld::{export_c_func, ConstantExports, FunctionExports, HostConstant};
use crate::frameworks::foundation::ns_error::{NSCocoaErrorDomain, NSFileReadNoSuchFileError};
use crate::frameworks::foundation::ns_string::get_static_str;
use crate::fs::{Fs, FsError, GuestPath, GuestPathBuf};
use crate::mem::{ConstPtr, MutPtr, Ptr};
use crate::objc::NSZonePtr;
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, ClassExports, HostObject,
};
use crate::Environment;

type NSSearchPathDirectory = NSUInteger;
const NSApplicationDirectory: NSSearchPathDirectory = 1;
const NSLibraryDirectory: NSSearchPathDirectory = 5;
const NSDocumentDirectory: NSSearchPathDirectory = 9;
const NSCachesDirectory: NSSearchPathDirectory = 13;
const NSApplicationSupportDirectory: NSSearchPathDirectory = 14;
const NSAllApplicationsDirectory: NSSearchPathDirectory = 100;
const NSAllLibrariesDirectory: NSSearchPathDirectory = 101;

type NSSearchPathDomainMask = NSUInteger;
const NSUserDomainMask: NSSearchPathDomainMask = 1;

pub const NSFileModificationDate: &str = "NSFileModificationDate";
pub const NSFileSize: &str = "NSFileSize";
const NSFileSystemFreeSize: &str = "NSFileSystemFreeSize";
pub const NSFileType: &str = "NSFileType";
pub const NSFileTypeDirectory: &str = "NSFileTypeDirectory";
pub const NSFileTypeRegular: &str = "NSFileTypeRegular";

pub const CONSTANTS: ConstantExports = &[
    (
        "_NSFileModificationDate",
        HostConstant::NSString(NSFileModificationDate),
    ),
    ("_NSFileSize", HostConstant::NSString(NSFileSize)),
    (
        "_NSFileSystemFreeSize",
        HostConstant::NSString(NSFileSystemFreeSize),
    ),
    (
        "_NSFileSystemSize",
        HostConstant::NSString("NSFileSystemSize"),
    ),
    ("_NSFileType", HostConstant::NSString(NSFileType)),
    (
        "_NSFileTypeDirectory",
        HostConstant::NSString(NSFileTypeDirectory),
    ),
    (
        "_NSFileTypeRegular",
        HostConstant::NSString(NSFileTypeRegular),
    ),
    (
        "_NSFileCreationDate",
        HostConstant::NSString("NSFileCreationDate"),
    ),
    (
        "_NSFilePosixPermissions",
        HostConstant::NSString("NSFilePosixPermissions"),
    ),
    (
        "_NSFileOwnerAccountName",
        HostConstant::NSString("NSFileOwnerAccountName"),
    ),
    (
        "_NSFileGroupOwnerAccountName",
        HostConstant::NSString("NSFileGroupOwnerAccountName"),
    ),
    (
        "_NSFileReferenceCount",
        HostConstant::NSString("NSFileReferenceCount"),
    ),
    (
        "_NSFileDeviceIdentifier",
        HostConstant::NSString("NSFileDeviceIdentifier"),
    ),
    (
        "_NSFileExtensionHidden",
        HostConstant::NSString("NSFileExtensionHidden"),
    ),
    (
        "_NSFileImmutable",
        HostConstant::NSString("NSFileImmutable"),
    ),
    (
        "_NSFileAppendOnly",
        HostConstant::NSString("NSFileAppendOnly"),
    ),
    ("_NSFileBusy", HostConstant::NSString("NSFileBusy")),
    (
        "_NSFileProtectionKey",
        HostConstant::NSString("NSFileProtectionKey"),
    ),
    (
        "_NSFileProtectionNone",
        HostConstant::NSString("NSFileProtectionNone"),
    ),
    (
        "_NSFileProtectionComplete",
        HostConstant::NSString("NSFileProtectionComplete"),
    ),
    (
        "_NSFileProtectionCompleteUnlessOpen",
        HostConstant::NSString("NSFileProtectionCompleteUnlessOpen"),
    ),
    (
        "_NSFileProtectionCompleteUntilFirstUserAuthentication",
        HostConstant::NSString("NSFileProtectionCompleteUntilFirstUserAuthentication"),
    ),
];

fn NSSearchPathForDirectoriesInDomains(
    env: &mut Environment,
    directory: NSSearchPathDirectory,
    domain_mask: NSSearchPathDomainMask,
    expand_tilde: bool,
) -> id {
    // TODO: other domains not implemented; return the user-domain path
    // whenever NSUserDomainMask is included (e.g. NSAllDomainsMask).
    if (domain_mask & NSUserDomainMask) == 0 {
        let empty = ns_array::from_vec(env, Vec::new());
        return autorelease(env, empty);
    }
    assert!(expand_tilde);

    let dir = match directory {
        NSApplicationDirectory | NSAllApplicationsDirectory => {
            // This might not actually be correct. I haven't bothered to
            // test it because I can't think of a good reason an iPhone OS app
            // would have to request this;
            // Wolfenstein 3D requests it but never uses it.
            GuestPath::new(crate::fs::APPLICATIONS).to_owned()
        }
        NSDocumentDirectory => env.fs.home_directory().join("Documents"),
        NSLibraryDirectory | NSAllLibrariesDirectory => env.fs.home_directory().join("Library"),
        NSCachesDirectory => env.fs.home_directory().join("Library").join("Caches"),
        NSApplicationSupportDirectory => env
            .fs
            .home_directory()
            .join("Library")
            .join("Application Support"),
        _ => todo!("NSSearchPathDirectory {}", directory),
    };
    let dir = ns_string::from_rust_string(env, String::from(dir));
    let dir_list = ns_array::from_vec(env, vec![dir]);
    autorelease(env, dir_list)
}

fn NSHomeDirectory(env: &mut Environment) -> id {
    let dir = env.fs.home_directory();
    let dir = ns_string::from_rust_string(env, String::from(dir.as_str()));
    autorelease(env, dir)
}

/// Check [crate::fs::Fs::new] for more info for
/// how temporary folder is setup on startup
fn NSTemporaryDirectory(env: &mut Environment) -> id {
    let dir = env.fs.home_directory().join("tmp");
    let dir = ns_string::from_rust_string(env, String::from(dir.as_str()));
    autorelease(env, dir)
}

fn NSAllocateObject(
    env: &mut Environment,
    class: id,
    extra_bytes: NSUInteger,
    _zone: NSZonePtr,
) -> id {
    if extra_bytes > 0 {
        log!(
            "Warning: NSAllocateObject called with extra_bytes={}, which is currently unhandled!",
            extra_bytes
        );
    }

    msg![env; class alloc]
}

fn NSDeallocateObject(env: &mut Environment, object: id) {
    if !object.is_null() {
        release(env, object);
    }
}

fn NSFullUserName(_env: &mut Environment) -> id {
    // Return a default full user name
    let full_name = ns_string::from_rust_string(_env, String::from("PomeHLE User"));
    autorelease(_env, full_name)
}

fn NSOpenStepRootDirectory(_env: &mut Environment) -> id {
    // Return root directory
    nil // Not typically used on iOS
}

fn NSUserName(_env: &mut Environment) -> id {
    // Return a default username
    let username = ns_string::from_rust_string(_env, String::from("PomeHLE_user"));
    autorelease(_env, username)
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(NSHomeDirectory()),
    export_c_func!(NSTemporaryDirectory()),
    export_c_func!(NSSearchPathForDirectoriesInDomains(_, _, _)),
    export_c_func!(NSAllocateObject(_, _, _)),
    export_c_func!(NSDeallocateObject(_)),
    export_c_func!(NSFullUserName()),
    export_c_func!(NSOpenStepRootDirectory()),
    export_c_func!(NSUserName()),
];

#[derive(Default)]
pub struct State {
    default_manager: Option<id>,
}

struct NSDirectoryEnumeratorHostObject {
    iterator: std::vec::IntoIter<GuestPathBuf>,
    returns_urls: bool,
}
impl HostObject for NSDirectoryEnumeratorHostObject {}

fn copy_item(fs: &mut Fs, src: &GuestPath, dst: &GuestPath) -> Result<(), NSInteger> {
    if !fs.exists(src) {
        return Err(NSFileReadNoSuchFileError);
    }
    if fs.exists(dst) {
        return Err(516); // NSFileWriteFileExistsError
    }
    if fs.is_dir(src) {
        let src_components = crate::fs::resolve_path(src, Some(fs.working_directory()));
        let dst_components = crate::fs::resolve_path(dst, Some(fs.working_directory()));
        if dst_components.starts_with(&src_components) {
            return Err(512); // NSFileWriteUnknownError: can't copy into itself.
        }
        let paths = fs.enumerate_recursive(src).map_err(|_| 256)?;
        fs.create_dir(dst).map_err(|_| 512)?;
        for relative in paths {
            let src = src.join(relative.as_str());
            let dst = dst.join(relative.as_str());
            if fs.is_dir(&src) {
                fs.create_dir(&dst).map_err(|_| 512)?;
            } else {
                let data = fs.read(&src).map_err(|_| 256)?;
                fs.write(&dst, &data).map_err(|_| 512)?;
            }
        }
    } else {
        let data = fs.read(src).map_err(|_| 256)?;
        fs.write(dst, &data).map_err(|_| 512)?;
    }
    Ok(())
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSFileManager: NSObject

+ (id)defaultManager {
    if let Some(existing) = env.framework_state.foundation.ns_file_manager.default_manager {
        existing
    } else {
        let new: id = msg![env; this new];
        env.framework_state.foundation.ns_file_manager.default_manager = Some(new);
        new
    }
}

// No iCloud account or ubiquity containers are available to guest apps.
- (id)URLForUbiquityContainerIdentifier:(id)_identifier {
    nil
}

- (id)URLsForDirectory:(NSSearchPathDirectory)directory
             inDomains:(NSSearchPathDomainMask)domains {
    if domains & NSUserDomainMask == 0 {
        return msg_class![env; NSArray array];
    }
    let paths = NSSearchPathForDirectoriesInDomains(env, directory, NSUserDomainMask, true);
    let count: NSUInteger = msg![env; paths count];
    let mut urls = Vec::with_capacity(count as usize);
    for index in 0..count {
        let path: id = msg![env; paths objectAtIndex:index];
        let url: id = msg_class![env; NSURL fileURLWithPath:path];
        crate::objc::retain(env, url);
        urls.push(url);
    }
    let urls = ns_array::from_vec(env, urls);
    autorelease(env, urls)
}

- (id)URLForDirectory:(NSSearchPathDirectory)directory
             inDomain:(NSSearchPathDomainMask)domain
    appropriateForURL:(id)_url
               create:(bool)should_create
                error:(MutPtr<id>)error {
    let urls: id = msg![env; this URLsForDirectory:directory inDomains:domain];
    let count: NSUInteger = msg![env; urls count];
    if count == 0 {
        if !error.is_null() {
            env.mem.write(error, nil);
        }
        return nil;
    }
    let url: id = msg![env; urls objectAtIndex:0u32];
    if should_create {
        let _: bool = msg![env; this createDirectoryAtURL:url
                              withIntermediateDirectories:true
                                               attributes:nil
                                                    error:error];
    }
    url
}

- (id)currentDirectoryPath {
    ns_string::from_rust_string(env, env.fs.working_directory().as_str().to_string())
}

- (bool)changeCurrentDirectoryPath:(id)path {
    let path = ns_string::to_rust_string(env, path); // TODO: avoid copy
    let path = GuestPath::new(&path);
    match env.fs.change_working_directory(path) {
        Ok(_) => true,
        Err(()) => false
    }
}

- (bool)fileExistsAtPath:(id)path { // NSString*
    let res_exists = if path == nil {
        false
    } else {
        let path = ns_string::to_rust_string(env, path); // TODO: avoid copy
        // fileExistsAtPath: will return true for directories
        // hence Fs::exists() rather than Fs::is_file() is appropriate.
        env.fs.exists(GuestPath::new(&path))
    };
    log_dbg!("[(NSFileManager*) {:?} fileExistsAtPath:{:?}] => {}", this, path, res_exists);
    res_exists
}

- (bool)fileExistsAtPath:(id)path // NSString*
             isDirectory:(MutPtr<bool>)is_dir {
    let (res_exists, res_is_dir) = if path == nil {
        (false, false)
    } else {
        // TODO: mutualize with fileExistsAtPath:
        let path = ns_string::to_rust_string(env, path); // TODO: avoid copy
        let guest_path = GuestPath::new(&path);
        (env.fs.exists(guest_path), !env.fs.is_file(guest_path))
    };

    if !is_dir.is_null() {
        env.mem.write(is_dir, res_is_dir);
    }

    log_dbg!("[(NSFileManager*) {:?} fileExistsAtPath:{:?} isDirectory:{:?}] => {}", this, path, res_is_dir, res_exists);
    res_exists
}

- (bool)createFileAtPath:(id)path // NSString*
                contents:(id)data // NSData*
              attributes:(id)attributes { // NSDictionary*
    if attributes != nil {
        log_dbg!(
            "TODO: [(NSFileManager *){:?} createFileAtPath:contents:attributes:] ignoring attributes {:?}",
            this,
            attributes
        );
    }
    if data == nil {
        let empty: id = msg_class![env; NSData new];
        let res: bool = msg![env; empty writeToFile:path atomically:false];
        release(env, empty);
        res
    } else {
        msg![env; data writeToFile:path atomically:false]
    }
}

- (bool)removeItemAtPath:(id)path // NSString*
                   error:(MutPtr<id>)out_error { // NSError**
    // TODO: call delegate
    let path = ns_string::to_rust_string(env, path); // TODO: avoid copy
    match remove_item_recursive(&mut env.fs, GuestPath::new(&path)) {
        Ok(()) => {
            if !out_error.is_null() {
                env.mem.write(out_error, nil);
            }
            true
        }
        Err(err) => {
            log_dbg!(
                "[(NSFileManager *){:?} removeItemAtPath:{:?} error:] failed: {:?}",
                this,
                path,
                err
            );
            if !out_error.is_null() {
                let code = match err {
                    FsError::DoesNotExist => NSFileReadNoSuchFileError,
                    _ => 512, // NSFileWriteUnknownError
                };
                let domain = get_static_str(env, NSCocoaErrorDomain);
                let error: id = msg_class![env; NSError errorWithDomain:domain code:code userInfo:nil];
                env.mem.write(out_error, error);
            }
            false
        }
    }
}

- (bool)moveItemAtPath:(id)path // NSString*
                toPath:(id)toPath // NSString*
                 error:(MutPtr<id>)error { // NSError**
    // TODO: call delegate
    let path = ns_string::to_rust_string(env, path); // TODO: avoid copy
    let toPath = ns_string::to_rust_string(env, toPath); // TODO: avoid copy
    match env.fs.rename(GuestPath::new(&path), GuestPath::new(&toPath)) {
        Ok(()) => {
            if !error.is_null() {
                env.mem.write(error, nil);
            }
            true
        }
        Err(err) => {
            log_dbg!(
                "[(NSFileManager *){:?} moveItemAtPath:{:?} toPath:{:?} error:] failed: {:?}",
                this,
                path,
                toPath,
                err
            );
            if !error.is_null() {
                let code = match err {
                    FsError::DoesNotExist => NSFileReadNoSuchFileError,
                    _ => 512, // NSFileWriteUnknownError
                };
                let domain = get_static_str(env, NSCocoaErrorDomain);
                let ns_error: id = msg_class![env; NSError errorWithDomain:domain code:code userInfo:nil];
                env.mem.write(error, ns_error);
            }
            false
        }
    }
}

- (bool)createDirectoryAtPath:(id)path // NSString *
                   attributes:(id)attributes { // NSDictionary*
    let error: MutPtr<id> = Ptr::null();
    msg![env; this createDirectoryAtPath:path
             withIntermediateDirectories:false
                              attributes:attributes
                                   error:error]
}

- (bool)createDirectoryAtPath:(id)path // NSString *
  withIntermediateDirectories:(bool)with_intermediates
                   attributes:(id)attributes // NSDictionary*
                        error:(MutPtr<id>)error { // NSError**
    if attributes != nil {
        log!(
            "TODO: createDirectoryAtPath:withIntermediateDirectories:attributes:error: ignoring attributes {:?}",
            attributes
        );
    }

    let path_str = ns_string::to_rust_string(env, path); // TODO: avoid copy
    let res = if with_intermediates {
        env.fs.create_dir_all(GuestPath::new(&path_str))
    } else {
        env.fs.create_dir(GuestPath::new(&path_str))
    };
    match res {
        Ok(()) => {
            log_dbg!("createDirectoryAtPath {} => true", path_str);
            true
        }
        Err(err) => {
            if !error.is_null() {
                env.mem.write(error, nil);
            }
            log!(
                "Warning: createDirectoryAtPath {} failed with {:?}, returning false",
                path_str,
                err,
            );
            false
        }
    }
}

- (bool)createDirectoryAtURL:(id)url // NSURL *
 withIntermediateDirectories:(bool)with_intermediates
                  attributes:(id)attributes // NSDictionary *
                       error:(MutPtr<id>)error { // NSError **
    if url == nil {
        if !error.is_null() {
            env.mem.write(error, nil);
        }
        return false;
    }
    let path: id = msg![env; url path];
    msg![env; this createDirectoryAtPath:path
             withIntermediateDirectories:with_intermediates
                              attributes:attributes
                                   error:error]
}

- (bool)removeItemAtURL:(id)url // NSURL *
                  error:(MutPtr<id>)error { // NSError **
    if url == nil {
        if !error.is_null() {
            env.mem.write(error, nil);
        }
        return false;
    }
    let path: id = msg![env; url path];
    msg![env; this removeItemAtPath:path error:error]
}

- (bool)moveItemAtURL:(id)src_url // NSURL *
                toURL:(id)dst_url // NSURL *
                error:(MutPtr<id>)error { // NSError **
    if src_url == nil || dst_url == nil {
        if !error.is_null() {
            env.mem.write(error, nil);
        }
        return false;
    }
    let src: id = msg![env; src_url path];
    let dst: id = msg![env; dst_url path];
    msg![env; this moveItemAtPath:src toPath:dst error:error]
}

- (bool)copyItemAtURL:(id)src_url // NSURL *
                toURL:(id)dst_url // NSURL *
                error:(MutPtr<id>)error { // NSError **
    if src_url == nil || dst_url == nil {
        if !error.is_null() {
            env.mem.write(error, nil);
        }
        return false;
    }
    let src: id = msg![env; src_url path];
    let dst: id = msg![env; dst_url path];
    msg![env; this copyItemAtPath:src toPath:dst error:error]
}

- (id)contentsOfDirectoryAtURL:(id)url // NSURL *
    includingPropertiesForKeys:(id)_keys // NSArray *
                       options:(NSUInteger)_mask
                         error:(MutPtr<id>)error { // NSError **
    if url == nil {
        if !error.is_null() {
            env.mem.write(error, nil);
        }
        return nil;
    }
    let dir_path: id = msg![env; url path];
    let names: id = msg![env; this contentsOfDirectoryAtPath:dir_path error:error];
    if names == nil {
        return nil;
    }
    let count: NSUInteger = msg![env; names count];
    let mut urls = Vec::with_capacity(count as usize);
    for i in 0..count {
        let name: id = msg![env; names objectAtIndex:i];
        let full_path: id = msg![env; dir_path stringByAppendingPathComponent:name];
        let item_url: id = msg_class![env; NSURL fileURLWithPath:full_path];
        crate::objc::retain(env, item_url);
        urls.push(item_url);
    }
    let array = ns_array::from_vec(env, urls);
    autorelease(env, array)
}

- (id)enumeratorAtPath:(id)path { // NSString*
    let path = ns_string::to_rust_string(env, path); // TODO: avoid copy
    let Ok(paths) = env.fs.enumerate_recursive(GuestPath::new(&path)) else {
        return nil;
    };
    let host_object = Box::new(NSDirectoryEnumeratorHostObject {
        iterator: paths.into_iter(),
        returns_urls: false,
    });
    let class = env.objc.get_known_class("NSDirectoryEnumerator", &mut env.mem);
    let enumerator = env.objc.alloc_object(class, host_object, &mut env.mem);
    autorelease(env, enumerator)
}

- (id)enumeratorAtURL:(id)url // NSURL*
includingPropertiesForKeys:(id)_keys // NSArray*
              options:(NSUInteger)mask
         errorHandler:(id)_handler { // block
    if url == nil {
        return nil;
    }
    let dir_path: id = msg![env; url path];
    if dir_path == nil {
        return nil;
    }
    let dir_str = ns_string::to_rust_string(env, dir_path).into_owned();
    let base = GuestPath::new(&dir_str);
    // NSDirectoryEnumerationSkipsSubdirectoryDescendants = 1 << 0
    // NSDirectoryEnumerationSkipsHiddenFiles = 1 << 2
    let skip_descendants = (mask & 1) != 0;
    let skip_hidden = (mask & 4) != 0;
    let rel_paths: Vec<GuestPathBuf> = if skip_descendants {
        let Ok(iter) = env.fs.enumerate(base) else {
            return nil;
        };
        iter.map(|s| GuestPathBuf::from(s.to_string())).collect()
    } else {
        let Ok(paths) = env.fs.enumerate_recursive(base) else {
            return nil;
        };
        paths
    };
    let full_paths: Vec<GuestPathBuf> = rel_paths
        .into_iter()
        .filter(|rel| {
            !skip_hidden
                || !rel
                    .file_name()
                    .is_some_and(|name| name.starts_with('.'))
        })
        .map(|rel| base.join(rel.as_str()))
        .collect();
    let host_object = Box::new(NSDirectoryEnumeratorHostObject {
        iterator: full_paths.into_iter(),
        returns_urls: true,
    });
    let class = env.objc.get_known_class("NSDirectoryEnumerator", &mut env.mem);
    let enumerator = env.objc.alloc_object(class, host_object, &mut env.mem);
    autorelease(env, enumerator)
}

- (id)directoryContentsAtPath:(id)path /* NSString* */ { // NSArray*
    let path = ns_string::to_rust_string(env, path); // TODO: avoid copy
    let Ok(paths) = env.fs.enumerate(GuestPath::new(&path)) else {
        return nil;
    };
    let paths: Vec<GuestPathBuf> = paths
        .map(|path| GuestPathBuf::from(GuestPath::new(path)))
        .collect();
    log_dbg!("directoryContentsAtPath {}: {:?}", path, paths);
    let path_strings = paths
        .iter()
        .map(|name| ns_string::from_rust_string(env, name.as_str().to_string()))
        .collect();
    let res = ns_array::from_vec(env, path_strings);
    autorelease(env, res)
}

- (id)contentsOfDirectoryAtPath:(id)path /* NSString* */
                          error:(MutPtr<id>)error { // NSError**
    let contents: id = msg![env; this directoryContentsAtPath:path];
    if contents == nil && !error.is_null() {
        env.mem.write(error, nil);
    }
    contents
}

- (id)subpathsAtPath:(id)path { // NSString*
    if path == nil {
        return nil;
    }
    let path = ns_string::to_rust_string(env, path);
    let Ok(paths) = env.fs.enumerate_recursive(GuestPath::new(&path)) else {
        return nil;
    };
    let path_strings = paths
        .into_iter()
        .map(|name| ns_string::from_rust_string(env, name.as_str().to_string()))
        .collect();
    let res = ns_array::from_vec(env, path_strings);
    autorelease(env, res)
}

- (id)subpathsOfDirectoryAtPath:(id)path
                          error:(MutPtr<id>)error {
    let subpaths: id = msg![env; this subpathsAtPath:path];
    if subpaths == nil && !error.is_null() {
        env.mem.write(error, nil);
    }
    subpaths
}

- (bool)isReadableFileAtPath:(id)path { // NSString*
    let (_, readable, _, _) = {
        let path = ns_string::to_rust_string(env, path); // TODO: avoid copy
        env.fs.access(GuestPath::new(&path))
    };
    readable
}

- (bool)isWritableFileAtPath:(id)path { // NSString*
    let (_, _, writable, _) = {
        let path = ns_string::to_rust_string(env, path); // TODO: avoid copy
        env.fs.access(GuestPath::new(&path))
    };
    writable
}

- (bool)isDeletableFileAtPath:(id)path { // NSString*
    let is_file = {
        let path = ns_string::to_rust_string(env, path); // TODO: avoid copy
        env.fs.is_file(GuestPath::new(&path))
    };

    if is_file {
        return msg![env; this isWritableFileAtPath:path];
    }

    let directory_enumerator: id = msg![env; this enumeratorAtPath:path];

    let mut is_deletable = true;
    loop {
        let path: id = msg![env; directory_enumerator nextObject];
        if path == nil {
            break;
        }
        let is_path_deletable: bool = msg![env; this isDeletableFileAtPath:path];
        is_deletable &= is_path_deletable;
        if !is_deletable {
            break;
        }
    }
    is_deletable
}

- (id)contentsAtPath:(id)path { // NSString *
    if path == nil {
        return nil;
    }
    let path_str = ns_string::to_rust_string(env, path);
    if path_str.is_empty() {
        return nil;
    }
    // TODO: return nil if path is directory
    msg_class![env; NSData dataWithContentsOfFile:path]
}

- (bool)copyItemAtPath:(id)src // NSString*
                toPath:(id)dst // NSString*
                 error:(MutPtr<id>)error { // NSError**
    let src = ns_string::to_rust_string(env, src);
    let dst = ns_string::to_rust_string(env, dst);
    match copy_item(&mut env.fs, GuestPath::new(src.as_ref()), GuestPath::new(dst.as_ref())) {
        Ok(()) => true,
        Err(code) => {
            log!("copyItemAtPath {} toPath {} failed with Cocoa error {}", src, dst, code);
            if !error.is_null() {
                let domain = get_static_str(env, NSCocoaErrorDomain);
                let value = msg_class![env; NSError errorWithDomain:domain code:code userInfo:nil];
                env.mem.write(error, value);
            }
            false
        }
    }
}

- (ConstPtr<u8>)fileSystemRepresentationWithPath:(id)path { // NSString*
    let length: NSUInteger = msg![env; path length];
    assert!(length > 0);
    // TODO: throw an exception if conversion fails
    msg![env; path UTF8String]
}

- (id)stringWithFileSystemRepresentation:(ConstPtr<u8>)bytes
                                  length:(NSUInteger)length {
    if bytes.is_null() {
        return nil;
    }
    let bytes = env.mem.bytes_at(bytes, length);
    let Ok(path) = std::str::from_utf8(bytes) else {
        return nil;
    };
    let path = ns_string::from_rust_string(env, path.to_owned());
    autorelease(env, path)
}

- (id)fileAttributesAtPath:(id)path // NSString *
              traverseLink:(bool)traverse {
    // TODO: other attributes
    log_once!("Warning: NSFileManager fileAttributesAtPath:traverseLink: returns only NSFileType, NSFileModificationDate and NSFileSize attributes!");

    let path = ns_string::to_rust_string(env, path); // TODO: avoid copy
    // TODO: traverse link
    log_dbg!("[(NSFileManager *){:?} fileAttributesAtPath:{} traverse:{}]", this, path, traverse);
    let guest_path = GuestPath::new(&path);

    file_attributes_common(env, guest_path)
}

- (id)attributesOfItemAtPath:(id)path // NSString *
                       error:(MutPtr<id>)error { // NSError **
    // TODO: other attributes
    log_once!("Warning: NSFileManager attributesOfItemAtPath:error: returns only NSFileType, NSFileModificationDate and NSFileSize attributes!");

    let path = ns_string::to_rust_string(env, path); // TODO: avoid copy
    // TODO: traverse link
    log_dbg!("[(NSFileManager *){:?} attributesOfItemAtPath:{} error:{:?}]", this, path, error);
    let guest_path = GuestPath::new(&path);

    let attrs = file_attributes_common(env, guest_path);
    if !error.is_null() {
        if attrs == nil {
            let domain = get_static_str(env, NSCocoaErrorDomain);
            let ns_error: id = msg_class![env; NSError errorWithDomain:domain
                                                                  code:NSFileReadNoSuchFileError
                                                              userInfo:nil];
            env.mem.write(error, ns_error);
        } else {
            env.mem.write(error, nil);
        }
    }
    attrs
}

- (bool)setAttributes:(id)_attributes
         ofItemAtPath:(id)path
                error:(MutPtr<id>)error {
    // Setting file attributes (e.g. NSFileProtectionKey) is not fully
    // supported, so report success if the item exists.
    let exists: bool = msg![env; this fileExistsAtPath:path];
    if !exists {
        if !error.is_null() {
            let domain = get_static_str(env, NSCocoaErrorDomain);
            let ns_error: id = msg_class![env; NSError errorWithDomain:domain
                                                                  code:NSFileReadNoSuchFileError
                                                              userInfo:nil];
            env.mem.write(error, ns_error);
        }
        false
    } else {
        if !error.is_null() {
            env.mem.write(error, nil);
        }
        true
    }
}

- (id)fileSystemAttributesAtPath:(id)path // NSString *
{
    // Deprecated since iPhone OS 2.0, but Inotia 2 (and probably other old
    // Com2uS/Cocos games) still call it to check free disk space before
    // saving. It's the same information as
    // attributesOfFileSystemForPath:error:, which never fails.
    log_once!("Warning: NSFileManager fileSystemAttributesAtPath: is deprecated; forwarding to attributesOfFileSystemForPath:error:");
    let error: MutPtr<id> = MutPtr::null();
    msg![env; this attributesOfFileSystemForPath:path error:error]
}

- (id)attributesOfFileSystemForPath:(id)_path
                              error:(MutPtr<id>)error {
    // TODO: other attributes
    log_once!("Warning: NSFileManager attributesOfFileSystemForPath:error: returns only NSFileSystemFreeSize and NSFileSystemSize attributes!");

    // This never fails.
    if !error.is_null() {
        env.mem.write(error, nil);
    }

    let dict = msg_class![env; NSMutableDictionary new];

    // Reporting about 1GB of free space should be enough. It's deliberately
    // not a round number: Inotia 2 only keeps the bits in 0x8fffffff, so
    // exactly 1GiB (0x40000000) made it say there's no free space.
    // TODO: unify with `statfs`
    // TODO: account for path
    let size: u64 = 1000 * 1024 * 1024;
    let size_num: id = msg_class![env; NSNumber numberWithUnsignedLongLong:size];

    let fs_free_size_key = get_static_str(env, NSFileSystemFreeSize);
    () = msg![env; dict setObject:size_num forKey:fs_free_size_key];
    // Some apps check the free space against the total too.
    let total_size: u64 = 16 * 1000 * 1000 * 1000;
    let total_size_num: id = msg_class![env; NSNumber numberWithUnsignedLongLong:total_size];
    let fs_size_key = get_static_str(env, "NSFileSystemSize");
    () = msg![env; dict setObject:total_size_num forKey:fs_size_key];

    let dict_imm = msg![env; dict copy];
    release(env, dict);
    autorelease(env, dict_imm)
}

@end

@implementation NSDirectoryEnumerator: NSEnumerator

- (id)nextObject {
    let host_obj = env.objc.borrow_mut::<NSDirectoryEnumeratorHostObject>(this);
    let returns_urls = host_obj.returns_urls;
    let Some(s) = host_obj.iterator.next() else {
        return nil;
    };
    let ns_path = ns_string::from_rust_string(env, String::from(s));
    let ns_path = autorelease(env, ns_path);
    if returns_urls {
        msg_class![env; NSURL fileURLWithPath:ns_path]
    } else {
        ns_path
    }
}

@end

};

/// Recursively removes a file or directory (matching Cocoa's
/// `-[NSFileManager removeItemAtPath:error:]`).
fn remove_item_recursive(fs: &mut Fs, path: &GuestPath) -> Result<(), FsError> {
    if fs.is_dir(path) {
        let entries: Vec<String> = fs
            .enumerate(path)
            .map_err(|()| FsError::DoesNotExist)?
            .map(String::from)
            .collect();
        for entry in entries {
            let child = path.join(entry);
            remove_item_recursive(fs, &child)?;
        }
    }
    fs.remove(path)
}

/// Helper function for `fileAttributesAtPath:traverseLink:` and
/// `attributesOfItemAtPath:error:`
fn file_attributes_common(env: &mut Environment, guest_path: &GuestPath) -> id {
    if !env.fs.exists(guest_path) {
        log!(
            "file_attributes_common() called with file that does not exist: {:?}, Returning nil",
            guest_path
        );
        return nil;
    }

    // TODO: support more attributes
    let unix_timestamp: f64 = env.fs.modified(guest_path).unwrap() as f64;
    let unix_ref_date: id = msg_class![env; NSDate dateWithTimeIntervalSince1970:0f64];
    let unix_date: id =
        msg_class![env; NSDate dateWithTimeInterval:unix_timestamp sinceDate:unix_ref_date];

    let size = env.fs.size(guest_path).unwrap();
    let size_num: id = msg_class![env; NSNumber numberWithUnsignedLongLong:size];

    let dict = msg_class![env; NSMutableDictionary new];

    let modif_date_key = get_static_str(env, NSFileModificationDate);
    () = msg![env; dict setObject:unix_date forKey:modif_date_key];

    let size_key = get_static_str(env, NSFileSize);
    () = msg![env; dict setObject:size_num forKey:size_key];

    let file_type_key = get_static_str(env, NSFileType);
    // TODO: other types
    if env.fs.is_file(guest_path) {
        let file_type_regular = get_static_str(env, NSFileTypeRegular);
        () = msg![env; dict setObject:file_type_regular forKey:file_type_key];
    } else if env.fs.is_dir(guest_path) {
        let file_type_directory = get_static_str(env, NSFileTypeDirectory);
        () = msg![env; dict setObject:file_type_directory forKey:file_type_key];
    }

    let dict_imm = msg![env; dict copy];
    release(env, dict);
    autorelease(env, dict_imm)
}
