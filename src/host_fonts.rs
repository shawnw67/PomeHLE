/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Host font interface.
//!
//! PomeHLE does not ship any fonts of its own. Every glyph it draws comes
//! either from a font the *app* provides (an IPA/`.app` resource or a
//! `CGFont` created from a data provider — see [crate::font::Font::from_vec])
//! or from a font the *host operating system* already has installed.
//!
//! This module is the single place that asks the host which font should be
//! used for a piece of text. It deliberately keeps everything the host
//! matcher returned:
//!
//! * the matched text range (how much of the request this font covers),
//! * the actual font file path,
//! * the TTC/OTC face index inside that file,
//! * the variable-font axis coordinates (tag + value),
//! * the weight/italic/locale the host reported for the match.
//!
//! Platform providers:
//!
//! * Android 10 / API 29+: the NDK `AFontMatcher` (`android/font_matcher.h`).
//!   This is the same matcher the platform itself uses, so it honours the
//!   requested family, weight, italic style and language tags, and it returns
//!   the file, collection index and variation axes. PomeHLE's `minSdk` is 29,
//!   so no older Android needs to be supported; nothing here raises `minSdk`
//!   and nothing falls back to a bundled font.
//! * macOS: Core Text (`CTFontCreateForString` cascade lookup on a
//!   family/style/language-tagged base font), with the file URL, PostScript
//!   name, variation coordinates and collection index derived from the
//!   matched font.
//! * Other desktops: the fonts the OS exposes in its own font directories,
//!   matched by Unicode coverage plus family/style scoring.
//!
//! No provider hardcodes a vendor font family (e.g. "OPPO Sans") or a
//! `/system/fonts` file name. When the host has no font for some character,
//! the shared loop below keeps asking the host for the *remaining* text and,
//! if no font covers a character at all, lets it fall through to the normal
//! missing-glyph (`.notdef`) path — it never panics, never downloads
//! anything and never hides a fallback font of its own.

use crate::font::Font;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Mutex, OnceLock};

type FontCacheKey = (String, u32, Vec<(u32, u32)>);
type ResolveCacheKey = (GenericFamily, FontStyle, Vec<String>, String);
type FaceStyle = (u16, bool, Vec<(u32, f32, f32)>);

/// The generic family the guest asked for. These map onto whatever the host
/// considers its default for that role; they are not brand names.
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug)]
pub enum GenericFamily {
    Sans,
    Serif,
    Mono,
}

/// Requested style. `weight` is the CSS/OpenType scale (400 = regular,
/// 700 = bold).
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug)]
pub struct FontStyle {
    pub weight: u16,
    pub italic: bool,
}

impl FontStyle {
    pub const REGULAR: FontStyle = FontStyle {
        weight: 400,
        italic: false,
    };
    pub const BOLD: FontStyle = FontStyle {
        weight: 700,
        italic: false,
    };
    pub const ITALIC: FontStyle = FontStyle {
        weight: 400,
        italic: true,
    };
    pub const BOLD_ITALIC: FontStyle = FontStyle {
        weight: 700,
        italic: true,
    };
}

/// A request to the host: which font should draw `text`?
#[derive(Clone, Debug)]
pub struct HostFontRequest {
    pub family: GenericFamily,
    pub style: FontStyle,
    /// BCP-47 language tags, most preferred first. May be empty.
    pub language_tags: Vec<String>,
    pub text: String,
}

/// Everything the host told us about one matched font.
#[derive(Clone, Debug, PartialEq)]
pub struct HostFontMatch {
    /// Absolute path of the font file on the host.
    pub path: String,
    /// Face index inside a `.ttc`/`.otc` collection (0 for plain files).
    pub index: u32,
    /// Variable-font axis coordinates (OpenType tag, value).
    pub axes: Vec<(u32, f32)>,
    pub weight: u16,
    pub italic: bool,
    pub locale: Option<String>,
    pub family_name: Option<String>,
    pub post_script_name: Option<String>,
}

impl HostFontMatch {
    fn key(&self) -> (String, u32, Vec<(u32, u32)>) {
        let mut axes: Vec<(u32, u32)> = self
            .axes
            .iter()
            .map(|&(tag, value)| (tag, value.to_bits()))
            .collect();
        axes.sort_unstable();
        (self.path.clone(), self.index, axes)
    }

    /// Human-readable description, for logs and for the evidence files.
    pub fn describe(&self) -> String {
        let axes = if self.axes.is_empty() {
            String::from("axes=none")
        } else {
            let axes: Vec<String> = self
                .axes
                .iter()
                .map(|&(tag, value)| format!("{}={}", tag_to_string(tag), value))
                .collect();
            format!("axes={}", axes.join(","))
        };
        format!(
            "{}#{index} ({family}{ps}, {axes}, weight={weight}, italic={italic}{locale})",
            self.path,
            index = self.index,
            family = self.family_name.as_deref().unwrap_or("?"),
            ps = match &self.post_script_name {
                Some(name) => format!(", ps={name}"),
                None => String::new(),
            },
            axes = axes,
            weight = self.weight,
            italic = self.italic,
            locale = match &self.locale {
                Some(locale) => format!(", locale={locale}"),
                None => String::new(),
            },
        )
    }
}

pub fn tag_to_string(tag: u32) -> String {
    let bytes = tag.to_be_bytes();
    bytes
        .iter()
        .map(|&b| if b.is_ascii_graphic() { b as char } else { '?' })
        .collect()
}

/// One contiguous piece of the requested text plus the font that draws it.
#[derive(Clone)]
pub struct HostFontRun {
    /// Byte range of `HostFontRequest::text` covered by this run.
    pub byte_range: Range<usize>,
    pub matched: HostFontMatch,
    pub font: Font,
}

// ---------------------------------------------------------------------------
// Font loading (shared by all providers)
// ---------------------------------------------------------------------------

/// Font file bytes, leaked once per path so that [rusttype] can hand out
/// `&'static` faces we can set variation coordinates on before sharing them.
/// Fonts are cached for the process lifetime anyway, so this does not grow
/// without bound.
fn font_bytes(path: &str) -> Result<&'static [u8], String> {
    static BYTES: OnceLock<Mutex<HashMap<String, &'static [u8]>>> = OnceLock::new();
    let cache = BYTES.get_or_init(|| Mutex::new(HashMap::new()));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bytes) = guard.get(path) {
            return Ok(bytes);
        }
    }
    let bytes = std::fs::read(path).map_err(|e| format!("could not read font file {path}: {e}"))?;
    let leaked: &'static [u8] = Box::leak(bytes.into_boxed_slice());
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    let entry = *guard.entry(path.to_string()).or_insert(leaked);
    Ok(entry)
}

/// Load a matched host font, applying its collection index and variation
/// axes. Results are cached, so repeated matches of the same font are cheap.
pub fn load_font(matched: &HostFontMatch) -> Result<Font, String> {
    static FONTS: OnceLock<Mutex<HashMap<FontCacheKey, Font>>> = OnceLock::new();
    let cache = FONTS.get_or_init(|| Mutex::new(HashMap::new()));
    let key = matched.key();
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(font) = guard.get(&key) {
            return Ok(font.clone());
        }
    }
    let bytes = font_bytes(&matched.path)?;
    let font = Font::from_host_bytes(bytes, matched.index, &matched.axes).map_err(|e| {
        format!(
            "could not parse font {}#{}: {e}",
            matched.path, matched.index
        )
    })?;
    loaded_paths()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(matched.path.clone());
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.entry(key).or_insert_with(|| font.clone());
    Ok(entry.clone())
}

/// Number of leading UTF-16 units of `units` that `font` has glyphs for.
/// Never splits a surrogate pair.
/// The length of the leading run of `units` the font can actually *draw* (a
/// glyph with an outline, or a character that needs no outline).
fn drawable_units(font: &Font, units: &[u16]) -> usize {
    let mut drawable = 0;
    let mut iter = units.iter().copied().peekable();
    while let Some(unit) = iter.next() {
        let (c, consumed) = if (0xd800..=0xdbff).contains(&unit) {
            match iter.peek().copied() {
                Some(low) if (0xdc00..=0xdfff).contains(&low) => {
                    iter.next();
                    let c = char::from_u32(
                        0x10000 + ((unit as u32 - 0xd800) << 10) + (low as u32 - 0xdc00),
                    );
                    (c, 2)
                }
                _ => (None, 1),
            }
        } else {
            (char::from_u32(unit as u32), 1)
        };
        match c {
            Some(c) if c.is_control() || font.can_draw(c) => drawable += consumed,
            _ => break,
        }
    }
    drawable
}

fn covered_units(font: &Font, units: &[u16]) -> usize {
    let mut covered = 0;
    let mut iter = units.iter().copied().peekable();
    while let Some(unit) = iter.next() {
        let (c, consumed) = if (0xd800..=0xdbff).contains(&unit) {
            match iter.peek().copied() {
                Some(low) if (0xdc00..=0xdfff).contains(&low) => {
                    iter.next();
                    let c = char::from_u32(
                        0x10000 + ((unit as u32 - 0xd800) << 10) + (low as u32 - 0xdc00),
                    );
                    (c, 2)
                }
                // Lone surrogate: no glyph can exist for it.
                _ => (None, 1),
            }
        } else {
            (char::from_u32(unit as u32), 1)
        };
        match c {
            Some(c) if c.is_control() || font.has_glyph(c) => covered += consumed,
            _ => break,
        }
    }
    covered
}

/// Byte offsets of every UTF-16 unit of `text`, plus one past the end.
fn unit_byte_offsets(text: &str) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(text.len() + 1);
    let mut offset = 0;
    for c in text.chars() {
        // One entry per UTF-16 code unit: a supplementary character occupies
        // two units and both must resolve to the start of the same UTF-8
        // character, so indexing by a unit offset can never go past the end
        // or land inside a multi-byte sequence.
        let units = c.len_utf16();
        for _ in 0..units {
            offsets.push(offset);
        }
        offset += c.len_utf8();
    }
    offsets.push(text.len());
    debug_assert_eq!(offsets.len(), text.encode_utf16().count() + 1);
    offsets
}

