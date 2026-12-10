# PomeHLE: notes for coding agents

This is **PomeHLE**, an unofficial fork of [touchHLE](https://github.com/touchHLE/touchHLE) (a high-level emulator for iPhone OS apps) with extra fixes for specific games, such as Inotia 1 and 2. Changes in this fork are AI-assisted. Upstream touchHLE does not accept AI-generated code (see `CONTRIBUTING.md`), so never submit anything from this fork upstream.

## Agent workflow

- Follow the [multi-agent development protocol](dev-docs/agent-workflow.md).
  The agent answering the user leads the work and independently reviews the
  result. Prefer CodeBuddy for delegated work when available.
- Assign routine Git work to CodeBuddy CLI when available, including required
  checks and user-authorized commits and pushes. The lead specifies the files
  and destination branch, then independently verifies the commit and remote
  result. Do not push without the user's authorization.
- Give each worker an explicit task ID, scope and acceptance criteria.
  Record evidence, decisions and pending tasks in the
  [game compatibility log](dev-docs/game-compatibility.md).
- Keep worker edits isolated. Follow the build, device and release
  authorization requirements below.

## Scope

- PomeHLE emulates **32-bit ARM** (armv6/armv7) apps from the iPhone OS 2–4 era. Guest pointers are 32-bit throughout (`src/mem.rs`), and the CPU backend is dynarmic's A32 JIT. 64-bit-only (arm64) apps can't run.
- Game-specific workarounds should check that they are running the expected code (e.g. compare a function's start bytes) before patching or calling into the game.
- Don't commit app files (`PomeHLE_apps/*.ipa` or `PomeHLE_apps/*.app`) or bundle them into builds.
- Install games by extracting the IPA into a `.app` bundle and launch the
  extracted bundle, including during compatibility work.

## Building and testing

- When the user has paused a game, obtain the gameplay image using
  **Screenshot** in PomeHLE's pause menu. Keep the game paused and use the
  saved game frame instead of taking a screenshot of the device screen.
- The user authorizes the agent to perform an in-scope device action that
  requires at most two taps in total, such as tapping **Screenshot** in the
  pause menu. Leave actions requiring more than two taps to the user.
- For wireless ADB debugging over a phone hotspot, automatically discover the
  phone's IP on the same Wi-Fi subnet as the Mac (restarting the ADB server if
  needed after network switches).
- Test APKs (`org.pomehle.android.hyperhlesync`) may be built and installed
  directly onto the connected Android device without waiting for confirmation;
  only ask the user when on-device testing requires more than two taps.
- During game adaptation, iterate locally on macOS first (extracting IPAs into a temporary directory outside the repo) until startup crashes and missing-API panics are cleared, then build and install the Android test APK onto a real Android phone to verify before committing.
- Before pushing: run `dev-scripts/lint.sh` and `dev-scripts/format.sh --check`. Formatting of C/Objective-C test code must satisfy clang-format (macOS 23, older on Linux/Windows), so keep both in mind.
- macOS builds with Homebrew CMake 4.x need `CMAKE_POLICY_VERSION_MINIMUM=3.5` (the bundled openal-soft and libxml2 CMakeLists predate 3.5).
- After moving or renaming the repository, touch the local crates' build scripts (`find src -name build.rs -exec touch {} \;`). Their cached build-script binaries embed the old `CARGO_MANIFEST_DIR`, so `cc`/`cmake` keep pointing at the previous checkout until they recompile.
- Android: `dev-scripts/build-android-uf.sh` builds a signed APK (package `org.pomehle.android`). The person running it enters the keystore password; never store or pass secrets yourself.
- The Android emulator's OpenGL ES 1.1 translation has bugs that real phones don't.

## Releases

Only the Android APK is shipped; there is no CI package build anymore (the
build workflow was removed). Release flow, all local:

1. Commit and push the approved changes.
2. Push the tag `vX.Y.Z`.
3. Build the APK locally: `dev-scripts/build-android-uf.sh` (enters keystore password itself).
4. Upload it to the draft release: `GH_REPO=shawnw67/PomeHLE dev-scripts/upload-release-draft.sh vX.Y.Z /path/to/PomeHLE_vX.Y.Z_Android_AArch64.apk`.

Existing draft notes are preserved; published releases are not modified.
Review the draft and add English release notes before publishing.
