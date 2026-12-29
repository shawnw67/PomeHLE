/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Virtual filesystem, or "guest filesystem".
//!
//! This lets us put files and directories where the guest app expects them to
//! be, without constraining the layout of the host filesystem.
//!
//! Most of the filesystem is frozen at the point of creation and can't be
//! modified. The exception is the writeable parts of the app's sandboxed home
//! directory (`Documents` etc).
//!
//! All files in the guest filesystem must have a corresponding file in the host
//! filesystem. Accessing a file requires traversing the guest filesystem's
//! directory structure to find out the host path. After that point, the
//! underlying file is accessed directly; there is no virtualization of file
//! I/O.
//!
//! Directories only need a corresponding directory in the host filesystem if
//! they are writeable (i.e. if new files can be created in them).
//!
//! See also [crate::paths], which has paths for host files used by PomeHLE.

mod bundle;

#[cfg(target_os = "android")]
pub use bundle::unpack_ipa;
pub use bundle::BundleData;

use crate::paths;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::UNIX_EPOCH;

/// The actual location of a file outside the virtual filesystem, e.g. a host
/// file path.
#[derive(Clone, Debug)]
enum FileLocation {
    /// Path for a normal file. Can be read or written.
    Path(PathBuf),
    /// Name of a resource file bundled with PomeHLE. Read only.
    ResourceFilePath(String),
}

#[derive(Debug)]
pub enum FsError {
    AccessDenied,
    AlreadyExist,
    DirectoryNotEmpty,
    DoesNotExist,
    /// Error occured during host side FS operations.
    IoError(#[allow(dead_code)] std::io::Error),
    InvalidParentDir,
    IsDirectory,
    NonexistentParentDir,
    ReadonlyParentDir,
}

#[derive(Debug)]
pub enum FsNodeType {
    File,
    Directory,
}

#[derive(Clone, Debug)]
enum FsNode {
    File {
        location: FileLocation,
        writeable: bool,
    },
    Directory {
        children: BTreeMap<String, FsNode>,
        writeable: Option<PathBuf>,
    },
}
impl FsNode {
    fn from_host_dir(host_path: &Path, writeable: bool) -> Self {
        let mut children = BTreeMap::new();
        for entry in std::fs::read_dir(host_path).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            let host_path = entry.path();
            let name = entry.file_name().into_string().unwrap();

            // There is no support for symlinks within the virtual filesystem,
            // but symlinks aren't uncommon in app bundles, so we treat a
            // symlink as if it were a copy of the file it points to.
            let kind = if kind.is_symlink() {
                std::fs::metadata(&host_path).unwrap().file_type()
            } else {
                kind
            };

            if kind.is_file() {
                children.insert(
                    name,
                    FsNode::File {
                        location: FileLocation::Path(host_path),
                        writeable,
                    },
                );
            } else if kind.is_dir() {
                children.insert(name, FsNode::from_host_dir(&host_path, writeable));
            } else {
                panic!("{host_path:?} is not a symlink, file or directory");
            }
        }
        FsNode::Directory {
            children,
            writeable: match writeable {
                true => Some(host_path.to_owned()),
                false => None,
            },
        }
    }

    // Convenience methods for constructing the read-only parts of the initial
    // filesystem layout

    fn dir() -> Self {
        FsNode::Directory {
            children: BTreeMap::new(),
            writeable: None,
        }
    }
    fn with_child(mut self, name: &str, child: FsNode) -> Self {
        let FsNode::Directory {
            ref mut children,
            writeable: _,
        } = self
        else {
            panic!();
        };
        assert!(children.insert(String::from(name), child).is_none());
        self
    }
    fn resource_file(name: String) -> Self {
        FsNode::File {
            location: FileLocation::ResourceFilePath(name),
            writeable: false,
        }
    }
}

// Put well-known paths in the guest filesystem here.

/// Path of the applications directory in the guest filesystem.
pub const APPLICATIONS: &GuestPath = GuestPath::new_const("/var/mobile/Applications");

/// Like [Path] but for the virtual filesystem.
#[repr(transparent)]
#[derive(Debug)]
pub struct GuestPath(str);
impl GuestPath {
    const fn new_const(s: &str) -> &GuestPath {
        unsafe { &*(s as *const str as *const GuestPath) }
    }

    pub fn new<S: AsRef<str> + ?Sized>(s: &S) -> &GuestPath {
        unsafe { &*(s.as_ref() as *const str as *const GuestPath) }
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// Join a path component.
    ///
    /// This should use `AsRef<GuestPath>`, but we can't have a blanket
    /// implementation of `AsRef<GuestPath>` for all `AsRef<str>` types, so we
    /// would have to implement it for everything that can derference to `&str`.
    /// It's easier to just use `&str`.
    ///
    /// Warning! This function should only be used for internal PomeHLE
    /// purposes.
    /// For Foundation case, use `[NSString stringByAppendingPathComponent:]`
    pub fn join<P: AsRef<str>>(&self, path: P) -> GuestPathBuf {
        GuestPathBuf::from(format!("{}/{}", self.as_str(), path.as_ref()))
    }

    /// Splits the path into a parent path and a file name.
    pub fn parent_and_file_name(&self) -> Option<(&GuestPath, &str)> {
        // TODO
        assert!(!self.as_str().ends_with('/'));
        // FIXME: this should do the same resolution as `std::path::file_name()`
        let (parent_name, file_name) = self.as_str().rsplit_once('/')?;
        Some((GuestPath::new(parent_name), file_name))
    }

    /// Get the final component of the path.
    pub fn file_name(&self) -> Option<&str> {
        let (_, file_name) = self.parent_and_file_name()?;
        Some(file_name)
    }

    /// Get the parent directory of the path.
    pub fn parent(&self) -> Option<&GuestPath> {
        let (parent_name, _) = self.parent_and_file_name()?;
        Some(parent_name)
    }
}
impl AsRef<GuestPath> for GuestPath {
    fn as_ref(&self) -> &Self {
        self
    }
}
impl AsRef<str> for GuestPath {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}
impl AsRef<GuestPath> for str {
    fn as_ref(&self) -> &GuestPath {
        unsafe { &*(self as *const str as *const GuestPath) }
    }
}
impl ToOwned for GuestPath {
    type Owned = GuestPathBuf;

    fn to_owned(&self) -> GuestPathBuf {
        GuestPathBuf::from(self)
    }
}

/// Like [PathBuf] but for the virtual filesystem.
#[derive(Debug, Clone)]
pub struct GuestPathBuf(String);
impl From<String> for GuestPathBuf {
    fn from(string: String) -> GuestPathBuf {
        GuestPathBuf(string)
    }
}
impl From<&GuestPath> for GuestPathBuf {
    fn from(guest_path: &GuestPath) -> GuestPathBuf {
        guest_path.as_str().to_string().into()
    }
}
impl From<GuestPathBuf> for String {
    fn from(guest_path: GuestPathBuf) -> String {
        guest_path.0
    }
}
impl std::ops::Deref for GuestPathBuf {
    type Target = GuestPath;

    fn deref(&self) -> &GuestPath {
        let s: &str = &self.0;
        s.as_ref()
    }
}
impl AsRef<GuestPath> for GuestPathBuf {
    fn as_ref(&self) -> &GuestPath {
        self
    }
}
impl std::borrow::Borrow<GuestPath> for GuestPathBuf {
    fn borrow(&self) -> &GuestPath {
        self
    }
}

fn apply_path_component<'a>(components: &mut Vec<&'a str>, component: &'a str) {
    match component {
        "" => (),
        "." => (),
        ".." => {
            components.pop();
        }
        _ => components.push(component),
    }
}

