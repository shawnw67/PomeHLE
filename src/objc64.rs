/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#![allow(dead_code)]
//! Experimental 64-bit Objective-C runtime for the ARM64 path.
//!
//! The existing `src/objc/` runtime is built around 32-bit `id`/`Class`
//! pointers and 32-bit structure layouts. This module is deliberately
//! separate: `objc_object`/`class_t` are 64-bit, `isa` is a plain 64-bit
//! pointer (no arm64e PAC masking yet), and message dispatch uses x0/x1 as the
//! Apple ARM64 ABI requires.
//!
//! Scope of this layer:
//! - parse 64-bit ObjC metadata out of a loaded image (`__objc_classlist`),
//! - build in-memory class objects for HLE classes (NSObject etc.),
//! - resolve `_OBJC_CLASS_$_Foo` / `_OBJC_METACLASS_$_Foo` symbols so dyld can
//!   write real class pointers instead of trampolines,
//! - dispatch `objc_msgSend` to native methods, walking the superclass chain,
//! - report guest-implemented methods as an explicit blocker instead of
//!   pretending to call them.
//!
//! `objc_msgSendSuper2` is supported for instance methods, which is what
//! clang emits for `[super ...]` in the 64-bit ABI.
//!
//! Not implemented: ivars, properties, protocols, categories, tagged
//! pointers, arm64e PAC, autorelease pools with real lifetime semantics.

mod builtins;
pub(crate) mod eagl;
#[cfg(test)]
pub(crate) mod fidelity_eagl;

use crate::image::Image;
use crate::mach_o64::LoadedImage64;
use crate::mem64::Mem64;
use crate::xml64::XmlDocument;
use std::collections::{BTreeMap, HashMap};

/// Class objects and instances live here: above app `__TEXT`
/// (0x1_0000_0000), below the trampoline arena (0x5_0000_0000).
pub const OBJC64_ARENA_BASE: u64 = 0x6_0000_0000;
const OBJC64_ARENA_SIZE: u64 = 16 * 1024 * 1024;
const DEFAULT_INSTANCE_SIZE: u64 = 16;

#[derive(Debug, Clone)]
pub struct Method64 {
    pub name: String,
    pub types: String,
    pub imp: u64,
}

#[derive(Debug, Clone)]
struct GuestMethodRef {
    /// Address of the class (or metaclass) that owns the method list entry.
    owner: u64,
    /// Whether `owner` is a metaclass (i.e. the method lives in class_methods).
    class_method: bool,
    selector: String,
}

/// Preserve image order and duplicate selectors. Index slots, not IMPs:
/// replacing or exchanging implementations must be visible immediately.
#[derive(Debug, Default)]
struct MethodList {
    entries: Vec<Method64>,
    first: std::sync::OnceLock<HashMap<String, usize>>,
}

impl MethodList {
    fn push(&mut self, method: Method64) {
        if let Some(index) = self.first.get_mut() {
            index
                .entry(method.name.clone())
                .or_insert(self.entries.len());
        }
        self.entries.push(method);
    }

    fn position(&self, selector: &str) -> Option<usize> {
        if self.entries.len() < 16 {
            return self.entries.iter().position(|m| m.name == selector);
        }
        let index = self.first.get_or_init(|| {
            let mut index = HashMap::with_capacity(self.entries.len());
            for (i, method) in self.entries.iter().enumerate() {
                index.entry(method.name.clone()).or_insert(i);
            }
            index
        });
        index.get(selector).copied()
    }

    fn get(&self, selector: &str) -> Option<&Method64> {
        Some(&self.entries[self.position(selector)?])
    }

    fn guest_imp(&self, selector: &str) -> Option<u64> {
        let i = self.position(selector)?;
        // Zero IMPs are native placeholders. A duplicate may have guest code.
        self.entries[i..]
            .iter()
            .find(|m| m.imp != 0 && m.name == selector)
            .map(|m| m.imp)
    }
}

impl From<Vec<Method64>> for MethodList {
    fn from(entries: Vec<Method64>) -> Self {
        Self {
            entries,
            ..Self::default()
        }
    }
}

#[derive(Debug)]
pub struct Class64 {
    pub name: String,
    /// Guest address of the `class_t`.
    pub address: u64,
    /// Guest address of the metaclass.
    pub metaclass: u64,
    /// Guest address of the superclass `class_t`, if any.
    pub superclass: Option<u64>,
    instance_methods: MethodList,
    class_methods: MethodList,
    pub instance_size: u64,
    /// The `instanceStart` recorded in `class_ro_t`, i.e. the superclass
    /// size the linker saw when it laid out this class's own ivars.
    pub instance_start: u64,
    /// Guest addresses of this class's 32-bit ivar offset variables. The
    /// non-fragile ABI fixes these up at runtime in `realize_class_layout`.
    pub ivar_offsets: Vec<u64>,
    /// True for a class the image imports but neither the image nor the host
    /// implements. All messages to it return nil, like a faked 32-bit class.
    pub is_stub: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeMethod {
    Alloc,
    New,
    Init,
    Release,
    Retain,
    Autorelease,
    Dealloc,
    Drain,
    SelfMethod,
    ClassMethod,
    InitWithFrame,
    SetFrame,
    AddSubview,
    RemoveFromSuperview,
    LayerClass,
    MakeKeyAndVisible,
    SharedApplication,
    SetDelegate,
    GetDelegate,
    Layer,
    ViewWindow,
    Noop,
    EaglInitWithApi,
    EaglInitWithGroup,
    EaglSharegroup,
    EaglGetApi,
    EaglSetCurrent,
    EaglCurrent,
    EaglRenderbufferStorage,
    EaglPresent,
    ScreenMain,
    ScreenScreens,
    ScreenMaxFps,
    DisplayLinkCreate,
    DisplayLinkAddToRunLoop,
    DisplayLinkRemoveFromRunLoop,
    DisplayLinkInvalidate,
    DisplayLinkSetPaused,
    DisplayLinkPaused,
    DisplayLinkSetPreferredFps,
    DisplayLinkPreferredFps,
    DisplayLinkSetFrameInterval,
    DisplayLinkFrameInterval,
    TimerScheduled,
    StringWithUtf8,
    StringInitUtf8,
    StringWithContents,
    StringWithContentsUrl,
    StringInitContentsUrl,
    RunLoopCurrent,
    StringPathExtension,
    StringDeleteExtension,
    StringLastPath,
    StringDeleteLastPath,
    StringAppendExtension,
    StringFormat,
    StringInitFormat,
    StringInitBytes,
    StringInitString,
    StringGetBytes,
    StringLength,
    StringFloatValue,
    StringDoubleValue,
    StringUtf8Ptr,
    StringEquals,
    StringAppendPath,
    StringAppend,
    StringAppendFormat,
    StringAppendTo,
    StringAppendFormatTo,
    StringSet,
    StringInsertAt,
    StringStandardizingPath,
    StringCopy,
    StringDescription,
    NumberBool,
    NumberU32,
    NumberU64,
    NumberInt,
    NumberBoolValue,
    NumberU64Value,
    NumberIntValue,
    NumberFloatValue,
    NumberDoubleValue,
    NumberDescription,
    NumberCompare,
    NumberIsEqual,
    NumberInitU32,
    NumberInitU64,
    NumberInitInt,
    DictWithObjects,
    DictWithObjectsArrays,
    DictAddEntries,
    DictCopy,
    DictSetValues,
    DictWithDictionary,
    DictSetSafe,
    DefaultsRepresentation,
    DictEmpty,
    DictWithContentsOfFile,
    DictGet,
    DictSet,
    DictRemove,
    DictRemoveAll,
    DictCount,
    DictFileSize,
    DictAllKeys,
    ArrayEmpty,
    ArrayWithContentsOfFile,
    ArrayCopy,
    ArrayCount,
    ArrayObjectAt,
    ArrayAdd,
    ArrayLastObject,
    ArrayRemoveLastObject,
    ArrayRemoveAll,
    ArrayRemoveAtIndex,
    ArrayRemoveObject,
    ArrayInsertAtIndex,
    ArrayReplaceAtIndex,
    ArrayIndexOfObject,
    ArrayExchange,
    ArrayAddObjectsFromArray,
    ArrayRemoveObjectsInArray,
    ArrayFirstObject,
    BundleMain,
    BundlePath,
    BundleResourcePath,
    BundleLocalizedString,
    DefaultsStandard,
    DefaultsGet,
    DefaultsBool,
    DefaultsInteger,
    DefaultsSet,
    DefaultsRegister,
    DefaultsSync,
    DeviceCurrent,
    DeviceSystemVersion,
    DeviceModel,
    ReturnZero,
    NotificationCenter,
    NotificationAdd,
    NotificationRemove,
    FileManager,
    ProcessInfo,
    ProcessIdentifier,
    ProcessPhysicalMemory,
    ProcessEnvironment,
    ProcessArguments,
    ProcessName,
    FileExists,
    FileExistsIsDirectory,
    FileIsReadable,
    FileIsWritable,
    FileIsDeletable,
    FileContents,
    FileAttributes,
    FileCreateDirectory,
    HandleOpen { read: bool, write: bool },
    HandleRead,
    HandleWrite,
    HandleSeek,
    HandleEnd,
    HandleOffset,
    HandleTruncate,
    HandleClose,
    HandleSync,
    UrlWithString,
    UrlFile,
    DateNow,
    DateInterval,
    DateWithTimeIntervalSinceNow,
    DateWithTimeIntervalSince1970,
    TimeIntervalSinceDate,
    RespondsToSelector,
    InstancesRespondToSelector,
    KeyedUnarchive,
    KeyedArchive,
    Null,
    Zero,
    StringHasPrefix,
    StringEmpty,
    StringInitEmpty,
    StringPercentEncoded,
    StringComponents,
    StringCompare,
    StringReplace,
    UrlHost,
    UrlCheckResourceIsReachable,
    ViewSetHidden,
    ViewIsHidden,
    View,
    SetView,
    LoadNib,
    PostNotification,
    SetInteger,
    SetRootViewController,
    CurrentLocale,
    DataWithData,
    DataEmpty,
    DataWithLength,
    DataMutableBytes,
    DataSetLength,
    DataWithBytesLength,
    DataAppendBytes,
    DataAppendData,
    MainThread,
    InitWithDictionary,
    KeyWindow,
    Windows,
    ApplicationDelegate,
    InfoDictionary,
    IsSubclass,
    IsKindOfClass,
    StatusBarOrientation,
    ShouldAutorotate,
    SystemName,
    LocaleIdentifier,
    LocalePreferredLanguages,
    LocaleObjectForKey,
    BundlePreferredLocalizations,
    BundleMatchLanguages,
    BundleLocalizations,
    ThreadCurrent,
    DateFormatterStringFromDate,
    JsonIsValidObject,
    JsonDataWithObject,
    ObjectEnumerator,
    KeyEnumerator,
    NextObject,
    FastEnumerate,
    DataWithContents,
    DataWithUrl,
    DataLength,
    DataBytes,
    DataGetAllBytes,
    DataGetBytes,
    DataGetBytesRange,
    DataWriteToFile,
    FileRemoveItem,
    StringDataUsingEncoding,
    Hash,
    ContainsObject,
    CreateFile,
    StringIntValue,
    StringCharacterAtIndex,
    StringSubstringFromIndex,
    ImageWithContents,
    ScannerWithString,
    ScannerScanUpToString,
    ScannerScanString,
    ScannerScanUpToCharacters,
    ScannerScanCharacters,
    ScannerScanFloat,
    ScannerScanDouble,
    ScannerScanInt,
    ScannerScanInteger,
    ScannerScanHexInt,
    ScannerIsAtEnd,
    ScannerSetCharactersToBeSkipped,
    ScannerCharactersToBeSkipped,
    ScannerSetScanLocation,
    ScannerScanLocation,
    CharacterSetWhitespaceAndNewline,
    CharacterSetWhitespace,
    CharacterSetNewline,
    CharacterSetLetter,
    CharacterSetWithCharactersInString,
    CharacterSetWithRange,
    CharacterSetCharacterIsMember,
    FontName,
    FontPointSize,
    SetWithObjects,
    SetAddObject,
    SetRemoveObject,
    StringSubstringToIndex,
    StringSubstringWithRange,
    StringWithCharactersLength,
    StringCanBeConverted,
    StringMutableCopy,
    StringReplaceCharactersInRange,
    StringDeleteCharactersInRange,
    Lock,
    Unlock,
    TryLock,
    ImageWithCgImage,
    ImageCgImage,
    ImageSize,
    XmlInit,
    XmlRoot,
    XmlAttributes,
    XmlChildCount,
    XmlChildAt,
    XmlChildren,
    XmlElementsForName,
    XmlAttributeForName,
    XmlName,
    XmlStringValue,
    XmlKind,
    SetCount,
    SetAnyObject,
    SetAllObjects,
    SetContainsObject,
    EventAllTouches,
    TouchPhase,
    TouchTapCount,
    TouchView,
    One,
    ConformsToProtocol,
    StringLengthOfBytes,
    StringWithCStringEncoding,
    StringWithString,
    StringLowercase,
    StringUppercase,
    StringGetCString,
    ThreadIsMainThread,
    DeviceSetBatteryMonitoring,
    DeviceIsBatteryMonitoring,
    DeviceBatteryState,
    UuidNew,
    UuidString,
    TimeZoneLocal,
    TimeZoneName,
    DictInitWithObjectsForKeys,
    DictInitWithDictionary,
    CharSetIsSupersetOfSet,
    DictWithObjectForKey,
    DateDistantPast,
    DateIntervalSinceReferenceDate,
    DateCopy,
    ColorWithRGBA,
    OperationQueueMain,
    NotificationAddObserverBlock,
    StringTrimCharactersInSet,
    ApplicationState,
    ArrayObjectAtIndexedSubscript,
    ArrayWithArray,
    ArrayWithObjectsCount,
    ArrayEnumerateUsingBlock,
    StringInitDataEncoding,
    ThreadDictionary,
    FileManagerContentsOfURL,
    TextFieldGetText,
    TextFieldSetText,
    TextFieldGetPlaceholder,
    TextFieldSetPlaceholder,
    TextFieldGetDelegate,
    TextFieldSetDelegate,
    TextFieldIsEditing,
    TextFieldIsFirstResponder,
    TextFieldCanBecomeFirstResponder,
    TextFieldBecomeFirstResponder,
    TextFieldResignFirstResponder,
    TextFieldInsertText,
    TextFieldDeleteBackward,
    TextFieldAddTarget,
    TextFieldRemoveTarget,
    AlertViewInit,
    AlertViewGetDelegate,
    AlertViewSetDelegate,
    AlertViewGetTitle,
    AlertViewSetTitle,
    AlertViewGetMessage,
    AlertViewSetMessage,
    AlertViewAddButton,
    AlertViewButtonTitleAtIndex,
    AlertViewNumberOfButtons,
    AlertViewGetCancelButtonIndex,
    AlertViewSetCancelButtonIndex,
    AlertViewFirstOtherButtonIndex,
    AlertViewIsVisible,
    TextFieldBoolGetter,
    TextFieldGetSecure,
    TextFieldSetSecure,
    TextFieldNoopSetter,
    AudioSessionSharedInstance,
    AudioSessionSampleRate,
    AudioSessionPreferredSampleRate,
    AudioSessionOutputLatency,
    AudioSessionIOBufferDuration,
    AudioSessionYes,
    AudioSessionOutputVolume,
}

/// Side effects the prototype UIKit layer reports to its host, so tests can
/// assert "a window became visible" without a renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostEffect {
    WindowCreated(u64),
    WindowBecameVisible(u64),
    SubviewAdded { parent: u64, child: u64 },
    ApplicationCreated(u64),
}

impl Class64 {
    fn methods(&self, meta: bool) -> &MethodList {
        if meta {
            &self.class_methods
        } else {
            &self.instance_methods
        }
    }

    fn methods_mut(&mut self, meta: bool) -> &mut MethodList {
        if meta {
            &mut self.class_methods
        } else {
            &mut self.instance_methods
        }
    }
}

enum Implementation {
    Native(NativeMethod),
    Guest(u64),
}

/// The outcome of resolving `objc_msgSend` for one receiver/selector pair.
#[derive(Debug, Clone)]
pub enum Dispatch64 {
    Native {
        class: String,
        method: NativeMethod,
        class_address: u64,
        receiver_is_class: bool,
    },
    Guest {
        class: String,
        imp: u64,
    },
    Unknown {
        class: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageCall {
    pub receiver: u64,
    pub class: String,
    pub selector: String,
    pub class_method: bool,
}

#[derive(Debug, Clone)]
pub enum XmlObject {
    Document(u64),
    Node { doc: u64, index: usize },
    Attribute { name: String, value: String },
}

pub struct ImageInfo {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub alpha_info: u32,
}

/// Returns true when the encoded image carries an alpha channel or tRNS
/// transparency chunk (matching `CGImageGetAlphaInfo` on iOS).
fn image_bytes_have_alpha(bytes: &[u8], pixels: &[u8]) -> bool {
    // JPEG never has an alpha channel.
    if bytes.starts_with(&[0xff, 0xd8]) {
        return false;
    }
    // PNG: check IHDR color type (4 = gray+alpha, 6 = RGBA) or a tRNS chunk
    // before IDAT (palette/RGB/gray transparency).
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut pos = 8usize;
        while pos + 12 <= bytes.len() {
            let len =
                u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
                    as usize;
            let tag = &bytes[pos + 4..pos + 8];
            let data_start = pos + 8;
            let Some(next) = data_start.checked_add(len).and_then(|v| v.checked_add(4)) else {
                break;
            };
            if next > bytes.len() {
                break;
            }
            if tag == b"IHDR" && len >= 10 {
                let color_type = bytes[data_start + 9];
                if color_type == 4 || color_type == 6 {
                    return true;
                }
            } else if tag == b"tRNS" {
                return true;
            } else if tag == b"IDAT" || tag == b"IEND" {
                return false;
            }
            pos = next;
        }
        return false;
    }
    pixels.chunks_exact(4).any(|px| px[3] < 255)
}

#[derive(Debug, Clone)]
pub struct TouchInfo {
    pub view: u64,
    pub location: (f64, f64),
    pub previous_location: (f64, f64),
    pub phase: u64,
    pub tap_count: u64,
    pub timestamp: f64,
}

#[derive(Debug, Clone)]
pub struct InvocationInfo {
    pub signature: u64,
    pub target: u64,
    pub selector: u64,
    pub args: std::collections::HashMap<usize, u64>,
}

pub(crate) fn debug_guest_calls(class: &str) -> bool {
    if std::env::var("POMEHLE_ARM64_GUEST_TRACE").as_deref() == Ok("1") {
        return true;
    }
    let Ok(filter) = std::env::var("POMEHLE_ARM64_GUEST_TRACE_FILTER") else {
        return false;
    };
    filter
        .split(',')
        .map(str::trim)
        .any(|name| !name.is_empty() && class.contains(name))
}

fn debug_objc_class(class: &str) -> bool {
    let Ok(filter) = std::env::var("POMEHLE_ARM64_OBJC_TRACE") else {
        return false;
    };
    filter
        .split(',')
        .map(str::trim)
        .any(|name| !name.is_empty() && class.contains(name))
}

#[derive(Clone, Copy)]
struct DisplayLink64 {
    target: u64,
    selector: u64,
    paused: bool,
    active: bool,
    frame_interval: u32,
    preferred_fps: u32,
    tick_counter: u64,
}

impl DisplayLink64 {
    fn effective_interval(&self) -> u32 {
        if self.preferred_fps > 0 {
            (60u32 / self.preferred_fps.min(60)).max(1)
        } else {
            self.frame_interval.max(1)
        }
    }
}

fn matching_localizations(available: &[String], languages: &[String]) -> Vec<String> {
    use crate::frameworks::foundation::ns_locale::lproj_names_for_language;
    let mut result = Vec::new();
    for lang in languages {
        let candidates = std::iter::once(lang.clone()).chain(
            lproj_names_for_language(lang)
                .into_iter()
                .map(|s| s.trim_end_matches(".lproj").to_owned()),
        );
        if let Some(found) = candidates
            .filter_map(|code| available.iter().find(|s| s.eq_ignore_ascii_case(&code)))
            .next()
        {
            if !result.contains(found) {
                result.push(found.clone());
            }
        }
    }
    if result.is_empty() {
        if let Some(default) = available
            .iter()
            .find(|s| matches!(s.as_str(), "English" | "en"))
            .or_else(|| available.first())
        {
            result.push(default.clone());
        }
    }
    result
}

pub struct Objc64Runtime {
    classes: HashMap<String, Class64>,
    class_by_address: HashMap<u64, String>,
    selectors: HashMap<u64, String>,
    objects: HashMap<u64, String>,
    native: HashMap<String, [HashMap<String, NativeMethod>; 2]>,
    interned_selectors: HashMap<String, u64>,
    singletons: HashMap<String, u64>,
    next_alloc: u64,
    arena_end: u64,
    alloc_count: u64,
    trace_arena: bool,
    /// Live arena blocks (payload pointer -> total block size including the
    /// 16-byte alignment padding) and segregated free lists. ObjC objects and
    /// their NSString backing bytes are reclaimed when the guest's refcount
    /// reaches zero; without this the bump arena filled after a few minutes
    /// of Unity gameplay.
    arena_sizes: HashMap<u64, u64>,
    arena_free_bins: Vec<Vec<u64>>,
    arena_free_large: Vec<(u64, u64)>,
    refcounts: HashMap<u64, u32>,
    /// Messages in call order, for evidence/reporting.
    pub calls: Vec<MessageCall>,
    /// UIKit-ish effects observed by native methods.
    pub effects: Vec<HostEffect>,
    application_delegate: Option<u64>,
    /// Missing selectors, keyed by `+selector` / `-selector`, for evidence.
    unrecognized: BTreeMap<String, usize>,
    eagl_current: HashMap<u64, eagl::Binding>,
    eagl_contexts: HashMap<u64, eagl::Context>,
    eagl_drawable_size: (u32, u32),
    /// `UIInterfaceOrientation` reported to the guest. Defaults to portrait,
    /// matching the original prototype, and is switched to landscape by the
    /// session when Info.plist/`_screenDimensions` say the app is landscape.
    status_bar_orientation: i64,
    eagl_presents: usize,
    layers: HashMap<u64, u64>,
    display_links: HashMap<u64, DisplayLink64>,
    numbers: HashMap<u64, u64>,
    number_floats: HashMap<u64, f64>,
    dictionaries: HashMap<u64, Vec<(u64, u64)>>,
    arrays: HashMap<u64, Vec<u64>>,
    process_arguments: Vec<String>,
    sets: HashMap<u64, Vec<u64>>,
    touches: HashMap<u64, TouchInfo>,
    events: HashMap<u64, u64>,
    method_signatures: HashMap<u64, u64>,
    invocations: HashMap<u64, InvocationInfo>,
    urls: HashMap<u64, String>,
    pub(crate) languages: Vec<String>,
    pub(crate) region: Option<String>,
    pub(crate) documents_root: Option<std::path::PathBuf>,
    handles: HashMap<u64, std::fs::File>,
    bundle_path: Option<String>,
    /// Per-NSBundle-instance directory paths created by `bundleWithPath:`.
    bundle_paths: HashMap<u64, String>,
    /// Parsed `.strings` tables, keyed by table name. `None` records a table
    /// that could not be found or parsed, so it is only looked up once.
    strings_tables: HashMap<String, Option<HashMap<String, String>>>,
    views: HashMap<u64, u64>,
    view_hidden: HashMap<u64, bool>,
    view_alpha: HashMap<u64, f64>,
    view_superviews: HashMap<u64, u64>,
    windows: Vec<u64>,
    enumerators: HashMap<u64, Enumerator64>,
    datas: HashMap<u64, Vec<u8>>,
    /// `NSDate` values, as seconds from the Core Foundation reference date.
    dates: HashMap<u64, f64>,
    images: HashMap<u64, ImageInfo>,
    xml_documents: HashMap<u64, XmlDocument>,
    xml_objects: HashMap<u64, XmlObject>,
    scanners: HashMap<u64, Scanner64>,
    character_sets: HashMap<u64, String>,
    battery_monitoring: bool,
    fonts: HashMap<u64, Font64>,
    native_stack_pointer: u64,
    data_pointers: HashMap<u64, u64>,
    fast_enum_mutations: u64,
    /// Whether the Foundation/UIKit selectors that were added after the first
    /// verified launch path answer at all. See `is_deep_foundation_method`.
    deep_foundation: bool,
    main_thread_id: std::thread::ThreadId,
    /// Addresses of exported data symbols (Foundation string constants, etc.)
    /// bound into the guest image. Each value is a guest pointer slot holding
    /// a string object. Only populated for the deep foundation layer so the
    /// verified launch path keeps its original bindings.
    data_symbols: HashMap<String, u64>,
    /// Synthetic Method structs handed out to `class_get*Method`, keyed by
    /// their guest address, plus a cache from (class, is_meta, selector).
    guest_methods: HashMap<u64, GuestMethodRef>,
    method_cache: HashMap<(u64, bool, String), u64>,
    class_name_cstrings: HashMap<u64, u64>,
    /// Per-NSThread `-threadDictionary` objects.
    thread_dictionaries: HashMap<u64, u64>,
    text_fields: HashMap<u64, TextField64>,
    alert_views: HashMap<u64, AlertView64>,
    /// The UITextField currently accepting keyboard input, if any.
    pub text_input_responder: u64,
    /// NSNotificationCenter selector observers: (observer, selector, name,
    /// object).
    notification_observers: Vec<(u64, u64, u64, u64)>,
    /// Interned immutable short strings. Unity asks for the same handful of
    /// strings (e.g. "GeometryBuffer") every frame; recreating them in the
    /// bump arena exhausted it after a few minutes of gameplay.
    string_cache: HashMap<String, u64>,
}

#[derive(Clone, Default)]
struct TextField64 {
    text: String,
    placeholder: String,
    delegate: u64,
    editing: bool,
    first_responder: bool,
    enabled: bool,
    secure: bool,
    clears_on_begin_editing: bool,
    font: u64,
    targets: Vec<(u64, u64, u64)>,
}

#[derive(Clone)]
struct AlertView64 {
    title: u64,
    message: u64,
    delegate: u64,
    button_titles: Vec<u64>,
    cancel_button_index: i64,
    visible: bool,
}

impl Default for AlertView64 {
    fn default() -> Self {
        Self {
            title: 0,
            message: 0,
            delegate: 0,
            button_titles: Vec::new(),
            cancel_button_index: -1,
            visible: false,
        }
    }
}

/// The selectors that were implemented after the first verified launch path.
/// Each one is correct on its own, but together they let an app's crash
/// reporting SDK finish initialising, and that path asserts and then stalls
/// (see `dev-docs/arm64.md`). They stay behind a switch so the default
/// behaviour is the verified one.
fn is_deep_foundation_method(method: NativeMethod) -> bool {
    matches!(
        method,
        NativeMethod::One
            | NativeMethod::DeviceSetBatteryMonitoring
            | NativeMethod::DeviceIsBatteryMonitoring
            | NativeMethod::DeviceBatteryState
            | NativeMethod::UuidNew
            | NativeMethod::UuidString
            | NativeMethod::TimeZoneName
            | NativeMethod::DictInitWithObjectsForKeys
            | NativeMethod::DictInitWithDictionary
            | NativeMethod::CharSetIsSupersetOfSet
            | NativeMethod::DictWithObjectForKey
            | NativeMethod::DateDistantPast
            | NativeMethod::DateCopy
            | NativeMethod::ColorWithRGBA
            | NativeMethod::OperationQueueMain
            | NativeMethod::StringTrimCharactersInSet
            | NativeMethod::ApplicationState
            | NativeMethod::ArrayEnumerateUsingBlock
            | NativeMethod::ThreadDictionary
            | NativeMethod::FileManagerContentsOfURL
            | NativeMethod::DictSetValues
    )
}

struct Font64 {
    name: String,
    size: f32,
}

struct Scanner64 {
    chars: Vec<char>,
    location: usize,
    skip_chars: Vec<char>,
    skip_object: u64,
}

#[derive(Clone)]
struct Enumerator64 {
    objects: Vec<u64>,
    index: usize,
}

/// A value read out of a binary property list. Only the cases a `.strings`
/// table needs are modelled; anything else becomes [`PlistValue::Other`].
enum PlistValue {
    Str(String),
    Int(i64),
    Other,
}

/// Minimal `bplist00` reader: enough to read a flat dictionary of strings.
struct BPlist<'a> {
    bytes: &'a [u8],
    offset_size: usize,
    ref_size: usize,
    num_objects: usize,
    top_object: usize,
    offset_table: usize,
}

impl<'a> BPlist<'a> {
    fn parse(bytes: &'a [u8]) -> Option<Self> {
        if !bytes.starts_with(b"bplist00") {
            return None;
        }
        let trailer = bytes.get(bytes.len().checked_sub(32)?..)?;
        let offset_size = *trailer.get(6)? as usize;
        let ref_size = *trailer.get(7)? as usize;
        let num_objects = u64::from_be_bytes(trailer.get(8..16)?.try_into().ok()?) as usize;
        let top_object = u64::from_be_bytes(trailer.get(16..24)?.try_into().ok()?) as usize;
        let offset_table = u64::from_be_bytes(trailer.get(24..32)?.try_into().ok()?) as usize;
        if offset_size == 0 || ref_size == 0 || num_objects == 0 || top_object >= num_objects {
            return None;
        }
        Some(Self {
            bytes,
            offset_size,
            ref_size,
            num_objects,
            top_object,
            offset_table,
        })
    }

    fn uint_at(&self, start: usize, size: usize) -> Option<usize> {
        let slice = self.bytes.get(start..start.checked_add(size)?)?;
        let mut value = 0usize;
        for &byte in slice {
            value = (value << 8) | byte as usize;
        }
        Some(value)
    }

    fn object_offset(&self, index: usize) -> Option<usize> {
        if index >= self.num_objects {
            return None;
        }
        self.uint_at(
            self.offset_table
                .checked_add(index.checked_mul(self.offset_size)?)?,
            self.offset_size,
        )
    }

    /// Length of a variable-size object, plus the offset its payload starts
    /// at. `info == 0xF` means the real count is stored in an integer object
    /// that follows the marker byte.
    fn length(&self, offset: usize, info: usize) -> Option<(usize, usize)> {
        if info != 0x0F {
            return Some((info, offset + 1));
        }
        let marker = *self.bytes.get(offset + 1)?;
        if marker >> 4 != 0x1 {
            return None;
        }
        let size = 1usize << (marker & 0x0F);
        let count = self.uint_at(offset + 2, size)?;
        Some((count, offset + 2 + size))
    }

    fn object_at(&self, offset: usize) -> Option<PlistValue> {
        let marker = *self.bytes.get(offset)?;
        let info = (marker & 0x0F) as usize;
        match marker >> 4 {
            0x1 => {
                let size = 1usize << info;
                let slice = self.bytes.get(offset + 1..offset + 1 + size)?;
                let mut value = 0i64;
                for &byte in slice {
                    value = (value << 8) | byte as i64;
                }
                Some(PlistValue::Int(value))
            }
            0x5 => {
                let (len, start) = self.length(offset, info)?;
                let slice = self.bytes.get(start..start.checked_add(len)?)?;
                Some(PlistValue::Str(String::from_utf8_lossy(slice).into_owned()))
            }
            0x6 => {
                let (len, start) = self.length(offset, info)?;
                let slice = self
                    .bytes
                    .get(start..start.checked_add(len.checked_mul(2)?)?)?;
                let units: Vec<u16> = slice
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u16::from_be_bytes(*pair))
                    .collect();
                Some(PlistValue::Str(String::from_utf16_lossy(&units)))
            }
            0x7 => {
                let (len, start) = self.length(offset, info)?;
                let slice = self.bytes.get(start..start.checked_add(len)?)?;
                Some(PlistValue::Str(String::from_utf8_lossy(slice).into_owned()))
            }
            _ => Some(PlistValue::Other),
        }
    }

    fn object(&self, index: usize) -> Option<PlistValue> {
        self.object_at(self.object_offset(index)?)
    }

    /// `(key, value)` object references of the dictionary at `index`.
    fn dict_entries(&self, index: usize) -> Option<Vec<(usize, usize)>> {
        let offset = self.object_offset(index)?;
        let marker = *self.bytes.get(offset)?;
        if marker >> 4 != 0xD {
            return None;
        }
        let (count, start) = self.length(offset, (marker & 0x0F) as usize)?;
        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let key = self.uint_at(
                start.checked_add(i.checked_mul(self.ref_size)?)?,
                self.ref_size,
            )?;
            let value = self.uint_at(
                start.checked_add((count + i).checked_mul(self.ref_size)?)?,
                self.ref_size,
            )?;
            entries.push((key, value));
        }
        Some(entries)
    }
}

/// Parse a `.strings` table from raw file bytes: a binary property list, or
/// the standard key/value text format (UTF-8 or UTF-16 with a BOM).
fn parse_strings_table(bytes: &[u8]) -> Option<HashMap<String, String>> {
    if bytes.starts_with(b"bplist00") {
        let plist = BPlist::parse(bytes)?;
        let mut table = HashMap::new();
        for (key, value) in plist.dict_entries(plist.top_object)? {
            if let (Some(PlistValue::Str(key)), Some(PlistValue::Str(value))) =
                (plist.object(key), plist.object(value))
            {
                table.insert(key, value);
            }
        }
        return Some(table);
    }

    let units: Vec<u16> = if bytes.starts_with(&[0xFF, 0xFE]) {
        bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect()
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair))
            .collect()
    } else {
        String::from_utf8_lossy(bytes).encode_utf16().collect()
    };
    let entries = crate::frameworks::foundation::ns_bundle::strings::parse(&units)?;
    Some(
        entries
            .into_iter()
            .map(|(key, value)| {
                (
                    String::from_utf16_lossy(&key),
                    String::from_utf16_lossy(&value),
                )
            })
            .collect(),
    )
}

/// Find `<bundle>/<language>.lproj/<table>.strings`, falling back to
/// `<bundle>/<table>.strings`. `en` is preferred when several localisations
/// ship, because this path has no per-user language preference yet.
fn load_strings_table(bundle: &str, table: &str) -> Option<HashMap<String, String>> {
    let mut directories: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(bundle) {
        let mut localisations: Vec<String> = entries
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "lproj"))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        localisations.sort();
        localisations.sort_by_key(|name| if name == "en.lproj" { 0 } else { 1 });
        for name in localisations {
            directories.push(std::path::Path::new(bundle).join(name));
        }
    }
    directories.push(std::path::Path::new(bundle).to_path_buf());

    for directory in directories {
        let path = directory.join(format!("{table}.strings"));
        if !path.is_file() {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if let Some(table) = parse_strings_table(&bytes) {
            return Some(table);
        }
    }
    None
}

/// `-[NSUserDefaults setDouble:forKey:]`. The value arrives in `d0`, so the
/// session calls this with the decoded double instead of through `args`.
pub fn defaults_set_double(
    runtime: &mut Objc64Runtime,
    mem: &mut Mem64,
    receiver: u64,
    key: u64,
    value: f64,
) -> Result<(), String> {
    let number = runtime.alloc_number_float(mem, value)?;
    runtime.dict_set(mem, receiver, key, number);
    Ok(())
}

/// `-[NSUserDefaults doubleForKey:]`, including the "no value stored" case,
/// which Foundation reports as `0.0`.
pub fn defaults_double(
    runtime: &Objc64Runtime,
    mem: &Mem64,
    receiver: u64,
    key: u64,
) -> Result<f64, String> {
    let object = runtime.dict_lookup(mem, receiver, key);
    if object == 0 {
        return Ok(0.0);
    }
    if let Some(value) = runtime.number_floats.get(&object) {
        return Ok(*value);
    }
    if let Some(value) = runtime.numbers.get(&object) {
        return Ok(*value as f64);
    }
    if let Ok(Some(text)) = runtime.read_string_object(mem, object) {
        if let Ok(parsed) = text.trim().parse::<f64>() {
            return Ok(parsed);
        }
    }
    Ok(0.0)
}

impl Objc64Runtime {
    /// The `.app` directory used by `+[NSBundle mainBundle]`. Tests that boot
    /// a thin executable leave this unset and get the current directory.
    pub fn set_bundle_path(&mut self, path: impl Into<String>) {
        self.bundle_path = Some(path.into());
    }

    pub fn new(mem: &mut Mem64) -> Result<Self, String> {
        mem.map_zeroed_range(OBJC64_ARENA_BASE, OBJC64_ARENA_SIZE)
            .map_err(|e| format!("Could not map ObjC arena: {e}"))?;
        Ok(Self {
            classes: HashMap::new(),
            class_by_address: HashMap::new(),
            selectors: HashMap::new(),
            objects: HashMap::new(),
            native: HashMap::new(),
            interned_selectors: HashMap::new(),
            singletons: HashMap::new(),
            next_alloc: OBJC64_ARENA_BASE,
            arena_end: OBJC64_ARENA_BASE + OBJC64_ARENA_SIZE,
            alloc_count: 0,
            trace_arena: std::env::var_os("POMEHLE_ARM64_OBJC_ARENA_TRACE").is_some(),
            arena_sizes: HashMap::new(),
            arena_free_bins: vec![Vec::new(); 17],
            arena_free_large: Vec::new(),
            refcounts: HashMap::new(),
            calls: Vec::new(),
            effects: Vec::new(),
            application_delegate: None,
            unrecognized: BTreeMap::new(),
            eagl_current: HashMap::new(),
            eagl_contexts: HashMap::new(),
            eagl_drawable_size: (320, 480),
            status_bar_orientation: 1,
            eagl_presents: 0,
            layers: HashMap::new(),
            display_links: HashMap::new(),
            numbers: HashMap::new(),
            number_floats: HashMap::new(),
            dictionaries: HashMap::new(),
            arrays: HashMap::new(),
            process_arguments: Vec::new(),
            sets: HashMap::new(),
            touches: HashMap::new(),
            events: HashMap::new(),
            method_signatures: HashMap::new(),
            invocations: HashMap::new(),
            urls: HashMap::new(),
            languages: vec!["en-US".into()],
            region: None,
            documents_root: None,
            handles: HashMap::new(),
            bundle_path: None,
            bundle_paths: HashMap::new(),
            strings_tables: HashMap::new(),
            views: HashMap::new(),
            view_hidden: HashMap::new(),
            view_alpha: HashMap::new(),
            view_superviews: HashMap::new(),
            windows: Vec::new(),
            enumerators: HashMap::new(),
            datas: HashMap::new(),
            dates: HashMap::new(),
            images: HashMap::new(),
            xml_documents: HashMap::new(),
            xml_objects: HashMap::new(),
            scanners: HashMap::new(),
            character_sets: HashMap::new(),
            battery_monitoring: false,
            fonts: HashMap::new(),
            native_stack_pointer: 0,
            data_pointers: HashMap::new(),
            fast_enum_mutations: 0,
            deep_foundation: std::env::var("POMEHLE_ARM64_DEEP_FOUNDATION").as_deref() == Ok("1"),
            main_thread_id: std::thread::current().id(),
            data_symbols: HashMap::new(),
            guest_methods: HashMap::new(),
            method_cache: HashMap::new(),
            class_name_cstrings: HashMap::new(),
            thread_dictionaries: HashMap::new(),
            text_fields: HashMap::new(),
            alert_views: HashMap::new(),
            text_input_responder: 0,
            notification_observers: Vec::new(),
            string_cache: HashMap::new(),
        })
    }

    #[track_caller]
    fn alloc(&mut self, size: u64, align: u64) -> Result<u64, String> {
        debug_assert!(align <= 16);
        // Round every payload up to 16 bytes so every block address stays
        // 16-byte aligned; the extra padding also keeps split remainders
        // aligned.
        let need = 16u64 + size.max(1);
        let total = need.div_ceil(16) * 16;
        let start = self.take_free_block(total).or_else(|| {
            let block = self.next_alloc.div_ceil(16) * 16;
            let end = block.checked_add(total)?;
            if end > self.arena_end {
                return None;
            }
            self.next_alloc = end;
            Some(block)
        });
        let Some(block) = start else {
            return Err("ObjC arena exhausted".into());
        };
        let payload = block + 16;
        self.arena_sizes.insert(payload, total);
        self.alloc_count = self.alloc_count.wrapping_add(1);
        if (self.alloc_count <= 32 || self.alloc_count % 8192 == 0) && self.trace_arena {
            let loc = std::panic::Location::caller();
            eprintln!(
                "[objc-arena] n={} off={:#x} size={} caller={}:{}",
                self.alloc_count,
                payload.wrapping_sub(OBJC64_ARENA_BASE),
                size,
                loc.file(),
                loc.line()
            );
        }
        Ok(payload)
    }

    fn take_free_block(&mut self, total: u64) -> Option<u64> {
        let first_bin = (total / 16).max(2) as usize;
        if first_bin <= 16 {
            for bin in first_bin..=16 {
                let Some(block) = self.arena_free_bins[bin].pop() else {
                    continue;
                };
                let found = (bin as u64) * 16;
                self.split_free_remainder(block, found, total);
                return Some(block);
            }
        }
        if let Some(index) = self
            .arena_free_large
            .iter()
            .position(|(_, found)| *found >= total)
        {
            let (block, found) = self.arena_free_large.swap_remove(index);
            self.split_free_remainder(block, found, total);
            return Some(block);
        }
        None
    }

    fn split_free_remainder(&mut self, block: u64, found: u64, total: u64) {
        let remainder = found - total;
        if remainder == 0 {
            return;
        }
        let rest = block + total;
        self.push_free_block(rest, remainder);
    }

    fn push_free_block(&mut self, block: u64, total: u64) {
        let bin = (total / 16) as usize;
        if bin <= 16 {
            self.arena_free_bins[bin].push(block);
        } else {
            self.arena_free_large.push((block, total));
        }
    }

    fn free_block(&mut self, payload: u64) {
        let Some(total) = self.arena_sizes.remove(&payload) else {
            return;
        };
        if payload < OBJC64_ARENA_BASE + 16 || payload >= self.next_alloc {
            return;
        }
        let block = payload - 16;
        if total < 32 || total % 16 != 0 || block + total > self.next_alloc {
            return;
        }
        self.push_free_block(block, total);
    }

    pub fn retain_object(&mut self, object: u64) {
        if object == 0 {
            return;
        }
        if let Some(count) = self.refcounts.get_mut(&object) {
            if *count != u32::MAX {
                *count = count.saturating_add(1);
            }
        } else if self.objects.contains_key(&object) {
            self.refcounts.insert(object, 2);
        }
    }

    fn drop_backing_maps(&mut self, object: u64) {
        self.arrays.remove(&object);
        self.dictionaries.remove(&object);
        self.sets.remove(&object);
        self.datas.remove(&object);
        self.numbers.remove(&object);
        self.number_floats.remove(&object);
        self.urls.remove(&object);
        self.handles.remove(&object);
        self.images.remove(&object);
        self.fonts.remove(&object);
        self.text_fields.remove(&object);
        self.touches.remove(&object);
        self.fast_enum_mutations = 0;
    }

    pub fn release_object(&mut self, mem: &Mem64, object: u64) {
        if object == 0 {
            return;
        }
        let Some(count) = self.refcounts.get_mut(&object) else {
            return;
        };
        if *count == u32::MAX {
            return;
        }
        if *count > 1 {
            *count -= 1;
            return;
        }
        // Only recycle plain string objects. Views, layers, windows
        // and collection objects may still be referenced by the HLE's own
        // side tables (layer aliases, view/window lists, dictionaries), and
        // freeing them on a guest `release` broke Unity's startup.
        let Some(class_name) = self.objects.get(&object).cloned() else {
            return;
        };
        if !class_name.contains("String") || class_name.contains("Mutable") {
            return;
        }
        self.refcounts.remove(&object);
        self.objects.remove(&object);
        self.drop_backing_maps(object);
        let cstr = read_u64(mem, object + 16).unwrap_or(0);
        if cstr != 0 {
            self.free_block(cstr);
        }
        self.free_block(object);
    }

    /// Create a class object for a host-implemented class. Real images get
    /// their own `class_t` from `__objc_classlist`, but NSObject and friends
    /// have no image behind them.
    pub fn register_hle_class(
        &mut self,
        name: &str,
        superclass: Option<&str>,
    ) -> Result<u64, String> {
        if let Some(existing) = self.classes.get(name) {
            return Ok(existing.address);
        }
        let super_address = match superclass {
            Some(parent) => Some(
                self.classes
                    .get(parent)
                    .ok_or_else(|| format!("Superclass {parent} must be registered first"))?
                    .address,
            ),
            None => None,
        };
        let class_address = self.alloc(40, 8)?;
        let metaclass_address = self.alloc(40, 8)?;
        let instance_size = match name {
            "NSString" | "__NSCFConstantString" | "NSMutableString" => 32,
            _ => DEFAULT_INSTANCE_SIZE,
        };
        let mut class = Class64 {
            name: name.to_string(),
            address: class_address,
            metaclass: metaclass_address,
            superclass: super_address,
            instance_methods: MethodList::default(),
            class_methods: MethodList::default(),
            instance_size,
            instance_start: instance_size,
            ivar_offsets: Vec::new(),
            is_stub: false,
        };
        // Native methods are inherited through the superclass chain, so a
        // subclass only needs its own overrides. NSObject gets the base set.
        if name == "NSObject" {
            for (selector, method, is_class) in [
                ("alloc", NativeMethod::Alloc, true),
                ("allocWithZone:", NativeMethod::Alloc, true),
                ("allocWithZone:", NativeMethod::Alloc, false),
                ("new", NativeMethod::New, true),
                ("init", NativeMethod::Init, false),
                ("release", NativeMethod::Release, false),
                ("retain", NativeMethod::Retain, false),
                ("autorelease", NativeMethod::Autorelease, false),
                ("dealloc", NativeMethod::Dealloc, false),
                ("self", NativeMethod::SelfMethod, false),
                ("class", NativeMethod::ClassMethod, false),
                ("initWithCoder:", NativeMethod::Init, false),
                (
                    "respondsToSelector:",
                    NativeMethod::RespondsToSelector,
                    false,
                ),
                (
                    "respondsToSelector:",
                    NativeMethod::RespondsToSelector,
                    true,
                ),
                (
                    "instancesRespondToSelector:",
                    NativeMethod::InstancesRespondToSelector,
                    true,
                ),
                ("isSubclassOfClass:", NativeMethod::IsSubclass, true),
                ("isKindOfClass:", NativeMethod::IsKindOfClass, false),
                (
                    "conformsToProtocol:",
                    NativeMethod::ConformsToProtocol,
                    false,
                ),
                // Key-value observing has no observers here, but the setters
                // that bracket a change still have to exist.
                ("willChangeValueForKey:", NativeMethod::Noop, false),
                ("didChangeValueForKey:", NativeMethod::Noop, false),
            ] {
                class.instance_methods.push(Method64 {
                    name: selector.to_string(),
                    types: String::new(),
                    imp: 0,
                });
                if is_class {
                    class.class_methods.push(Method64 {
                        name: selector.to_string(),
                        types: String::new(),
                        imp: 0,
                    });
                }
                self.bind_native(name, selector, is_class, method);
            }
            for selector in ["class", "self"] {
                class.class_methods.push(Method64 {
                    name: selector.to_string(),
                    types: String::new(),
                    imp: 0,
                });
                self.bind_native(name, selector, true, NativeMethod::ClassMethod);
            }
            for selector in [
                "addObserver:forKeyPath:options:context:",
                "removeObserver:forKeyPath:",
                "removeObserver:forKeyPath:context:",
            ] {
                class.instance_methods.push(Method64 {
                    name: selector.to_string(),
                    types: String::new(),
                    imp: 0,
                });
                self.bind_native(name, selector, false, NativeMethod::Noop);
            }
        }
        self.class_by_address
            .insert(class_address, name.to_string());
        self.class_by_address
            .insert(metaclass_address, name.to_string());
        self.classes.insert(name.to_string(), class);

        use builtins::Kind::*;
        for &(kind, selector, method) in builtins::methods(name) {
            let is_class = match kind {
                DeepClass | DeepInstance if !self.deep_foundation => continue,
                Class | DeepClass => true,
                Instance | DeepInstance => false,
            };
            self.install_native(name, selector, is_class, method);
        }
        Ok(class_address)
    }

    fn bind_native(&mut self, class: &str, selector: &str, meta: bool, method: NativeMethod) {
        self.native.entry(class.to_owned()).or_default()[meta as usize]
            .insert(selector.to_owned(), method);
    }

    fn native_method(&self, class: &str, selector: &str, meta: bool) -> Option<NativeMethod> {
        self.native.get(class)?[meta as usize]
            .get(selector)
            .copied()
    }

    /// Attach a host implementation to a class/selector pair.
    pub fn install_native(
        &mut self,
        class_name: &str,
        selector: &str,
        is_class_method: bool,
        method: NativeMethod,
    ) {
        self.bind_native(class_name, selector, is_class_method, method);
        if let Some(class) = self.classes.get_mut(class_name) {
            let list = class.methods_mut(is_class_method);
            if list.get(selector).is_none() {
                list.push(Method64 {
                    name: selector.to_string(),
                    types: String::new(),
                    imp: 0,
                });
            }
        }
    }

    pub fn class_address(&self, name: &str) -> Option<u64> {
        self.classes.get(name).map(|class| class.address)
    }

    /// Views and subviews observed while booting, for hosts whose app delegate
    /// does not expose a `glView`/`view` getter (Unity, storyboard apps).
    /// Returns `(address, class_name, source)` in priority order: views stored
    /// through `setView:` first, then subview children, then windows.
    pub fn view_candidates(&self, mem: &Mem64) -> Vec<(u64, String, &'static str)> {
        let mut out = Vec::new();
        let mut push = |addr: u64, source: &'static str| {
            if addr == 0 || out.iter().any(|(existing, _, _)| *existing == addr) {
                return;
            }
            let isa = read_u64(mem, addr).unwrap_or(0);
            let class = self.class_name_for_address(isa).unwrap_or("?").to_string();
            out.push((addr, class, source));
        };
        for value in self.views.values() {
            push(*value, "views");
        }
        for effect in &self.effects {
            match effect {
                HostEffect::SubviewAdded { child, .. } => push(*child, "subview"),
                HostEffect::WindowBecameVisible(window) => push(*window, "window-visible"),
                _ => {}
            }
        }
        for window in &self.windows {
            push(*window, "window");
        }
        out
    }

    pub fn class_name_for_address(&self, address: u64) -> Option<&str> {
        self.class_by_address.get(&address).map(String::as_str)
    }

    /// Guest IMPs for `selector` defined *directly* on each class in the
    /// inheritance chain from `class_address` upward, ordered root class first
    /// (matching Objective-C's `.cxx_construct` / `.cxx_destruct` dispatch).
    /// Inherited methods are never returned twice.
    pub fn own_guest_imps_in_chain(&self, class_address: u64, selector: &str) -> Vec<u64> {
        let mut imps = Vec::new();
        let mut current = Some(class_address);
        while let Some(address) = current {
            let Some(info) = self
                .class_by_address
                .get(&address)
                .and_then(|name| self.classes.get(name))
            else {
                break;
            };
            if let Some(method) = info
                .instance_methods
                .entries
                .iter()
                .find(|m| m.name == selector && m.imp != 0)
            {
                imps.push(method.imp);
            }
            current = info.superclass;
        }
        imps.reverse();
        imps
    }

    fn class_is_subclass_of(&self, class_address: u64, parent_address: u64) -> bool {
        let mut current = Some(class_address);
        while let Some(address) = current {
            if address == parent_address {
                return true;
            }
            current = self
                .class_name_for_address(address)
                .and_then(|name| self.classes.get(name))
                .and_then(|class| class.superclass);
        }
        false
    }

    /// Resolve ObjC class symbols during dyld binding. Classes the image
    /// imports but nobody implements become stubs, so messages to them return
    /// nil instead of turning the class pointer into a trampoline.
    /// Build a synthetic Swift type metadata object for a value of `size`
    /// bytes. Returns `(full_metadata, address_point)`: the value witness
    /// table pointer lives at `full_metadata`, while compiled Swift code
    /// normally uses the address point one word later.
    fn alloc_swift_metadata(
        &mut self,
        mem: &mut Mem64,
        size: u64,
        align: u64,
    ) -> Result<(u64, u64), String> {
        let blob = self.alloc(0x400, 16)?;
        let vwt = blob;
        let ret_stub = blob + 0x100;
        let copy = blob + 0x140;
        mem.write_bytes(ret_stub, &0xd65f03c0u32.to_le_bytes());
        let mut code: Vec<u32> = Vec::new();
        let mut offset = 0u64;
        while offset + 8 <= size {
            let imm = ((offset / 8) as u32) << 10;
            code.push(0xf940_0029 | imm);
            code.push(0xf900_0009 | imm);
            offset += 8;
        }
        while offset + 4 <= size {
            let imm = ((offset / 4) as u32) << 10;
            code.push(0xb940_0029 | imm);
            code.push(0xb900_0009 | imm);
            offset += 4;
        }
        while offset < size {
            let imm = (offset as u32) << 10;
            code.push(0x3940_0029 | imm);
            code.push(0x3900_0009 | imm);
            offset += 1;
        }
        code.push(0xd65f_03c0);
        for (index, insn) in code.iter().enumerate() {
            mem.write_bytes(copy + index as u64 * 4, &insn.to_le_bytes());
        }
        for offset in (0..0x90).step_by(8) {
            write_u64(mem, vwt + offset, ret_stub)?;
        }
        for offset in [0x08u64, 0x10, 0x18, 0x20] {
            write_u64(mem, vwt + offset, copy)?;
        }
        let align_mask = align.saturating_sub(1);
        let stride = if size == 0 {
            1
        } else {
            (size + align_mask) & !align_mask
        };
        let mut flags = align_mask & 0xff;
        if size > 24 {
            flags |= 0x2_0000;
        }
        write_u64(mem, vwt + 0x40, size)?;
        write_u64(mem, vwt + 0x48, stride)?;
        write_u64(mem, vwt + 0x50, flags)?;
        let full = blob + 0x300;
        write_u64(mem, full, vwt)?;
        write_u64(mem, full + 8, 0x303)?;
        Ok((full, full + 8))
    }

    /// Allocate guest storage for exported data symbols (NSString *const
    /// constants) used by the deep foundation layer. A caller binds the
    /// returned slot address, because guest code loads the variable and then
    /// dereferences it (`ldr x8, _NSLocaleIdentifier; ldr x2, [x8]`).
    pub fn prepare_deep_data_symbols(&mut self, mem: &mut Mem64) -> Result<(), String> {
        // Clang emits empty collection literals (`@{}`, `@[]`) as references to
        // these Foundation data symbols: the compiled code loads the GOT entry
        // (address of the symbol), dereferences it to get an object pointer,
        // then messages that object. Bound as a missing function symbol it
        // would point at a trampoline, so dereferencing reads instruction bytes
        // as an ObjC receiver. Give each a real empty collection instance.
        if !self.data_symbols.contains_key("___NSDictionary0__") {
            let object = self.alloc_dictionary(mem)?;
            let slot = self.alloc(8, 8)?;
            write_u64(mem, slot, object)?;
            self.data_symbols
                .insert("___NSDictionary0__".to_string(), slot);
        }
        if !self.data_symbols.contains_key("___NSArray0__") {
            let object = self.alloc_array(mem)?;
            let slot = self.alloc(8, 8)?;
            write_u64(mem, slot, object)?;
            self.data_symbols.insert("___NSArray0__".to_string(), slot);
        }
        // Swift runtime metadata symbols (Any/Void/etc.) are imported as
        // data. If they fall through to the function trampoline machinery,
        // guest code dereferences SVC instruction bytes as a metadata/vtable
        // pointer. Give each type its own synthetic metadata object whose
        // value witness table has the correct size/stride/flags.
        // libswiftCore's empty collection singletons are data symbols that
        // compiled Swift code uses directly as the collection's storage
        // pointer. Bound as missing function symbols they point at HLE
        // trampolines, so reading the storage count at +0x10 reads SVC
        // instruction bytes and iteration walks trampoline code.
        if !self.data_symbols.contains_key("__swiftEmptyArrayStorage") {
            let array = self.alloc(0x100, 16)?;
            write_u64(mem, array, 0)?;
            write_u64(mem, array + 8, 0x8000_0004_ffff_ffff)?;
            write_u64(mem, array + 0x10, 0)?;
            write_u64(mem, array + 0x18, 0)?;
            self.data_symbols
                .insert("__swiftEmptyArrayStorage".to_string(), array);
            let dict = self.alloc(0x100, 16)?;
            write_u64(mem, dict, 0)?;
            write_u64(mem, dict + 8, 0x8000_0004_ffff_ffff)?;
            self.data_symbols
                .insert("__swiftEmptyDictionarySingleton".to_string(), dict);
            let set = self.alloc(0x100, 16)?;
            write_u64(mem, set, 0)?;
            write_u64(mem, set + 8, 0x8000_0004_ffff_ffff)?;
            write_u64(mem, set + 0x10, 0)?;
            write_u64(mem, set + 0x18, 0)?;
            write_u64(mem, set + 0x20, 0)?;
            write_u64(mem, set + 0x28, set)?;
            write_u64(mem, set + 0x30, set + 0x48)?;
            self.data_symbols
                .insert("__swiftEmptySetSingleton".to_string(), set);
        }
        if !self.data_symbols.contains_key("_$sypN") {
            for (symbol, size, align) in [
                ("_$sypN", 32u64, 8u64),
                ("_$sytN", 0, 1),
                ("_$syXlN", 8, 8),
                ("_$sSiN", 8, 8),
                ("_$sSSN", 16, 8),
                ("_$sSbN", 1, 1),
                ("_$sSdN", 8, 8),
                ("_$sSfN", 4, 4),
                ("_$sSo8NSObjectCN", 8, 8),
                ("_$sSo8NSStringCN", 8, 8),
            ] {
                let (full, address_point) = self.alloc_swift_metadata(mem, size, align)?;
                // `_$sypN` (Any) is special-cased by the compiler which adds
                // the 8-byte offset itself, so hand back the full-metadata
                // start there.
                let address = if symbol == "_$sypN" {
                    full
                } else {
                    address_point
                };
                self.data_symbols.insert(symbol.to_string(), address);
            }
        }
        // AVFoundation / CoreMedia constants needed for ARM64 movie playback
        // regardless of whether `POMEHLE_ARM64_DEEP_FOUNDATION` is enabled.
        for (symbol, value) in [
            (
                "_AVPlayerItemDidPlayToEndTimeNotification",
                "AVPlayerItemDidPlayToEndTimeNotification",
            ),
            (
                "_AVLayerVideoGravityResizeAspect",
                "AVLayerVideoGravityResizeAspect",
            ),
            (
                "_AVLayerVideoGravityResizeAspectFill",
                "AVLayerVideoGravityResizeAspectFill",
            ),
            ("_AVLayerVideoGravityResize", "AVLayerVideoGravityResize"),
            ("_AVMediaTypeAudio", "soun"),
            ("_AVMediaTypeVideo", "vide"),
            (
                "_AVAudioSessionCategoryAmbient",
                "AVAudioSessionCategoryAmbient",
            ),
            (
                "_AVAudioSessionCategoryPlayback",
                "AVAudioSessionCategoryPlayback",
            ),
            (
                "_AVAudioSessionCategorySoloAmbient",
                "AVAudioSessionCategorySoloAmbient",
            ),
            (
                "_AVAudioSessionInterruptionNotification",
                "AVAudioSessionInterruptionNotification",
            ),
            (
                "_AVAudioSessionInterruptionTypeKey",
                "AVAudioSessionInterruptionTypeKey",
            ),
            (
                "_AVAudioSessionRouteChangeNotification",
                "AVAudioSessionRouteChangeNotification",
            ),
            (
                "_AVAudioSessionRouteChangeReasonKey",
                "AVAudioSessionRouteChangeReasonKey",
            ),
        ] {
            if self.data_symbols.contains_key(symbol) {
                continue;
            }
            let object = self.alloc_string(mem, value)?;
            let slot = self.alloc(8, 8)?;
            write_u64(mem, slot, object)?;
            self.data_symbols.insert(symbol.to_string(), slot);
        }
        // CoreMedia `kCMTimeZero`: 24-byte value struct `{ value: 0, timescale: 1, flags: 1 (Valid), epoch: 0 }`.
        if !self.data_symbols.contains_key("_kCMTimeZero") {
            let slot = self.alloc(24, 8)?;
            let mut cm_time_zero = [0u8; 24];
            cm_time_zero[8..12].copy_from_slice(&1i32.to_le_bytes());
            cm_time_zero[12..16].copy_from_slice(&1u32.to_le_bytes());
            mem.write_bytes(slot, &cm_time_zero)
                .ok_or("Could not write kCMTimeZero")?;
            self.data_symbols.insert("_kCMTimeZero".to_string(), slot);
        }
        if !self.deep_foundation {
            // NSFileManager's filesystem-attributes dictionary is answered by
            // the base HLE layer too, so its keys must always resolve to real
            // NSString constants instead of nil.
            for (symbol, value) in [
                ("_NSLocaleIdentifier", "NSLocaleIdentifier"),
                ("_NSLocaleCountryCode", "NSLocaleCountryCode"),
                ("_NSLocaleLanguageCode", "NSLocaleLanguageCode"),
                ("_NSLocaleCurrencyCode", "NSLocaleCurrencyCode"),
                ("_kCFLocaleCountryCode", "NSLocaleCountryCode"),
                ("_kCFBundleExecutableKey", "CFBundleExecutable"),
                ("_kCFBundleIdentifierKey", "CFBundleIdentifier"),
                ("_kCFBundleNameKey", "CFBundleName"),
                ("_kCFBundleVersionKey", "CFBundleVersion"),
                (
                    "_kCFBundleShortVersionStringKey",
                    "CFBundleShortVersionString",
                ),
                (
                    "_kCFBundleInfoDictionaryVersionKey",
                    "CFBundleInfoDictionaryVersion",
                ),
                (
                    "_kCFBundleDevelopmentRegionKey",
                    "CFBundleDevelopmentRegion",
                ),
                ("_kCFBundleLocalizationsKey", "CFBundleLocalizations"),
                ("_kCFBundleDisplayNameKey", "CFBundleDisplayName"),
                ("_NSFileSystemSize", "NSFileSystemSize"),
                ("_NSFileSystemFreeSize", "NSFileSystemFreeSize"),
                (
                    "_UIKeyboardWillShowNotification",
                    "UIKeyboardWillShowNotification",
                ),
                (
                    "_UIKeyboardDidShowNotification",
                    "UIKeyboardDidShowNotification",
                ),
                (
                    "_UIKeyboardWillHideNotification",
                    "UIKeyboardWillHideNotification",
                ),
                (
                    "_UIKeyboardDidHideNotification",
                    "UIKeyboardDidHideNotification",
                ),
                (
                    "_UIKeyboardDidChangeFrameNotification",
                    "UIKeyboardDidChangeFrameNotification",
                ),
                (
                    "_UIKeyboardBoundsUserInfoKey",
                    "UIKeyboardBoundsUserInfoKey",
                ),
                (
                    "_UIKeyboardFrameBeginUserInfoKey",
                    "UIKeyboardFrameBeginUserInfoKey",
                ),
                (
                    "_UIKeyboardFrameEndUserInfoKey",
                    "UIKeyboardFrameEndUserInfoKey",
                ),
                (
                    "_UITextFieldTextDidChangeNotification",
                    "UITextFieldTextDidChangeNotification",
                ),
                (
                    "_UITextFieldTextDidEndEditingNotification",
                    "UITextFieldTextDidEndEditingNotification",
                ),
                (
                    "_UITextViewTextDidBeginEditingNotification",
                    "UITextViewTextDidBeginEditingNotification",
                ),
                (
                    "_UITextViewTextDidChangeNotification",
                    "UITextViewTextDidChangeNotification",
                ),
                (
                    "_UITextViewTextDidEndEditingNotification",
                    "UITextViewTextDidEndEditingNotification",
                ),
            ] {
                if self.data_symbols.contains_key(symbol) {
                    continue;
                }
                let object = self.alloc_string(mem, value)?;
                let slot = self.alloc(8, 8)?;
                write_u64(mem, slot, object)?;
                self.data_symbols.insert(symbol.to_string(), slot);
            }
            return Ok(());
        }
        let constants: &[(&str, &str)] = &[
            ("_NSLocaleIdentifier", "NSLocaleIdentifier"),
            ("_NSLocaleLanguageCode", "NSLocaleLanguageCode"),
            ("_NSLocaleCountryCode", "NSLocaleCountryCode"),
            ("_NSDefaultRunLoopMode", "NSDefaultRunLoopMode"),
            ("_NSLocalizedDescriptionKey", "NSLocalizedDescriptionKey"),
            (
                "_NSLocalizedFailureReasonErrorKey",
                "NSLocalizedFailureReasonErrorKey",
            ),
            ("_NSUnderlyingErrorKey", "NSUnderlyingErrorKey"),
            ("_NSPOSIXErrorDomain", "NSPOSIXErrorDomain"),
            ("_NSOSStatusErrorDomain", "NSOSStatusErrorDomain"),
            ("_NSMachErrorDomain", "NSMachErrorDomain"),
            ("_NSURLErrorDomain", "NSURLErrorDomain"),
            (
                "_NSURLAuthenticationMethodDefault",
                "NSURLAuthenticationMethodDefault",
            ),
            ("_NSHTTPCookieDomain", "NSHTTPCookieDomain"),
            ("_NSHTTPCookieName", "NSHTTPCookieName"),
            ("_NSHTTPCookiePath", "NSHTTPCookiePath"),
            ("_NSHTTPCookieValue", "NSHTTPCookieValue"),
            (
                "_NSURLIsExcludedFromBackupKey",
                "NSURLIsExcludedFromBackupKey",
            ),
            ("_NSURLNameKey", "NSURLNameKey"),
            ("_NSFileType", "NSFileType"),
            ("_NSFileSize", "NSFileSize"),
            ("_NSFilePosixPermissions", "NSFilePosixPermissions"),
            ("_NSFileTypeRegular", "NSFileTypeRegular"),
            ("_NSFileSystemSize", "NSFileSystemSize"),
            ("_NSFileSystemFreeSize", "NSFileSystemFreeSize"),
            ("_kCFBundleIdentifierKey", "CFBundleIdentifier"),
            ("_kCFBundleVersionKey", "CFBundleVersion"),
            ("_kCFRunLoopDefaultMode", "kCFRunLoopDefaultMode"),
            ("_kCFRunLoopCommonModes", "kCFRunLoopCommonModes"),
            ("_kSecAttrAccessible", "kSecAttrAccessible"),
            (
                "_kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly",
                "kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly",
            ),
            ("_kSecAttrAccessibleAlways", "kSecAttrAccessibleAlways"),
            (
                "_kSecAttrAccessibleAlwaysThisDeviceOnly",
                "kSecAttrAccessibleAlwaysThisDeviceOnly",
            ),
            (
                "_kSecAttrAccessibleWhenUnlocked",
                "kSecAttrAccessibleWhenUnlocked",
            ),
            ("_kSecAttrAccount", "kSecAttrAccount"),
            ("_kSecAttrAuthenticationType", "kSecAttrAuthenticationType"),
            (
                "_kSecAttrAuthenticationTypeDefault",
                "kSecAttrAuthenticationTypeDefault",
            ),
            ("_kSecAttrGeneric", "kSecAttrGeneric"),
            ("_kSecAttrLabel", "kSecAttrLabel"),
            ("_kSecAttrSecurityDomain", "kSecAttrSecurityDomain"),
            ("_kSecAttrServer", "kSecAttrServer"),
            ("_kSecAttrService", "kSecAttrService"),
            ("_kSecAttrType", "kSecAttrType"),
            ("_kSecClass", "kSecClass"),
            ("_kSecClassGenericPassword", "kSecClassGenericPassword"),
            ("_kSecClassInternetPassword", "kSecClassInternetPassword"),
            ("_kSecMatchLimit", "kSecMatchLimit"),
            ("_kSecMatchLimitOne", "kSecMatchLimitOne"),
            ("_kSecReturnAttributes", "kSecReturnAttributes"),
            ("_kSecReturnData", "kSecReturnData"),
            ("_kSecValueData", "kSecValueData"),
            (
                "_UIApplicationDidBecomeActiveNotification",
                "UIApplicationDidBecomeActiveNotification",
            ),
            (
                "_UIApplicationDidEnterBackgroundNotification",
                "UIApplicationDidEnterBackgroundNotification",
            ),
            (
                "_UIApplicationDidReceiveMemoryWarningNotification",
                "UIApplicationDidReceiveMemoryWarningNotification",
            ),
            (
                "_UIApplicationUserDidTakeScreenshotNotification",
                "UIApplicationUserDidTakeScreenshotNotification",
            ),
            (
                "_UIApplicationWillEnterForegroundNotification",
                "UIApplicationWillEnterForegroundNotification",
            ),
            (
                "_UIApplicationWillResignActiveNotification",
                "UIApplicationWillResignActiveNotification",
            ),
            (
                "_UIApplicationWillTerminateNotification",
                "UIApplicationWillTerminateNotification",
            ),
            (
                "_UIDeviceOrientationDidChangeNotification",
                "UIDeviceOrientationDidChangeNotification",
            ),
            (
                "_UIKeyboardDidShowNotification",
                "UIKeyboardDidShowNotification",
            ),
            (
                "_UIKeyboardDidHideNotification",
                "UIKeyboardDidHideNotification",
            ),
            (
                "_UIKeyboardWillShowNotification",
                "UIKeyboardWillShowNotification",
            ),
            (
                "_UIKeyboardWillHideNotification",
                "UIKeyboardWillHideNotification",
            ),
            (
                "_UIKeyboardBoundsUserInfoKey",
                "UIKeyboardBoundsUserInfoKey",
            ),
            (
                "_UIKeyboardFrameBeginUserInfoKey",
                "UIKeyboardFrameBeginUserInfoKey",
            ),
            (
                "_UIImagePickerControllerEditedImage",
                "UIImagePickerControllerEditedImage",
            ),
            (
                "_UIImagePickerControllerOriginalImage",
                "UIImagePickerControllerOriginalImage",
            ),
            ("_NSFontAttributeName", "NSFontAttributeName"),
            ("_kCTFontAttributeName", "NSFontNameAttribute"),
            (
                "_kCTForegroundColorAttributeName",
                "NSForegroundColorAttributeName",
            ),
            (
                "_kCTForegroundColorFromContextAttributeName",
                "NSForegroundColorFromContextAttributeName",
            ),
            (
                "_kCTParagraphStyleAttributeName",
                "NSParagraphStyleAttributeName",
            ),
            ("_kCTSuperscriptAttributeName", "NSSuperscriptAttributeName"),
            (
                "_kCTUnderlineStyleAttributeName",
                "NSUnderlineStyleAttributeName",
            ),
        ];
        for (symbol, value) in constants {
            if self.data_symbols.contains_key(*symbol) {
                continue;
            }
            let object = self.alloc_string(mem, value)?;
            let slot = self.alloc(8, 8)?;
            write_u64(mem, slot, object)?;
            self.data_symbols.insert((*symbol).to_string(), slot);
        }
        Ok(())
    }

    fn class_at(&self, address: u64) -> Option<&Class64> {
        let name = self.class_by_address.get(&address)?;
        self.classes
            .get(name.strip_suffix("(meta)").unwrap_or(name))
    }

    fn class_at_mut(&mut self, address: u64) -> Option<&mut Class64> {
        let name = self.class_by_address.get(&address)?;
        self.classes
            .get_mut(name.strip_suffix("(meta)").unwrap_or(name))
    }

    pub fn is_metaclass(&self, address: u64) -> bool {
        self.class_at(address)
            .is_some_and(|c| c.metaclass == address)
    }

    // A malformed image can contain a cycle before class layout validation.
    fn hierarchy<'a>(&'a self, class: &'a Class64) -> impl Iterator<Item = &'a Class64> {
        std::iter::successors(Some(class), |c| self.class_at(c.superclass?))
            .take(self.classes.len())
    }

    /// Introspection includes zero-IMP placeholders for host implementations.
    fn lookup_method_imp(&self, cls: u64, selector: &str) -> Option<(u64, bool, u64)> {
        let start = self.class_at(cls)?;
        let meta = start.metaclass == cls;
        self.hierarchy(start).find_map(|class| {
            let method = class.methods(meta).get(selector)?;
            Some((
                if meta { class.metaclass } else { class.address },
                meta,
                method.imp,
            ))
        })
    }

    fn alloc_cstring(&mut self, mem: &mut Mem64, text: &str) -> Result<u64, String> {
        let mut data = text.as_bytes().to_vec();
        data.push(0);
        let address = self.alloc(data.len() as u64, 1)?;
        mem.write_bytes(address, &data)
            .ok_or_else(|| format!("Could not write cstring at {address:#x}"))?;
        Ok(address)
    }

    fn set_method_imp(&mut self, owner: u64, class_method: bool, selector: &str, imp: u64) -> bool {
        let Some(class) = self.class_at_mut(owner) else {
            return false;
        };
        let methods = class.methods_mut(class_method);
        let Some(i) = methods.position(selector) else {
            return false;
        };
        let method = &mut methods.entries[i];
        method.imp = imp;
        true
    }

    fn refresh_cached_methods(
        &mut self,
        mem: &mut Mem64,
        owner: u64,
        class_method: bool,
        selector: &str,
        imp: u64,
    ) {
        let pointers: Vec<u64> = self
            .guest_methods
            .iter()
            .filter(|(_, reference)| {
                reference.owner == owner
                    && reference.class_method == class_method
                    && reference.selector == selector
            })
            .map(|(pointer, _)| *pointer)
            .collect();
        for pointer in pointers {
            let _ = write_u64(mem, pointer + 16, imp);
        }
    }

    fn method_struct_for(
        &mut self,
        mem: &mut Mem64,
        cls: u64,
        selector_name: &str,
    ) -> Result<Option<u64>, String> {
        let Some((owner, class_method, imp)) = self.lookup_method_imp(cls, selector_name) else {
            return Ok(None);
        };
        let key = (cls, self.is_metaclass(cls), selector_name.to_string());
        if let Some(&pointer) = self.method_cache.get(&key) {
            // Keep the cached struct in sync if the method was swizzled.
            let _ = write_u64(mem, pointer + 16, imp);
            return Ok(Some(pointer));
        }
        let name_ptr = self.intern_selector(mem, selector_name)?;
        let types_ptr = self.alloc_cstring(mem, "")?;
        let pointer = self.alloc(24, 8)?;
        write_u64(mem, pointer, name_ptr)?;
        write_u64(mem, pointer + 8, types_ptr)?;
        write_u64(mem, pointer + 16, imp)?;
        self.guest_methods.insert(
            pointer,
            GuestMethodRef {
                owner,
                class_method,
                selector: selector_name.to_string(),
            },
        );
        self.method_cache.insert(key, pointer);
        Ok(Some(pointer))
    }

    pub fn class_get_instance_method(
        &mut self,
        mem: &mut Mem64,
        cls: u64,
        selector: u64,
    ) -> Result<u64, String> {
        if cls == 0 || selector == 0 {
            return Ok(0);
        }
        let name = read_cstr(mem, selector)?;
        Ok(self.method_struct_for(mem, cls, &name)?.unwrap_or(0))
    }

    pub fn class_get_class_method(
        &mut self,
        mem: &mut Mem64,
        cls: u64,
        selector: u64,
    ) -> Result<u64, String> {
        if cls == 0 || selector == 0 {
            return Ok(0);
        }
        let name = read_cstr(mem, selector)?;
        let meta = if self.is_metaclass(cls) {
            cls
        } else {
            match self
                .class_by_address
                .get(&cls)
                .and_then(|name| self.classes.get(name))
            {
                Some(class) => class.metaclass,
                None => return Ok(0),
            }
        };
        Ok(self.method_struct_for(mem, meta, &name)?.unwrap_or(0))
    }

    pub fn class_get_method_implementation(&self, cls: u64, selector: u64, mem: &Mem64) -> u64 {
        if cls == 0 || selector == 0 {
            return 0;
        }
        let Ok(name) = read_cstr(mem, selector) else {
            return 0;
        };
        self.lookup_method_imp(cls, &name)
            .map(|(_, _, imp)| imp)
            .unwrap_or(0)
    }

    pub fn class_add_method(
        &mut self,
        mem: &Mem64,
        cls: u64,
        selector: u64,
        imp: u64,
        types: u64,
    ) -> Result<bool, String> {
        if cls == 0 || selector == 0 {
            return Ok(false);
        }
        let name = read_cstr(mem, selector)?;
        let types_string = if types == 0 {
            String::new()
        } else {
            read_cstr(mem, types).unwrap_or_default()
        };
        let Some(class) = self.class_at_mut(cls) else {
            return Ok(false);
        };
        let methods = class.methods_mut(class.metaclass == cls);
        if methods.get(&name).is_some() {
            return Ok(false);
        }
        methods.push(Method64 {
            name,
            types: types_string,
            imp,
        });
        Ok(true)
    }

    pub fn class_replace_method(
        &mut self,
        mem: &mut Mem64,
        cls: u64,
        selector: u64,
        imp: u64,
        types: u64,
    ) -> Result<u64, String> {
        if cls == 0 || selector == 0 {
            return Ok(0);
        }
        let name = read_cstr(mem, selector)?;
        let Some(class) = self.class_at_mut(cls) else {
            return Ok(0);
        };
        let class_method = class.metaclass == cls;
        let methods = class.methods_mut(class_method);
        if let Some(i) = methods.position(&name) {
            let method = &mut methods.entries[i];
            let previous = method.imp;
            method.imp = imp;
            if types != 0 {
                if let Ok(types_string) = read_cstr(mem, types) {
                    method.types = types_string;
                }
            }
            self.refresh_cached_methods(mem, cls, class_method, &name, imp);
            Ok(previous)
        } else {
            methods.push(Method64 {
                name: name.clone(),
                types: if types == 0 {
                    String::new()
                } else {
                    read_cstr(mem, types).unwrap_or_default()
                },
                imp,
            });
            self.refresh_cached_methods(mem, cls, class_method, &name, imp);
            Ok(0)
        }
    }

    pub fn method_get_implementation(&self, mem: &Mem64, method: u64) -> u64 {
        if method == 0 {
            0
        } else {
            read_u64(mem, method + 16).unwrap_or(0)
        }
    }

    pub fn method_set_implementation(&mut self, mem: &mut Mem64, method: u64, imp: u64) -> u64 {
        if method == 0 {
            return 0;
        }
        let previous = read_u64(mem, method + 16).unwrap_or(0);
        let _ = write_u64(mem, method + 16, imp);
        if let Some(reference) = self.guest_methods.get(&method).cloned() {
            self.set_method_imp(
                reference.owner,
                reference.class_method,
                &reference.selector,
                imp,
            );
            self.refresh_cached_methods(
                mem,
                reference.owner,
                reference.class_method,
                &reference.selector,
                imp,
            );
        }
        previous
    }

    pub fn method_exchange_implementations(
        &mut self,
        mem: &mut Mem64,
        first: u64,
        second: u64,
    ) -> Result<(), String> {
        if first == 0 || second == 0 || first == second {
            return Ok(());
        }
        let first_imp = read_u64(mem, first + 16)?;
        let second_imp = read_u64(mem, second + 16)?;
        let first_ref = self.guest_methods.get(&first).cloned();
        let second_ref = self.guest_methods.get(&second).cloned();
        if let Some(reference) = first_ref.as_ref() {
            self.set_method_imp(
                reference.owner,
                reference.class_method,
                &reference.selector,
                second_imp,
            );
            self.refresh_cached_methods(
                mem,
                reference.owner,
                reference.class_method,
                &reference.selector,
                second_imp,
            );
        }
        if let Some(reference) = second_ref.as_ref() {
            self.set_method_imp(
                reference.owner,
                reference.class_method,
                &reference.selector,
                first_imp,
            );
            self.refresh_cached_methods(
                mem,
                reference.owner,
                reference.class_method,
                &reference.selector,
                first_imp,
            );
        }
        write_u64(mem, first + 16, second_imp)?;
        write_u64(mem, second + 16, first_imp)?;
        Ok(())
    }

    pub fn class_name_cstring(&mut self, mem: &mut Mem64, cls: u64) -> Result<u64, String> {
        if let Some(&pointer) = self.class_name_cstrings.get(&cls) {
            return Ok(pointer);
        }
        let Some(name) = self.class_by_address.get(&cls).cloned() else {
            return Ok(0);
        };
        let pointer = self.alloc_cstring(mem, &name)?;
        self.class_name_cstrings.insert(cls, pointer);
        Ok(pointer)
    }

    pub fn class_get_superclass(&self, cls: u64) -> u64 {
        let Some(class) = self.class_at(cls) else {
            return 0;
        };
        if class.metaclass == cls {
            class
                .superclass
                .and_then(|superclass| {
                    let super_name = self.class_by_address.get(&superclass)?;
                    Some(self.classes.get(super_name)?.metaclass)
                })
                .unwrap_or(0)
        } else {
            class.superclass.unwrap_or(0)
        }
    }

    pub fn class_get_instance_size(&self, cls: u64) -> u64 {
        self.class_at(cls)
            .map(|class| class.instance_size)
            .unwrap_or(0)
    }

    pub fn object_get_class_address(&self, mem: &Mem64, object: u64) -> u64 {
        if object == 0 {
            return 0;
        }
        if let Some(name) = self.class_by_address.get(&object) {
            if let Some(class) = self.classes.get(name) {
                if class.address == object {
                    return class.metaclass;
                }
                return object;
            }
        }
        read_u64(mem, object).unwrap_or(0)
    }

    pub fn resolve_symbol(&mut self, symbol: &str) -> Option<u64> {
        if let Some(&slot) = self.data_symbols.get(symbol) {
            return Some(slot);
        }
        // Constant CFStrings store this class reference in their isa slot.
        if symbol == "___CFConstantStringClassReference" {
            return self.class_address("__NSCFConstantString");
        }
        // Block literals in images use libSystem's block classes as their isa.
        // Represent them with stub classes so objc_msgSend/retain/release can
        // dispatch block objects without an unknown-isa failure.
        if matches!(
            symbol,
            "__NSConcreteGlobalBlock" | "__NSConcreteStackBlock" | "__NSConcreteMallocBlock"
        ) {
            return self.stub_class(symbol).ok();
        }
        // libobjc exports the empty cache/vtable constants as zeroed data.
        // Give imports a stable writable zero slot, matching the 32-bit HLE's
        // NullPtr host constant instead of treating them as missing symbols.
        if symbol == "__objc_empty_cache" || symbol == "__objc_empty_vtable" {
            if let Some(&slot) = self.data_symbols.get(symbol) {
                return Some(slot);
            }
            let slot = self.alloc(8, 8).ok()?;
            self.data_symbols.insert(symbol.to_string(), slot);
            return Some(slot);
        }
        if let Some(name) = symbol.strip_prefix("_OBJC_CLASS_$_") {
            if let Some(address) = self.class_address(name) {
                return Some(address);
            }
            return self.stub_class(name).ok();
        }
        if let Some(name) = symbol.strip_prefix("_OBJC_METACLASS_$_") {
            if let Some(address) = self.classes.get(name).map(|class| class.metaclass) {
                return Some(address);
            }
            let address = self.stub_class(name).ok()?;
            let _ = address;
            return self.classes.get(name).map(|class| class.metaclass);
        }
        None
    }

    /// Create a message-absorbing class for an imported-but-missing class.
    pub fn stub_class(&mut self, name: &str) -> Result<u64, String> {
        if let Some(existing) = self.classes.get(name) {
            return Ok(existing.address);
        }
        let class_address = self.alloc(40, 8)?;
        let metaclass_address = self.alloc(40, 8)?;
        let class = Class64 {
            name: name.to_string(),
            address: class_address,
            metaclass: metaclass_address,
            // Unknown imported classes still inherit NSObject's alloc/new/
            // init/release; only their own API is missing.
            superclass: self.classes.get("NSObject").map(|class| class.address),
            instance_methods: MethodList::default(),
            class_methods: MethodList::default(),
            instance_size: DEFAULT_INSTANCE_SIZE,
            instance_start: DEFAULT_INSTANCE_SIZE,
            ivar_offsets: Vec::new(),
            is_stub: true,
        };
        self.class_by_address
            .insert(class_address, name.to_string());
        self.class_by_address
            .insert(metaclass_address, name.to_string());
        self.classes.insert(name.to_string(), class);
        log!("Using stub class {name} (all messages return nil)");
        Ok(class_address)
    }

    /// Re-read `class_t.superclass` after dyld has written classrefs. Classes
    /// are parsed before binding so that `_OBJC_CLASS_$_Foo` resolves to the
    /// real class rather than a stub; that leaves imported superclass pointers
    /// null until this second pass.
    pub fn refresh_superclasses(&mut self, mem: &Mem64) -> Result<(), String> {
        for class in self.classes.values_mut() {
            // Only image classes have a `class_t` in guest memory; HLE and
            // stub classes live in the host-side arena and keep the
            // superclass recorded when they were registered.
            if class.is_stub || class.address >= OBJC64_ARENA_BASE {
                continue;
            }
            let superclass = read_u64(mem, class.address + 8)?;
            class.superclass = if superclass == 0 {
                None
            } else {
                Some(superclass)
            };
        }
        Ok(())
    }

    /// Slide non-fragile ivar offset variables the way libobjc's
    /// `moveIvars` does when a class is realized.
    ///
    /// An ARM64 image stores each class's own ivars relative to the
    /// superclass size the linker saw. When the superclass realized at
    /// runtime is larger (a host class with a different size, or a guest
    /// superclass that was itself slid), every ivar offset variable of the
    /// subclass has to move up by the difference. Without this a subclass
    /// ivar aliases a superclass ivar with the same static offset: in
    /// Fieldrunners `BITCrashManager::_crashCallBacks` (56) overlapped
    /// `BITHockeyBaseManager::_appIdentifier` (56), so the crash reporter
    /// saw the app identifier CFString as its callbacks struct and asserted.
    pub fn realize_class_layout(&mut self, mem: &mut Mem64) -> Result<usize, String> {
        let mut sizes = HashMap::new();
        let mut stack = Vec::new();
        let mut slid = 0;
        let names: Vec<String> = self.classes.keys().cloned().collect();
        for name in names {
            self.realize_one_class(&name, mem, &mut sizes, &mut stack, &mut slid)?;
        }
        Ok(slid)
    }

    fn realize_one_class(
        &mut self,
        name: &str,
        mem: &mut Mem64,
        sizes: &mut HashMap<String, u64>,
        stack: &mut Vec<String>,
        slid: &mut usize,
    ) -> Result<u64, String> {
        if let Some(size) = sizes.get(name) {
            return Ok(*size);
        }
        if stack.iter().any(|pending| pending == name) {
            return Err(format!("ObjC class hierarchy cycle at {name}"));
        }
        let Some(class) = self.classes.get(name) else {
            return Ok(DEFAULT_INSTANCE_SIZE);
        };
        // Host-provided and stub classes already have their final layout.
        if class.is_stub || class.address >= OBJC64_ARENA_BASE {
            sizes.insert(name.to_string(), class.instance_size);
            return Ok(class.instance_size);
        }
        let super_name = class
            .superclass
            .and_then(|address| self.class_by_address.get(&address).cloned());
        // Only image-defined superclasses have a layout we can trust. Host
        // classes carry synthetic sizes and image classes whose superclass
        // is external were already laid out by the linker against the real
        // OS class sizes; sliding against a synthetic superclass size would
        // move ivars whose static offsets verified paths and HLE intercepts
        // rely on.
        let super_is_guest = super_name
            .as_deref()
            .and_then(|super_name| self.classes.get(super_name))
            .is_some_and(|super_class| {
                !super_class.is_stub && super_class.address < OBJC64_ARENA_BASE
            });
        let super_size = if let Some(super_name) = super_name.filter(|_| super_is_guest) {
            stack.push(name.to_string());
            let size = self.realize_one_class(&super_name, mem, sizes, stack, slid)?;
            stack.pop();
            size
        } else {
            0
        };
        let class = self
            .classes
            .get_mut(name)
            .expect("layout cannot remove classes");
        let mut size = class.instance_size;
        if super_size > class.instance_start {
            let diff = super_size - class.instance_start;
            for offset_ptr in &class.ivar_offsets {
                let Some(bytes) = mem.read_bytes(*offset_ptr, 4) else {
                    continue;
                };
                let old = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                let shifted = old as u64 + diff;
                if mem
                    .write_bytes(*offset_ptr, &(shifted as u32).to_le_bytes())
                    .is_none()
                {
                    return Err(format!(
                        "could not slide ivar offset {old} at {offset_ptr:#x} class {name}"
                    ));
                }
                *slid += 1;
            }
            class.instance_start = super_size;
            size += diff;
            class.instance_size = size;
        }
        sizes.insert(name.to_string(), size);
        Ok(size)
    }

    /// Parse `__objc_classlist` from an image. Call before dyld binding so
    /// class symbols resolve to real classes; call
    /// [`Self::refresh_superclasses`] afterwards to pick up bound superclass
    /// pointers.
    pub fn load_image(&mut self, image: &LoadedImage64, mem: &Mem64) -> Result<usize, String> {
        self.load_image_names(image, mem).map(|names| names.len())
    }

    /// Like [`Self::load_image`], but returns the names of the classes that
    /// were registered in class-list order. The framework loader uses this
    /// list for `+load` dispatch and principal-class validation.
    pub fn load_image_names(
        &mut self,
        image: &LoadedImage64,
        mem: &Mem64,
    ) -> Result<Vec<String>, String> {
        // A valid image can contain no Objective-C classes at all, for
        // example a small Objective-C launcher whose classes live in an
        // embedded framework. Treat a missing section as an empty class list.
        let Some(section) = image
            .sections
            .iter()
            .find(|section| section.sectname == "__objc_classlist")
        else {
            log!(
                "ObjC64 image {:?} has no __objc_classlist section; loading 0 classes",
                image.name
            );
            return Ok(Vec::new());
        };
        if section.size % 8 != 0 {
            return Err("__objc_classlist size is not a multiple of 8".into());
        }
        let mut names = Vec::new();
        for i in 0..section.size / 8 {
            let entry = section.addr + i * 8;
            let class_address = read_u64(mem, entry)?;
            if class_address == 0 {
                continue;
            }
            match self.parse_class(class_address, mem) {
                Ok(name) => names.push(name),
                Err(e) => {
                    // One malformed class must not hide the rest; report it
                    // and keep going, like a real runtime skipping a category
                    // whose load failed.
                    log!("Skipping ObjC class at {class_address:#x}: {e}");
                }
            }
        }
        Ok(names)
    }

    /// Guest `+load` implementation for a class registered from an image, if
    /// the class has an Objective-C `+load` method. Returns `(class_t, imp)`.
    pub fn class_method_guest_imp(&self, class_name: &str, selector: &str) -> Option<(u64, u64)> {
        let class = self.classes.get(class_name)?;
        Some((class.address, class.class_methods.guest_imp(selector)?))
    }

    /// Register a new NSBundle instance object for a framework/bundle path.
    pub fn register_bundle_object(&mut self, mem: &mut Mem64, path: &str) -> Result<u64, String> {
        let class = self
            .class_address("NSBundle")
            .ok_or("NSBundle is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.bundle_paths.insert(object, path.to_string());
        Ok(object)
    }

    pub fn bundle_object_path(&self, object: u64) -> Option<&str> {
        self.bundle_paths.get(&object).map(String::as_str)
    }

    /// Parse one 64-bit `class_t`. Public so tests can build metadata by hand.
    pub fn parse_class(&mut self, address: u64, mem: &Mem64) -> Result<String, String> {
        if let Some(name) = self.class_by_address.get(&address) {
            return Ok(name.clone());
        }
        let metaclass = read_u64(mem, address)?;
        let superclass = read_u64(mem, address + 8)?;
        // class_data_bits_t stores Swift/other flags in the low bits.
        let data = read_u64(mem, address + 32)? & 0x0000_7fff_ffff_fff8;
        if data == 0 {
            return Err("class_t has null data pointer".into());
        }
        let flags = read_u32(mem, data)?;
        let instance_start = read_u32(mem, data + 4)? as u64;
        let instance_size = read_u32(mem, data + 8)? as u64;
        let name_ptr = read_u64(mem, data + 24)?;
        let methods_ptr = read_u64(mem, data + 32)?;
        let ivars_ptr = read_u64(mem, data + 48)?;
        let mut ivar_offsets = Vec::new();
        if ivars_ptr != 0 {
            let entsize = read_u32(mem, ivars_ptr)? as u64;
            let count = read_u32(mem, ivars_ptr + 4)? as u64;
            if (24..=128).contains(&entsize) && count <= 4096 {
                for index in 0..count {
                    let entry = ivars_ptr + 8 + index * entsize;
                    let offset_ptr = read_u64(mem, entry)?;
                    if offset_ptr != 0 {
                        ivar_offsets.push(offset_ptr);
                    }
                }
            }
        }
        let name = read_cstr(mem, name_ptr)?;
        let instance_methods = if methods_ptr != 0 {
            parse_method_list(mem, methods_ptr)?
        } else {
            Vec::new()
        };

        // Class methods live in the metaclass's rodata. `RO_META` (0x1) is
        // expected there; ignore the flag otherwise.
        let mut class_methods = Vec::new();
        if metaclass != 0 && metaclass != address {
            let meta_data = read_u64(mem, metaclass + 32)? & 0x0000_7fff_ffff_fff8;
            if meta_data != 0 {
                let _meta_flags = read_u32(mem, meta_data)?;
                let meta_methods = read_u64(mem, meta_data + 32)?;
                if meta_methods != 0 {
                    class_methods = parse_method_list(mem, meta_methods)?;
                }
            }
        }

        let class = Class64 {
            name: name.clone(),
            address,
            metaclass,
            superclass: if superclass == 0 {
                None
            } else {
                Some(superclass)
            },
            instance_methods: instance_methods.into(),
            class_methods: class_methods.into(),
            instance_size: instance_size.max(DEFAULT_INSTANCE_SIZE),
            instance_start,
            ivar_offsets,
            is_stub: false,
        };
        self.class_by_address.insert(address, name.clone());
        if metaclass != 0 {
            self.class_by_address
                .insert(metaclass, format!("{name}(meta)"));
        }
        let _ = flags;
        self.classes.insert(name.clone(), class);
        Ok(name)
    }

    fn selector_name(&mut self, mem: &Mem64, address: u64) -> Result<String, String> {
        if let Some(name) = self.selectors.get(&address) {
            return Ok(name.clone());
        }
        let name = read_cstr(mem, address)?;
        self.selectors.insert(address, name.clone());
        Ok(name)
    }

    /// Intern a selector string in guest memory so host code can send
    /// messages through the same `objc_msgSend` path guest code uses.
    pub fn intern_selector(&mut self, mem: &mut Mem64, name: &str) -> Result<u64, String> {
        if let Some(address) = self.interned_selectors.get(name) {
            return Ok(*address);
        }
        let mut data = name.as_bytes().to_vec();
        data.push(0);
        let address = self.alloc(data.len() as u64, 1)?;
        mem.write_bytes(address, &data)
            .ok_or_else(|| format!("Could not write selector {name} at {address:#x}"))?;
        self.interned_selectors.insert(name.to_string(), address);
        self.selectors.insert(address, name.to_string());
        Ok(address)
    }

    /// Resolve a message without invoking it. Host code uses this to decide
    /// between a native call and a guest call.
    pub fn debug_stats(&self) -> String {
        format!(
            "calls={} objs={} arena={} refs={} recog={} effects={} scache={} datas={} nums={} dates={} arrays={} dicts={} sel={} isel={} inv={} fonts={} xml={}",
            self.calls.len(),
            self.objects.len(),
            self.arena_sizes.len(),
            self.refcounts.len(),
            self.unrecognized.len(),
            self.effects.len(),
            self.string_cache.len(),
            self.datas.len(),
            self.numbers.len(),
            self.dates.len(),
            self.arrays.len(),
            self.dictionaries.len(),
            self.selectors.len(),
            self.interned_selectors.len(),
            self.invocations.len(),
            self.fonts.len(),
            self.xml_objects.len()
        )
    }

    /// Record a guest message for diagnostics, keeping the history bounded so
    /// long Unity sessions do not grow native memory without limit.
    fn push_call(&mut self, call: MessageCall) {
        const MAX_CALL_HISTORY: usize = 4096;
        if self.calls.len() >= MAX_CALL_HISTORY {
            self.calls.drain(0..MAX_CALL_HISTORY / 2);
        }
        self.calls.push(call);
    }

    pub fn lookup_method(
        &mut self,
        mem: &Mem64,
        receiver: u64,
        selector: u64,
    ) -> Result<(String, Dispatch64), String> {
        self.lookup_method_with_start(mem, receiver, selector, None)
    }

    /// Like `lookup_method`, but can start the method search at a chosen
    /// class instead of the receiver's isa. `objc_msgSendSuper2` passes the
    /// class that defines the calling method; the search starts at its
    /// superclass.
    pub fn lookup_method_with_start(
        &mut self,
        mem: &Mem64,
        receiver: u64,
        selector: u64,
        forced_start: Option<(u64, bool)>,
    ) -> Result<(String, Dispatch64), String> {
        let selector = self.selector_name(mem, selector)?;
        if receiver == 0 {
            self.push_call(MessageCall {
                receiver,
                class: "nil".into(),
                selector: selector.clone(),
                class_method: false,
            });
            return Ok((
                selector,
                Dispatch64::Unknown {
                    class: "nil".into(),
                },
            ));
        }

        let (target, is_class) = self.receiver_class(mem, receiver)?;
        let (class_address, class_method) = forced_start.unwrap_or((target.address, is_class));
        let start = if forced_start.is_some() {
            self.class_at(class_address)
        } else {
            Some(target)
        };
        let resolved = start.and_then(|c| self.resolve(c, &selector, class_method, false));
        let dispatch = match resolved {
            Some((owner, Implementation::Native(method))) => {
                if debug_objc_class(&owner.name) {
                    log!(
                        "trace {}{} receiver={receiver:#x} class={}",
                        if class_method { "+" } else { "-" },
                        selector,
                        owner.name
                    );
                }
                Dispatch64::Native {
                    class: owner.name.clone(),
                    method,
                    class_address,
                    receiver_is_class: class_method,
                }
            }
            Some((owner, Implementation::Guest(imp))) => Dispatch64::Guest {
                class: owner.name.clone(),
                imp,
            },
            None => {
                let class = self
                    .class_by_address
                    .get(&class_address)
                    .cloned()
                    .unwrap_or_default();
                let key = format!("{}{}", if class_method { "+" } else { "-" }, selector);
                let count = self.unrecognized.entry(key).or_default();
                *count += 1;
                if *count == 1 {
                    log!(
                        "objc_msgSend: unrecognized selector {}{} on {receiver:#x} ({class})",
                        if class_method { "+" } else { "-" },
                        selector
                    );
                }
                Dispatch64::Unknown { class }
            }
        };
        let class = match &dispatch {
            Dispatch64::Native { class, .. }
            | Dispatch64::Guest { class, .. }
            | Dispatch64::Unknown { class } => class.clone(),
        };
        self.push_call(MessageCall {
            receiver,
            class,
            selector: selector.clone(),
            class_method,
        });
        Ok((selector, dispatch))
    }

    fn receiver_class(&self, mem: &Mem64, receiver: u64) -> Result<(&Class64, bool), String> {
        if let Some(name) = self.class_by_address.get(&receiver) {
            return self
                .classes
                .get(name.strip_suffix("(meta)").unwrap_or(name))
                .map(|c| (c, true))
                .ok_or_else(|| format!("Class name {name} has no class_t"));
        }
        let isa = read_u64(mem, receiver)?;
        self.class_at(isa)
            .map(|c| (c, false))
            .ok_or_else(|| format!("Object at {receiver:#x} has unknown isa {isa:#x}"))
    }

    fn resolve<'a>(
        &'a self,
        start: &'a Class64,
        selector: &str,
        meta: bool,
        stop_at_stub: bool,
    ) -> Option<(&'a Class64, Implementation)> {
        for class in self.hierarchy(start) {
            if stop_at_stub && class.is_stub {
                break;
            }
            if let Some(method) = self
                .native_method(&class.name, selector, meta)
                .filter(|method| self.deep_foundation || !is_deep_foundation_method(*method))
            {
                return Some((class, Implementation::Native(method)));
            }
            if let Some(imp) = class.methods(meta).guest_imp(selector) {
                return Some((class, Implementation::Guest(imp)));
            }
        }
        None
    }

    pub fn responds_to_selector(
        &self,
        mem: &Mem64,
        receiver: u64,
        selector: &str,
    ) -> Result<bool, String> {
        if receiver == 0 {
            return Ok(false);
        }
        let (class, meta) = self.receiver_class(mem, receiver)?;
        // A stub can inherit safe NSObject operations, but must not advertise them.
        Ok(self.resolve(class, selector, meta, true).is_some())
    }

    pub fn class_instances_respond_to_selector(&self, class_name: &str, selector: &str) -> bool {
        self.classes
            .get(class_name)
            .is_some_and(|c| self.resolve(c, selector, false, false).is_some())
    }

    /// `objc_msgSend(receiver, selector, ...)` with native-only dispatch.
    /// Guest-implemented methods are reported as a blocker; the ARM64 session
    /// uses [`Self::lookup_method`] to invoke them.
    pub fn msg_send(
        &mut self,
        mem: &mut Mem64,
        receiver: u64,
        selector: u64,
        args: &[u64],
    ) -> Result<u64, String> {
        let (selector_name, dispatch) = self.lookup_method(mem, receiver, selector)?;
        match dispatch {
            Dispatch64::Native {
                method,
                class_address,
                receiver_is_class,
                ..
            } => self.call_native(
                method,
                mem,
                receiver,
                class_address,
                receiver_is_class,
                args,
            ),
            Dispatch64::Guest { class, imp } => Err(format!(
                "Guest method -[{class} {selector_name}] at {imp:#x} needs the ARM64 guest-call bridge"
            )),
            Dispatch64::Unknown { .. } => Ok(0),
        }
    }

    /// Allocate an instance of `class_address` the way `+alloc` does.
    pub fn alloc_for_class(&mut self, mem: &mut Mem64, class_address: u64) -> Result<u64, String> {
        let class_name = self
            .class_by_address
            .get(&class_address)
            .ok_or_else(|| {
                format!(
                    "alloc receiver {class_address:#x} is not a class object (object class {:?})",
                    self.objects.get(&class_address)
                )
            })?
            .clone();
        let size = self
            .classes
            .get(&class_name)
            .map(|class| class.instance_size)
            .unwrap_or(DEFAULT_INSTANCE_SIZE);
        if self.trace_arena {
            static OBJ_ALLOCS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = OBJ_ALLOCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n < 16 || n % 4096 == 0 {
                eprintln!("[objc-object] n={n} class={class_name} size={size}");
            }
        }
        let instance_size = size.max(DEFAULT_INSTANCE_SIZE);
        let instance = self.alloc(instance_size, 16)?;
        // `+alloc` returns zero-initialised storage. Reused arena blocks can
        // contain stale bytes (often leftover string contents); without this,
        // synthesized getters for ivars the guest never wrote (for example
        // UniWebView's `_topConstraint`) return garbage pointers.
        mem.fill_pattern(instance, &[0], instance_size)
            .ok_or("could not zero newly allocated ObjC object")?;
        write_u64(mem, instance, class_address)?;
        if self.deep_foundation {
            self.ensure_backing(instance, &class_name);
        }
        self.objects.insert(instance, class_name.clone());
        self.refcounts.insert(instance, 1);
        if class_name == "UITextField" {
            self.ensure_text_field(instance);
        }
        if class_name == "UIWindow" {
            self.windows.push(instance);
            self.effects.push(HostEffect::WindowCreated(instance));
        }
        Ok(instance)
    }

    /// Give a freshly allocated collection its empty backing store. Real
    /// Foundation does this in `+alloc`/`-init`, and without it an object made
    /// with `[[NSMutableArray alloc] init]` answers every accessor with nil:
    /// the guest's first `-count` or `-appendBytes:length:` then turns into a
    /// null dereference further up the call chain.
    fn ensure_backing(&mut self, instance: u64, class_name: &str) {
        match class_name {
            "NSArray" | "NSMutableArray" => {
                self.arrays.entry(instance).or_default();
            }
            "NSDictionary" | "NSMutableDictionary" => {
                self.dictionaries.entry(instance).or_default();
            }
            "NSSet" | "NSMutableSet" => {
                self.sets.entry(instance).or_default();
            }
            "NSData" | "NSMutableData" => {
                self.datas.entry(instance).or_default();
            }
            "NSNumber" => {
                self.numbers.entry(instance).or_default();
            }
            _ => {}
        }
    }

    fn ensure_text_field(&mut self, instance: u64) -> &mut TextField64 {
        self.text_fields
            .entry(instance)
            .or_insert_with(|| TextField64 {
                enabled: true,
                ..TextField64::default()
            })
    }

    pub fn text_field_text(&self, receiver: u64) -> String {
        self.text_fields
            .get(&receiver)
            .map(|field| field.text.clone())
            .unwrap_or_default()
    }

    pub fn set_text_field_text(&mut self, receiver: u64, text: String) {
        self.ensure_text_field(receiver).text = text;
    }

    pub fn text_field_delegate(&self, receiver: u64) -> u64 {
        self.text_fields
            .get(&receiver)
            .map_or(0, |field| field.delegate)
    }

    pub fn text_field_editing(&self, receiver: u64) -> bool {
        self.text_fields
            .get(&receiver)
            .is_some_and(|field| field.editing)
    }

    pub fn set_text_field_editing(&mut self, receiver: u64, editing: bool) {
        let field = self.ensure_text_field(receiver);
        field.editing = editing;
        field.first_responder = editing;
        if editing {
            self.text_input_responder = receiver;
        } else if self.text_input_responder == receiver {
            self.text_input_responder = 0;
        }
    }

    pub fn text_field_targets(&self, receiver: u64) -> Vec<(u64, u64, u64)> {
        self.text_fields
            .get(&receiver)
            .map(|field| field.targets.clone())
            .unwrap_or_default()
    }

    pub fn is_alert_view_instance(&self, mem: &Mem64, receiver: u64) -> bool {
        if receiver == 0 || self.is_class_address(receiver) {
            return false;
        }
        if self.alert_views.contains_key(&receiver) {
            return true;
        }
        let Some(alert_class) = self.class_address("UIAlertView") else {
            return false;
        };
        let Ok(isa) = read_u64(mem, receiver) else {
            return false;
        };
        let isa = isa & 0x0000_ffff_ffff_fff8;
        self.class_is_subclass_of(isa, alert_class)
    }

    pub fn is_text_view_instance(&self, mem: &Mem64, receiver: u64) -> bool {
        if receiver == 0 || self.is_class_address(receiver) {
            return false;
        }
        let Some(tv_class) = self.class_address("UITextView") else {
            return false;
        };
        let Ok(isa) = read_u64(mem, receiver) else {
            return false;
        };
        let isa = isa & 0x0000_ffff_ffff_fff8;
        self.class_is_subclass_of(isa, tv_class)
    }

    pub fn is_text_input_instance(&self, mem: &Mem64, receiver: u64) -> bool {
        if receiver == 0 || self.is_class_address(receiver) {
            return false;
        }
        let Ok(isa) = read_u64(mem, receiver) else {
            return false;
        };
        let isa = isa & 0x0000_ffff_ffff_fff8;
        if let Some(tf_class) = self.class_address("UITextField") {
            if self.class_is_subclass_of(isa, tf_class) {
                return true;
            }
        }
        if let Some(tv_class) = self.class_address("UITextView") {
            if self.class_is_subclass_of(isa, tv_class) {
                return true;
            }
        }
        false
    }

    pub fn alert_view_delegate(&self, receiver: u64) -> u64 {
        self.alert_views
            .get(&receiver)
            .map_or(0, |alert| alert.delegate)
    }

    pub fn alert_view_default_button_index(&self, receiver: u64) -> i64 {
        self.alert_views.get(&receiver).map_or(0, |alert| {
            if alert.cancel_button_index >= 0 {
                alert.cancel_button_index
            } else {
                0
            }
        })
    }

    pub fn alert_view_set_visible(&mut self, receiver: u64, visible: bool) {
        self.alert_views.entry(receiver).or_default().visible = visible;
    }

    pub fn alert_view_summary(&self, mem: &Mem64, receiver: u64) -> (String, String, usize, u64) {
        let Some(alert) = self.alert_views.get(&receiver) else {
            return (String::new(), String::new(), 0, 0);
        };
        let title = self
            .read_string_object(mem, alert.title)
            .ok()
            .flatten()
            .unwrap_or_default();
        let message = self
            .read_string_object(mem, alert.message)
            .ok()
            .flatten()
            .unwrap_or_default();
        (title, message, alert.button_titles.len(), alert.delegate)
    }

    pub fn notification_observers_matching(
        &self,
        mem: &Mem64,
        name: &str,
        object: u64,
    ) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        for &(observer, selector, observer_name, observer_object) in &self.notification_observers {
            if observer_object != 0 && observer_object != object {
                continue;
            }
            if observer_name != 0 {
                let matches = self
                    .read_string_object(mem, observer_name)
                    .ok()
                    .flatten()
                    .is_some_and(|registered| registered == name);
                if !matches {
                    continue;
                }
            }
            out.push((observer, selector));
        }
        out
    }

    #[track_caller]
    pub fn alloc_string(&mut self, mem: &mut Mem64, text: &str) -> Result<u64, String> {
        static STRING_ALLOCS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        if self.trace_arena {
            let n = STRING_ALLOCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n < 8 || n % 512 == 0 {
                let loc = std::panic::Location::caller();
                let preview: String = text.chars().take(40).collect();
                eprintln!(
                    "[objc-string] n={n} len={} caller={}:{} text={preview:?}",
                    text.len(),
                    loc.file(),
                    loc.line()
                );
            }
        }
        if text.len() <= 64 {
            if let Some(&cached) = self.string_cache.get(text) {
                return Ok(cached);
            }
        }
        let class = self
            .class_address("NSString")
            .ok_or("NSString is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.write_string_object(mem, object, text)?;
        if text.len() <= 64 && self.string_cache.len() < 4096 {
            self.string_cache.insert(text.to_string(), object);
            // Cached strings are shared by every caller; never let a guest
            // release recycle the object under the cache.
            self.refcounts.insert(object, u32::MAX);
        }
        Ok(object)
    }

    fn write_string_object(
        &mut self,
        mem: &mut Mem64,
        object: u64,
        text: &str,
    ) -> Result<(), String> {
        // A cached immutable string must not stay in the cache if some guest
        // mutable-string operation rewrites this object in place.
        // Only interned strings are pinned. Fresh and ordinary mutable
        // objects cannot alias a cache entry, even after arena reuse.
        if self.refcounts.get(&object) == Some(&u32::MAX) {
            self.string_cache.retain(|_, value| *value != object);
        }
        let bytes = text.as_bytes();
        let cstr = self.alloc(bytes.len() as u64 + 1, 1)?;
        mem.write_bytes(cstr, bytes)
            .ok_or_else(|| format!("Could not write string at {cstr:#x}"))?;
        mem.write_u8(cstr + bytes.len() as u64, 0)
            .ok_or_else(|| format!("Could not terminate string at {cstr:#x}"))?;
        write_u64(mem, object + 8, 0)?;
        write_u64(mem, object + 16, cstr)?;
        write_u64(mem, object + 24, bytes.len() as u64)?;
        Ok(())
    }

    pub fn read_string_object(&self, mem: &Mem64, object: u64) -> Result<Option<String>, String> {
        if object == 0 {
            return Ok(None);
        }
        let isa = read_u64(mem, object)?;
        if !self
            .class_by_address
            .get(&isa)
            .is_some_and(|name| name.contains("String"))
        {
            return Ok(None);
        }
        let flags = read_u64(mem, object + 8).unwrap_or(0);
        let cstr = read_u64(mem, object + 16)?;
        if cstr == 0 {
            return Ok(Some(String::new()));
        }
        // Strings created by our runtime store their byte length at +24 and
        // may be much longer than the 4 KiB read_cstr() guard (Metal shader
        // sources easily exceed it). Prefer the explicit length when it is
        // present and readable, and fall back to NUL scanning otherwise.
        let len = read_u64(mem, object + 24).unwrap_or(0);
        // Guest __cfstring constants use flags bit 4 for UTF-16; their +24
        // length counts UniChar units and +16 points at UTF-16LE bytes, not a
        // NUL-terminated UTF-8 C string. Reading that pointer with read_cstr
        // stops on the first ASCII high byte and fails UTF-8 validation.
        if flags & 0x10 != 0 {
            if len > 0 && len <= 32 * 1024 * 1024 {
                if let Some(bytes) = mem.read_bytes(cstr, (len as usize).saturating_mul(2)) {
                    let units: Vec<u16> = bytes
                        .chunks_exact(2)
                        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                        .collect();
                    if let Ok(text) = String::from_utf16(&units) {
                        return Ok(Some(text));
                    }
                }
            }
            let mut units = Vec::new();
            for i in 0..4096u64 {
                let lo = mem.read_u8(cstr + i * 2).unwrap_or(0);
                let hi = mem.read_u8(cstr + i * 2 + 1).unwrap_or(0);
                let unit = u16::from_le_bytes([lo, hi]);
                if unit == 0 {
                    break;
                }
                units.push(unit);
            }
            return Ok(Some(String::from_utf16_lossy(&units)));
        }
        if len > 0 && len <= 64 * 1024 * 1024 {
            if let Some(bytes) = mem.read_bytes(cstr, len as usize) {
                if let Ok(text) = String::from_utf8(bytes) {
                    return Ok(Some(text));
                }
            }
        }
        Ok(Some(read_cstr(mem, cstr)?))
    }

    /// Current bytes of a guest NSData, honouring writes made through
    /// `mutableBytes` (the guest pointer is authoritative once handed out).
    pub fn data_bytes_current(&self, mem: &Mem64, object: u64) -> Vec<u8> {
        let len = self.datas.get(&object).map_or(0, Vec::len);
        if len != 0 {
            if let Some(&pointer) = self.data_pointers.get(&object) {
                if let Some(bytes) = mem.read_bytes(pointer, len) {
                    return bytes;
                }
            }
        }
        self.datas.get(&object).cloned().unwrap_or_default()
    }

    pub fn alloc_number(&mut self, mem: &mut Mem64, value: u64) -> Result<u64, String> {
        let class = self
            .class_address("NSNumber")
            .ok_or("NSNumber is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.numbers.insert(object, value);
        Ok(object)
    }

    /// The boxed value of an `NSNumber`, for the selectors that have to hand
    /// it back in a floating point register instead of `x0`.
    pub fn number_value(&self, object: u64) -> Option<f64> {
        self.number_floats
            .get(&object)
            .copied()
            .or_else(|| self.numbers.get(&object).map(|value| *value as f64))
    }

    /// `-indexOfObject:` / `-removeObject:` semantics: pointer identity first,
    /// then value equality for the boxed numbers the guest keeps in its lists.
    fn array_index_of(&self, receiver: u64, target: u64) -> Option<usize> {
        let objects = self.arrays.get(&receiver)?;
        objects
            .iter()
            .position(|object| *object == target)
            .or_else(|| {
                let value = self.numbers.get(&target)?;
                objects
                    .iter()
                    .position(|object| self.numbers.get(object) == Some(value))
            })
    }

    pub fn alloc_number_float(&mut self, mem: &mut Mem64, value: f64) -> Result<u64, String> {
        let class = self
            .class_address("NSNumber")
            .ok_or("NSNumber is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.number_floats.insert(object, value);
        Ok(object)
    }

    fn alloc_enumerator(&mut self, mem: &mut Mem64, objects: Vec<u64>) -> Result<u64, String> {
        let class = self
            .class_address("NSEnumerator")
            .ok_or("NSEnumerator is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.enumerators
            .insert(object, Enumerator64 { objects, index: 0 });
        Ok(object)
    }

    pub fn data_bytes(&self, object: u64) -> Option<Vec<u8>> {
        self.datas.get(&object).cloned()
    }

    pub fn alloc_data(&mut self, mem: &mut Mem64, bytes: Vec<u8>) -> Result<u64, String> {
        let class = self
            .class_address("NSData")
            .ok_or("NSData is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.datas.insert(object, bytes);
        Ok(object)
    }

    fn data_bytes_for_url(&self, object: u64) -> Option<Vec<u8>> {
        let text = self.urls.get(&object)?;
        let path = text.strip_prefix("file://").unwrap_or(text);
        std::fs::read(path).ok()
    }

    fn enumerator_source(&self, receiver: u64) -> (String, Vec<u64>) {
        let class = self
            .object_class(receiver)
            .map(str::to_string)
            .or_else(|| self.class_name_for_address(receiver).map(str::to_string))
            .unwrap_or_default();
        if matches!(class.as_str(), "NSDictionary" | "NSMutableDictionary") {
            let keys = self
                .dictionaries
                .get(&receiver)
                .map(|entries| entries.iter().map(|(key, _)| *key).collect())
                .unwrap_or_default();
            (class, keys)
        } else if matches!(class.as_str(), "NSSet" | "NSMutableSet") {
            (class, self.sets.get(&receiver).cloned().unwrap_or_default())
        } else {
            let objects = self.arrays.get(&receiver).cloned().unwrap_or_default();
            (class, objects)
        }
    }

    fn fast_enumeration_objects(&self, receiver: u64) -> Vec<u64> {
        let (class, objects) = self.enumerator_source(receiver);
        if matches!(class.as_str(), "NSDictionary" | "NSMutableDictionary") {
            self.dictionaries
                .get(&receiver)
                .map(|entries| entries.iter().map(|(_, value)| *value).collect())
                .unwrap_or(objects)
        } else {
            objects
        }
    }

    pub fn alloc_method_signature(
        &mut self,
        mem: &mut Mem64,
        selector: u64,
    ) -> Result<u64, String> {
        let class = self
            .class_address("NSMethodSignature")
            .ok_or("NSMethodSignature is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.method_signatures.insert(object, selector);
        Ok(object)
    }

    pub fn method_signature_selector(&self, object: u64) -> Option<u64> {
        self.method_signatures.get(&object).copied()
    }

    pub fn alloc_invocation(&mut self, mem: &mut Mem64, signature: u64) -> Result<u64, String> {
        let class = self
            .class_address("NSInvocation")
            .ok_or("NSInvocation is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        let selector = self.method_signature_selector(signature).unwrap_or(0);
        self.invocations.insert(
            object,
            InvocationInfo {
                signature,
                target: 0,
                selector,
                args: HashMap::new(),
            },
        );
        Ok(object)
    }

    pub fn invocation_mut(&mut self, object: u64) -> Option<&mut InvocationInfo> {
        self.invocations.get_mut(&object)
    }

    pub fn invocation(&self, object: u64) -> Option<&InvocationInfo> {
        self.invocations.get(&object)
    }

    /// Active, unpaused CADisplayLink callbacks to fire from the ARM64
    /// run-loop tick: (display_link_object, target, selector).
    pub fn active_display_links(&self) -> Vec<(u64, u64, u64)> {
        self.display_links
            .iter()
            .filter(|(_, link)| link.active && !link.paused)
            .map(|(&object, link)| (object, link.target, link.selector))
            .collect()
    }

    /// Advance every active, unpaused CADisplayLink by one 60 Hz display tick
    /// and return those due to fire according to `frameInterval` /
    /// `preferredFramesPerSecond`.
    pub fn due_display_links(&mut self) -> Vec<(u64, u64, u64)> {
        let mut due = Vec::new();
        for (&object, link) in &mut self.display_links {
            if !link.active || link.paused {
                continue;
            }
            let interval = u64::from(link.effective_interval());
            let fire = link.tick_counter % interval == 0;
            link.tick_counter = link.tick_counter.wrapping_add(1);
            if fire {
                due.push((object, link.target, link.selector));
            }
        }
        due
    }

    pub fn display_link_duration(&self, object: u64) -> f64 {
        let interval = self
            .display_links
            .get(&object)
            .map_or(1, DisplayLink64::effective_interval);
        f64::from(interval) / 60.0
    }

    fn touch_timestamp_now() -> f64 {
        use std::sync::OnceLock;
        use std::time::Instant;
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_secs_f64() + 1.0
    }

    pub fn alloc_touch(
        &mut self,
        mem: &mut Mem64,
        view: u64,
        location: (f64, f64),
        phase: u64,
    ) -> Result<u64, String> {
        let class = self
            .class_address("UITouch")
            .ok_or("UITouch is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.touches.insert(
            object,
            TouchInfo {
                view,
                location,
                previous_location: location,
                phase,
                tap_count: 1,
                timestamp: Self::touch_timestamp_now(),
            },
        );
        Ok(object)
    }

    pub fn update_touch(&mut self, object: u64, location: (f64, f64), phase: u64) {
        if let Some(touch) = self.touches.get_mut(&object) {
            touch.previous_location = touch.location;
            touch.location = location;
            touch.phase = phase;
            touch.timestamp = Self::touch_timestamp_now();
        }
    }

    pub fn set_touch_phase(&mut self, object: u64, phase: u64) {
        if let Some(touch) = self.touches.get_mut(&object) {
            touch.phase = phase;
            touch.timestamp = Self::touch_timestamp_now();
        }
    }

    pub fn touch_timestamp(&self, object: u64) -> Option<f64> {
        self.touches.get(&object).map(|touch| touch.timestamp)
    }

    pub fn alloc_set(&mut self, mem: &mut Mem64, objects: Vec<u64>) -> Result<u64, String> {
        let class = self
            .class_address("NSSet")
            .or_else(|| self.class_address("NSMutableSet"))
            .ok_or("NSSet is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.sets.insert(object, objects);
        Ok(object)
    }

    pub fn set_len(&self, object: u64) -> Option<usize> {
        self.sets.get(&object).map(Vec::len)
    }

    pub fn alloc_event(&mut self, mem: &mut Mem64, touches: Vec<u64>) -> Result<u64, String> {
        let class = self
            .class_address("UIEvent")
            .ok_or("UIEvent is not registered")?;
        let event = self.alloc_for_class(mem, class)?;
        let set = self.alloc_set(mem, touches)?;
        self.events.insert(event, set);
        Ok(event)
    }

    pub fn touch_location(&self, object: u64) -> Option<(f64, f64)> {
        self.touches.get(&object).map(|touch| touch.location)
    }

    pub fn touch_previous_location(&self, object: u64) -> Option<(f64, f64)> {
        self.touches
            .get(&object)
            .map(|touch| touch.previous_location)
    }

    pub fn event_touch_set(&self, object: u64) -> Option<u64> {
        self.events.get(&object).copied()
    }

    /// Minimal `NSMapTable` backing: Unity uses one as an object-keyed lookup
    /// table, which the dictionary representation already models.
    pub fn alloc_map_table(&mut self, mem: &mut Mem64) -> Result<u64, String> {
        self.alloc_dictionary(mem)
    }

    fn alloc_dictionary(&mut self, mem: &mut Mem64) -> Result<u64, String> {
        let class = self
            .class_address("NSMutableDictionary")
            .or_else(|| self.class_address("NSDictionary"))
            .ok_or("NSDictionary is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.dictionaries.insert(object, Vec::new());
        Ok(object)
    }

    fn alloc_array(&mut self, mem: &mut Mem64) -> Result<u64, String> {
        let class = self
            .class_address("NSMutableArray")
            .or_else(|| self.class_address("NSArray"))
            .ok_or("NSArray is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.arrays.insert(object, Vec::new());
        Ok(object)
    }

    // Foundation compares keys by value even if the caller re-boxed a number.
    // Avoid rounding distinct 64-bit integer keys through f64.
    fn dictionary_index(&self, mem: &Mem64, dictionary: u64, key: u64) -> Option<usize> {
        let entries = self.dictionaries.get(&dictionary)?;
        let integer = self.numbers.get(&key).copied();
        let real = self.number_floats.get(&key).copied();
        let exact_integer = |v: f64| {
            (v >= 0.0 && v < 18446744073709551616.0 && v.fract() == 0.0).then_some(v as u64)
        };
        let string = if integer.is_none() && real.is_none() {
            self.read_string_object(mem, key).ok().flatten()
        } else {
            None
        };
        entries.iter().position(|&(other, _)| {
            if key == other {
                return true;
            }
            if let Some(value) = integer {
                return self.numbers.get(&other).copied().or_else(|| {
                    self.number_floats
                        .get(&other)
                        .copied()
                        .and_then(exact_integer)
                }) == Some(value);
            }
            if let Some(value) = real {
                return self.number_floats.get(&other) == Some(&value)
                    || self
                        .numbers
                        .get(&other)
                        .is_some_and(|n| Some(*n) == exact_integer(value));
            }
            string.as_ref().is_some_and(|s| {
                self.read_string_object(mem, other).ok().flatten().as_ref() == Some(s)
            })
        })
    }

    fn dict_lookup(&self, mem: &Mem64, dictionary: u64, key: u64) -> u64 {
        self.dictionary_index(mem, dictionary, key)
            .map_or(0, |i| self.dictionaries[&dictionary][i].1)
    }

    fn dict_set(&mut self, mem: &Mem64, dictionary: u64, key: u64, value: u64) {
        let index = self.dictionary_index(mem, dictionary, key);
        let entries = self.dictionaries.entry(dictionary).or_default();
        if let Some(i) = index {
            entries[i].1 = value;
        } else {
            entries.push((key, value));
        }
    }

    /// Build an `NSMutableDictionary` from already-allocated key/value
    /// objects. Used when loading property lists into guest Foundation
    /// containers.
    pub fn alloc_dictionary_from_objects(
        &mut self,
        mem: &mut Mem64,
        entries: &[(u64, u64)],
    ) -> Result<u64, String> {
        let dictionary = self.alloc_dictionary(mem)?;
        for (key, value) in entries {
            self.dict_set(mem, dictionary, *key, *value);
        }
        Ok(dictionary)
    }

    /// Return the key/value pairs stored in a guest `NSDictionary`.
    pub fn dictionary_entries(&self, object: u64) -> Vec<(u64, u64)> {
        self.dictionaries.get(&object).cloned().unwrap_or_default()
    }

    /// Recursively convert a `plist::Value` into guest Foundation objects.
    pub fn plist_value_to_guest(
        &mut self,
        mem: &mut Mem64,
        value: &plist::Value,
    ) -> Result<u64, String> {
        if let Some(text) = value.as_string() {
            return self.alloc_string(mem, text);
        }
        if let Some(flag) = value.as_boolean() {
            return self.alloc_number(mem, flag as u64);
        }
        if let Some(int) = value.as_signed_integer() {
            return self.alloc_number(mem, int as u64);
        }
        if let Some(uint) = value.as_unsigned_integer() {
            return self.alloc_number(mem, uint);
        }
        if let Some(real) = value.as_real() {
            return self.alloc_number_float(mem, real);
        }
        if let Some(items) = value.as_array() {
            let mut objects = Vec::with_capacity(items.len());
            for item in items {
                objects.push(self.plist_value_to_guest(mem, item)?);
            }
            return self.alloc_array_from(mem, objects);
        }
        if let Some(dictionary) = value.as_dictionary() {
            let mut entries = Vec::with_capacity(dictionary.len());
            for (key, item) in dictionary.iter() {
                let key_obj = self.alloc_string(mem, key)?;
                let item_obj = self.plist_value_to_guest(mem, item)?;
                entries.push((key_obj, item_obj));
            }
            return self.alloc_dictionary_from_objects(mem, &entries);
        }
        if let Some(data) = value.as_data() {
            return self.alloc_data(mem, data.to_vec());
        }
        Ok(0)
    }

    /// Build an `NSMutableDictionary` from host-side string key/value pairs.
    pub fn alloc_dictionary_from_strings(
        &mut self,
        mem: &mut Mem64,
        entries: &[(String, String)],
    ) -> Result<u64, String> {
        let dictionary = self.alloc_dictionary(mem)?;
        for (key, value) in entries {
            let key = self.alloc_string(mem, key)?;
            let value = self.alloc_string(mem, value)?;
            self.dict_set(mem, dictionary, key, value);
        }
        Ok(dictionary)
    }

    pub(crate) fn format_object(&self, mem: &Mem64, object: u64) -> String {
        if object == 0 {
            "(null)".to_owned()
        } else if let Ok(Some(text)) = self.read_string_object(mem, object) {
            text
        } else if let Some(number) = self.numbers.get(&object) {
            number.to_string()
        } else if let Some(number) = self.number_floats.get(&object) {
            number.to_string()
        } else {
            "<id>".to_owned()
        }
    }

    // Native calls consume the original Darwin stack or va_list lazily. HLE
    // callers can also supply already-promoted words directly.
    pub(crate) fn call_string_format(
        &mut self,
        mem: &mut Mem64,
        method: NativeMethod,
        receiver: u64,
        args: &[u64],
        va_list: Option<u64>,
    ) -> Result<u64, String> {
        use crate::arm64_session::darwin_format;
        let fmt = self
            .read_string_object(mem, args.first().copied().unwrap_or(0))?
            .unwrap_or_default();
        let (bytes, count) = {
            let stack = va_list.map(|address| darwin_format::stack_args(mem, address));
            darwin_format::format(
                mem,
                fmt.as_bytes(),
                |i| match &stack {
                    Some(read) => read(i),
                    None => args.get(i + 1).copied().unwrap_or(0),
                },
                OBJC64_ARENA_SIZE as usize - 1,
                Some(self),
            )
            .ok_or("Invalid numbered NSString format")?
        };
        if count != bytes.len() {
            return Err("ARM64 formatted NSString exceeds allocation limit".to_owned());
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut output = match method {
            NativeMethod::StringAppendFormat | NativeMethod::StringAppendFormatTo => {
                self.read_string_object(mem, receiver)?.unwrap_or_default()
            }
            NativeMethod::StringInitFormat | NativeMethod::StringFormat => String::new(),
            _ => return Err(format!("Unexpected string formatting selector: {method:?}")),
        };
        output.push_str(&text);
        if matches!(
            method,
            NativeMethod::StringInitFormat | NativeMethod::StringAppendFormatTo
        ) {
            self.write_string_object(mem, receiver, &output)?;
            Ok(receiver)
        } else {
            self.alloc_string(mem, &output)
        }
    }

    fn handle_path(&self, path: &str, write: bool) -> Option<std::path::PathBuf> {
        let path = std::path::Path::new(path);
        let resolved = match path.canonicalize() {
            Ok(p) if p.is_file() => p,
            Err(e) if write && e.kind() == std::io::ErrorKind::NotFound && !path.is_symlink() => {
                path.parent()?.canonicalize().ok()?.join(path.file_name()?)
            }
            _ => return None,
        };
        let allowed = |root: &std::path::Path| {
            root.canonicalize()
                .is_ok_and(|dir| resolved.starts_with(dir))
        };
        (self.documents_root.as_deref().is_some_and(allowed)
            || (!write
                && self
                    .bundle_path
                    .as_ref()
                    .is_some_and(|p| allowed(p.as_ref()))))
        .then_some(resolved)
    }

    fn bundle_path(&self) -> String {
        self.bundle_path.clone().unwrap_or_else(|| ".".to_string())
    }

    fn singleton(&mut self, mem: &mut Mem64, class_name: &str) -> Result<u64, String> {
        if let Some(existing) = self.singletons.get(class_name) {
            return Ok(*existing);
        }
        let class = self
            .class_address(class_name)
            .ok_or_else(|| format!("{class_name} is not registered"))?;
        let object = self.alloc_for_class(mem, class)?;
        self.singletons.insert(class_name.to_string(), object);
        Ok(object)
    }

    /// Fill an allocated array the way `-initWithObjects:` does. The variadic
    /// list itself is read by the session because it lives on the guest stack.
    pub fn array_init_with_objects(&mut self, receiver: u64, objects: &[u64]) {
        self.arrays.insert(receiver, objects.to_vec());
    }

    /// The `.app` directory `+[NSBundle mainBundle]` reports, if one was set.
    pub fn bundle_directory(&self) -> Option<&str> {
        self.bundle_path.as_deref()
    }

    pub fn set_native_stack_pointer(&mut self, sp: u64) {
        self.native_stack_pointer = sp;
    }

    pub fn set_process_arguments(&mut self, arguments: Vec<String>) {
        self.process_arguments = arguments;
    }

    pub fn font_size(&self, object: u64) -> Option<f32> {
        self.fonts.get(&object).map(|font| font.size)
    }

    /// Family name and point size of a `UIFont` handed out earlier.
    pub fn font(&self, object: u64) -> Option<(&str, f32)> {
        self.fonts
            .get(&object)
            .map(|font| (font.name.as_str(), font.size))
    }

    pub fn alloc_font(&mut self, mem: &mut Mem64, name: &str, size: f32) -> Result<u64, String> {
        let class = self
            .class_address("UIFont")
            .ok_or("UIFont is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.fonts.insert(
            object,
            Font64 {
                name: if name.is_empty() {
                    "Helvetica".into()
                } else {
                    name.into()
                },
                size,
            },
        );
        Ok(object)
    }

    fn alloc_character_set(&mut self, mem: &mut Mem64, chars: &str) -> Result<u64, String> {
        let class = self
            .class_address("NSCharacterSet")
            .ok_or("NSCharacterSet is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.character_sets.insert(object, chars.to_string());
        Ok(object)
    }

    fn character_set_chars(&self, mem: &Mem64, object: u64) -> String {
        if object == 0 {
            return String::new();
        }
        if let Some(chars) = self.character_sets.get(&object) {
            return chars.clone();
        }
        self.read_string_object(mem, object)
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    fn scanner_skip(&self, scanner: &mut Scanner64) {
        while scanner.location < scanner.chars.len()
            && scanner
                .skip_chars
                .contains(&scanner.chars[scanner.location])
        {
            scanner.location += 1;
        }
    }

    fn scanner_write_string(
        &mut self,
        mem: &mut Mem64,
        out: u64,
        text: Option<&str>,
    ) -> Result<(), String> {
        if out == 0 {
            return Ok(());
        }
        let pointer = match text {
            Some(text) if !text.is_empty() => self.alloc_string(mem, text)?,
            _ => 0,
        };
        write_u64(mem, out, pointer)
    }

    fn cpu_sp_for_native(&self) -> u64 {
        // Variadic Foundation methods receive extra arguments on the guest
        // stack; Objc64Runtime itself has no CPU reference. Tests and the
        // session install this value before dispatch.
        self.native_stack_pointer
    }

    fn call_scanner_native(
        &mut self,
        method: NativeMethod,
        mem: &mut Mem64,
        receiver: u64,
        args: &[u64],
    ) -> Result<u64, String> {
        match method {
            NativeMethod::ScannerWithString => {
                let text = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let class = self
                    .class_address("NSScanner")
                    .ok_or("NSScanner is not registered")?;
                let object = self.alloc_for_class(mem, class)?;
                let skip_object = self.alloc_character_set(mem, " \t\r\n")?;
                self.scanners.insert(
                    object,
                    Scanner64 {
                        chars: text.chars().collect(),
                        location: 0,
                        skip_chars: vec![' ', '\t', '\r', '\n'],
                        skip_object,
                    },
                );
                Ok(object)
            }
            NativeMethod::CharacterSetWhitespaceAndNewline => {
                self.alloc_character_set(mem, " \t\r\n\u{000b}\u{000c}")
            }
            NativeMethod::CharacterSetWhitespace => {
                self.alloc_character_set(mem, " \t\r\n\u{000b}\u{000c}")
            }
            NativeMethod::CharacterSetNewline => self.alloc_character_set(mem, "\r\n"),
            NativeMethod::CharacterSetLetter => {
                let chars: String = ('a'..='z').chain('A'..='Z').collect();
                self.alloc_character_set(mem, &chars)
            }
            NativeMethod::CharacterSetWithCharactersInString => {
                let chars = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                self.alloc_character_set(mem, &chars)
            }
            NativeMethod::CharacterSetWithRange => {
                let start = args.first().copied().unwrap_or(0);
                let length = args.get(1).copied().unwrap_or(0);
                let mut chars = String::new();
                for value in start..start.saturating_add(length).min(0x110000) {
                    if let Some(ch) = char::from_u32(value as u32) {
                        chars.push(ch);
                    }
                }
                self.alloc_character_set(mem, &chars)
            }
            NativeMethod::CharacterSetCharacterIsMember => {
                let chars = self.character_set_chars(mem, receiver);
                let value = args.first().copied().unwrap_or(0) as u8 as char;
                Ok(chars.contains(value) as u64)
            }
            NativeMethod::ScannerSetCharactersToBeSkipped => {
                let object = args.first().copied().unwrap_or(0);
                let chars = self.character_set_chars(mem, object);
                let Some(scanner) = self.scanners.get_mut(&receiver) else {
                    return Ok(0);
                };
                scanner.skip_chars = chars.chars().collect();
                scanner.skip_object = object;
                Ok(0)
            }
            NativeMethod::ScannerCharactersToBeSkipped => Ok(self
                .scanners
                .get(&receiver)
                .map_or(0, |scanner| scanner.skip_object)),
            NativeMethod::ScannerSetScanLocation => {
                let location = args.first().copied().unwrap_or(0) as usize;
                let Some(scanner) = self.scanners.get_mut(&receiver) else {
                    return Ok(0);
                };
                scanner.location = location.min(scanner.chars.len());
                Ok(0)
            }
            NativeMethod::ScannerScanLocation => Ok(self
                .scanners
                .get(&receiver)
                .map_or(0, |scanner| scanner.location as u64)),
            NativeMethod::ScannerIsAtEnd => {
                let Some(mut scanner) = self.scanners.remove(&receiver) else {
                    return Ok(1);
                };
                self.scanner_skip(&mut scanner);
                let at_end = scanner.location >= scanner.chars.len();
                self.scanners.insert(receiver, scanner);
                Ok(at_end as u64)
            }
            NativeMethod::ScannerScanString => {
                let target = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let out = args.get(1).copied().unwrap_or(0);
                let Some(mut scanner) = self.scanners.remove(&receiver) else {
                    return Ok(0);
                };
                self.scanner_skip(&mut scanner);
                let rest: String = scanner.chars[scanner.location..].iter().collect();
                let matched = rest.starts_with(&target);
                if matched {
                    scanner.location += target.chars().count();
                }
                let matched_text = if matched { Some(target.as_str()) } else { None };
                self.scanners.insert(receiver, scanner);
                self.scanner_write_string(mem, out, matched_text)?;
                Ok(matched as u64)
            }
            NativeMethod::ScannerScanUpToString => {
                let stop = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let out = args.get(1).copied().unwrap_or(0);
                let Some(mut scanner) = self.scanners.remove(&receiver) else {
                    return Ok(0);
                };
                self.scanner_skip(&mut scanner);
                let start = scanner.location;
                let rest: String = scanner.chars[start..].iter().collect();
                let end = if stop.is_empty() {
                    scanner.chars.len()
                } else {
                    rest.find(&stop)
                        .map(|offset| start + rest[..offset].chars().count())
                        .unwrap_or(scanner.chars.len())
                };
                let text: String = scanner.chars[start..end].iter().collect();
                scanner.location = end;
                self.scanners.insert(receiver, scanner);
                let found = !text.is_empty();
                self.scanner_write_string(mem, out, found.then_some(text.as_str()))?;
                Ok(found as u64)
            }
            NativeMethod::ScannerScanUpToCharacters | NativeMethod::ScannerScanCharacters => {
                let set_object = args.first().copied().unwrap_or(0);
                let set = self.character_set_chars(mem, set_object);
                let out = args.get(1).copied().unwrap_or(0);
                let Some(mut scanner) = self.scanners.remove(&receiver) else {
                    return Ok(0);
                };
                self.scanner_skip(&mut scanner);
                let start = scanner.location;
                let mut end = start;
                let up_to = matches!(method, NativeMethod::ScannerScanUpToCharacters);
                while end < scanner.chars.len() {
                    let member = set.contains(scanner.chars[end]);
                    if (up_to && member) || (!up_to && !member) {
                        break;
                    }
                    end += 1;
                }
                let text: String = scanner.chars[start..end].iter().collect();
                scanner.location = end;
                self.scanners.insert(receiver, scanner);
                let found = !text.is_empty();
                self.scanner_write_string(mem, out, found.then_some(text.as_str()))?;
                Ok(found as u64)
            }
            NativeMethod::ScannerScanFloat
            | NativeMethod::ScannerScanDouble
            | NativeMethod::ScannerScanInt
            | NativeMethod::ScannerScanInteger
            | NativeMethod::ScannerScanHexInt => {
                let out = args.first().copied().unwrap_or(0);
                let Some(mut scanner) = self.scanners.remove(&receiver) else {
                    return Ok(0);
                };
                self.scanner_skip(&mut scanner);
                let rest: String = scanner.chars[scanner.location..].iter().collect();
                let mut consumed = 0usize;
                let mut text = rest.as_str();
                if method == NativeMethod::ScannerScanHexInt {
                    if text.starts_with("0x") || text.starts_with("0X") {
                        consumed = 2;
                        text = &text[2..];
                    }
                    let digits = text.chars().take_while(|ch| ch.is_ascii_hexdigit()).count();
                    if digits > 0 {
                        let value = u32::from_str_radix(&text[..digits], 16).unwrap_or(0);
                        if out != 0 {
                            mem.write_bytes(out, &value.to_le_bytes())
                                .ok_or("scanHexInt: bad out pointer")?;
                        }
                        scanner.location += consumed + digits;
                        self.scanners.insert(receiver, scanner);
                        return Ok(1);
                    }
                } else {
                    let number = text
                        .char_indices()
                        .take_while(|(_, ch)| {
                            ch.is_ascii_digit() || matches!(ch, '+' | '-' | '.' | 'e' | 'E')
                        })
                        .last()
                        .map(|(index, ch)| index + ch.len_utf8())
                        .unwrap_or(0);
                    if number > 0 {
                        let prefix = &text[..number];
                        let parsed = prefix.parse::<f64>().ok();
                        if let Some(value) = parsed {
                            if out != 0 {
                                match method {
                                    NativeMethod::ScannerScanFloat => {
                                        mem.write_bytes(out, &(value as f32).to_le_bytes())
                                    }
                                    NativeMethod::ScannerScanDouble => {
                                        mem.write_bytes(out, &value.to_le_bytes())
                                    }
                                    NativeMethod::ScannerScanInt => {
                                        mem.write_bytes(out, &(value as i32).to_le_bytes())
                                    }
                                    _ => mem.write_bytes(out, &(value as i64).to_le_bytes()),
                                }
                                .ok_or("scan numeric: bad out pointer")?;
                            }
                            scanner.location += number;
                            self.scanners.insert(receiver, scanner);
                            return Ok(1);
                        }
                    }
                }
                self.scanners.insert(receiver, scanner);
                Ok(0)
            }
            _ => Ok(0),
        }
    }

    pub fn call_native(
        &mut self,
        method: NativeMethod,
        mem: &mut Mem64,
        receiver: u64,
        class_address: u64,
        class_method: bool,
        args: &[u64],
    ) -> Result<u64, String> {
        match method {
            NativeMethod::TextFieldGetText => {
                let text = self.text_field_text(receiver);
                self.alloc_string(mem, &text)
            }
            NativeMethod::AlertViewInit => {
                let title = args.first().copied().unwrap_or(0);
                let message = args.get(1).copied().unwrap_or(0);
                let delegate = args.get(2).copied().unwrap_or(0);
                let cancel_title = args.get(3).copied().unwrap_or(0);
                let first_other = args.get(4).copied().unwrap_or(0);
                let mut button_titles = Vec::new();
                let cancel_button_index = if cancel_title != 0 {
                    button_titles.push(cancel_title);
                    0
                } else {
                    -1
                };
                if first_other != 0 {
                    button_titles.push(first_other);
                }
                self.alert_views.insert(
                    receiver,
                    AlertView64 {
                        title,
                        message,
                        delegate,
                        button_titles,
                        cancel_button_index,
                        visible: false,
                    },
                );
                Ok(receiver)
            }
            NativeMethod::AlertViewGetDelegate => Ok(self.alert_view_delegate(receiver)),
            NativeMethod::AlertViewSetDelegate => {
                let delegate = args.first().copied().unwrap_or(0);
                self.alert_views.entry(receiver).or_default().delegate = delegate;
                Ok(0)
            }
            NativeMethod::AlertViewGetTitle => {
                Ok(self.alert_views.get(&receiver).map_or(0, |a| a.title))
            }
            NativeMethod::AlertViewSetTitle => {
                let title = args.first().copied().unwrap_or(0);
                self.alert_views.entry(receiver).or_default().title = title;
                Ok(0)
            }
            NativeMethod::AlertViewGetMessage => {
                Ok(self.alert_views.get(&receiver).map_or(0, |a| a.message))
            }
            NativeMethod::AlertViewSetMessage => {
                let message = args.first().copied().unwrap_or(0);
                self.alert_views.entry(receiver).or_default().message = message;
                Ok(0)
            }
            NativeMethod::AlertViewAddButton => {
                let title = args.first().copied().unwrap_or(0);
                let alert = self.alert_views.entry(receiver).or_default();
                let index = alert.button_titles.len() as u64;
                alert.button_titles.push(title);
                Ok(index)
            }
            NativeMethod::AlertViewButtonTitleAtIndex => {
                let idx = args.first().copied().unwrap_or(0) as usize;
                Ok(self
                    .alert_views
                    .get(&receiver)
                    .and_then(|a| a.button_titles.get(idx).copied())
                    .unwrap_or(0))
            }
            NativeMethod::AlertViewNumberOfButtons => Ok(self
                .alert_views
                .get(&receiver)
                .map_or(0, |a| a.button_titles.len() as u64)),
            NativeMethod::AlertViewGetCancelButtonIndex => Ok(self
                .alert_views
                .get(&receiver)
                .map_or(-1i64 as u64, |a| a.cancel_button_index as u64)),
            NativeMethod::AlertViewSetCancelButtonIndex => {
                let idx = args.first().copied().unwrap_or(0) as i64;
                self.alert_views
                    .entry(receiver)
                    .or_default()
                    .cancel_button_index = idx;
                Ok(0)
            }
            NativeMethod::AlertViewFirstOtherButtonIndex => {
                let first_other = self.alert_views.get(&receiver).map_or(-1i64, |a| {
                    if a.button_titles.is_empty() {
                        -1
                    } else if a.cancel_button_index == 0 {
                        if a.button_titles.len() > 1 {
                            1
                        } else {
                            -1
                        }
                    } else {
                        0
                    }
                });
                Ok(first_other as u64)
            }
            NativeMethod::AlertViewIsVisible => {
                Ok(self.alert_views.get(&receiver).is_some_and(|a| a.visible) as u64)
            }
            NativeMethod::TextFieldSetText => {
                let text = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                self.set_text_field_text(receiver, text);
                Ok(0)
            }
            NativeMethod::TextFieldGetPlaceholder => {
                let text = self
                    .text_fields
                    .get(&receiver)
                    .map(|field| field.placeholder.clone())
                    .unwrap_or_default();
                self.alloc_string(mem, &text)
            }
            NativeMethod::TextFieldSetPlaceholder => {
                let text = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                self.ensure_text_field(receiver).placeholder = text;
                Ok(0)
            }
            NativeMethod::TextFieldGetDelegate => Ok(self.text_field_delegate(receiver)),
            NativeMethod::TextFieldSetDelegate => {
                let delegate = args.first().copied().unwrap_or(0);
                self.ensure_text_field(receiver).delegate = delegate;
                Ok(0)
            }
            NativeMethod::TextFieldIsEditing => Ok(self.text_field_editing(receiver) as u64),
            NativeMethod::TextFieldIsFirstResponder => {
                Ok((self.text_input_responder == receiver && receiver != 0) as u64)
            }
            NativeMethod::TextFieldCanBecomeFirstResponder => Ok(1),
            NativeMethod::TextFieldBecomeFirstResponder => {
                self.set_text_field_editing(receiver, true);
                Ok(1)
            }
            NativeMethod::TextFieldResignFirstResponder => {
                self.set_text_field_editing(receiver, false);
                Ok(1)
            }
            NativeMethod::TextFieldInsertText | NativeMethod::TextFieldDeleteBackward => Ok(0),
            NativeMethod::TextFieldAddTarget => {
                let field = self.ensure_text_field(receiver);
                field.targets.push((
                    args.first().copied().unwrap_or(0),
                    args.get(1).copied().unwrap_or(0),
                    args.get(2).copied().unwrap_or(0),
                ));
                Ok(0)
            }
            NativeMethod::TextFieldRemoveTarget => {
                self.ensure_text_field(receiver).targets.clear();
                Ok(0)
            }
            NativeMethod::TextFieldBoolGetter => Ok(1),
            NativeMethod::TextFieldGetSecure => {
                Ok(self.text_fields.get(&receiver).is_some_and(|f| f.secure) as u64)
            }
            NativeMethod::TextFieldSetSecure => {
                let secure = args.first().copied().unwrap_or(0) != 0;
                self.ensure_text_field(receiver).secure = secure;
                Ok(0)
            }
            NativeMethod::TextFieldNoopSetter => Ok(0),
            NativeMethod::Alloc | NativeMethod::New => self.alloc_for_class(mem, receiver),
            NativeMethod::Init => {
                if self.deep_foundation {
                    if let Some(class_name) = self.objects.get(&receiver).cloned() {
                        self.ensure_backing(receiver, &class_name);
                    }
                }
                Ok(receiver)
            }
            NativeMethod::Retain => {
                self.retain_object(receiver);
                Ok(receiver)
            }
            NativeMethod::Autorelease => Ok(receiver),
            NativeMethod::Release | NativeMethod::Dealloc | NativeMethod::Drain => {
                self.release_object(mem, receiver);
                Ok(0)
            }
            NativeMethod::SelfMethod => Ok(receiver),
            NativeMethod::ClassMethod => {
                if class_method {
                    Ok(class_address)
                } else {
                    Ok(read_u64(mem, receiver)?)
                }
            }
            NativeMethod::ReturnZero => Ok(0),
            NativeMethod::InitWithFrame | NativeMethod::SetFrame | NativeMethod::Noop => {
                Ok(receiver)
            }
            NativeMethod::SetWithObjects => {
                let mut objects = Vec::new();
                if let Some(&first) = args.first() {
                    if first != 0 {
                        objects.push(first);
                    }
                }
                let sp = self.cpu_sp_for_native();
                for index in 0..64 {
                    let value = read_u64(mem, sp.wrapping_add(index * 8)).unwrap_or(0);
                    if value == 0 {
                        break;
                    }
                    objects.push(value);
                }
                self.alloc_set(mem, objects)
            }
            NativeMethod::SetRemoveObject => {
                let target = args.first().copied().unwrap_or(0);
                if let Some(set) = self.sets.get_mut(&receiver) {
                    set.retain(|value| *value != target);
                }
                Ok(0)
            }
            NativeMethod::SetAddObject => {
                let value = args.first().copied().unwrap_or(0);
                if value != 0 {
                    let set = self.sets.entry(receiver).or_default();
                    if !set.contains(&value) {
                        set.push(value);
                    }
                }
                Ok(0)
            }
            NativeMethod::Lock | NativeMethod::Unlock | NativeMethod::TryLock => Ok(1),
            NativeMethod::SetCount => {
                Ok(self.sets.get(&receiver).map_or(0, |set| set.len() as u64))
            }
            NativeMethod::SetAnyObject => Ok(self
                .sets
                .get(&receiver)
                .and_then(|set| set.first().copied())
                .unwrap_or(0)),
            NativeMethod::SetAllObjects => {
                let objects = self.sets.get(&receiver).cloned().unwrap_or_default();
                let array = self.alloc_for_class(
                    mem,
                    self.class_address("NSArray")
                        .ok_or("NSArray is not registered")?,
                )?;
                self.arrays.insert(array, objects);
                Ok(array)
            }
            NativeMethod::SetContainsObject => {
                let needle = args.first().copied().unwrap_or(0);
                Ok(u64::from(
                    self.sets
                        .get(&receiver)
                        .is_some_and(|set| set.contains(&needle)),
                ))
            }
            NativeMethod::EventAllTouches => Ok(self.events.get(&receiver).copied().unwrap_or(0)),
            NativeMethod::TouchPhase => {
                Ok(self.touches.get(&receiver).map_or(0, |touch| touch.phase))
            }
            NativeMethod::TouchTapCount => Ok(self
                .touches
                .get(&receiver)
                .map_or(0, |touch| touch.tap_count)),
            NativeMethod::TouchView => {
                Ok(self.touches.get(&receiver).map_or(0, |touch| touch.view))
            }
            NativeMethod::ViewWindow => {
                if self.windows.contains(&receiver) {
                    Ok(receiver)
                } else {
                    Ok(self.windows.last().copied().unwrap_or(0))
                }
            }
            NativeMethod::Layer => {
                if let Some(layer) = self.layers.get(&receiver) {
                    return Ok(*layer);
                }
                let class = self
                    .class_address("CAEAGLLayer")
                    .ok_or("CAEAGLLayer is not registered")?;
                let layer = self.alloc_for_class(mem, class)?;
                self.layers.insert(receiver, layer);
                Ok(layer)
            }
            NativeMethod::EaglInitWithApi | NativeMethod::EaglInitWithGroup => {
                // The unshared initializer has no second argument. The other
                // argument registers can still contain values from a prior call.
                let group = if matches!(method, NativeMethod::EaglInitWithGroup) {
                    args.get(1).copied().unwrap_or(0)
                } else {
                    0
                };
                self.init_eagl_context(mem, receiver, args.first().copied().unwrap_or(0), group)
            }
            NativeMethod::EaglGetApi => Ok(self
                .eagl_contexts
                .get(&receiver)
                .map_or(0, |c| c.api as u64)),
            NativeMethod::EaglSharegroup => Ok(self
                .eagl_contexts
                .get(&receiver)
                .map_or(0, |c| c.sharegroup)),
            NativeMethod::EaglSetCurrent => {
                Ok(self.set_current_eagl_context(args.first().copied().unwrap_or(0)))
            }
            NativeMethod::EaglCurrent => Ok(self.current_eagl_context()),
            NativeMethod::EaglRenderbufferStorage => {
                // Keep the size configured from the app's supported interface
                // orientation instead of resetting every app to portrait.
                Ok(1)
            }
            NativeMethod::EaglPresent => {
                self.eagl_presents += 1;
                Ok(1)
            }
            NativeMethod::ScreenMain => {
                if let Some(screen) = self.singletons.get("UIScreen") {
                    return Ok(*screen);
                }
                let screen = self.alloc_for_class(mem, receiver)?;
                self.singletons.insert("UIScreen".into(), screen);
                Ok(screen)
            }
            NativeMethod::ScreenScreens => {
                let screen = if let Some(screen) = self.singletons.get("UIScreen") {
                    *screen
                } else {
                    let screen = self.alloc_for_class(mem, receiver)?;
                    self.singletons.insert("UIScreen".into(), screen);
                    screen
                };
                self.alloc_array_from(mem, vec![screen])
            }
            NativeMethod::ScreenMaxFps => Ok(60),
            NativeMethod::DisplayLinkCreate => {
                let class = self
                    .class_address("CADisplayLink")
                    .ok_or("CADisplayLink is not registered")?;
                let object = self.alloc_for_class(mem, class)?;
                let target = args.first().copied().unwrap_or(0);
                let selector = args.get(1).copied().unwrap_or(0);
                if std::env::var("POMEHLE_ARM64_METAL_TRACE").as_deref() == Ok("1") {
                    let sel_name = self.selector_name(mem, selector).unwrap_or_default();
                    let target_class = self
                        .object_class(target)
                        .map(str::to_string)
                        .unwrap_or_default();
                    eprintln!(
                        "[arm64] CADisplayLink +displayLinkWithTarget={target:#x} ({target_class}) selector={sel_name}"
                    );
                }
                self.display_links.insert(
                    object,
                    DisplayLink64 {
                        target,
                        selector,
                        paused: false,
                        active: false,
                        frame_interval: 1,
                        preferred_fps: 0,
                        tick_counter: 0,
                    },
                );
                Ok(object)
            }
            NativeMethod::DisplayLinkAddToRunLoop => {
                if let Some(link) = self.display_links.get_mut(&receiver) {
                    link.active = true;
                }
                Ok(0)
            }
            NativeMethod::DisplayLinkRemoveFromRunLoop => {
                if let Some(link) = self.display_links.get_mut(&receiver) {
                    link.active = false;
                }
                Ok(0)
            }
            NativeMethod::DisplayLinkInvalidate => {
                if let Some(link) = self.display_links.get_mut(&receiver) {
                    link.active = false;
                }
                Ok(0)
            }
            NativeMethod::DisplayLinkSetPaused => {
                if let Some(link) = self.display_links.get_mut(&receiver) {
                    link.paused = args.first().copied().unwrap_or(0) != 0;
                }
                Ok(0)
            }
            NativeMethod::DisplayLinkPaused => Ok(self
                .display_links
                .get(&receiver)
                .map(|link| link.paused as u64)
                .unwrap_or(0)),
            NativeMethod::DisplayLinkSetPreferredFps => {
                if let Some(link) = self.display_links.get_mut(&receiver) {
                    let fps = (args.first().copied().unwrap_or(0) as i64).clamp(0, 60) as u32;
                    link.preferred_fps = fps;
                }
                Ok(0)
            }
            NativeMethod::DisplayLinkPreferredFps => {
                Ok(self.display_links.get(&receiver).map_or(60, |link| {
                    if link.preferred_fps > 0 {
                        u64::from(link.preferred_fps)
                    } else {
                        u64::from(60 / link.frame_interval.max(1))
                    }
                }))
            }
            NativeMethod::DisplayLinkSetFrameInterval => {
                if let Some(link) = self.display_links.get_mut(&receiver) {
                    let interval = (args.first().copied().unwrap_or(1) as i64).clamp(1, 60) as u32;
                    link.frame_interval = interval;
                }
                Ok(0)
            }
            NativeMethod::DisplayLinkFrameInterval => Ok(self
                .display_links
                .get(&receiver)
                .map_or(1, |link| u64::from(link.frame_interval))),
            NativeMethod::TimerScheduled => self.alloc_for_class(mem, receiver),
            NativeMethod::AddSubview => {
                let child = args.first().copied().unwrap_or(0);
                if child != 0 {
                    self.view_superviews.insert(child, receiver);
                }
                self.effects.push(HostEffect::SubviewAdded {
                    parent: receiver,
                    child,
                });
                Ok(0)
            }
            NativeMethod::RemoveFromSuperview => {
                self.view_superviews.remove(&receiver);
                Ok(0)
            }
            NativeMethod::LayerClass => Ok(self.class_address("CAEAGLLayer").unwrap_or(0)),
            NativeMethod::MakeKeyAndVisible => {
                self.effects.push(HostEffect::WindowBecameVisible(receiver));
                Ok(0)
            }
            NativeMethod::SharedApplication => {
                if let Some(instance) = self.singletons.get("UIApplication") {
                    return Ok(*instance);
                }
                let instance = self.alloc_for_class(mem, receiver)?;
                self.singletons.insert("UIApplication".into(), instance);
                self.effects.push(HostEffect::ApplicationCreated(instance));
                Ok(instance)
            }
            NativeMethod::SetDelegate => {
                let delegate = args.first().copied().unwrap_or(0);
                self.application_delegate = Some(delegate);
                Ok(0)
            }
            NativeMethod::GetDelegate => Ok(self.application_delegate.unwrap_or(0)),
            NativeMethod::StringWithUtf8 => {
                let text = read_cstr(mem, args.first().copied().unwrap_or(0))?;
                self.alloc_string(mem, &text)
            }
            NativeMethod::StringInitUtf8 => {
                let text = read_cstr(mem, args.first().copied().unwrap_or(0))?;
                self.write_string_object(mem, receiver, &text)?;
                Ok(receiver)
            }
            NativeMethod::StringWithContentsUrl | NativeMethod::StringInitContentsUrl => {
                let url_obj = args.first().copied().unwrap_or(0);
                let url_text = self
                    .url_string(url_obj)
                    .or_else(|| self.read_string_object(mem, url_obj).ok().flatten())
                    .unwrap_or_default();
                let raw_path = url_text.strip_prefix("file://").unwrap_or(&url_text);
                let raw_path = raw_path.strip_prefix("localhost").unwrap_or(raw_path);
                let mut bytes = Vec::new();
                let raw = raw_path.as_bytes();
                let mut i = 0;
                while i < raw.len() {
                    if raw[i] == b'%' && i + 2 < raw.len() {
                        if let Ok(v) = u8::from_str_radix(
                            std::str::from_utf8(&raw[i + 1..i + 3]).unwrap_or(""),
                            16,
                        ) {
                            bytes.push(v);
                            i += 3;
                            continue;
                        }
                    }
                    bytes.push(raw[i]);
                    i += 1;
                }
                let path = String::from_utf8_lossy(&bytes).into_owned();
                match std::fs::read(&path) {
                    Ok(data) => {
                        let text = String::from_utf8_lossy(&data).into_owned();
                        log!("[nsstring] URL contents {path} -> {} bytes", data.len());
                        if method == NativeMethod::StringInitContentsUrl {
                            self.write_string_object(mem, receiver, &text)?;
                            Ok(receiver)
                        } else {
                            self.alloc_string(mem, &text)
                        }
                    }
                    Err(e) => {
                        log!("[nsstring] URL contents {path} failed: {e}");
                        Ok(0)
                    }
                }
            }
            NativeMethod::RunLoopCurrent => self.singleton(mem, "NSRunLoop"),
            NativeMethod::StringPathExtension => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let extension = std::path::Path::new(&text)
                    .extension()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.alloc_string(mem, &extension)
            }
            NativeMethod::StringDeleteExtension => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let path = std::path::Path::new(&text);
                let result = match (path.parent(), path.file_stem()) {
                    (Some(parent), Some(stem)) => parent.join(stem).to_string_lossy().into_owned(),
                    _ => text,
                };
                self.alloc_string(mem, &result)
            }
            NativeMethod::StringLastPath => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let result = std::path::Path::new(&text)
                    .file_name()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.alloc_string(mem, &result)
            }
            NativeMethod::StringDeleteLastPath => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let result = std::path::Path::new(&text)
                    .parent()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.alloc_string(mem, &result)
            }
            NativeMethod::StringAppendExtension => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let extension = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let result = format!("{text}.{}", extension.trim_start_matches('.'));
                self.alloc_string(mem, &result)
            }
            NativeMethod::StringWithContents => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let bytes = std::fs::read(&path).unwrap_or_default();
                let text = String::from_utf8_lossy(&bytes).into_owned();
                log!(
                    "NSString stringWithContentsOfFile: {path} -> {} bytes",
                    bytes.len()
                );
                self.alloc_string(mem, &text)
            }
            NativeMethod::StringFormat
            | NativeMethod::StringInitFormat
            | NativeMethod::StringAppendFormat
            | NativeMethod::StringAppendFormatTo => {
                self.call_string_format(mem, method, receiver, args, None)
            }
            NativeMethod::StringInitBytes => {
                let bytes_ptr = args.first().copied().unwrap_or(0);
                let length = args.get(1).copied().unwrap_or(0).min(0x10000) as usize;
                let bytes = if bytes_ptr == 0 || length == 0 {
                    Vec::new()
                } else {
                    mem.read_bytes(bytes_ptr, length).unwrap_or_default()
                };
                let text = String::from_utf8_lossy(&bytes).into_owned();
                self.write_string_object(mem, receiver, &text)?;
                Ok(receiver)
            }
            NativeMethod::StringInitString => {
                let source = args.first().copied().unwrap_or(0);
                let text = self.read_string_object(mem, source)?.unwrap_or_default();
                self.write_string_object(mem, receiver, &text)?;
                Ok(receiver)
            }
            NativeMethod::StringInitDataEncoding => {
                let data = args.first().copied().unwrap_or(0);
                let bytes = self.data_bytes_current(mem, data);
                let text = String::from_utf8_lossy(&bytes).into_owned();
                self.write_string_object(mem, receiver, &text)?;
                Ok(receiver)
            }
            NativeMethod::StringGetBytes => {
                let destination = args.first().copied().unwrap_or(0);
                let max_length = args.get(1).copied().unwrap_or(0) as usize;
                let used_length = args.get(2).copied().unwrap_or(0);
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let bytes = text.as_bytes();
                let count = max_length.min(bytes.len());
                if destination != 0 && count != 0 {
                    mem.write_bytes(destination, &bytes[..count])
                        .ok_or("Could not copy NSString getBytes")?;
                }
                if used_length != 0 {
                    write_u64(mem, used_length, count as u64)?;
                }
                Ok(1)
            }
            NativeMethod::StringLength => Ok(self
                .read_string_object(mem, receiver)?
                .map_or(0, |s| s.encode_utf16().count() as u64)),
            NativeMethod::StringFloatValue => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let value = text.trim().parse::<f32>().unwrap_or(0.0);
                Ok(value.to_bits() as u64)
            }
            NativeMethod::StringDoubleValue => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                Ok(text.trim().parse::<f64>().unwrap_or(0.0).to_bits())
            }
            NativeMethod::StringUtf8Ptr => Ok(read_u64(mem, receiver + 16)?),
            NativeMethod::StringEquals | NativeMethod::StringCopy => {
                if matches!(method, NativeMethod::StringCopy) {
                    return Ok(receiver);
                }
                let left = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let right = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                Ok((left == right) as u64)
            }
            NativeMethod::StringAppendPath => {
                let left = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let right = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let text = if right.is_empty() {
                    left
                } else if left.is_empty() {
                    right
                } else {
                    format!(
                        "{}/{}",
                        left.trim_end_matches('/'),
                        right.trim_start_matches('/')
                    )
                };
                self.alloc_string(mem, &text)
            }
            NativeMethod::StringAppend => {
                let left = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let right = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                self.alloc_string(mem, &(left + &right))
            }
            NativeMethod::StringAppendTo => {
                let left = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let right = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                self.write_string_object(mem, receiver, &(left + &right))?;
                Ok(receiver)
            }
            NativeMethod::StringSet => {
                let text = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                self.write_string_object(mem, receiver, &text)?;
                Ok(receiver)
            }
            NativeMethod::StringMutableCopy => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let class = self
                    .class_address("NSMutableString")
                    .or_else(|| self.class_address("NSString"))
                    .ok_or("NSString is not registered")?;
                let object = self.alloc_for_class(mem, class)?;
                self.write_string_object(mem, object, &text)?;
                Ok(object)
            }
            NativeMethod::StringReplaceCharactersInRange => {
                let current = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let loc = args.first().copied().unwrap_or(0) as usize;
                let len = args.get(1).copied().unwrap_or(0) as usize;
                let replacement = self
                    .read_string_object(mem, args.get(2).copied().unwrap_or(0))?
                    .unwrap_or_default();
                let result = utf16_splice(&current, loc, len, &replacement);
                self.write_string_object(mem, receiver, &result)?;
                Ok(0)
            }
            NativeMethod::StringDeleteCharactersInRange => {
                let current = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let loc = args.first().copied().unwrap_or(0) as usize;
                let len = args.get(1).copied().unwrap_or(0) as usize;
                let result = utf16_splice(&current, loc, len, "");
                self.write_string_object(mem, receiver, &result)?;
                Ok(0)
            }
            NativeMethod::StringInsertAt => {
                let left = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let insert = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let index = args.get(1).copied().unwrap_or(0) as usize;
                let result = utf16_splice(&left, index, 0, &insert);
                self.write_string_object(mem, receiver, &result)?;
                Ok(receiver)
            }
            NativeMethod::StringStandardizingPath => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let normalized = if text.starts_with('/') {
                    let mut parts: Vec<&str> = Vec::new();
                    for part in text.split('/') {
                        match part {
                            "" | "." => {}
                            ".." => {
                                parts.pop();
                            }
                            other => parts.push(other),
                        }
                    }
                    let mut result = String::from("/");
                    result.push_str(&parts.join("/"));
                    if result.len() > 1 && text.ends_with('/') {
                        result.push('/');
                    }
                    result
                } else {
                    text
                };
                self.alloc_string(mem, &normalized)
            }
            NativeMethod::StringDescription => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                self.alloc_string(mem, &text)
            }
            NativeMethod::NumberBool
            | NativeMethod::NumberU32
            | NativeMethod::NumberU64
            | NativeMethod::NumberInt => {
                let value = args.first().copied().unwrap_or(0);
                let normalized = match method {
                    NativeMethod::NumberBool => ((value & 0xff) != 0) as u64,
                    NativeMethod::NumberU32 => value as u32 as u64,
                    NativeMethod::NumberInt => (value as i32) as i64 as u64,
                    _ => value,
                };
                self.alloc_number(mem, normalized)
            }
            NativeMethod::NumberBoolValue
            | NativeMethod::NumberU64Value
            | NativeMethod::NumberIntValue => {
                let value = self
                    .number_floats
                    .get(&receiver)
                    .map(|value| *value as u64)
                    .unwrap_or_else(|| self.numbers.get(&receiver).copied().unwrap_or(0));
                Ok(if matches!(method, NativeMethod::NumberBoolValue) {
                    (value != 0) as u64
                } else {
                    value
                })
            }
            NativeMethod::NumberFloatValue => {
                let value = self
                    .number_floats
                    .get(&receiver)
                    .copied()
                    .unwrap_or_else(|| self.numbers.get(&receiver).copied().unwrap_or(0) as f64);
                if debug_objc_class("NSNumber") {
                    eprintln!("[number] floatValue {receiver:#x} -> {value}");
                }
                Ok((value as f32).to_bits() as u64)
            }
            NativeMethod::NumberDoubleValue => {
                let value = self
                    .number_floats
                    .get(&receiver)
                    .copied()
                    .unwrap_or_else(|| self.numbers.get(&receiver).copied().unwrap_or(0) as f64);
                if debug_objc_class("NSNumber") {
                    eprintln!("[number] doubleValue {receiver:#x} -> {value}");
                }
                Ok(value.to_bits())
            }
            NativeMethod::NumberDescription => {
                let value = self.numbers.get(&receiver).copied().unwrap_or(0);
                self.alloc_string(mem, &(value as i64).to_string())
            }
            NativeMethod::NumberCompare => {
                let other = args.first().copied().unwrap_or(0);
                let lhs = self
                    .number_floats
                    .get(&receiver)
                    .copied()
                    .unwrap_or_else(|| {
                        self.numbers.get(&receiver).copied().unwrap_or(0) as i64 as f64
                    });
                let rhs = self.number_floats.get(&other).copied().unwrap_or_else(|| {
                    self.numbers.get(&other).copied().unwrap_or(0) as i64 as f64
                });
                let ord: i64 = if lhs < rhs {
                    -1
                } else if lhs > rhs {
                    1
                } else {
                    0
                };
                Ok(ord as u64)
            }
            NativeMethod::NumberIsEqual => {
                let other = args.first().copied().unwrap_or(0);
                if other == 0 {
                    return Ok(0);
                }
                let lhs = self
                    .number_floats
                    .get(&receiver)
                    .copied()
                    .unwrap_or_else(|| {
                        self.numbers.get(&receiver).copied().unwrap_or(0) as i64 as f64
                    });
                let rhs = self.number_floats.get(&other).copied().unwrap_or_else(|| {
                    self.numbers.get(&other).copied().unwrap_or(0) as i64 as f64
                });
                Ok((lhs == rhs) as u64)
            }
            NativeMethod::NumberInitU32
            | NativeMethod::NumberInitU64
            | NativeMethod::NumberInitInt => {
                let raw = args.first().copied().unwrap_or(0);
                let value = match method {
                    NativeMethod::NumberInitU32 => raw as u32 as u64,
                    NativeMethod::NumberInitInt => raw as i32 as i64 as u64,
                    _ => raw,
                };
                if receiver != 0 {
                    self.numbers.insert(receiver, value);
                    self.number_floats.remove(&receiver);
                }
                Ok(receiver)
            }
            NativeMethod::DictWithObjects => {
                let dictionary = self.alloc_dictionary(mem)?;
                for pair in args.chunks(2) {
                    if pair.len() < 2 || pair[0] == 0 || pair[1] == 0 {
                        break;
                    }
                    self.dict_set(mem, dictionary, pair[1], pair[0]);
                }
                Ok(dictionary)
            }
            NativeMethod::DictWithObjectsArrays => {
                let objects_ptr = args.first().copied().unwrap_or(0);
                let keys_ptr = args.get(1).copied().unwrap_or(0);
                let count = args.get(2).copied().unwrap_or(0).min(4096);
                let dictionary = self.alloc_dictionary(mem)?;
                for index in 0..count {
                    let object = read_u64(mem, objects_ptr.wrapping_add(index * 8))?;
                    let key = read_u64(mem, keys_ptr.wrapping_add(index * 8))?;
                    if key != 0 && object != 0 {
                        self.dict_set(mem, dictionary, key, object);
                    }
                }
                Ok(dictionary)
            }
            NativeMethod::DictAddEntries | NativeMethod::DictSetValues => {
                let source = args.first().copied().unwrap_or(0);
                let entries = self.dictionaries.get(&source).cloned().unwrap_or_default();
                for (key, value) in entries {
                    self.dict_set(mem, receiver, key, value);
                }
                Ok(0)
            }
            NativeMethod::DictCopy => {
                let entries = self
                    .dictionaries
                    .get(&receiver)
                    .cloned()
                    .unwrap_or_default();
                let class = self
                    .class_address("NSDictionary")
                    .ok_or("NSDictionary is not registered")?;
                let copy = self.alloc_for_class(mem, class)?;
                self.dictionaries.insert(copy, entries);
                Ok(copy)
            }
            NativeMethod::DictEmpty => self.alloc_dictionary(mem),
            NativeMethod::DictWithContentsOfFile => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                if path.is_empty() {
                    return Ok(0);
                }
                let Ok(plist) = plist::Value::from_file(&path) else {
                    log!("NSDictionary contentsOfFile: {path:?} -> nil");
                    return Ok(0);
                };
                let Some(dictionary) = plist.as_dictionary() else {
                    return Ok(0);
                };
                let mut entries = Vec::with_capacity(dictionary.len());
                for (key, item) in dictionary.iter() {
                    let key_obj = self.alloc_string(mem, key)?;
                    let item_obj = self.plist_value_to_guest(mem, item)?;
                    entries.push((key_obj, item_obj));
                }
                if !class_method && receiver != 0 {
                    for (key_obj, item_obj) in entries {
                        self.dict_set(mem, receiver, key_obj, item_obj);
                    }
                    Ok(receiver)
                } else {
                    self.alloc_dictionary_from_objects(mem, &entries)
                }
            }
            NativeMethod::DictWithDictionary => {
                let source = args.first().copied().unwrap_or(0);
                let entries = self.dictionaries.get(&source).cloned().unwrap_or_default();
                let dictionary = self.alloc_dictionary(mem)?;
                for (key, value) in entries {
                    self.dict_set(mem, dictionary, key, value);
                }
                Ok(dictionary)
            }
            NativeMethod::DictSetSafe => {
                let value = args.first().copied().unwrap_or(0);
                let key = args.get(1).copied().unwrap_or(0);
                if value != 0 && key != 0 {
                    self.dict_set(mem, receiver, key, value);
                }
                Ok(0)
            }
            NativeMethod::DefaultsRepresentation => Ok(receiver),
            NativeMethod::DictGet => {
                let key = args.first().copied().unwrap_or(0);
                let value = self.dict_lookup(mem, receiver, key);
                if std::env::var_os("POMEHLE_ARM64_BUNDLE_TRACE").is_some() {
                    if let Some(text) = self.read_string_object(mem, key).ok().flatten() {
                        if text.contains("CFBundle") || text.contains("Version") {
                            let val_text = self.read_string_object(mem, value).ok().flatten();
                            eprintln!(
                                "[dict] get {text:?} on {receiver:#x} -> {value:#x} {:?}",
                                val_text
                            );
                        }
                    }
                }
                Ok(value)
            }
            NativeMethod::DictSet => {
                let value = args.first().copied().unwrap_or(0);
                let key = args.get(1).copied().unwrap_or(0);
                self.dict_set(mem, receiver, key, value);
                Ok(0)
            }
            NativeMethod::DictRemove => {
                let key = args.first().copied().unwrap_or(0);
                if let Some(i) = self.dictionary_index(mem, receiver, key) {
                    if let Some(entries) = self.dictionaries.get_mut(&receiver) {
                        entries.remove(i);
                    }
                }
                Ok(0)
            }
            NativeMethod::DictRemoveAll => {
                if let Some(entries) = self.dictionaries.get_mut(&receiver) {
                    entries.clear();
                }
                Ok(0)
            }
            NativeMethod::DictCount => Ok(self
                .dictionaries
                .get(&receiver)
                .map_or(0, |entries| entries.len() as u64)),
            NativeMethod::DictFileSize => {
                let mut size = 0u64;
                if let Some(entries) = self.dictionaries.get(&receiver).cloned() {
                    for (k, v) in entries {
                        if self.read_string_object(mem, k)?.as_deref() == Some("NSFileSize") {
                            size = self.number_value(v).map_or(0, |n| n.max(0.0) as u64);
                            break;
                        }
                    }
                }
                Ok(size)
            }
            NativeMethod::DictAllKeys => {
                let array = self.alloc_array(mem)?;
                let keys: Vec<u64> = self
                    .dictionaries
                    .get(&receiver)
                    .map(|entries| entries.iter().map(|(key, _)| *key).collect())
                    .unwrap_or_default();
                self.arrays.entry(array).or_default().extend(keys);
                Ok(array)
            }
            NativeMethod::One => Ok(1),
            NativeMethod::ConformsToProtocol => Ok(1),
            NativeMethod::StringLengthOfBytes => {
                // The encodings these apps pass (UTF-8 and ASCII) are
                // byte-preserving for the text the guest holds, so the UTF-8
                // length is the byte count.
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                Ok(text.len() as u64)
            }
            NativeMethod::StringWithCStringEncoding => {
                let text = read_cstr(mem, args.first().copied().unwrap_or(0)).unwrap_or_default();
                self.alloc_string(mem, &text)
            }
            NativeMethod::StringPercentEncoded => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                self.alloc_string(mem, &text)
            }
            NativeMethod::StringInitEmpty => {
                if class_method {
                    let object = self.alloc_for_class(mem, receiver)?;
                    self.write_string_object(mem, object, "")?;
                    Ok(object)
                } else {
                    self.write_string_object(mem, receiver, "")?;
                    Ok(receiver)
                }
            }
            NativeMethod::StringEmpty => {
                let class = if self.class_by_address.contains_key(&receiver) {
                    receiver
                } else {
                    self.class_address("NSString")
                        .ok_or("NSString is not registered")?
                };
                let object = self.alloc_for_class(mem, class)?;
                self.write_string_object(mem, object, "")?;
                Ok(object)
            }
            NativeMethod::StringLowercase => {
                let text = self
                    .read_string_object(mem, receiver)?
                    .unwrap_or_default()
                    .to_lowercase();
                self.alloc_string(mem, &text)
            }
            NativeMethod::StringUppercase => {
                let text = self
                    .read_string_object(mem, receiver)?
                    .unwrap_or_default()
                    .to_uppercase();
                self.alloc_string(mem, &text)
            }
            NativeMethod::StringGetCString => {
                let buf = args.first().copied().unwrap_or(0);
                let max_len = args.get(1).copied().unwrap_or(0) as usize;
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let bytes = text.as_bytes();
                if buf == 0 || max_len == 0 || bytes.len() + 1 > max_len {
                    return Ok(0);
                }
                mem.write_bytes(buf, bytes);
                mem.write_bytes(buf + bytes.len() as u64, &[0]);
                Ok(1)
            }
            NativeMethod::StringWithString => {
                let text = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let class = if self.class_by_address.contains_key(&receiver) {
                    receiver
                } else {
                    self.class_address("NSString")
                        .ok_or("NSString is not registered")?
                };
                let object = self.alloc_for_class(mem, class)?;
                self.write_string_object(mem, object, &text)?;
                Ok(object)
            }
            NativeMethod::ThreadIsMainThread => {
                // True only on the thread that created this ObjC runtime.
                Ok(if std::thread::current().id() == self.main_thread_id {
                    1
                } else {
                    0
                })
            }
            NativeMethod::DeviceSetBatteryMonitoring => {
                self.battery_monitoring = args.first().copied().unwrap_or(0) != 0;
                Ok(0)
            }
            NativeMethod::DeviceIsBatteryMonitoring => Ok(self.battery_monitoring as u64),
            // `UIDeviceBatteryStateUnknown`: there is no battery to report.
            NativeMethod::DeviceBatteryState => Ok(0),
            NativeMethod::UuidNew => self.alloc_for_class(mem, receiver),
            NativeMethod::UuidString => {
                // Derived from the object address, so every UUID object has a
                // distinct, stable identifier string.
                let text = format!(
                    "{:08X}-{:04X}-4{:03X}-{:04X}-{:012X}",
                    (receiver >> 32) as u32,
                    (receiver >> 16) as u16,
                    ((receiver >> 4) as u16) & 0x0fff,
                    0x8000 | ((receiver & 0x3fff) as u16),
                    receiver & 0xffff_ffff_ffff
                );
                self.alloc_string(mem, &text)
            }
            NativeMethod::TimeZoneLocal => self.singleton(mem, "NSTimeZone"),
            NativeMethod::TimeZoneName => self.alloc_string(mem, "GMT"),
            NativeMethod::DictInitWithObjectsForKeys => {
                let objects = self
                    .arrays
                    .get(&args.first().copied().unwrap_or(0))
                    .cloned();
                let keys = self.arrays.get(&args.get(1).copied().unwrap_or(0)).cloned();
                let entries: Vec<(u64, u64)> = match (keys, objects) {
                    (Some(keys), Some(objects)) => keys.into_iter().zip(objects).collect(),
                    _ => Vec::new(),
                };
                self.dictionaries.insert(receiver, entries);
                Ok(receiver)
            }
            NativeMethod::DictInitWithDictionary => {
                // `copyItems` is ignored: this runtime never deallocates, so
                // sharing the source's objects is safe.
                let source = args.first().copied().unwrap_or(0);
                let entries = self.dictionaries.get(&source).cloned().unwrap_or_default();
                self.dictionaries.insert(receiver, entries);
                Ok(receiver)
            }
            NativeMethod::CharSetIsSupersetOfSet => {
                let mine = self.character_set_chars(mem, receiver);
                let theirs = self.character_set_chars(mem, args.first().copied().unwrap_or(0));
                Ok(theirs.chars().all(|value| mine.contains(value)) as u64)
            }
            NativeMethod::ArrayEmpty => self.alloc_array(mem),
            NativeMethod::ArrayWithContentsOfFile => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                if path.is_empty() {
                    return Ok(0);
                }
                let Ok(plist) = plist::Value::from_file(&path) else {
                    log!("NSArray contentsOfFile: {path:?} -> nil");
                    return Ok(0);
                };
                let Some(items) = plist.as_array() else {
                    return Ok(0);
                };
                let mut objects = Vec::with_capacity(items.len());
                for item in items {
                    objects.push(self.plist_value_to_guest(mem, item)?);
                }
                if !class_method && receiver != 0 {
                    self.arrays.insert(receiver, objects);
                    Ok(receiver)
                } else {
                    self.alloc_array_from(mem, objects)
                }
            }
            NativeMethod::ArrayCount => Ok(self
                .arrays
                .get(&receiver)
                .map_or(0, |objects| objects.len() as u64)),
            NativeMethod::ArrayObjectAt | NativeMethod::ArrayObjectAtIndexedSubscript => {
                let index = args.first().copied().unwrap_or(0) as usize;
                Ok(self
                    .arrays
                    .get(&receiver)
                    .and_then(|objects| objects.get(index))
                    .copied()
                    .unwrap_or(0))
            }
            NativeMethod::ArrayCopy => {
                let objects = self.arrays.get(&receiver).cloned().unwrap_or_default();
                self.alloc_array_from(mem, objects)
            }
            NativeMethod::ArrayWithArray => {
                let source = args.first().copied().unwrap_or(0);
                let objects = self.arrays.get(&source).cloned().unwrap_or_default();
                self.alloc_array_from(mem, objects)
            }
            NativeMethod::ArrayWithObjectsCount => {
                let pointer = args.first().copied().unwrap_or(0);
                let count = args.get(1).copied().unwrap_or(0).min(0x10000) as usize;
                let mut objects = Vec::with_capacity(count);
                for index in 0..count {
                    objects.push(read_u64(mem, pointer + (index as u64) * 8)?);
                }
                self.alloc_array_from(mem, objects)
            }
            NativeMethod::ArrayEnumerateUsingBlock => Ok(0),
            NativeMethod::ArrayLastObject => Ok(self
                .arrays
                .get(&receiver)
                .and_then(|objects| objects.last().copied())
                .unwrap_or(0)),
            NativeMethod::ArrayRemoveLastObject => {
                if let Some(objects) = self.arrays.get_mut(&receiver) {
                    objects.pop();
                }
                Ok(0)
            }
            NativeMethod::ArrayAdd => {
                if class_method {
                    let array = self.alloc_array(mem)?;
                    let objects: Vec<u64> = args
                        .iter()
                        .copied()
                        .take_while(|value| *value != 0)
                        .collect();
                    self.arrays.entry(array).or_default().extend(objects);
                    Ok(array)
                } else {
                    let value = args.first().copied().unwrap_or(0);
                    self.arrays.entry(receiver).or_default().push(value);
                    Ok(0)
                }
            }
            NativeMethod::ArrayRemoveAll => {
                self.arrays.entry(receiver).or_default().clear();
                self.dictionaries.entry(receiver).or_default().clear();
                Ok(0)
            }
            NativeMethod::ArrayRemoveAtIndex => {
                let index = args.first().copied().unwrap_or(0) as usize;
                if let Some(objects) = self.arrays.get_mut(&receiver) {
                    if index < objects.len() {
                        objects.remove(index);
                    }
                }
                Ok(0)
            }
            NativeMethod::ArrayRemoveObject => {
                let target = args.first().copied().unwrap_or(0);
                let index = self.array_index_of(receiver, target);
                if let Some(index) = index {
                    if let Some(objects) = self.arrays.get_mut(&receiver) {
                        objects.remove(index);
                    }
                }
                Ok(0)
            }
            NativeMethod::ArrayInsertAtIndex => {
                let value = args.first().copied().unwrap_or(0);
                let index = args.get(1).copied().unwrap_or(0) as usize;
                let objects = self.arrays.entry(receiver).or_default();
                let index = index.min(objects.len());
                objects.insert(index, value);
                Ok(0)
            }
            NativeMethod::ArrayReplaceAtIndex => {
                let index = args.first().copied().unwrap_or(0) as usize;
                let value = args.get(1).copied().unwrap_or(0);
                if let Some(objects) = self.arrays.get_mut(&receiver) {
                    if index < objects.len() {
                        objects[index] = value;
                    }
                }
                Ok(0)
            }
            NativeMethod::ArrayIndexOfObject => {
                let target = args.first().copied().unwrap_or(0);
                Ok(self
                    .array_index_of(receiver, target)
                    .map_or(i64::MAX as u64, |index| index as u64))
            }
            NativeMethod::ArrayExchange => {
                let first = args.first().copied().unwrap_or(0) as usize;
                let second = args.get(1).copied().unwrap_or(0) as usize;
                if let Some(objects) = self.arrays.get_mut(&receiver) {
                    if first < objects.len() && second < objects.len() {
                        objects.swap(first, second);
                    }
                }
                Ok(0)
            }
            NativeMethod::ArrayAddObjectsFromArray => {
                let other = args.first().copied().unwrap_or(0);
                let objects = self.arrays.get(&other).cloned().unwrap_or_default();
                self.arrays.entry(receiver).or_default().extend(objects);
                Ok(0)
            }
            NativeMethod::ArrayRemoveObjectsInArray => {
                let other = args.first().copied().unwrap_or(0);
                let remove = self.arrays.get(&other).cloned().unwrap_or_default();
                if let Some(objects) = self.arrays.get_mut(&receiver) {
                    objects.retain(|object| !remove.contains(object));
                }
                Ok(0)
            }
            NativeMethod::ArrayFirstObject => Ok(self
                .arrays
                .get(&receiver)
                .and_then(|objects| objects.first().copied())
                .unwrap_or(0)),
            NativeMethod::BundleMain => {
                if class_method {
                    let path = self.bundle_path();
                    let object = self.singleton(mem, "NSBundle")?;
                    self.bundle_paths.entry(object).or_insert(path);
                    Ok(object)
                } else {
                    Ok(receiver)
                }
            }
            NativeMethod::BundlePath => {
                if self.object_class(receiver) == Some("NSURL") {
                    let text = self.urls.get(&receiver).cloned().unwrap_or_default();
                    return self.alloc_string(mem, &text);
                }
                let text = self
                    .bundle_paths
                    .get(&receiver)
                    .cloned()
                    .unwrap_or_else(|| self.bundle_path());
                self.alloc_string(mem, &text)
            }
            NativeMethod::BundleLocalizedString => {
                let key = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let value = self
                    .read_string_object(mem, args.get(1).copied().unwrap_or(0))?
                    .unwrap_or_default();
                let table = self
                    .read_string_object(mem, args.get(2).copied().unwrap_or(0))?
                    .unwrap_or_default();
                // Foundation looks the key up in the table first and only then
                // falls back to `value`, then to the key itself.
                let text = if key.is_empty() {
                    value.clone()
                } else {
                    let name = if table.is_empty() {
                        "Localizable".to_string()
                    } else {
                        table.clone()
                    };
                    let bundle = self.bundle_path();
                    let entries = self
                        .strings_tables
                        .entry(name.clone())
                        .or_insert_with(|| load_strings_table(&bundle, &name));
                    match entries.as_ref().and_then(|table| table.get(&key)) {
                        Some(found) => found.clone(),
                        None if !value.is_empty() => value.clone(),
                        None => key.clone(),
                    }
                };
                log!(
                    "NSBundle localizedStringForKey: {key:?} value={value:?} table={table:?} -> {text:?}"
                );
                self.alloc_string(mem, &text)
            }
            NativeMethod::BundleResourcePath => {
                let resource = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let extension = self
                    .read_string_object(mem, args.get(1).copied().unwrap_or(0))?
                    .unwrap_or_default();
                let mut path = self.bundle_path();
                if !resource.is_empty() {
                    path.push('/');
                    path.push_str(&resource);
                }
                if !extension.is_empty() {
                    path.push('.');
                    path.push_str(extension.trim_start_matches('.'));
                }
                log!("NSBundle pathForResource: {resource:?} ofType: {extension:?} -> {path}");
                self.alloc_string(mem, &path)
            }
            NativeMethod::DefaultsStandard => {
                let object = self.singleton(mem, "NSUserDefaults")?;
                self.dictionaries.entry(object).or_default();
                Ok(object)
            }
            NativeMethod::DefaultsGet => {
                let key = args.first().copied().unwrap_or(0);
                let value = self.dict_lookup(mem, receiver, key);
                if value == 0
                    && self.read_string_object(mem, key)?.as_deref() == Some("AppleLanguages")
                {
                    return self.call_native(
                        NativeMethod::LocalePreferredLanguages,
                        mem,
                        receiver,
                        class_address,
                        false,
                        &[],
                    );
                }
                Ok(value)
            }
            NativeMethod::DefaultsBool | NativeMethod::DefaultsInteger => {
                let key = args.first().copied().unwrap_or(0);
                let obj = self.dict_lookup(mem, receiver, key);
                if obj == 0 {
                    return Ok(0);
                }
                let raw = if let Some(&f) = self.number_floats.get(&obj) {
                    if matches!(method, NativeMethod::DefaultsBool) {
                        (f != 0.0) as u64
                    } else {
                        f as i64 as u64
                    }
                } else if let Some(&n) = self.numbers.get(&obj) {
                    if matches!(method, NativeMethod::DefaultsBool) {
                        (n != 0) as u64
                    } else {
                        n
                    }
                } else if let Some(text) = self.read_string_object(mem, obj)? {
                    let trimmed = text.trim();
                    if matches!(method, NativeMethod::DefaultsBool) {
                        let lower = trimmed.to_ascii_lowercase();
                        (lower == "yes"
                            || lower == "true"
                            || lower == "1"
                            || trimmed.parse::<f64>().is_ok_and(|v| v != 0.0))
                            as u64
                    } else {
                        trimmed.parse::<i64>().unwrap_or(0) as u64
                    }
                } else {
                    0
                };
                Ok(raw)
            }
            NativeMethod::DefaultsSet => {
                let value = args.first().copied().unwrap_or(0);
                let key = args.get(1).copied().unwrap_or(0);
                self.dict_set(mem, receiver, key, value);
                Ok(0)
            }
            NativeMethod::DefaultsRegister => {
                let defaults = args.first().copied().unwrap_or(0);
                let entries = self
                    .dictionaries
                    .get(&defaults)
                    .cloned()
                    .unwrap_or_default();
                for (key, value) in entries {
                    if self.dict_lookup(mem, receiver, key) == 0 {
                        self.dict_set(mem, receiver, key, value);
                    }
                }
                Ok(0)
            }
            NativeMethod::DefaultsSync => Ok(1),
            NativeMethod::DeviceCurrent => self.singleton(mem, "UIDevice"),
            NativeMethod::DeviceSystemVersion => self.alloc_string(mem, "11.0"),
            NativeMethod::DeviceModel => self.alloc_string(mem, "iPhone"),
            NativeMethod::NotificationCenter => self.singleton(mem, "NSNotificationCenter"),
            NativeMethod::NotificationAdd => {
                let observer = args.first().copied().unwrap_or(0);
                let selector = args.get(1).copied().unwrap_or(0);
                let name = args.get(2).copied().unwrap_or(0);
                let object = args.get(3).copied().unwrap_or(0);
                if observer != 0
                    && selector != 0
                    && !self
                        .notification_observers
                        .contains(&(observer, selector, name, object))
                {
                    self.notification_observers
                        .push((observer, selector, name, object));
                }
                if std::env::var_os("POMEHLE_ARM64_TEXT_TRACE").is_some() {
                    let name_text = if name == 0 {
                        None
                    } else {
                        self.read_string_object(mem, name).ok().flatten()
                    };
                    eprintln!(
                        "[text] addObserver observer={observer:#x} selector={selector:#x} name={name_text:?}"
                    );
                }
                Ok(0)
            }
            NativeMethod::NotificationRemove => {
                let observer = args.first().copied().unwrap_or(0);
                if std::env::var_os("POMEHLE_ARM64_TEXT_TRACE").is_some() {
                    eprintln!(
                        "[text] removeObserver observer={observer:#x} total={}",
                        self.notification_observers.len()
                    );
                }
                if observer != 0 {
                    self.notification_observers
                        .retain(|(queued, _, _, _)| *queued != observer);
                }
                Ok(0)
            }
            NativeMethod::FileManager => self.singleton(mem, "NSFileManager"),
            NativeMethod::ProcessInfo => self.singleton(mem, "NSProcessInfo"),
            NativeMethod::AudioSessionSharedInstance => self.singleton(mem, "AVAudioSession"),
            NativeMethod::AudioSessionSampleRate => Ok(48000.0f64.to_bits()),
            NativeMethod::AudioSessionPreferredSampleRate => Ok(48000.0f64.to_bits()),
            NativeMethod::AudioSessionOutputLatency => Ok(0.01f64.to_bits()),
            NativeMethod::AudioSessionIOBufferDuration => Ok(0.005f64.to_bits()),
            NativeMethod::AudioSessionYes => Ok(1),
            NativeMethod::AudioSessionOutputVolume => Ok(1.0f32.to_bits() as u64),
            NativeMethod::ProcessIdentifier => Ok(std::process::id() as u64),
            NativeMethod::ProcessPhysicalMemory => Ok(4 * 1024 * 1024 * 1024),
            NativeMethod::ProcessEnvironment => self.alloc_dictionary_from_strings(mem, &[]),
            NativeMethod::ProcessArguments => {
                let argc = self.process_arguments.len();
                let mut objects = Vec::with_capacity(argc);
                for argument in self.process_arguments.clone() {
                    objects.push(self.alloc_string(mem, &argument)?);
                }
                self.alloc_array_from(mem, objects)
            }
            NativeMethod::ProcessName => {
                let path = self.bundle_path();
                let name = std::path::Path::new(&path)
                    .file_stem()
                    .and_then(|value| value.to_str())
                    .unwrap_or("PomeHLE")
                    .to_string();
                self.alloc_string(mem, &name)
            }
            NativeMethod::FileExists => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let exists = std::path::Path::new(&path).exists();
                log!("NSFileManager fileExistsAtPath: {path} -> {exists}");
                Ok(exists as u64)
            }
            NativeMethod::FileExistsIsDirectory => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let is_dir_ptr = args.get(1).copied().unwrap_or(0);
                let meta = std::fs::metadata(&path);
                let (exists, is_dir) = match meta {
                    Ok(m) => (true, m.is_dir()),
                    Err(_) => (false, false),
                };
                if is_dir_ptr != 0 {
                    let _ = mem.write_bytes(is_dir_ptr, &[is_dir as u8]);
                }
                log!("NSFileManager fileExistsAtPath: {path} isDirectory={is_dir} -> {exists}");
                Ok(exists as u64)
            }
            NativeMethod::FileIsReadable => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let readable = path_is_readable(&path);
                log!("NSFileManager isReadableFileAtPath: {path} -> {readable}");
                Ok(readable as u64)
            }
            NativeMethod::FileIsWritable => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let writable = path_is_writable(&path);
                log!("NSFileManager isWritableFileAtPath: {path} -> {writable}");
                Ok(writable as u64)
            }
            NativeMethod::FileIsDeletable => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let deletable = path_is_deletable(&path);
                log!("NSFileManager isDeletableFileAtPath: {path} -> {deletable}");
                Ok(deletable as u64)
            }
            NativeMethod::FileCreateDirectory => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let intermediates = args.get(1).copied().unwrap_or(0) != 0;
                // `attributes` is ignored: the emulator has no per-file
                // attribute model yet. The `error` out-parameter stays nil;
                // the BOOL return value is what callers check.
                let result = if intermediates {
                    std::fs::create_dir_all(&path)
                } else {
                    std::fs::create_dir(&path)
                };
                match result {
                    Ok(()) => {
                        log!("NSFileManager createDirectoryAtPath: {path} (intermediates={intermediates}) -> YES");
                        Ok(1)
                    }
                    Err(e) => {
                        log!("NSFileManager createDirectoryAtPath: {path} (intermediates={intermediates}) -> NO ({e})");
                        Ok(0)
                    }
                }
            }
            NativeMethod::FileAttributes => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let metadata = std::fs::metadata(&path);
                let size = metadata.map_or(0, |metadata| metadata.len());
                let dictionary = self.alloc_dictionary(mem)?;
                let key = self.alloc_string(mem, "NSFileSize")?;
                let value = self.alloc_number(mem, size)?;
                self.dict_set(mem, dictionary, key, value);
                log!("NSFileManager fileAttributesAtPath: {path} size={size}");
                Ok(dictionary)
            }
            NativeMethod::FileManagerContentsOfURL => {
                let url = args.first().copied().unwrap_or(0);
                let path = self
                    .urls
                    .get(&url)
                    .cloned()
                    .unwrap_or_default()
                    .strip_prefix("file://")
                    .unwrap_or_default()
                    .to_string();
                let mut urls = Vec::new();
                if let Ok(entries) = std::fs::read_dir(&path) {
                    let mut names: Vec<String> = entries
                        .filter_map(|entry| entry.ok())
                        .filter_map(|entry| entry.file_name().into_string().ok())
                        .collect();
                    names.sort();
                    for name in names {
                        let child = std::path::Path::new(&path).join(name);
                        let child = child.to_string_lossy().into_owned();
                        urls.push(self.alloc_file_url(mem, &child)?);
                    }
                }
                self.alloc_array_from(mem, urls)
            }
            NativeMethod::FileContents => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let bytes = std::fs::read(&path).unwrap_or_default();
                log!(
                    "NSFileManager contentsAtPath: {path} -> {} bytes",
                    bytes.len()
                );
                self.alloc_data(mem, bytes)
            }
            NativeMethod::UrlWithString | NativeMethod::UrlFile => {
                let text = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let class = self
                    .class_address("NSURL")
                    .ok_or("NSURL is not registered")?;
                let object = self.alloc_for_class(mem, class)?;
                self.urls.insert(object, text);
                Ok(object)
            }
            NativeMethod::DictWithObjectForKey => {
                let dictionary = self.alloc_dictionary(mem)?;
                let value = args.first().copied().unwrap_or(0);
                let key = args.get(1).copied().unwrap_or(0);
                if key != 0 {
                    self.dictionaries
                        .entry(dictionary)
                        .or_default()
                        .push((key, value));
                }
                Ok(dictionary)
            }
            NativeMethod::DateDistantPast => {
                let class = self
                    .class_address("NSDate")
                    .ok_or("NSDate is not registered")?;
                let object = self.alloc_for_class(mem, class)?;
                // 0001-01-01 in the Core Foundation reference frame.
                self.dates.insert(object, -63_114_076_800.0);
                Ok(object)
            }
            NativeMethod::DateIntervalSinceReferenceDate => {
                let value = if class_method {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|elapsed| elapsed.as_secs_f64() - 978_307_200.0)
                        .unwrap_or(0.0)
                } else {
                    self.dates.get(&receiver).copied().unwrap_or(0.0)
                };
                Ok(value.to_bits())
            }
            NativeMethod::DateCopy => Ok(receiver),
            NativeMethod::ColorWithRGBA => self.singleton(mem, "UIColor"),
            NativeMethod::OperationQueueMain => self.singleton(mem, "NSOperationQueue"),
            NativeMethod::NotificationAddObserverBlock => {
                // Nothing is ever posted to a block observer here, so the block
                // is not copied. The token still has to be a real object: the
                // caller stores it and hands it back to `-removeObserver:`.
                let class = self
                    .class_address("NSObject")
                    .ok_or("NSObject is not registered")?;
                self.alloc_for_class(mem, class)
            }
            NativeMethod::StringTrimCharactersInSet => {
                // The character set argument is not inspected: the only sets
                // the guests pass here are the whitespace and newline ones.
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let trimmed = text.trim();
                if trimmed.len() == text.len() {
                    return Ok(receiver);
                }
                self.alloc_string(mem, trimmed)
            }
            NativeMethod::ApplicationState => Ok(0),
            NativeMethod::DateNow => {
                let object = self.singleton(mem, "NSDate")?;
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_secs_f64() - 978_307_200.0)
                    .unwrap_or(0.0);
                self.dates.insert(object, now);
                Ok(object)
            }
            NativeMethod::DateWithTimeIntervalSinceNow
            | NativeMethod::DateWithTimeIntervalSince1970 => self.singleton(mem, "NSDate"),
            NativeMethod::DateInterval | NativeMethod::TimeIntervalSinceDate => Ok(0),
            NativeMethod::RespondsToSelector => {
                let selector = args.first().copied().unwrap_or(0);
                if selector == 0 {
                    return Ok(0);
                }
                let name = self.selector_name(mem, selector)?;
                Ok(self.responds_to_selector(mem, receiver, &name)? as u64)
            }
            NativeMethod::InstancesRespondToSelector => {
                let selector = args.first().copied().unwrap_or(0);
                if selector == 0 {
                    return Ok(0);
                }
                let name = self.selector_name(mem, selector)?;
                let class_name = self
                    .class_name_for_address(receiver)
                    .or_else(|| self.object_class(receiver))
                    .unwrap_or("")
                    .trim_end_matches("(meta)")
                    .to_string();
                Ok(self.class_instances_respond_to_selector(&class_name, &name) as u64)
            }
            NativeMethod::IsKindOfClass => {
                let target = args.first().copied().unwrap_or(0);
                if target == 0 {
                    return Ok(0);
                }
                let isa = read_u64(mem, receiver).unwrap_or(0);
                Ok(self.class_is_subclass_of(isa, target) as u64)
            }
            NativeMethod::KeyedUnarchive => {
                if self.deep_foundation {
                    // Archive writes are no-ops here, so a fresh run has no
                    // saved archive to unarchive. Returning a dictionary for
                    // an archived NSData confuses callers that then send
                    // `-data` / `-addObject:`; nil matches the fresh state.
                    Ok(0)
                } else {
                    self.alloc_dictionary(mem)
                }
            }
            NativeMethod::KeyedArchive => self.alloc_data(mem, Vec::new()),
            NativeMethod::ObjectEnumerator => {
                let (class, objects) = self.enumerator_source(receiver);
                if matches!(class.as_str(), "NSDictionary" | "NSMutableDictionary") {
                    let values = self
                        .dictionaries
                        .get(&receiver)
                        .map(|entries| entries.iter().map(|(_, value)| *value).collect())
                        .unwrap_or_default();
                    self.alloc_enumerator(mem, values)
                } else {
                    self.alloc_enumerator(mem, objects)
                }
            }
            NativeMethod::KeyEnumerator => {
                let (_, objects) = self.enumerator_source(receiver);
                self.alloc_enumerator(mem, objects)
            }
            NativeMethod::NextObject => {
                let enumerator = self
                    .enumerators
                    .get_mut(&receiver)
                    .ok_or("nextObject on a non-enumerator")?;
                let object = enumerator.objects.get(enumerator.index).copied();
                enumerator.index += 1;
                Ok(object.unwrap_or(0))
            }
            NativeMethod::FastEnumerate => {
                let state = args.first().copied().unwrap_or(0);
                let buffer = args.get(1).copied().unwrap_or(0);
                let limit = args.get(2).copied().unwrap_or(0) as usize;
                if state == 0 || buffer == 0 || limit == 0 {
                    return Ok(0);
                }
                let objects = self.fast_enumeration_objects(receiver);
                let start = read_u64(mem, state)? as usize;
                if start >= objects.len() {
                    return Ok(0);
                }
                let end = (start + limit).min(objects.len());
                if self.fast_enum_mutations == 0 {
                    self.fast_enum_mutations = self.alloc(8, 8)?;
                }
                write_u64(mem, state, end as u64)?;
                write_u64(mem, state + 8, buffer)?;
                write_u64(mem, state + 16, self.fast_enum_mutations)?;
                for (index, object) in objects[start..end].iter().enumerate() {
                    write_u64(mem, buffer + (index as u64) * 8, *object)?;
                }
                Ok((end - start) as u64)
            }
            NativeMethod::DataWithContents => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let read = std::fs::read(&path);
                if !class_method && receiver != 0 {
                    match read {
                        Ok(bytes) => {
                            self.datas.insert(receiver, bytes);
                            self.data_pointers.remove(&receiver);
                            Ok(receiver)
                        }
                        Err(_) => {
                            log!("NSData initWithContentsOfFile: {path} -> nil");
                            Ok(0)
                        }
                    }
                } else {
                    let bytes = read.unwrap_or_default();
                    if bytes.is_empty() {
                        log!("NSData dataWithContentsOfFile: {path} -> empty");
                    }
                    self.alloc_data(mem, bytes)
                }
            }
            NativeMethod::DataWithUrl => {
                let url = args.first().copied().unwrap_or(0);
                let text = self.urls.get(&url).cloned().unwrap_or_default();
                let bytes = if text.starts_with("http://") || text.starts_with("https://") {
                    let timeout = std::time::Duration::from_millis(15_000);
                    let agent = ureq::AgentBuilder::new()
                        .timeout_connect(timeout)
                        .timeout_read(timeout)
                        .timeout_write(timeout)
                        .redirects(5)
                        .build();
                    match agent.get(&text).call() {
                        Ok(response) | Err(ureq::Error::Status(_, response)) => {
                            let mut body = Vec::new();
                            let reader = response.into_reader();
                            let mut reader = std::io::Read::take(reader, 4 * 1024 * 1024);
                            let _ = std::io::Read::read_to_end(&mut reader, &mut body);
                            body
                        }
                        Err(error) => {
                            log!("[net] NSData dataWithContentsOfURL failed url={text} error={error}");
                            Vec::new()
                        }
                    }
                } else {
                    self.data_bytes_for_url(url).unwrap_or_default()
                };
                log!(
                    "[net] NSData dataWithContentsOfURL url={text} bytes={}",
                    bytes.len()
                );
                if let Some(error) = args.get(2).copied().filter(|value| *value != 0) {
                    write_u64(mem, error, 0)?;
                }
                self.alloc_data(mem, bytes)
            }
            NativeMethod::DataEmpty => {
                let object = self.alloc_for_class(mem, class_address)?;
                self.datas.insert(object, Vec::new());
                Ok(object)
            }
            NativeMethod::DataWithLength => {
                let length = args.first().copied().unwrap_or(0).min(0x1000000) as usize;
                let class = if self.class_by_address.contains_key(&receiver) {
                    receiver
                } else {
                    class_address
                };
                let object = self.alloc_for_class(mem, class)?;
                self.datas.insert(object, vec![0u8; length]);
                Ok(object)
            }
            NativeMethod::DataSetLength => {
                let new_len = args.first().copied().unwrap_or(0).min(0x1000000) as usize;
                let mut bytes = self.data_bytes_current(mem, receiver);
                bytes.resize(new_len, 0);
                self.datas.insert(receiver, bytes);
                self.data_pointers.remove(&receiver);
                Ok(0)
            }
            NativeMethod::DataWithBytesLength => {
                let pointer = args.first().copied().unwrap_or(0);
                let length = args.get(1).copied().unwrap_or(0).min(0x1000000) as usize;
                let bytes = if pointer == 0 || length == 0 {
                    Vec::new()
                } else {
                    mem.read_bytes(pointer, length).unwrap_or_default()
                };
                if class_method {
                    let object = self.alloc_for_class(mem, receiver)?;
                    self.datas.insert(object, bytes);
                    Ok(object)
                } else {
                    self.datas.insert(receiver, bytes);
                    Ok(receiver)
                }
            }
            NativeMethod::DataMutableBytes => {
                if let Some(&pointer) = self.data_pointers.get(&receiver) {
                    return Ok(pointer);
                }
                let bytes = self.datas.get(&receiver).cloned().unwrap_or_default();
                let pointer = self.alloc(bytes.len().max(1) as u64, 8)?;
                if !bytes.is_empty() {
                    mem.write_bytes(pointer, &bytes)
                        .ok_or("Could not write NSMutableData bytes")?;
                }
                self.data_pointers.insert(receiver, pointer);
                Ok(pointer)
            }
            NativeMethod::DataWriteToFile => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let Some(target) = self.handle_path(&path, true) else {
                    log!("NSData writeToFile: unavailable {path}");
                    return Ok(0);
                };
                let bytes = self.data_bytes_current(mem, receiver);
                match std::fs::write(&target, &bytes) {
                    Ok(()) => {
                        log!("NSData writeToFile: {path} ({} bytes) -> YES", bytes.len());
                        Ok(1)
                    }
                    Err(e) => {
                        log!("NSData writeToFile: {path} failed ({e})");
                        Ok(0)
                    }
                }
            }
            NativeMethod::FileRemoveItem => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let Some(target) = self.handle_path(&path, true) else {
                    return Ok(0);
                };
                let ok = if target.is_dir() {
                    std::fs::remove_dir_all(&target).is_ok()
                } else {
                    std::fs::remove_file(&target).is_ok()
                };
                Ok(ok as u64)
            }
            NativeMethod::DataAppendBytes => {
                let pointer = args.first().copied().unwrap_or(0);
                let length = args.get(1).copied().unwrap_or(0).min(0x1000000) as usize;
                let bytes = if pointer == 0 || length == 0 {
                    Vec::new()
                } else {
                    mem.read_bytes(pointer, length).unwrap_or_default()
                };
                self.data_pointers.remove(&receiver);
                self.datas
                    .entry(receiver)
                    .or_default()
                    .extend_from_slice(&bytes);
                Ok(0)
            }
            NativeMethod::DataAppendData => {
                let other = args.first().copied().unwrap_or(0);
                let bytes = self.datas.get(&other).cloned().unwrap_or_default();
                self.datas
                    .entry(receiver)
                    .or_default()
                    .extend_from_slice(&bytes);
                Ok(0)
            }
            NativeMethod::DataLength => Ok(self
                .datas
                .get(&receiver)
                .map_or(0, |bytes| bytes.len() as u64)),
            NativeMethod::DataBytes => {
                let bytes = self.datas.get(&receiver).cloned().unwrap_or_default();
                if let Some(pointer) = self.data_pointers.get(&receiver) {
                    return Ok(*pointer);
                }
                let pointer = self.alloc(bytes.len().max(1) as u64, 8)?;
                if !bytes.is_empty() {
                    mem.write_bytes(pointer, &bytes)
                        .ok_or("Could not copy NSData bytes")?;
                }
                self.data_pointers.insert(receiver, pointer);
                Ok(pointer)
            }
            NativeMethod::DataGetAllBytes => {
                let destination = args.first().copied().unwrap_or(0);
                if destination != 0 {
                    let bytes = self.data_bytes_current(mem, receiver);
                    if !bytes.is_empty() {
                        mem.write_bytes(destination, &bytes)
                            .ok_or("Could not copy NSData getBytes:")?;
                    }
                }
                Ok(0)
            }
            NativeMethod::DataGetBytes => {
                let destination = args.first().copied().unwrap_or(0);
                let length = args.get(1).copied().unwrap_or(0) as usize;
                if destination != 0 && length != 0 {
                    let bytes = self.data_bytes_current(mem, receiver);
                    let count = length.min(bytes.len());
                    if count != 0 {
                        mem.write_bytes(destination, &bytes[..count])
                            .ok_or("Could not copy NSData getBytes:length:")?;
                    }
                }
                Ok(0)
            }
            NativeMethod::DataGetBytesRange => {
                let destination = args.first().copied().unwrap_or(0);
                let location = args.get(1).copied().unwrap_or(0) as usize;
                let length = args.get(2).copied().unwrap_or(0) as usize;
                if destination != 0 && length != 0 {
                    let bytes = self.data_bytes_current(mem, receiver);
                    if location < bytes.len() {
                        let end = location.saturating_add(length).min(bytes.len());
                        mem.write_bytes(destination, &bytes[location..end])
                            .ok_or("Could not copy NSData getBytes:range:")?;
                    }
                }
                Ok(0)
            }
            NativeMethod::StringDataUsingEncoding => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                self.alloc_data(mem, text.into_bytes())
            }
            NativeMethod::Hash => {
                let value = if let Some(text) = self.read_string_object(mem, receiver)? {
                    let mut hash = 0xcbf2_9ce4_8422_2325u64;
                    for byte in text.bytes() {
                        hash ^= byte as u64;
                        hash = hash.wrapping_mul(0x100_0000_01b3);
                    }
                    hash
                } else if let Some(number) = self.numbers.get(&receiver) {
                    *number
                } else {
                    receiver >> 4
                };
                Ok(value)
            }
            NativeMethod::StringSubstringToIndex => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let index = args.first().copied().unwrap_or(0) as usize;
                let result = utf16_slice(&text, 0, index);
                self.alloc_string(mem, &result)
            }
            NativeMethod::StringCharacterAtIndex => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let index = args.first().copied().unwrap_or(0) as usize;
                let unit = text.encode_utf16().nth(index).unwrap_or(0);
                Ok(u64::from(unit))
            }
            NativeMethod::StringSubstringFromIndex => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let index = args.first().copied().unwrap_or(0) as usize;
                let result = utf16_slice(&text, index, usize::MAX);
                self.alloc_string(mem, &result)
            }
            NativeMethod::StringSubstringWithRange => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let loc = args.first().copied().unwrap_or(0) as usize;
                let len = args.get(1).copied().unwrap_or(0) as usize;
                let result = utf16_slice(&text, loc, len);
                self.alloc_string(mem, &result)
            }
            NativeMethod::StringWithCharactersLength => {
                let ptr = args.first().copied().unwrap_or(0);
                let len = (args.get(1).copied().unwrap_or(0) as usize).min(65536);
                let text = if ptr != 0 && len > 0 {
                    let bytes = mem.read_bytes(ptr, len * 2).unwrap_or_default();
                    let units: Vec<u16> = bytes
                        .chunks_exact(2)
                        .map(|c| u16::from_le_bytes([c[0], c[1]]))
                        .collect();
                    String::from_utf16_lossy(&units)
                } else {
                    String::new()
                };
                self.alloc_string(mem, &text)
            }
            // Return YES so localized/Chinese-patched builds based on Western
            // binaries (e.g. MHP2G's `checkEm:` ASCII filter) still accept CJK
            // input when their own UTF-16 storage and CoreText renderer support it.
            NativeMethod::StringCanBeConverted => Ok(1),
            NativeMethod::StringIntValue => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let text = text.trim_start();
                let mut end = 0usize;
                for (index, ch) in text.char_indices() {
                    if (index == 0 && (ch == '+' || ch == '-')) || ch.is_ascii_digit() {
                        end = index + ch.len_utf8();
                    } else {
                        break;
                    }
                }
                let value = text[..end].parse::<i64>().unwrap_or(0);
                Ok(value as u64)
            }
            NativeMethod::ContainsObject => {
                let target = args.first().copied().unwrap_or(0);
                let found = self
                    .arrays
                    .get(&receiver)
                    .map(|objects| objects.contains(&target))
                    .unwrap_or(false);
                Ok(found as u64)
            }
            NativeMethod::CreateFile | NativeMethod::HandleOpen { .. } => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let (read, write, create) = match method {
                    NativeMethod::HandleOpen { read, write } => (read, write, false),
                    _ => (false, true, true),
                };
                let Some(target) = self.handle_path(&path, write) else {
                    log!("File unavailable: {path} write={write}");
                    return Ok(0);
                };
                #[cfg(unix)]
                use std::os::unix::fs::OpenOptionsExt;
                let mut options = std::fs::OpenOptions::new();
                options
                    .read(read)
                    .write(write)
                    .create(create)
                    .truncate(create);
                #[cfg(unix)]
                options.custom_flags(libc::O_NOFOLLOW);
                let Ok(mut file) = options.open(target) else {
                    return Ok(0);
                };
                if create {
                    use std::io::Write;
                    let data = args.get(1).copied().unwrap_or(0);
                    return Ok((data == 0
                        || file.write_all(&self.data_bytes_current(mem, data)).is_ok())
                        as u64);
                }
                let handle = self.alloc_for_class(mem, receiver)?;
                self.handles.insert(handle, file);
                Ok(handle)
            }
            NativeMethod::HandleClose => {
                self.handles.remove(&receiver);
                Ok(0)
            }
            NativeMethod::HandleRead
            | NativeMethod::HandleWrite
            | NativeMethod::HandleSeek
            | NativeMethod::HandleEnd
            | NativeMethod::HandleOffset
            | NativeMethod::HandleTruncate
            | NativeMethod::HandleSync => {
                use std::io::{Read, Seek, SeekFrom, Write};
                let arg = args.first().copied().unwrap_or(0);
                let data = matches!(method, NativeMethod::HandleWrite)
                    .then(|| self.data_bytes_current(mem, arg));
                let file = self
                    .handles
                    .get_mut(&receiver)
                    .ok_or("Closed NSFileHandle")?;
                let fail = |e: std::io::Error| format!("NSFileHandle {method:?}: {e}");
                match method {
                    NativeMethod::HandleRead => {
                        let mut bytes = Vec::new();
                        file.take(arg.min(64 * 1024 * 1024))
                            .read_to_end(&mut bytes)
                            .map_err(fail)?;
                        return self.alloc_data(mem, bytes);
                    }
                    NativeMethod::HandleWrite => file
                        .write_all(data.as_deref().unwrap_or_default())
                        .map_err(fail)?,
                    NativeMethod::HandleSeek => {
                        file.seek(SeekFrom::Start(arg)).map_err(fail)?;
                    }
                    NativeMethod::HandleTruncate => {
                        file.set_len(arg).map_err(fail)?;
                        file.seek(SeekFrom::Start(arg)).map_err(fail)?;
                    }
                    NativeMethod::HandleEnd => return file.seek(SeekFrom::End(0)).map_err(fail),
                    NativeMethod::HandleOffset => return file.stream_position().map_err(fail),
                    NativeMethod::HandleSync => file.sync_all().map_err(fail)?,
                    _ => unreachable!(),
                }
                Ok(0)
            }
            NativeMethod::Null => self.singleton(mem, "NSNull"),
            NativeMethod::Zero => Ok(0),
            NativeMethod::StringHasPrefix => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let prefix = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                Ok(text.starts_with(&prefix) as u64)
            }
            NativeMethod::StringComponents => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let separator = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let array = self.alloc_array(mem)?;
                let parts: Vec<String> = if separator.is_empty() {
                    vec![text]
                } else {
                    text.split(&separator).map(str::to_string).collect()
                };
                let mut objects = Vec::with_capacity(parts.len());
                for part in parts {
                    objects.push(self.alloc_string(mem, &part)?);
                }
                self.arrays.entry(array).or_default().extend(objects);
                Ok(array)
            }
            NativeMethod::StringCompare => {
                let left = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let right = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                Ok(match left.cmp(&right) {
                    std::cmp::Ordering::Less => (-1i64) as u64,
                    std::cmp::Ordering::Equal => 0,
                    std::cmp::Ordering::Greater => 1,
                })
            }
            NativeMethod::StringReplace => {
                let text = self.read_string_object(mem, receiver)?.unwrap_or_default();
                let target = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let replacement = self
                    .read_string_object(mem, args.get(1).copied().unwrap_or(0))?
                    .unwrap_or_default();
                let result = if target.is_empty() {
                    text
                } else {
                    text.replace(&target, &replacement)
                };
                self.alloc_string(mem, &result)
            }
            NativeMethod::UrlCheckResourceIsReachable => {
                let text = self.urls.get(&receiver).cloned().unwrap_or_default();
                let path = text.strip_prefix("file://localhost").unwrap_or(&text);
                let path = path.strip_prefix("file://").unwrap_or(path);
                let path = path.split('?').next().unwrap_or(path);
                let path = path.replace("%20", " ");
                let reachable = path.starts_with('/') && std::path::Path::new(&path).exists();
                if !reachable {
                    let error_out = args.first().copied().unwrap_or(0);
                    if error_out != 0 {
                        let _ = mem.write_u64(error_out, 0);
                    }
                }
                Ok(if reachable { 1 } else { 0 })
            }
            NativeMethod::UrlHost => {
                let text = self.urls.get(&receiver).cloned().unwrap_or_default();
                let host = text
                    .split_once("://")
                    .and_then(|(_, rest)| rest.split('/').next())
                    .unwrap_or("")
                    .to_string();
                self.alloc_string(mem, &host)
            }
            NativeMethod::ViewSetHidden => {
                let hidden = args.first().copied().unwrap_or(0) & 1 != 0;
                self.view_hidden.insert(receiver, hidden);
                Ok(0)
            }
            NativeMethod::ViewIsHidden => Ok(u64::from(
                self.view_hidden.get(&receiver).copied().unwrap_or(false),
            )),
            NativeMethod::View => {
                if let Some(view) = self.views.get(&receiver) {
                    return Ok(*view);
                }
                let class = self
                    .class_address("UIView")
                    .ok_or("UIView is not registered")?;
                let view = self.alloc_for_class(mem, class)?;
                self.views.insert(receiver, view);
                Ok(view)
            }
            NativeMethod::SetView => {
                if let Some(value) = args.first().copied() {
                    self.views.insert(receiver, value);
                }
                Ok(0)
            }
            NativeMethod::LoadNib => self.alloc_array(mem),
            NativeMethod::PostNotification => Ok(0),
            NativeMethod::SetInteger => {
                let value = args.first().copied().unwrap_or(0);
                let key = args.get(1).copied().unwrap_or(0);
                let number = self.alloc_number(mem, value)?;
                self.dict_set(mem, receiver, key, number);
                Ok(0)
            }
            NativeMethod::SetRootViewController => {
                if let Some(controller) = args.first().copied() {
                    self.views.insert(receiver, controller);
                }
                Ok(0)
            }
            NativeMethod::CurrentLocale => self.singleton(mem, "NSLocale"),
            NativeMethod::LocaleIdentifier | NativeMethod::LocaleObjectForKey => {
                let lang = &self.languages[0];
                let key = if matches!(method, NativeMethod::LocaleIdentifier) {
                    "identifier".to_owned()
                } else {
                    self.read_string_object(mem, args.first().copied().unwrap_or(0))?
                        .unwrap_or_default()
                        .to_lowercase()
                };
                let value =
                    if key.contains("language") {
                        lang.split(['-', '_'])
                            .next()
                            .unwrap_or_default()
                            .to_string()
                    } else if key.contains("country") {
                        let Some(region) = self.region.as_deref().or_else(|| {
                            lang.split(['-', '_']).skip(1).find(|part| part.len() == 2)
                        }) else {
                            return Ok(0);
                        };
                        region.to_uppercase()
                    } else if key.contains("identifier") || key == "locale" {
                        lang.replace('-', "_")
                    } else {
                        return Ok(0);
                    };
                self.alloc_string(mem, &value)
            }
            NativeMethod::LocalePreferredLanguages
            | NativeMethod::BundleLocalizations
            | NativeMethod::BundlePreferredLocalizations
            | NativeMethod::BundleMatchLanguages => {
                let strings = |array: u64| -> Result<Vec<String>, String> {
                    let mut values = Vec::new();
                    for &obj in self.arrays.get(&array).into_iter().flatten() {
                        if let Some(value) = self.read_string_object(mem, obj)? {
                            values.push(value);
                        }
                    }
                    Ok(values)
                };
                let values = match method {
                    NativeMethod::LocalePreferredLanguages => self.languages.clone(),
                    NativeMethod::BundleMatchLanguages => {
                        let available = strings(args.first().copied().unwrap_or(0))?;
                        let preferences = strings(args.get(1).copied().unwrap_or(0))?;
                        matching_localizations(
                            &available,
                            if preferences.is_empty() {
                                &self.languages
                            } else {
                                &preferences
                            },
                        )
                    }
                    _ => {
                        let dir = self
                            .bundle_paths
                            .get(&receiver)
                            .cloned()
                            .unwrap_or_else(|| self.bundle_path());
                        let mut available: Vec<_> = std::fs::read_dir(dir)
                            .into_iter()
                            .flatten()
                            .flatten()
                            .filter_map(|entry| {
                                entry
                                    .file_name()
                                    .to_str()?
                                    .strip_suffix(".lproj")
                                    .map(str::to_owned)
                            })
                            .collect();
                        available.sort();
                        if matches!(method, NativeMethod::BundleLocalizations) {
                            available
                        } else {
                            matching_localizations(&available, &self.languages)
                        }
                    }
                };
                let objects = values
                    .iter()
                    .map(|value| self.alloc_string(mem, value))
                    .collect::<Result<Vec<_>, _>>()?;
                self.alloc_array_from(mem, objects)
            }
            NativeMethod::DateFormatterStringFromDate => {
                let date = args.first().copied().unwrap_or(0);
                let timestamp = self.dates.get(&date).copied().unwrap_or(0.0);
                self.alloc_string(mem, &format!("{timestamp:.3}"))
            }
            NativeMethod::JsonIsValidObject => Ok(1),
            NativeMethod::JsonDataWithObject => {
                let data = self.alloc_data(mem, Vec::new())?;
                Ok(data)
            }
            NativeMethod::DataWithData => {
                if class_method {
                    Ok(args.first().copied().unwrap_or(0))
                } else {
                    Ok(receiver)
                }
            }
            NativeMethod::MainThread | NativeMethod::ThreadCurrent => {
                self.singleton(mem, "NSThread")
            }
            NativeMethod::ThreadDictionary => {
                if let Some(dictionary) = self.thread_dictionaries.get(&receiver).copied() {
                    return Ok(dictionary);
                }
                let dictionary = self.alloc_dictionary(mem)?;
                self.thread_dictionaries.insert(receiver, dictionary);
                Ok(dictionary)
            }
            NativeMethod::InitWithDictionary => self.alloc_dictionary(mem),
            NativeMethod::KeyWindow => Ok(self.windows.last().copied().unwrap_or(0)),
            NativeMethod::Windows => {
                let array = self.alloc_array(mem)?;
                let windows = self.windows.clone();
                self.arrays.entry(array).or_default().extend(windows);
                Ok(array)
            }
            NativeMethod::ApplicationDelegate => Ok(self.application_delegate.unwrap_or(0)),
            NativeMethod::XmlInit => {
                let source = args.first().copied().unwrap_or(0);
                let text = if let Some(url) = self.urls.get(&source).cloned() {
                    let bytes = std::fs::read(&url).unwrap_or_default();
                    String::from_utf8_lossy(&bytes).into_owned()
                } else if let Some(path) = self.read_string_object(mem, source)? {
                    let bytes = std::fs::read(&path).unwrap_or_default();
                    String::from_utf8_lossy(&bytes).into_owned()
                } else {
                    String::new()
                };
                match XmlDocument::parse(&text) {
                    Ok(document) => {
                        log!("CXMLDocument parsed {} nodes", document.nodes.len());
                        self.xml_documents.insert(receiver, document);
                        self.xml_objects
                            .insert(receiver, XmlObject::Document(receiver));
                        Ok(receiver)
                    }
                    Err(error) => {
                        log!("CXMLDocument parse failed: {error}");
                        if let Some(error_ptr) = args.get(2).copied().filter(|value| *value != 0) {
                            write_u64(mem, error_ptr, 0)?;
                        }
                        Ok(0)
                    }
                }
            }
            NativeMethod::XmlRoot => {
                let doc_id = match self.xml_objects.get(&receiver) {
                    Some(XmlObject::Document(doc)) => *doc,
                    _ => return Ok(0),
                };
                let Some(document) = self.xml_documents.get(&doc_id) else {
                    return Ok(0);
                };
                self.xml_trace(|| {
                    format!(
                        "rootElement -> <{}> ({} nodes)",
                        document
                            .node(document.root)
                            .map(|node| node.name.as_str())
                            .unwrap_or("?"),
                        document.nodes.len()
                    )
                });
                self.alloc_xml_node(mem, doc_id, document.root, "CXMLElement")
            }
            NativeMethod::XmlAttributes => {
                let Some(&XmlObject::Node { doc, index }) = self.xml_objects.get(&receiver) else {
                    return Ok(0);
                };
                let Some(document) = self.xml_documents.get(&doc) else {
                    return Ok(0);
                };
                let Some(node) = document.node(index) else {
                    return Ok(0);
                };
                let attributes = node.attributes.clone();
                let mut objects = Vec::with_capacity(attributes.len());
                for (name, value) in attributes {
                    objects.push(self.alloc_xml_object(
                        mem,
                        "CXMLNode",
                        XmlObject::Attribute { name, value },
                    )?);
                }
                self.alloc_array_from(mem, objects)
            }
            NativeMethod::XmlChildCount => {
                let Some(&XmlObject::Node { doc, index }) = self.xml_objects.get(&receiver) else {
                    return Ok(0);
                };
                let count = self
                    .xml_documents
                    .get(&doc)
                    .and_then(|document| document.node(index))
                    .map_or(0, |node| node.children.len() as u64);
                self.xml_trace(|| {
                    format!(
                        "childCount on <{}> -> {count}",
                        self.xml_documents
                            .get(&doc)
                            .and_then(|document| document.node(index))
                            .map(|node| node.name.as_str())
                            .unwrap_or("?")
                    )
                });
                Ok(count)
            }
            NativeMethod::XmlChildAt => {
                let Some(&XmlObject::Node { doc, index }) = self.xml_objects.get(&receiver) else {
                    return Ok(0);
                };
                let child_index = args.first().copied().unwrap_or(0) as usize;
                let Some(document) = self.xml_documents.get(&doc) else {
                    return Ok(0);
                };
                let Some(child) = document
                    .node(index)
                    .and_then(|node| node.children.get(child_index).copied())
                else {
                    self.xml_trace(|| {
                        format!(
                            "childAtIndex:{child_index} on <{}> -> OUT OF RANGE",
                            document
                                .node(index)
                                .map(|node| node.name.as_str())
                                .unwrap_or("?")
                        )
                    });
                    return Ok(0);
                };
                self.xml_trace(|| {
                    format!(
                        "childAtIndex:{child_index} on <{}> -> <{}>",
                        document
                            .node(index)
                            .map(|node| node.name.as_str())
                            .unwrap_or("?"),
                        document
                            .node(child)
                            .map(|node| node.name.as_str())
                            .unwrap_or("?")
                    )
                });
                self.alloc_xml_node(mem, doc, child, "CXMLElement")
            }
            NativeMethod::XmlChildren | NativeMethod::XmlElementsForName => {
                let Some(&XmlObject::Node { doc, index }) = self.xml_objects.get(&receiver) else {
                    return Ok(0);
                };
                let wanted = if method == NativeMethod::XmlElementsForName {
                    Some(
                        self.read_string_object(mem, args.first().copied().unwrap_or(0))?
                            .unwrap_or_default(),
                    )
                } else {
                    None
                };
                let Some(document) = self.xml_documents.get(&doc) else {
                    return Ok(0);
                };
                let node = document.node(index);
                let mut children = node.map(|n| n.children.clone()).unwrap_or_default();
                if let Some(ref name) = wanted {
                    children.retain(|&i| document.node(i).is_some_and(|n| n.name == *name));
                }
                self.xml_trace(|| {
                    let name = node.map(|n| n.name.as_str()).unwrap_or("?");
                    match wanted {
                        Some(filter) => format!(
                            "elementsForName: on <{name}> wanted={filter:?} matches={}",
                            children.len()
                        ),
                        None => format!("children on <{name}> -> {}", children.len()),
                    }
                });
                let mut objects = Vec::with_capacity(children.len());
                for child in children {
                    objects.push(self.alloc_xml_node(mem, doc, child, "CXMLElement")?);
                }
                self.alloc_array_from(mem, objects)
            }
            NativeMethod::XmlAttributeForName => {
                let Some(&XmlObject::Node { doc, index }) = self.xml_objects.get(&receiver) else {
                    return Ok(0);
                };
                let wanted = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let Some(document) = self.xml_documents.get(&doc) else {
                    return Ok(0);
                };
                let node_name = document
                    .node(index)
                    .map(|node| node.name.as_str())
                    .unwrap_or_default();
                let Some(value) = document.node(index).and_then(|node| {
                    node.attributes
                        .iter()
                        .find(|(name, _)| *name == wanted)
                        .map(|(_, value)| value.clone())
                }) else {
                    self.xml_trace(|| format!(
                        "attributeForName: on <{node_name}> wanted={wanted:?} NOT FOUND (attributes: {:?})",
                        document
                            .node(index)
                            .map(|node| node
                                .attributes
                                .iter()
                                .map(|(name, _)| name.as_str())
                                .collect::<Vec<_>>())
                            .unwrap_or_default()
                    ));
                    return Ok(0);
                };
                self.xml_trace(|| {
                    format!("attributeForName: on <{node_name}> wanted={wanted:?} -> {value:?}")
                });
                self.alloc_xml_object(
                    mem,
                    "CXMLNode",
                    XmlObject::Attribute {
                        name: wanted,
                        value,
                    },
                )
            }
            NativeMethod::XmlName => Ok(match self.xml_objects.get(&receiver).cloned() {
                Some(XmlObject::Attribute { name, .. }) => self.alloc_string(mem, &name)?,
                Some(XmlObject::Node { doc, index }) => {
                    let name = self
                        .xml_documents
                        .get(&doc)
                        .and_then(|document| document.node(index))
                        .map(|node| node.name.clone())
                        .unwrap_or_default();
                    self.alloc_string(mem, &name)?
                }
                Some(XmlObject::Document(_)) => self.alloc_string(mem, "CXMLDocument")?,
                None => 0,
            }),
            NativeMethod::XmlKind => Ok(match self.xml_objects.get(&receiver) {
                Some(XmlObject::Attribute { .. }) => 2,
                Some(XmlObject::Node { .. }) => 1,
                _ => 0,
            }),
            NativeMethod::XmlStringValue => {
                let text = match self.xml_objects.get(&receiver).cloned() {
                    Some(XmlObject::Attribute { value, .. }) => value,
                    Some(XmlObject::Node { doc, index }) => self
                        .xml_documents
                        .get(&doc)
                        .and_then(|document| document.node(index))
                        .map(|node| node.text.clone())
                        .unwrap_or_default(),
                    _ => {
                        self.xml_trace(|| "stringValue on a non-node -> nil".into());
                        return Ok(0);
                    }
                };
                self.xml_trace(|| format!("stringValue -> {text:?}"));
                self.alloc_string(mem, &text)
            }
            NativeMethod::FontName => {
                let name = self
                    .fonts
                    .get(&receiver)
                    .map(|font| font.name.clone())
                    .unwrap_or_default();
                self.alloc_string(mem, &name)
            }
            NativeMethod::FontPointSize => Ok(self
                .fonts
                .get(&receiver)
                .map_or(0, |font| font.size.to_bits() as u64)),
            NativeMethod::ScannerWithString
            | NativeMethod::ScannerScanUpToString
            | NativeMethod::ScannerScanString
            | NativeMethod::ScannerScanUpToCharacters
            | NativeMethod::ScannerScanCharacters
            | NativeMethod::ScannerScanFloat
            | NativeMethod::ScannerScanDouble
            | NativeMethod::ScannerScanInt
            | NativeMethod::ScannerScanInteger
            | NativeMethod::ScannerScanHexInt
            | NativeMethod::ScannerIsAtEnd
            | NativeMethod::ScannerSetCharactersToBeSkipped
            | NativeMethod::ScannerCharactersToBeSkipped
            | NativeMethod::ScannerSetScanLocation
            | NativeMethod::ScannerScanLocation
            | NativeMethod::CharacterSetWhitespaceAndNewline
            | NativeMethod::CharacterSetWhitespace
            | NativeMethod::CharacterSetNewline
            | NativeMethod::CharacterSetLetter
            | NativeMethod::CharacterSetWithCharactersInString
            | NativeMethod::CharacterSetWithRange
            | NativeMethod::CharacterSetCharacterIsMember => {
                self.call_scanner_native(method, mem, receiver, args)
            }
            NativeMethod::ImageWithContents => {
                let path = self
                    .read_string_object(mem, args.first().copied().unwrap_or(0))?
                    .unwrap_or_default();
                let bytes = std::fs::read(&path).unwrap_or_default();
                let image = Image::from_bytes(&bytes)
                    .map_err(|e| format!("UIImage imageWithContentsOfFile: {path}: {e}"));
                let Ok(image) = image else {
                    log!("UIImage imageWithContentsOfFile: {path} failed");
                    return Ok(0);
                };
                let class = self
                    .class_address("UIImage")
                    .ok_or("UIImage is not registered")?;
                let object = self.alloc_for_class(mem, class)?;
                let (width, height) = image.dimensions();
                let has_alpha = image_bytes_have_alpha(&bytes, image.pixels());
                self.images.insert(
                    object,
                    ImageInfo {
                        width,
                        height,
                        pixels: image.pixels().to_vec(),
                        // Real iOS reports kCGImageAlphaNoneSkipLast (5) for
                        // opaque images (JPEGs and PNGs without alpha/tRNS),
                        // not PremultipliedLast (1).
                        alpha_info: if has_alpha { 1 } else { 5 },
                    },
                );
                log!("UIImage imageWithContentsOfFile: {path} -> {width}x{height}");
                Ok(object)
            }
            NativeMethod::ImageWithCgImage => {
                log!(
                    "UIImage imageWithCGImage: source={:#x}",
                    args.first().copied().unwrap_or(0)
                );
                Ok(receiver)
            }
            NativeMethod::ImageCgImage => {
                log!(
                    "UIImage CGImage receiver={receiver:#x} class={:?}",
                    self.object_class(receiver)
                );
                Ok(receiver)
            }
            NativeMethod::ImageSize => Ok(0),
            NativeMethod::InfoDictionary => self.alloc_dictionary(mem),
            NativeMethod::IsSubclass => {
                let target = args.first().copied().unwrap_or(0);
                if target == 0 {
                    return Ok(0);
                }
                Ok(self.class_is_subclass_of(receiver, target) as u64)
            }
            NativeMethod::StatusBarOrientation => Ok(self.status_bar_orientation as u64),
            NativeMethod::ShouldAutorotate => Ok(1),
            NativeMethod::SystemName => self.alloc_string(mem, "iOS"),
        }
    }

    fn alloc_xml_object(
        &mut self,
        mem: &mut Mem64,
        class_name: &str,
        object: XmlObject,
    ) -> Result<u64, String> {
        let class = self
            .class_address(class_name)
            .ok_or_else(|| format!("{class_name} is not registered"))?;
        let address = self.alloc_for_class(mem, class)?;
        self.xml_objects.insert(address, object);
        Ok(address)
    }

    fn alloc_xml_node(
        &mut self,
        mem: &mut Mem64,
        doc: u64,
        index: usize,
        class_name: &str,
    ) -> Result<u64, String> {
        self.alloc_xml_object(mem, class_name, XmlObject::Node { doc, index })
    }

    /// Diagnostic only: trace TouchXML queries when
    /// `POMEHLE_ARM64_XML_TRACE` is set. Nothing in the emulator reads it.
    fn xml_trace(&self, text: impl FnOnce() -> String) {
        if std::env::var_os("POMEHLE_ARM64_XML_TRACE").is_some() {
            log!("[xml] {}", text());
        }
    }

    pub fn array_objects(&self, object: u64) -> Option<&Vec<u64>> {
        self.arrays.get(&object)
    }

    /// Allocate an empty `NSMutableArray` for CoreFoundation's mutable array
    /// functions (UnityTLS builds its certificate chain this way).
    pub fn alloc_mutable_array(&mut self, mem: &mut Mem64) -> Result<u64, String> {
        let class = self
            .class_address("NSMutableArray")
            .or_else(|| self.class_address("NSArray"))
            .ok_or("NSMutableArray is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.arrays.entry(object).or_default();
        Ok(object)
    }

    pub fn array_append(&mut self, object: u64, value: u64) -> bool {
        if let Some(objects) = self.arrays.get_mut(&object) {
            objects.push(value);
            true
        } else {
            false
        }
    }

    pub fn array_count(&self, object: u64) -> usize {
        self.arrays.get(&object).map_or(0, Vec::len)
    }

    pub fn array_get(&self, object: u64, index: usize) -> Option<u64> {
        self.arrays
            .get(&object)
            .and_then(|objects| objects.get(index).copied())
    }

    /// Allocate an empty mutable NSData backing store for CFDataCreateMutable.
    pub fn alloc_mutable_data(&mut self, mem: &mut Mem64) -> Result<u64, String> {
        let class = self
            .class_address("NSMutableData")
            .or_else(|| self.class_address("NSData"))
            .ok_or("NSMutableData is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.datas.entry(object).or_default();
        Ok(object)
    }

    pub fn data_len(&self, object: u64) -> usize {
        self.datas.get(&object).map_or(0, Vec::len)
    }

    pub fn data_set_len(&mut self, mem: &mut Mem64, object: u64, length: usize) {
        if let Some(bytes) = self.datas.get_mut(&object) {
            bytes.resize(length, 0);
            if let Some(&pointer) = self.data_pointers.get(&object) {
                let copy = bytes.clone();
                let _ = mem.write_bytes(pointer, &copy);
            }
        }
    }

    pub fn data_byte_ptr(&mut self, mem: &mut Mem64, object: u64) -> Result<u64, String> {
        let bytes = self.datas.get(&object).cloned().unwrap_or_default();
        if let Some(pointer) = self.data_pointers.get(&object) {
            return Ok(*pointer);
        }
        let pointer = self.alloc(bytes.len().max(1) as u64, 8)?;
        if !bytes.is_empty() {
            mem.write_bytes(pointer, &bytes)
                .ok_or("Could not copy CFData bytes")?;
        }
        self.data_pointers.insert(object, pointer);
        Ok(pointer)
    }

    /// A file URL for a host path, for the callers that build one outside a
    /// message send.
    pub fn alloc_file_url(&mut self, mem: &mut Mem64, path: &str) -> Result<u64, String> {
        let class = self
            .class_address("NSURL")
            .ok_or("NSURL is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.urls.insert(object, path.to_string());
        Ok(object)
    }

    pub fn alloc_url(&mut self, mem: &mut Mem64, url: &str) -> Result<u64, String> {
        let class = self
            .class_address("NSURL")
            .ok_or("NSURL is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.urls.insert(object, url.to_string());
        Ok(object)
    }

    pub fn alloc_array_from(&mut self, mem: &mut Mem64, objects: Vec<u64>) -> Result<u64, String> {
        let class = self
            .class_address("NSArray")
            .ok_or("NSArray is not registered")?;
        let address = self.alloc_for_class(mem, class)?;
        self.arrays.insert(address, objects);
        Ok(address)
    }

    /// `-copy` for the property runtime (`objc_setProperty_*_copy`).
    ///
    /// This returns the receiver, exactly like the native `-copy` installed on
    /// `NSString`: the runtime never deallocates, so a copied property stays
    /// valid. Cloning on every property write was the multiplier that made the
    /// guest heap run out during launch — the root cause was the missing
    /// `_sysctlbyname`/`_sysctl`, which left the guest believing it had ~4 GiB
    /// and led it to `malloc` that much; the clones then had nothing left to
    /// allocate from. The deviation from Apple is that a mutable original
    /// stays observable through the property.
    pub fn copy_object(&mut self, _mem: &mut Mem64, object: u64) -> Result<u64, String> {
        Ok(object)
    }

    pub fn alloc_image_with(
        &mut self,
        mem: &mut Mem64,
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    ) -> Result<u64, String> {
        let class = self
            .class_address("UIImage")
            .ok_or("UIImage is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.images.insert(
            object,
            ImageInfo {
                width,
                height,
                pixels,
                alpha_info: 1,
            },
        );
        Ok(object)
    }

    pub fn register_image_with_alpha(
        &mut self,
        mem: &mut Mem64,
        width: u32,
        height: u32,
        pixels: Vec<u8>,
        alpha_info: u32,
    ) -> Result<u64, String> {
        let class = self
            .class_address("UIImage")
            .ok_or("UIImage is not registered")?;
        let object = self.alloc_for_class(mem, class)?;
        self.images.insert(
            object,
            ImageInfo {
                width,
                height,
                pixels,
                alpha_info,
            },
        );
        Ok(object)
    }

    pub fn is_class_address(&self, address: u64) -> bool {
        self.class_by_address.contains_key(&address)
    }

    pub fn image_info(&self, object: u64) -> Option<&ImageInfo> {
        self.images.get(&object)
    }

    pub fn class_count(&self) -> usize {
        self.classes.len()
    }

    pub fn number_float(&self, object: u64) -> Option<f64> {
        self.number_floats
            .get(&object)
            .copied()
            .or_else(|| self.numbers.get(&object).map(|value| *value as f64))
    }

    pub fn url_string(&self, address: u64) -> Option<String> {
        self.urls.get(&address).cloned()
    }

    pub fn layer_for_view(&self, view: u64) -> Option<u64> {
        self.layers.get(&view).copied()
    }

    pub fn set_layer_for_view(&mut self, view: u64, layer: u64) {
        self.layers.insert(view, layer);
    }

    pub fn is_view_hidden(&self, view: u64) -> bool {
        self.view_hidden.get(&view).copied().unwrap_or(false)
    }

    pub fn view_alpha(&self, view: u64) -> f64 {
        self.view_alpha.get(&view).copied().unwrap_or(1.0)
    }

    pub fn set_view_alpha(&mut self, view: u64, alpha: f64) {
        self.view_alpha.insert(view, alpha);
    }

    pub fn view_superview(&self, view: u64) -> Option<u64> {
        self.view_superviews.get(&view).copied()
    }

    pub fn object_class(&self, address: u64) -> Option<&str> {
        self.objects.get(&address).map(String::as_str)
    }

    /// Whether `class_name` is `parent_name` or inherits from it in the
    /// runtime's class table. Guest-defined UIKit subclasses (for example
    /// UnityView) must answer geometry selectors the same way UIView does.
    pub fn class_inherits(&self, class_name: &str, parent_name: &str) -> bool {
        let mut current = Some(class_name);
        while let Some(name) = current {
            if name == parent_name {
                return true;
            }
            current = self
                .classes
                .get(name)
                .and_then(|class| class.superclass)
                .and_then(|address| self.class_by_address.get(&address))
                .map(String::as_str);
        }
        false
    }

    /// Name of the class whose `class_t` lives at `address`, if any.
    pub fn class_name_at(&self, address: u64) -> Option<&str> {
        self.class_by_address.get(&address).map(String::as_str)
    }

    /// Missing selectors with occurrence counts, most frequent first.
    pub fn unrecognized_selectors(&self) -> Vec<(String, usize)> {
        let mut entries: Vec<_> = self
            .unrecognized
            .iter()
            .map(|(name, count)| (name.clone(), *count))
            .collect();
        entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        entries
    }

    pub fn eagl_presents(&self) -> usize {
        self.eagl_presents
    }

    pub fn eagl_drawable_size(&self) -> (u32, u32) {
        self.eagl_drawable_size
    }

    /// Set the drawable size the UIKit layer reports to the guest and that
    /// `EAGLView`-style renderbuffers keep. Called by the ARM64 session once it
    /// knows the app's supported orientation from Info.plist.
    pub fn set_drawable_size(&mut self, size: (u32, u32)) {
        self.eagl_drawable_size = size;
    }

    /// `UIInterfaceOrientation`: 1 portrait, 3 landscape-left, 4
    /// landscape-right (the values iOS 3.2+ uses for this selector).
    pub fn set_status_bar_orientation(&mut self, orientation: i64) {
        self.status_bar_orientation = orientation;
    }
}

fn parse_method_list(mem: &Mem64, address: u64) -> Result<Vec<Method64>, String> {
    let entsize = read_u32(mem, address)?;
    let count = read_u32(mem, address + 4)? as u64;
    // Bit 31 marks a relative method list (12-byte entries holding signed
    // offsets relative to each field); otherwise the low bits are the entry
    // size and entries are fixed 24-byte pointer triples.
    let relative = entsize & 0x8000_0000 != 0;
    let entry_size = (entsize & 0x7fff_fffc) as u64;
    if relative {
        if entry_size != 12 {
            return Err(format!(
                "Unsupported 64-bit relative method_list_t entry size {entry_size} (expected 12)"
            ));
        }
    } else if entry_size != 24 {
        return Err(format!(
            "Unsupported 64-bit method_list_t entry size {entry_size} (expected 24)"
        ));
    }
    if count > 10_000 {
        return Err(format!("Implausible method count {count}"));
    }
    let mut methods = Vec::with_capacity(count as usize);
    for i in 0..count {
        let entry = address + 8 + i * entry_size;
        if relative {
            let name_field = entry;
            let name_rel = read_u32(mem, name_field)? as i32 as i64 as u64;
            let name_ref = name_field.wrapping_add(name_rel);
            let name = read_cstr(mem, read_u64(mem, name_ref)?)?;
            let types_field = entry + 4;
            let types_rel = read_u32(mem, types_field)? as i32 as i64 as u64;
            let types = read_cstr(mem, types_field.wrapping_add(types_rel))?;
            let imp_field = entry + 8;
            let imp_rel = read_u32(mem, imp_field)? as i32 as i64 as u64;
            let imp = imp_field.wrapping_add(imp_rel);
            methods.push(Method64 { name, types, imp });
        } else {
            let name = read_cstr(mem, read_u64(mem, entry)?)?;
            let types = read_cstr(mem, read_u64(mem, entry + 8)?)?;
            let imp = read_u64(mem, entry + 16)?;
            methods.push(Method64 { name, types, imp });
        }
    }
    Ok(methods)
}

pub fn read_u64(mem: &Mem64, address: u64) -> Result<u64, String> {
    mem.read_u64(address)
        .ok_or_else(|| format!("ObjC read at {address:#x} is unmapped"))
}

pub fn read_u32(mem: &Mem64, address: u64) -> Result<u32, String> {
    mem.read_u32(address)
        .ok_or_else(|| format!("ObjC read at {address:#x} is unmapped"))
}

pub fn write_u32(mem: &mut Mem64, address: u64, value: u32) -> Result<(), String> {
    mem.write_bytes(address, &value.to_le_bytes())
        .ok_or_else(|| format!("could not write u32 to {address:#x}"))
}

pub fn write_u64(mem: &mut Mem64, address: u64, value: u64) -> Result<(), String> {
    mem.write_bytes(address, &value.to_le_bytes())
        .ok_or_else(|| format!("ObjC write at {address:#x} is unmapped"))
}

pub fn read_cstr(mem: &Mem64, address: u64) -> Result<String, String> {
    if address == 0 {
        return Err("ObjC string pointer is null".into());
    }
    let mut bytes = Vec::new();
    for i in 0..4096u64 {
        let byte = mem
            .read_u8(address + i)
            .ok_or_else(|| format!("ObjC string at {address:#x} is unmapped"))?;
        if byte == 0 {
            return String::from_utf8(bytes).map_err(|e| {
                format!(
                    "ObjC string at {address:#x} is not UTF-8 (len={}, bad_prefix={:?})",
                    e.as_bytes().len(),
                    &e.as_bytes()[..e.as_bytes().len().min(32)]
                )
            });
        }
        bytes.push(byte);
    }
    Err("ObjC string is not NUL-terminated within 4096 bytes".into())
}

#[cfg(unix)]
fn unix_access(path: &std::path::Path, mode: libc::c_int) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { libc::access(c_path.as_ptr(), mode) == 0 }
}

fn path_is_readable(path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    #[cfg(unix)]
    {
        unix_access(std::path::Path::new(path), libc::R_OK)
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(path).is_ok()
    }
}

fn path_is_writable(path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    #[cfg(unix)]
    {
        unix_access(std::path::Path::new(path), libc::W_OK)
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(path).is_ok_and(|m| !m.permissions().readonly())
    }
}

fn path_is_deletable(path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let p = std::path::Path::new(path);
    let Ok(meta) = std::fs::metadata(p) else {
        return false;
    };
    #[cfg(unix)]
    {
        let parent = p
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        unix_access(parent, libc::W_OK) && (!meta.is_dir() || unix_access(p, libc::W_OK))
    }
    #[cfg(not(unix))]
    {
        !meta.permissions().readonly()
    }
}

#[cfg(test)]
mod dispatch_bench;
#[cfg(test)]
mod xml_bench;
#[cfg(test)]
mod tests {
    use super::*;

    /// Build a `bplist00` file holding one dictionary of string objects.
    fn build_bplist(entries: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
        let mut objects: Vec<Vec<u8>> = Vec::new();
        let mut dict = vec![0xD0 | entries.len() as u8];
        for index in 0..entries.len() {
            dict.push((1 + index * 2) as u8);
        }
        for index in 0..entries.len() {
            dict.push((2 + index * 2) as u8);
        }
        objects.push(dict);
        for (key, value) in entries {
            objects.push(key.clone());
            objects.push(value.clone());
        }

        let mut bytes = b"bplist00".to_vec();
        let mut offsets = Vec::new();
        for object in &objects {
            offsets.push(bytes.len() as u8);
            bytes.extend_from_slice(object);
        }
        let offset_table = bytes.len();
        bytes.extend_from_slice(&offsets);
        bytes.extend_from_slice(&[0u8; 6]);
        bytes.push(1); // offset size
        bytes.push(1); // object reference size
        bytes.extend_from_slice(&(objects.len() as u64).to_be_bytes());
        bytes.extend_from_slice(&0u64.to_be_bytes()); // top object
        bytes.extend_from_slice(&(offset_table as u64).to_be_bytes());
        bytes
    }

    fn ascii_object(text: &str) -> Vec<u8> {
        let payload = text.as_bytes();
        let mut object = if payload.len() < 0x0F {
            vec![0x50 | payload.len() as u8]
        } else {
            // Length stored in a following one-byte integer object.
            vec![0x5F, 0x10, payload.len() as u8]
        };
        object.extend_from_slice(payload);
        object
    }

    fn utf16_object(text: &str) -> Vec<u8> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut object = if units.len() < 0x0F {
            vec![0x60 | units.len() as u8]
        } else {
            vec![0x6F, 0x10, units.len() as u8]
        };
        for unit in units {
            object.extend_from_slice(&unit.to_be_bytes());
        }
        object
    }

    #[test]
    fn arm64_strings_table_reads_binary_plist() {
        let bytes = build_bplist(&[
            (
                ascii_object("TouchScreenBeginPlay"),
                ascii_object("Touch the screen to begin play"),
            ),
            (ascii_object("Mode"), utf16_object("twö")),
        ]);
        let table = parse_strings_table(&bytes).expect("binary plist must parse");
        assert_eq!(
            table.get("TouchScreenBeginPlay").map(String::as_str),
            Some("Touch the screen to begin play")
        );
        assert_eq!(table.get("Mode").map(String::as_str), Some("twö"));
    }

    #[test]
    fn arm64_strings_table_reads_text_format() {
        let text = "/* comment */\n\"Key\" = \"Value\";\n\"Other\" = \"Second\";\n";
        let table = parse_strings_table(text.as_bytes()).expect("text table must parse");
        assert_eq!(table.get("Key").map(String::as_str), Some("Value"));
        assert_eq!(table.get("Other").map(String::as_str), Some("Second"));
    }

    #[test]
    fn arm64_strings_table_rejects_garbage() {
        assert!(parse_strings_table(b"not a table").is_none());
    }

    #[test]
    fn arm64_format_string_honours_width_flags_and_precision() {
        let mut mem = Mem64::new();
        let mut runtime = Objc64Runtime::new(&mut mem).unwrap();
        runtime.register_hle_class("NSObject", None).unwrap();
        runtime
            .register_hle_class("NSString", Some("NSObject"))
            .unwrap();
        let mut render = |fmt: &str, words: &[u64]| {
            let mut args = vec![runtime.alloc_string(&mut mem, fmt).unwrap()];
            args.extend_from_slice(words);
            let result = runtime
                .call_native(NativeMethod::StringFormat, &mut mem, 0, 0, true, &args)
                .unwrap();
            runtime.read_string_object(&mem, result).unwrap().unwrap()
        };
        assert_eq!(
            render("%*.*d|%d", &[(-8i32) as u64, 4, (-7i32) as u64, 19]),
            "-0007   |19"
        );
        assert_eq!(render("OfficialMapName%02d", &[1]), "OfficialMapName01");
        assert_eq!(render("[%5d]", &[42]), "[   42]");
        assert_eq!(render("[%-5d]", &[42]), "[42   ]");
        assert_eq!(render("%05.2f", &[(1.5f64).to_bits()]), "01.50");
        assert_eq!(render("%.2f", &[(1.5f64).to_bits()]), "1.50");
        // `%d` reads a 32-bit int, `%ld` the full 64-bit register.
        assert_eq!(render("%d", &[0xffff_ffff]), "-1");
        assert_eq!(render("%ld", &[0xffff_ffff_ffff_ffff]), "-1");
        assert_eq!(render("%u", &[0xffff_ffff]), "4294967295");
        assert_eq!(render("%x", &[255]), "ff");
        assert_eq!(render("100%%", &[]), "100%");
        assert_eq!(render("%@", &[0]), "(null)");
    }

    fn write_u32(mem: &mut Mem64, address: u64, value: u32) {
        mem.write_bytes(address, &value.to_le_bytes()).unwrap();
    }

    fn map_strings(mem: &mut Mem64, base: u64) {
        mem.map_zeroed_range(base, 0x1000).unwrap();
    }

    fn write_cstr(mem: &mut Mem64, address: u64, text: &str) {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        mem.write_bytes(address, &bytes).unwrap();
    }

    const CLASS_ADDR: u64 = 0x1_0000_2000;
    const META_ADDR: u64 = 0x1_0000_2100;
    const RO_ADDR: u64 = 0x1_0000_2200;
    const META_RO_ADDR: u64 = 0x1_0000_2300;
    const METHODS_ADDR: u64 = 0x1_0000_2400;
    const META_METHODS_ADDR: u64 = 0x1_0000_2500;
    const NAME_ADDR: u64 = 0x1_0000_2600;
    const SEL_ADDR: u64 = 0x1_0000_2650;
    const TYPES_ADDR: u64 = 0x1_0000_2680;

    /// Build a minimal 64-bit class with one instance method and one class
    /// method, mirroring the layout clang emits in `__DATA`/`__DATA_CONST`.
    fn build_class(mem: &mut Mem64) {
        mem.map_zeroed_range(CLASS_ADDR, 0x1000).unwrap();
        write_cstr(mem, NAME_ADDR, "TestClass");
        write_cstr(mem, SEL_ADDR, "doThing");
        write_cstr(mem, TYPES_ADDR, "v16@0:8");

        // class_t
        write_u64(mem, CLASS_ADDR, META_ADDR).unwrap();
        write_u64(mem, CLASS_ADDR + 8, 0).unwrap();
        write_u64(mem, CLASS_ADDR + 32, RO_ADDR).unwrap();
        // metaclass
        write_u64(mem, META_ADDR, CLASS_ADDR).unwrap();
        write_u64(mem, META_ADDR + 32, META_RO_ADDR).unwrap();
        // class_ro_t: flags, instanceStart, instanceSize, reserved, ivarLayout,
        // name, baseMethods
        write_u64(mem, RO_ADDR, 0).unwrap();
        write_u64(mem, RO_ADDR + 8, 16).unwrap();
        write_u64(mem, RO_ADDR + 24, NAME_ADDR).unwrap();
        write_u64(mem, RO_ADDR + 32, METHODS_ADDR).unwrap();
        write_u64(mem, META_RO_ADDR, 1).unwrap(); // RO_META
        write_u64(mem, META_RO_ADDR + 24, NAME_ADDR).unwrap();
        write_u64(mem, META_RO_ADDR + 32, META_METHODS_ADDR).unwrap();

        // method_list_t: entsize=24, count=1, then name/types/imp.
        write_u32(mem, METHODS_ADDR, 24);
        write_u32(mem, METHODS_ADDR + 4, 1);
        write_u64(mem, METHODS_ADDR + 8, SEL_ADDR).unwrap();
        write_u64(mem, METHODS_ADDR + 16, TYPES_ADDR).unwrap();
        write_u64(mem, METHODS_ADDR + 24, 0x1_0000_3000).unwrap();
        write_u32(mem, META_METHODS_ADDR, 24);
        write_u32(mem, META_METHODS_ADDR + 4, 1);
        write_u64(mem, META_METHODS_ADDR + 8, SEL_ADDR).unwrap();
        write_u64(mem, META_METHODS_ADDR + 16, TYPES_ADDR).unwrap();
        write_u64(mem, META_METHODS_ADDR + 24, 0x1_0000_3100).unwrap();
    }

    #[test]
    fn parses_64_bit_class_and_metaclass_methods() {
        let mut mem = Mem64::new();
        build_class(&mut mem);
        let mut runtime = Objc64Runtime::new(&mut mem).unwrap();
        let name = runtime.parse_class(CLASS_ADDR, &mem).unwrap();
        assert_eq!(name, "TestClass");
        let class = runtime.classes.get("TestClass").unwrap();
        assert_eq!(class.instance_size, 16);
        assert_eq!(class.instance_methods.entries.len(), 1);
        assert_eq!(class.instance_methods.entries[0].name, "doThing");
        assert_eq!(class.instance_methods.entries[0].imp, 0x1_0000_3000);
        assert_eq!(class.class_methods.entries.len(), 1);
        assert_eq!(class.class_methods.entries[0].imp, 0x1_0000_3100);
        assert!(runtime.is_metaclass(META_ADDR));
        let method = runtime
            .class_get_class_method(&mut mem, CLASS_ADDR, SEL_ADDR)
            .unwrap();
        assert_ne!(method, 0);
        assert_eq!(
            runtime.method_set_implementation(&mut mem, method, 42),
            0x1_0000_3100
        );
        assert_eq!(
            runtime.class_get_method_implementation(META_ADDR, SEL_ADDR, &mem),
            42
        );
        assert_eq!(
            runtime.class_get_method_implementation(CLASS_ADDR, SEL_ADDR, &mem),
            0x1_0000_3000
        );
    }

    #[test]
    fn realize_class_layout_slides_subclass_ivars_past_guest_superclass() {
        fn write_ivar_class(
            mem: &mut Mem64,
            base: u64,
            name: &str,
            superclass: u64,
            instance_start: u32,
            instance_size: u32,
            ivar_offset_value: u32,
        ) -> u64 {
            let (class, meta) = (base, base + 0x100);
            let (ro, meta_ro) = (base + 0x200, base + 0x300);
            let name_addr = base + 0x400;
            let ivars = base + 0x500;
            let offset_var = base + 0x600;
            write_cstr(mem, name_addr, name);
            write_cstr(mem, base + 0x700, "_ivar");
            write_cstr(mem, base + 0x720, "q");
            write_u64(mem, class, meta).unwrap();
            write_u64(mem, class + 8, superclass).unwrap();
            write_u64(mem, class + 32, ro).unwrap();
            write_u64(mem, meta, class).unwrap();
            write_u64(mem, meta + 32, meta_ro).unwrap();
            write_u32(mem, ro, 0);
            write_u32(mem, ro + 4, instance_start);
            write_u32(mem, ro + 8, instance_size);
            write_u64(mem, ro + 24, name_addr).unwrap();
            write_u64(mem, ro + 48, ivars).unwrap();
            write_u32(mem, meta_ro, 1);
            write_u64(mem, meta_ro + 24, name_addr).unwrap();
            write_u32(mem, ivars, 32);
            write_u32(mem, ivars + 4, 1);
            write_u64(mem, ivars + 8, offset_var).unwrap();
            write_u64(mem, ivars + 16, base + 0x700).unwrap();
            write_u64(mem, ivars + 24, base + 0x720).unwrap();
            write_u32(mem, ivars + 32, 3);
            write_u32(mem, ivars + 36, 8);
            write_u32(mem, offset_var, ivar_offset_value);
            class
        }
        const BASE: u64 = 0x1_0001_0000;
        let mut mem = Mem64::new();
        mem.map_zeroed_range(BASE, 0x2000).unwrap();
        let mut runtime = Objc64Runtime::new(&mut mem).unwrap();
        // Models BITCrashManager : BITHockeyBaseManager: the subclass's own
        // ivars were laid out from offset 8 while the superclass is 72 bytes.
        let super_class = write_ivar_class(&mut mem, BASE, "GuestBase", 0, 8, 72, 56);
        runtime.parse_class(super_class, &mem).unwrap();
        let sub_class =
            write_ivar_class(&mut mem, BASE + 0x800, "GuestSub", super_class, 8, 216, 56);
        runtime.parse_class(sub_class, &mem).unwrap();
        let slid = runtime.realize_class_layout(&mut mem).unwrap();
        assert_eq!(slid, 1);
        let read_offset = |mem: &Mem64, var: u64| -> u32 {
            let bytes = mem.read_bytes(var, 4).unwrap();
            u32::from_le_bytes(bytes.try_into().unwrap())
        };
        assert_eq!(read_offset(&mem, BASE + 0x600), 56);
        // 56 + (72 - 8) = 120.
        assert_eq!(read_offset(&mem, BASE + 0x800 + 0x600), 120);
        assert_eq!(runtime.classes.get("GuestBase").unwrap().instance_size, 72);
        assert_eq!(runtime.classes.get("GuestSub").unwrap().instance_size, 280);
    }

    #[test]
    fn own_guest_imps_in_chain_orders_root_first_without_inherited_duplicates() {
        let class_with_method =
            |name: &str, addr: u64, sup: Option<u64>, entries: &[(&str, u64)]| {
                let mut list = MethodList {
                    entries: Vec::new(),
                    first: std::sync::OnceLock::new(),
                };
                for (sel, imp) in entries {
                    list.push(Method64 {
                        name: (*sel).to_string(),
                        types: String::new(),
                        imp: *imp,
                    });
                }
                (
                    addr,
                    Class64 {
                        name: name.to_string(),
                        address: addr,
                        metaclass: addr + 0x100,
                        superclass: sup,
                        instance_methods: list,
                        class_methods: MethodList {
                            entries: Vec::new(),
                            first: std::sync::OnceLock::new(),
                        },
                        instance_size: 32,
                        instance_start: 16,
                        ivar_offsets: Vec::new(),
                        is_stub: false,
                    },
                )
            };
        let mut mem = Mem64::new();
        let mut rt = Objc64Runtime::new(&mut mem).unwrap();
        for (addr, cls) in [
            class_with_method(
                "Root",
                0x1000,
                None,
                &[(".cxx_construct", 0xaa), ("other", 0x11)],
            ),
            class_with_method("Mid", 0x2000, Some(0x1000), &[]),
            class_with_method("Leaf", 0x3000, Some(0x2000), &[(".cxx_construct", 0xbb)]),
        ] {
            rt.class_by_address.insert(addr, cls.name.clone());
            rt.classes.insert(cls.name.clone(), cls);
        }
        assert_eq!(
            rt.own_guest_imps_in_chain(0x3000, ".cxx_construct"),
            vec![0xaa, 0xbb]
        );
        assert_eq!(rt.own_guest_imps_in_chain(0x3000, "other"), vec![0x11]);
        assert_eq!(
            rt.own_guest_imps_in_chain(0x3000, "missing"),
            Vec::<u64>::new()
        );
    }

    #[test]
    fn alloc_init_release_dispatch_through_superclass_chain() {
        let mut mem = Mem64::new();
        map_strings(&mut mem, 0x1_0000_4000);
        write_cstr(&mut mem, 0x1_0000_4000, "alloc");
        write_cstr(&mut mem, 0x1_0000_4100, "init");
        write_cstr(&mut mem, 0x1_0000_4200, "release");
        let mut runtime = Objc64Runtime::new(&mut mem).unwrap();
        let nsobject = runtime.register_hle_class("NSObject", None).unwrap();
        runtime
            .register_hle_class("NSAutoreleasePool", Some("NSObject"))
            .unwrap();
        let pool_class = runtime.class_address("NSAutoreleasePool").unwrap();

        let pool = runtime
            .msg_send(&mut mem, pool_class, 0x1_0000_4000, &[])
            .unwrap();
        assert_ne!(pool, 0);
        assert_eq!(runtime.object_class(pool), Some("NSAutoreleasePool"));
        assert_eq!(read_u64(&mem, pool).unwrap(), pool_class);

        assert_eq!(
            runtime
                .msg_send(&mut mem, pool, 0x1_0000_4100, &[])
                .unwrap(),
            pool
        );
        assert_eq!(
            runtime
                .msg_send(&mut mem, pool, 0x1_0000_4200, &[])
                .unwrap(),
            0
        );
        // Non-string objects are intentionally not recycled on `release`
        // (HLE side tables may still hold them), so the runtime keeps their
        // class mapping.
        assert_eq!(runtime.object_class(pool), Some("NSAutoreleasePool"));

        // The class symbol resolver returns real class objects, not stubs.
        assert_eq!(
            runtime.resolve_symbol("_OBJC_CLASS_$_NSObject"),
            Some(nsobject)
        );
        assert_eq!(
            runtime.resolve_symbol("_OBJC_METACLASS_$_NSObject"),
            runtime.classes.get("NSObject").map(|c| c.metaclass)
        );
        assert_eq!(runtime.resolve_symbol("_UIApplicationMain"), None);
    }

    #[test]
    fn super_lookup_starts_at_the_given_superclass() {
        let mut mem = Mem64::new();
        map_strings(&mut mem, 0x1_0000_4000);
        write_cstr(&mut mem, 0x1_0000_4000, "foo");
        let mut runtime = Objc64Runtime::new(&mut mem).unwrap();
        runtime.register_hle_class("NSObject", None).unwrap();
        let base_class = runtime
            .register_hle_class("Base", Some("NSObject"))
            .unwrap();
        let sub_class = runtime.register_hle_class("Sub", Some("Base")).unwrap();
        runtime.install_native("Base", "foo", false, NativeMethod::Init);
        runtime.install_native("Sub", "foo", false, NativeMethod::ClassMethod);

        let object = runtime.alloc_for_class(&mut mem, sub_class).unwrap();
        let selector = runtime.intern_selector(&mut mem, "foo").unwrap();

        // Normal dispatch finds Sub's own override.
        let (_, dispatch) = runtime.lookup_method(&mem, object, selector).unwrap();
        match dispatch {
            Dispatch64::Native { class, .. } => assert_eq!(class, "Sub"),
            other => panic!("expected Sub native method, got {other:?}"),
        }

        // A super send starts at Base, so it sees Base's implementation.
        let (_, dispatch) = runtime
            .lookup_method_with_start(&mem, object, selector, Some((base_class, false)))
            .unwrap();
        match dispatch {
            Dispatch64::Native { class, .. } => assert_eq!(class, "Base"),
            other => panic!("expected Base native method, got {other:?}"),
        }
    }

    #[test]
    fn indexed_methods_observe_insertion_replacement_and_exchange() {
        let mut mem = Mem64::new();
        let mut rt = Objc64Runtime::new(&mut mem).unwrap();
        let base = rt.register_hle_class("Guest", None).unwrap();
        let child = rt.register_hle_class("Child", Some("Guest")).unwrap();
        let obj = rt.alloc_for_class(&mut mem, child).unwrap();
        let mut selectors = Vec::new();
        for i in 0..33 {
            let sel = rt.intern_selector(&mut mem, &format!("method{i}")).unwrap();
            assert!(rt.class_add_method(&mem, base, sel, 100 + i, 0).unwrap());
            selectors.push(sel);
        }
        let (a, b) = (selectors[0], selectors[32]);
        assert!(!rt.class_add_method(&mem, base, b, 75, 0).unwrap());
        assert!(rt.responds_to_selector(&mem, obj, "method32").unwrap());
        assert!(!rt.responds_to_selector(&mem, child, "method32").unwrap());
        let ma = rt.class_get_instance_method(&mut mem, base, a).unwrap();
        let mb = rt.class_get_instance_method(&mut mem, base, b).unwrap();
        assert_eq!(
            rt.class_replace_method(&mut mem, base, b, 999, 0).unwrap(),
            132
        );
        rt.method_exchange_implementations(&mut mem, ma, mb)
            .unwrap();
        for (sel, expected) in [(a, 999), (b, 100)] {
            assert_eq!(
                rt.class_get_method_implementation(child, sel, &mem),
                expected
            );
            assert!(
                matches!(rt.lookup_method(&mem,obj,sel).unwrap().1, Dispatch64::Guest{imp,..} if imp==expected)
            );
        }
        rt.install_native("Guest", "method32", false, NativeMethod::Init);
        assert!(
            matches!(rt.lookup_method(&mem,obj,b).unwrap().1,Dispatch64::Native{class_address,method:NativeMethod::Init,..} if class_address==child)
        );
    }

    #[test]
    fn duplicate_selectors_preserve_metadata_and_skip_placeholder_imps() {
        let mut list = MethodList::default();
        for imp in 0..20 {
            list.push(Method64 {
                name: "probe".into(),
                types: String::new(),
                imp,
            });
        }
        assert_eq!(list.get("probe").unwrap().imp, 0);
        assert_eq!(list.guest_imp("probe"), Some(1));
        list.entries[0].imp = 91;
        assert_eq!(list.guest_imp("probe"), Some(91));
    }

    #[test]
    fn date_class_reference_interval_returns_current_apple_epoch_seconds() {
        let mut mem = Mem64::new();
        let mut rt = Objc64Runtime::new(&mut mem).unwrap();
        let value = rt
            .call_native(
                NativeMethod::DateIntervalSinceReferenceDate,
                &mut mem,
                0,
                0,
                true,
                &[],
            )
            .unwrap();
        let seconds = f64::from_bits(value);
        assert!(
            seconds.is_finite() && seconds > 700_000_000.0 && seconds < 2_000_000_000.0,
            "{seconds}"
        );
    }

    #[test]
    fn url_reachability_and_view_hidden_work_in_base_mode() {
        let mut mem = Mem64::new();
        let mut rt = Objc64Runtime::new(&mut mem).unwrap();
        rt.deep_foundation = false;
        let tmp = std::env::temp_dir().join(format!("pomehle_reach_{}.txt", std::process::id()));
        std::fs::write(&tmp, b"ok").unwrap();
        let path = tmp.to_string_lossy().into_owned();
        mem.map_zeroed_range(0x8000_0000, 0x1000).unwrap();
        mem.write_u64(0x8000_0000, 0xdead).unwrap();
        rt.urls.insert(0x900, path.clone());
        let ok = rt
            .call_native(
                NativeMethod::UrlCheckResourceIsReachable,
                &mut mem,
                0x900,
                0,
                false,
                &[0x8000_0000],
            )
            .unwrap();
        assert_eq!(ok, 1);
        rt.urls.insert(0x901, format!("{path}.missing"));
        let missing = rt
            .call_native(
                NativeMethod::UrlCheckResourceIsReachable,
                &mut mem,
                0x901,
                0,
                false,
                &[0x8000_0000],
            )
            .unwrap();
        assert_eq!(missing, 0);
        assert_eq!(mem.read_u64(0x8000_0000), Some(0));
        std::fs::remove_file(&tmp).unwrap();

        assert_eq!(
            rt.call_native(NativeMethod::ViewIsHidden, &mut mem, 0xabc, 0, false, &[])
                .unwrap(),
            0
        );
        rt.call_native(NativeMethod::ViewSetHidden, &mut mem, 0xabc, 0, false, &[1])
            .unwrap();
        assert_eq!(
            rt.call_native(NativeMethod::ViewIsHidden, &mut mem, 0xabc, 0, false, &[])
                .unwrap(),
            1
        );
    }

    #[test]
    fn base_mode_provides_is_main_thread_and_kvo_noops() {
        let mut mem = Mem64::new();
        let mut rt = Objc64Runtime::new(&mut mem).unwrap();
        rt.deep_foundation = false;
        let root = rt.register_hle_class("NSObject", None).unwrap();
        let thread = rt.register_hle_class("NSThread", Some("NSObject")).unwrap();
        assert!(rt
            .responds_to_selector(&mem, thread, "isMainThread")
            .unwrap());
        let thread_inst = rt.alloc_for_class(&mut mem, thread).unwrap();
        assert!(rt
            .responds_to_selector(&mem, thread_inst, "isMainThread")
            .unwrap());
        let main_sel = rt.intern_selector(&mut mem, "isMainThread").unwrap();
        let (_, dispatch) = rt.lookup_method(&mem, thread, main_sel).unwrap();
        let Dispatch64::Native { method, .. } = dispatch else {
            panic!("expected native isMainThread, got {dispatch:?}");
        };
        let result = rt
            .call_native(method, &mut mem, thread, thread, true, &[])
            .unwrap();
        assert_eq!(result, 1);
        let obj = rt.alloc_for_class(&mut mem, root).unwrap();
        assert!(rt
            .responds_to_selector(&mem, obj, "addObserver:forKeyPath:options:context:")
            .unwrap());
        assert!(rt
            .responds_to_selector(&mem, obj, "removeObserver:forKeyPath:")
            .unwrap());
    }

    #[test]
    fn native_registration_distinguishes_modes_and_stubs() {
        for deep in [false, true] {
            let mut mem = Mem64::new();
            let mut rt = Objc64Runtime::new(&mut mem).unwrap();
            rt.deep_foundation = deep;
            let root = rt.register_hle_class("NSObject", None).unwrap();
            let thread = rt.register_hle_class("NSThread", Some("NSObject")).unwrap();
            assert_eq!(
                rt.responds_to_selector(&mem, thread, "currentThread")
                    .unwrap(),
                deep
            );
            let object = rt.alloc_for_class(&mut mem, root).unwrap();
            assert!(!rt.responds_to_selector(&mem, object, "alloc").unwrap());
            assert!(rt.responds_to_selector(&mem, root, "alloc").unwrap());
            let stub = rt.stub_class("UnknownClass").unwrap();
            let instance = rt.alloc_for_class(&mut mem, stub).unwrap();
            assert!(!rt.responds_to_selector(&mem, instance, "init").unwrap());
            assert!(rt.class_instances_respond_to_selector("UnknownClass", "init"));
            let init = rt.intern_selector(&mut mem, "init").unwrap();
            assert!(matches!(
                rt.lookup_method(&mem, instance, init).unwrap().1,
                Dispatch64::Native {
                    method: NativeMethod::Init,
                    ..
                }
            ));
        }
    }

    #[test]
    fn cached_string_rewrite_evicts_only_the_original_object() {
        let mut mem = Mem64::new();
        let mut rt = Objc64Runtime::new(&mut mem).unwrap();
        rt.register_hle_class("NSString", None).unwrap();
        let a = rt.alloc_string(&mut mem, "one").unwrap();
        let b = rt.alloc_string(&mut mem, "two").unwrap();
        rt.write_string_object(&mut mem, a, "two").unwrap();
        assert_eq!(rt.alloc_string(&mut mem, "two").unwrap(), b);
        let new = rt.alloc_string(&mut mem, "one").unwrap();
        assert_ne!(a, new);
        assert_eq!(
            rt.read_string_object(&mem, new).unwrap().as_deref(),
            Some("one")
        );
    }

    #[test]
    fn dictionary_key_value_survives_reboxing() {
        let mut mem = Mem64::new();
        let mut rt = Objc64Runtime::new(&mut mem).unwrap();
        rt.register_hle_class("NSObject", None).unwrap();
        for name in ["NSString", "NSNumber", "NSDictionary"] {
            rt.register_hle_class(name, Some("NSObject")).unwrap();
        }
        let dict = rt.alloc_dictionary(&mut mem).unwrap();
        let class = rt.class_address("NSNumber").unwrap();
        let uint = rt
            .intern_selector(&mut mem, "numberWithUnsignedInt:")
            .unwrap();
        let wide = rt
            .intern_selector(&mut mem, "numberWithUnsignedInteger:")
            .unwrap();
        let init = rt
            .intern_selector(&mut mem, "initWithUnsignedInt:")
            .unwrap();
        let raw = 0x6_0000_0025;
        let key = rt.msg_send(&mut mem, class, uint, &[raw]).unwrap();
        let other = rt.msg_send(&mut mem, class, uint, &[37]).unwrap();
        let full = rt.msg_send(&mut mem, class, wide, &[raw]).unwrap();
        assert_eq!(rt.numbers[&full], raw);
        assert_eq!(rt.numbers[&key], 37);
        let boxed = rt.alloc_number(&mut mem, 0).unwrap();
        rt.msg_send(&mut mem, boxed, init, &[raw]).unwrap();
        assert_eq!(rt.numbers[&boxed], 37);
        assert_ne!(key, other);
        let float = rt.alloc_number_float(&mut mem, 37.0).unwrap();
        let text = rt.alloc_string(&mut mem, "37").unwrap();
        rt.call_native(
            NativeMethod::DictSet,
            &mut mem,
            dict,
            0,
            false,
            &[text, key],
        )
        .unwrap();
        assert_eq!(rt.dict_lookup(&mem, dict, other), text);
        assert_eq!(rt.dict_lookup(&mem, dict, text), 0);
        rt.call_native(
            NativeMethod::DictSet,
            &mut mem,
            dict,
            0,
            false,
            &[key, other],
        )
        .unwrap();
        assert_eq!(rt.dictionary_entries(dict).len(), 1);
        assert_eq!(rt.dict_lookup(&mem, dict, float), key);
        rt.call_native(NativeMethod::DictRemove, &mut mem, dict, 0, false, &[other])
            .unwrap();
        assert!(rt.dictionary_entries(dict).is_empty());
        let big = rt.alloc_number(&mut mem, 1 << 54).unwrap();
        let adjacent = rt.alloc_number(&mut mem, (1 << 54) + 1).unwrap();
        rt.call_native(
            NativeMethod::DictSet,
            &mut mem,
            dict,
            0,
            false,
            &[text, big],
        )
        .unwrap();
        assert_eq!(rt.dict_lookup(&mem, dict, adjacent), 0);
    }

    #[test]
    fn locale_country_and_apple_languages_are_independent() {
        let mut mem = Mem64::new();
        let mut rt = Objc64Runtime::new(&mut mem).unwrap();
        rt.register_hle_class("NSObject", None).unwrap();
        for name in ["NSString", "NSArray", "NSUserDefaults", "NSLocale"] {
            rt.register_hle_class(name, Some("NSObject")).unwrap();
        }
        rt.languages = vec!["zh-Hans".into()];
        rt.region = Some("SG".into());
        let key = rt.alloc_string(&mut mem, "NSLocaleCountryCode").unwrap();
        let region = rt
            .call_native(
                NativeMethod::LocaleObjectForKey,
                &mut mem,
                0,
                0,
                false,
                &[key],
            )
            .unwrap();
        assert_eq!(
            rt.read_string_object(&mem, region).unwrap().as_deref(),
            Some("SG")
        );
        let key = rt.alloc_string(&mut mem, "AppleLanguages").unwrap();
        let defaults = rt.singleton(&mut mem, "NSUserDefaults").unwrap();
        let list = rt
            .call_native(
                NativeMethod::DefaultsGet,
                &mut mem,
                defaults,
                0,
                false,
                &[key],
            )
            .unwrap();
        let first = rt.arrays[&list][0];
        assert_eq!(
            rt.read_string_object(&mem, first).unwrap().as_deref(),
            Some("zh-Hans")
        );
        rt.dict_set(&mem, defaults, key, region);
        assert_eq!(
            rt.call_native(
                NativeMethod::DefaultsGet,
                &mut mem,
                defaults,
                0,
                false,
                &[key]
            )
            .unwrap(),
            region
        );
    }

    #[test]
    fn bundle_matches_chinese_script_and_falls_back_to_available_languages() {
        let choices = vec!["English".to_string(), "zh-Hans".into(), "zh-Hant".into()];
        assert_eq!(
            matching_localizations(&choices, &["zh-CN".into()]),
            ["zh-Hans"]
        );
        assert_eq!(
            matching_localizations(&choices, &["zh-TW".into()]),
            ["zh-Hant"]
        );
        assert_eq!(
            matching_localizations(&choices, &["fr".into()]),
            ["English"]
        );
        assert!(matching_localizations(&[], &["en".into()]).is_empty());
    }

    #[test]
    fn file_handle_roundtrip_and_path_boundaries() {
        use NativeMethod::*;
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).unwrap();
        objc.register_hle_class("NSObject", None).unwrap();
        for name in ["NSString", "NSData", "NSFileHandle", "NSFileManager"] {
            objc.register_hle_class(name, Some("NSObject")).unwrap();
        }
        assert!(!is_deep_foundation_method(StringWithCStringEncoding));
        let root = std::env::temp_dir().join(format!(
            "pome-fh-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let docs = root.join("Documents");
        std::fs::create_dir(&docs).unwrap();
        objc.documents_root = Some(docs.clone());
        let outside = root.join("asset");
        std::fs::write(&outside, b"test").unwrap();
        assert!(objc
            .handle_path(docs.join("../asset").to_str().unwrap(), true)
            .is_none());
        assert!(objc.handle_path(outside.to_str().unwrap(), false).is_none());
        objc.set_bundle_path(root.to_string_lossy());
        assert!(objc.handle_path(outside.to_str().unwrap(), false).is_some());
        assert!(objc.handle_path(outside.to_str().unwrap(), true).is_none());
        let path = objc
            .alloc_string(&mut mem, docs.join("slot").to_str().unwrap())
            .unwrap();
        let data = objc.alloc_data(&mut mem, b"abc".to_vec()).unwrap();
        let class = objc.class_address("NSFileHandle").unwrap();
        let manager = objc.class_address("NSFileManager").unwrap();
        let mut call = |m, recv, args: &[u64]| {
            objc.call_native(m, &mut mem, recv, class, recv == class, args)
                .unwrap()
        };
        let open = HandleOpen {
            read: true,
            write: true,
        };
        assert_eq!(call(open, class, &[path]), 0);
        assert_eq!(call(CreateFile, manager, &[path, 0]), 1);
        let h = call(open, class, &[path]);
        assert_ne!(h, 0);
        call(HandleWrite, h, &[data]);
        assert_eq!(call(HandleOffset, h, &[]), 3);
        call(HandleSeek, h, &[1]);
        let read = call(HandleRead, h, &[10]);
        call(HandleTruncate, h, &[1]);
        assert_eq!(call(HandleEnd, h, &[]), 1);
        call(HandleClose, h, &[]);
        assert_eq!(objc.data_bytes_current(&mem, read), b"bc");
        assert!(objc.handles.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn foundation_gap_selectors_report_real_values() {
        let mut mem = Mem64::new();
        map_strings(&mut mem, 0x1_0000_4000);
        write_cstr(&mut mem, 0x1_0000_4000, "from c");
        let mut objc = Objc64Runtime::new(&mut mem).unwrap();
        objc.register_hle_class("NSObject", None).unwrap();
        for (name, superclass) in [
            ("NSString", "NSObject"),
            ("NSArray", "NSObject"),
            ("NSDictionary", "NSObject"),
            ("NSMutableDictionary", "NSDictionary"),
            ("NSCharacterSet", "NSObject"),
            ("NSUUID", "NSObject"),
            ("NSTimeZone", "NSObject"),
            ("UIDevice", "NSObject"),
            ("NSThread", "NSObject"),
        ] {
            objc.register_hle_class(name, Some(superclass)).unwrap();
        }

        // `-lengthOfBytesUsingEncoding:` counts bytes, not characters.
        let text = objc.alloc_string(&mut mem, "h\u{e9}llo").unwrap();
        assert_eq!(
            objc.call_native(
                NativeMethod::StringLengthOfBytes,
                &mut mem,
                text,
                0,
                false,
                &[4],
            )
            .unwrap(),
            6
        );

        // `+stringWithCString:encoding:` reads a C string.
        let string_class = objc.class_address("NSString").unwrap();
        let from_c = objc
            .call_native(
                NativeMethod::StringWithCStringEncoding,
                &mut mem,
                string_class,
                string_class,
                true,
                &[0x1_0000_4000, 4],
            )
            .unwrap();
        assert_eq!(
            objc.read_string_object(&mem, from_c).unwrap().unwrap(),
            "from c"
        );

        // `+isMainThread` is true: the prototype runs one guest thread.
        let thread_class = objc.class_address("NSThread").unwrap();
        assert_eq!(
            objc.call_native(
                NativeMethod::ThreadIsMainThread,
                &mut mem,
                thread_class,
                thread_class,
                true,
                &[],
            )
            .unwrap(),
            1
        );

        // Battery monitoring keeps its flag and reports an unknown state.
        let device = objc.singleton(&mut mem, "UIDevice").unwrap();
        assert_eq!(
            objc.call_native(
                NativeMethod::DeviceIsBatteryMonitoring,
                &mut mem,
                device,
                0,
                false,
                &[],
            )
            .unwrap(),
            0
        );
        objc.call_native(
            NativeMethod::DeviceSetBatteryMonitoring,
            &mut mem,
            device,
            0,
            false,
            &[1],
        )
        .unwrap();
        assert_eq!(
            objc.call_native(
                NativeMethod::DeviceIsBatteryMonitoring,
                &mut mem,
                device,
                0,
                false,
                &[],
            )
            .unwrap(),
            1
        );
        assert_eq!(
            objc.call_native(
                NativeMethod::DeviceBatteryState,
                &mut mem,
                device,
                0,
                false,
                &[],
            )
            .unwrap(),
            0
        );

        // `+UUID` hands out a distinct identifier string per object.
        let uuid_class = objc.class_address("NSUUID").unwrap();
        let first = objc
            .call_native(
                NativeMethod::UuidNew,
                &mut mem,
                uuid_class,
                uuid_class,
                true,
                &[],
            )
            .unwrap();
        let second = objc
            .call_native(
                NativeMethod::UuidNew,
                &mut mem,
                uuid_class,
                uuid_class,
                true,
                &[],
            )
            .unwrap();
        let first_text = objc
            .call_native(NativeMethod::UuidString, &mut mem, first, 0, false, &[])
            .unwrap();
        let second_text = objc
            .call_native(NativeMethod::UuidString, &mut mem, second, 0, false, &[])
            .unwrap();
        let first_text = objc.read_string_object(&mem, first_text).unwrap().unwrap();
        let second_text = objc.read_string_object(&mem, second_text).unwrap().unwrap();
        assert_eq!(first_text.len(), 36);
        assert_ne!(first_text, second_text);

        // `+localTimeZone` is a singleton with a name.
        let zone_class = objc.class_address("NSTimeZone").unwrap();
        let zone = objc
            .call_native(
                NativeMethod::TimeZoneLocal,
                &mut mem,
                zone_class,
                zone_class,
                true,
                &[],
            )
            .unwrap();
        let zone_again = objc
            .call_native(
                NativeMethod::TimeZoneLocal,
                &mut mem,
                zone_class,
                zone_class,
                true,
                &[],
            )
            .unwrap();
        assert_eq!(zone, zone_again);
        let zone_name = objc
            .call_native(NativeMethod::TimeZoneName, &mut mem, zone, 0, false, &[])
            .unwrap();
        assert_eq!(
            objc.read_string_object(&mem, zone_name).unwrap().unwrap(),
            "GMT"
        );

        // `-initWithObjects:forKeys:` pairs the two arrays, and
        // `-initWithDictionary:copyItems:` copies the entries.
        let key_a = objc.alloc_string(&mut mem, "a").unwrap();
        let key_b = objc.alloc_string(&mut mem, "b").unwrap();
        let value_a = objc.alloc_string(&mut mem, "1").unwrap();
        let value_b = objc.alloc_string(&mut mem, "2").unwrap();
        let keys = objc.alloc_array_from(&mut mem, vec![key_a, key_b]).unwrap();
        let objects = objc
            .alloc_array_from(&mut mem, vec![value_a, value_b])
            .unwrap();
        let dict_class = objc.class_address("NSMutableDictionary").unwrap();
        let dictionary = objc.alloc_for_class(&mut mem, dict_class).unwrap();
        let result = objc
            .call_native(
                NativeMethod::DictInitWithObjectsForKeys,
                &mut mem,
                dictionary,
                0,
                false,
                &[objects, keys],
            )
            .unwrap();
        assert_eq!(result, dictionary);
        assert_eq!(objc.dict_lookup(&mem, dictionary, key_a), value_a);
        assert_eq!(objc.dict_lookup(&mem, dictionary, key_b), value_b);

        let copy = objc.alloc_for_class(&mut mem, dict_class).unwrap();
        objc.call_native(
            NativeMethod::DictInitWithDictionary,
            &mut mem,
            copy,
            0,
            false,
            &[dictionary, 1],
        )
        .unwrap();
        assert_eq!(objc.dict_lookup(&mem, copy, key_b), value_b);

        // `-isSupersetOfSet:` compares the recorded characters.
        let wide = objc.alloc_character_set(&mut mem, "abc").unwrap();
        let narrow = objc.alloc_character_set(&mut mem, "ab").unwrap();
        let other = objc.alloc_character_set(&mut mem, "ad").unwrap();
        assert_eq!(
            objc.call_native(
                NativeMethod::CharSetIsSupersetOfSet,
                &mut mem,
                wide,
                0,
                false,
                &[narrow],
            )
            .unwrap(),
            1
        );
        assert_eq!(
            objc.call_native(
                NativeMethod::CharSetIsSupersetOfSet,
                &mut mem,
                wide,
                0,
                false,
                &[other],
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn nil_receiver_returns_zero_and_is_recorded() {
        let mut mem = Mem64::new();
        map_strings(&mut mem, 0x1_0000_4000);
        write_cstr(&mut mem, 0x1_0000_4000, "release");
        let mut runtime = Objc64Runtime::new(&mut mem).unwrap();
        assert_eq!(
            runtime.msg_send(&mut mem, 0, 0x1_0000_4000, &[]).unwrap(),
            0
        );
        assert_eq!(runtime.calls.len(), 1);
        assert_eq!(runtime.calls[0].class, "nil");
    }
    #[test]
    fn foundation_string_format_components_and_dictionary() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).unwrap();
        objc.register_hle_class("NSObject", None).unwrap();
        for (name, superclass) in [
            ("NSString", "NSObject"),
            ("__NSCFConstantString", "NSString"),
            ("NSNumber", "NSObject"),
            ("NSArray", "NSObject"),
            ("NSMutableArray", "NSArray"),
            ("NSDictionary", "NSObject"),
            ("NSMutableDictionary", "NSDictionary"),
        ] {
            objc.register_hle_class(name, Some(superclass)).unwrap();
        }

        let format = objc.alloc_string(&mut mem, "Hello %@ %d").unwrap();
        let name = objc.alloc_string(&mut mem, "world").unwrap();
        let result = objc
            .call_native(
                NativeMethod::StringFormat,
                &mut mem,
                0,
                0,
                true,
                &[format, name, 7],
            )
            .unwrap();
        assert_eq!(
            objc.read_string_object(&mem, result).unwrap().unwrap(),
            "Hello world 7"
        );

        let separator = objc.alloc_string(&mut mem, ",").unwrap();
        let input = objc.alloc_string(&mut mem, "a,b,,c").unwrap();
        let array = objc
            .call_native(
                NativeMethod::StringComponents,
                &mut mem,
                input,
                0,
                false,
                &[separator],
            )
            .unwrap();
        let parts: Vec<String> = objc.arrays[&array]
            .iter()
            .map(|object| objc.read_string_object(&mem, *object).unwrap().unwrap())
            .collect();
        assert_eq!(parts, ["a", "b", "", "c"]);

        let number_text = objc.alloc_string(&mut mem, "-42abc").unwrap();
        assert_eq!(
            objc.call_native(
                NativeMethod::StringIntValue,
                &mut mem,
                number_text,
                0,
                false,
                &[],
            )
            .unwrap() as i64,
            -42
        );

        let key = objc.alloc_string(&mut mem, "key").unwrap();
        let value = objc.alloc_string(&mut mem, "value").unwrap();
        let dict_class = objc.class_address("NSDictionary").unwrap();
        let dictionary = objc
            .call_native(
                NativeMethod::DictWithObjects,
                &mut mem,
                0,
                dict_class,
                true,
                &[value, key],
            )
            .unwrap();
        assert_eq!(
            objc.call_native(
                NativeMethod::DictGet,
                &mut mem,
                dictionary,
                0,
                false,
                &[key]
            )
            .unwrap(),
            value
        );
        assert_eq!(
            objc.call_native(NativeMethod::DictCount, &mut mem, dictionary, 0, false, &[])
                .unwrap(),
            1
        );
    }
    #[test]
    fn ns_mutable_string_append_string_mutates_receiver() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).unwrap();
        objc.register_hle_class("NSObject", None).unwrap();
        objc.register_hle_class("NSString", Some("NSObject"))
            .unwrap();
        objc.register_hle_class("NSMutableString", Some("NSString"))
            .unwrap();
        let class = objc.class_address("NSMutableString").unwrap();
        let receiver = objc.alloc_string(&mut mem, "Round#").unwrap();
        let suffix = objc.alloc_string(&mut mem, "3").unwrap();
        let result = objc
            .call_native(
                NativeMethod::StringAppendTo,
                &mut mem,
                receiver,
                class,
                false,
                &[suffix],
            )
            .unwrap();
        assert_eq!(result, receiver);
        assert_eq!(
            objc.read_string_object(&mem, receiver).unwrap().as_deref(),
            Some("Round#3")
        );
    }

    #[test]
    fn mutable_array_inherits_native_array_enumeration() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).unwrap();
        objc.register_hle_class("NSObject", None).unwrap();
        objc.register_hle_class("NSArray", Some("NSObject"))
            .unwrap();
        objc.register_hle_class("NSMutableArray", Some("NSArray"))
            .unwrap();
        objc.register_hle_class("NSEnumerator", Some("NSObject"))
            .unwrap();
        let class = objc.class_address("NSMutableArray").unwrap();
        let object = objc.alloc_for_class(&mut mem, class).unwrap();
        let selector = objc.intern_selector(&mut mem, "objectEnumerator").unwrap();
        let (_, dispatch) = objc.lookup_method(&mem, object, selector).unwrap();
        assert!(matches!(dispatch, Dispatch64::Native { .. }));
    }

    /// `objc_setProperty_*_copy` stores a copy. This runtime returns the
    /// receiver for `-copy` (it never deallocates), so the property must end
    /// up holding the value the guest handed in rather than nil.
    #[test]
    fn copy_object_keeps_the_value_alive() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).unwrap();
        for (name, superclass) in [
            ("NSObject", None),
            ("NSString", Some("NSObject")),
            ("NSArray", Some("NSObject")),
        ] {
            objc.register_hle_class(name, superclass).unwrap();
        }

        let text = objc.alloc_string(&mut mem, "unit_light_soldier").unwrap();
        assert_eq!(objc.copy_object(&mut mem, text).unwrap(), text);
        assert_eq!(
            objc.read_string_object(&mem, text).unwrap().as_deref(),
            Some("unit_light_soldier")
        );

        let array = objc.alloc_array_from(&mut mem, vec![text]).unwrap();
        assert_eq!(objc.copy_object(&mut mem, array).unwrap(), array);
        assert_eq!(objc.array_objects(array), Some(&vec![text]));

        // nil stays nil: a copied nil must not become a dangling pointer.
        assert_eq!(objc.copy_object(&mut mem, 0).unwrap(), 0);
    }

    #[test]
    fn mutating_array_and_number_accessors_are_installed() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).unwrap();
        for (name, superclass) in [
            ("NSObject", None),
            ("NSNumber", Some("NSObject")),
            ("NSArray", Some("NSObject")),
            ("NSMutableArray", Some("NSArray")),
        ] {
            objc.register_hle_class(name, superclass).unwrap();
        }

        // The guest removes enemies, projectiles and towers from its own lists
        // every frame and reads path nodes through -unsignedIntValue; a missing
        // selector here silently stalls the wave instead of crashing.
        for selector in [
            "removeObject:",
            "removeObjectAtIndex:",
            "insertObject:atIndex:",
            "replaceObjectAtIndex:withObject:",
            "indexOfObject:",
            "exchangeObjectAtIndex:withObjectAtIndex:",
            "addObjectsFromArray:",
            "removeObjectsInArray:",
            "firstObject",
        ] {
            assert!(
                objc.native_method("NSMutableArray", selector, false)
                    .is_some(),
                "{selector} must be installed on NSMutableArray"
            );
        }
        for selector in [
            "unsignedIntValue",
            "unsignedLongValue",
            "longLongValue",
            "stringValue",
            "initWithInt:",
            "initWithUnsignedInt:",
        ] {
            assert!(
                objc.native_method("NSNumber", selector, false).is_some(),
                "{selector} must be installed on NSNumber"
            );
        }

        let array_class = objc.class_address("NSMutableArray").unwrap();
        let number_class = objc.class_address("NSNumber").unwrap();
        let array = objc.alloc_for_class(&mut mem, array_class).unwrap();
        let first = objc.alloc_number(&mut mem, 103).unwrap();
        let second = objc.alloc_number(&mut mem, 104).unwrap();
        let third = objc.alloc_number(&mut mem, 105).unwrap();
        for object in [first, second, third] {
            objc.call_native(
                NativeMethod::ArrayAdd,
                &mut mem,
                array,
                array_class,
                false,
                &[object],
            )
            .unwrap();
        }
        assert_eq!(
            objc.array_objects(array).map(|objects| objects.len()),
            Some(3)
        );

        // A different NSNumber holding the same value is equal, like -isEqual:.
        let twin = objc.alloc_number(&mut mem, 104).unwrap();
        let index = objc
            .call_native(
                NativeMethod::ArrayIndexOfObject,
                &mut mem,
                array,
                array_class,
                false,
                &[twin],
            )
            .unwrap();
        assert_eq!(index, 1);

        objc.call_native(
            NativeMethod::ArrayRemoveObject,
            &mut mem,
            array,
            array_class,
            false,
            &[twin],
        )
        .unwrap();
        assert_eq!(
            objc.array_objects(array).cloned().unwrap(),
            vec![first, third]
        );

        objc.call_native(
            NativeMethod::ArrayRemoveAtIndex,
            &mut mem,
            array,
            array_class,
            false,
            &[0],
        )
        .unwrap();
        assert_eq!(objc.array_objects(array).cloned().unwrap(), vec![third]);

        // An out of range removal is a no-op instead of a panic.
        objc.call_native(
            NativeMethod::ArrayRemoveAtIndex,
            &mut mem,
            array,
            array_class,
            false,
            &[9],
        )
        .unwrap();
        assert_eq!(objc.array_objects(array).cloned().unwrap(), vec![third]);

        objc.call_native(
            NativeMethod::ArrayInsertAtIndex,
            &mut mem,
            array,
            array_class,
            false,
            &[first, 0],
        )
        .unwrap();
        objc.call_native(
            NativeMethod::ArrayReplaceAtIndex,
            &mut mem,
            array,
            array_class,
            false,
            &[1, second],
        )
        .unwrap();
        assert_eq!(
            objc.array_objects(array).cloned().unwrap(),
            vec![first, second]
        );

        let value = objc
            .call_native(
                NativeMethod::NumberU64Value,
                &mut mem,
                second,
                number_class,
                false,
                &[],
            )
            .unwrap();
        assert_eq!(value, 104);

        // -initWithInt: initialises the receiver it was sent to.
        let fresh = objc.alloc_for_class(&mut mem, number_class).unwrap();
        let initialised = objc
            .call_native(
                NativeMethod::NumberInitU64,
                &mut mem,
                fresh,
                number_class,
                false,
                &[7],
            )
            .unwrap();
        assert_eq!(initialised, fresh);
        assert_eq!(objc.number_value(fresh), Some(7.0));
    }

    #[test]
    fn nsnumber_signed_int_and_compare_preserve_negative_values() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).expect("runtime");
        let number_class = objc.stub_class("NSNumber").expect("NSNumber");
        // AArch64 callers pass `mov w2, #-1`, leaving the upper 32 bits zero.
        let neg_one = objc
            .call_native(
                NativeMethod::NumberInt,
                &mut mem,
                number_class,
                number_class,
                true,
                &[u32::MAX as u64],
            )
            .unwrap();
        let int_val = objc
            .call_native(
                NativeMethod::NumberIntValue,
                &mut mem,
                neg_one,
                number_class,
                false,
                &[],
            )
            .unwrap();
        assert_eq!(int_val as i64, -1);

        let one = objc
            .call_native(
                NativeMethod::NumberInt,
                &mut mem,
                number_class,
                number_class,
                true,
                &[1],
            )
            .unwrap();
        let cmp = objc
            .call_native(
                NativeMethod::NumberCompare,
                &mut mem,
                neg_one,
                number_class,
                false,
                &[one],
            )
            .unwrap();
        assert_eq!(cmp as i64, -1);
        let eq = objc
            .call_native(
                NativeMethod::NumberIsEqual,
                &mut mem,
                neg_one,
                number_class,
                false,
                &[neg_one],
            )
            .unwrap();
        assert_eq!(eq, 1);
    }

    #[test]
    fn nsdata_get_bytes_variants_copy_full_prefix_and_range() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).expect("runtime");
        let data_class = objc.stub_class("NSData").expect("NSData");
        let data = objc.alloc_data(&mut mem, b"ABCDEF".to_vec()).unwrap();
        let dst = objc.alloc(0x100, 8).expect("alloc");

        objc.call_native(
            NativeMethod::DataGetAllBytes,
            &mut mem,
            data,
            data_class,
            false,
            &[dst],
        )
        .unwrap();
        assert_eq!(mem.read_bytes(dst, 6).unwrap(), b"ABCDEF");

        objc.call_native(
            NativeMethod::DataGetBytes,
            &mut mem,
            data,
            data_class,
            false,
            &[dst + 0x10, 3],
        )
        .unwrap();
        assert_eq!(mem.read_bytes(dst + 0x10, 3).unwrap(), b"ABC");

        objc.call_native(
            NativeMethod::DataGetBytesRange,
            &mut mem,
            data,
            data_class,
            false,
            &[dst + 0x20, 2, 3],
        )
        .unwrap();
        assert_eq!(mem.read_bytes(dst + 0x20, 3).unwrap(), b"CDE");
    }

    #[test]
    fn dictionary_and_array_with_contents_of_file_parse_plists() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).expect("runtime");
        let _ = objc.stub_class("NSString").expect("NSString");
        let dict_class = objc.stub_class("NSDictionary").expect("NSDictionary");
        let array_class = objc.stub_class("NSArray").expect("NSArray");

        let dir = std::env::temp_dir();
        let dict_path = dir.join("pomehle_test_dict.plist");
        let mut root = plist::Dictionary::new();
        root.insert(
            "Title".into(),
            plist::Value::Array(vec![plist::Value::String("Hello".into())]),
        );
        plist::Value::Dictionary(root)
            .to_file_binary(&dict_path)
            .expect("write binary plist");

        let path_obj = objc
            .alloc_string(&mut mem, dict_path.to_str().unwrap())
            .unwrap();
        let dict = objc
            .call_native(
                NativeMethod::DictWithContentsOfFile,
                &mut mem,
                dict_class,
                dict_class,
                true,
                &[path_obj],
            )
            .unwrap();
        assert_ne!(dict, 0);
        let key = objc.alloc_string(&mut mem, "Title").unwrap();
        let title_arr = objc
            .call_native(
                NativeMethod::DictGet,
                &mut mem,
                dict,
                dict_class,
                false,
                &[key],
            )
            .unwrap();
        let items = objc.array_objects(title_arr).cloned().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(
            objc.read_string_object(&mem, items[0]).unwrap().as_deref(),
            Some("Hello")
        );

        let arr_path = dir.join("pomehle_test_arr.plist");
        plist::Value::Array(vec![plist::Value::String("Item1".into())])
            .to_file_xml(&arr_path)
            .expect("write xml plist");
        let arr_path_obj = objc
            .alloc_string(&mut mem, arr_path.to_str().unwrap())
            .unwrap();
        let arr = objc
            .call_native(
                NativeMethod::ArrayWithContentsOfFile,
                &mut mem,
                array_class,
                array_class,
                true,
                &[arr_path_obj],
            )
            .unwrap();
        assert_eq!(objc.array_objects(arr).unwrap().len(), 1);

        let _ = std::fs::remove_file(&dict_path);
        let _ = std::fs::remove_file(&arr_path);
    }

    #[test]
    fn image_without_objc_classlist_loads_zero_classes() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).expect("runtime");
        let image = LoadedImage64 {
            name: "NoClasses".into(),
            filetype: 6,
            base_address: 0,
            entry_point: 0,
            stack_size: 0,
            initial_sp: None,
            all_segments: Vec::new(),
            segments: Vec::new(),
            dylibs: Vec::new(),
            sections: Vec::new(),
            dyld_info: None,
            chained_fixups: None,
        };
        assert_eq!(objc.load_image(&image, &mem).unwrap(), 0);
    }

    #[test]
    fn user_defaults_bool_integer_and_float_for_key_read_registered_and_set_values() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).expect("runtime");
        for name in [
            "NSObject",
            "NSString",
            "NSNumber",
            "NSDictionary",
            "NSUserDefaults",
        ] {
            let _ = objc.stub_class(name).unwrap();
        }
        let defaults_cls = objc.class_address("NSUserDefaults").unwrap();
        let defaults = objc
            .call_native(
                NativeMethod::DefaultsStandard,
                &mut mem,
                defaults_cls,
                defaults_cls,
                true,
                &[],
            )
            .unwrap();
        let k_sound = objc.alloc_string(&mut mem, "soundEnabled").unwrap();
        let k_level = objc.alloc_string(&mut mem, "difficulty").unwrap();
        let k_vol = objc.alloc_string(&mut mem, "musicVolume").unwrap();

        // Missing keys default to 0 / 0.0.
        assert_eq!(
            objc.call_native(
                NativeMethod::DefaultsBool,
                &mut mem,
                defaults,
                defaults_cls,
                false,
                &[k_sound]
            )
            .unwrap(),
            0
        );
        assert_eq!(
            objc.call_native(
                NativeMethod::DefaultsInteger,
                &mut mem,
                defaults,
                defaults_cls,
                false,
                &[k_level]
            )
            .unwrap(),
            0
        );

        // Register defaults via dictionary (like Fieldrunners audio settings).
        let reg = objc.alloc_dictionary(&mut mem).unwrap();
        let yes_num = objc.alloc_number(&mut mem, 1).unwrap();
        let level_num = objc.alloc_number(&mut mem, 3).unwrap();
        let vol_num = objc.alloc_number_float(&mut mem, 0.75).unwrap();
        objc.dict_set(&mut mem, reg, k_sound, yes_num);
        objc.dict_set(&mut mem, reg, k_level, level_num);
        objc.dict_set(&mut mem, reg, k_vol, vol_num);
        objc.call_native(
            NativeMethod::DefaultsRegister,
            &mut mem,
            defaults,
            defaults_cls,
            false,
            &[reg],
        )
        .unwrap();

        assert_eq!(
            objc.call_native(
                NativeMethod::DefaultsBool,
                &mut mem,
                defaults,
                defaults_cls,
                false,
                &[k_sound]
            )
            .unwrap(),
            1
        );
        assert_eq!(
            objc.call_native(
                NativeMethod::DefaultsInteger,
                &mut mem,
                defaults,
                defaults_cls,
                false,
                &[k_level]
            )
            .unwrap(),
            3
        );
        assert!((defaults_double(&objc, &mem, defaults, k_vol).unwrap() - 0.75).abs() < 1e-6);
    }

    #[test]
    fn nsdata_write_to_file_and_remove_item_roundtrip() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).expect("runtime");
        for name in ["NSString", "NSData", "NSMutableData", "NSFileManager"] {
            let _ = objc.stub_class(name).unwrap();
        }
        let dir = std::env::temp_dir().join("pomehle_nsdata_write_test");
        let _ = std::fs::create_dir_all(&dir);
        objc.documents_root = Some(dir.clone());
        let file_path = dir.join("test_save.sav");
        let _ = std::fs::remove_file(&file_path);

        let payload = b"FIELDRUNNERS_SAVE_V1".to_vec();
        let data = objc.alloc_data(&mut mem, payload.clone()).unwrap();
        let path_obj = objc
            .alloc_string(&mut mem, file_path.to_str().unwrap())
            .unwrap();
        let data_cls = objc.class_address("NSData").unwrap();
        let fm_cls = objc.class_address("NSFileManager").unwrap();

        assert_eq!(
            objc.call_native(
                NativeMethod::DataWriteToFile,
                &mut mem,
                data,
                data_cls,
                false,
                &[path_obj, 1],
            )
            .unwrap(),
            1
        );
        assert_eq!(std::fs::read(&file_path).unwrap(), payload);

        assert_eq!(
            objc.call_native(
                NativeMethod::FileRemoveItem,
                &mut mem,
                fm_cls,
                fm_cls,
                false,
                &[path_obj, 0],
            )
            .unwrap(),
            1
        );
        assert!(!file_path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nsfilemanager_access_checks_and_exists_is_directory() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).expect("runtime");
        for name in ["NSString", "NSFileManager"] {
            let _ = objc.stub_class(name).unwrap();
        }
        let dir = std::env::temp_dir().join("pomehle_nsfm_access_test");
        let _ = std::fs::create_dir_all(&dir);
        let file_path = dir.join("savedata.dat");
        std::fs::write(&file_path, b"test").unwrap();
        let missing_path = dir.join("missing.dat");
        let _ = std::fs::remove_file(&missing_path);

        let fm_cls = objc.class_address("NSFileManager").unwrap();
        let fm = objc
            .call_native(
                NativeMethod::FileManager,
                &mut mem,
                fm_cls,
                fm_cls,
                true,
                &[],
            )
            .unwrap();
        let file_str = objc
            .alloc_string(&mut mem, file_path.to_str().unwrap())
            .unwrap();
        let dir_str = objc.alloc_string(&mut mem, dir.to_str().unwrap()).unwrap();
        let missing_str = objc
            .alloc_string(&mut mem, missing_path.to_str().unwrap())
            .unwrap();
        let is_dir_ptr = objc.alloc(8, 8).unwrap();

        assert_eq!(
            objc.call_native(
                NativeMethod::FileExistsIsDirectory,
                &mut mem,
                fm,
                fm_cls,
                false,
                &[file_str, is_dir_ptr],
            )
            .unwrap(),
            1
        );
        assert_eq!(mem.read_bytes(is_dir_ptr, 1).unwrap()[0], 0);
        assert_eq!(
            objc.call_native(
                NativeMethod::FileExistsIsDirectory,
                &mut mem,
                fm,
                fm_cls,
                false,
                &[dir_str, is_dir_ptr],
            )
            .unwrap(),
            1
        );
        assert_eq!(mem.read_bytes(is_dir_ptr, 1).unwrap()[0], 1);

        for method in [
            NativeMethod::FileIsReadable,
            NativeMethod::FileIsWritable,
            NativeMethod::FileIsDeletable,
        ] {
            assert_eq!(
                objc.call_native(method, &mut mem, fm, fm_cls, false, &[file_str])
                    .unwrap(),
                1
            );
            assert_eq!(
                objc.call_native(method, &mut mem, fm, fm_cls, false, &[missing_str])
                    .unwrap(),
                0
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ns_string_utf16_length_substring_and_mutable_range_ops() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).expect("runtime");
        let ns_string_cls = objc.stub_class("NSString").unwrap();
        let mut_string_cls = objc.stub_class("NSMutableString").unwrap();

        // CJK BMP characters: 4 UTF-16 code units (not 12 UTF-8 bytes).
        let cjk = objc.alloc_string(&mut mem, "大大方方").unwrap();
        assert_eq!(
            objc.call_native(
                NativeMethod::StringLength,
                &mut mem,
                cjk,
                ns_string_cls,
                false,
                &[],
            )
            .unwrap(),
            4
        );

        // Mutable copy must allocate a fresh NSMutableString without aliasing
        // the immutable string cache.
        let copy = objc
            .call_native(
                NativeMethod::StringMutableCopy,
                &mut mem,
                cjk,
                ns_string_cls,
                false,
                &[],
            )
            .unwrap();
        assert_ne!(copy, cjk);
        let rep = objc.alloc_string(&mut mem, "小").unwrap();
        objc.call_native(
            NativeMethod::StringReplaceCharactersInRange,
            &mut mem,
            copy,
            mut_string_cls,
            false,
            &[1, 2, rep],
        )
        .unwrap();
        assert_eq!(
            objc.read_string_object(&mem, copy).unwrap().as_deref(),
            Some("大小方")
        );
        assert_eq!(
            objc.read_string_object(&mem, cjk).unwrap().as_deref(),
            Some("大大方方")
        );

        objc.call_native(
            NativeMethod::StringDeleteCharactersInRange,
            &mut mem,
            copy,
            mut_string_cls,
            false,
            &[2, 1],
        )
        .unwrap();
        assert_eq!(
            objc.read_string_object(&mem, copy).unwrap().as_deref(),
            Some("大小")
        );

        // Supplementary scalar (surrogate pair = 2 UTF-16 code units):
        // "A😀B" has UTF-16 indices 0:'A', 1..3:'😀', 3:'B'.
        let emoji = objc.alloc_string(&mut mem, "A😀B").unwrap();
        assert_eq!(
            objc.call_native(
                NativeMethod::StringLength,
                &mut mem,
                emoji,
                ns_string_cls,
                false,
                &[],
            )
            .unwrap(),
            4
        );
        let to_3 = objc
            .call_native(
                NativeMethod::StringSubstringToIndex,
                &mut mem,
                emoji,
                ns_string_cls,
                false,
                &[3],
            )
            .unwrap();
        assert_eq!(
            objc.read_string_object(&mem, to_3).unwrap().as_deref(),
            Some("A😀")
        );
        let from_3 = objc
            .call_native(
                NativeMethod::StringSubstringFromIndex,
                &mut mem,
                emoji,
                ns_string_cls,
                false,
                &[3],
            )
            .unwrap();
        assert_eq!(
            objc.read_string_object(&mem, from_3).unwrap().as_deref(),
            Some("B")
        );
        let mid = objc
            .call_native(
                NativeMethod::StringSubstringWithRange,
                &mut mem,
                emoji,
                ns_string_cls,
                false,
                &[1, 2],
            )
            .unwrap();
        assert_eq!(
            objc.read_string_object(&mem, mid).unwrap().as_deref(),
            Some("😀")
        );

        // `insertString:atIndex:` uses UTF-16 offsets too.
        let mut_emoji = objc
            .call_native(
                NativeMethod::StringMutableCopy,
                &mut mem,
                emoji,
                ns_string_cls,
                false,
                &[],
            )
            .unwrap();
        let ex = objc.alloc_string(&mut mem, "!").unwrap();
        objc.call_native(
            NativeMethod::StringInsertAt,
            &mut mem,
            mut_emoji,
            mut_string_cls,
            false,
            &[ex, 3],
        )
        .unwrap();
        assert_eq!(
            objc.read_string_object(&mem, mut_emoji).unwrap().as_deref(),
            Some("A😀!B")
        );

        // `+[NSString stringWithCharacters:length:]` decodes UTF-16LE buffer.
        let units: Vec<u16> = "猎人".encode_utf16().collect();
        let buf_ptr = 0x2000_0000;
        mem.map_zeroed_range(buf_ptr, 0x1000).unwrap();
        let raw: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        mem.write_bytes(buf_ptr, &raw).unwrap();
        let from_chars = objc
            .call_native(
                NativeMethod::StringWithCharactersLength,
                &mut mem,
                ns_string_cls,
                ns_string_cls,
                true,
                &[buf_ptr, units.len() as u64],
            )
            .unwrap();
        assert_eq!(
            objc.read_string_object(&mem, from_chars)
                .unwrap()
                .as_deref(),
            Some("猎人")
        );
    }

    #[test]
    fn ui_text_view_and_alert_view_subclasses_inherit_builtins() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).expect("runtime");
        for name in [
            "NSString",
            "UIResponder",
            "UIView",
            "UIScrollView",
            "UITextView",
            "UIAlertView",
        ] {
            let _ = objc.stub_class(name).unwrap();
        }

        let tv_sub = objc
            .register_hle_class("hxTextView", Some("UITextView"))
            .unwrap();
        let tv = objc.alloc_for_class(&mut mem, tv_sub).unwrap();
        assert!(objc.is_text_view_instance(&mem, tv));
        assert!(objc.is_text_input_instance(&mem, tv));

        // Default `isSecureTextEntry` must be NO, then track `setSecureTextEntry:`.
        assert_eq!(
            objc.call_native(
                NativeMethod::TextFieldGetSecure,
                &mut mem,
                tv,
                tv_sub,
                false,
                &[],
            )
            .unwrap(),
            0
        );
        objc.call_native(
            NativeMethod::TextFieldSetSecure,
            &mut mem,
            tv,
            tv_sub,
            false,
            &[1],
        )
        .unwrap();
        assert_eq!(
            objc.call_native(
                NativeMethod::TextFieldGetSecure,
                &mut mem,
                tv,
                tv_sub,
                false,
                &[],
            )
            .unwrap(),
            1
        );

        let name = objc.alloc_string(&mut mem, "猎人").unwrap();
        objc.call_native(
            NativeMethod::TextFieldSetText,
            &mut mem,
            tv,
            tv_sub,
            false,
            &[name],
        )
        .unwrap();
        assert_eq!(objc.text_field_text(tv), "猎人");

        let alert_sub = objc
            .register_hle_class("UIFlipAlertView", Some("UIAlertView"))
            .unwrap();
        let alert = objc.alloc_for_class(&mut mem, alert_sub).unwrap();
        assert!(objc.is_alert_view_instance(&mem, alert));
    }

    #[test]
    fn avfoundation_data_symbols_and_uiview_visibility_tracking() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).expect("runtime");
        for (name, parent) in [
            ("NSObject", None),
            ("NSString", Some("NSObject")),
            ("NSArray", Some("NSObject")),
            ("NSDictionary", Some("NSObject")),
            ("UIResponder", Some("NSObject")),
            ("UIView", Some("UIResponder")),
            ("CAEAGLLayer", Some("NSObject")),
        ] {
            let _ = objc.register_hle_class(name, parent);
        }
        objc.prepare_deep_data_symbols(&mut mem).unwrap();

        let end_slot = objc
            .resolve_symbol("_AVPlayerItemDidPlayToEndTimeNotification")
            .unwrap();
        let end_str = mem.read_u64(end_slot).unwrap();
        assert_eq!(
            objc.read_string_object(&mem, end_str).unwrap().as_deref(),
            Some("AVPlayerItemDidPlayToEndTimeNotification")
        );

        let gravity_slot = objc
            .resolve_symbol("_AVLayerVideoGravityResizeAspect")
            .unwrap();
        let gravity_str = mem.read_u64(gravity_slot).unwrap();
        assert_eq!(
            objc.read_string_object(&mem, gravity_str)
                .unwrap()
                .as_deref(),
            Some("AVLayerVideoGravityResizeAspect")
        );

        let cm_zero = objc.resolve_symbol("_kCMTimeZero").unwrap();
        let cm_bytes = mem.read_bytes(cm_zero, 24).unwrap();
        assert_eq!(i64::from_le_bytes(cm_bytes[0..8].try_into().unwrap()), 0);
        assert_eq!(i32::from_le_bytes(cm_bytes[8..12].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(cm_bytes[12..16].try_into().unwrap()), 1);
        assert_eq!(i64::from_le_bytes(cm_bytes[16..24].try_into().unwrap()), 0);

        let view_cls = objc.class_address("UIView").unwrap();
        let parent = objc.alloc_for_class(&mut mem, view_cls).unwrap();
        let child = objc.alloc_for_class(&mut mem, view_cls).unwrap();
        assert_eq!(objc.view_superview(child), None);
        assert_eq!(objc.view_alpha(child), 1.0);
        assert!(!objc.is_view_hidden(child));

        objc.call_native(
            NativeMethod::AddSubview,
            &mut mem,
            parent,
            view_cls,
            false,
            &[child],
        )
        .unwrap();
        assert_eq!(objc.view_superview(child), Some(parent));

        objc.set_view_alpha(child, 0.25);
        assert!((objc.view_alpha(child) - 0.25).abs() < 1e-9);

        objc.call_native(
            NativeMethod::RemoveFromSuperview,
            &mut mem,
            child,
            view_cls,
            false,
            &[],
        )
        .unwrap();
        assert_eq!(objc.view_superview(child), None);

        let default_layer_cls = objc
            .call_native(
                NativeMethod::LayerClass,
                &mut mem,
                view_cls,
                view_cls,
                true,
                &[],
            )
            .unwrap();
        assert_eq!(objc.class_name_at(default_layer_cls), Some("CAEAGLLayer"));
    }

    #[test]
    fn display_link_respects_frame_interval_and_preferred_fps() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).expect("runtime");
        for (name, parent) in [("NSObject", None), ("CADisplayLink", Some("NSObject"))] {
            let _ = objc.register_hle_class(name, parent);
        }
        let dl_cls = objc.class_address("CADisplayLink").unwrap();
        let link = objc
            .call_native(
                NativeMethod::DisplayLinkCreate,
                &mut mem,
                dl_cls,
                dl_cls,
                true,
                &[0x1111, 0x2222],
            )
            .unwrap();
        objc.call_native(
            NativeMethod::DisplayLinkAddToRunLoop,
            &mut mem,
            link,
            dl_cls,
            false,
            &[0, 0],
        )
        .unwrap();
        // MHP2G sets frameInterval = 2 (30 FPS).
        objc.call_native(
            NativeMethod::DisplayLinkSetFrameInterval,
            &mut mem,
            link,
            dl_cls,
            false,
            &[2],
        )
        .unwrap();
        assert_eq!(
            objc.call_native(
                NativeMethod::DisplayLinkFrameInterval,
                &mut mem,
                link,
                dl_cls,
                false,
                &[],
            )
            .unwrap(),
            2
        );
        assert!((objc.display_link_duration(link) - (1.0 / 30.0)).abs() < 1e-6);

        let fires: Vec<usize> = (0..6).map(|_| objc.due_display_links().len()).collect();
        assert_eq!(fires, vec![1, 0, 1, 0, 1, 0]);

        // preferredFramesPerSecond overrides frameInterval when > 0.
        objc.call_native(
            NativeMethod::DisplayLinkSetPreferredFps,
            &mut mem,
            link,
            dl_cls,
            false,
            &[60],
        )
        .unwrap();
        assert!((objc.display_link_duration(link) - (1.0 / 60.0)).abs() < 1e-6);
        let fires60: Vec<usize> = (0..4).map(|_| objc.due_display_links().len()).collect();
        assert_eq!(fires60, vec![1, 1, 1, 1]);
    }

    #[test]
    fn touch_tracks_previous_location_across_moves() {
        let mut mem = Mem64::new();
        let mut objc = Objc64Runtime::new(&mut mem).expect("runtime");
        for (name, parent) in [("NSObject", None), ("UITouch", Some("NSObject"))] {
            let _ = objc.register_hle_class(name, parent);
        }
        let touch = objc.alloc_touch(&mut mem, 0x3333, (10.0, 20.0), 0).unwrap();
        assert_eq!(objc.touch_location(touch), Some((10.0, 20.0)));
        assert_eq!(objc.touch_previous_location(touch), Some((10.0, 20.0)));
        objc.update_touch(touch, (35.0, 45.0), 1);
        assert_eq!(objc.touch_location(touch), Some((35.0, 45.0)));
        assert_eq!(objc.touch_previous_location(touch), Some((10.0, 20.0)));
    }
}

fn utf16_slice(text: &str, start: usize, len: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let start = start.min(units.len());
    let end = start.saturating_add(len).min(units.len());
    String::from_utf16_lossy(&units[start..end])
}

fn utf16_splice(text: &str, start: usize, len: usize, replacement: &str) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let start = start.min(units.len());
    let end = start.saturating_add(len).min(units.len());
    let mut out = Vec::with_capacity(units.len().saturating_sub(end - start) + replacement.len());
    out.extend_from_slice(&units[..start]);
    out.extend(replacement.encode_utf16());
    out.extend_from_slice(&units[end..]);
    String::from_utf16_lossy(&out)
}