// ---------------------------------------------------------------------------
// Shared resolution loop
// ---------------------------------------------------------------------------

/// Ask the host which font(s) should draw `request.text`.
///
/// The host matcher is queried repeatedly for the text that is still not
/// covered, so a host with several fonts for different scripts produces
/// several runs. Characters no host font can draw are left to the caller's
/// normal missing-glyph handling.
pub fn resolve_runs(request: &HostFontRequest) -> Vec<HostFontRun> {
    if request.text.is_empty() {
        return Vec::new();
    }
    // The guest asks for the same text over and over (every frame of a menu,
    // every measurement of a label), so resolved runs are memoised. The cache
    // is bounded and simply cleared when full: correctness never depends on
    // it, it only avoids re-entering the host matcher.
    static CACHE: OnceLock<Mutex<HashMap<ResolveCacheKey, Vec<HostFontRun>>>> = OnceLock::new();
    const MAX_ENTRIES: usize = 512;
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (
        request.family,
        request.style,
        request.language_tags.clone(),
        request.text.clone(),
    );
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(runs) = guard.get(&key) {
            return runs.clone();
        }
    }
    let runs = resolve_runs_uncached(request);
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= MAX_ENTRIES {
        guard.clear();
    }
    guard.insert(key, runs.clone());
    runs
}

/// Whether `path` is a host font file PomeHLE has actually loaded. The guest
/// filesystem uses this to serve requests for a font file URL (e.g. from a
/// `CTFontDescriptor`) straight from the host, without exposing anything
/// else on the host filesystem.
pub fn is_loaded_host_font(path: &str) -> bool {
    loaded_paths()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(path)
}

fn loaded_paths() -> &'static Mutex<std::collections::HashSet<String>> {
    static PATHS: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    PATHS.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

fn resolve_runs_uncached(request: &HostFontRequest) -> Vec<HostFontRun> {
    let units: Vec<u16> = request.text.encode_utf16().collect();
    let byte_offsets = unit_byte_offsets(&request.text);

    let mut runs: Vec<HostFontRun> = Vec::new();
    let mut pos = 0usize;
    let mut iterations = 0;
    // A host font that cannot draw the text at all must not spin forever.
    const MAX_ITERATIONS: usize = 64;

    while pos < units.len() && iterations < MAX_ITERATIONS {
        iterations += 1;
        // Never start a run in the middle of a surrogate pair.
        if pos > 0
            && (0xdc00..=0xdfff).contains(&units[pos])
            && (0xd800..=0xdbff).contains(&units[pos - 1])
        {
            pos -= 1;
        }
        let Some((matched, hint)) = platform_match(request, &units[pos..]) else {
            log!(
                "host font: no match for remaining text ({} UTF-16 units, family={:?}, style={:?}, lang={:?})",
                units.len() - pos,
                request.family,
                request.style,
                request.language_tags
            );
            break;
        };
        let font = match load_font(&matched) {
            Ok(font) => font,
            Err(error) => {
                log!("host font: {error}");
                // Skip this font's claimed run; the next iteration asks the
                // host again for the text after it.
                let skip = hint.clamp(1, units.len() - pos);
                pos += skip;
                continue;
            }
        };
        // A face whose glyphs have no outlines would draw nothing at all, so
        // it must not be claimed for this run.
        let drawable = font_bytes(&matched.path)
            .map(|bytes| face_can_draw(bytes, matched.index, &request.text[byte_offsets[pos]..]))
            .unwrap_or(false);
        if !drawable {
            log!(
                "host font: {} has no usable outlines for this text; asking the host for another font",
                matched.describe()
            );
            pos += 1;
            continue;
        }
        // A unit only counts as covered when the font can really draw it.
        let covered = covered_units(&font, &units[pos..]).min(drawable_units(&font, &units[pos..]));
        let covered = if covered == 0 {
            log!(
                "host font: {} covers none of the remaining text; leaving it to the missing-glyph path",
                matched.describe()
            );
            1
        } else {
            covered.min(units.len() - pos).max(1)
        };
        let mut end = pos + covered;
        // Don't cut a surrogate pair in half.
        if end < units.len()
            && (0xdc00..=0xdfff).contains(&units[end])
            && (0xd800..=0xdbff).contains(&units[end - 1])
        {
            end += 1;
        }
        log_first_match(&matched, covered, units.len() - pos);
        runs.push(HostFontRun {
            byte_range: byte_offsets[pos]..byte_offsets[end],
            matched,
            font,
        });
        pos = end;
    }

    if pos < units.len() && iterations >= MAX_ITERATIONS {
        log!(
            "host font: gave up after {MAX_ITERATIONS} matches with {} UTF-16 units left",
            units.len() - pos
        );
    }
    runs
}

/// Log each newly seen host font once (with its collection index and axes),
/// so a log file records exactly which fonts were hit.
fn log_first_match(matched: &HostFontMatch, covered: usize, remaining: usize) {
    static SEEN: OnceLock<Mutex<HashMap<(String, u32), ()>>> = OnceLock::new();
    let seen = SEEN.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = seen.lock().unwrap_or_else(|e| e.into_inner());
    let key = (matched.path.clone(), matched.index);
    if guard.insert(key, ()).is_none() {
        log!("host font: using {}", matched.describe());
    }
    log_dbg!(
        "host font: match {} covers {}/{} UTF-16 units",
        matched.describe(),
        covered,
        remaining
    );
}

/// The host's default font for a family/style/language, without any text
/// requirement. Used for the primary face of a `UIFont`/`CTFont`.
pub fn primary_font(
    family: GenericFamily,
    style: FontStyle,
    language_tags: &[String],
) -> Option<(Font, HostFontMatch)> {
    let sample = sample_text_for(language_tags);
    let request = HostFontRequest {
        family,
        style,
        language_tags: language_tags.to_vec(),
        text: sample.to_string(),
    };
    let run = resolve_runs(&request).into_iter().next()?;
    Some((run.font, run.matched))
}

/// A short sample string used to ask the host for its default font.
fn sample_text_for(language_tags: &[String]) -> &'static str {
    let first = language_tags.first().map(String::as_str).unwrap_or("");
    if first.starts_with("ja") {
        "あ"
    } else if first.starts_with("zh") {
        "中"
    } else {
        "A"
    }
}

/// Whether the host can probably display all of `text`. Used by the app
/// picker to skip names it could not render.
pub fn can_display(text: &str, language_tags: &[String]) -> bool {
    if text.is_empty() {
        return true;
    }
    let request = HostFontRequest {
        family: GenericFamily::Sans,
        style: FontStyle::REGULAR,
        language_tags: language_tags.to_vec(),
        text: text.to_string(),
    };
    let runs = resolve_runs(&request);
    if runs.is_empty() {
        return false;
    }
    // Every non-control character must be inside some run *and* have a glyph.
    let mut covered = vec![false; text.len()];
    for run in &runs {
        for index in run.byte_range.clone() {
            if index < covered.len() {
                covered[index] = true;
            }
        }
    }
    text.char_indices().all(|(index, c)| {
        c.is_whitespace() || c.is_control() || (covered.get(index).copied().unwrap_or(false))
    })
}

/// Whether a host font interface is available at all on this platform.
#[allow(dead_code)]
pub fn is_available() -> bool {
    platform_is_available()
}

// ---------------------------------------------------------------------------
// Text language detection (shared, guest-facing)
// ---------------------------------------------------------------------------

/// Characters that only exist in simplified Chinese text.
const SIMPLIFIED_ONLY: &str =
    "们这国说时会来过还没对开关见长门问间东车书马鸟鱼龙龟个为产业发后里学实点爱乐买卖东只从众";
/// Characters that only exist in traditional Chinese text.
const TRADITIONAL_ONLY: &str =
    "們這國說時會來過還沒對開關見長門問間東車書馬鳥魚龍龜個為產業發後裡學實點愛樂買賣東隻從眾";

fn is_kana(c: char) -> bool {
    let c = c as u32;
    (0x3040..=0x30FF).contains(&c) // hiragana, katakana, kana punctuation
        || (0x31F0..=0x31FF).contains(&c) // kana extended
        || (0xFF66..=0xFF9F).contains(&c) // half-width kana
}

fn is_han(c: char) -> bool {
    let c = c as u32;
    (0x3400..=0x4DBF).contains(&c)
        || (0x4E00..=0x9FFF).contains(&c)
        || (0xF900..=0xFAFF).contains(&c)
        || (0x20000..=0x2A6DF).contains(&c)
}

/// Guess the BCP-47 language tag that should drive font selection for
/// `text`.
///
/// The text itself decides first: any kana means Japanese, and distinctly
/// simplified/traditional characters decide between `zh-Hans` and `zh-Hant`.
/// Only when the text is ambiguous (e.g. a Han character that is the same in
/// Japanese and Chinese) do the caller-supplied fallbacks decide, and those
/// must come from the *guest* (the app bundle's declared languages or the
/// guest's locale), never from the host phone's UI language.
pub fn detect_language(text: &str, fallback_tags: &[String]) -> Vec<String> {
    let mut kana = false;
    let mut han = false;
    let mut simplified = 0usize;
    let mut traditional = 0usize;
    for c in text.chars() {
        if is_kana(c) {
            kana = true;
        } else if is_han(c) {
            han = true;
            if SIMPLIFIED_ONLY.contains(c) {
                simplified += 1;
            } else if TRADITIONAL_ONLY.contains(c) {
                traditional += 1;
            }
        }
    }

    if kana {
        // Japanese text: Japanese first, and Han-only fallbacks must not win
        // over it just because the host UI is Chinese.
        return vec!["ja".to_string()];
    }
    if han {
        if traditional > simplified {
            return vec!["zh-Hant".to_string()];
        }
        if simplified > traditional {
            return vec!["zh-Hans".to_string()];
        }
        // Ambiguous Han text: let the guest's own language preference decide.
        let mut tags: Vec<String> = Vec::new();
        for tag in fallback_tags {
            let tag = tag.as_str();
            if tag.starts_with("ja") {
                tags.push("ja".to_string());
            } else if tag.starts_with("zh-Hant")
                || tag.starts_with("zh-TW")
                || tag.starts_with("zh-HK")
            {
                tags.push("zh-Hant".to_string());
            } else if tag.starts_with("zh") {
                tags.push("zh-Hans".to_string());
            }
        }
        if tags.is_empty() {
            // No guest signal: let the host decide, but keep the Han text in
            // the CJK font family rather than assuming a script.
            tags.push("zh-Hans".to_string());
        }
        return tags;
    }
    Vec::new()
}