/// Resolve a path so that it is absolute and has no `.`, `..` or empty
/// components. The result is a series of zero or more path components forming
/// an absolute path (e.g. `["foo", "bar"]` means `/foo/bar`).
///
/// `relative_to` is the starting point for resolving a relative path, e.g. the
/// current directory. It must be an absolute path. It is optional if `path`
/// is absolute.
pub fn resolve_path<'a>(path: &'a GuestPath, relative_to: Option<&'a GuestPath>) -> Vec<&'a str> {
    log_dbg!("Resolving {:?} relative to {:?}", path, relative_to);

    let mut components = Vec::new();

    if !path.as_str().starts_with('/') {
        let relative_to = relative_to.unwrap().as_str();
        assert!(relative_to.starts_with('/'));
        for component in relative_to.split('/') {
            apply_path_component(&mut components, component);
        }
    }

    for component in path.as_str().split('/') {
        apply_path_component(&mut components, component);
    }

    // iOS frameworks can return canonical /private paths for these trees.
    if let ["private", "var" | "etc" | "tmp", ..] = components.as_slice() {
        components.remove(0);
    }

    log_dbg!("=> {:?}", components);

    components
}

/// Like [std::fs::OpenOptions] but for the guest filesystem.
/// TODO: `create_new`.
#[derive(Debug)]
pub struct GuestOpenOptions {
    read: bool,
    write: bool,
    append: bool,
    create: bool,
    truncate: bool,
    exclusive: bool,
}
impl GuestOpenOptions {
    pub fn new() -> GuestOpenOptions {
        GuestOpenOptions {
            read: false,
            write: false,
            append: false,
            create: false,
            truncate: false,
            exclusive: false,
        }
    }
    pub fn read(&mut self) -> &mut Self {
        self.read = true;
        self
    }
    pub fn write(&mut self) -> &mut Self {
        self.write = true;
        self
    }
    pub fn append(&mut self) -> &mut Self {
        self.append = true;
        self
    }
    pub fn create(&mut self) -> &mut Self {
        self.create = true;
        self
    }
    pub fn truncate(&mut self) -> &mut Self {
        self.truncate = true;
        self
    }
    pub fn exclusive(&mut self) -> &mut Self {
        self.exclusive = true;
        self
    }
}

/// Handles host I/O errors by panicking. This is intended specifically for
/// opening files. The assumption is that the guest filesystem contains all the
/// information needed to tell if opening a file should succeed, so if opening
/// the file nonetheless fails, there's either a bug or the user has done
/// something wrong.
fn handle_open_err<T, E: std::fmt::Display, P: std::fmt::Debug>(
    open_result: Result<T, E>,
    host_path: P,
) -> T {
    match open_result {
        Ok(ok) => ok,
        Err(e) => panic!("Unexpected I/O failure when trying to access real path {host_path:?}: {e}. This might indicate that files needed by PomeHLE are missing, or were moved while it was running."),
    }
}

/// Like [File] but for the guest filesystem.
/// The data in a pipe created with `pipe()`.
#[derive(Debug, Default)]
pub struct PipeBuffer {
    bytes: std::collections::VecDeque<u8>,
    read_handles: usize,
    write_handles: usize,
}

impl PipeBuffer {
    pub(crate) fn new() -> Rc<RefCell<Self>> {
        Default::default()
    }

    /// Whether there are unread bytes (for `poll()` on the read end).
    pub(crate) fn poll_has_data(&self) -> bool {
        !self.bytes.is_empty()
    }

    /// Whether any read end is open (for `poll()` on the write end).
    pub(crate) fn poll_has_readers(&self) -> bool {
        self.read_handles > 0
    }

    /// Whether any write end is open (for `poll()` on the read end).
    pub(crate) fn poll_has_writers(&self) -> bool {
        self.write_handles > 0
    }
}

/// One end of a pipe. The pipe's handle counts follow the lifetime of these,
/// so a reader sees EOF, and a writer `EPIPE`, once the other end is closed.
#[derive(Debug)]
pub struct PipeEnd {
    buffer: Rc<RefCell<PipeBuffer>>,
    reading: bool,
}

impl PipeEnd {
    pub(crate) fn new(buffer: Rc<RefCell<PipeBuffer>>, reading: bool) -> Self {
        let mut pipe = buffer.borrow_mut();
        if reading {
            pipe.read_handles += 1;
        } else {
            pipe.write_handles += 1;
        }
        drop(pipe);
        Self { buffer, reading }
    }
}

impl std::ops::Deref for PipeEnd {
    type Target = RefCell<PipeBuffer>;
    fn deref(&self) -> &Self::Target {
        &self.buffer
    }
}

impl Drop for PipeEnd {
    fn drop(&mut self) {
        let mut pipe = self.buffer.borrow_mut();
        if self.reading {
            pipe.read_handles -= 1;
        } else {
            pipe.write_handles -= 1;
        }
    }
}

#[derive(Debug)]
/// Read-buffered wrapper around a host [`File`].
///
/// Android's `/storage/emulated/0/Android/data` is FUSE-mounted, so thousands
/// of tiny `fread`/`fseek`/`fgetc` calls (e.g. FreeType and gameswf loading
/// fonts/SWF menus) otherwise pay a FUSE round-trip per call. Caching a 64 KiB
/// read window and handling `Start`/`Current` seeks in userspace eliminates
/// almost all syscalls while preserving exact POSIX read/write/seek semantics.
pub struct BufferedHostFile {
    file: File,
    pos: u64,
    os_pos: u64,
    buf_start: u64,
    buf: Vec<u8>,
    buf_invalidated: std::cell::Cell<bool>,
}

impl BufferedHostFile {
    const READ_BUF_SIZE: usize = 64 * 1024;

    pub fn new(file: File) -> Self {
        BufferedHostFile {
            file,
            pos: 0,
            os_pos: 0,
            buf_start: 0,
            buf: Vec::new(),
            buf_invalidated: std::cell::Cell::new(false),
        }
    }

    pub fn sync_all(&self) -> std::io::Result<()> {
        self.file.sync_all()
    }

    pub fn set_len(&self, len: u64) -> std::io::Result<()> {
        self.buf_invalidated.set(true);
        self.file.set_len(len)
    }

    fn clear_if_invalidated(&mut self) {
        if self.buf_invalidated.replace(false) {
            self.buf.clear();
        }
    }
}

impl Read for BufferedHostFile {
    fn read(&mut self, mut dst: &mut [u8]) -> std::io::Result<usize> {
        self.clear_if_invalidated();
        let mut total = 0;
        while !dst.is_empty() {
            let buf_end = self.buf_start.saturating_add(self.buf.len() as u64);
            if self.pos >= self.buf_start && self.pos < buf_end {
                let off = (self.pos - self.buf_start) as usize;
                let n = (self.buf.len() - off).min(dst.len());
                dst[..n].copy_from_slice(&self.buf[off..off + n]);
                self.pos += n as u64;
                total += n;
                dst = &mut dst[n..];
                continue;
            }

            if self.os_pos != self.pos {
                self.file.seek(std::io::SeekFrom::Start(self.pos))?;
                self.os_pos = self.pos;
            }
            if dst.len() >= Self::READ_BUF_SIZE {
                let n = self.file.read(dst)?;
                self.pos += n as u64;
                self.os_pos = self.pos;
                total += n;
                if n == 0 {
                    break;
                }
                dst = &mut dst[n..];
                continue;
            }

            self.buf.resize(Self::READ_BUF_SIZE, 0);
            let n = self.file.read(&mut self.buf)?;
            self.buf.truncate(n);
            self.buf_start = self.pos;
            self.os_pos = self.pos + n as u64;
            if n == 0 {
                break;
            }
            let to_copy = n.min(dst.len());
            dst[..to_copy].copy_from_slice(&self.buf[..to_copy]);
            self.pos += to_copy as u64;
            total += to_copy;
            dst = &mut dst[to_copy..];
        }
        Ok(total)
    }
}

