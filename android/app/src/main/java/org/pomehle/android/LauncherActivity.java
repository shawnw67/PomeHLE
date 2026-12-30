/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
package org.pomehle.android;

import android.app.Activity;
import android.app.Dialog;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.res.ColorStateList;
import android.content.res.Configuration;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.Insets;
import android.graphics.Color;
import android.graphics.ColorFilter;
import android.graphics.LinearGradient;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.RenderEffect;
import android.graphics.Shader;
import android.graphics.Typeface;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.DocumentsContract;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import android.text.Editable;
import android.text.TextUtils;
import android.text.TextWatcher;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.util.Log;
import android.widget.BaseAdapter;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.GridView;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.io.RandomAccessFile;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.Executor;
import java.util.concurrent.Executors;
import java.util.function.BiConsumer;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;
import java.util.zip.ZipEntry;
import java.util.zip.ZipInputStream;
import java.util.zip.ZipOutputStream;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * PomeHLE's launcher on Android: lists the apps, imports new ones, and lets
 * the quick options be changed, then starts MainActivity (PomeHLE proper,
 * which runs in its own process) with the chosen app.
 *
 * This replaces the app picker (src/environment/app_picker.rs) on Android.
 * That one is an emulated iPhone OS app, so it's drawn at 320×480 and scaled
 * up, which makes it blurry and leaves black bars on modern screens. This
 * activity is drawn at the screen's real resolution and fills any shape of
 * screen, in either orientation.
 */
public class LauncherActivity extends Activity {
    static {
        System.loadLibrary("SDL2");
        System.loadLibrary("PomeHLE");
    }

    /** See src/android_launcher.rs. */
    private static native byte[] nativeScanApps(String appsDir, String iconsDir, String languages);
    private static native byte[] nativeUnpackIpa(int fd, String dest);
    private static native int nativeUnpackProgress();
    private static native byte[] nativeCopyrightText(android.content.res.AssetManager assets);
    private static native byte[] nativeVersion();
    private static native byte[] nativeImportPspSave(byte[] file, byte[] sfo, byte[] current);

    private static final String TAG = "PomeHLELauncher";
    /// Must match NOT_SEEKABLE_ERROR in src/fs/bundle.rs.
    private static final String UNPACK_NOT_SEEKABLE = "not seekable";
    private static final String APPS_DIR = "PomeHLE_apps";
    private static final String LOG_FILE = "PomeHLE_log.txt";
    private static final String[] WALLPAPER_FILES = {
        "PomeHLE_wallpaper.png", "PomeHLE_wallpaper.jpg", "PomeHLE_wallpaper.jpeg",
    };
    private static final int REQUEST_IMPORT = 1;
    private static final int REQUEST_IMPORT_SAVE = 2;
    private static final int REQUEST_EXPORT_SAVE = 3;
    private static final int REQUEST_IMPORT_PSP_SAVE_FOLDER = 4;
    private static final int REQUEST_IMPORT_PSP_SAVE_FILES = 5;
    private static final String MHP2G_BUNDLE_ID = "jp.co.capcom.mhp2gjp";
    /// Monster Hunter Freedom Unite, P2G's Western release (same engine).
    private static final String MHFU_BUNDLE_ID = "jp.co.capcom.mhp2gwd";
    /// The folders (in PSP/SAVEDATA) of the PSP saves that can be imported
    /// into either game: MHP2G, and Freedom Unite in North America and Europe.
    private static final String[] PSP_SAVE_FOLDERS = {"ULJM05500", "ULUS10391", "ULES01213"};
    /// Where PomeHLE keeps each app's data (see src/paths.rs), in a folder
    /// named after the app's bundle identifier.
    private static final String SANDBOX_DIR = "PomeHLE_sandbox";
    /// Saves are backed up here before importing others over them.
    private static final String SAVE_BACKUPS_DIR = "PomeHLE_save_backups";
    /// Exported saves go here if the system can't ask where to save them.
    private static final String SAVE_EXPORTS_DIR = "PomeHLE_save_exports";
    /// Added to exported saves, to tell which app they're for.
    private static final String SAVE_MARKER = "PomeHLE_save.txt";
    private static final String LEGACY_SAVE_MARKER = "PomeHLE_save.txt";

    /// The newest release of this fork, checked for updates.
    private static final String LATEST_RELEASE_URL =
        "https://api.github.com/repos/shawnw67/PomeHLE/releases/latest";
    private static final String PREFS = "launcher";
    private static final String PREF_CHECK_UPDATES = "checkUpdates";
    private static final String PREF_SHOW_POSTERS = "displayGamePosters";
    private static final Executor POSTER_DOWNLOADS = Executors.newSingleThreadExecutor();
    private static final Executor LIBRARY_SCANS = Executors.newSingleThreadExecutor();
    private static final String PREF_IGNORED_VERSION = "ignoredUpdateVersion";
    private static final String PREF_P2G_WIDE = "p2gExpandedView";
    private static final String PREF_MHFU_WIDE = "mhfuExpandedView";

    /// Matches either the exact bundle ID or a re-signed variant with a
    /// dot-separated suffix (e.g. `jp.co.capcom.mhp2gjp.tb.<team>`).
    private static boolean isBundleVariant(String bundleId, String baseId) {
        return bundleId != null
            && (baseId.equals(bundleId) || bundleId.startsWith(baseId + "."));
    }

    /// The games P2G's expanded view (--p2g-wide-screen) supports, and where
    /// each one's choice is kept.
    private static String expandedViewPref(String bundleId) {
        if (isBundleVariant(bundleId, MHP2G_BUNDLE_ID)) {
            return PREF_P2G_WIDE;
        }
        if (isBundleVariant(bundleId, MHFU_BUNDLE_ID)) {
            return PREF_MHFU_WIDE;
        }
        return null;
    }
    private static final String PREF_DEVICE_PROFILE = "deviceProfile";
    private static final String PREF_APP_DEVICE_PROFILE = "appDeviceProfile:";
    /// Models with the same screen are offered once: the one that's most
    /// widely recognised by games (and that automatic selection uses).
    private static final String[] DEVICE_PROFILES = {
        "auto", "iPhone2,1", "iPhone4,1", "iPhone5,1",
        "iPhone7,2", "iPhone7,1", "iPad2,1", "iPad3,1",
    };

    /// Choices that were merged with another model of the same screen.
    private static String mergedDeviceProfile(String value) {
        if ("iPhone3,1".equals(value)) {
            return "iPhone4,1";
        }
        if ("iPhone6,1".equals(value)) {
            return "iPhone5,1";
        }
        return value;
    }

    private static final int TEXT = GameDialog.TEXT;
    private static final int TEXT_DIM = GameDialog.MUTED;
    private static final int ACCENT = GameDialog.ACCENT;
    private static final int LIBRARY_BG = GameDialog.BG;
    private static final int SETTINGS_BG = GameDialog.SHEET;
    private static final int SETTINGS_CARD = GameDialog.CARD;
    private static final int INK = GameDialog.TEXT;
    private static final int INK_DIM = GameDialog.MUTED;

    private static class App {
        String path;
        String name;
        Bitmap icon;
        /// Downloaded box art, if available.
        Bitmap poster;
        /// See [Library].
        String key;
        long lastPlayed;
        long playTime;
        boolean favorite;
        int status;
        /// Empty if unknown.
        String bundleId;
    }

    /// The app whose saves are being imported or exported (kept across
    /// activity recreation, since the system file picker is in between).
    private String saveBundleId;
    private String saveAppName;

    /// Every game, and the ones shown with the library's filter and order.
    private final List<App> allApps = new ArrayList<>();
    private final List<App> apps = new ArrayList<>();
    private volatile List<App> posterRequest;
    private FrameLayout continueSlot;
    private ImageView ambientBackdrop;
    private View filterBar;
    private View headerRow;
    private View searchHeaderRow;
    private EditText searchInput;
    private boolean searchOpen;
    private final List<TextView> filterChips = new ArrayList<>();
    private TextView sortChipLabel;
    private String searchQuery = "";
    private boolean loading = true;
    private QuickOptions quickOptions;
    private Dialog settingsDialog;
    private Bitmap wallpaper;

    private AppAdapter adapter;
    private TextView statusText;
    /// Holds the "new version" banner, filled in once the check finishes.
    private FrameLayout updateSlot;
    /// The newer release found by [checkForUpdate], if any.
    private UpdateInfo update;

    private static class UpdateInfo {
        String version;
        String notes;
        /// The Android APK, or the release page if there's none.
        String downloadUrl;
    }
    private View importBigButton;

    // ---- Lifecycle ----

    @Override
    protected void attachBaseContext(android.content.Context base) {
        super.attachBaseContext(Languages.wrap(base));
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        Intent intent = getIntent();
        if (!isTaskRoot() && intent != null && intent.hasCategory(Intent.CATEGORY_LAUNCHER)
            && Intent.ACTION_MAIN.equals(intent.getAction())) {
            // Opened from the home screen while an app is running on top of
            // the launcher: just go back to it.
            finish();
            return;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            WindowManager.LayoutParams attrs = getWindow().getAttributes();
            attrs.layoutInDisplayCutoutMode =
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            getWindow().setAttributes(attrs);
        }
        getAppsDir().mkdirs();
        if (savedInstanceState != null) {
            saveBundleId = savedInstanceState.getString("saveBundleId");
            saveAppName = savedInstanceState.getString("saveAppName");
            searchQuery = savedInstanceState.getString("searchQuery", "");
        }
        quickOptions = QuickOptions.load(getBaseDir());
        if (savedInstanceState == null && playFromShortcut(intent)) {
            // Leaving the game goes back to the home screen it came from.
            finish();
            return;
        }
        wallpaper = loadWallpaper();
        buildUi();
        rescan();
        checkForUpdate();
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        super.onSaveInstanceState(outState);
        outState.putString("saveBundleId", saveBundleId);
        outState.putString("saveAppName", saveAppName);
        outState.putString("searchQuery", searchQuery);
    }

    @Override
    protected void onResume() {
        super.onResume();
        // PomeHLE may have just exited (e.g. after a crash, whose log should
        // be pointed out) or files may have been changed elsewhere.
        if (!loading) {
            buildUi();
            rescan();
        }
    }

    @Override
    protected void onDestroy() {
        posterRequest = null;
        super.onDestroy();
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        buildUi();
        if (settingsDialog != null) {
            sizeSettingsDialog(settingsDialog.getWindow());
        }
    }

    // ---- Files ----

    private File getBaseDir() {
        // Same as SDL_AndroidGetExternalStoragePath(), which PomeHLE uses.
        File dir = getExternalFilesDir(null);
        return dir != null ? dir : getFilesDir();
    }

    private File getAppsDir() {
        return new File(getBaseDir(), APPS_DIR);
    }

    private void rescan() {
        loading = true;
        updateStatus();
        final File iconsDir = new File(getCacheDir(), "launcher_icons");
        LIBRARY_SCANS.execute(() -> {
            File[] old = iconsDir.listFiles();
            if (old != null) {
                for (File file : old) {
                    file.delete();
                }
            }
            Log.i(TAG, "Scanning installed apps");
            String result = new String(
                nativeScanApps(getAppsDir().getPath(), iconsDir.getPath(), Languages.preferred(this)),
                StandardCharsets.UTF_8);
            Log.i(TAG, "Native scan complete, loading library artwork");
            final List<App> found = new ArrayList<>();
            File postersDir = getPostersDir();
            for (String line : result.split("\n")) {
                String[] fields = line.split("\t", -1);
                if (fields.length < 5) {
                    continue;
                }
                App app = new App();
                app.path = fields[0];
                app.name = fields[1];
                app.icon = loadIcon(fields[2], fields[3], fields[4]);
                app.bundleId = fields.length > 5 ? fields[5] : "";
                app.poster = Posters.cached(postersDir, app.bundleId, app.name);
                loadLibraryInfo(app);
                found.add(app);
            }
            runOnUiThread(() -> {
                if (isDestroyed()) {
                    return;
                }
                allApps.clear();
                allApps.addAll(found);
                loading = false;
                refreshLibrary();
                Log.i(TAG, "Library ready, apps=" + found.size());
                fetchPosters();
            });
        });
    }

    private File getPostersDir() {
        return new File(getBaseDir(), Posters.DIR);
    }

    private boolean showGamePosters() {
        SharedPreferences prefs = getSharedPreferences(PREFS, MODE_PRIVATE);
        return prefs.getBoolean(PREF_SHOW_POSTERS, false);
    }

    private void refreshGameArtwork() {
        if (adapter != null) {
            adapter.notifyDataSetChanged();
        }
        updateAmbientBackdrop();
        showContinueBanner();
    }

    /// Looks for box art online for the games that don't have any yet, and
    /// shows each as it arrives.
    private void fetchPosters() {
        posterRequest = null;
        if (!showGamePosters()) {
            return;
        }
        final List<App> found = new ArrayList<>();
        for (App app : allApps) {
            if (app.poster == null) {
                found.add(app);
            }
        }
        if (found.isEmpty()) {
            return;
        }
        posterRequest = found;
        final File dir = getPostersDir();
        final String userAgent = "PomeHLE/"
            + new String(nativeVersion(), StandardCharsets.UTF_8).trim()
            + " (https://github.com/shawnw67/PomeHLE)";
        POSTER_DOWNLOADS.execute(() -> {
            for (final App app : found) {
                if (posterRequest != found) {
                    return;
                }
                final Bitmap poster = Posters.shouldFetch(dir, app.bundleId, app.name)
                    ? Posters.fetch(dir, app.bundleId, app.name, userAgent)
                    : Posters.cached(dir, app.bundleId, app.name);
                if (poster == null) {
                    continue;
                }
                runOnUiThread(() -> {
                    if (!isDestroyed() && allApps.contains(app)) {
                        app.poster = poster;
                        if (showGamePosters()) {
                            refreshGameArtwork();
                        }
                    }
                });
            }
        });
    }

    private static Bitmap loadIcon(String path, String width, String height) {
        if (path.isEmpty()) {
            return null;
        }
        try {
            int w = Integer.parseInt(width);
            int h = Integer.parseInt(height);
            byte[] pixels = readFile(new File(path), Integer.MAX_VALUE);
            if (pixels == null || pixels.length != w * h * 4) {
                return null;
            }
            Bitmap bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
            bitmap.copyPixelsFromBuffer(ByteBuffer.wrap(pixels));
            return bitmap;
        } catch (Exception e) {
            return null;
        }
    }

    /** Reads (at most the last {@code maxBytes} of) a file. */
    private static byte[] readFile(File file, int maxBytes) {
        try (RandomAccessFile f = new RandomAccessFile(file, "r")) {
            long length = f.length();
            int count = (int) Math.min(length, maxBytes);
            byte[] bytes = new byte[count];
            f.seek(length - count);
            f.readFully(bytes);
            return bytes;
        } catch (Exception e) {
            return null;
        }
    }

    private Bitmap loadWallpaper() {
        for (String name : WALLPAPER_FILES) {
            File file = new File(getBaseDir(), name);
            if (!file.isFile()) {
                continue;
            }
            try {
                BitmapFactory.Options options = new BitmapFactory.Options();
                options.inJustDecodeBounds = true;
                BitmapFactory.decodeFile(file.getPath(), options);
                int screen = Math.max(
                    getResources().getDisplayMetrics().widthPixels,
                    getResources().getDisplayMetrics().heightPixels);
                int sample = 1;
                while (Math.max(options.outWidth, options.outHeight) / (sample * 2) >= screen) {
                    sample *= 2;
                }
                options = new BitmapFactory.Options();
                options.inSampleSize = sample;
                return BitmapFactory.decodeFile(file.getPath(), options);
            } catch (Throwable e) {
                return null;
            }
        }
        return null;
    }

    /** Whether the last run of PomeHLE crashed, judging by its log. */
    private boolean lastRunCrashed() {
        byte[] tail = readFile(new File(getBaseDir(), LOG_FILE), 64 * 1024);
        if (tail == null) {
            return false;
        }
        String log = new String(tail, StandardCharsets.UTF_8);
        // Written by the panic hook or error exit (see src/lib.rs and src/environment.rs).
        return log.contains("Panic at ") || log.contains("Panic: ")
            || log.contains("Register state immediately after panic")
            || log.contains("PomeHLE errored:");
    }

    // ---- UI ----