// ---------------------------------------------------------------------------
// Platform providers
// ---------------------------------------------------------------------------

/// Ask the platform for the best font for `text` (UTF-16). Returns the match
/// and how many leading UTF-16 units the platform believes it covers.
#[cfg(target_os = "android")]
fn platform_match(request: &HostFontRequest, text: &[u16]) -> Option<(HostFontMatch, usize)> {
    // If the platform's matcher only offers a face we cannot draw, fall back
    // to scanning the system font directories for one that can.
    android::match_text(request, text).or_else(|| generic::match_text(request, text))
}

#[cfg(target_os = "macos")]
fn platform_match(request: &HostFontRequest, text: &[u16]) -> Option<(HostFontMatch, usize)> {
    macos::match_text(request, text)
}

#[cfg(not(any(target_os = "android", target_os = "macos")))]
fn platform_match(request: &HostFontRequest, text: &[u16]) -> Option<(HostFontMatch, usize)> {
    generic::match_text(request, text)
}

#[cfg(target_os = "android")]
#[allow(dead_code)]
fn platform_is_available() -> bool {
    android::is_available()
}

#[cfg(target_os = "macos")]
#[allow(dead_code)]
fn platform_is_available() -> bool {
    macos::is_available()
}

#[cfg(not(any(target_os = "android", target_os = "macos")))]
#[allow(dead_code)]
fn platform_is_available() -> bool {
    generic::is_available()
}

/// Number of faces in a font collection (`ttcf`/`otcf` header), 1 otherwise.
pub fn face_count(data: &[u8]) -> u32 {
    if data.len() < 12 || &data[0..4] != b"ttcf" {
        return 1;
    }
    u32::from_be_bytes([data[8], data[9], data[10], data[11]]).max(1)
}

/// Whether any name record of the face is exactly `name`.
///
/// Every name record has to be looked at: the PostScript name of a named
/// instance lives in its own name ID (513, 515, …) rather than in 6, and
/// `names().get(id)` can hand back a localized record. PingFang UI, for
/// instance, keeps `.PingFangUITextTC-Regular` in ID 513 while ID 6 holds
/// `.PingFangUITextTC-Default`, and the first record for an ID is the
/// Traditional Chinese one.
fn face_has_name(data: &[u8], index: u32, name: &str) -> bool {
    let Ok(face) = owned_ttf_parser::Face::from_slice(data, index) else {
        return false;
    };
    face.names()
        .into_iter()
        .any(|record| record.to_string().as_deref() == Some(name))
}

/// Find the collection index whose PostScript name matches `post_script_name`.
pub fn find_face_index(data: &[u8], post_script_name: &str) -> Option<u32> {
    (0..face_count(data)).find(|&index| face_has_name(data, index, post_script_name))
}

/// Find the collection index whose family name matches `family`
/// (case-insensitively), for fonts whose PostScript name is not in the file.
pub fn find_face_index_by_family(data: &[u8], family: &str) -> Option<u32> {
    (0..face_count(data)).find(|&index| {
        let Ok(face) = owned_ttf_parser::Face::from_slice(data, index) else {
            return false;
        };
        face.names().into_iter().any(|record| {
            record
                .to_string()
                .is_some_and(|value| value.eq_ignore_ascii_case(family))
        })
    })
}

/// The family name of a face, for logging and for the generic provider's
/// family scoring. English records are preferred over localized ones.
#[allow(dead_code)]
pub fn face_family_name(data: &[u8], index: u32) -> Option<String> {
    let face = owned_ttf_parser::Face::from_slice(data, index).ok()?;
    let mut fallback = None;
    for id in [
        owned_ttf_parser::name_id::TYPOGRAPHIC_FAMILY,
        owned_ttf_parser::name_id::FAMILY,
    ] {
        for record in face.names() {
            if record.name_id != id {
                continue;
            }
            let Some(value) = record.to_string() else {
                continue;
            };
            if record.language_id == 0x0409 {
                return Some(value);
            }
            if fallback.is_none() {
                fallback = Some(value);
            }
        }
    }
    fallback
}

/// The style a face really has, read from the file rather than from the
/// host's (sometimes unreliable) trait bits: weight, italic flag and the
/// ranges of its variation axes.
fn face_style(data: &[u8], index: u32) -> Option<FaceStyle> {
    let face = owned_ttf_parser::Face::from_slice(data, index).ok()?;
    let axes = face
        .variation_axes()
        .into_iter()
        .map(|axis| (axis.tag.0, axis.min_value, axis.max_value))
        .collect();
    Some((face.weight().to_number(), face.is_italic(), axes))
}

/// Whether the face can actually draw `text`: at least one non-whitespace
/// character must have a glyph *with an outline*.
///
/// Coverage in the cmap is not enough. Core Text happily matches Apple's
/// system fonts (SFNS.ttf), but ttf-parser cannot extract their outlines, so
/// such a face would silently draw nothing. Those faces have to be rejected so
/// that the next system font is used instead.
fn face_can_draw(data: &[u8], index: u32, text: &str) -> bool {
    struct Counter(usize);
    impl owned_ttf_parser::OutlineBuilder for Counter {
        fn move_to(&mut self, _: f32, _: f32) {
            self.0 += 1;
        }
        fn line_to(&mut self, _: f32, _: f32) {
            self.0 += 1;
        }
        fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {
            self.0 += 1;
        }
        fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
            self.0 += 1;
        }
        fn close(&mut self) {}
    }

    let Ok(face) = owned_ttf_parser::Face::from_slice(data, index) else {
        return false;
    };
    let mut checked = 0;
    for c in text.chars() {
        if c.is_whitespace() || c.is_control() {
            continue;
        }
        let Some(glyph) = face.glyph_index(c) else {
            continue;
        };
        let mut counter = Counter(0);
        face.outline_glyph(glyph, &mut counter);
        if counter.0 > 0 {
            return true;
        }
        checked += 1;
        if checked >= 8 {
            break;
        }
    }
    false
}

/// Scripts a face or a text can involve, used to skip faces that cannot
/// possibly cover a text without reading their files.
#[allow(dead_code)]
const SCRIPT_LATIN: u8 = 1;
#[allow(dead_code)]
const SCRIPT_HAN: u8 = 2;
#[allow(dead_code)]
const SCRIPT_KANA: u8 = 4;
#[allow(dead_code)]
const SCRIPT_HANGUL: u8 = 8;
#[allow(dead_code)]
const SCRIPT_CYRILLIC: u8 = 16;
#[allow(dead_code)]
const SCRIPT_OTHER: u8 = 32;

fn script_of_char(c: char) -> u8 {
    match c {
        'A' | 'a' | '1' => SCRIPT_LATIN,
        '中' => SCRIPT_HAN,
        'あ' => SCRIPT_KANA,
        '한' => SCRIPT_HANGUL,
        'Я' => SCRIPT_CYRILLIC,
        _ => 0,
    }
}

/// The scripts `text` needs (probe characters), and whether it contains
/// characters no probe covers.
#[allow(dead_code)]
fn script_mask_for_text(text: &str) -> (u8, bool) {
    let mut mask = 0u8;
    let mut other = false;
    for c in text.chars() {
        if c.is_whitespace() || c.is_control() {
            continue;
        }
        let script = script_of_char(c);
        if script == 0 {
            other = true;
        } else {
            mask |= script;
        }
    }
    (mask, other)
}

/// The scripts a face covers, from the same probe characters.
#[allow(dead_code)]
fn script_mask_for_face(face: &owned_ttf_parser::Face) -> u8 {
    let mut mask = 0u8;
    for c in ['A', '中', 'あ', '한', 'Я'] {
        if face.glyph_index(c).is_some() {
            mask |= script_of_char(c);
        }
    }
    mask
}

/// Whether a (lower-cased) family name has `token` as a whole word.
fn name_has_token(name: &str, token: &str) -> bool {
    name.split(|c: char| !c.is_alphanumeric())
        .any(|word| word == token)
}

/// Language preference for a (lower-cased) family name. Region tokens in
/// family names (SC/TC/HK/JP/GB/Big5) are language tags, not brand names, so
/// this stays generic.
fn name_language_score(tags: &[String], name: &str) -> i32 {
    let mut score = 0;
    for tag in tags {
        let tag = tag.to_ascii_lowercase();
        if tag.starts_with("zh-hans") || tag == "zh-cn" || tag == "zh-sg" {
            if ["sc", "gb", "hans", "simplified", "cn"]
                .iter()
                .any(|token| name_has_token(name, token))
            {
                score += 4;
            }
            if ["tc", "hk", "hant", "traditional", "big5", "tw"]
                .iter()
                .any(|token| name_has_token(name, token))
            {
                score -= 4;
            }
        } else if tag.starts_with("zh-hant") || tag == "zh-tw" || tag == "zh-hk" || tag == "zh-mo" {
            if ["tc", "hk", "mo", "hant", "traditional", "big5", "tw"]
                .iter()
                .any(|token| name_has_token(name, token))
            {
                score += 4;
            }
            if ["sc", "gb", "hans", "simplified", "cn"]
                .iter()
                .any(|token| name_has_token(name, token))
            {
                score -= 4;
            }
        } else if tag.starts_with("ja")
            && ["jp", "ja", "jis"]
                .iter()
                .any(|token| name_has_token(name, token))
        {
            score += 4;
        }
    }
    score
}