impl Write for BufferedHostFile {
    fn write(&mut self, src: &[u8]) -> std::io::Result<usize> {
        self.buf.clear();
        self.buf_invalidated.set(false);
        if self.os_pos != self.pos {
            self.file.seek(std::io::SeekFrom::Start(self.pos))?;
            self.os_pos = self.pos;
        }
        let n = self.file.write(src)?;
        // Querying stream_position handles O_APPEND accurately where the OS
        // advances the offset to EOF regardless of `self.pos`.
        self.os_pos = self.file.stream_position().unwrap_or(self.pos + n as u64);
        self.pos = self.os_pos;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

impl Seek for BufferedHostFile {
    fn seek(&mut self, seek_from: std::io::SeekFrom) -> std::io::Result<u64> {
        match seek_from {
            std::io::SeekFrom::Start(target) => {
                self.pos = target;
                Ok(target)
            }
            std::io::SeekFrom::Current(delta) => {
                let Some(target) = self.pos.checked_add_signed(delta) else {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "invalid seek to a negative or overflowing position",
                    ));
                };
                self.pos = target;
                Ok(target)
            }
            std::io::SeekFrom::End(delta) => {
                let target = self.file.seek(std::io::SeekFrom::End(delta))?;
                self.os_pos = target;
                self.pos = target;
                Ok(target)
            }
        }
    }
}

#[derive(Debug)]
pub enum GuestFile {
    Directory,
    File(BufferedHostFile),
    ResourceFile(paths::ResourceFile),
    Socket,
    PipeRead(PipeEnd),
    PipeWrite(PipeEnd),
    Urandom,
    DevNull,
    Shared(Rc<RefCell<GuestFile>>),
}

impl GuestFile {
    /// Share one open file description, including its current seek position.
    pub fn share(&mut self) -> Option<GuestFile> {
        if matches!(self, GuestFile::Socket) {
            return None;
        }
        if !matches!(self, GuestFile::Shared(_)) {
            let original = std::mem::replace(self, GuestFile::Directory);
            *self = GuestFile::Shared(Rc::new(RefCell::new(original)));
        }
        match self {
            GuestFile::Shared(file) => Some(GuestFile::Shared(Rc::clone(file))),
            _ => unreachable!(),
        }
    }
    fn from_host_file(file: File) -> GuestFile {
        GuestFile::File(BufferedHostFile::new(file))
    }

    fn from_resource_file(file: paths::ResourceFile) -> GuestFile {
        GuestFile::ResourceFile(file)
    }

    fn from_directory() -> GuestFile {
        GuestFile::Directory
    }

    pub fn sync_all(&self) -> std::io::Result<()> {
        match self {
            GuestFile::Shared(file) => file.borrow().sync_all(),
            GuestFile::File(file) => file.sync_all(),
            GuestFile::ResourceFile(_) => Ok(()),
            GuestFile::Directory => {
                log!("Warning: syncing directory as a guest file.");
                Ok(())
            }
            GuestFile::PipeRead(_)
            | GuestFile::PipeWrite(_)
            | GuestFile::Urandom
            | GuestFile::DevNull => Ok(()),
            GuestFile::Socket => Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "Sync operation not supported on socket",
            )),
        }
    }
    pub fn set_len(&self, len: u64) -> std::io::Result<()> {
        match self {
            GuestFile::Shared(file) => file.borrow().set_len(len),
            GuestFile::File(file) => file.set_len(len),
            GuestFile::ResourceFile(file) => {
                panic!("Attempt to resize a read-only file: {file:?}")
            }
            GuestFile::Directory => panic!("Attempt to resize a directory as a guest file"),
            _ => unimplemented!(),
        }
    }

    pub fn stream_len(&mut self) -> std::io::Result<u64> {
        // TODO: Remove if standard stream_len ever gets stabilized.
        let old_position = self.stream_position()?;
        let len = self.seek(std::io::SeekFrom::End(0))?;
        self.seek(std::io::SeekFrom::Start(old_position))?;
        Ok(len)
    }

    pub fn is_seekable(&self) -> bool {
        // Due to legacy directory iteration support, directories are seekable
        // https://stackoverflow.com/questions/65911066/what-does-lseek-mean-for-a-directory-file-descriptor
        match self {
            GuestFile::Shared(file) => file.borrow().is_seekable(),
            GuestFile::Socket
            | GuestFile::PipeRead(_)
            | GuestFile::PipeWrite(_)
            | GuestFile::Urandom
            | GuestFile::DevNull => false,
            _ => true,
        }
    }

    pub fn is_directory(&self) -> bool {
        match self {
            GuestFile::Shared(file) => file.borrow().is_directory(),
            GuestFile::Directory => true,
            _ => false,
        }
    }
}

impl Read for GuestFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            GuestFile::Shared(file) => file.borrow_mut().read(buf),
            GuestFile::File(file) => file.read(buf),
            GuestFile::ResourceFile(file) => file.get().read(buf),
            GuestFile::PipeRead(pipe) => {
                let mut pipe = pipe.borrow_mut();
                if buf.is_empty() {
                    return Ok(0);
                }
                if pipe.bytes.is_empty() {
                    if pipe.write_handles == 0 {
                        return Ok(0);
                    }
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::WouldBlock,
                        "pipe has no data yet",
                    ));
                }
                let count = buf.len().min(pipe.bytes.len());
                for slot in &mut buf[..count] {
                    *slot = pipe.bytes.pop_front().unwrap();
                }
                Ok(count)
            }
            GuestFile::PipeWrite(_) => Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "attempt to read from the write end of a pipe",
            )),
            GuestFile::Urandom => {
                fill_random_bytes(buf);
                Ok(buf.len())
            }
            GuestFile::DevNull => Ok(0),
            GuestFile::Directory => Err(std::io::Error::new(
                std::io::ErrorKind::IsADirectory,
                "Attempt to read from a directory as a guest file",
            )),
            _ => unimplemented!(),
        }
    }
}

impl Write for GuestFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            GuestFile::Shared(file) => file.borrow_mut().write(buf),
            GuestFile::File(file) => file.write(buf),
            GuestFile::ResourceFile(file) => {
                panic!("Attempt to write to a read-only file: {file:?}")
            }
            GuestFile::PipeRead(_) => Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "attempt to write to the read end of a pipe",
            )),
            GuestFile::PipeWrite(pipe) => {
                let mut pipe = pipe.borrow_mut();
                if pipe.read_handles == 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        "pipe has no readers",
                    ));
                }
                pipe.bytes.extend(buf);
                Ok(buf.len())
            }
            GuestFile::Urandom | GuestFile::DevNull => Ok(buf.len()),
            GuestFile::Directory => panic!("Attempt to write to a directory as a guest file"),
            _ => unimplemented!(),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            GuestFile::Shared(file) => file.borrow_mut().flush(),
            GuestFile::File(file) => file.flush(),
            GuestFile::ResourceFile(file) => {
                panic!("Attempt to flush a read-only file: {file:?}")
            }
            GuestFile::PipeRead(_)
            | GuestFile::PipeWrite(_)
            | GuestFile::Urandom
            | GuestFile::DevNull => Ok(()),
            GuestFile::Directory => panic!("Attempt to flush a directory as a guest file"),
            _ => unimplemented!(),
        }
    }
}