    private int dp(float value) {
        return Math.round(TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP, value, getResources().getDisplayMetrics()));
    }

    private boolean isLandscape() {
        return getResources().getConfiguration().orientation
            == Configuration.ORIENTATION_LANDSCAPE;
    }

    private TextView makeButton(String title, boolean primary, View.OnClickListener onClick) {
        TextView button = new TextView(this);
        button.setText(title);
        button.setTextColor(TEXT);
        button.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        button.setTypeface(Typeface.DEFAULT_BOLD);
        button.setGravity(Gravity.CENTER);
        button.setSingleLine(true);
        button.setPadding(dp(18), 0, dp(18), 0);
        button.setMinHeight(dp(44));
        button.setFocusable(true);
        button.setBackground(GameDialog.buttonBackground(this,
            primary ? ACCENT : 0x22FFFFFF,
            primary ? 0x33FFFFFF : GameDialog.BORDER,
            22));
        GameDialog.addPressFeedback(button);
        button.setOnClickListener(onClick);
        return button;
    }

    /** Dark-glass notification banner matching the launcher's card hierarchy. */
    private LinearLayout makeBanner(Drawable icon, int badgeFill, int badgeBorder,
                                    String label, int fill, int border, int textColor,
                                    View.OnClickListener onClick) {
        LinearLayout banner = new LinearLayout(this);
        banner.setOrientation(LinearLayout.HORIZONTAL);
        banner.setGravity(Gravity.CENTER_VERTICAL);
        banner.setPadding(dp(12), dp(10), dp(14), dp(10));
        banner.setBackground(GameDialog.buttonBackground(this, fill, border, 16));
        banner.setFocusable(true);
        banner.setOnClickListener(onClick);
        GameDialog.addPressFeedback(banner);

        ImageView badge = new ImageView(this);
        badge.setImageDrawable(icon);
        badge.setScaleType(ImageView.ScaleType.FIT_CENTER);
        badge.setPadding(dp(7), dp(7), dp(7), dp(7));
        badge.setBackground(GameDialog.shape(this, badgeFill, 15, badgeBorder));
        badge.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        LinearLayout.LayoutParams badgeParams = new LinearLayout.LayoutParams(dp(30), dp(30));
        badgeParams.setMarginEnd(dp(12));
        banner.addView(badge, badgeParams);

        TextView text = makeText(label, 14, textColor, true);
        text.setMaxLines(2);
        text.setEllipsize(TextUtils.TruncateAt.END);
        banner.addView(text, new LinearLayout.LayoutParams(0, -2, 1));

        ImageView arrow = new ImageView(this);
        arrow.setImageDrawable(new LibraryIcon(Icon.NEXT, textColor));
        arrow.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        LinearLayout.LayoutParams arrowParams = new LinearLayout.LayoutParams(dp(16), dp(16));
        arrowParams.setMarginStart(dp(8));
        banner.addView(arrow, arrowParams);
        return banner;
    }

    private TextView makeText(String text, float sizeSp, int color, boolean bold) {
        TextView view = new TextView(this);
        view.setText(text);
        view.setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp);
        view.setTextColor(color);
        if (bold) {
            view.setTypeface(Typeface.DEFAULT_BOLD);
        }
        return view;
    }

    private GradientDrawable roundedBackground(int color, float radius) {
        GradientDrawable shape = new GradientDrawable();
        shape.setColor(color);
        shape.setCornerRadius(dp(radius));
        return shape;
    }

    private enum Glass {
        NEUTRAL(0x28FFFFFF, 0x1AFFFFFF, 0x28FFFFFF, 0x36FFFFFF),
        SELECTED(0x56FFFFFF, 0x36FFFFFF, 0x47FFFFFF, 0x44FFFFFF),
        LIGHT(0xD9FFFFFF, 0x25FFFFFF, 0xFFFFFFFF, 0x201C1C1E),
        CLEAR(0, 0, 0, 0x40FFFFFF);

        final int top;
        final int bottom;
        final int edge;
        final int ripple;

        Glass(int top, int bottom, int edge, int ripple) {
            this.top = top;
            this.bottom = bottom;
            this.edge = edge;
            this.ripple = ripple;
        }
    }

    private GradientDrawable glassSurface(Glass glass, float radius) {
        GradientDrawable surface = new GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM,
            new int[]{glass.top, glass.bottom});
        surface.setCornerRadius(dp(radius));
        surface.setStroke(dp(1), glass.edge);
        return surface;
    }

    private Drawable glassButton(Glass glass, float radius) {
        return new RippleDrawable(ColorStateList.valueOf(glass.ripple),
            glassSurface(glass, radius), roundedBackground(Color.WHITE, radius));
    }

    private ImageView iconButton(Drawable icon, int label, Glass glass, View.OnClickListener action) {
        ImageView button = new ImageView(this);
        button.setImageDrawable(icon);
        button.setScaleType(ImageView.ScaleType.FIT_CENTER);
        button.setPadding(dp(13), dp(13), dp(13), dp(13));
        button.setBackground(glassButton(glass, 24));
        button.setContentDescription(getString(label));
        button.setOnClickListener(action);
        button.setFocusable(true);
        return button;
    }

    @SuppressWarnings("deprecation")
    private void buildUi() {
        Window window = getWindow();
        window.setStatusBarColor(Color.TRANSPARENT);
        window.setNavigationBarColor(Color.TRANSPARENT);
        window.setNavigationBarDividerColor(Color.TRANSPARENT);
        window.setNavigationBarContrastEnforced(false);
        window.getDecorView().setSystemUiVisibility(
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.R ? 0
                : View.SYSTEM_UI_FLAG_LAYOUT_STABLE | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            window.setDecorFitsSystemWindows(false);
        }

        FrameLayout root = new FrameLayout(this);
        root.setBackgroundColor(LIBRARY_BG);
        ambientBackdrop = null;
        if (wallpaper != null) {
            ImageView background = new ImageView(this);
            background.setImageBitmap(wallpaper);
            background.setScaleType(ImageView.ScaleType.CENTER_CROP);
            root.addView(background, new FrameLayout.LayoutParams(-1, -1));
            View shade = new View(this);
            shade.setBackgroundColor(0xBA0E0E11);
            root.addView(shade, new FrameLayout.LayoutParams(-1, -1));
        } else {
            // Full-bleed Apple TV style ambient glow tinted by the active game's artwork,
            // smoothly masked into solid LIBRARY_BG over the upper half so RenderEffect blur
            // can never bleed a seam across the viewport.
            ambientBackdrop = new ImageView(this);
            ambientBackdrop.setScaleType(ImageView.ScaleType.CENTER_CROP);
            ambientBackdrop.setAlpha(Build.VERSION.SDK_INT >= Build.VERSION_CODES.S ? 0.32f : 0.14f);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                ambientBackdrop.setRenderEffect(
                    RenderEffect.createBlurEffect(dp(64), dp(64), Shader.TileMode.CLAMP));
            }
            root.addView(ambientBackdrop, new FrameLayout.LayoutParams(-1, -1));
            root.addView(new AmbientFadeView(this), new FrameLayout.LayoutParams(-1, -1));
        }

        Configuration config = getResources().getConfiguration();
        boolean tablet = config.smallestScreenWidthDp >= 600;
        boolean wideTablet = tablet && config.screenWidthDp >= 840;
        LinearLayout content = new LinearLayout(this);
        content.setOrientation(LinearLayout.VERTICAL);
        content.setFocusableInTouchMode(true);
        root.addView(content, new FrameLayout.LayoutParams(-1, -1));
        int pad = dp(wideTablet ? Math.max(40, (config.screenWidthDp - 1040) / 2)
            : (tablet ? 32 : (isLandscape() ? 24 : 20)));
        content.setPadding(pad, dp(10), pad, dp(8));
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            content.setOnApplyWindowInsetsListener((view, insets) -> {
                Insets safe = insets.getInsets(WindowInsets.Type.systemBars()
                    | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
                view.setPadding(pad + safe.left, dp(10) + safe.top,
                    pad + safe.right, dp(8) + safe.bottom);
                return insets;
            });
        } else {
            content.setOnApplyWindowInsetsListener((view, insets) -> {
                view.setPadding(pad + insets.getSystemWindowInsetLeft(), dp(10),
                    pad + insets.getSystemWindowInsetRight(), dp(8) + insets.getSystemWindowInsetBottom());
                return insets;
            });
        }

        // Top bar: seamlessly switches between Large Title header and inline Search bar.
        FrameLayout topBar = new FrameLayout(this);
        LinearLayout header = new LinearLayout(this);
        header.setGravity(Gravity.CENTER_VERTICAL);
        TextView brand = makeText(BuildConfig.APP_NAME, tablet ? 30 : 28, TEXT, true);
        brand.setLetterSpacing(-0.02f);
        brand.setSingleLine();
        brand.setEllipsize(TextUtils.TruncateAt.END);
        header.addView(brand, new LinearLayout.LayoutParams(0, -2, 1));

        ImageView searchBtn = iconButton(new LibraryIcon(Icon.SEARCH, TEXT), R.string.library_search,
            Glass.NEUTRAL, v -> setSearchOpen(true));
        GameDialog.addPressFeedback(searchBtn);
        header.addView(searchBtn, new LinearLayout.LayoutParams(dp(42), dp(42)));

        ImageView settings = iconButton(new GearDrawable(TEXT), R.string.settings,
            Glass.NEUTRAL, v -> showQuickOptions());
        GameDialog.addPressFeedback(settings);
        LinearLayout.LayoutParams settingsParams = new LinearLayout.LayoutParams(dp(42), dp(42));
        settingsParams.setMarginStart(dp(10));
        header.addView(settings, settingsParams);

        ImageView add = iconButton(new LibraryIcon(Icon.ADD, TEXT), R.string.import_games,
            Glass.NEUTRAL, v -> startImport());
        add.setBackground(GameDialog.buttonBackground(this, ACCENT, 0x33FFFFFF, 21));
        GameDialog.addPressFeedback(add);
        LinearLayout.LayoutParams addParams = new LinearLayout.LayoutParams(dp(42), dp(42));
        addParams.setMarginStart(dp(10));
        header.addView(add, addParams);
        headerRow = header;
        topBar.addView(header, new FrameLayout.LayoutParams(-1, -2));

        LinearLayout searchBar = buildSearchHeader();
        searchHeaderRow = searchBar;
        topBar.addView(searchBar, new FrameLayout.LayoutParams(-1, -2));
        content.addView(topBar, new LinearLayout.LayoutParams(-1, -2));
        syncSearchBarVisibility();

        if (lastRunCrashed()) {
            LinearLayout banner = makeBanner(
                new GameDialog.AlertDrawable(GameDialog.DANGER_TEXT, dp(2)),
                0x36FF453A, GameDialog.DANGER_BORDER,
                getString(R.string.last_run_crashed),
                GameDialog.DANGER_SOFT, GameDialog.DANGER_BORDER, 0xFFFFE5E3,
                v -> showLog());
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(-1, -2);
            params.topMargin = dp(12);
            content.addView(banner, params);
        }
        updateSlot = new FrameLayout(this);
        content.addView(updateSlot, new LinearLayout.LayoutParams(-1, -2));
        showUpdateBanner();

        continueSlot = new FrameLayout(this);
        content.addView(continueSlot, new LinearLayout.LayoutParams(-1, -2));

        filterBar = buildFilterBar();
        LinearLayout.LayoutParams filterParams = new LinearLayout.LayoutParams(-1, -2);
        filterParams.topMargin = dp(isLandscape() ? 14 : 18);
        content.addView(filterBar, filterParams);

        FrameLayout middle = new FrameLayout(this);
        content.addView(middle, new LinearLayout.LayoutParams(-1, 0, 1));

        GridView grid = new GridView(this);
        grid.setNumColumns(GridView.AUTO_FIT);
        grid.setColumnWidth(dp(wideTablet ? 176 : (tablet ? 156 : 106)));
        grid.setStretchMode(GridView.STRETCH_COLUMN_WIDTH);
        grid.setHorizontalSpacing(dp(wideTablet ? 26 : (tablet ? 22 : 14)));
        grid.setVerticalSpacing(dp(tablet ? 24 : 18));
        grid.setPadding(0, dp(18), 0, dp(24));
        grid.setClipToPadding(false);
        grid.setSelector(new ColorDrawable(Color.TRANSPARENT));
        grid.setVerticalScrollBarEnabled(false);
        adapter = new AppAdapter(dp(tablet ? 10 : 6), dp(tablet ? 24 : 18));
        grid.setAdapter(adapter);
        grid.setOnItemClickListener((parent, view, position, id) -> launch(apps.get(position)));
        grid.setOnItemLongClickListener((parent, view, position, id) -> {
            showDetails(apps.get(position));
            return true;
        });
        middle.addView(grid, new FrameLayout.LayoutParams(-1, -1));

        LinearLayout empty = new LinearLayout(this);
        empty.setOrientation(LinearLayout.VERTICAL);
        empty.setGravity(Gravity.CENTER);
        statusText = makeText("", 16, TEXT_DIM, false);
        statusText.setGravity(Gravity.CENTER);
        empty.addView(statusText);
        TextView emptyImport = makeButton(getString(R.string.import_games), true, v -> startImport());
        GameDialog.addPressFeedback(emptyImport);
        importBigButton = emptyImport;
        LinearLayout.LayoutParams bigParams = new LinearLayout.LayoutParams(-2, dp(48));
        bigParams.topMargin = dp(18);
        empty.addView(importBigButton, bigParams);
        middle.addView(empty, new FrameLayout.LayoutParams(-1, -1));

        setContentView(root);
        content.requestFocus();
        refreshLibrary();
    }

    private LinearLayout buildSearchHeader() {
        LinearLayout toolbar = new LinearLayout(this);
        toolbar.setGravity(Gravity.CENTER_VERTICAL);
        toolbar.setPadding(dp(16), dp(2), dp(6), dp(2));
        toolbar.setBackground(GameDialog.shape(this, 0xF01C1C22, 22, 0x24FFFFFF));

        ImageView magnifier = new ImageView(this);
        magnifier.setImageDrawable(new LibraryIcon(Icon.SEARCH, TEXT_DIM));
        toolbar.addView(magnifier, new LinearLayout.LayoutParams(dp(18), dp(18)));

        EditText search = new EditText(this);
        search.setSingleLine(true);
        search.setInputType(android.text.InputType.TYPE_CLASS_TEXT);
        search.setImeOptions(EditorInfo.IME_ACTION_SEARCH);
        search.setHint(R.string.library_search);
        search.setTextColor(TEXT);
        search.setHintTextColor(GameDialog.SUBTLE);
        search.setTextSize(15);
        search.setBackground(null);
        search.setPadding(dp(10), 0, dp(6), 0);
        search.setText(searchQuery);
        searchInput = search;
        toolbar.addView(search, new LinearLayout.LayoutParams(0, dp(42), 1));

        ImageView close = iconButton(new LibraryIcon(Icon.CLOSE, TEXT_DIM), R.string.close,
            Glass.CLEAR, v -> setSearchOpen(false));
        close.setPadding(dp(10), dp(10), dp(10), dp(10));
        toolbar.addView(close, new LinearLayout.LayoutParams(dp(38), dp(38)));
        search.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            @Override public void onTextChanged(CharSequence s, int start, int before, int count) {
                searchQuery = s.toString();
                refreshLibrary();
            }
            @Override public void afterTextChanged(Editable text) {}
        });
        search.setOnEditorActionListener((view, action, event) -> {
            if (action != EditorInfo.IME_ACTION_SEARCH) {
                return false;
            }
            getSystemService(InputMethodManager.class)
                .hideSoftInputFromWindow(view.getWindowToken(), 0);
            search.clearFocus();
            return true;
        });
        return toolbar;
    }

    private void syncSearchBarVisibility() {
        boolean active = searchOpen || !searchQuery.isEmpty();
        if (headerRow != null) {
            headerRow.setVisibility(active ? View.GONE : View.VISIBLE);
        }
        if (searchHeaderRow != null) {
            searchHeaderRow.setVisibility(active ? View.VISIBLE : View.GONE);
        }
    }

    private void setSearchOpen(boolean open) {
        searchOpen = open;
        if (!open) {
            if (searchInput != null) {
                if (!searchQuery.isEmpty()) {
                    searchInput.setText("");
                }
                getSystemService(InputMethodManager.class)
                    .hideSoftInputFromWindow(searchInput.getWindowToken(), 0);
                searchInput.clearFocus();
            }
            searchQuery = "";
        }
        syncSearchBarVisibility();
        if (open && searchInput != null) {
            searchInput.requestFocus();
            searchInput.post(() -> getSystemService(InputMethodManager.class)
                .showSoftInput(searchInput, InputMethodManager.SHOW_IMPLICIT));
        }
        refreshLibrary();
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (searchOpen || !searchQuery.isEmpty()) {
            setSearchOpen(false);
            return;
        }
        super.onBackPressed();
    }

    private LinearLayout buildFilterBar() {
        filterChips.clear();
        LinearLayout bar = new LinearLayout(this);
        bar.setOrientation(LinearLayout.HORIZONTAL);
        bar.setGravity(Gravity.CENTER_VERTICAL);

        HorizontalScrollView scroll = new HorizontalScrollView(this);
        scroll.setHorizontalScrollBarEnabled(false);
        scroll.setOverScrollMode(View.OVER_SCROLL_NEVER);
        LinearLayout chips = new LinearLayout(this);
        chips.setOrientation(LinearLayout.HORIZONTAL);
        chips.setGravity(Gravity.CENTER_VERTICAL);
        String[] titles = filterTitles();
        for (int i = 0; i < FILTERS.length; i++) {
            final String key = FILTERS[i];
            TextView chip = makeText(titles[i], 13, TEXT_DIM, true);
            chip.setSingleLine(true);
            chip.setGravity(Gravity.CENTER);
            chip.setPadding(dp(15), dp(8), dp(15), dp(8));
            chip.setMinHeight(dp(34));
            chip.setFocusable(true);
            chip.setOnClickListener(v -> {
                Library.setFilter(this, key);
                refreshLibrary();
            });
            GameDialog.addPressFeedback(chip);
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(-2, -2);
            if (i > 0) {
                params.setMarginStart(dp(8));
            }
            chips.addView(chip, params);
            filterChips.add(chip);
        }
        scroll.addView(chips);
        bar.addView(scroll, new LinearLayout.LayoutParams(0, -2, 1));

        LinearLayout sortPill = new LinearLayout(this);
        sortPill.setOrientation(LinearLayout.HORIZONTAL);
        sortPill.setGravity(Gravity.CENTER_VERTICAL);
        sortPill.setPadding(dp(12), dp(7), dp(13), dp(7));
        sortPill.setMinimumHeight(dp(34));
        sortPill.setBackground(GameDialog.buttonBackground(this, 0xFF1D1D22, 0x1EFFFFFF, 17));
        sortPill.setFocusable(true);
        sortPill.setContentDescription(getString(R.string.sort_title));
        sortPill.setOnClickListener(v -> showSortDialog());
        GameDialog.addPressFeedback(sortPill);
        ImageView sortIcon = new ImageView(this);
        sortIcon.setImageDrawable(new LibraryIcon(Icon.FILTER, TEXT_DIM));
        sortPill.addView(sortIcon, new LinearLayout.LayoutParams(dp(15), dp(15)));
        sortChipLabel = makeText("", 12, TEXT_DIM, true);
        sortChipLabel.setSingleLine(true);
        LinearLayout.LayoutParams sortTextParams = new LinearLayout.LayoutParams(-2, -2);
        sortTextParams.setMarginStart(dp(6));
        sortPill.addView(sortChipLabel, sortTextParams);

        LinearLayout.LayoutParams sortParams = new LinearLayout.LayoutParams(-2, -2);
        sortParams.setMarginStart(dp(10));
        bar.addView(sortPill, sortParams);
        return bar;
    }

    private void updateStatus() {
        if (statusText == null) {
            return;
        }
        boolean showMessage = loading || apps.isEmpty();
        ((View) statusText.getParent()).setVisibility(showMessage ? View.VISIBLE : View.GONE);
        if (loading) {
            statusText.setText(R.string.loading_games);
            importBigButton.setVisibility(View.GONE);
        } else if (allApps.isEmpty()) {
            statusText.setText(R.string.no_games);
            importBigButton.setVisibility(View.VISIBLE);
        } else {
            statusText.setText(searchQuery.trim().isEmpty()
                ? R.string.filter_empty : R.string.library_no_results);
            importBigButton.setVisibility(View.GONE);
        }
    }

    // ---- Library ----

    private static final String[] FILTERS = {"all", "playing", "completed", "shelved", "favorites"};
    private static final String[] SORTS = {"recent", "name", "playTime"};

    /// Reads what the library knows about a game. Off the UI thread is fine.
    private void loadLibraryInfo(App app) {
        app.key = Library.key(app.bundleId, app.path);
        app.lastPlayed = Library.lastPlayed(this, app.key);
        app.playTime = Library.playTime(getBaseDir(), app.key);
        app.favorite = Library.favorite(this, app.key);
        app.status = Library.status(this, app.key);
    }

    private static boolean matchesFilter(App app, String filter) {
        switch (filter) {
            case "playing":
                return app.status == Library.STATUS_PLAYING;
            case "completed":
                return app.status == Library.STATUS_COMPLETED;
            case "shelved":
                return app.status == Library.STATUS_SHELVED;
            case "favorites":
                return app.favorite;
            default:
                return true;
        }
    }

    /// Shows the games with the chosen filter and order: favourites first,
    /// then by when they were last played (games not played yet last), name
    /// or play time.
    private void refreshLibrary() {
        String filter = Library.filter(this);
        String sort = Library.sortMode(this);
        final java.text.Collator collator = java.text.Collator.getInstance();
        List<App> shown = new ArrayList<>();
        String query = searchQuery.trim().toLowerCase(Locale.ROOT);
        for (App app : allApps) {
            if (matchesFilter(app, filter) && app.name.toLowerCase(Locale.ROOT).contains(query)) {
                shown.add(app);
            }
        }
        java.util.Collections.sort(shown, (a, b) -> {
            if (a.favorite != b.favorite) {
                return a.favorite ? -1 : 1;
            }
            int order = 0;
            if ("recent".equals(sort)) {
                order = Long.compare(b.lastPlayed, a.lastPlayed);
            } else if ("playTime".equals(sort)) {
                order = Long.compare(b.playTime, a.playTime);
            }
            return order != 0 ? order : collator.compare(a.name, b.name);
        });
        apps.clear();
        apps.addAll(shown);
        if (adapter != null) {
            adapter.notifyDataSetChanged();
        }
        updateStatus();
        updateLibraryToolbar(filter);
        updateAmbientBackdrop();
        showContinueBanner();
    }

    private String[] filterTitles() {
        return new String[]{getString(R.string.filter_all), getString(R.string.filter_playing),
            getString(R.string.filter_completed), getString(R.string.filter_shelved),
            getString(R.string.filter_favorites)};
    }

    private String[] sortTitles() {
        return new String[]{getString(R.string.sort_recent), getString(R.string.sort_name),
            getString(R.string.sort_play_time)};
    }

    private void updateLibraryToolbar(String filter) {
        if (filterBar != null) {
            boolean showBar = allApps.size() >= 3 || !"all".equals(filter);
            filterBar.setVisibility(showBar ? View.VISIBLE : View.GONE);
        }
        for (int i = 0; i < filterChips.size() && i < FILTERS.length; i++) {
            boolean selected = FILTERS[i].equals(filter);
            TextView chip = filterChips.get(i);
            chip.setSelected(selected);
            chip.setTextColor(selected ? 0xFF111114 : TEXT_DIM);
            chip.setBackground(GameDialog.buttonBackground(this,
                selected ? Color.WHITE : 0xFF1D1D22,
                selected ? 0 : 0x1AFFFFFF,
                17));
        }
        if (sortChipLabel != null) {
            int sort = Math.max(0, java.util.Arrays.asList(SORTS).indexOf(Library.sortMode(this)));
            sortChipLabel.setText(sortTitles()[sort]);
        }
    }

    private void showSortDialog() {
        int sort = Math.max(0, java.util.Arrays.asList(SORTS).indexOf(Library.sortMode(this)));
        GameDialog dialog = new GameDialog(this, R.string.sort_title);
        dialog.choices(sortTitles(), sort, which -> {
            Library.setSortMode(this, SORTS[which]);
            refreshLibrary();
        });
        dialog.show();
    }

    /// "3 days ago · 12 h", or empty for a game not played yet.
    private String playedText(App app) {
        if (app.lastPlayed == 0) {
            return "";
        }
        String text = Library.ago(this, app.lastPlayed);
        return app.playTime > 0 ? text + " · " + Library.duration(this, app.playTime) : text;
    }

    private App mostRecentApp() {
        App last = null;
        for (App app : allApps) {
            if (app.lastPlayed > 0 && (last == null || app.lastPlayed > last.lastPlayed)) {
                last = app;
            }
        }
        return last;
    }

    private void updateAmbientBackdrop() {
        if (ambientBackdrop == null) {
            return;
        }
        App glowSource = mostRecentApp();
        if (glowSource == null && !allApps.isEmpty()) {
            glowSource = allApps.get(0);
        }
        Bitmap art = glowSource == null ? null
            : (showGamePosters() && glowSource.poster != null ? glowSource.poster : glowSource.icon);
        ambientBackdrop.setImageBitmap(art);
    }

    /// A compact Apple TV / Delta style hero card for jumping back into the
    /// most recent game. Phones in landscape omit it to preserve grid space.
    private void showContinueBanner() {
        if (continueSlot == null) {
            return;
        }
        continueSlot.removeAllViews();
        boolean phone = getResources().getConfiguration().smallestScreenWidthDp < 600;
        if ((phone && isLandscape()) || !searchQuery.trim().isEmpty()) {
            return;
        }
        App last = mostRecentApp();
        if (last == null) {
            return;
        }
        final App app = last;
        LinearLayout banner = new LinearLayout(this);
        banner.setOrientation(LinearLayout.HORIZONTAL);
        banner.setGravity(Gravity.CENTER_VERTICAL);
        banner.setPadding(dp(14), dp(14), dp(14), dp(14));
        GradientDrawable bg = new GradientDrawable(
            GradientDrawable.Orientation.TOP_BOTTOM,
            new int[]{0xD924242B, 0xE618181D});
        bg.setCornerRadius(dp(24));
        bg.setStroke(dp(1), 0x22FFFFFF);
        banner.setBackground(new RippleDrawable(
            ColorStateList.valueOf(0x28FFFFFF), bg, roundedBackground(Color.WHITE, 24)));
        banner.setElevation(dp(10));
        banner.setOnClickListener(v -> launch(app));
        GameDialog.addPressFeedback(banner);

        int artSize = dp(phone ? 58 : 68);
        ImageView poster = new ImageView(this);
        bindGameArtwork(poster, app);
        poster.setBackground(GameDialog.shape(this, 0x20FFFFFF, 16, 0x22FFFFFF));
        poster.setClipToOutline(true);
        banner.addView(poster, new LinearLayout.LayoutParams(artSize, artSize));

        LinearLayout texts = new LinearLayout(this);
        texts.setOrientation(LinearLayout.VERTICAL);
        texts.setPadding(dp(16), 0, dp(12), 0);
        TextView eyebrow = makeText(getString(R.string.continue_playing), 11.5f, GameDialog.ACCENT_FOCUS, true);
        texts.addView(eyebrow);
        TextView name = makeText(app.name, phone ? 17 : 19, TEXT, true);
        name.setSingleLine(true);
        name.setEllipsize(TextUtils.TruncateAt.END);
        LinearLayout.LayoutParams nameParams = new LinearLayout.LayoutParams(-1, -2);
        nameParams.topMargin = dp(2);
        texts.addView(name, nameParams);
        TextView meta = makeText(playedText(app), 12.5f, TEXT_DIM, false);
        meta.setSingleLine(true);
        meta.setEllipsize(TextUtils.TruncateAt.END);
        LinearLayout.LayoutParams metaParams = new LinearLayout.LayoutParams(-1, -2);
        metaParams.topMargin = dp(3);
        texts.addView(meta, metaParams);
        banner.addView(texts, new LinearLayout.LayoutParams(0, -2, 1));

        ImageView more = new ImageView(this);
        more.setImageDrawable(new LibraryIcon(Icon.MORE, TEXT_DIM));
        more.setScaleType(ImageView.ScaleType.FIT_CENTER);
        more.setPadding(dp(10), dp(10), dp(10), dp(10));
        more.setBackground(GameDialog.buttonBackground(this, 0x1EFFFFFF, 0x20FFFFFF, 20));
        more.setContentDescription(getString(R.string.game_settings_manage));
        more.setOnClickListener(v -> showDetails(app));
        GameDialog.addPressFeedback(more);
        LinearLayout.LayoutParams moreParams = new LinearLayout.LayoutParams(dp(40), dp(40));
        moreParams.setMarginEnd(dp(10));
        banner.addView(more, moreParams);

        LinearLayout playPill = new LinearLayout(this);
        playPill.setOrientation(LinearLayout.HORIZONTAL);
        playPill.setGravity(Gravity.CENTER);
        playPill.setPadding(dp(14), dp(10), dp(16), dp(10));
        playPill.setMinimumHeight(dp(42));
        playPill.setBackground(GameDialog.buttonBackground(this, ACCENT, 0x33FFFFFF, 21));
        ImageView playIcon = new ImageView(this);
        playIcon.setImageDrawable(new LibraryIcon(Icon.PLAY, TEXT));
        playPill.addView(playIcon, new LinearLayout.LayoutParams(dp(15), dp(15)));
        if (!phone) {
            TextView playText = makeText(getString(R.string.play), 14, TEXT, true);
            LinearLayout.LayoutParams ptParams = new LinearLayout.LayoutParams(-2, -2);
            ptParams.setMarginStart(dp(6));
            playPill.addView(playText, ptParams);
        }
        banner.addView(playPill, new LinearLayout.LayoutParams(-2, -2));

        FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(-1, -2);
        params.topMargin = dp(18);
        continueSlot.addView(banner, params);
    }

    /** Full-screen vertical mask fading the top ambient blur smoothly into LIBRARY_BG. */
    private static final class AmbientFadeView extends View {
        private final Paint paint = new Paint();

        AmbientFadeView(android.content.Context context) {
            super(context);
        }

        @Override
        protected void onSizeChanged(int w, int h, int oldw, int oldh) {
            if (h <= 0) {
                return;
            }
            paint.setShader(new LinearGradient(
                0, 0, 0, h,
                new int[]{0x480E0E11, 0xA60E0E11, 0xF20E0E11, LIBRARY_BG, LIBRARY_BG},
                new float[]{0f, 0.24f, 0.48f, 0.58f, 1f},
                Shader.TileMode.CLAMP));
        }

        @Override
        protected void onDraw(Canvas canvas) {
            canvas.drawRect(0, 0, getWidth(), getHeight(), paint);
        }
    }

    private int statusColor(int status) {
        switch (status) {
            case Library.STATUS_PLAYING:
                return ACCENT;
            case Library.STATUS_COMPLETED:
                return GameDialog.GREEN;
            case Library.STATUS_SHELVED:
                return 0xFF8E8E93;
            default:
                return 0;
        }
    }

    private void showDetails(App app) {
        showSettingsSheet(app.name, (dialog, layout) -> populateGameDetails(app, dialog, layout),
            null);
    }

    private void populateGameDetails(App app, Dialog dialog, LinearLayout layout) {
        LinearLayout game = settingsCard(layout);
        LinearLayout summary = new LinearLayout(this);
        summary.setGravity(Gravity.CENTER_VERTICAL);
        summary.setPadding(dp(16), dp(16), dp(16), dp(14));

        ImageView poster = new ImageView(this);
        bindGameArtwork(poster, app);
        poster.setBackground(GameDialog.shape(this, 0x20FFFFFF, 16, 0x20FFFFFF));
        poster.setClipToOutline(true);
        summary.addView(poster, new LinearLayout.LayoutParams(dp(68), dp(68)));

        LinearLayout info = new LinearLayout(this);
        info.setOrientation(LinearLayout.VERTICAL);
        info.setPaddingRelative(dp(16), 0, 0, 0);
        info.addView(makeText(app.lastPlayed > 0
            ? getString(R.string.last_played, Library.ago(this, app.lastPlayed))
            : getString(R.string.never_played), 15, INK, true));
        if (app.playTime > 0) {
            TextView time = makeText(
                getString(R.string.play_time, Library.duration(this, app.playTime)),
                13, INK_DIM, false);
            time.setPadding(0, dp(4), 0, 0);
            info.addView(time);
        }
        summary.addView(info, new LinearLayout.LayoutParams(0, -2, 1));
        game.addView(summary, new LinearLayout.LayoutParams(-1, -2));

        // Primary App Store style Play CTA inside the top summary card.
        LinearLayout playRow = new LinearLayout(this);
        playRow.setOrientation(LinearLayout.HORIZONTAL);
        playRow.setPadding(dp(16), 0, dp(16), dp(16));
        LinearLayout playButton = new LinearLayout(this);
        playButton.setOrientation(LinearLayout.HORIZONTAL);
        playButton.setGravity(Gravity.CENTER);
        playButton.setMinimumHeight(dp(46));
        playButton.setBackground(GameDialog.buttonBackground(this, ACCENT, 0x33FFFFFF, 14));
        playButton.setFocusable(true);
        playButton.setOnClickListener(v -> {
            dialog.dismiss();
            launch(app);
        });
        GameDialog.addPressFeedback(playButton);
        ImageView playIcon = new ImageView(this);
        playIcon.setImageDrawable(new LibraryIcon(Icon.PLAY, TEXT));
        LinearLayout.LayoutParams playIconParams = new LinearLayout.LayoutParams(dp(16), dp(16));
        playIconParams.setMarginEnd(dp(8));
        playButton.addView(playIcon, playIconParams);
        playButton.addView(makeText(getString(R.string.play), 15, TEXT, true));
        playRow.addView(playButton, new LinearLayout.LayoutParams(-1, -2));
        game.addView(playRow, new LinearLayout.LayoutParams(-1, -2));

        addSwitch(game, getString(R.string.game_settings_favorite), app.favorite, favorite -> {
            app.favorite = favorite;
            Library.setFavorite(this, app.key, favorite);
            refreshLibrary();
        });
        addSettingChoice(game, R.string.library_status_label, R.array.library_status, app.status, status -> {
            app.status = status;
            Library.setStatus(this, app.key, status);
            refreshLibrary();
        });

        boolean identified = app.bundleId != null && !app.bundleId.isEmpty();
        boolean hasPspSaves = isBundleVariant(app.bundleId, MHP2G_BUNDLE_ID)
            || isBundleVariant(app.bundleId, MHFU_BUNDLE_ID);
        Runnable unidentified = () ->
            Toast.makeText(this, R.string.unknown_game_saves, Toast.LENGTH_LONG).show();
        LinearLayout saves = settingsSection(layout, R.string.game_settings_saves);
        addGameAction(saves, dialog, R.string.menu_import_save,
            identified ? () -> confirmImportSave(app) : unidentified);
        addGameAction(saves, dialog, R.string.menu_export_save,
            identified ? () -> startExportSave(app) : unidentified);
        if (hasPspSaves) {
            addGameAction(saves, dialog, R.string.menu_import_psp_save, () -> confirmImportPspSave(app));
        }

        LinearLayout emulation = settingsSection(layout, R.string.settings_emulation);
        addSettingsRow(emulation, getString(R.string.device_profile_title), appDeviceProfileLabel(app),
            v -> showDeviceProfiles(app, () -> settingsRowValue(v).setText(appDeviceProfileLabel(app))));
        if (hasPspSaves) {
            addGameAction(emulation, dialog, R.string.menu_p2g_layout, () -> showP2GViewOptions(app));
        }
        if ("com.rockstargames.gta3vc".equals(app.bundleId)) {
            addGameAction(emulation, dialog, R.string.menu_performance_tests,
                () -> showPerformanceTests(app));
            addGameAction(emulation, dialog, R.string.menu_audio_tests, () -> showAudioTests(app));
        }

        LinearLayout manage = settingsSection(layout, R.string.game_settings_manage);
        addGameAction(manage, dialog, R.string.pause_report,
            () -> GameReport.offer(this, app.name, app.bundleId, null));
        addGameAction(manage, dialog, R.string.menu_add_to_home, () -> addShortcut(app));
        addDestructiveAction(manage, dialog, R.string.menu_delete_game, () -> confirmDelete(app));
    }

    private void addGameAction(LinearLayout card, Dialog dialog, int label, Runnable action) {
        addSettingsRow(card, getString(label), null, v -> {
            dialog.dismiss();
            action.run();
        });
    }

    private void addDestructiveAction(LinearLayout card, Dialog dialog, int label, Runnable action) {
        addSettingsDivider(card);
        LinearLayout row = new LinearLayout(this);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setMinimumHeight(dp(52));
        row.setPadding(dp(16), dp(8), dp(16), dp(8));
        row.setBackground(new RippleDrawable(ColorStateList.valueOf(0x28FF453A),
            null, new ColorDrawable(Color.WHITE)));
        row.setFocusable(true);
        row.setOnClickListener(v -> {
            dialog.dismiss();
            action.run();
        });
        row.addView(makeText(getString(label), 15, GameDialog.DANGER_TEXT, true),
            new LinearLayout.LayoutParams(0, -2, 1));
        card.addView(row, new LinearLayout.LayoutParams(-1, -2));
    }

    private class AppAdapter extends BaseAdapter {
        private final int coverInset;
        private final int coverRadius;

        AppAdapter(int coverInset, int coverRadius) {
            this.coverInset = coverInset;
            this.coverRadius = coverRadius;
        }

        @Override
        public int getCount() {
            return apps.size();
        }

        @Override
        public Object getItem(int position) {
            return apps.get(position);
        }

        @Override
        public long getItemId(int position) {
            return position;
        }

        @Override
        public View getView(int position, View convertView, ViewGroup parent) {
            LinearLayout item;
            if (convertView instanceof LinearLayout) {
                item = (LinearLayout) convertView;
            } else {
                item = new LinearLayout(LauncherActivity.this);
                item.setOrientation(LinearLayout.VERTICAL);
                FrameLayout frame = new FrameLayout(LauncherActivity.this);
                frame.setClipChildren(false);

                ImageView poster = new SquareCoverView(LauncherActivity.this);
                GradientDrawable shape = new GradientDrawable();
                shape.setColor(0xFF1E1E24);
                shape.setCornerRadius(coverRadius);
                poster.setBackground(shape);
                poster.setClipToOutline(true);
                poster.setElevation(dp(6));
                GradientDrawable rim = new GradientDrawable();
                rim.setCornerRadius(coverRadius);
                rim.setStroke(Math.max(1, dp(1)), 0x1EFFFFFF);
                poster.setForeground(new RippleDrawable(
                    ColorStateList.valueOf(0x36FFFFFF), rim, shape));
                frame.addView(poster, new FrameLayout.LayoutParams(-1, -2));

                // Top-left frosted status capsule with colored indicator dot.
                LinearLayout statusBadge = new LinearLayout(LauncherActivity.this);
                statusBadge.setOrientation(LinearLayout.HORIZONTAL);
                statusBadge.setGravity(Gravity.CENTER_VERTICAL);
                statusBadge.setPadding(dp(7), dp(3), dp(8), dp(3));
                statusBadge.setBackground(GameDialog.shape(
                    LauncherActivity.this, 0xCC141418, 10, 0x22FFFFFF));
                statusBadge.setElevation(dp(7));
                View dot = new View(LauncherActivity.this);
                LinearLayout.LayoutParams dotParams = new LinearLayout.LayoutParams(dp(6), dp(6));
                dotParams.setMarginEnd(dp(5));
                statusBadge.addView(dot, dotParams);
                TextView statusText = makeText("", 10.5f, TEXT, true);
                statusText.setSingleLine(true);
                statusText.setEllipsize(TextUtils.TruncateAt.END);
                statusBadge.addView(statusText);
                FrameLayout.LayoutParams statusParams = new FrameLayout.LayoutParams(-2, -2,
                    Gravity.TOP | Gravity.START);
                statusParams.setMargins(dp(7), dp(7), dp(7), 0);
                frame.addView(statusBadge, statusParams);

                // Top-right frosted favorite star circle.
                ImageView star = new ImageView(LauncherActivity.this);
                star.setImageDrawable(new LibraryIcon(Icon.STAR_FILLED, GameDialog.GOLD));
                star.setPadding(dp(5), dp(5), dp(5), dp(5));
                star.setBackground(GameDialog.shape(
                    LauncherActivity.this, 0xCC141418, 12, 0x22FFFFFF));
                star.setElevation(dp(7));
                FrameLayout.LayoutParams starParams = new FrameLayout.LayoutParams(dp(24), dp(24),
                    Gravity.TOP | Gravity.END);
                starParams.setMargins(0, dp(7), dp(7), 0);
                frame.addView(star, starParams);

                // Bottom-right subtle "..." button for 1-tap access to game details.
                ImageView more = new ImageView(LauncherActivity.this);
                more.setImageDrawable(new LibraryIcon(Icon.MORE, TEXT));
                more.setPadding(dp(5), dp(5), dp(5), dp(5));
                more.setBackground(GameDialog.buttonBackground(
                    LauncherActivity.this, 0xAA141418, 0x26FFFFFF, 13));
                more.setElevation(dp(7));
                more.setFocusable(false);
                more.setFocusableInTouchMode(false);
                more.setContentDescription(getString(R.string.game_settings_manage));
                FrameLayout.LayoutParams moreParams = new FrameLayout.LayoutParams(dp(26), dp(26),
                    Gravity.BOTTOM | Gravity.END);
                moreParams.setMargins(0, 0, dp(7), dp(7));
                frame.addView(more, moreParams);

                LinearLayout.LayoutParams coverParams = new LinearLayout.LayoutParams(-1, -2);
                coverParams.setMargins(coverInset, 0, coverInset, 0);
                item.addView(frame, coverParams);

                TextView name = makeText("", 13.5f, TEXT, true);
                name.setGravity(Gravity.CENTER);
                name.setSingleLine(true);
                name.setEllipsize(TextUtils.TruncateAt.END);
                LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(-1, -2);
                params.topMargin = dp(8);
                item.addView(name, params);

                TextView played = makeText("", 11, GameDialog.SUBTLE, false);
                played.setGravity(Gravity.CENTER);
                played.setSingleLine(true);
                played.setEllipsize(TextUtils.TruncateAt.END);
                LinearLayout.LayoutParams playedParams = new LinearLayout.LayoutParams(-1, -2);
                playedParams.topMargin = dp(2);
                item.addView(played, playedParams);
            }
            FrameLayout frame = (FrameLayout) item.getChildAt(0);
            ImageView poster = (ImageView) frame.getChildAt(0);
            LinearLayout statusBadge = (LinearLayout) frame.getChildAt(1);
            View statusDot = statusBadge.getChildAt(0);
            TextView statusLabel = (TextView) statusBadge.getChildAt(1);
            ImageView star = (ImageView) frame.getChildAt(2);
            ImageView more = (ImageView) frame.getChildAt(3);
            TextView name = (TextView) item.getChildAt(1);
            TextView played = (TextView) item.getChildAt(2);
            App app = apps.get(position);
            bindGameArtwork(poster, app);
            int color = statusColor(app.status);
            statusBadge.setVisibility(color != 0 ? View.VISIBLE : View.GONE);
            if (color != 0) {
                statusDot.setBackground(GameDialog.shape(LauncherActivity.this, color, 3, 0, 0));
                statusLabel.setText(getResources().getStringArray(R.array.library_status)[app.status]);
            }
            star.setVisibility(app.favorite ? View.VISIBLE : View.GONE);
            more.setOnClickListener(v -> showDetails(app));
            name.setText(app.name);
            String text = playedText(app);
            played.setText(text.isEmpty() ? " " : text);
            return item;
        }
    }

    private void bindGameArtwork(ImageView image, App app) {
        boolean usePoster = showGamePosters() && app.poster != null;
        Bitmap artwork = usePoster ? app.poster : app.icon;
        image.setScaleType(usePoster
            ? ImageView.ScaleType.CENTER_CROP : ImageView.ScaleType.FIT_CENTER);
        int padding = artwork == null ? dp(8) : 0;
        image.setPadding(padding, padding, padding, padding);
        if (artwork == null) {
            image.setImageDrawable(new LibraryIcon(Icon.GAME, 0xFF919198));
        } else {
            image.setImageBitmap(artwork);
        }
    }

    private static class SquareCoverView extends ImageView {
        SquareCoverView(android.content.Context context) {
            super(context);
        }

        @Override
        protected void onMeasure(int widthSpec, int heightSpec) {
            int size = View.MeasureSpec.getSize(widthSpec);
            setMeasuredDimension(size, size);
        }
    }

    // ---- Actions ----

    private void launch(App app) {
        launch(app, null);
    }

    private void launch(App app, String performanceMode) {
        launch(app, performanceMode, null);
    }

    private void launch(App app, String performanceMode, String audioMode) {
        List<String> args = new ArrayList<>();
        args.add(app.path);
        args.addAll(quickOptions.toArgs());
        String widePref = expandedViewPref(app.bundleId);
        if (widePref != null
                && getSharedPreferences(PREFS, MODE_PRIVATE).getBoolean(widePref, false)) {
            args.add("--p2g-wide-screen");
        }
        String profile = appDeviceProfile(app);
        args.add("--device-profile=" + (profile != null ? profile : globalDeviceProfile()));
        if (performanceMode != null) {
            args.add("--device-profile=iPhone4,1");
            args.add("--performance-test=" + performanceMode);
        }
        if (audioMode != null) {
            args.add("--audio-test=" + audioMode);
        }
        if (pendingArm64Backend != null) {
            args.add("--arm64-metal-backend=" + pendingArm64Backend);
            pendingArm64Backend = null;
        }
        if (pendingArm64VkProfile) {
            args.add("--arm64-vk-profile");
            pendingArm64VkProfile = false;
        }
        if (pendingArm64TickProfile) {
            args.add("--arm64-tick-profile");
            pendingArm64TickProfile = false;
        }
        if (pendingArm64HleProfile) {
            args.add("--arm64-hle-profile");
            pendingArm64HleProfile = false;
        }
        if (pendingArm64MetalTrace) {
            args.add("--arm64-metal-trace");
            pendingArm64MetalTrace = false;
        }
        if (pendingArm64MetalDrawTrace) {
            args.add("--arm64-metal-draw-trace");
            pendingArm64MetalDrawTrace = false;
        }
        if (pendingArm64MetalFrames) {
            args.add("--arm64-metal-frames");
            pendingArm64MetalFrames = false;
        }
        if (pendingArm64GlesTgtTrace) {
            args.add("--arm64-gles-tgt-trace");
            pendingArm64GlesTgtTrace = false;
        }
        if (pendingArm64GlesDumpShaders) {
            args.add("--arm64-gles-dump-shaders");
            pendingArm64GlesDumpShaders = false;
        }
        if (pendingArm64Il2cppProbe != null) {
            args.add("--arm64-il2cpp-probe=" + pendingArm64Il2cppProbe);
            pendingArm64Il2cppProbe = null;
        }
        if (pendingArm64AutoTouch != null) {
            args.add("--arm64-auto-touch=" + pendingArm64AutoTouch);
            pendingArm64AutoTouch = null;
        }
        if (pendingArm64Il2cppClassFilter != null) {
            args.add("--arm64-il2cpp-class-filter=" + pendingArm64Il2cppClassFilter);
            pendingArm64Il2cppClassFilter = null;
        }
        if (app.key == null) {
            app.key = Library.key(app.bundleId, app.path);
        }
        Library.started(this, app.key);
        Intent intent = new Intent(this, MainActivity.class);
        intent.putExtra(MainActivity.EXTRA_ARGS, args.toArray(new String[0]));
        intent.putExtra(MainActivity.EXTRA_LIBRARY_KEY, app.key);
        intent.putExtra(MainActivity.EXTRA_GAME_NAME, app.name);
        intent.putExtra(MainActivity.EXTRA_GAME_BUNDLE, app.bundleId);
        startActivity(intent);
    }

    // ---- Home screen shortcuts ----

    /// Shortcuts open the launcher with this action, which starts the game
    /// straight away.
    private static final String ACTION_PLAY = "org.pomehle.android.action.PLAY";
    private static final String EXTRA_APP_PATH = "org.pomehle.android.APP_PATH";
    private static final String EXTRA_BUNDLE_ID = "org.pomehle.android.BUNDLE_ID";
    private static final String EXTRA_APP_NAME = "org.pomehle.android.APP_NAME";
    /** Test hook: `--es org.pomehle.android.ARM64_BACKEND vulkan` picks the ARM64 backend. */
    private static final String EXTRA_ARM64_BACKEND = "org.pomehle.android.ARM64_BACKEND";
    private static final String EXTRA_ARM64_VK_PROFILE = "org.pomehle.android.ARM64_VK_PROFILE";
    private static final String EXTRA_ARM64_TICK_PROFILE = "org.pomehle.android.ARM64_TICK_PROFILE";
    private static final String EXTRA_ARM64_HLE_PROFILE = "org.pomehle.android.ARM64_HLE_PROFILE";
    private static final String EXTRA_ARM64_METAL_TRACE = "org.pomehle.android.ARM64_METAL_TRACE";
    private static final String EXTRA_ARM64_IL2CPP_PROBE = "org.pomehle.android.ARM64_IL2CPP_PROBE";
    private static final String EXTRA_ARM64_AUTO_TOUCH = "org.pomehle.android.ARM64_AUTO_TOUCH";
    private static final String EXTRA_ARM64_IL2CPP_CLASS_FILTER = "org.pomehle.android.ARM64_IL2CPP_CLASS_FILTER";
    private static final String EXTRA_ARM64_METAL_DRAW_TRACE = "org.pomehle.android.ARM64_METAL_DRAW_TRACE";
    private static final String EXTRA_ARM64_METAL_FRAMES = "org.pomehle.android.ARM64_METAL_FRAMES";
    private static final String EXTRA_ARM64_GLES_TGT_TRACE = "org.pomehle.android.ARM64_GLES_TGT_TRACE";
    private static final String EXTRA_ARM64_GLES_DUMP_SHADERS = "org.pomehle.android.ARM64_GLES_DUMP_SHADERS";
    private String pendingArm64Backend;
    private boolean pendingArm64VkProfile;
    private boolean pendingArm64TickProfile;
    private boolean pendingArm64HleProfile;
    private boolean pendingArm64MetalTrace;
    private boolean pendingArm64MetalDrawTrace;
    private boolean pendingArm64MetalFrames;
    private boolean pendingArm64GlesTgtTrace;
    private boolean pendingArm64GlesDumpShaders;
    private String pendingArm64Il2cppProbe;
    private String pendingArm64AutoTouch;
    private String pendingArm64Il2cppClassFilter;

    private void addShortcut(App app) {
        Intent play = new Intent(this, LauncherActivity.class)
            .setAction(ACTION_PLAY)
            .putExtra(EXTRA_APP_PATH, app.path)
            .putExtra(EXTRA_BUNDLE_ID, app.bundleId)
            .putExtra(EXTRA_APP_NAME, app.name);
        Bitmap icon = app.icon != null ? app.icon : app.poster;
        android.graphics.drawable.Icon shortcutIcon = icon != null
            ? android.graphics.drawable.Icon.createWithBitmap(icon)
            : android.graphics.drawable.Icon.createWithResource(this, BuildConfig.APP_ICON);
        android.content.pm.ShortcutManager manager =
            getSystemService(android.content.pm.ShortcutManager.class);
        if (manager == null || !manager.isRequestPinShortcutSupported()) {
            Toast.makeText(this, R.string.shortcut_unsupported, Toast.LENGTH_LONG).show();
            return;
        }
        String id = "game:" + (app.bundleId.isEmpty() ? app.path : app.bundleId);
        android.content.pm.ShortcutInfo info =
            new android.content.pm.ShortcutInfo.Builder(this, id)
                .setShortLabel(app.name)
                .setIcon(shortcutIcon)
                .setIntent(play)
                .build();
        // The home screen asks for confirmation and says when it's added.
        manager.requestPinShortcut(info, null);
    }

    /**
     * Starts the game a shortcut is for. Returns false if the intent isn't
     * from a shortcut, or the game is gone (which is pointed out).
     */
    private boolean playFromShortcut(Intent intent) {
        if (intent == null || !ACTION_PLAY.equals(intent.getAction())) {
            return false;
        }
        String path = intent.getStringExtra(EXTRA_APP_PATH);
        if (path == null || !path.endsWith(".app") || !new File(path).isDirectory()) {
            Toast.makeText(this, R.string.shortcut_game_missing, Toast.LENGTH_LONG).show();
            return false;
        }
        App app = new App();
        app.path = path;
        app.bundleId = intent.getStringExtra(EXTRA_BUNDLE_ID);
        if (app.bundleId == null) {
            app.bundleId = "";
        }
        app.name = intent.getStringExtra(EXTRA_APP_NAME);
        String arm64Backend = intent.getStringExtra(EXTRA_ARM64_BACKEND);
        if (arm64Backend != null && !arm64Backend.isEmpty()) {
            pendingArm64Backend = arm64Backend;
        }
        if (intent.getBooleanExtra(EXTRA_ARM64_VK_PROFILE, false)) {
            pendingArm64VkProfile = true;
        }
        if (intent.getBooleanExtra(EXTRA_ARM64_TICK_PROFILE, false)) {
            pendingArm64TickProfile = true;
        }
        if (intent.getBooleanExtra(EXTRA_ARM64_HLE_PROFILE, false)) {
            pendingArm64HleProfile = true;
        }
        if (intent.getBooleanExtra(EXTRA_ARM64_METAL_TRACE, false)) {
            pendingArm64MetalTrace = true;
        }
        if (intent.getBooleanExtra(EXTRA_ARM64_METAL_DRAW_TRACE, false)) {
            pendingArm64MetalDrawTrace = true;
        }
        if (intent.getBooleanExtra(EXTRA_ARM64_METAL_FRAMES, false)) {
            pendingArm64MetalFrames = true;
        }
        if (intent.getBooleanExtra(EXTRA_ARM64_GLES_TGT_TRACE, false)) {
            pendingArm64GlesTgtTrace = true;
        }
        if (intent.getBooleanExtra(EXTRA_ARM64_GLES_DUMP_SHADERS, false)) {
            pendingArm64GlesDumpShaders = true;
        }
        String il2cppProbe = intent.getStringExtra(EXTRA_ARM64_IL2CPP_PROBE);
        if (il2cppProbe != null && !il2cppProbe.isEmpty()) {
            pendingArm64Il2cppProbe = il2cppProbe;
        }
        String autoTouch = intent.getStringExtra(EXTRA_ARM64_AUTO_TOUCH);
        if (autoTouch != null && !autoTouch.isEmpty()) {
            pendingArm64AutoTouch = autoTouch;
        }
        String il2cppClassFilter = intent.getStringExtra(EXTRA_ARM64_IL2CPP_CLASS_FILTER);
        if (il2cppClassFilter != null && !il2cppClassFilter.isEmpty()) {
            pendingArm64Il2cppClassFilter = il2cppClassFilter;
        }
        launch(app);
        return true;
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        playFromShortcut(intent);
    }

    private void showP2GViewOptions(App app) {
        SharedPreferences prefs = getSharedPreferences(PREFS, MODE_PRIVATE);
        final String pref = expandedViewPref(app.bundleId);
        GameDialog dialog = new GameDialog(this, getString(R.string.p2g_layout_title, app.name));
        dialog.choices(
            new String[]{getString(R.string.p2g_standard), getString(R.string.p2g_wide)},
            prefs.getBoolean(pref, false) ? 1 : 0,
            which -> prefs.edit().putBoolean(pref, which == 1).apply());
        dialog.show();
    }

    private static final String PERFORMANCE_REPORT = "PomeHLE_performance_tests.txt";

    private void showPerformanceTests(final App app) {
        final String[] modes = {"reference", "low-resolution", "quiet-log", "low-resolution-quiet-log"};
        String[] choices = {getString(R.string.perf_choice_a), getString(R.string.perf_choice_b),
            getString(R.string.perf_choice_c), getString(R.string.perf_choice_d),
            getString(R.string.perf_view_reports), getString(R.string.perf_clear_reports)};
        GameDialog dialog = new GameDialog(this, R.string.perf_title);
        dialog.message(getText(R.string.perf_description));
        dialog.actionList(choices, choices.length - 1, which -> {
            if (which < modes.length) {
                launch(app, modes[which]);
            } else if (which == modes.length) {
                showPerformanceReport();
            } else {
                GameDialog confirm = new GameDialog(this, R.string.perf_clear_title);
                confirm.message(getText(R.string.perf_clear_message));
                confirm.action(R.string.cancel, false, null);
                confirm.destructiveAction(R.string.clear, () -> {
                    File report = new File(getBaseDir(), PERFORMANCE_REPORT);
                    boolean cleared = !report.exists() || report.delete();
                    Toast.makeText(this, cleared ? R.string.reports_cleared : R.string.clear_failed,
                        Toast.LENGTH_SHORT).show();
                });
                confirm.show();
            }
        });
        dialog.action(R.string.close, false, null);
        dialog.show();
    }

    private void showAudioTests(final App app) {
        final String[] modes = {"original", "smooth-edges", "lower-volume"};
        String[] choices = {getString(R.string.audio_original), getString(R.string.audio_smooth_edges),
            getString(R.string.audio_lower_volume), getString(R.string.audio_view_report)};
        GameDialog dialog = new GameDialog(this, R.string.audio_title);
        dialog.message(getString(R.string.audio_description, getString(R.string.mark_noise)));
        dialog.actionList(choices, -1, which -> {
            if (which < modes.length) {
                launch(app, null, modes[which]);
            } else {
                showPerformanceReport();
            }
        });
        dialog.action(R.string.close, false, null);
        dialog.show();
    }

    private void showPerformanceReport() {
        byte[] bytes = readFile(new File(getBaseDir(), PERFORMANCE_REPORT), 64 * 1024);
        if (bytes == null || bytes.length == 0) {
            Toast.makeText(this, R.string.no_test_results, Toast.LENGTH_LONG).show();
            return;
        }
        final String report = "Device: " + android.os.Build.MANUFACTURER + " " + android.os.Build.MODEL
            + "\nAndroid: " + android.os.Build.VERSION.RELEASE
            + "\nCPU/GL/present values are host wall time, not GPU execution time. "
            + "Readback is part of present time. Instrumentation adds overhead.\n\n"
            + new String(bytes, StandardCharsets.UTF_8);
        showTextDialog(getString(R.string.test_report_title), report, getString(R.string.share), () -> {
            Intent intent = new Intent(Intent.ACTION_SEND);
            intent.setType("text/plain");
            intent.putExtra(Intent.EXTRA_TEXT, report);
            try {
                startActivity(Intent.createChooser(intent, getString(R.string.share_test_report)));
            } catch (ActivityNotFoundException e) {
                Toast.makeText(this, R.string.no_share_app, Toast.LENGTH_LONG).show();
            }
        });
    }

    private void confirmDelete(final App app) {
        GameDialog dialog = new GameDialog(this, getString(R.string.delete_title, app.name));
        dialog.message(getText(R.string.delete_message));
        dialog.action(R.string.cancel, false, null);
        dialog.destructiveAction(R.string.delete, () -> {
            if (deleteRecursively(new File(app.path))) {
                Toast.makeText(this, R.string.deleted, Toast.LENGTH_SHORT).show();
            } else {
                Toast.makeText(this, R.string.delete_failed, Toast.LENGTH_LONG).show();
            }
            rescan();
        });
        dialog.show();
    }

    private static boolean deleteRecursively(File file) {
        File[] children = file.isDirectory() ? file.listFiles() : null;
        if (children != null) {
            for (File child : children) {
                deleteRecursively(child);
            }
        }
        return file.delete();
    }

    private void showLog() {
        byte[] tail = readFile(new File(getBaseDir(), LOG_FILE), 48 * 1024);
        final String log = tail != null ? new String(tail, StandardCharsets.UTF_8) : "";
        showTextDialog(getString(R.string.log_title, LOG_FILE), log, getString(R.string.share), () -> {
            Intent intent = new Intent(Intent.ACTION_SEND);
            intent.setType("text/plain");
            intent.putExtra(Intent.EXTRA_TEXT, log);
            try {
                startActivity(Intent.createChooser(intent, getString(R.string.share_log)));
            } catch (ActivityNotFoundException e) {
                Toast.makeText(this, R.string.no_share_app, Toast.LENGTH_LONG).show();
            }
        });
    }

    private void showCopyright() {
        showTextDialog(getString(R.string.copyright),
            new String(nativeCopyrightText(getAssets()), StandardCharsets.UTF_8), null, null);
    }

    /** A full-screen dark-glass viewer for logs, test reports, and notices. */
    @SuppressWarnings("deprecation")
    private void showTextDialog(String title, String text, String extraButton, Runnable extra) {
        final Dialog dialog = new Dialog(this, android.R.style.Theme_Material_NoActionBar);
        LinearLayout layout = new LinearLayout(this);
        layout.setOrientation(LinearLayout.VERTICAL);
        layout.setBackgroundColor(GameDialog.BG);

        LinearLayout bar = new LinearLayout(this);
        bar.setOrientation(LinearLayout.HORIZONTAL);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        bar.setPadding(dp(20), dp(14), dp(16), dp(12));
        TextView heading = makeText(title, 20, TEXT, true);
        heading.setMaxLines(1);
        heading.setEllipsize(TextUtils.TruncateAt.END);
        heading.setAccessibilityHeading(true);
        bar.addView(heading, new LinearLayout.LayoutParams(0, -2, 1));

        TextView copyBtn = makeButton(getString(R.string.copy), false, v -> {
            ClipboardManager clipboard = getSystemService(ClipboardManager.class);
            if (clipboard != null) {
                clipboard.setPrimaryClip(ClipData.newPlainText(title, text));
                Toast.makeText(this, R.string.copied, Toast.LENGTH_SHORT).show();
            }
        });
        copyBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        copyBtn.setPadding(dp(14), 0, dp(14), 0);
        copyBtn.setMinHeight(dp(36));
        LinearLayout.LayoutParams copyParams = new LinearLayout.LayoutParams(-2, dp(36));
        copyParams.setMarginStart(dp(10));
        bar.addView(copyBtn, copyParams);

        if (extraButton != null) {
            TextView extraBtn = makeButton(extraButton, true, v -> extra.run());
            extraBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
            extraBtn.setPadding(dp(14), 0, dp(14), 0);
            extraBtn.setMinHeight(dp(36));
            LinearLayout.LayoutParams extraParams = new LinearLayout.LayoutParams(-2, dp(36));
            extraParams.setMarginStart(dp(8));
            bar.addView(extraBtn, extraParams);
        }

        ImageView close = iconButton(new LibraryIcon(Icon.CLOSE, TEXT_DIM), R.string.close,
            Glass.NEUTRAL, v -> dialog.dismiss());
        close.setPadding(dp(10), dp(10), dp(10), dp(10));
        GameDialog.addPressFeedback(close);
        LinearLayout.LayoutParams closeParams = new LinearLayout.LayoutParams(dp(36), dp(36));
        closeParams.setMarginStart(dp(8));
        bar.addView(close, closeParams);
        layout.addView(bar, new LinearLayout.LayoutParams(-1, -2));

        FrameLayout cardWrap = new FrameLayout(this);
        cardWrap.setPadding(dp(16), 0, dp(16), dp(16));
        ScrollView scroll = new ScrollView(this);
        scroll.setBackground(GameDialog.shape(this, GameDialog.CARD, 20, GameDialog.BORDER));
        scroll.setClipToOutline(true);
        scroll.setClipToPadding(false);
        scroll.setPadding(dp(16), dp(14), dp(16), dp(14));
        TextView body = makeText(text, 12.5f, 0xE6FFFFFF, false);
        body.setTypeface(Typeface.MONOSPACE);
        body.setLineSpacing(dp(3), 1f);
        body.setTextIsSelectable(true);
        scroll.addView(body, new ViewGroup.LayoutParams(-1, -2));
        cardWrap.addView(scroll, new FrameLayout.LayoutParams(-1, -1));
        layout.addView(cardWrap, new LinearLayout.LayoutParams(-1, 0, 1));
        if (extra != null) {
            // Logs are most useful from the end.
            scroll.post(() -> scroll.fullScroll(View.FOCUS_DOWN));
        }

        dialog.setContentView(layout);
        Window window = dialog.getWindow();
        if (window != null) {
            window.setLayout(-1, -1);
            window.setStatusBarColor(Color.TRANSPARENT);
            window.setNavigationBarColor(Color.TRANSPARENT);
            window.setNavigationBarContrastEnforced(false);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                window.setDecorFitsSystemWindows(false);
                layout.setOnApplyWindowInsetsListener((view, insets) -> {
                    Insets safe = insets.getInsets(WindowInsets.Type.systemBars()
                        | WindowInsets.Type.displayCutout());
                    view.setPadding(safe.left, safe.top, safe.right, safe.bottom);
                    return insets;
                });
            } else {
                window.getDecorView().setSystemUiVisibility(
                    View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                        | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
                layout.setOnApplyWindowInsetsListener((view, insets) -> {
                    view.setPadding(
                        insets.getSystemWindowInsetLeft(),
                        insets.getSystemWindowInsetTop(),
                        insets.getSystemWindowInsetRight(),
                        insets.getSystemWindowInsetBottom());
                    return insets;
                });
            }
        }
        dialog.show();
    }

    // ---- Quick options ----

    private static int deviceProfileIndex(String value) {
        for (int i = 0; i < DEVICE_PROFILES.length; i++) {
            if (DEVICE_PROFILES[i].equals(value)) {
                return i;
            }
        }
        return -1;
    }

    /// Unknown or wrongly typed old preferences behave like a missing choice.
    private String readDeviceProfile(String key) {
        try {
            String value = mergedDeviceProfile(
                getSharedPreferences(PREFS, MODE_PRIVATE).getString(key, null));
            return deviceProfileIndex(value) >= 0 ? value : null;
        } catch (ClassCastException e) {
            return null;
        }
    }

    private String globalDeviceProfile() {
        String value = readDeviceProfile(PREF_DEVICE_PROFILE);
        return value != null ? value : "auto";
    }

    private String appDeviceProfileKey(App app) {
        // Bundle IDs survive reimporting or renaming the game's IPA. Namespace
        // the path fallback so it cannot collide with a bundle identifier.
        return PREF_APP_DEVICE_PROFILE + (app.bundleId != null && !app.bundleId.isEmpty()
            ? "bundle:" + app.bundleId : "path:" + app.path);
    }

    private String appDeviceProfile(App app) {
        return readDeviceProfile(appDeviceProfileKey(app));
    }

    private String[] deviceProfileLabels() {
        return getResources().getStringArray(R.array.device_profile_labels);
    }

    private String deviceProfileLabel(String profile) {
        int index = deviceProfileIndex(profile);
        return deviceProfileLabels()[index >= 0 ? index : 0];
    }

    private String appDeviceProfileLabel(App app) {
        String profile = appDeviceProfile(app);
        return profile != null ? deviceProfileLabel(profile)
            : getString(R.string.device_profile_use_global, deviceProfileLabel(globalDeviceProfile()));
    }

    /// Single-choice lists scroll on smaller phones; no cramped row of models.
    private void showDeviceProfiles(final App app, final Runnable onChanged) {
        String global = globalDeviceProfile();
        String selected = app != null ? appDeviceProfile(app) : global;
        int offset = app != null ? 1 : 0;
        String[] choices = new String[DEVICE_PROFILES.length + offset];
        if (app != null) {
            choices[0] = getString(R.string.device_profile_use_global, deviceProfileLabel(global));
        }
        System.arraycopy(deviceProfileLabels(), 0, choices, offset, DEVICE_PROFILES.length);

        GameDialog dialog = new GameDialog(this, R.string.device_profile_title);
        String summary = getString(R.string.device_profile_global, deviceProfileLabel(global))
            + (app != null
                ? "\n" + getString(R.string.device_profile_this_game, appDeviceProfileLabel(app))
                : "")
            + "\n\n" + getString(R.string.device_profile_hint);
        dialog.message(summary);
        dialog.choices(choices, selected == null ? 0 : deviceProfileIndex(selected) + offset,
            which -> {
                SharedPreferences.Editor editor = getSharedPreferences(PREFS, MODE_PRIVATE).edit();
                String key = app != null ? appDeviceProfileKey(app) : PREF_DEVICE_PROFILE;
                if (app != null && which == 0) {
                    editor.remove(key);
                } else {
                    editor.putString(key, DEVICE_PROFILES[which - offset]);
                }
                editor.apply();
                if (onChanged != null) {
                    onChanged.run();
                }
            });
        dialog.show();
    }

    private void showQuickOptions() {
        showSettingsSheet(getString(R.string.settings), this::populateQuickOptions,
            () -> quickOptions.save(getBaseDir()));
    }

    @SuppressWarnings("deprecation")
    private void showSettingsSheet(String heading, BiConsumer<Dialog, LinearLayout> populate,
                                   Runnable onDismiss) {
        boolean tablet = getResources().getConfiguration().smallestScreenWidthDp >= 600;
        Dialog dialog = new Dialog(this, android.R.style.Theme_Material_NoActionBar);
        FrameLayout root = new FrameLayout(this);
        LinearLayout panel = new LinearLayout(this);
        panel.setOrientation(LinearLayout.VERTICAL);
        GradientDrawable panelBackground = GameDialog.shape(this, SETTINGS_BG, 28, GameDialog.BORDER);
        if (!tablet) {
            float radius = dp(28);
            panelBackground.setCornerRadii(new float[]{radius, radius, radius, radius, 0, 0, 0, 0});
        }
        root.setBackground(panelBackground);
        root.setClipToOutline(true);
        root.addView(panel, new FrameLayout.LayoutParams(-1, -1));

        // Subtle iOS sheet grabber handle on phone bottom sheets.
        if (!tablet) {
            View grabber = new View(this);
            grabber.setBackground(roundedBackground(0x36FFFFFF, 2));
            LinearLayout.LayoutParams grabberParams = new LinearLayout.LayoutParams(dp(36), dp(4));
            grabberParams.gravity = Gravity.CENTER_HORIZONTAL;
            grabberParams.topMargin = dp(10);
            panel.addView(grabber, grabberParams);
        }

        LinearLayout header = new LinearLayout(this);
        header.setGravity(Gravity.CENTER_VERTICAL);
        header.setPadding(dp(22), dp(tablet ? 18 : 12), dp(18), dp(12));
        TextView title = makeText(heading, 24, INK, true);
        title.setMaxLines(2);
        title.setEllipsize(TextUtils.TruncateAt.END);
        title.setAccessibilityHeading(true);
        header.addView(title, new LinearLayout.LayoutParams(0, -2, 1));
        ImageView close = iconButton(new LibraryIcon(Icon.CLOSE, INK_DIM), R.string.close,
            Glass.NEUTRAL, v -> dialog.dismiss());
        close.setPadding(dp(11), dp(11), dp(11), dp(11));
        GameDialog.addPressFeedback(close);
        header.addView(close, new LinearLayout.LayoutParams(dp(40), dp(40)));
        panel.addView(header);

        ScrollView scroll = new ScrollView(this);
        scroll.setClipToPadding(false);
        scroll.setFillViewport(true);
        scroll.setVerticalScrollBarEnabled(false);
        LinearLayout layout = new LinearLayout(this);
        layout.setOrientation(LinearLayout.VERTICAL);
        layout.setPadding(dp(18), 0, dp(18), dp(22));
        scroll.addView(layout);
        panel.addView(scroll, new LinearLayout.LayoutParams(-1, 0, 1));

        populate.accept(dialog, layout);

        dialog.setContentView(root);
        dialog.setCanceledOnTouchOutside(true);
        dialog.setOnDismissListener(d -> {
            settingsDialog = null;
            if (onDismiss != null) {
                onDismiss.run();
            }
        });
        Window window = dialog.getWindow();
        window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
        window.addFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND);
        window.setDimAmount(0.62f);
        window.setGravity(tablet ? Gravity.CENTER : (Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL));
        window.setNavigationBarContrastEnforced(false);
        window.setNavigationBarColor(Color.TRANSPARENT);
        window.setNavigationBarDividerColor(Color.TRANSPARENT);
        if (!tablet) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                window.setDecorFitsSystemWindows(false);
                WindowManager.LayoutParams attrs = window.getAttributes();
                attrs.setFitInsetsTypes(WindowInsets.Type.statusBars() | WindowInsets.Type.captionBar());
                window.setAttributes(attrs);
                root.setOnApplyWindowInsetsListener((view, insets) -> {
                    Insets safe = insets.getInsets(
                        WindowInsets.Type.navigationBars() | WindowInsets.Type.displayCutout());
                    view.setPadding(safe.left, 0, safe.right, 0);
                    scroll.setPadding(0, 0, 0, safe.bottom);
                    return insets;
                });
            } else {
                window.getDecorView().setSystemUiVisibility(
                    View.SYSTEM_UI_FLAG_LAYOUT_STABLE | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
                root.setOnApplyWindowInsetsListener((view, insets) -> {
                    view.setPadding(insets.getSystemWindowInsetLeft(), 0, insets.getSystemWindowInsetRight(), 0);
                    scroll.setPadding(0, 0, 0, insets.getSystemWindowInsetBottom());
                    return insets;
                });
            }
        }
        dialog.show();
        settingsDialog = dialog;
        sizeSettingsDialog(window);
    }

    private void populateQuickOptions(Dialog dialog, LinearLayout layout) {
        LinearLayout display = settingsSection(layout, R.string.settings_display);
        addSettingChoice(display, R.string.option_filter, R.array.option_filter_choices,
            quickOptions.filter, i -> quickOptions.filter = i);
        addSettingChoice(display, R.string.option_aspect, R.array.option_aspect_choices,
            quickOptions.aspect, i -> quickOptions.aspect = i);
        addSettingChoice(display, R.string.option_orientation, R.array.option_orientation_choices,
            quickOptions.orientation, i -> quickOptions.orientation = i);
        addSettingChoice(display, R.string.option_scale, R.array.option_scale_choices,
            quickOptions.scaleHack, i -> quickOptions.scaleHack = i);
        addSwitch(display, getString(R.string.option_keep_screen_on), quickOptions.keepScreenOn,
            b -> quickOptions.keepScreenOn = b);

        LinearLayout emulation = settingsSection(layout, R.string.settings_emulation);
        addSettingsRow(emulation, getString(R.string.device_profile_title),
            deviceProfileLabel(globalDeviceProfile()), v -> showDeviceProfiles(null,
                () -> settingsRowValue(v).setText(deviceProfileLabel(globalDeviceProfile()))));
        addSwitch(emulation, getString(R.string.option_tilt_controls), quickOptions.tiltControls,
            b -> quickOptions.tiltControls = b);
        addSwitch(emulation, getString(R.string.option_network), quickOptions.network,
            b -> quickOptions.network = b);

        SharedPreferences prefs = getSharedPreferences(PREFS, MODE_PRIVATE);
        LinearLayout app = settingsSection(layout, R.string.settings_app);
        addSettingsRow(app, getString(R.string.language_title),
            Languages.name(this, Languages.chosenTag(this)), v -> showLanguages(dialog));
        addSwitch(app, getString(R.string.option_show_game_posters), showGamePosters(),
            showPosters -> {
                prefs.edit().putBoolean(PREF_SHOW_POSTERS, showPosters).apply();
                refreshGameArtwork();
                fetchPosters();
            });
        addSwitch(app, getString(R.string.option_check_updates),
            prefs.getBoolean(PREF_CHECK_UPDATES, true),
            b -> prefs.edit().putBoolean(PREF_CHECK_UPDATES, b).apply());
        addSettingsRow(app, getString(R.string.copyright), null, v -> showCopyright());
        TextView version = makeText(
            new String(nativeVersion(), StandardCharsets.UTF_8), 12, INK_DIM, false);
        version.setPadding(dp(16), dp(12), dp(16), 0);
        layout.addView(version);
    }

    private void sizeSettingsDialog(Window window) {
        Configuration config = getResources().getConfiguration();
        boolean tablet = config.smallestScreenWidthDp >= 600;
        int width = dp(Math.min(config.screenWidthDp - (tablet ? 48 : 0), 540));
        int height = tablet
            ? dp(Math.min(config.screenHeightDp - 64, 680))
            : dp(config.screenHeightDp - (isLandscape() ? 16 : 56));
        window.setLayout(width, height);
    }

    private LinearLayout settingsSection(LinearLayout parent, int title) {
        TextView heading = makeText(getString(title), 13, GameDialog.SUBTLE, true);
        heading.setAccessibilityHeading(true);
        heading.setPadding(dp(14), dp(16), dp(14), dp(8));
        parent.addView(heading);

        return settingsCard(parent);
    }

    private LinearLayout settingsCard(LinearLayout parent) {
        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackground(GameDialog.shape(this, SETTINGS_CARD, 18, 0x14FFFFFF));
        card.setClipToOutline(true);
        parent.addView(card, new LinearLayout.LayoutParams(-1, -2));
        return card;
    }

    private void addSettingsDivider(LinearLayout card) {
        if (card.getChildCount() == 0) {
            return;
        }
        View divider = new View(this);
        divider.setBackgroundColor(GameDialog.DIVIDER);
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(-1, 1);
        params.setMarginStart(dp(16));
        params.setMarginEnd(dp(16));
        card.addView(divider, params);
    }

    private void addSettingsRow(LinearLayout card, String label, String value,
                                    View.OnClickListener action) {
        addSettingsDivider(card);
        LinearLayout row = new LinearLayout(this);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setMinimumHeight(dp(52));
        row.setPadding(dp(16), dp(10), dp(16), dp(10));
        row.setBackground(new RippleDrawable(ColorStateList.valueOf(0x20FFFFFF),
            null, new ColorDrawable(Color.WHITE)));
        row.setOnClickListener(action);
        row.setFocusable(true);
        row.addView(makeText(label, 15, INK, false), new LinearLayout.LayoutParams(0, -2, 1));
        TextView detail = makeText(value, 14, INK_DIM, false);
        if (value != null) {
            detail.setMaxWidth(dp(160));
            detail.setGravity(Gravity.END);
            detail.setSingleLine(true);
            detail.setEllipsize(TextUtils.TruncateAt.END);
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(-2, -2);
            params.setMarginStart(dp(10));
            row.addView(detail, params);
        }
        ImageView arrow = new ImageView(this);
        arrow.setImageDrawable(new LibraryIcon(Icon.NEXT, GameDialog.SUBTLE));
        LinearLayout.LayoutParams arrowParams = new LinearLayout.LayoutParams(dp(15), dp(15));
        arrowParams.setMarginStart(dp(8));
        row.addView(arrow, arrowParams);
        card.addView(row, new LinearLayout.LayoutParams(-1, -2));
    }

    private TextView settingsRowValue(View row) {
        return (TextView) ((LinearLayout) row).getChildAt(1);
    }

    private void addSettingChoice(LinearLayout parent, int label, int choices, int selected,
                                  IntSetter setter) {
        String[] titles = getResources().getStringArray(choices);
        int[] current = {selected};
        addSettingsRow(parent, getString(label), titles[selected], v -> {
            GameDialog dialog = new GameDialog(this, label);
            dialog.choices(titles, current[0], which -> {
                current[0] = which;
                setter.set(which);
                settingsRowValue(v).setText(titles[which]);
            });
            dialog.show();
        });
    }

    /// Changing the language closes the settings and rebuilds the launcher in
    /// the new language.
    private void showLanguages(final Dialog settings) {
        final String current = Languages.chosenTag(this);
        int selected = 0;
        for (int i = 0; i < Languages.TAGS.length; i++) {
            if (Languages.TAGS[i].equals(current)) {
                selected = i;
            }
        }
        GameDialog dialog = new GameDialog(this, R.string.language_title);
        dialog.choices(Languages.names(this), selected, which -> {
            if (Languages.TAGS[which].equals(current)) {
                return;
            }
            Languages.choose(this, Languages.TAGS[which]);
            settings.dismiss();
            recreate();
        });
        dialog.show();
    }

    private interface IntSetter {
        void set(int value);
    }

    private interface BoolSetter {
        void set(boolean value);
    }

    private void addSwitch(LinearLayout parent, String label, boolean checked,
                           final BoolSetter setter) {
        addSettingsDivider(parent);
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setMinimumHeight(dp(52));
        row.setPadding(dp(16), dp(8), dp(14), dp(8));
        row.setBackground(new RippleDrawable(ColorStateList.valueOf(0x20FFFFFF),
            null, new ColorDrawable(Color.WHITE)));
        row.setFocusable(true);
        row.addView(makeText(label, 15, INK, false), new LinearLayout.LayoutParams(0, -2, 1));

        GameDialog.IosSwitch toggle = new GameDialog.IosSwitch(this, checked);
        toggle.setOnCheckedChangeListener(setter::set);
        LinearLayout.LayoutParams toggleParams = new LinearLayout.LayoutParams(-2, -2);
        toggleParams.setMarginStart(dp(12));
        row.addView(toggle, toggleParams);
        row.setOnClickListener(v -> toggle.toggle());
        parent.addView(row, new LinearLayout.LayoutParams(-1, -2));
    }

    /**
     * The options from the "quick options" dialog. They're remembered in the
     * same file, and turned into the same command-line options, as in the app
     * picker (src/environment/app_picker.rs).
     */
    static class QuickOptions {
        static final String FILE = "PomeHLE_quick_options.txt";
        static final String[] ASPECT = {null, "stretch", "fill", "integer"};
        static final String[] FILTER = {"smooth", "sharp", "pixel", "hq"};
        static final String[] ORIENTATION =
            {null, "--landscape-left", "--landscape-right", "--upside-down"};

        int scaleHack = 0; // 0: default, otherwise the --scale-hack= value
        int orientation = 0;
        int aspect = 0;
        int filter = 1; // sharp is the default on Android (see src/options.rs)
        boolean keepScreenOn = true;
        boolean tiltControls = true;
        boolean network = false;

        static int indexOf(String[] values, String value) {
            for (int i = 0; i < values.length; i++) {
                if (value.equals(values[i])) {
                    return i;
                }
            }
            return -1;
        }

        static QuickOptions load(File baseDir) {
            QuickOptions options = new QuickOptions();
            byte[] bytes = readFile(new File(baseDir, FILE), 64 * 1024);
            if (bytes == null) {
                return options;
            }
            for (String arg : new String(bytes, StandardCharsets.UTF_8).split("\n")) {
                arg = arg.trim();
                try {
                    if (arg.startsWith("--scale-hack=")) {
                        int value = Integer.parseInt(arg.substring("--scale-hack=".length()));
                        options.scaleHack = value >= 1 && value <= 4 ? value : 0;
                    } else if (arg.startsWith("--aspect=")) {
                        options.aspect = Math.max(0, indexOf(ASPECT, arg.substring(9)));
                    } else if (arg.startsWith("--filter=")) {
                        int i = indexOf(FILTER, arg.substring(9));
                        options.filter = i >= 0 ? i : options.filter;
                    } else if (indexOf(ORIENTATION, arg) >= 0) {
                        options.orientation = indexOf(ORIENTATION, arg);
                    } else if (arg.equals("--disable-analog-stick-tilt-controls")) {
                        options.tiltControls = false;
                    } else if (arg.equals("--allow-network-access")) {
                        options.network = true;
                    } else if (arg.equals("--keep-screen-on")) {
                        options.keepScreenOn = true;
                    } else if (arg.equals("--no-keep-screen-on")) {
                        options.keepScreenOn = false;
                    }
                } catch (NumberFormatException e) {
                    // Ignore it.
                }
            }
            return options;
        }

        List<String> toArgs() {
            List<String> args = new ArrayList<>();
            if (scaleHack != 0) {
                args.add("--scale-hack=" + scaleHack);
            }
            if (ORIENTATION[orientation] != null) {
                args.add(ORIENTATION[orientation]);
            }
            if (ASPECT[aspect] != null) {
                args.add("--aspect=" + ASPECT[aspect]);
            }
            args.add("--filter=" + FILTER[filter]);
            if (!tiltControls) {
                args.add("--disable-analog-stick-tilt-controls");
            }
            if (network) {
                args.add("--allow-network-access");
            }
            args.add(keepScreenOn ? "--keep-screen-on" : "--no-keep-screen-on");
            return args;
        }

        void save(File baseDir) {
            try (OutputStream out = new FileOutputStream(new File(baseDir, FILE))) {
                out.write(TextUtils.join("\n", toArgs()).getBytes(StandardCharsets.UTF_8));
            } catch (Exception e) {
                // Not essential.
            }
        }
    }

    // ---- Importing ----

    private void startImport() {
        Intent[] attempts = {pickIntent(Intent.ACTION_OPEN_DOCUMENT),
                             pickIntent(Intent.ACTION_GET_CONTENT)};
        for (Intent intent : attempts) {
            try {
                startActivityForResult(intent, REQUEST_IMPORT);
                return;
            } catch (ActivityNotFoundException | SecurityException e) {
                // Try the next one.
            }
        }
        Toast.makeText(this, R.string.no_file_picker, Toast.LENGTH_LONG).show();
    }

    private static Intent pickIntent(String action) {
        Intent intent = new Intent(action);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        // .ipa files have no well-known MIME type, so allow anything.
        intent.setType("*/*");
        intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        return intent;
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQUEST_IMPORT_PSP_SAVE_FOLDER
            || requestCode == REQUEST_IMPORT_PSP_SAVE_FILES) {
            if (resultCode == RESULT_OK && data != null && saveBundleId != null) {
                List<Uri> files = new ArrayList<>();
                ClipData clip = data.getClipData();
                if (clip != null) {
                    for (int i = 0; i < clip.getItemCount(); i++) {
                        files.add(clip.getItemAt(i).getUri());
                    }
                } else if (data.getData() != null) {
                    files.add(data.getData());
                }
                boolean folder = requestCode == REQUEST_IMPORT_PSP_SAVE_FOLDER;
                if (folder || !files.isEmpty()) {
                    importPspSave(folder ? data.getData() : null, files);
                }
            }
            return;
        }
        if (requestCode == REQUEST_IMPORT_SAVE || requestCode == REQUEST_EXPORT_SAVE) {
            if (resultCode == RESULT_OK && data != null && data.getData() != null
                && saveBundleId != null) {
                if (requestCode == REQUEST_IMPORT_SAVE) {
                    importSave(data.getData());
                } else {
                    exportSave(data.getData());
                }
            }
            return;
        }
        if (requestCode != REQUEST_IMPORT || resultCode != RESULT_OK || data == null) {
            return;
        }
        final List<Uri> uris = new ArrayList<>();
        ClipData clip = data.getClipData();
        if (clip != null) {
            for (int i = 0; i < clip.getItemCount(); i++) {
                uris.add(clip.getItemAt(i).getUri());
            }
        } else if (data.getData() != null) {
            uris.add(data.getData());
        }
        if (uris.isEmpty()) {
            return;
        }

        loading = true;
        updateStatus();
        statusText.setText(R.string.importing);
        // Copying can take a while for big files, so don't block the UI thread.
        new Thread(() -> {
            final String message = importAll(uris);
            runOnUiThread(() -> {
                Toast.makeText(this, message, Toast.LENGTH_LONG).show();
                rescan();
            });
        }).start();
    }

    private String importAll(List<Uri> uris) {
        File appsDir = getAppsDir();
        appsDir.mkdirs();
        int imported = 0;
        List<String> skipped = new ArrayList<>();
        List<String> failed = new ArrayList<>();
        for (Uri uri : uris) {
            String name = displayName(uri);
            if (name == null || !name.toLowerCase(Locale.ROOT).endsWith(".ipa")) {
                skipped.add(name != null ? name : String.valueOf(uri.getLastPathSegment()));
                continue;
            }
            // Don't let a strange name escape the apps directory.
            name = name.replace('/', '_').replace('\\', '_');
            try {
                unpackIpa(uri, name, appsDir);
                imported++;
            } catch (Exception e) {
                Log.e(TAG, "Couldn't import " + name, e);
                failed.add(name);
            }
        }

        String separator = getString(R.string.list_separator);
        StringBuilder message = new StringBuilder();
        message.append(getResources().getQuantityString(R.plurals.imported_games, imported, imported));
        if (!skipped.isEmpty()) {
            message.append('\n').append(
                getString(R.string.skipped_not_ipa, TextUtils.join(separator, skipped)));
        }
        if (!failed.isEmpty()) {
            message.append('\n').append(
                getString(R.string.import_failed, TextUtils.join(separator, failed)));
        }
        return message.toString();
    }

    private String displayName(Uri uri) {
        try (Cursor cursor = getContentResolver().query(
                uri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (cursor != null && cursor.moveToFirst() && !cursor.isNull(0)) {
                return cursor.getString(0);
            }
        } catch (Exception e) {
            // Fall back to the URI below.
        }
        return uri.getLastPathSegment();
    }

    /// Imports an IPA by unpacking its app bundle, like installing an app on an
    /// iPhone. The original file stays where it is.
    private void unpackIpa(Uri uri, String name, File appsDir) throws Exception {
        long size = fileSize(uri);
        if (size > 0 && appsDir.getUsableSpace() < size) {
            throw new Exception("Not enough storage for " + name);
        }
        File dest = appDirFor(appsDir, name);
        ParcelFileDescriptor file = getContentResolver().openFileDescriptor(uri, "r");
        if (file == null) {
            throw new Exception("Couldn't open " + uri);
        }
        String error = unpackWithProgress(file, dest);
        if (UNPACK_NOT_SEEKABLE.equals(error)) {
            // Some providers only offer a stream, so it needs a local copy.
            File temp = new File(getCacheDir(), "import.ipa");
            try {
                copy(uri, temp);
                error = unpackWithProgress(
                    ParcelFileDescriptor.open(temp, ParcelFileDescriptor.MODE_READ_ONLY), dest);
            } finally {
                temp.delete();
            }
        }
        if (!error.isEmpty()) {
            throw new Exception(error);
        }
    }

    private static File appDirFor(File appsDir, String ipaName) {
        return new File(appsDir, ipaName.substring(0, ipaName.length() - ".ipa".length()) + ".app");
    }

    /// Returns the error message, which is empty if it worked. The unpacker
    /// takes over the file.
    private String unpackWithProgress(ParcelFileDescriptor file, File dest) {
        final java.util.concurrent.atomic.AtomicBoolean done =
            new java.util.concurrent.atomic.AtomicBoolean();
        Thread progress = new Thread(() -> {
            while (!done.get()) {
                final int percent = nativeUnpackProgress();
                runOnUiThread(() -> {
                    if (!done.get()) {
                        statusText.setText(getString(R.string.importing_percent, percent));
                    }
                });
                try {
                    Thread.sleep(250);
                } catch (InterruptedException e) {
                    return;
                }
            }
        });
        progress.start();
        try {
            return new String(nativeUnpackIpa(file.detachFd(), dest.getPath()),
                StandardCharsets.UTF_8);
        } finally {
            done.set(true);
        }
    }

    private long fileSize(Uri uri) {
        try (Cursor cursor = getContentResolver().query(
                uri, new String[]{OpenableColumns.SIZE}, null, null, null)) {
            if (cursor != null && cursor.moveToFirst() && !cursor.isNull(0)) {
                return cursor.getLong(0);
            }
        } catch (Exception e) {
            // The size is only for progress and a quick storage check.
        }
        return -1;
    }

    private void copy(Uri uri, File dest) throws Exception {
        // Copy to a temporary name first, so a partially copied file is never
        // listed (or run).
        File temp = new File(dest.getParentFile(), dest.getName() + ".importing");
        try (InputStream in = getContentResolver().openInputStream(uri);
             OutputStream out = new FileOutputStream(temp)) {
            if (in == null) {
                throw new Exception("Couldn't open " + uri);
            }
            byte[] buffer = new byte[1 << 16];
            int count;
            while ((count = in.read(buffer)) != -1) {
                out.write(buffer, 0, count);
            }
        } catch (Exception e) {
            temp.delete();
            throw e;
        }
        if (dest.exists() && !dest.delete()) {
            temp.delete();
            throw new Exception("Couldn't replace " + dest);
        }
        if (!temp.renameTo(dest)) {
            temp.delete();
            throw new Exception("Couldn't rename " + temp);
        }
    }

    // ---- Saves ----

    private File getSaveDir(String bundleId) {
        return new File(new File(getBaseDir(), SANDBOX_DIR), bundleId);
    }

    private static String timestamp() {
        return new SimpleDateFormat("yyyyMMdd_HHmmss", Locale.ROOT).format(new Date());
    }

    /// The parts of an app's data that make up its saves (not tmp or caches).
    private static boolean isSavePath(String relative) {
        return (relative.equals("Documents") || relative.startsWith("Documents/")
                || relative.equals("Library") || relative.startsWith("Library/"))
            && !relative.equals("Library/Caches") && !relative.startsWith("Library/Caches/");
    }

    /// Writes an app's saves to `out` as a zip. Returns the number of files
    /// written and (in `count[1]`) skipped because they couldn't be read.
    private int[] writeSaveZip(String bundleId, OutputStream out) throws Exception {
        File saveDir = getSaveDir(bundleId);
        int[] count = {0, 0};
        try (ZipOutputStream zip = new ZipOutputStream(out)) {
            zip.putNextEntry(new ZipEntry(SAVE_MARKER));
            zip.write(("PomeHLE save\nbundle=" + bundleId + "\n").getBytes(StandardCharsets.UTF_8));
            zip.closeEntry();
            for (String top : new String[]{"Documents", "Library"}) {
                addToZip(zip, new File(saveDir, top), top, count);
            }
        }
        return count;
    }

    private static void addToZip(ZipOutputStream zip, File file, String relative, int[] count)
            throws Exception {
        if (!isSavePath(relative)) {
            return;
        }
        File[] children = file.listFiles();
        if (file.isDirectory()) {
            if (children != null) {
                for (File child : children) {
                    addToZip(zip, child, relative + "/" + child.getName(), count);
                }
            }
            return;
        }
        if (!file.isFile()) {
            return;
        }
        InputStream in;
        try {
            in = new FileInputStream(file);
        } catch (Exception e) {
            // E.g. a save copied in by hand that PomeHLE isn't allowed to read.
            count[1]++;
            return;
        }
        try (InputStream input = in) {
            zip.putNextEntry(new ZipEntry(relative));
            byte[] buffer = new byte[1 << 16];
            int n;
            while ((n = input.read(buffer)) != -1) {
                zip.write(buffer, 0, n);
            }
            zip.closeEntry();
        }
        count[0]++;
    }

    private static boolean hasFiles(File dir) {
        File[] children = dir.listFiles();
        if (children == null) {
            return false;
        }
        for (File child : children) {
            if (child.isFile() || hasFiles(child)) {
                return true;
            }
        }
        return false;
    }

    private boolean hasSaves(String bundleId) {
        File saveDir = getSaveDir(bundleId);
        return hasFiles(new File(saveDir, "Documents")) || hasFiles(new File(saveDir, "Library"));
    }

    private void startExportSave(App app) {
        if (!hasSaves(app.bundleId)) {
            Toast.makeText(this, getString(R.string.no_saves_yet, app.name), Toast.LENGTH_LONG).show();
            return;
        }
        saveBundleId = app.bundleId;
        saveAppName = app.name;
        Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType("application/zip");
        intent.putExtra(Intent.EXTRA_TITLE, app.bundleId + "_save_" + timestamp() + ".zip");
        try {
            startActivityForResult(intent, REQUEST_EXPORT_SAVE);
        } catch (ActivityNotFoundException | SecurityException e) {
            // No system "save as" screen: save it in PomeHLE's own folder.
            exportSaveToFolder();
        }
    }

    private void exportSave(final Uri uri) {
        final String bundleId = saveBundleId;
        final String name = saveAppName;
        new Thread(() -> {
            String message;
            try (OutputStream out = getContentResolver().openOutputStream(uri)) {
                if (out == null) {
                    throw new Exception("Couldn't open " + uri);
                }
                message = exportMessage(name, writeSaveZip(bundleId, out), "");
            } catch (Exception e) {
                message = getString(R.string.export_save_failed, e.getMessage());
            }
            final String text = message;
            runOnUiThread(() -> Toast.makeText(this, text, Toast.LENGTH_LONG).show());
        }).start();
    }

    private String exportMessage(String name, int[] count, String where) {
        String message = getResources().getQuantityString(
            R.plurals.exported_saves, count[0], name, count[0]) + where;
        if (count[1] > 0) {
            message += "\n" + getResources().getQuantityString(
                R.plurals.unreadable_files_skipped, count[1], count[1]);
        }
        return message;
    }

    private void exportSaveToFolder() {
        final String bundleId = saveBundleId;
        final String name = saveAppName;
        new Thread(() -> {
            String message;
            File dir = new File(getBaseDir(), SAVE_EXPORTS_DIR);
            File file = new File(dir, bundleId + "_save_" + timestamp() + ".zip");
            try {
                dir.mkdirs();
                int[] count;
                try (OutputStream out = new FileOutputStream(file)) {
                    count = writeSaveZip(bundleId, out);
                }
                message = exportMessage(name, count,
                    "\n" + getString(R.string.saved_in_folder,
                        SAVE_EXPORTS_DIR + "/" + file.getName()));
            } catch (Exception e) {
                file.delete();
                message = getString(R.string.export_save_failed, e.getMessage());
            }
            final String text = message;
            runOnUiThread(() -> Toast.makeText(this, text, Toast.LENGTH_LONG).show());
        }).start();
    }

    private void confirmImportSave(final App app) {
        GameDialog dialog = new GameDialog(this, getString(R.string.import_save_title, app.name));
        dialog.message(getString(R.string.import_save_message, SAVE_BACKUPS_DIR));
        dialog.action(R.string.cancel, false, null);
        dialog.action(R.string.choose_file, true, () -> {
            saveBundleId = app.bundleId;
            saveAppName = app.name;
            Intent[] attempts = {new Intent(Intent.ACTION_OPEN_DOCUMENT),
                                 new Intent(Intent.ACTION_GET_CONTENT)};
            for (Intent intent : attempts) {
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType("*/*");
                try {
                    startActivityForResult(intent, REQUEST_IMPORT_SAVE);
                    return;
                } catch (ActivityNotFoundException | SecurityException e) {
                    // Try the next one.
                }
            }
            Toast.makeText(this, R.string.no_file_picker, Toast.LENGTH_LONG).show();
        });
        dialog.show();
    }

    // ---- PSP saves (Monster Hunter Portable 2nd G, Freedom Unite) ----

    private void confirmImportPspSave(final App app) {
        GameDialog dialog = new GameDialog(this, getString(R.string.import_psp_save_title, app.name));
        dialog.message(getString(R.string.import_psp_save_message, SAVE_BACKUPS_DIR));
        dialog.setStackedActions(true);
        dialog.action(R.string.choose_folder, true, () -> {
            saveBundleId = app.bundleId;
            saveAppName = app.name;
            try {
                startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE),
                    REQUEST_IMPORT_PSP_SAVE_FOLDER);
            } catch (ActivityNotFoundException | SecurityException e) {
                Toast.makeText(this, R.string.no_file_picker, Toast.LENGTH_LONG).show();
            }
        });
        dialog.action(R.string.choose_files, false, () -> {
            saveBundleId = app.bundleId;
            saveAppName = app.name;
            Intent[] attempts = {new Intent(Intent.ACTION_OPEN_DOCUMENT),
                                 new Intent(Intent.ACTION_GET_CONTENT)};
            for (Intent intent : attempts) {
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType("*/*");
                intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
                try {
                    startActivityForResult(intent, REQUEST_IMPORT_PSP_SAVE_FILES);
                    return;
                } catch (ActivityNotFoundException | SecurityException e) {
                    // Try the next one.
                }
            }
            Toast.makeText(this, R.string.no_file_picker, Toast.LENGTH_LONG).show();
        });
        dialog.action(R.string.cancel, false, null);
        dialog.show();
    }

    /// Finds MHP2NDG.BIN and PARAM.SFO in a chosen folder (or in one of its
    /// subfolders named like a PSP save, e.g. if PSP/SAVEDATA was chosen) or
    /// among chosen files. Returns {save, PARAM.SFO or null}.
    private Uri[] findPspSave(Uri tree, List<Uri> files) {
        Uri[] found = new Uri[2];
        if (tree != null) {
            String folder = DocumentsContract.getTreeDocumentId(tree);
            if (findChild(tree, folder, "MHP2NDG.BIN") == null) {
                for (String name : PSP_SAVE_FOLDERS) {
                    String subfolder = findChild(tree, folder, name);
                    if (subfolder != null) {
                        folder = subfolder;
                        break;
                    }
                }
            }
            found[0] = documentUri(tree, findChild(tree, folder, "MHP2NDG.BIN"));
            found[1] = documentUri(tree, findChild(tree, folder, "PARAM.SFO"));
        } else {
            for (Uri uri : files) {
                String name = displayName(uri);
                if ("PARAM.SFO".equalsIgnoreCase(name)) {
                    found[1] = uri;
                } else if (found[0] == null || "MHP2NDG.BIN".equalsIgnoreCase(name)) {
                    found[0] = uri;
                }
            }
        }
        return found;
    }

    /// The document ID of the child of `parent` called `name` (any case).
    private String findChild(Uri tree, String parent, String name) {
        Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, parent);
        try (Cursor cursor = getContentResolver().query(children, new String[]{
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME}, null, null, null)) {
            while (cursor != null && cursor.moveToNext()) {
                if (name.equalsIgnoreCase(cursor.getString(1))) {
                    return cursor.getString(0);
                }
            }
        } catch (Exception e) {
            // Treated as missing.
        }
        return null;
    }

    private static Uri documentUri(Uri tree, String documentId) {
        return documentId == null ? null
            : DocumentsContract.buildDocumentUriUsingTree(tree, documentId);
    }

    private byte[] readAll(InputStream in) throws Exception {
        if (in == null) {
            throw new Exception("Couldn't open the file");
        }
        try (InputStream input = in; ByteArrayOutputStream out = new ByteArrayOutputStream()) {
            byte[] buffer = new byte[1 << 16];
            int n;
            while ((n = input.read(buffer)) != -1) {
                out.write(buffer, 0, n);
            }
            return out.toByteArray();
        }
    }

    /// Converts the chosen PSP save, backs up the current save, and puts the
    /// converted one in its place.
    private void importPspSave(final Uri tree, final List<Uri> files) {
        final String bundleId = saveBundleId;
        new Thread(() -> {
            String message;
            try {
                Uri[] found = findPspSave(tree, files);
                if (found[0] == null) {
                    throw new Exception(getString(R.string.psp_save_not_found));
                }
                byte[] save = readAll(getContentResolver().openInputStream(found[0]));
                byte[] sfo = found[1] == null ? null
                    : readAll(getContentResolver().openInputStream(found[1]));
                File documents = new File(getSaveDir(bundleId), "Documents");
                File current = new File(documents, "savedata.dat");
                byte[] currentBytes = null;
                if (current.isFile()) {
                    try {
                        currentBytes = readAll(new FileInputStream(current));
                    } catch (Exception e) {
                        // Then the default settings are used.
                    }
                }

                byte[] result = nativeImportPspSave(save, sfo, currentBytes);
                if (result == null || result.length == 0) {
                    throw new Exception("no result");
                }
                if (result[0] != 0) {
                    throw new Exception(new String(result, 1, result.length - 1,
                        StandardCharsets.UTF_8));
                }
                int namesLength = ByteBuffer.wrap(result, 1, 4)
                    .order(java.nio.ByteOrder.LITTLE_ENDIAN).getInt();
                String names = new String(result, 5, namesLength, StandardCharsets.UTF_8)
                    .replace("\n", getString(R.string.list_separator));

                // Write the new save next to the old one first, so nothing is
                // lost if that fails.
                documents.mkdirs();
                File temp = new File(documents, "savedata.dat.importing");
                try (OutputStream out = new FileOutputStream(temp)) {
                    out.write(result, 5 + namesLength, result.length - 5 - namesLength);
                }
                String backup = null;
                if (current.exists()) {
                    File backupDir = new File(new File(getBaseDir(), SAVE_BACKUPS_DIR),
                        bundleId + "_" + timestamp());
                    try {
                        moveAside(current, new File(new File(backupDir, "Documents"),
                            "savedata.dat"));
                    } catch (Exception e) {
                        temp.delete();
                        throw e;
                    }
                    backup = SAVE_BACKUPS_DIR + "/" + backupDir.getName();
                }
                if (!temp.renameTo(current)) {
                    throw new Exception("Couldn't rename " + temp);
                }
                message = backup == null
                    ? getString(R.string.imported_psp_save, names)
                    : getString(R.string.imported_psp_save_backup, names, backup);
            } catch (Exception e) {
                message = getString(R.string.import_psp_save_failed, e.getMessage());
            }
            final String text = message;
            runOnUiThread(() -> Toast.makeText(this, text, Toast.LENGTH_LONG).show());
        }).start();
    }

    /// Unpacks the zip into a fresh folder in the cache, then checks it and
    /// asks before replacing the app's saves with it.
    private void importSave(final Uri uri) {
        final String bundleId = saveBundleId;
        final String name = saveAppName;
        new Thread(() -> {
            final File staging = new File(getCacheDir(), "save_import");
            deleteRecursively(staging);
            String error = null;
            String zipBundleId = null;
            try {
                unzip(uri, staging);
                File root = saveRoot(staging);
                zipBundleId = readSaveMarker(staging);
                if (zipBundleId == null) {
                    zipBundleId = readSaveMarker(root);
                }
                if (!hasFiles(root)) {
                    error = getString(R.string.zip_has_no_saves);
                }
            } catch (Exception e) {
                error = getString(R.string.zip_unreadable);
            }
            final String failure = error;
            final String fromId = zipBundleId;
            runOnUiThread(() -> {
                if (failure != null) {
                    deleteRecursively(staging);
                    Toast.makeText(this, failure, Toast.LENGTH_LONG).show();
                } else if (fromId != null && !fromId.equals(bundleId)) {
                    final boolean[] accepted = {false};
                    GameDialog dialog = new GameDialog(this, getString(R.string.save_mismatch_title), true);
                    dialog.message(getString(R.string.save_mismatch_message, fromId, name, bundleId));
                    dialog.action(R.string.cancel, false, null);
                    dialog.destructiveAction(R.string.import_anyway, () -> {
                        accepted[0] = true;
                        applySave(staging, bundleId, name);
                    });
                    dialog.dialog.setOnDismissListener(d -> {
                        if (!accepted[0]) {
                            deleteRecursively(staging);
                        }
                    });
                    dialog.show();
                } else {
                    applySave(staging, bundleId, name);
                }
            });
        }).start();
    }

    private static String readSaveMarker(File dir) {
        String marker = readMarker(new File(dir, SAVE_MARKER));
        return marker != null ? marker : readMarker(new File(dir, LEGACY_SAVE_MARKER));
    }

    private void applySave(final File staging, final String bundleId, final String name) {
        new Thread(() -> {
            String message;
            File saveDir = getSaveDir(bundleId);
            String step = getString(R.string.step_move_old_saves);
            try {
                // The old saves are moved into the backup folder rather than
                // copied and deleted: saves copied in by hand (e.g. with a file
                // manager) may not be readable or deletable by PomeHLE, but
                // its own folders can still be moved.
                File backup = new File(new File(getBaseDir(), SAVE_BACKUPS_DIR),
                    bundleId + "_" + timestamp());
                moveAside(new File(saveDir, "Documents"), new File(backup, "Documents"));
                File[] libraryChildren = new File(saveDir, "Library").listFiles();
                if (libraryChildren != null) {
                    for (File child : libraryChildren) {
                        if (!child.getName().equals("Caches")) {
                            moveAside(child, new File(new File(backup, "Library"), child.getName()));
                        }
                    }
                }
                step = getString(R.string.step_write_new_saves);
                File root = saveRoot(staging);
                int count = installSave(root, saveDir);
                message = getResources().getQuantityString(
                    R.plurals.imported_saves, count, name, count);
            } catch (Exception e) {
                message = getString(R.string.import_save_failed, step, e.getMessage(),
                    SAVE_BACKUPS_DIR);
            }
            deleteRecursively(staging);
            final String text = message;
            runOnUiThread(() -> Toast.makeText(this, text, Toast.LENGTH_LONG).show());
        }).start();
    }

    /// Moves `file` (if it exists) to `dest`, which must not exist yet.
    private void moveAside(File file, File dest) throws Exception {
        if (!file.exists()) {
            return;
        }
        dest.getParentFile().mkdirs();
        if (!file.renameTo(dest)) {
            throw new Exception(getString(R.string.cant_move_old_save, file.getName()));
        }
    }

    /// Where the saves are in an unpacked zip: possibly inside a single folder
    /// (e.g. a zipped `PomeHLE_sandbox/<bundle id>` folder).
    private static File saveRoot(File staging) {
        File root = staging;
        while (true) {
            File[] children = root.listFiles();
            if (children == null) {
                return root;
            }
            File onlyDir = null;
            int others = 0;
            for (File child : children) {
                if ((child.getName().equals(SAVE_MARKER) || child.getName().equals(LEGACY_SAVE_MARKER))) {
                    continue;
                }
                if (child.isDirectory() && onlyDir == null) {
                    onlyDir = child;
                } else {
                    others++;
                }
            }
            if (onlyDir == null || others > 0 || onlyDir.getName().equals("Documents")
                || onlyDir.getName().equals("Library")) {
                return root;
            }
            root = onlyDir;
        }
    }

    /// Moves unpacked saves into the app's folder: `Documents` and `Library`
    /// keep their place, anything else goes into `Documents`.
    private static int installSave(File root, File saveDir) throws Exception {
        int count = 0;
        File[] children = root.listFiles();
        if (children == null) {
            return 0;
        }
        boolean structured = new File(root, "Documents").isDirectory()
            || new File(root, "Library").isDirectory();
        for (File child : children) {
            String childName = child.getName();
            if ((childName.equals(SAVE_MARKER) || childName.equals(LEGACY_SAVE_MARKER))) {
                continue;
            }
            File dest;
            if (structured && (childName.equals("Documents") || childName.equals("Library"))) {
                dest = new File(saveDir, childName);
            } else {
                dest = new File(new File(saveDir, "Documents"), childName);
            }
            count += moveTree(child, dest);
        }
        return count;
    }

    private static int moveTree(File source, File dest) throws Exception {
        if (source.isDirectory()) {
            dest.mkdirs();
            int count = 0;
            File[] children = source.listFiles();
            if (children != null) {
                for (File child : children) {
                    count += moveTree(child, new File(dest, child.getName()));
                }
            }
            return count;
        }
        dest.getParentFile().mkdirs();
        if (dest.exists()) {
            dest.delete();
        }
        if (!source.renameTo(dest)) {
            try (InputStream in = new FileInputStream(source);
                 OutputStream out = new FileOutputStream(dest)) {
                byte[] buffer = new byte[1 << 16];
                int n;
                while ((n = in.read(buffer)) != -1) {
                    out.write(buffer, 0, n);
                }
            }
        }
        return 1;
    }

    private void unzip(Uri uri, File dest) throws Exception {
        String destPath = dest.getCanonicalPath() + File.separator;
        int entries = 0;
        try (InputStream in = getContentResolver().openInputStream(uri);
             ZipInputStream zip = new ZipInputStream(in)) {
            ZipEntry entry;
            while ((entry = zip.getNextEntry()) != null) {
                entries++;
                String entryName = entry.getName().replace('\\', '/');
                // Skip files macOS adds to zips.
                if (entryName.startsWith("__MACOSX/") || entryName.endsWith("/.DS_Store")
                    || entryName.equals(".DS_Store")) {
                    continue;
                }
                File file = new File(dest, entryName);
                // Don't let a strange name escape the folder.
                if (!file.getCanonicalPath().startsWith(destPath)) {
                    continue;
                }
                if (entry.isDirectory()) {
                    file.mkdirs();
                    continue;
                }
                file.getParentFile().mkdirs();
                try (OutputStream out = new FileOutputStream(file)) {
                    byte[] buffer = new byte[1 << 16];
                    int n;
                    while ((n = zip.read(buffer)) != -1) {
                        out.write(buffer, 0, n);
                    }
                }
            }
        }
        if (entries == 0) {
            throw new Exception("Not a zip file");
        }
    }

    /// The bundle identifier in an exported save's marker file, if any.
    private static String readMarker(File marker) {
        byte[] data = readFile(marker, 4096);
        if (data == null) {
            return null;
        }
        for (String line : new String(data, StandardCharsets.UTF_8).split("\n")) {
            if (line.startsWith("bundle=")) {
                return line.substring("bundle=".length()).trim();
            }
        }
        return null;
    }

    // ---- Updates ----

    /// The version numbers in e.g. "v0.3.12" or "v0.3.12-2-gabcdef", or null.
    private static int[] parseVersion(String version) {
        Matcher m = Pattern.compile("v?(\\d+)\\.(\\d+)\\.(\\d+)").matcher(version);
        if (!m.find()) {
            return null;
        }
        return new int[]{Integer.parseInt(m.group(1)), Integer.parseInt(m.group(2)),
                         Integer.parseInt(m.group(3))};
    }

    private static boolean isNewer(int[] a, int[] b) {
        for (int i = 0; i < 3; i++) {
            if (a[i] != b[i]) {
                return a[i] > b[i];
            }
        }
        return false;
    }

    /// Asks GitHub for the latest release in the background, and shows a
    /// banner if it's newer than this version. Failures (e.g. no network) are
    /// ignored.
    private void checkForUpdate() {
        if (!getSharedPreferences(PREFS, MODE_PRIVATE).getBoolean(PREF_CHECK_UPDATES, true)) {
            return;
        }
        final int[] current = parseVersion(new String(nativeVersion(), StandardCharsets.UTF_8));
        if (current == null) {
            return;
        }
        new Thread(() -> {
            try {
                HttpURLConnection connection =
                    (HttpURLConnection) new URL(LATEST_RELEASE_URL).openConnection();
                connection.setConnectTimeout(8000);
                connection.setReadTimeout(8000);
                connection.setRequestProperty("Accept", "application/vnd.github+json");
                connection.setRequestProperty("User-Agent", "PomeHLE-UF");
                byte[] data;
                try (InputStream in = connection.getInputStream()) {
                    java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
                    byte[] buffer = new byte[1 << 14];
                    int n;
                    while ((n = in.read(buffer)) != -1 && out.size() < (1 << 20)) {
                        out.write(buffer, 0, n);
                    }
                    data = out.toByteArray();
                } finally {
                    connection.disconnect();
                }
                JSONObject release = new JSONObject(new String(data, StandardCharsets.UTF_8));
                String tag = release.getString("tag_name");
                int[] latest = parseVersion(tag);
                if (latest == null || !isNewer(latest, current)) {
                    return;
                }
                final UpdateInfo info = new UpdateInfo();
                info.version = tag;
                info.notes = release.optString("body", "");
                info.downloadUrl = release.optString("html_url", "");
                JSONArray assets = release.optJSONArray("assets");
                for (int i = 0; assets != null && i < assets.length(); i++) {
                    JSONObject asset = assets.getJSONObject(i);
                    if (asset.optString("name").endsWith("_Android_AArch64.apk")) {
                        info.downloadUrl = asset.optString("browser_download_url", info.downloadUrl);
                    }
                }
                runOnUiThread(() -> {
                    update = info;
                    showUpdateBanner();
                });
            } catch (Exception e) {
                // No network, GitHub unreachable, etc.: just don't show anything.
            }
        }).start();
    }

    private void showUpdateBanner() {
        if (updateSlot == null) {
            return;
        }
        updateSlot.removeAllViews();
        String ignored = getSharedPreferences(PREFS, MODE_PRIVATE).getString(PREF_IGNORED_VERSION, "");
        if (update == null || update.version.equals(ignored)) {
            return;
        }
        LinearLayout banner = makeBanner(
            new LibraryIcon(Icon.UPDATE, GameDialog.ACCENT_FOCUS),
            0x300A84FF, 0x550A84FF,
            getString(R.string.update_banner, update.version),
            0x220A84FF, 0x4D0A84FF, TEXT,
            v -> showUpdateDialog());
        FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(-1, -2);
        params.topMargin = dp(12);
        updateSlot.addView(banner, params);
    }

    /// The release notes are Markdown: keep the "Changes in ..." part (the
    /// rest describes the project and downloads), and drop the markup.
    private static String plainNotes(String notes) {
        notes = notes.replace("\r", "");
        int changes = notes.indexOf("Changes in ");
        if (changes >= 0) {
            notes = notes.substring(notes.lastIndexOf('\n', changes) + 1);
        }
        int built = notes.indexOf("\nBuilt from commit");
        if (built >= 0) {
            notes = notes.substring(0, built);
        }
        return notes.replaceAll("(?m)^#+\\s*", "")
            .replace("**", "")
            .replace("`", "")
            .replaceAll("\\[([^\\]]*)\\]\\([^)]*\\)", "$1")
            .trim();
    }

    private void showUpdateDialog() {
        final UpdateInfo info = update;
        if (info == null) {
            return;
        }
        GameDialog dialog = new GameDialog(this, getString(R.string.update_title, info.version));
        dialog.message(plainNotes(info.notes));
        dialog.action(R.string.ignore_version, false, () -> {
            getSharedPreferences(PREFS, MODE_PRIVATE).edit()
                .putString(PREF_IGNORED_VERSION, info.version).apply();
            showUpdateBanner();
        });
        dialog.action(R.string.download_apk, true, () -> {
            try {
                startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(info.downloadUrl)));
            } catch (ActivityNotFoundException e) {
                Toast.makeText(this, R.string.no_browser, Toast.LENGTH_LONG).show();
            }
        });
        dialog.show();
    }

    private enum Icon { ADD, CLOSE, SEARCH, FILTER, STAR, STAR_FILLED, PLAY, MORE, NEXT, GAME, UPDATE }

    private static class LibraryIcon extends Drawable {
        private final Icon icon;
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);

        LibraryIcon(Icon icon, int color) {
            this.icon = icon;
            paint.setColor(color);
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(1.9f);
            paint.setStrokeCap(Paint.Cap.ROUND);
            paint.setStrokeJoin(Paint.Join.ROUND);
            fill.setColor(color);
            fill.setStyle(Paint.Style.FILL);
        }

        @Override
        public void draw(Canvas canvas) {
            Rect bounds = getBounds();
            canvas.save();
            canvas.translate(bounds.left, bounds.top);
            canvas.scale(bounds.width() / 24f, bounds.height() / 24f);
            switch (icon) {
                case ADD:
                    canvas.drawLine(12, 5, 12, 19, paint);
                    canvas.drawLine(5, 12, 19, 12, paint);
                    break;
                case CLOSE:
                    canvas.drawLine(7, 7, 17, 17, paint);
                    canvas.drawLine(17, 7, 7, 17, paint);
                    break;
                case SEARCH:
                    canvas.drawCircle(10, 10, 5.5f, paint);
                    canvas.drawLine(14, 14, 20, 20, paint);
                    break;
                case FILTER:
                    canvas.drawLine(4, 6, 20, 6, paint);
                    canvas.drawLine(7, 12, 17, 12, paint);
                    canvas.drawLine(10, 18, 14, 18, paint);
                    break;
                case STAR:
                case STAR_FILLED: {
                    Path star = new Path();
                    star.moveTo(12, 3);
                    star.lineTo(15, 9);
                    star.lineTo(21.5f, 10);
                    star.lineTo(17, 14.5f);
                    star.lineTo(18, 21);
                    star.lineTo(12, 18);
                    star.lineTo(6, 21);
                    star.lineTo(7, 14.5f);
                    star.lineTo(2.5f, 10);
                    star.lineTo(9, 9);
                    star.close();
                    canvas.drawPath(star, icon == Icon.STAR_FILLED ? fill : paint);
                    break;
                }
                case PLAY: {
                    Path play = new Path();
                    play.moveTo(7, 5);
                    play.lineTo(19, 12);
                    play.lineTo(7, 19);
                    play.close();
                    canvas.drawPath(play, fill);
                    break;
                }
                case MORE:
                    canvas.drawCircle(6, 12, 1.8f, fill);
                    canvas.drawCircle(12, 12, 1.8f, fill);
                    canvas.drawCircle(18, 12, 1.8f, fill);
                    break;
                case GAME:
                    canvas.drawRoundRect(3, 6, 21, 18, 5, 5, paint);
                    canvas.drawLine(6, 12, 12, 12, paint);
                    canvas.drawLine(9, 9, 9, 15, paint);
                    canvas.drawPoint(16, 10.5f, paint);
                    canvas.drawPoint(18, 13.5f, paint);
                    break;
                case NEXT:
                    canvas.drawLine(9, 5, 16, 12, paint);
                    canvas.drawLine(16, 12, 9, 19, paint);
                    break;
                case UPDATE:
                    canvas.drawLine(12, 18, 12, 6, paint);
                    canvas.drawLine(7, 11, 12, 6, paint);
                    canvas.drawLine(17, 11, 12, 6, paint);
                    break;
            }
            canvas.restore();
        }

        @Override public void setAlpha(int alpha) { paint.setAlpha(alpha); fill.setAlpha(alpha); }
        @Override public void setColorFilter(ColorFilter filter) { paint.setColorFilter(filter); fill.setColorFilter(filter); }
        @Override @SuppressWarnings("deprecation") public int getOpacity() { return PixelFormat.TRANSLUCENT; }
        @Override public int getIntrinsicWidth() { return 24; }
        @Override public int getIntrinsicHeight() { return 24; }
    }

    /// A gear icon for the settings button, drawn here rather than taken from
    /// an icon set.
    private static class GearDrawable extends Drawable {
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);

        GearDrawable(int color) {
            paint.setColor(color);
            paint.setStyle(Paint.Style.FILL);
        }

        @Override
        public void draw(Canvas canvas) {
            Rect bounds = getBounds();
            float cx = bounds.exactCenterX();
            float cy = bounds.exactCenterY();
            float outer = Math.min(bounds.width(), bounds.height()) / 2f;
            float inner = outer * 0.74f;
            int teeth = 8;
            Path path = new Path();
            path.setFillType(Path.FillType.EVEN_ODD);
            for (int i = 0; i < teeth; i++) {
                double center = 2 * Math.PI * i / teeth;
                double[] angles = {center - 0.30, center - 0.18, center + 0.18, center + 0.30};
                float[] radii = {inner, outer, outer, inner};
                for (int j = 0; j < 4; j++) {
                    float x = cx + (float) Math.cos(angles[j]) * radii[j];
                    float y = cy + (float) Math.sin(angles[j]) * radii[j];
                    if (i == 0 && j == 0) {
                        path.moveTo(x, y);
                    } else {
                        path.lineTo(x, y);
                    }
                }
            }
            path.close();
            path.addCircle(cx, cy, outer * 0.32f, Path.Direction.CW);
            canvas.drawPath(path, paint);
        }

        @Override
        public void setAlpha(int alpha) {
            paint.setAlpha(alpha);
        }

        @Override
        public void setColorFilter(ColorFilter filter) {
            paint.setColorFilter(filter);
        }

        @Override
        public int getOpacity() {
            return PixelFormat.TRANSLUCENT;
        }

        @Override
        public int getIntrinsicWidth() {
            return 48;
        }

        @Override
        public int getIntrinsicHeight() {
            return 48;
        }
    }
}
