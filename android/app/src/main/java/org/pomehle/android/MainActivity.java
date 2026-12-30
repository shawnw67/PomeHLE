/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 *
 * Parts of this file are derived from SDL 2's Android project template, which
 * has a different license. Please see vendor/SDL/LICENSE.txt for details.
 */
package org.pomehle.android;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.util.SparseArray;
import android.view.Display;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.widget.Toast;
import android.widget.TextView;
import android.widget.RelativeLayout;
import android.graphics.Color;
import android.graphics.Typeface;

import java.io.File;
import java.util.HashSet;

import org.libsdl.app.SDLActivity;

/**
 * A wrapper class over SDLActivity
 */

public class MainActivity extends SDLActivity {
    // Public accessor for SDLActivity's protected static mSingleton, so
    // helper classes in this package (HostMedia) can reach the Activity.
    public static android.app.Activity getActivity() {
        return mSingleton;
    }

    /**
     * The command-line arguments for PomeHLE (the app path and options),
     * set by LauncherActivity.
     */
    public static final String EXTRA_ARGS = "org.pomehle.android.ARGS";
    /** The game's key in the launcher's library, for counting play time. */
    public static final String EXTRA_LIBRARY_KEY = "org.pomehle.android.LIBRARY_KEY";
    static final String EXTRA_GAME_NAME = "org.pomehle.android.GAME_NAME";
    static final String EXTRA_GAME_BUNDLE = "org.pomehle.android.GAME_BUNDLE";

    private final HashSet<Long> gameControllerKeys = new HashSet<>();
    private GameMenu gameMenu;
    private boolean fastForward;

    private native void nativeSetGameMenu(boolean paused, boolean fastForward);
    private native void nativeClearGameInput();
    native int nativeHeldGameInputState();
    native int nativeToggleHeldGameInput();

    void updateGameMenuState(boolean paused) {
        nativeSetGameMenu(paused, fastForward);
    }

    void toggleGameSpeed() {
        fastForward = !fastForward;
        updateGameMenuState(gameMenu.isOpen());
        Toast.makeText(this, fastForward ? R.string.pause_speed_fast : R.string.pause_speed_normal,
            Toast.LENGTH_SHORT).show();
    }

    boolean isFastForward() {
        return fastForward;
    }

    String gameName() {
        return getIntent().getStringExtra(EXTRA_GAME_NAME);
    }

    String gameBundleId() {
        return getIntent().getStringExtra(EXTRA_GAME_BUNDLE);
    }

    /// When the game last came to the foreground, or 0 while it's not there.
    private long resumedAt;

    /// Lets the local multiplayer see other players' rooms: many devices drop
    /// broadcast packets to save power unless an app asks for them.
    private WifiManager.MulticastLock multicastLock;

    private boolean hasArgs() {
        return getIntent() != null && getIntent().getStringArrayExtra(EXTRA_ARGS) != null;
    }

    @Override
    protected String[] getArguments() {
        String[] args = getIntent() != null ? getIntent().getStringArrayExtra(EXTRA_ARGS) : null;
        return args != null ? args : new String[0];
    }