impl Seek for GuestFile {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        match self {
            GuestFile::Shared(file) => file.borrow_mut().seek(pos),
            GuestFile::File(file) => file.seek(pos),
            GuestFile::ResourceFile(file) => file.get().seek(pos),
            GuestFile::Directory => {
                // Note: directories as supposed to be seekable on iOS! https://stackoverflow.com/questions/65911066/what-does-lseek-mean-for-a-directory-file-descriptor
                // As far as I can (f)tell, apps are really not using that
                // properly and returning -1 on fseek/ftell is fine.
                // TODO: implement seeking properly and return "cookie" values
                log!("Warning: Seeking a directory as a guest file!");
                Err(std::io::Error::new(
                    std::io::ErrorKind::IsADirectory,
                    "Attempt to seek a directory as a guest file",
                ))
            }
            GuestFile::PipeRead(_)
            | GuestFile::PipeWrite(_)
            | GuestFile::Urandom
            | GuestFile::DevNull => Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "attempt to seek a non-seekable file",
            )),
            _ => unimplemented!(),
        }
    }
}

fn fill_random_bytes(buf: &mut [u8]) {
    #[cfg(unix)]
    if let Ok(mut file) = File::open("/dev/urandom") {
        if file.read_exact(buf).is_ok() {
            return;
        }
    }
    // Fallback PRNG seeded from `RandomState` if `/dev/urandom` is unavailable.
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut state = RandomState::new().build_hasher().finish() | 1;
    for chunk in buf.chunks_mut(8) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let bytes = state.to_le_bytes();
        chunk.copy_from_slice(&bytes[..chunk.len()]);
    }
}

/// The type that owns the guest filesystem and provides accessors for it.
#[derive(Debug)]
pub struct Fs {
    root: FsNode,
    working_directory: GuestPathBuf,
    home_directory: GuestPathBuf,
    red_alert_bundle: Option<GuestPathBuf>,
}
impl Fs {
    /// Construct a filesystem containing a home directory for the app, its
    /// bundle and documents, and the bundled shared libraries. Returns the new
    /// filesystem and the guest path of the bundle.
    ///
    /// The `bundle_dir_name` argument will be used as the name of the bundle
    /// directory in the guest filesystem, and must end in `.app`.
    /// This allows the host directory for the bundle to be renamed from its
    /// original name without confusing the app. Supposedly Apple does something
    /// similar when executing iOS apps on modern Macs.
    ///
    /// The `bundle_id` argument should be some value that uniquely identifies
    /// the app. This will be used to construct the host path for the app's
    /// sandbox directory, where documents can be stored. A directory will be
    /// created at that path if it does not already exist.
    ///
    /// `read_only_mode` can be used when the app won't actually be run, just
    /// just inspected (e.g. to retrieve display name and icon), so no user data
    /// directories are required and no sandbox directory will be created on the
    /// host.
    pub fn new(
        app_bundle: BundleData,
        bundle_dir_name: String,
        bundle_id: &str,
        read_only_mode: bool,
    ) -> (Fs, GuestPathBuf) {
        const FAKE_UUID: &str = "00000000-0000-0000-0000-000000000000";

        let home_directory = APPLICATIONS.join(FAKE_UUID);
        let working_directory = GuestPathBuf::from("/".to_string());

        let bundle_guest_path = home_directory.join(&bundle_dir_name);

        let directories = ["Documents", "Library", "tmp"];
        let host_path_directories = directories.map(|dir| {
            if !read_only_mode {
                let path = paths::user_data_base_path()
                    .join(paths::SANDBOX_DIR)
                    .join(bundle_id)
                    .join(dir);
                if dir == "tmp" {
                    // We clean temporary directory for current app at startup.
                    // This is no-op if directory doesn't exist.
                    match std::fs::remove_dir_all(&path) {
                        Ok(_) => {}
                        Err(e) => {
                            log_dbg!(
                                "Unable to clean tmp host folder {:?} at startup: {}",
                                path,
                                e
                            );
                        }
                    }
                }
                if let Err(e) = std::fs::create_dir_all(&path) {
                    panic!("Could not create documents directory for app at {path:?}: {e:?}");
                }
                Some(path)
            } else {
                None
            }
        });

        if !read_only_mode {
            // Special case: Some apps may create save files at
            // Library/Preferences at the start, thus presence of that
            // directory is expected
            let path = paths::user_data_base_path()
                .join(paths::SANDBOX_DIR)
                .join(bundle_id)
                .join("Library")
                .join("Preferences");
            if let Err(e) = std::fs::create_dir_all(&path) {
                panic!("Could not create documents sub-directory for app at {path:?}: {e:?}");
            }
            // Some other apps also expect a cache folder to be present.
            // TODO: figure out a way to clean caches
            let path = paths::user_data_base_path()
                .join(paths::SANDBOX_DIR)
                .join(bundle_id)
                .join("Library")
                .join("Caches");
            if let Err(e) = std::fs::create_dir_all(&path) {
                panic!("Could not create cache sub-directory for app at {path:?}: {e:?}");
            }
        }

        // Some Free Software libraries are bundled with PomeHLE.
        use paths::DYLIBS_DIR;
        let mut usr_lib = FsNode::dir()
            .with_child(
                "libgcc_s.1.dylib",
                FsNode::resource_file(format!("{DYLIBS_DIR}/libgcc_s.1.dylib")),
            )
            .with_child(
                // symlink
                "libstdc++.6.dylib",
                FsNode::resource_file(format!("{DYLIBS_DIR}/libstdc++.6.0.9.dylib")),
            )
            .with_child(
                "libstdc++.6.0.9.dylib",
                FsNode::resource_file(format!("{DYLIBS_DIR}/libstdc++.6.0.9.dylib")),
            )
            .with_child(
                "libz.1.2.3.dylib",
                FsNode::resource_file(format!("{DYLIBS_DIR}/libz.1.dylib")),
            )
            .with_child(
                // symlink
                "libz.1.dylib",
                FsNode::resource_file(format!("{DYLIBS_DIR}/libz.1.dylib")),
            )
            .with_child(
                // symlink
                "libz.dylib",
                FsNode::resource_file(format!("{DYLIBS_DIR}/libz.1.dylib")),
            )
            .with_child(
                // symlink
                "libz.1.1.3.dylib",
                FsNode::resource_file(format!("{DYLIBS_DIR}/libz.1.dylib")),
            )
            .with_child(
                "libsqlite3.dylib",
                FsNode::resource_file(format!("{DYLIBS_DIR}/libsqlite3.dylib")),
            )
            .with_child(
                // symlink
                "libsqlite3.0.dylib",
                FsNode::resource_file(format!("{DYLIBS_DIR}/libsqlite3.dylib")),
            )
            .with_child(
                "libxml2.2.dylib",
                FsNode::resource_file(format!("{DYLIBS_DIR}/libxml2.2.dylib")),
            )
            .with_child(
                // symlink
                "libxml2.dylib",
                FsNode::resource_file(format!("{DYLIBS_DIR}/libxml2.2.dylib")),
            )
            .with_child(
                // symlink
                "libxml2.2.7.8.dylib",
                FsNode::resource_file(format!("{DYLIBS_DIR}/libxml2.2.dylib")),
            );
        let libcxx_resource = format!("{DYLIBS_DIR}/libc++.1.dylib");
        // Android's launcher scans bundles before SDLActivity exists.
        if !read_only_mode && paths::ResourceFile::open(&libcxx_resource).is_ok() {
            usr_lib = usr_lib.with_child("libc++.1.dylib", FsNode::resource_file(libcxx_resource));
        }

        let mut app_dir_children = BTreeMap::new();
        let bundle_node = app_bundle.into_fs_node();
        let legacy_gods_bundle = (bundle_id == "com.wiyun.thegods").then(|| bundle_node.clone());
        app_dir_children.insert(bundle_dir_name, bundle_node);
        for (dir, host_path) in directories.iter().zip(host_path_directories.iter()) {
            if let Some(host_path) = host_path {
                app_dir_children.insert(
                    dir.to_string(),
                    FsNode::from_host_dir(host_path, /* writeable: */ true),
                );
            }
        }

        let mut mobile = FsNode::dir().with_child(
            "Applications",
            FsNode::dir().with_child(
                FAKE_UUID,
                FsNode::Directory {
                    children: app_dir_children,
                    writeable: None,
                },
            ),
        );
        if let Some(bundle) = legacy_gods_bundle {
            mobile = mobile.with_child("UDKGame.app", bundle);
        }
        let root = FsNode::dir()
            .with_child("var", FsNode::dir().with_child("mobile", mobile))
            .with_child("usr", FsNode::dir().with_child("lib", usr_lib));

        log_dbg!("Initial filesystem layout: {:#?}", root);

        let fs = Fs {
            root,
            working_directory,
            home_directory,
            red_alert_bundle: (bundle_id == "com.ea.candcra.ipad.inc")
                .then(|| bundle_guest_path.clone()),
        };
        assert!(fs.lookup_node(&bundle_guest_path).is_some());
        (fs, bundle_guest_path)
    }