/// Generic-family preference for a (lower-cased) family name.
fn name_family_score(family: GenericFamily, name: &str, monospaced: bool) -> i32 {
    match family {
        GenericFamily::Mono => {
            if monospaced || name.contains("mono") || name.contains("courier") {
                3
            } else {
                0
            }
        }
        GenericFamily::Serif => {
            if (name.contains("serif") || name.contains("times") || name.contains("song"))
                && !name.contains("sans")
            {
                3
            } else if monospaced {
                0
            } else {
                1
            }
        }
        GenericFamily::Sans => {
            if name.contains("sans")
                || name.contains("arial")
                || name.contains("helvetica")
                || name.contains("dejavu")
            {
                3
            } else if name.contains("serif") || monospaced {
                0
            } else {
                1
            }
        }
    }
}

/// Whether the face has a glyph for any non-whitespace character of `text`.
fn face_covers(data: &[u8], index: u32, text: &str) -> bool {
    let Ok(face) = owned_ttf_parser::Face::from_slice(data, index) else {
        return false;
    };
    text.chars()
        .any(|c| !c.is_whitespace() && !c.is_control() && face.glyph_index(c).is_some())
}

/// The `wght` axis tag.
const TAG_WGHT: u32 = u32::from_be_bytes(*b"wght");
/// The `ital` axis tag.
const TAG_ITAL: u32 = u32::from_be_bytes(*b"ital");

// ---------------------------------------------------------------------------
// Android: NDK AFontMatcher (API 29+)
// ---------------------------------------------------------------------------

#[cfg(target_os = "android")]
mod android {
    use super::*;
    use std::ffi::{CStr, CString};
    use std::os::raw::{c_char, c_void};

    #[repr(C)]
    struct AFontMatcher {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct AFont {
        _private: [u8; 0],
    }

    // These are the stable NDK entry points from <android/font_matcher.h> and
    // <android/font.h>, all available since API level 29, which is PomeHLE's
    // minSdk.
    #[link(name = "android")]
    extern "C" {
        fn AFontMatcher_create() -> *mut AFontMatcher;
        fn AFontMatcher_destroy(matcher: *mut AFontMatcher);
        fn AFontMatcher_setStyle(matcher: *mut AFontMatcher, weight: u16, italic: bool);
        fn AFontMatcher_setLocales(matcher: *mut AFontMatcher, language_tags: *const c_char);
        fn AFontMatcher_match(
            matcher: *const AFontMatcher,
            family_name: *const c_char,
            text: *const u16,
            text_length: u32,
            run_length_out: *mut u32,
        ) -> *mut AFont;
        fn AFont_close(font: *mut AFont);
        fn AFont_getFontFilePath(font: *const AFont) -> *const c_char;
        fn AFont_getCollectionIndex(font: *const AFont) -> usize;
        fn AFont_getWeight(font: *const AFont) -> u16;
        fn AFont_isItalic(font: *const AFont) -> bool;
        fn AFont_getLocale(font: *const AFont) -> *const c_char;
        fn AFont_getAxisCount(font: *const AFont) -> usize;
        fn AFont_getAxisTag(font: *const AFont, axis_index: u32) -> u32;
        fn AFont_getAxisValue(font: *const AFont, axis_index: u32) -> f32;
    }

    /// Android's generic family names. These are the documented generic
    /// families (W3C CSS names), not vendor fonts or file names.
    fn family_name(family: GenericFamily) -> &'static str {
        match family {
            GenericFamily::Sans => "sans-serif",
            GenericFamily::Serif => "serif",
            GenericFamily::Mono => "monospace",
        }
    }

    unsafe fn c_string(ptr: *const c_char) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        Some(CStr::from_ptr(ptr).to_string_lossy().into_owned())
    }

    pub fn is_available() -> bool {
        // minSdk is 29, so AFontMatcher always exists on a device PomeHLE
        // can be installed on.
        true
    }

    pub fn match_text(request: &HostFontRequest, text: &[u16]) -> Option<(HostFontMatch, usize)> {
        if text.is_empty() {
            return None;
        }
        let family = CString::new(family_name(request.family)).ok()?;
        let locales = CString::new(request.language_tags.join(",")).ok()?;
        unsafe {
            let matcher = AFontMatcher_create();
            if matcher.is_null() {
                log!("host font: AFontMatcher_create() failed");
                return None;
            }
            AFontMatcher_setStyle(matcher, request.style.weight, request.style.italic);
            AFontMatcher_setLocales(matcher, locales.as_ptr());
            let mut run_length: u32 = 0;
            let font = AFontMatcher_match(
                matcher,
                family.as_ptr(),
                text.as_ptr(),
                text.len() as u32,
                &mut run_length,
            );
            let result = if font.is_null() {
                None
            } else {
                let path = c_string(AFont_getFontFilePath(font)).unwrap_or_default();
                let index = AFont_getCollectionIndex(font) as u32;
                let axis_count = AFont_getAxisCount(font);
                let mut axes = Vec::with_capacity(axis_count);
                for axis in 0..axis_count {
                    let tag = AFont_getAxisTag(font, axis as u32);
                    let value = AFont_getAxisValue(font, axis as u32);
                    axes.push((tag, value));
                }
                let matched = HostFontMatch {
                    path,
                    index,
                    axes,
                    weight: AFont_getWeight(font),
                    italic: AFont_isItalic(font),
                    locale: c_string(AFont_getLocale(font)),
                    family_name: None,
                    post_script_name: None,
                };
                AFont_close(font);
                Some((matched, run_length.max(1) as usize))
            };
            AFontMatcher_destroy(matcher);
            result
        }
    }

    /// Keep the unused import warning away on builds where `c_void` is not
    /// otherwise referenced.
    #[allow(dead_code)]
    fn _unused(_: *mut c_void) {}
}

