# Host system fonts

PomeHLE no longer ships any font. The guest's text is drawn with the **host's own
font library**:

- **Android**: the phone's installed fonts, through the NDK `AFontMatcher` /
  `AFont` API (API 29+, which is already this project's `minSdk`).
- **macOS**: Core Text.
- **Other desktops**: a scan of the system font directories.

Fonts that an App/IPA itself bundles are still loaded exactly as before and keep
their priority. What the guest *sees* (font names, default weight, fallback
order) is still decided by `runtime_os`; the host only supplies the glyphs.

## Selection rules (shared)

- A character counts as **covered** only when the font has a glyph **with an
  outline**. A cmap entry alone is not enough: some system fonts map characters
  to glyphs whose outlines cannot be read, and matching them would silently
  draw nothing. Whitespace and control characters need no outline.
- A matched face that cannot draw the text is rejected and the host is asked
  again, so the next system font is used; if nothing can draw a character, the
  normal missing-glyph path is used (no panic, no download, no hidden fallback
  font).
- The text is split into runs, one per font. Glyph id, advance, line breaking
  and drawing all use the same resolved stack, so they can never disagree.
- Language comes from the **text** first (kana → `ja`, Simplified/Traditional
  feature characters → `zh-Hans`/`zh-Hant`); the guest language tag is only
  used for ambiguous Han text. The host's UI language is never used.

## Platform providers

### Android

`AFontMatcher_create` / `setLocales` / `setStyle` / `match`, then
`AFont_getFontFilePath`, `AFont_getCollectionIndex`, `AFont_getWeight`,
`AFont_getLocale`, `AFont_getAxisCount` / `getAxisTag` / `getAxisValue`.
No brand name and no `/system/fonts` file name is hard-coded. If the matcher
returns a face that cannot be drawn, the directory scan below is used as a
fallback (`/system/fonts`, `/system/product/fonts`, `/system_ext/fonts`).

### macOS

1. The host's own font for the request: `CTFontCreateCopyWithAttributes` on the
   system UI font (a descriptor that only carries traits and languages makes
   Core Text answer with an arbitrary font), then `CTFontCreateForString`.
   Weight and italic are applied to the **matched** font with
   `CTFontCreateCopyWithSymbolicTraits` and only accepted when the variant keeps
   the family and is backed by a font file.
2. The host's default cascade list for the requested languages.
3. `CTFontManagerCopyAvailableFontFamilyNames`, preferring the family the host
   itself wanted (a hidden family such as `.PingFang UI TC` maps to the public
   `PingFang TC`), ranked by language tokens in the family name.

Collection face index: Core Text does not expose it, so it is resolved by
scanning **all** name records for the PostScript name (named instances keep it
in name IDs 513+ and `names().get(6)` returns localized records), then by
family name. Weight, italic and axis ranges are read from the file itself.

## Findings of this round

1. **Apple's reserved system fonts cannot be drawn.**
   `/System/Library/Fonts/SFNS.ttf` and
   `/System/Library/PrivateFrameworks/FontServices.framework/Resources/Reserved/PingFangUI.ttc`
   map characters in their cmap, but ttf-parser extracts no outline for them
   (0 segments for `H`, `A`, `中`). Core Text matches them for Latin and for
   Chinese, so text resolved to them rendered as nothing. Coverage now requires
   a drawable glyph, which rejects them and moves to the next system font.
   (`SFNSItalic.ttf` does have outlines and is still used for bold+italic Latin.)
2. **Core Text double release.** `describe_font()` replaced the font with a
   styled copy and released the original while its caller released it again,
   which crashed (SIGTRAP) on every bold request. `describe_font()` now owns the
   font and releases it exactly once.
3. **PingFangUI.ttc** has 32 faces (SC #0, TC #1, HK #2, MO #3, JA #4, then
   Display/Watch/Black), each with `WDTH`/`wght`/`HGHT` axes.

## Fonts actually hit on this Mac

| Request | Font | Face | Notes |
| --- | --- | --- | --- |
| `zh-Hans` 「您能够在这里随意地采集物品喵！」 | `/System/Library/Fonts/Hiragino Sans GB.ttc` | #0 | PingFang UI SC rejected (no outlines) |
| `zh-Hant` 「您能夠在這裡隨意地採集物品喵！」 | `…/AssetsV2/com_apple_MobileAsset_Font8/…/Baoli.ttc` | #1 | Core Text maps the public PingFang TC family to the reserved file, so the first drawable TC family is used |
| `ja` 「ねこ可以直接采集物品」, 「採集」 | `/System/Library/Fonts/ヒラギノ角ゴシック W4.ttc` | #1 | |
| `en` regular | `/System/Library/Fonts/HelveticaNeue.ttc` | #12 | SFNS.ttf rejected (no outlines) |
| `en` bold + italic | `/System/Library/Fonts/SFNSItalic.ttf` | #0 | axes `opsz=17, YAXS=430, wght=700` |
| mixed 「Hello 你好 ねこ 123」 | Helvetica Neue #12 + Hiragino Kaku Gothic W4 #1 | | two runs |

## Verification

Build environment: `export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$HOME/.cargo/bin:$PATH"`,
`CMAKE_POLICY_VERSION_MINIMUM=3.5`.

| Check | Command | Result |
| --- | --- | --- |
| Library tests | `cargo test --lib` | 426 passed / 0 failed / 20 ignored |
| Host font tests | `cargo test --lib host_fonts -- --nocapture` | 8 passed |
| ARM64 Fieldrunners cold start | `cargo test --lib arm64_session::game_tests::arm64_fieldrunners_strict_cold_start_reaches_map_selection -- --ignored --exact --nocapture --test-threads=1` | pass (`popup="map_selection"`) |
| ARM64 visible map | `…arm64_fieldrunners_strict_start_draws_visible_map…` | pass (`green_pixels=58745`, stable after 2 s) |
| ARM64 tower placement | `…arm64_fieldrunners_strict_tower_placement…` | pass (resources 15 → 10, `damage_events=189`) |
| ARM64 tower rejection | `…arm64_fieldrunners_strict_tower_rejection…` | pass (occupied tile refused, resources unchanged) |
| Tiny.framework | `cargo test --lib arm64_session::tests::arm64_embedded_framework_loads_tiny_framework -- --exact --nocapture` | pass (load, principal class, 4242, repeat load, missing bundle, bad Mach-O reports an error) |
| Minimal ARM64 app | `cargo test --lib arm64_session::tests::minimal_arm64_ios11_app_launches_and_handles_touch -- --ignored --exact --nocapture` | pass (`touchCount after one touch: 1`) |
| Default ARMv7 Fieldrunners window | `/tmp/font_32bit_windows.sh` | pass, `Loading armv7 slice for "Fieldrunners"` |
| ARMv6 HoldEm window | same script | pass, `Loading armv6 slice for "HoldEm"` |

The strict tests need `POMEHLE_ARM64_EXPERIMENTAL=1`,
`POMEHLE_ARM64_DEEP_FOUNDATION=0`, `POMEHLE_ARM64_APP_BUNDLE` and
`POMEHLE_ARM64_TEST_DOCUMENTS`. `arm64_fieldrunners_strict_interaction_reaches_game_hud`
is the historical diagnostic already marked outdated in `arm64.md` §8.1 and was
not used.

Text drawn with host fonts is visible in the guest: the ARM64 strict run logs
`arm64 text: wrote 1939 lit bytes into 1024x64` for
"Touch the screen to begin play", and the framebuffer capture shows the HUD
strings (`$ 15`, `20`, `Touch the screen to begin play`).

Build identifiers:

- macOS binary `target/debug/PomeHLE`
  SHA-256 `1729365d28f3320a45375304c22e966f0fea7230e955002cb134b7f558f6023d`
- Android debug `android/app/build/outputs/apk/debug/app-debug.apk` (48 entries)
- Android release `android/app/build/outputs/apk/release/app-release.apk`
  (47 entries, 68 MB)
- Gradle 8.11.1, NDK 28.2.13676358, `minSdk 29`, `compileSdk`/`targetSdk 36`,
  `abiFilters("arm64-v8a")`, `APP_PLATFORM=android-29`, cargo-ndk 3.5.4.

### APK font inventory

Both APKs were checked after the final build:

- entries matching `*.ttf|*.otf|*.ttc|*.otc|*.woff|*.woff2`: **0**
- `assets/` contains only `PomeHLE_default_options.txt` and `PomeHLE_dylibs/*`
- `lib/arm64-v8a/libPomeHLE.so` contains **no** `PomeHLE_fonts`, `Liberation`,
  `NotoSans` or `OPPO Sans` string, and imports
  `AFontMatcher_create/destroy/match/setLocales/setStyle` and `AFont_get*`.

The release APK is signed with the **Android debug** certificate
(SHA-256 `b696696b89e238fb11cfa518aaeecb27babd2af44810ea0c2af40f373b6366ad`)
because no keystore was supplied; it is not a publishable build.

## On-device verification (2026-12-16, Huawei SUP-AL90a / Mate 70 Air)

Device: `SUP-AL90a` (HUAWEI, EmotionUI 15.0.0, Android 12 / SDK 31,
`arm64-v8a`, GPU `Maleoon 920A`), wireless ADB at `172.20.10.6:5555`.

The user's release-signed `org.pomehle.android` (v1.3.2-6-ga2f6eda3) was **not**
touched: the new build cannot be installed over it (different signing key), and
uninstalling it would have destroyed its saves. The project's own test package
was rebuilt from the same source and installed instead:

```
POMEHLE_BRANDING=hyperhlesync "$GRADLE" -p android assembleRelease --offline
adb -s 172.20.10.6:5555 install -r android/app/build/outputs/apk/release/app-release.apk
```

Installed: `org.pomehle.android.hyperhlesync` **v1.4.0-21-gca1a279a**, 68 MB,
0 font entries, no font strings in `lib/arm64-v8a/libPomeHLE.so`,
`AFontMatcher_*` imported (same inventory as the two APKs above).

### What actually ran on the phone

The Android provider (`AFontMatcher`) is exercised at runtime, and every
distinct font hit is logged by `log_first_match` with path, collection index,
axes, weight and italic:

```
PomeHLE::host_fonts: host font: using /system/fonts/HarmonyOS_Sans.ttf#0 (?, axes=wght=400, weight=400, italic=false)
```

That is the phone's own system font, with its variable `wght` axis preserved
and collection index 0 — no PomeHLE-bundled font is involved. It was hit while
running Inotia2 1.1.7 and Modern Combat 4 1.2.1 on the device.

Device screens (archived below): Inotia2 title + menu, Modern Combat 4 title
with 「觸摸屏幕繼續」, 百鬼大戦絵巻 Japanese menu, HoldEm English menu,
IchimenBancho title, DNF splash, and PomeHLE's own pause menu.

### What the device run did *not* show

- **No CJK host-font hit.** Every game tried draws its CJK text from its own
  assets: 百鬼大戦絵巻's Japanese menu produced no font request at all, and
  Modern Combat 4 logged `open(.../data/2d/fonts/wqyzenhei.ttf) failed` (its own
  CJK font is missing from that bundle) while its 「觸摸屏幕繼續」 prompt still
  rendered, i.e. from an app texture. Inotia2's menu uses an app-embedded font,
  which correctly keeps priority over host fonts.
- **MHP2G 1.00.09 on the phone is the Japanese build** (only `ja.lproj`; the
  string 「您能夠在這裡隨意地採集物品喵！」 is not in the bundle), and it exits
  about 30 s after start, before any font request — PomeHLE's `NSURLConnection`
  is a TODO stub, so its Capcom reachability check fails. The reported
  Traditional Chinese line therefore could not be re-tested on this device
  either.
- The guest's preferred languages are reported as `["zh-Hans"]` (phone locale);
  apps without a Chinese localization fall back to English, as logged by
  `ns_locale`.

## Not verified

- **CJK host-font selection on a real phone** (zh-Hans / zh-Hant / ja), plus
  bold/italic weights and mixed runs on device: no game installed on the phone
  draws CJK through `UIFont`/`CTFont`, and the ARM64 text test apps cannot run
  on Android because the experiment is gated by the `POMEHLE_ARM64_EXPERIMENTAL`
  environment variable, which cannot be set for an Android app process. These
  remain verified on macOS and by the unit tests only.
- **MHP2G 1.00.09 (Traditional Chinese)** is not on this machine and the phone's
  copy is the Japanese build, so the reported line
  「您能夠在這裡隨意地採集物品喵！」 was not re-tested inside that game. The same
  text is covered by the host-font unit tests.
- **Two-brand comparison**: only this Huawei device was available.
- No second (non-macOS/Android) platform was run.
- `dev-scripts/lint.sh` was not run this round.

## Known limitation

On this Mac, Traditional Chinese resolves to **Baoli TC** instead of PingFang
TC: Core Text maps the public PingFang family to the reserved
`PingFangUI.ttc`, which cannot be drawn, and the family enumeration then picks
the first drawable TC family. Reaching the drawable `PingFang.ttc` in
`/System/Library/AssetsV2/com_apple_MobileAsset_Font8` would need a scan of that
asset store (about 1.1 GB), which was deliberately not implemented.

## Evidence

`dev-docs/arm64-evidence/`:

- `host-fonts-arm64-strict-visible-map.png`, `host-fonts-arm64-strict-tower-placed.png`,
  `host-fonts-arm64-strict-map-selection.png`
- `host-fonts-fieldrunners-armv7-window.png` / `.log`
- `host-fonts-holdem-armv6-window.png` / `.log`
- `host-fonts-macos-verify.log`, `host-fonts-android-debug-build.log`,
  `host-fonts-android-release-build.log`,
  `host-fonts-android-hyperhlesync-build.log`
- Huawei `SUP-AL90a` on-device run: `host-fonts-device-inotia2-title.png`,
  `host-fonts-device-inotia2-menu.png`,
  `host-fonts-device-mc4-zh-hant-title.png`,
  `host-fonts-device-hyakki-ja-menu.png`,
  `host-fonts-device-holdem-en-menu.png`,
  `host-fonts-device-ichimenbancho-title.png`,
  `host-fonts-device-dnf-splash.png`,
  `host-fonts-device-pomehle-menu.png`, and the matching
  `host-fonts-device-*.log` files (Inotia2, Modern Combat 4, MHP2G, Inotia3,
  DNF, BUG PANIC, 百鬼大戦絵巻)