    /// Create a fake filesystem (see [crate::Environment::new_without_app]).
    pub fn new_fake_fs() -> Fs {
        Fs {
            root: FsNode::dir(),
            working_directory: GuestPathBuf::from(String::new()),
            home_directory: GuestPathBuf::from(String::new()),
            red_alert_bundle: None,
        }
    }

    /// Get the absolute path of the guest app's (sandboxed) home directory.
    pub fn home_directory(&self) -> &GuestPath {
        &self.home_directory
    }

    /// Get the absolute path of the current working directory. The resulting
    /// path may be invalid if the directory was moved or deleted.
    pub fn working_directory(&self) -> &GuestPath {
        &self.working_directory
    }

    /// Attempts to change the working directory.
    pub fn change_working_directory(&mut self, new_path: &GuestPath) -> Result<&GuestPath, ()> {
        let resolved = resolve_path(new_path, Some(&self.working_directory));
        if !matches!(
            self.lookup_node_inner(&resolved),
            Some(FsNode::Directory { .. })
        ) {
            return Err(());
        }
        let new_path = if resolved.is_empty() {
            String::from("/")
        } else {
            let mut new_path = String::with_capacity(resolved.iter().map(|c| c.len() + 1).sum());
            for component in resolved {
                new_path.push('/');
                new_path.push_str(component);
            }
            new_path
        };
        self.working_directory = GuestPathBuf::from(new_path);
        Ok(&self.working_directory)
    }

    /// [Self::lookup_node] with a pre-resolved path.
    fn lookup_node_inner(&self, resolved_path_components: &[&str]) -> Option<&FsNode> {
        let mut node = &self.root;
        for (index, component) in resolved_path_components.iter().enumerate() {
            let FsNode::Directory {
                children,
                writeable: _,
            } = node
            else {
                return None;
            };
            let child_name = Self::bundle_child_name(
                self.red_alert_bundle.as_ref(),
                &resolved_path_components[..index],
                component,
                children,
            );
            node = children.get(child_name.as_ref())?
        }
        Some(node)
    }

    /// Get the node at a given path, if it exists.
    fn lookup_node(&self, path: &GuestPath) -> Option<&FsNode> {
        self.lookup_node_inner(&resolve_path(path, Some(&self.working_directory)))
    }

    /// Get the parent of the node at a given path, if it exists, and return it
    /// together with the final path component. This is an alternative to
    /// [Self::lookup_node] useful when writing to a file, where it might not
    /// exist yet (but its parent directory does).
    fn lookup_parent_node(&mut self, path: &GuestPath) -> Option<(&mut FsNode, String)> {
        let components = resolve_path(path, Some(&self.working_directory));
        let (&final_component, parent_components) = components.split_last()?;

        let mut parent = &mut self.root;
        for (index, &component) in parent_components.iter().enumerate() {
            let FsNode::Directory {
                children,
                writeable: _,
            } = parent
            else {
                return None;
            };
            let name = Self::bundle_child_name(
                self.red_alert_bundle.as_ref(),
                &parent_components[..index],
                component,
                children,
            );
            parent = children.get_mut(name.as_ref())?
        }

        Some((parent, final_component.to_string()))
    }