// ---------------------------------------------------------------------------
// macOS: Core Text
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::ffi::{c_void, CStr};
    use std::os::raw::{c_char, c_double, c_int, c_long};

    type CFTypeRef = *mut c_void;
    type CFStringRef = *mut c_void;
    type CFDictionaryRef = *mut c_void;
    type CFNumberRef = *mut c_void;
    type CFURLRef = *mut c_void;
    type CTFontRef = *mut c_void;
    type CTFontDescriptorRef = *mut c_void;
    type CGFloat = c_double;

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct CFRange {
        location: c_long,
        length: c_long,
    }

    #[repr(C)]
    struct CGAffineTransform {
        a: CGFloat,
        b: CGFloat,
        c: CGFloat,
        d: CGFloat,
        tx: CGFloat,
        ty: CGFloat,
    }

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x08000100;
    const K_CF_NUMBER_S_INT32_TYPE: c_int = 3;
    const K_CF_NUMBER_DOUBLE_TYPE: c_int = 13;

    // CTFontUIFontType
    const K_CT_FONT_UI_FONT_SYSTEM: u32 = 2;
    const K_CT_FONT_UI_FONT_USER_FIXED_PITCH: u32 = 1;

    // CTFontSymbolicTraits
    const K_CT_FONT_TRAIT_BOLD: u32 = 1 << 0;
    const K_CT_FONT_TRAIT_ITALIC: u32 = 1 << 1;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFAllocatorDefault: *mut c_void;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        static kCFTypeArrayCallBacks: c_void;

        fn CFArrayCreate(
            allocator: *mut c_void,
            values: *const *mut c_void,
            count: c_long,
            callbacks: *const c_void,
        ) -> CFTypeRef;

        fn CFStringCreateWithBytes(
            allocator: *mut c_void,
            bytes: *const u8,
            length: c_long,
            encoding: u32,
            is_external_representation: bool,
        ) -> CFStringRef;
        fn CFStringCreateWithCharacters(
            allocator: *mut c_void,
            chars: *const u16,
            length: c_long,
        ) -> CFStringRef;
        fn CFStringGetLength(string: CFStringRef) -> c_long;
        fn CFStringGetMaximumSizeForEncoding(length: c_long, encoding: u32) -> c_long;
        fn CFStringGetCString(
            string: CFStringRef,
            buffer: *mut c_char,
            buffer_size: c_long,
            encoding: u32,
        ) -> bool;
        fn CFURLGetFileSystemRepresentation(
            url: CFURLRef,
            resolve_against_base: bool,
            buffer: *mut u8,
            max_length: c_long,
        ) -> bool;
        fn CFNumberCreate(
            allocator: *mut c_void,
            number_type: c_int,
            value_ptr: *const c_void,
        ) -> CFNumberRef;
        fn CFNumberGetValue(
            number: CFNumberRef,
            number_type: c_int,
            value_ptr: *mut c_void,
        ) -> bool;
        fn CFDictionaryCreate(
            allocator: *mut c_void,
            keys: *const *mut c_void,
            values: *const *mut c_void,
            count: c_long,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CFDictionaryRef;
        fn CFDictionaryGetCount(dictionary: CFDictionaryRef) -> c_long;
        fn CFDictionaryGetKeysAndValues(
            dictionary: CFDictionaryRef,
            keys: *mut *mut c_void,
            values: *mut *mut c_void,
        );
        fn CFRelease(cf: CFTypeRef);
    }

    #[link(name = "CoreText", kind = "framework")]
    extern "C" {
        static kCTFontFamilyNameAttribute: CFStringRef;
        static kCTFontTraitsAttribute: CFStringRef;
        static kCTFontLanguagesAttribute: CFStringRef;
        static kCTFontSymbolicTrait: CFStringRef;
        static kCTFontWeightTrait: CFStringRef;
        static kCTFontURLAttribute: CFStringRef;

        fn CTFontCreateUIFontForLanguage(
            ui_type: u32,
            size: CGFloat,
            language: CFStringRef,
        ) -> CTFontRef;
        fn CTFontCreateWithFontDescriptor(
            descriptor: CTFontDescriptorRef,
            size: CGFloat,
            matrix: *const CGAffineTransform,
        ) -> CTFontRef;
        fn CTFontCreateCopyWithAttributes(
            font: CTFontRef,
            size: CGFloat,
            matrix: *const CGAffineTransform,
            attributes: CTFontDescriptorRef,
        ) -> CTFontRef;
        fn CTFontDescriptorCreateWithAttributes(attributes: CFDictionaryRef)
            -> CTFontDescriptorRef;
        fn CTFontCreateCopyWithSymbolicTraits(
            font: CTFontRef,
            size: CGFloat,
            matrix: *const CGAffineTransform,
            sym_trait_value: u32,
            sym_trait_mask: u32,
        ) -> CTFontRef;
        fn CTFontCreateForString(font: CTFontRef, string: CFStringRef, range: CFRange)
            -> CTFontRef;
        fn CTFontCopyAttribute(font: CTFontRef, attribute: CFStringRef) -> CFTypeRef;
        fn CTFontCopyPostScriptName(font: CTFontRef) -> CFStringRef;
        fn CTFontCopyFamilyName(font: CTFontRef) -> CFStringRef;
        fn CTFontCopyVariation(font: CTFontRef) -> CFDictionaryRef;
        fn CTFontCopyDefaultCascadeListForLanguages(
            font: CTFontRef,
            language_prefs: CFTypeRef,
        ) -> CFTypeRef;
        fn CFArrayGetCount(array: CFTypeRef) -> c_long;
        fn CFArrayGetValueAtIndex(array: CFTypeRef, index: c_long) -> *mut c_void;
        fn CTFontManagerCopyAvailableFontFamilyNames() -> CFTypeRef;
        fn CTFontCreateWithName(
            name: CFStringRef,
            size: CGFloat,
            matrix: *const CGAffineTransform,
        ) -> CTFontRef;
    }

    unsafe fn cf_string_from_str(value: &str) -> CFStringRef {
        CFStringCreateWithBytes(
            kCFAllocatorDefault,
            value.as_ptr(),
            value.len() as c_long,
            K_CF_STRING_ENCODING_UTF8,
            false,
        )
    }

    unsafe fn cf_string_from_utf16(units: &[u16]) -> CFStringRef {
        CFStringCreateWithCharacters(kCFAllocatorDefault, units.as_ptr(), units.len() as c_long)
    }

    unsafe fn cf_string_to_string(string: CFStringRef) -> Option<String> {
        if string.is_null() {
            return None;
        }
        let length = CFStringGetLength(string);
        let capacity = CFStringGetMaximumSizeForEncoding(length, K_CF_STRING_ENCODING_UTF8) + 1;
        if capacity <= 0 {
            return None;
        }
        let mut buffer = vec![0u8; capacity as usize];
        if !CFStringGetCString(
            string,
            buffer.as_mut_ptr() as *mut c_char,
            capacity,
            K_CF_STRING_ENCODING_UTF8,
        ) {
            return None;
        }
        let end = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
        Some(String::from_utf8_lossy(&buffer[..end]).into_owned())
    }

    unsafe fn cf_number_i32(value: i32) -> CFNumberRef {
        CFNumberCreate(
            kCFAllocatorDefault,
            K_CF_NUMBER_S_INT32_TYPE,
            &value as *const i32 as *const c_void,
        )
    }

    unsafe fn cf_number_f64(value: f64) -> CFNumberRef {
        CFNumberCreate(
            kCFAllocatorDefault,
            K_CF_NUMBER_DOUBLE_TYPE,
            &value as *const f64 as *const c_void,
        )
    }

    unsafe fn cf_number_to_f64(number: CFNumberRef) -> Option<f64> {
        if number.is_null() {
            return None;
        }
        let mut value: f64 = 0.0;
        if CFNumberGetValue(
            number,
            K_CF_NUMBER_DOUBLE_TYPE,
            &mut value as *mut f64 as *mut c_void,
        ) {
            Some(value)
        } else {
            None
        }
    }

    unsafe fn cf_number_to_i32(number: CFNumberRef) -> Option<i32> {
        if number.is_null() {
            return None;
        }
        let mut value: i32 = 0;
        if CFNumberGetValue(
            number,
            K_CF_NUMBER_S_INT32_TYPE,
            &mut value as *mut i32 as *mut c_void,
        ) {
            Some(value)
        } else {
            None
        }
    }

    /// Core Text's weight trait runs from -1 (thin) to 1 (black), with 0
    /// being regular.
    fn ct_weight(weight: u16) -> f64 {
        ((weight as f64 - 400.0) / 500.0 * 0.6).clamp(-1.0, 1.0)
    }

    /// The base font a request starts from: the host's own UI font for the
    /// generic family, with the requested weight/italic and language.
    unsafe fn base_font(request: &HostFontRequest) -> Option<CTFontRef> {
        let language = request
            .language_tags
            .first()
            .map(|tag| cf_string_from_str(tag))
            .unwrap_or(std::ptr::null_mut());
        // `kCTFontLanguagesAttribute` takes an array of language tags.
        let language_cfs: Vec<*mut c_void> = request
            .language_tags
            .iter()
            .map(|tag| cf_string_from_str(tag))
            .collect();
        let languages = if language_cfs.is_empty() {
            std::ptr::null_mut()
        } else {
            CFArrayCreate(
                kCFAllocatorDefault,
                language_cfs.as_ptr(),
                language_cfs.len() as c_long,
                &kCFTypeArrayCallBacks as *const c_void,
            )
        };

        // Start from the system UI font of the right role. Weight and italic
        // are deliberately *not* applied to the base font: a bold or italic
        // base makes Core Text's cascade forget the requested language (a bold
        // zh-Hant request came back as PingFang SC). Styling is applied to the
        // matched font in `match_text` instead.
        let ui_type = match request.family {
            GenericFamily::Sans => K_CT_FONT_UI_FONT_SYSTEM,
            GenericFamily::Mono => K_CT_FONT_UI_FONT_USER_FIXED_PITCH,
            GenericFamily::Serif => K_CT_FONT_UI_FONT_SYSTEM,
        };
        let mut font = CTFontCreateUIFontForLanguage(ui_type, 12.0, language);
        if font.is_null() {
            return None;
        }

        // Apply the requested family (serif has no UI font), weight and
        // italic through a descriptor.
        let family_name = match request.family {
            GenericFamily::Sans => None,
            GenericFamily::Mono => None,
            // macOS's default serif family.
            GenericFamily::Serif => Some("Times"),
        };
        let mut symbolic: u32 = 0;
        if request.style.weight >= 600 {
            symbolic |= K_CT_FONT_TRAIT_BOLD;
        }
        if request.style.italic {
            symbolic |= K_CT_FONT_TRAIT_ITALIC;
        }

        let traits_keys = [kCTFontSymbolicTrait, kCTFontWeightTrait];
        let traits_values = [
            cf_number_i32(symbolic as i32),
            cf_number_f64(ct_weight(request.style.weight)),
        ];
        let traits = CFDictionaryCreate(
            kCFAllocatorDefault,
            traits_keys.as_ptr(),
            traits_values.as_ptr(),
            traits_keys.len() as c_long,
            &kCFTypeDictionaryKeyCallBacks as *const c_void,
            &kCFTypeDictionaryValueCallBacks as *const c_void,
        );

        let mut keys: Vec<*mut c_void> = Vec::new();
        let mut values: Vec<*mut c_void> = Vec::new();
        let family_cf = family_name.map(|name| cf_string_from_str(name));
        // Traits are only applied where a family is named explicitly (serif).
        if family_cf.is_some() {
            keys.push(kCTFontTraitsAttribute);
            values.push(traits);
        }
        if let Some(family_cf) = family_cf {
            keys.push(kCTFontFamilyNameAttribute);
            values.push(family_cf);
        }
        if !languages.is_null() {
            keys.push(kCTFontLanguagesAttribute);
            values.push(languages);
        }
        let attrs = CFDictionaryCreate(
            kCFAllocatorDefault,
            keys.as_ptr(),
            values.as_ptr(),
            keys.len() as c_long,
            &kCFTypeDictionaryKeyCallBacks as *const c_void,
            &kCFTypeDictionaryValueCallBacks as *const c_void,
        );
        let descriptor = CTFontDescriptorCreateWithAttributes(attrs);
        // A descriptor that only carries traits and languages names no family,
        // and Core Text then picks an arbitrary font for it (Academy Engraved
        // LET for English, Baoli TC for zh-Hant, Arial Unicode MS for ja …).
        // Serif names a family explicitly and can be created from the
        // descriptor; everything else keeps the host's own UI font and only
        // has the attributes applied to it, so the language cascade stays the
        // host's (PingFang UI TC/SC, Hiragino for ja, SF for Latin).
        let described = if family_cf.is_some() {
            CTFontCreateWithFontDescriptor(descriptor, 12.0, std::ptr::null())
        } else {
            CTFontCreateCopyWithAttributes(font, 12.0, std::ptr::null(), descriptor)
        };
        if !described.is_null() {
            CFRelease(font);
            font = described;
        }

        CFRelease(attrs);
        CFRelease(descriptor);
        if !traits.is_null() {
            CFRelease(traits);
        }
        if let Some(family_cf) = family_cf {
            CFRelease(family_cf);
        }
        for value in traits_values {
            if !value.is_null() {
                CFRelease(value);
            }
        }
        if !language.is_null() {
            CFRelease(language);
        }
        if !languages.is_null() {
            CFRelease(languages);
        }
        for language_cf in language_cfs {
            if !language_cf.is_null() {
                CFRelease(language_cf);
            }
        }
        Some(font)
    }

    unsafe fn font_family(font: CTFontRef) -> Option<String> {
        let name = CTFontCopyFamilyName(font);
        let value = cf_string_to_string(name);
        if !name.is_null() {
            CFRelease(name);
        }
        value
    }

    unsafe fn font_post_script_name(font: CTFontRef) -> Option<String> {
        let name = CTFontCopyPostScriptName(font);
        let value = cf_string_to_string(name);
        if !name.is_null() {
            CFRelease(name);
        }
        value
    }

    unsafe fn font_path(font: CTFontRef) -> Option<String> {
        let url = CTFontCopyAttribute(font, kCTFontURLAttribute) as CFURLRef;
        if url.is_null() {
            return None;
        }
        let mut buffer = vec![0u8; 4096];
        let ok = CFURLGetFileSystemRepresentation(
            url,
            true,
            buffer.as_mut_ptr(),
            buffer.len() as c_long,
        );
        CFRelease(url);
        if !ok {
            return None;
        }
        let end = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
        Some(String::from_utf8_lossy(&buffer[..end]).into_owned())
    }

    unsafe fn variation_axes(font: CTFontRef) -> Vec<(u32, f32)> {
        let variations = CTFontCopyVariation(font);
        if variations.is_null() {
            return Vec::new();
        }
        let count = CFDictionaryGetCount(variations);
        let mut keys: Vec<*mut c_void> = vec![std::ptr::null_mut(); count as usize];
        let mut values: Vec<*mut c_void> = vec![std::ptr::null_mut(); count as usize];
        CFDictionaryGetKeysAndValues(variations, keys.as_mut_ptr(), values.as_mut_ptr());
        let mut axes = Vec::new();
        for (key, value) in keys.into_iter().zip(values) {
            let Some(tag) = cf_number_to_i32(key as CFNumberRef) else {
                continue;
            };
            let Some(value) = cf_number_to_f64(value as CFNumberRef) else {
                continue;
            };
            axes.push((tag as u32, value as f32));
        }
        CFRelease(variations);
        axes
    }

    #[allow(dead_code)]
    /// The family name of the host's own system UI font, so that callers (and
    /// tests) can check that a Latin request really uses the host's UI font
    /// instead of an arbitrary family.
    pub fn ui_font_family() -> Option<String> {
        unsafe {
            let font =
                CTFontCreateUIFontForLanguage(K_CT_FONT_UI_FONT_SYSTEM, 12.0, std::ptr::null_mut());
            if font.is_null() {
                return None;
            }
            let name = CTFontCopyFamilyName(font);
            let family = cf_string_to_string(name);
            if !name.is_null() {
                CFRelease(name as CFTypeRef);
            }
            CFRelease(font as CFTypeRef);
            family
        }
    }

    pub fn is_available() -> bool {
        unsafe {
            let font =
                CTFontCreateUIFontForLanguage(K_CT_FONT_UI_FONT_SYSTEM, 12.0, std::ptr::null_mut());
            if font.is_null() {
                return false;
            }
            CFRelease(font);
            true
        }
    }

    pub fn match_text(request: &HostFontRequest, text: &[u16]) -> Option<(HostFontMatch, usize)> {
        if text.is_empty() {
            return None;
        }
        let requested = String::from_utf16_lossy(text);
        unsafe {
            let cf_text = cf_string_from_utf16(text);
            if cf_text.is_null() {
                return None;
            }
            let range = CFRange {
                location: 0,
                length: text.len() as c_long,
            };

            let mut found = None;
            let mut wanted_family: Option<String> = None;
            // Try the host's own font first, then the rest of its cascade: a
            // face we cannot parse (Apple's system fonts have no outlines
            // ttf-parser can read) must not cost us the text.
            for (index, base) in candidate_bases(request).into_iter().enumerate() {
                // The host's own font is asked which face covers the text;
                // the cascade entries are taken as they are and checked
                // against the text themselves.
                let font = if index == 0 {
                    let matched_font = CTFontCreateForString(base, cf_text, range);
                    if matched_font.is_null() {
                        base
                    } else {
                        CFRelease(base);
                        matched_font
                    }
                } else {
                    base
                };
                let described = describe_font(font, request);
                if let Some(matched) = described {
                    if wanted_family.is_none() {
                        wanted_family = matched.family_name.as_deref().and_then(public_family_name);
                    }
                    let usable = font_bytes(&matched.path)
                        .map(|bytes| {
                            face_can_draw(bytes, matched.index, &requested)
                                && (index == 0 || face_covers(bytes, matched.index, &requested))
                        })
                        .unwrap_or(false);
                    if usable {
                        found = Some(matched);
                        break;
                    }
                    log_dbg!(
                        "host font: skipping {} (not usable for this text)",
                        matched.describe()
                    );
                }
            }
            CFRelease(cf_text);
            if found.is_none() {
                log!(
                    "host font: Core Text offered no face we can draw; enumerating host font families"
                );
                found = fallback_match(request, text, wanted_family.as_deref());
            }
            found.map(|matched| (matched, text.len()))
        }
    }

    /// The public family name that corresponds to a hidden host family such as
    /// `.PingFang UI TC` → `PingFang TC`. Derived from the host's own answer,
    /// so no family is hard-coded.
    fn public_family_name(hidden: &str) -> Option<String> {
        let trimmed = hidden.trim_start_matches('.');
        let words: Vec<&str> = trimmed
            .split_whitespace()
            .filter(|word| !word.eq_ignore_ascii_case("ui"))
            .collect();
        if words.is_empty() {
            return None;
        }
        Some(words.join(" "))
    }

    /// Last resort when Core Text only offers faces we cannot parse (Apple's
    /// reserved system fonts have no outlines ttf-parser can read): enumerate
    /// the host's font families and use the first one that can actually draw
    /// the text. The host still decides which families exist; the family the
    /// host itself wanted is preferred when it exists in a drawable form.
    unsafe fn fallback_match(
        request: &HostFontRequest,
        text: &[u16],
        preferred_family: Option<&str>,
    ) -> Option<HostFontMatch> {
        let requested = String::from_utf16_lossy(text);
        let families = CTFontManagerCopyAvailableFontFamilyNames();
        if families.is_null() {
            return None;
        }
        let count = CFArrayGetCount(families);
        let mut names: Vec<(i32, i32, String)> = Vec::new();
        for index in 0..count {
            let cf_name = CFArrayGetValueAtIndex(families, index) as CFStringRef;
            let Some(name) = cf_string_to_string(cf_name) else {
                continue;
            };
            let lowered = name.to_ascii_lowercase();
            let preferred = preferred_family
                .map(|family| family.to_ascii_lowercase() == lowered)
                .unwrap_or(false);
            names.push((
                name_language_score(&request.language_tags, &lowered)
                    + if preferred { 100 } else { 0 },
                name_family_score(request.family, &lowered, false),
                name,
            ));
        }
        CFRelease(families);
        names.sort_by_key(|a| std::cmp::Reverse((a.0, a.1)));

        const MAX_FAMILIES: usize = 32;
        for (_, _, name) in names.into_iter().take(MAX_FAMILIES) {
            let cf_name = cf_string_from_str(&name);
            if cf_name.is_null() {
                continue;
            }
            let font = CTFontCreateWithName(cf_name, 12.0, std::ptr::null());
            CFRelease(cf_name);
            if font.is_null() {
                continue;
            }
            let described = describe_font(font, request);
            let Some(matched) = described else {
                continue;
            };
            let Ok(bytes) = std::fs::read(&matched.path) else {
                continue;
            };
            if face_covers(&bytes, matched.index, &requested)
                && face_can_draw(&bytes, matched.index, &requested)
            {
                return Some(matched);
            }
        }
        None
    }

    /// The base fonts a request may start from, in order: the host's own font
    /// for the request, then the host's default cascade list.
    unsafe fn candidate_bases(request: &HostFontRequest) -> Vec<CTFontRef> {
        let mut bases = Vec::new();
        let Some(base) = base_font(request) else {
            return bases;
        };
        bases.push(base);

        // The cascade list is language aware: pass the request's tags so that
        // a zh-Hant request gets Traditional Chinese fonts first.
        let language_cfs: Vec<*mut c_void> = request
            .language_tags
            .iter()
            .map(|tag| cf_string_from_str(tag))
            .collect();
        let languages = if language_cfs.is_empty() {
            std::ptr::null_mut()
        } else {
            CFArrayCreate(
                kCFAllocatorDefault,
                language_cfs.as_ptr(),
                language_cfs.len() as c_long,
                &kCFTypeArrayCallBacks as *const c_void,
            )
        };
        let list = CTFontCopyDefaultCascadeListForLanguages(base, languages);
        if !languages.is_null() {
            CFRelease(languages);
        }
        for cf in language_cfs {
            CFRelease(cf);
        }
        if !list.is_null() {
            let count = CFArrayGetCount(list);
            for index in 0..count.min(8) {
                // The array owns its descriptors; the values are borrowed.
                let descriptor = CFArrayGetValueAtIndex(list, index) as CTFontDescriptorRef;
                let font = CTFontCreateWithFontDescriptor(descriptor, 12.0, std::ptr::null());
                if !font.is_null() {
                    bases.push(font);
                }
            }
            CFRelease(list);
        }
        bases
    }

    /// Turn a matched Core Text font into a `HostFontMatch`, applying the
    /// requested weight/italic to it. This function takes ownership of `font`
    /// and releases it (including any styled copy it creates), so the caller
    /// must not release it again.
    unsafe fn describe_font(font: CTFontRef, request: &HostFontRequest) -> Option<HostFontMatch> {
        let mut font = font;

        // Weight and italic are applied to the *matched* font. A styled
        // variant is only accepted when the host backs it with a font file
        // and keeps the family: for CJK, Core Text answers with an internal
        // font that has no file at all, and those must not be used (there is
        // nothing to parse).
        let mut symbolic: u32 = 0;
        if request.style.weight >= 600 {
            symbolic |= K_CT_FONT_TRAIT_BOLD;
        }
        if request.style.italic {
            symbolic |= K_CT_FONT_TRAIT_ITALIC;
        }
        if symbolic != 0 {
            let styled = CTFontCreateCopyWithSymbolicTraits(
                font,
                12.0,
                std::ptr::null(),
                symbolic,
                K_CT_FONT_TRAIT_BOLD | K_CT_FONT_TRAIT_ITALIC,
            );
            if !styled.is_null() {
                let same_family =
                    font_family(styled).is_some() && font_family(styled) == font_family(font);
                if same_family && font_path(styled).is_some() {
                    CFRelease(font);
                    font = styled;
                } else {
                    CFRelease(styled);
                }
            }
        }

        let Some(path) = font_path(font) else {
            CFRelease(font);
            return None;
        };
        let post_script_name = font_post_script_name(font);
        let family_name = font_family(font);
        let mut axes = variation_axes(font);

        // Core Text does not expose the collection index, so find the face in
        // the file: by PostScript name first (named instances keep it in their
        // own name ID), then by family.
        let bytes = font_bytes(&path).ok();
        let index = bytes
            .and_then(|bytes| {
                post_script_name
                    .as_deref()
                    .and_then(|name| find_face_index(bytes, name))
            })
            .or_else(|| {
                bytes.and_then(|bytes| {
                    family_name
                        .as_deref()
                        .and_then(|family| find_face_index_by_family(bytes, family))
                })
            })
            .unwrap_or(0);

        // The real style comes from the file: Core Text's trait bits are
        // unreliable for the variable system fonts.
        let (mut weight, mut italic, axis_ranges) = bytes
            .and_then(|bytes| face_style(bytes, index))
            .unwrap_or((400, false, Vec::new()));
        // An instance the host already positioned on the weight axis reports
        // that weight, not the file's default one.
        if let Some((_, value)) = axes.iter().find(|(tag, _)| *tag == TAG_WGHT) {
            weight = value.round() as u16;
        }

        // The host's cascade ignores the requested weight, so use the font's
        // own weight axis when it has one (PingFang UI: 100…900).
        if let Some(&(_, min, max)) = axis_ranges.iter().find(|(tag, _, _)| *tag == TAG_WGHT) {
            let wanted = (request.style.weight as f32).clamp(min, max);
            let current = axes
                .iter()
                .find(|(tag, _)| *tag == TAG_WGHT)
                .map(|(_, value)| *value);
            if current.is_none_or(|current| (wanted - current).abs() > 1.0) {
                match axes.iter_mut().find(|(tag, _)| *tag == TAG_WGHT) {
                    Some(axis) => axis.1 = wanted,
                    None => axes.push((TAG_WGHT, wanted)),
                }
                weight = wanted as u16;
            }
        }
        if request.style.italic && !italic {
            if let Some(&(_, _, max)) = axis_ranges.iter().find(|(tag, _, _)| *tag == TAG_ITAL) {
                match axes.iter_mut().find(|(tag, _)| *tag == TAG_ITAL) {
                    Some(axis) => axis.1 = max,
                    None => axes.push((TAG_ITAL, max)),
                }
                italic = true;
            }
        }

        CFRelease(font);
        Some(HostFontMatch {
            path,
            index,
            axes,
            weight,
            italic,
            locale: request.language_tags.first().cloned(),
            family_name,
            post_script_name,
        })
    }

    /// The host's font family names, for tests that check whether
    /// language-specific families exist at all.
    #[cfg(test)]
    pub fn available_family_names() -> Vec<String> {
        let mut names = Vec::new();
        unsafe {
            let families = CTFontManagerCopyAvailableFontFamilyNames();
            if families.is_null() {
                return names;
            }
            for index in 0..CFArrayGetCount(families) {
                let cf_name = CFArrayGetValueAtIndex(families, index) as CFStringRef;
                if let Some(name) = cf_string_to_string(cf_name) {
                    names.push(name);
                }
            }
            CFRelease(families);
        }
        names
    }

    /// Keep `CStr` referenced so the import is used on all macOS builds.
    #[allow(dead_code)]
    fn _unused(_: &CStr) {}
}