    @Override
    protected void attachBaseContext(Context base) {
        super.attachBaseContext(Languages.wrap(base));
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        // Use the whole screen, including the area beside a display cutout
        // (e.g. a front camera). Otherwise Android leaves that area empty in
        // landscape and the app content isn't centered on the screen.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            WindowManager.LayoutParams attrs = getWindow().getAttributes();
            attrs.layoutInDisplayCutoutMode =
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            getWindow().setAttributes(attrs);
        }
        preferSixtyHertz();
        super.onCreate(savedInstanceState);
        if (!hasArgs()) {
            // Started without an app (e.g. from the notification after
            // PomeHLE was closed): the launcher is where to pick one.
            startActivity(new Intent(this, LauncherActivity.class));
            finish();
            return;
        }
        hideSystemBars();
        org.libsdl.app.PomeHleTextEdit.install(this);
        if (mLayout != null && mSurface != null) {
            gameMenu = new GameMenu(this, mLayout, mSurface);
        }
        installNoiseMarker();
        acquireMulticastLock();
    }

    private void acquireMulticastLock() {
        try {
            WifiManager wifi = (WifiManager) getApplicationContext()
                .getSystemService(Context.WIFI_SERVICE);
            multicastLock = wifi.createMulticastLock("PomeHLE local multiplayer");
            multicastLock.setReferenceCounted(false);
            multicastLock.acquire();
        } catch (Throwable e) {
            // Not essential: rooms can still be found on many devices.
            multicastLock = null;
        }
    }

    private native void nativeMarkAudioNoise();

    private void installNoiseMarker() {
        boolean enabled = false;
        for (String arg : getArguments()) {
            enabled |= arg.startsWith("--audio-test=");
        }
        if (!enabled || mLayout == null) {
            return;
        }
        final float density = getResources().getDisplayMetrics().density;
        TextView marker = new TextView(this);
        marker.setText(R.string.mark_noise);
        marker.setTextColor(GameDialog.TEXT);
        marker.setTextSize(12);
        marker.setTypeface(Typeface.DEFAULT_BOLD);
        marker.setPadding((int) (14 * density), (int) (7 * density),
            (int) (14 * density), (int) (7 * density));
        marker.setFocusable(false);
        marker.setSoundEffectsEnabled(false);
        marker.setHapticFeedbackEnabled(false);
        marker.setBackground(GameDialog.shape(this, 0xCC16161A, 16, GameDialog.BORDER));
        marker.setElevation(4 * density);
        GameDialog.addPressFeedback(marker);
        marker.setOnClickListener(v -> {
            nativeMarkAudioNoise();
            Toast.makeText(this, R.string.noise_marked, Toast.LENGTH_LONG).show();
        });
        RelativeLayout.LayoutParams params = new RelativeLayout.LayoutParams(-2, -2);
        params.addRule(RelativeLayout.ALIGN_PARENT_TOP);
        params.addRule(RelativeLayout.CENTER_HORIZONTAL);
        int topMargin = (int) (10 * density);
        WindowInsets insets = mLayout.getRootWindowInsets();
        if (insets != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P
                && insets.getDisplayCutout() != null) {
            topMargin = Math.max(topMargin, insets.getDisplayCutout().getSafeInsetTop());
        }
        params.topMargin = topMargin;
        mLayout.addView(marker, params);
    }

    /**
     * Replaces SDL's stock system AlertDialog for crash/error popups and
     * in-game alert boxes with PomeHLE's unified dark-glass {@link GameDialog}.
     */
    @Override
    protected void messageboxCreateAndShow(Bundle args) {
        if (isFinishing() || isDestroyed()) {
            synchronized (messageboxSelection) {
                messageboxSelection.notify();
            }
            return;
        }
        final int flags = args.getInt("flags", 0);
        final boolean isError = (flags & 0x00000010) != 0; // SDL_MESSAGEBOX_ERROR
        final String rawTitle = args.getString("title", "");
        final String rawMessage = args.getString("message", "");
        final int[] buttonFlags = args.getIntArray("buttonFlags");
        final int[] buttonIds = args.getIntArray("buttonIds");
        final String[] buttonTexts = args.getStringArray("buttonTexts");

        final String crashPrefix = "PomeHLE crashed with the following error: ";
        final boolean isCrashDialog = isError
            && ("PomeHLE crashed!".equals(rawTitle) || rawMessage.startsWith(crashPrefix));
        final String displayTitle = isCrashDialog
            ? getString(R.string.crash_title)
            : (rawTitle.isEmpty() ? BuildConfig.APP_NAME : rawTitle);
        final String detailText = rawMessage.startsWith(crashPrefix)
            ? rawMessage.substring(crashPrefix.length()).trim()
            : rawMessage;

        final GameDialog panel = new GameDialog(this, displayTitle, isError);
        if (isError) {
            if (isCrashDialog) {
                panel.message(getString(R.string.crash_subtitle));
            }
            if (!detailText.isEmpty()) {
                panel.codeBlock(detailText);
                TextView copyBtn = GameDialog.button(
                    this, getString(R.string.crash_copy_error), false);
                GameDialog.addPressFeedback(copyBtn);
                copyBtn.setOnClickListener(v -> {
                    ClipboardManager clipboard = getSystemService(ClipboardManager.class);
                    if (clipboard != null) {
                        clipboard.setPrimaryClip(ClipData.newPlainText("PomeHLE error", detailText));
                        Toast.makeText(this, R.string.copied, Toast.LENGTH_SHORT).show();
                    }
                });
                panel.content(copyBtn);
            }
        } else if (!rawMessage.isEmpty()) {
            panel.message(rawMessage);
        }

        final int count = buttonTexts != null && buttonIds != null
            ? Math.min(buttonTexts.length, buttonIds.length)
            : 0;
        if (count > 2) {
            panel.setStackedActions(true);
        }

        final SparseArray<View> keyMapping = new SparseArray<>();
        int defaultPrimary = -1;
        for (int i = 0; i < count; i++) {
            int bFlag = (buttonFlags != null && i < buttonFlags.length) ? buttonFlags[i] : 0;
            if ((bFlag & 0x00000001) != 0) {
                defaultPrimary = i;
                break;
            }
        }
        if (defaultPrimary < 0 && count > 0) {
            defaultPrimary = count - 1;
        }

        for (int i = 0; i < count; i++) {
            final int id = buttonIds[i];
            final int bFlag = (buttonFlags != null && i < buttonFlags.length) ? buttonFlags[i] : 0;
            String label = buttonTexts[i];
            if (isCrashDialog) {
                if ("Open PomeHLE directory".equals(label)) {
                    label = getString(R.string.crash_open_directory);
                } else if ("Close".equals(label)) {
                    label = getString(R.string.close);
                }
            }
            boolean primary = i == defaultPrimary;
            TextView button = panel.actionText(label, primary, () -> messageboxSelection[0] = id);
            if ((bFlag & 0x00000001) != 0) {
                keyMapping.put(KeyEvent.KEYCODE_ENTER, button);
            }
            if ((bFlag & 0x00000002) != 0) {
                keyMapping.put(KeyEvent.KEYCODE_ESCAPE, button);
            }
        }

        panel.dialog.setCancelable(false);
        panel.dialog.setCanceledOnTouchOutside(false);
        panel.dialog.setOnDismissListener(unused -> {
            synchronized (messageboxSelection) {
                messageboxSelection.notify();
            }
            hideSystemBars();
        });
        panel.dialog.setOnKeyListener((d, keyCode, event) -> {
            View mapped = keyMapping.get(keyCode);
            if (mapped != null) {
                if (event.getAction() == KeyEvent.ACTION_UP) {
                    mapped.performClick();
                }
                return true;
            }
            if (keyCode == KeyEvent.KEYCODE_BUTTON_B) {
                if (event.getAction() == KeyEvent.ACTION_UP) {
                    d.dismiss();
                }
                return true;
            }
            if (keyCode == KeyEvent.KEYCODE_BUTTON_A) {
                if (event.getAction() == KeyEvent.ACTION_UP) {
                    View focus = panel.dialog.getCurrentFocus();
                    if (focus != null && focus.isClickable() && !focus.onCheckIsTextEditor()) {
                        focus.performClick();
                    }
                }
                return true;
            }
            return false;
        });

        try {
            panel.show();
        } catch (Throwable e) {
            synchronized (messageboxSelection) {
                messageboxSelection.notify();
            }
        }
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) {
            hideSystemBars();
        }
    }

    // PomeHLE's window isn't an SDL "fullscreen" window on Android (see
    // Window::new in src/window.rs for why), so SDL doesn't hide the status
    // and navigation bars. Do it here instead, the same way SDL would.
    @SuppressWarnings("deprecation")
    void hideSystemBars() {
        try {
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN);
            getWindow().getDecorView().setSystemUiVisibility(
                View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                | View.SYSTEM_UI_FLAG_FULLSCREEN
                | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
        } catch (Throwable e) {
            // Not essential.
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (isFinishing()) {
            return;
        }
        resumedAt = SystemClock.elapsedRealtime();
        if (gameMenu != null && gameMenu.isOpen()) {
            updateGameMenuState(true);
        }
        hideSystemBars();
        // Started while PomeHLE is in the foreground, since Android doesn't
        // allow starting foreground services from the background.
        try {
            startService(new Intent(this, KeepAliveService.class));
        } catch (Throwable e) {
            // Not essential.
        }
    }

    // How long to wait for PomeHLE to quit before ending the process anyway.
    // Apps normally finish saving within a second, but some never finish
    // quitting (e.g. Grand Theft Auto: Vice City), and waiting longer just
    // keeps the game on screen.
    private static final long QUIT_TIMEOUT_MS = 2000;

    @Override
    protected void onPause() {
        // PomeHLE pauses the game while it's in the background, so only
        // foreground time is play time.
        String key = getIntent() != null ? getIntent().getStringExtra(EXTRA_LIBRARY_KEY) : null;
        if (key != null && resumedAt != 0) {
            File dir = getExternalFilesDir(null);
            Library.addPlayTime(dir != null ? dir : getFilesDir(), key,
                (SystemClock.elapsedRealtime() - resumedAt) / 1000);
        }
        resumedAt = 0;
        if (gameMenu != null && gameMenu.isOpen()) {
            updateGameMenuState(false);
        }
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        if (gameMenu != null) {
            gameMenu.destroy();
            nativeClearGameInput();
            nativeSetGameMenu(false, false);
        }
        // SDLActivity tells PomeHLE to quit and waits for it, which gives the
        // app a chance to save (applicationWillTerminate:). The service keeps
        // the process alive meanwhile, so only stop it afterwards.
        // But it waits without a time limit: if PomeHLE never finishes (e.g.
        // after the app crashes while quitting), this process would stay stuck
        // and opening a game again would just show it, so end it after a while
        // regardless.
        if (!isChangingConfigurations()) {
            Thread watchdog = new Thread(() -> {
                SystemClock.sleep(QUIT_TIMEOUT_MS);
                android.os.Process.killProcess(android.os.Process.myPid());
            });
            watchdog.setDaemon(true);
            watchdog.start();
        }
        super.onDestroy();
        if (multicastLock != null) {
            multicastLock.release();
        }
        try {
            stopService(new Intent(this, KeepAliveService.class));
        } catch (Throwable e) {
            // Not essential.
        }
        // This activity has its own process (see AndroidManifest.xml), and
        // PomeHLE isn't made to be started twice in one process, so end it.
        // Android then returns to the launcher.
        if (!isChangingConfigurations()) {
            android.os.Process.killProcess(android.os.Process.myPid());
        }
    }

    // iPhone OS apps never run at more than 60 frames per second, and
    // PomeHLE composites the screen at 60Hz. On phones with a 90Hz, 120Hz
    // or 144Hz display, that makes frames take an uneven number of refreshes
    // (stutter) and wastes battery, so ask for a 60Hz display mode with the
    // same resolution, if there is one.
    @SuppressWarnings("deprecation")
    private void preferSixtyHertz() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) {
            return;
        }
        try {
            Display display = getWindowManager().getDefaultDisplay();
            Display.Mode current = display.getMode();
            for (Display.Mode mode : display.getSupportedModes()) {
                if (mode.getPhysicalWidth() == current.getPhysicalWidth()
                    && mode.getPhysicalHeight() == current.getPhysicalHeight()
                    && Math.abs(mode.getRefreshRate() - 60.0f) < 1.0f) {
                    WindowManager.LayoutParams attrs = getWindow().getAttributes();
                    attrs.preferredDisplayModeId = mode.getModeId();
                    getWindow().setAttributes(attrs);
                    return;
                }
            }
        } catch (Throwable e) {
            // Not essential, and this runs during startup, so never let it
            // crash PomeHLE.
        }
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        int key = event.getKeyCode();
        boolean controller = (event.getSource() & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD;
        if ((key == KeyEvent.KEYCODE_BACK
                && (event.getSource() & InputDevice.SOURCE_MOUSE) != InputDevice.SOURCE_MOUSE)
                || (controller && (key == KeyEvent.KEYCODE_BUTTON_MODE || key == KeyEvent.KEYCODE_MENU))) {
            if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) {
                onBackPressed();
            }
            return true;
        }
        long controllerKey = ((long) event.getDeviceId() << 32) | (key & 0xffffffffL);
        if (gameMenu != null && gameMenu.isOpen()) {
            if (controller && event.getAction() == KeyEvent.ACTION_UP
                    && gameControllerKeys.remove(controllerKey)) {
                SDLActivity.handleKeyEvent(mSurface, key, event, null);
                return true;
            }
            // Keep guest inputs in SDL while playing and Android focus navigation
            // in charge while the host overlay is open.
            if (gameMenu.handleKey(event)) {
                return true;
            }
            return getWindow().superDispatchKeyEvent(event) || controller;
        }
        if (controller && event.getAction() == KeyEvent.ACTION_DOWN) {
            gameControllerKeys.add(controllerKey);
        } else if (controller && event.getAction() == KeyEvent.ACTION_UP) {
            gameControllerKeys.remove(controllerKey);
        }
        return super.dispatchKeyEvent(event);
    }

    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent event) {
        if (gameMenu != null && gameMenu.isOpen()
                && event.isFromSource(InputDevice.SOURCE_JOYSTICK)) {
            return gameMenu.handleStick(event);
        }
        return super.dispatchGenericMotionEvent(event);
    }

    @Override
    public void onBackPressed() {
        if (gameMenu == null) {
            finish();
        } else if (gameMenu.isOpen()) {
            gameMenu.close();
        } else {
            gameMenu.open();
        }
    }

    @Override
    public void superOnBackPressed() {
        onBackPressed();
    }

    @Override
    protected String[] getLibraries() {
        return new String[]{
            "SDL2",
            "PomeHLE"
        };
    }
}