    fn bundle_child_name<'a>(
        red_alert_bundle: Option<&GuestPathBuf>,
        parents: &[&str],
        name: &'a str,
        children: &BTreeMap<String, FsNode>,
    ) -> std::borrow::Cow<'a, str> {
        if children.contains_key(name) {
            return std::borrow::Cow::Borrowed(name);
        }

        // The iPad release opens menu/menus.bin and menu/menuWaypoints.bin,
        // but its read-only bundle ships both files in Menu/.
        if name == "menu"
            && red_alert_bundle.is_some_and(|path| {
                path.as_str()
                    .trim_start_matches('/')
                    .split('/')
                    .eq(parents.iter().copied())
            })
            && children.contains_key("Menu")
        {
            return std::borrow::Cow::Borrowed("Menu");
        }

        // iOS app bundles live on a case-insensitive filesystem, so games
        // routinely open files with different capitalization than the IPA's
        // zip entries. Android's storage is case-sensitive, so fall back to a
        // unique case-insensitive match when the exact component is missing.
        let lowered = name.to_lowercase();
        let mut matches: Vec<&str> = children
            .keys()
            .map(String::as_str)
            .filter(|key| key.to_lowercase() == lowered)
            .collect();
        if !matches.is_empty() {
            matches.sort_unstable();
            return std::borrow::Cow::Owned(matches[0].to_string());
        }

        std::borrow::Cow::Borrowed(name)
    }

    /// Like [Path::exists] but for the guest filesystem.
    pub fn exists(&self, path: &GuestPath) -> bool {
        self.lookup_node(path).is_some()
    }

    /// Returns access information about the file/directory at the path
    /// (exists, read, write, execute)
    pub fn access(&self, path: &GuestPath) -> (bool, bool, bool, bool) {
        match self.lookup_node(path) {
            None => (false, false, false, false),
            Some(node) => match node {
                FsNode::File {
                    location: _,
                    writeable,
                } => (true, true, *writeable, false),
                FsNode::Directory {
                    children: _,
                    writeable,
                } => (true, true, writeable.is_some(), true),
            },
        }
    }

    /// Like [Path::is_file] but for the guest filesystem.
    pub fn is_file(&self, path: &GuestPath) -> bool {
        matches!(self.lookup_node(path), Some(FsNode::File { .. }))
    }

    /// Returns the name of the bundled resource backing the file at `path`, or
    /// `None` if the file is not resource-backed.
    ///
    /// Multiple guest paths can be aliases of one resource (for example,
    /// `libstdc++.6.dylib` and `libstdc++.6.0.9.dylib`). The returned resource
    /// name identifies the underlying file, so callers can avoid loading the
    /// same resource more than once without keeping a separate alias table.
    pub fn resource_name(&self, path: &GuestPath) -> Option<&str> {
        match self.lookup_node(path)? {
            FsNode::File {
                location: FileLocation::ResourceFilePath(name),
                ..
            } => Some(name.as_str()),
            _ => None,
        }
    }

    /// Like [Path::is_dir] but for the guest dirsystem.
    pub fn is_dir(&self, path: &GuestPath) -> bool {
        matches!(self.lookup_node(path), Some(FsNode::Directory { .. }))
    }

    pub fn modified(&self, path: &GuestPath) -> Result<i64, ()> {
        // TODO: error handling
        let node = self.lookup_node(path).ok_or(())?;
        match node {
            FsNode::File { location, .. } => match location {
                FileLocation::Path(path) => {
                    // TODO: account for the current timezone, here it's in GMT
                    fs::metadata(path)
                        .and_then(|m| m.modified())
                        .map(|t| {
                            t.duration_since(UNIX_EPOCH)
                                .unwrap()
                                .as_secs()
                                .try_into()
                                .unwrap()
                        })
                        .map_err(|_| ())
                }
                _ => unimplemented!(),
            },
            _ => unimplemented!(),
        }
    }

    pub fn size(&self, path: &GuestPath) -> Result<u64, ()> {
        // TODO: error handling
        let node = self.lookup_node(path).ok_or(())?;
        match node {
            FsNode::File { location, .. } => match location {
                FileLocation::Path(path) => {
                    fs::metadata(path).map(|meta| meta.len()).map_err(|_| ())
                }
                _ => unimplemented!(),
            },
            _ => unimplemented!(),
        }
    }

    /// Get an iterator over the names of files/directories in a directory.
    pub fn enumerate<P: AsRef<GuestPath>>(
        &self,
        path: P,
    ) -> Result<impl Iterator<Item = &str>, ()> {
        let Some(FsNode::Directory { children, .. }) = self.lookup_node(path.as_ref()) else {
            return Err(());
        };
        Ok(children.keys().map(|name| name.as_str()))
    }

    /// Similar to [Fs::enumerate], but also returns fs node type.
    pub fn enumerate_with_types<P: AsRef<GuestPath>>(
        &self,
        path: P,
    ) -> Result<impl Iterator<Item = (&str, FsNodeType)>, ()> {
        let Some(FsNode::Directory { children, .. }) = self.lookup_node(path.as_ref()) else {
            return Err(());
        };
        Ok(children.iter().map(|(name, node)| {
            (
                name.as_str(),
                match node {
                    FsNode::File { .. } => FsNodeType::File,
                    FsNode::Directory { .. } => FsNodeType::Directory,
                },
            )
        }))
    }

    /// Recursively list the paths of files/directories in a directory.
    /// The base path (`path`) is not included in the returned paths.
    pub fn enumerate_recursive<P: AsRef<GuestPath>>(
        &self,
        path: P,
    ) -> Result<Vec<GuestPathBuf>, ()> {
        let Some(FsNode::Directory { children, .. }) = self.lookup_node(path.as_ref()) else {
            return Err(());
        };

        let mut paths = Vec::new();
        let mut component_stack: Vec<&str> = Vec::new();
        let mut iterator_stack = vec![children.iter()];

        loop {
            let current_iterator = iterator_stack.last_mut().unwrap();
            if let Some((next_component, next_node)) = current_iterator.next() {
                component_stack.push(next_component);
                paths.push(GuestPathBuf::from(component_stack.join("/")));
                if let FsNode::Directory { children, .. } = next_node {
                    iterator_stack.push(children.iter());
                } else {
                    component_stack.pop();
                }
            } else {
                iterator_stack.pop();
                if component_stack.pop().is_none() {
                    break;
                }
            }
        }
        assert!(component_stack.is_empty() && iterator_stack.is_empty());

        Ok(paths)
    }

    /// Like [std::fs::read] but for the guest filesystem.
    pub fn read<P: AsRef<GuestPath>>(&self, path: P) -> Result<Vec<u8>, ()> {
        let mut file = self.open(path.as_ref())?;
        let mut result = Vec::new();
        file.read_to_end(&mut result).map_err(|_| ())?;
        Ok(result)
    }

    /// PomeHLE ships no fonts: a font file the guest asks for by URL (see
    /// `CTFontDescriptorCopyAttribute`) is the host's, and is served straight
    /// from the host — but only if it is a font PomeHLE has actually loaded,
    /// so nothing else on the host filesystem becomes reachable this way.
    fn host_font_file(path: &GuestPath) -> Option<std::path::PathBuf> {
        let guest_path = path.as_str();
        if !guest_path.starts_with('/') {
            return None;
        }
        if !crate::host_fonts::is_loaded_host_font(guest_path) {
            return None;
        }
        let host_path = std::path::PathBuf::from(guest_path);
        host_path.is_file().then_some(host_path)
    }

    /// Like [std::fs::write] but for the guest filesystem.
    pub fn write<P: AsRef<GuestPath>>(&mut self, path: P, data: &[u8]) -> Result<(), FsError> {
        let mut options = GuestOpenOptions::new();
        options.write().create().truncate();
        self.open_with_options(path, options)?
            .write_all(data)
            .map_err(FsError::IoError)
    }

    /// Like [File::open] but for the guest filesystem.
    #[allow(dead_code)]
    pub fn open<P: AsRef<GuestPath>>(&self, path: P) -> Result<GuestFile, ()> {
        // it would be nice to delegate to self.open_with_options, but
        // currently it wants a mutable reference to self
        if self.lookup_node(path.as_ref()).is_none() {
            if let Some(host_path) = Self::host_font_file(path.as_ref()) {
                let host_file = handle_open_err(File::open(&host_path), &host_path);
                return Ok(GuestFile::from_host_file(host_file));
            }
        }
        let node = self.lookup_node(path.as_ref()).ok_or(())?;
        match node {
            FsNode::File { location, .. } => match location {
                FileLocation::Path(host_path) => {
                    let host_file = handle_open_err(File::open(host_path), host_path);
                    Ok(GuestFile::from_host_file(host_file))
                }
                FileLocation::ResourceFilePath(name) => {
                    let resource_file = handle_open_err(paths::ResourceFile::open(name), name);
                    Ok(GuestFile::from_resource_file(resource_file))
                }
            },
            FsNode::Directory { .. } => Err(()),
        }
    }

    pub fn rename<P: AsRef<GuestPath> + Copy>(&mut self, from: P, to: P) -> Result<(), FsError> {
        let from_node = self
            .lookup_node(from.as_ref())
            .ok_or(FsError::DoesNotExist)?;
        let from_host_path = match from_node {
            FsNode::File {
                location: from_location,
                writeable: from_writeable,
            } => {
                let FileLocation::Path(from_host_path) = from_location else {
                    return Err(FsError::IsDirectory);
                };
                assert!(from_writeable); // TODO: return errno
                                         // TODO: avoid copy?
                from_host_path.clone()
            }
            _ => unimplemented!(),
        };

        if self.lookup_node(to.as_ref()).is_none() {
            // In case target guest node do not exist, we need to create one
            let mut options = GuestOpenOptions::new();
            options.write().create().truncate();
            self.open_with_options(to, options)?;
        }

        let to_node = self.lookup_node(to.as_ref()).unwrap();
        let FsNode::File {
            location: to_location,
            writeable: to_writeable,
        } = to_node
        else {
            return Err(FsError::IsDirectory);
        };
        let FileLocation::Path(to_host_path) = to_location else {
            return Err(FsError::AccessDenied);
        };
        assert!(to_writeable); // TODO: return errno
        let res = fs::rename(from_host_path, to_host_path);
        if res.is_ok() {
            // Remove reference to the old from node
            let (parent_from, component) = self.lookup_parent_node(from.as_ref()).unwrap();
            let FsNode::Directory { children, .. } = parent_from else {
                panic!()
            };
            children.remove(&component).unwrap();
        }
        res.map_err(FsError::IoError)
    }

    /// Like [File::options] but for the guest filesystem.
    pub fn open_with_options<P: AsRef<GuestPath>>(
        &mut self,
        path: P,
        options: GuestOpenOptions,
    ) -> Result<GuestFile, FsError> {
        let GuestOpenOptions {
            read,
            write,
            append,
            create,
            truncate,
            exclusive,
        } = options;
        assert!(!truncate || write || append);

        let path = path.as_ref();
        // Host font files are read-only and live outside the guest tree.
        if read && !write && !append && !create && !truncate && self.lookup_node(path).is_none() {
            if let Some(host_path) = Self::host_font_file(path) {
                let host_file = handle_open_err(File::open(&host_path), &host_path);
                return Ok(GuestFile::from_host_file(host_file));
            }
        }

        let (parent_node, new_filename) =
            self.lookup_parent_node(path).ok_or(FsError::DoesNotExist)?;
        let FsNode::Directory {
            children,
            writeable: dir_host_path,
        } = parent_node
        else {
            return Err(FsError::NonexistentParentDir);
        };

        // Open an existing file if possible
        if let Some(existing_file) = children.get(&new_filename) {
            if create && exclusive {
                // TODO: This should also return an error if the last
                // component is a symlink, but the FS currently doesn't
                // have symlinks
                return Err(FsError::AlreadyExist);
            }
            match existing_file {
                &FsNode::File {
                    ref location,
                    writeable,
                } => {
                    if !writeable && (append || write) {
                        log!("Warning: attempt to write to read-only file {:?}", path);
                        return Err(FsError::AccessDenied);
                    }
                    match location {
                        FileLocation::Path(host_path) => {
                            let file = handle_open_err(
                                File::options()
                                    .read(read)
                                    .write(write)
                                    .append(append)
                                    .create(false)
                                    .truncate(truncate)
                                    .open(host_path),
                                host_path,
                            );
                            return Ok(GuestFile::from_host_file(file));
                        }
                        FileLocation::ResourceFilePath(name) => {
                            assert!(!(writeable || append || write));
                            let resource_file =
                                handle_open_err(paths::ResourceFile::open(name), name);
                            return Ok(GuestFile::from_resource_file(resource_file));
                        }
                    }
                }
                FsNode::Directory { .. } => {
                    if write {
                        return Err(FsError::IsDirectory);
                    } else {
                        return Ok(GuestFile::from_directory());
                    }
                }
            }
        };

        // Create a new file otherwise
        if !create {
            return Err(FsError::DoesNotExist);
        }

        let Some(dir_host_path) = dir_host_path else {
            log!(
                "Warning: attempt to create file at path {:?}, but directory is read-only",
                path
            );
            return Err(FsError::AccessDenied);
        };

        for c in new_filename.chars() {
            if std::path::is_separator(c) {
                panic!("Attempt to create file at path {path:?}, but filename contains path separator character {c:?}!");
            }
        }

        let host_path = dir_host_path.join(&new_filename);

        // POSIX allows O_RDONLY|O_CREAT: create an empty file, then open it
        // read-only. Rust's OpenOptions rejects create without write/append,
        // so create the file separately in that case.
        if create && !write && !append {
            handle_open_err(
                File::options().write(true).create(true).open(&host_path),
                &host_path,
            );
        }

        let file = handle_open_err(
            File::options()
                .read(read)
                .write(write)
                .append(append)
                .create(create && (write || append))
                .truncate(truncate)
                .open(&host_path),
            &host_path,
        );
        log_dbg!(
            "Created file at path {:?} (host path: {:?})",
            path,
            host_path
        );
        children.insert(
            new_filename,
            FsNode::File {
                location: FileLocation::Path(host_path),
                writeable: true,
            },
        );
        Ok(GuestFile::from_host_file(file))
    }

    /// Removes a file or a directory. If the node is a directory, it must be
    /// empty.
    pub fn remove<P: AsRef<GuestPath>>(&mut self, path: P) -> Result<(), FsError> {
        let path = path.as_ref();

        let (parent_node, node_name) = self
            .lookup_parent_node(path)
            .ok_or(FsError::NonexistentParentDir)?;

        // Parent directory is not a directory
        let FsNode::Directory {
            children,
            writeable: dir_writeable,
        } = parent_node
        else {
            return Err(FsError::InvalidParentDir);
        };

        if !dir_writeable.is_some() {
            log!("Warning: attempt to delete file or directroy at path {:?}, but parent directory is read-only", path);
            return Err(FsError::ReadonlyParentDir);
        };

        let Some(node) = children.get(&node_name) else {
            // There is no file/directory with this name
            return Err(FsError::DoesNotExist);
        };

        match node {
            FsNode::File {
                location,
                writeable,
            } => {
                // Read-only files can't be removed. (This is probably not
                // correct, but it is safer for now.)
                if !writeable {
                    return Err(FsError::AccessDenied);
                }

                let host_path = match location {
                    FileLocation::Path(host_path) => host_path,
                    FileLocation::ResourceFilePath(_) => panic!(),
                };

                handle_open_err(std::fs::remove_file(host_path), host_path);
                log_dbg!(
                    "Deleted file at path {:?} (host path: {:?})",
                    path,
                    host_path
                );
            }
            FsNode::Directory {
                children,
                writeable,
            } => {
                // Directory is not empty
                if !children.is_empty() {
                    return Err(FsError::DirectoryNotEmpty);
                }
                // Read-only directories can't be removed. (This is probably not
                // correct, but it is safer for now.)
                let Some(host_path) = writeable else {
                    return Err(FsError::AccessDenied);
                };

                handle_open_err(std::fs::remove_dir(host_path), host_path);
                log_dbg!(
                    "Deleted directory at path {:?} (host path: {:?})",
                    path,
                    host_path
                );
            }
        }

        children.remove(&node_name).unwrap();

        Ok(())
    }

    /// Like [std::fs::create_dir_all] but for the guest filesystem.
    pub fn create_dir_all<P: AsRef<GuestPath>>(&mut self, path: P) -> Result<(), FsError> {
        let path = path.as_ref();
        assert!(path.as_str().starts_with('/'));
        // TODO: use GuestPathBuf push() once implemented
        let mut tmp_vec = vec![""];
        let components = resolve_path(path, None);
        for component in components {
            tmp_vec.push(component);
            let res = self.create_dir(GuestPathBuf::from(tmp_vec.join("/")));
            match res {
                Ok(_) | Err(FsError::AlreadyExist) => {}
                _ => return res,
            }
        }
        Ok(())
    }

    /// Like [std::fs::create_dir] but for the guest filesystem.
    pub fn create_dir<P: AsRef<GuestPath>>(&mut self, path: P) -> Result<(), FsError> {
        let path = path.as_ref();

        let (parent_node, new_dir_name) = self
            .lookup_parent_node(path)
            .ok_or(FsError::NonexistentParentDir)?;

        // Parent directory is not a directory
        let FsNode::Directory {
            children,
            writeable: dir_host_path,
        } = parent_node
        else {
            return Err(FsError::InvalidParentDir);
        };

        // There's already a file/directory with this name
        if children.contains_key(&new_dir_name) {
            return Err(FsError::AlreadyExist);
        }

        let Some(dir_host_path) = dir_host_path else {
            log!("Warning: attempt to create directory at path {:?}, but parent directory is read-only", path);
            return Err(FsError::ReadonlyParentDir);
        };

        for c in new_dir_name.chars() {
            if std::path::is_separator(c) {
                panic!("Attempt to create directory at path {path:?}, but directory name contains path separator character {c:?}!");
            }
        }

        let host_path = dir_host_path.join(&new_dir_name);

        handle_open_err(std::fs::create_dir(&host_path), &host_path);
        log_dbg!(
            "Created directory at path {:?} (host path: {:?})",
            path,
            host_path
        );
        children.insert(
            new_dir_name,
            FsNode::Directory {
                children: BTreeMap::new(),
                writeable: Some(host_path),
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod resource_name_tests {
    use super::*;

    fn fs_with_lib(lib: FsNode) -> Fs {
        Fs {
            root: FsNode::dir().with_child("usr", FsNode::dir().with_child("lib", lib)),
            working_directory: GuestPathBuf::from("/".to_string()),
            home_directory: GuestPathBuf::from("/".to_string()),
            red_alert_bundle: None,
        }
    }

    #[test]
    fn aliases_share_one_resource_identity() {
        let fs = fs_with_lib(
            FsNode::dir()
                .with_child(
                    "libstdc++.6.dylib",
                    FsNode::resource_file("/res/libstdc++.6.0.9.dylib".to_string()),
                )
                .with_child(
                    "libstdc++.6.0.9.dylib",
                    FsNode::resource_file("/res/libstdc++.6.0.9.dylib".to_string()),
                ),
        );

        let alias = fs.resource_name(GuestPath::new("/usr/lib/libstdc++.6.dylib"));
        let canonical = fs.resource_name(GuestPath::new("/usr/lib/libstdc++.6.0.9.dylib"));

        assert_eq!(alias, Some("/res/libstdc++.6.0.9.dylib"));
        assert_eq!(alias, canonical);
    }
}

#[cfg(test)]
mod directory_order_tests {
    use super::*;

    #[test]
    fn enumerate_directory_names_in_sorted_order() {
        let fonts = FsNode::dir()
            .with_child(
                "HelveticaNeueLTStd-MdCn.ttf",
                FsNode::resource_file("/res/Helvetica.ttf".to_string()),
            )
            .with_child(
                "GBYenRound-Bold.ttf",
                FsNode::resource_file("/res/GBYenRound.ttf".to_string()),
            )
            .with_child(
                "AsiaDinaru-EA-Euro.ttf",
                FsNode::resource_file("/res/AsiaDinaru.ttf".to_string()),
            )
            .with_child(
                "FIFA09_JA_PSP.ttf",
                FsNode::resource_file("/res/FIFA09.ttf".to_string()),
            );
        let fs = Fs {
            root: FsNode::dir().with_child("fonts", fonts),
            working_directory: GuestPathBuf::from("/".to_string()),
            home_directory: GuestPathBuf::from("/".to_string()),
            red_alert_bundle: None,
        };

        let names: Vec<&str> = fs.enumerate(GuestPath::new("/fonts")).unwrap().collect();
        assert_eq!(
            names,
            vec![
                "AsiaDinaru-EA-Euro.ttf",
                "FIFA09_JA_PSP.ttf",
                "GBYenRound-Bold.ttf",
                "HelveticaNeueLTStd-MdCn.ttf",
            ]
        );
    }

    #[test]
    fn buffered_host_file_read_seek_write_and_truncate() {
        let dir = std::env::temp_dir().join(format!(
            "pomehle_buffered_host_file_test_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("sample.bin");
        let payload: Vec<u8> = (0..150_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &payload).unwrap();

        let raw = File::options().read(true).write(true).open(&path).unwrap();
        let mut f = BufferedHostFile::new(raw);

        // Sequential small reads across buffer boundary.
        let mut out = vec![0u8; 4096];
        f.read_exact(&mut out).unwrap();
        assert_eq!(&out[..], &payload[..4096]);

        // Backward seek inside buffered window.
        assert_eq!(f.seek(std::io::SeekFrom::Start(123)).unwrap(), 123);
        let mut tiny = [0u8; 16];
        f.read_exact(&mut tiny).unwrap();
        assert_eq!(&tiny[..], &payload[123..139]);

        // Negative seek fails cleanly.
        assert!(f.seek(std::io::SeekFrom::Current(-1000)).is_err());

        // Write invalidates read buffer and updates contents.
        assert_eq!(f.seek(std::io::SeekFrom::Start(200)).unwrap(), 200);
        f.write_all(&[0xde, 0xad, 0xbe, 0xef]).unwrap();
        assert_eq!(f.seek(std::io::SeekFrom::Start(200)).unwrap(), 200);
        let mut check = [0u8; 4];
        f.read_exact(&mut check).unwrap();
        assert_eq!(check, [0xde, 0xad, 0xbe, 0xef]);

        // SeekFrom::End and set_len invalidation.
        assert_eq!(
            f.seek(std::io::SeekFrom::End(-4)).unwrap(),
            payload.len() as u64 - 4
        );
        f.read_exact(&mut check).unwrap();
        assert_eq!(&check[..], &payload[payload.len() - 4..]);

        f.set_len(204).unwrap();
        assert_eq!(f.seek(std::io::SeekFrom::End(0)).unwrap(), 204);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn buffered_host_file_never_short_reads_across_buffer_boundary() {
        let dir = std::env::temp_dir().join(format!(
            "pomehle_buffered_host_file_short_read_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("vfs.bin");
        let payload: Vec<u8> = (0..220_000u32).map(|i| ((i * 31) % 251) as u8).collect();
        std::fs::write(&path, &payload).unwrap();

        let raw = File::open(&path).unwrap();
        let mut f = BufferedHostFile::new(raw);

        // Prime the 64 KiB read buffer with a small header read.
        let mut header = [0u8; 100];
        assert_eq!(f.read(&mut header).unwrap(), 100);
        assert_eq!(&header[..], &payload[..100]);

        // A single POSIX read() crossing the 64 KiB buffer boundary must return
        // the full requested length (not a short read stopping at 64 KiB).
        let mut big = vec![0u8; 100 * 1024];
        assert_eq!(f.read(&mut big).unwrap(), 100 * 1024);
        assert_eq!(&big[..], &payload[100..100 + 100 * 1024]);

        // A medium read straddling the end of a freshly populated buffer must
        // also return the full requested length in one read() call.
        assert_eq!(f.seek(std::io::SeekFrom::Start(0)).unwrap(), 0);
        assert_eq!(f.read(&mut header).unwrap(), 100);
        assert_eq!(f.seek(std::io::SeekFrom::Start(65_000)).unwrap(), 65_000);
        let mut medium = vec![0u8; 10_000];
        assert_eq!(f.read(&mut medium).unwrap(), 10_000);
        assert_eq!(&medium[..], &payload[65_000..75_000]);

        // Reading past EOF returns all remaining bytes cleanly.
        assert_eq!(
            f.seek(std::io::SeekFrom::Start(payload.len() as u64 - 50))
                .unwrap(),
            payload.len() as u64 - 50
        );
        let mut tail = [0u8; 100];
        assert_eq!(f.read(&mut tail).unwrap(), 50);
        assert_eq!(&tail[..50], &payload[payload.len() - 50..]);
        assert_eq!(f.read(&mut tail).unwrap(), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