// ---------------------------------------------------------------------------
// Other desktops: the fonts the OS exposes in its font directories
// ---------------------------------------------------------------------------

// The directory scan is the fallback for every platform whose own matcher can
// only offer a face we cannot draw (and the only provider on other desktops).
#[cfg(not(target_os = "macos"))]
#[allow(dead_code)]
mod generic {
    use super::*;

    struct FaceInfo {
        path: String,
        index: u32,
        family: String,
        weight: u16,
        italic: bool,
        monospaced: bool,
        /// Whether ttf-parser can outline at least one probe glyph. Apple's
        /// reserved system fonts (SFNS, PingFang UI) cannot be drawn, so they
        /// must never be selected.
        drawable: bool,
        /// Scripts the face covers, from the shared probe characters.
        scripts: u8,
    }

    fn font_directories() -> Vec<std::path::PathBuf> {
        let mut dirs: Vec<std::path::PathBuf> = Vec::new();
        let mut push = |path: std::path::PathBuf| {
            if path.is_dir() && !dirs.contains(&path) {
                dirs.push(path);
            }
        };
        if let Ok(system_root) = std::env::var("SystemRoot") {
            push(std::path::PathBuf::from(system_root).join("Fonts"));
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            push(
                std::path::PathBuf::from(local)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Fonts"),
            );
        }
        if let Ok(data_home) = std::env::var("XDG_DATA_HOME") {
            push(std::path::PathBuf::from(data_home).join("fonts"));
        }
        if let Ok(home) = std::env::var("HOME") {
            push(std::path::PathBuf::from(&home).join(".fonts"));
            push(
                std::path::PathBuf::from(&home)
                    .join(".local")
                    .join("share")
                    .join("fonts"),
            );
        }
        // The conventional system-wide font directories on Linux/BSD.
        push(std::path::PathBuf::from("/usr/share/fonts"));
        push(std::path::PathBuf::from("/usr/local/share/fonts"));
        // Android's system font directories.
        push(std::path::PathBuf::from("/system/fonts"));
        push(std::path::PathBuf::from("/system/product/fonts"));
        push(std::path::PathBuf::from("/system_ext/fonts"));
        dirs
    }

    fn collect_files(dir: &std::path::Path, depth: usize, out: &mut Vec<std::path::PathBuf>) {
        if depth > 6 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_files(&path, depth + 1, out);
            } else if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
                let extension = extension.to_ascii_lowercase();
                if matches!(extension.as_str(), "ttf" | "otf" | "ttc" | "otc") {
                    out.push(path);
                }
            }
        }
    }

    fn face_index() -> &'static Vec<FaceInfo> {
        static FACES: OnceLock<Vec<FaceInfo>> = OnceLock::new();
        FACES.get_or_init(|| {
            let mut faces = Vec::new();
            for dir in font_directories() {
                let mut files = Vec::new();
                collect_files(&dir, 0, &mut files);
                for file in files {
                    let path = file.to_string_lossy().into_owned();
                    // Indexing reads the file only for the duration of the
                    // scan: keeping every system font in memory would be far
                    // too much.
                    let Ok(bytes) = std::fs::read(&file) else {
                        continue;
                    };
                    for index in 0..face_count(&bytes) {
                        let Ok(face) = owned_ttf_parser::Face::from_slice(&bytes, index) else {
                            continue;
                        };
                        faces.push(FaceInfo {
                            path: path.clone(),
                            index,
                            family: face_family_name(&bytes, index)
                                .unwrap_or_default()
                                .to_ascii_lowercase(),
                            weight: face.weight().to_number(),
                            italic: face.is_italic(),
                            monospaced: face.is_monospaced(),
                            drawable: face_can_draw(&bytes, index, "A中あ"),
                            scripts: script_mask_for_face(&face),
                        });
                    }
                }
            }
            log!("host font: indexed {} system font faces", faces.len());
            faces
        })
    }

    fn family_score(family: GenericFamily, face: &FaceInfo) -> i32 {
        name_family_score(family, face.family.as_str(), face.monospaced)
    }

    pub fn is_available() -> bool {
        !face_index().is_empty()
    }

    pub fn match_text(request: &HostFontRequest, text: &[u16]) -> Option<(HostFontMatch, usize)> {
        if text.is_empty() {
            return None;
        }
        let requested = String::from_utf16_lossy(text);
        let (required, has_other) = script_mask_for_text(&requested);

        let mut candidates: Vec<&FaceInfo> = face_index()
            .iter()
            .filter(|face| {
                face.drawable
                    // A face that cannot cover the text's scripts is skipped
                    // without reading its file.
                    && (has_other || face.scripts & required == required)
            })
            .collect();
        candidates.sort_by_key(|face| {
            let style = (face.weight as i32 - request.style.weight as i32).abs()
                + if face.italic != request.style.italic {
                    1000
                } else {
                    0
                };
            (
                std::cmp::Reverse(name_language_score(&request.language_tags, &face.family)),
                std::cmp::Reverse(family_score(request.family, face)),
                style,
            )
        });

        // Only the best-ranked candidates are verified against the text, so a
        // huge font directory cannot stall a frame.
        const MAX_CANDIDATES: usize = 16;
        for face in candidates.into_iter().take(MAX_CANDIDATES) {
            let Ok(bytes) = std::fs::read(&face.path) else {
                continue;
            };
            if !face_covers(&bytes, face.index, &requested)
                || !face_can_draw(&bytes, face.index, &requested)
            {
                continue;
            }
            let matched = HostFontMatch {
                path: face.path.clone(),
                index: face.index,
                axes: Vec::new(),
                weight: face.weight,
                italic: face.italic,
                locale: request.language_tags.first().cloned(),
                family_name: Some(face.family.clone()),
                post_script_name: None,
            };
            return Some((matched, text.len()));
        }
        None
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kana_wins_over_any_fallback_language() {
        assert_eq!(
            detect_language("ねこ", &["zh-Hans".to_string()]),
            vec!["ja"]
        );
        assert_eq!(
            detect_language("漢字とかな", &["zh-Hant".to_string()]),
            vec!["ja"]
        );
    }

    #[test]
    fn simplified_and_traditional_are_distinguished_by_content() {
        assert_eq!(detect_language("这国说", &[]), vec!["zh-Hans"]);
        assert_eq!(detect_language("這國說", &[]), vec!["zh-Hant"]);
        // The reported MHP2G line is traditional Chinese.
        assert_eq!(
            detect_language("您能夠在這裡隨意地採集物品喵！", &["zh-Hans".to_string()]),
            vec!["zh-Hant"]
        );
    }

    #[test]
    fn mixed_han_majority_and_ordered_guest_fallbacks() {
        let guest = ["en-US", "ja-JP", "zh-TW", "zh-CN"].map(str::to_owned);
        assert_eq!(detect_language("国国國", &guest), ["zh-Hans"]);
        assert_eq!(detect_language("國國国", &guest), ["zh-Hant"]);
        assert_eq!(
            detect_language("國国", &guest),
            ["ja", "zh-Hant", "zh-Hans"]
        );
        assert_eq!(detect_language("中", &["zh-HK".into()]), ["zh-Hant"]);
        assert_eq!(detect_language("中", &[]), ["zh-Hans"]);
        assert_eq!(detect_language("中", &guest[..1]), ["zh-Hans"]);
        assert_eq!(detect_language("这国ｶ", &guest[2..]), ["ja"]);
        assert!(detect_language("", &guest).is_empty());
    }

    #[test]
    fn ambiguous_han_text_uses_the_guest_language_not_the_text() {
        assert_eq!(detect_language("中", &["ja".to_string()]), vec!["ja"]);
        assert_eq!(
            detect_language("中", &["zh-Hant".to_string()]),
            vec!["zh-Hant"]
        );
        assert_eq!(
            detect_language("中", &["zh-Hans".to_string()]),
            vec!["zh-Hans"]
        );
        // Latin text needs no language tag.
        assert!(detect_language("Hello", &["zh-Hans".to_string()]).is_empty());
    }

    #[test]
    fn surrogate_pairs_are_never_split() {
        let offsets = unit_byte_offsets("a😀b");
        assert_eq!(offsets, vec![0, 1, 1, 5, 6]);
        assert_eq!(offsets.len(), "a😀b".encode_utf16().count() + 1);
    }

    /// Regression: Apple's reserved system fonts (SFNS, PingFang UI) have no
    /// outlines ttf-parser can read, so a match must be a face that can
    /// actually draw. Latin text still has to come from a host font.
    #[test]
    #[cfg(target_os = "macos")]
    fn latin_text_uses_a_drawable_host_font() {
        if !is_available() {
            eprintln!("no host font interface on this platform; skipping");
            return;
        }
        let request = HostFontRequest {
            family: GenericFamily::Sans,
            style: FontStyle::REGULAR,
            language_tags: vec!["en".to_string()],
            text: "Hello world".to_string(),
        };
        let runs = resolve_runs(&request);
        assert!(!runs.is_empty(), "host returned no font for Latin text");
        let run = &runs[0];
        eprintln!("latin -> {}", run.matched.describe());
        let mut lit = 0usize;
        run.font.draw(
            (16.0, 1.0),
            "Hello world",
            (2.0, 2.0),
            None,
            crate::font::TextAlignment::Left,
            |glyph| {
                let (width, height) = glyph.dimensions();
                for y in 0..height {
                    for x in 0..width {
                        if glyph.pixel_at((x, y)) > 0.0 {
                            lit += 1;
                        }
                    }
                }
            },
        );
        assert!(
            lit > 0,
            "matched font {} draws nothing",
            run.matched.describe()
        );
    }

    /// Diagnostic + invariant: every language/weight/italic request must be
    /// answered with host fonts that cover the whole text (no missing glyph,
    /// no panic, no hidden fallback font). The matched fonts are printed so a
    /// run can record which host font, collection index and axes were used.
    #[test]
    fn language_weight_and_mixed_requests_are_fully_covered() {
        if !is_available() {
            eprintln!("no host font interface on this platform; skipping");
            return;
        }
        let cases: &[(&str, &str, u16, bool)] = &[
            ("ja", "ねこ可以直接采集物品", 400, false),
            ("ja", "採集", 400, false),
            ("zh-Hans", "您能够在这里随意地采集物品喵！", 400, false),
            ("zh-Hant", "您能夠在這裡隨意地採集物品喵！", 700, false),
            ("en", "Hello world", 400, false),
            ("en", "Hello world", 700, true),
        ];
        for &(tag, text, weight, italic) in cases {
            let request = HostFontRequest {
                family: GenericFamily::Sans,
                style: FontStyle { weight, italic },
                language_tags: vec![tag.to_string()],
                text: text.to_string(),
            };
            let runs = resolve_runs(&request);
            assert!(!runs.is_empty(), "no font for {tag} {text:?}");
            let covered: usize = runs.iter().map(|run| run.byte_range.len()).sum();
            assert_eq!(covered, text.len(), "{tag} {text:?} is not fully covered");
            for run in &runs {
                eprintln!(
                    "{tag} weight={weight} italic={italic} {:?} -> {}",
                    text,
                    run.matched.describe()
                );
            }
        }

        // Mixed text: the language comes from the text itself, never from the
        // host's UI language.
        let mixed = "Hello 你好 ねこ 123";
        let request = HostFontRequest {
            family: GenericFamily::Sans,
            style: FontStyle::REGULAR,
            language_tags: detect_language(mixed, &[]),
            text: mixed.to_string(),
        };
        let runs = resolve_runs(&request);
        let covered: usize = runs.iter().map(|run| run.byte_range.len()).sum();
        assert_eq!(covered, mixed.len(), "mixed text is not fully covered");
        for run in &runs {
            eprintln!("mixed -> {}", run.matched.describe());
        }
    }

    /// Regression: one collection can hold several language variants of a
    /// family (PingFang: SC, TC, HK, …) and the PostScript name of a named
    /// instance is not in name ID 6, so the face has to be found by scanning
    /// every name record. Every language request must be answered with a face
    /// that can actually draw the text, and Simplified/Traditional Chinese
    /// must not share a face when the host offers both.
    #[test]
    #[cfg(target_os = "macos")]
    fn language_specific_faces_are_preferred_when_available() {
        if !is_available() {
            eprintln!("no host font interface on this platform; skipping");
            return;
        }
        let resolve = |tag: &str, text: &str| {
            let request = HostFontRequest {
                family: GenericFamily::Sans,
                style: FontStyle::REGULAR,
                language_tags: vec![tag.to_string()],
                text: text.to_string(),
            };
            resolve_runs(&request)
                .first()
                .map(|run| (run.matched.clone(), run.font.clone()))
                .expect("host returned no font")
        };
        let (hans, hans_font) = resolve("zh-Hans", "您能够在这里随意地采集物品喵！");
        let (hant, hant_font) = resolve("zh-Hant", "您能夠在這裡隨意地採集物品喵！");
        let (ja, ja_font) = resolve("ja", "ねこ可以直接采集物品");
        eprintln!("zh-Hans -> {}", hans.describe());
        eprintln!("zh-Hant -> {}", hant.describe());
        eprintln!("ja -> {}", ja.describe());

        // Every match must really draw its text.
        for (matched, font, text) in [
            (&hans, &hans_font, "您能够在这里随意地采集物品喵！"),
            (&hant, &hant_font, "您能夠在這裡隨意地採集物品喵！"),
            (&ja, &ja_font, "ねこ可以直接采集物品"),
        ] {
            let mut lit = 0usize;
            font.draw(
                (16.0, 1.0),
                text,
                (2.0, 2.0),
                None,
                crate::font::TextAlignment::Left,
                |glyph| {
                    let (width, height) = glyph.dimensions();
                    for y in 0..height {
                        for x in 0..width {
                            if glyph.pixel_at((x, y)) > 0.0 {
                                lit += 1;
                            }
                        }
                    }
                },
            );
            assert!(lit > 0, "{} draws nothing for {text:?}", matched.describe());
        }

        let families: Vec<String> = macos::available_family_names()
            .into_iter()
            .map(|name| name.to_ascii_lowercase())
            .collect();
        let has_simplified = families
            .iter()
            .any(|name| name_has_token(name, "sc") || name_has_token(name, "gb"));
        let has_traditional = families.iter().any(|name| {
            name_has_token(name, "tc") || name_has_token(name, "hk") || name_has_token(name, "big5")
        });
        if has_simplified && has_traditional {
            assert!(
                (hans.path.clone(), hans.index) != (hant.path.clone(), hant.index),
                "zh-Hans and zh-Hant must not share a face ({} vs {})",
                hans.describe(),
                hant.describe()
            );
        } else {
            eprintln!("host offers no distinct SC/TC families; only coverage is asserted");
        }

        for matched in [&hans, &hant, &ja] {
            let Some(post_script_name) = matched.post_script_name.as_deref() else {
                continue;
            };
            let Ok(bytes) = std::fs::read(&matched.path) else {
                continue;
            };
            assert_eq!(
                find_face_index(&bytes, post_script_name),
                Some(matched.index),
                "face {} of {} is not the one named {post_script_name}",
                matched.index,
                matched.path
            );
        }
    }

    #[test]
    fn host_interface_matches_and_covers_text() {
        if !is_available() {
            eprintln!("no host font interface on this platform; skipping");
            return;
        }
        let request = HostFontRequest {
            family: GenericFamily::Sans,
            style: FontStyle::REGULAR,
            language_tags: vec!["zh-Hant".to_string()],
            text: "您能夠在這裡隨意地採集物品喵！".to_string(),
        };
        let runs = resolve_runs(&request);
        assert!(!runs.is_empty(), "host returned no font for CJK text");
        let covered: usize = runs.iter().map(|run| run.byte_range.len()).sum();
        assert_eq!(covered, request.text.len(), "runs must cover the text");
        for run in &runs {
            eprintln!("matched: {}", run.matched.describe());
            assert!(!run.matched.path.is_empty());
        }
    }
}
