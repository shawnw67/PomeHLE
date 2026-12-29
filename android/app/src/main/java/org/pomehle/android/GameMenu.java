/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
package org.pomehle.android;

import android.app.Dialog;
import android.content.res.ColorStateList;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.ColorFilter;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.RenderEffect;
import android.graphics.Shader;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.graphics.drawable.StateListDrawable;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.PixelCopy;
import android.view.SurfaceView;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.animation.DecelerateInterpolator;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.RelativeLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

/**
 * In-game Control Center overlay and edge-snapping floating pause handle,
 * styled with Apple's dark-glass hierarchy and tactile motion.
 */
final class GameMenu {
    private static final int TILE_TOP = 0x24FFFFFF;
    private static final int TILE_BOTTOM = 0x16FFFFFF;
    private static final int TILE_ACTIVE_TOP = 0xFF1A90FF;
    private static final int TILE_ACTIVE_BOTTOM = 0xFF0A7AFF;
    private static final int TILE_ACTIVE_BORDER = 0x48FFFFFF;

    private static final float HANDLE_IDLE_ALPHA = 0.38f;
    private static final float HANDLE_ACTIVE_ALPHA = 0.96f;

    private final MainActivity activity;
    private final ViewGroup host;
    private final SurfaceView surface;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private FrameLayout overlay;
    private FrameLayout handle;
    private View handleDot;
    private boolean handlePositioned;
    private int handleHostWidth;
    private int handleHostHeight;
    private boolean closing;
    private static final int PREVIEW_MAX_EDGE = 256;
    private static final int FULL_CAPTURE_MAX_EDGE = 2560;

    private Dialog dialog;
    private Bitmap previewFrame;
    private Bitmap fullFrame;
    private boolean capturingFull;
    private int stickDirection;

    private ToggleTileViews fastForwardTile;
    private ToggleTileViews holdInputTile;
    private final View.OnLayoutChangeListener hostLayoutListener =
        (v, l, t, r, b, ol, ot, or, ob) -> positionHandle();

    GameMenu(MainActivity activity, ViewGroup host, SurfaceView surface) {
        this.activity = activity;
        this.host = host;
        this.surface = surface;
        installHandle();
    }

    boolean isOpen() {
        return overlay != null && !closing;
    }

    void destroy() {
        closeImmediate();
        if (host != null) {
            host.removeOnLayoutChangeListener(hostLayoutListener);
            if (handle != null) {
                host.removeView(handle);
            }
        }
        handle = null;
        handleDot = null;
    }

    private int dp(float value) {
        return GameDialog.dp(activity, value);
    }

    private enum IconKind {
        PAUSE,
        FAST_FORWARD,
        HOLD,
        SCREENSHOT,
        REPORT,
        QUIT,
        RESUME,
        CLOSE
    }

    private static final class ToggleTileViews {
        final LinearLayout root;
        final ImageView icon;
        final TextView subtitle;
        final IconKind kind;

        ToggleTileViews(LinearLayout root, ImageView icon, TextView subtitle, IconKind kind) {
            this.root = root;
            this.icon = icon;
            this.subtitle = subtitle;
            this.kind = kind;
        }
    }

    private void installHandle() {
        if (host == null) {
            return;
        }
        FrameLayout container = new FrameLayout(activity);
        container.setFocusable(false);
        container.setAlpha(HANDLE_IDLE_ALPHA);
        container.setContentDescription(activity.getString(R.string.pause_status_paused));

        LinearLayout pill = new LinearLayout(activity);
        pill.setOrientation(LinearLayout.HORIZONTAL);
        pill.setGravity(Gravity.CENTER);
        pill.setPadding(dp(11), 0, dp(11), 0);
        pill.setBackground(GameDialog.shape(activity, 0xA816161A, 12, 0x36FFFFFF));
        pill.setElevation(dp(4));

        ImageView icon = new ImageView(activity);
        icon.setImageDrawable(new MenuIcon(IconKind.PAUSE, GameDialog.TEXT, dp(2)));
        icon.setScaleType(ImageView.ScaleType.FIT_CENTER);
        icon.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        pill.addView(icon, new LinearLayout.LayoutParams(dp(13), dp(13)));

        View dot = new View(activity);
        dot.setBackground(GameDialog.shape(activity, GameDialog.ACCENT, 4, 0, 0));
        dot.setVisibility(View.GONE);
        LinearLayout.LayoutParams dotParams = new LinearLayout.LayoutParams(dp(6), dp(6));
        dotParams.setMarginStart(dp(6));
        pill.addView(dot, dotParams);
        handleDot = dot;

        FrameLayout.LayoutParams pillParams = new FrameLayout.LayoutParams(-2, dp(24), Gravity.CENTER);
        pill.setMinimumWidth(dp(40));
        container.addView(pill, pillParams);

        final int touchSlop = ViewConfiguration.get(activity).getScaledTouchSlop();
        container.setOnTouchListener(new View.OnTouchListener() {
            private float downRawX;
            private float downRawY;
            private float startX;
            private float startY;
            private boolean dragging;

            @Override
            public boolean onTouch(View v, MotionEvent event) {
                switch (event.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        downRawX = event.getRawX();
                        downRawY = event.getRawY();
                        startX = v.getX();
                        startY = v.getY();
                        dragging = false;
                        v.animate().alpha(HANDLE_ACTIVE_ALPHA).scaleX(1.06f).scaleY(1.06f)
                            .setDuration(90).start();
                        return true;
                    case MotionEvent.ACTION_MOVE: {
                        float dx = event.getRawX() - downRawX;
                        float dy = event.getRawY() - downRawY;
                        if (!dragging && Math.hypot(dx, dy) > touchSlop) {
                            dragging = true;
                        }
                        if (dragging) {
                            setHandlePosition(startX + dx, startY + dy);
                        }
                        return true;
                    }
                    case MotionEvent.ACTION_UP:
                        if (!dragging) {
                            v.animate().alpha(HANDLE_IDLE_ALPHA).scaleX(1f).scaleY(1f)
                                .setDuration(140).start();
                            open();
                        } else {
                            snapHandleToEdge();
                        }
                        return true;
                    case MotionEvent.ACTION_CANCEL:
                        snapHandleToEdge();
                        return true;
                    default:
                        return false;
                }
            }
        });

        handle = container;
        RelativeLayout.LayoutParams params = new RelativeLayout.LayoutParams(dp(60), dp(42));
        host.addView(container, params);
        host.addOnLayoutChangeListener(hostLayoutListener);
        container.post(this::positionHandle);
    }

    private int topSafeMargin() {
        int margin = dp(10);
        WindowInsets insets = host != null ? host.getRootWindowInsets() : null;
        if (insets != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P
                && insets.getDisplayCutout() != null) {
            margin = Math.max(margin, insets.getDisplayCutout().getSafeInsetTop());
        }
        return margin;
    }

    private int leftSafeMargin() {
        int margin = dp(10);
        WindowInsets insets = host != null ? host.getRootWindowInsets() : null;
        if (insets != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P
                && insets.getDisplayCutout() != null) {
            margin = Math.max(margin, insets.getDisplayCutout().getSafeInsetLeft());
        }
        return margin;
    }

    private int rightSafeMargin() {
        int margin = dp(10);
        WindowInsets insets = host != null ? host.getRootWindowInsets() : null;
        if (insets != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P
                && insets.getDisplayCutout() != null) {
            margin = Math.max(margin, insets.getDisplayCutout().getSafeInsetRight());
        }
        return margin;
    }

    private void setHandlePosition(float x, float y) {
        if (host == null || handle == null) {
            return;
        }
        int width = handle.getWidth() > 0 ? handle.getWidth() : dp(60);
        int height = handle.getHeight() > 0 ? handle.getHeight() : dp(42);
        int pad = dp(4);
        float maxX = Math.max(pad, host.getWidth() - width - pad);
        float maxY = Math.max(pad, host.getHeight() - height - pad);
        handle.setX(Math.max(pad, Math.min(maxX, x)));
        handle.setY(Math.max(pad, Math.min(maxY, y)));
    }

    /** Magnetically docks the floating handle to the nearest left or right edge. */
    private void snapHandleToEdge() {
        if (host == null || handle == null || host.getWidth() <= 0) {
            return;
        }
        int width = handle.getWidth() > 0 ? handle.getWidth() : dp(60);
        float centerX = handle.getX() + width / 2f;
        float targetX = centerX < host.getWidth() / 2f
            ? leftSafeMargin()
            : Math.max(leftSafeMargin(), host.getWidth() - width - rightSafeMargin());
        handle.animate()
            .x(targetX)
            .alpha(HANDLE_IDLE_ALPHA)
            .scaleX(1f)
            .scaleY(1f)
            .setDuration(200)
            .setInterpolator(new DecelerateInterpolator())
            .start();
    }

    private void positionHandle() {
        if (host == null || handle == null || host.getWidth() <= 0 || host.getHeight() <= 0) {
            return;
        }
        int width = handle.getWidth() > 0 ? handle.getWidth() : dp(60);
        if (!handlePositioned) {
            handlePositioned = true;
            setHandlePosition(host.getWidth() - width - rightSafeMargin(), topSafeMargin());
        } else if (handleHostWidth != host.getWidth() || handleHostHeight != host.getHeight()) {
            boolean dockedRight = handle.getX() + width / 2f >= handleHostWidth / 2f;
            int height = handle.getHeight() > 0 ? handle.getHeight() : dp(42);
            float oldRange = Math.max(1, handleHostHeight - height);
            float newRange = Math.max(0, host.getHeight() - height);
            float x = dockedRight
                ? host.getWidth() - width - rightSafeMargin()
                : leftSafeMargin();
            setHandlePosition(x, handle.getY() / oldRange * newRange);
        } else {
            setHandlePosition(handle.getX(), handle.getY());
        }
        handleHostWidth = host.getWidth();
        handleHostHeight = host.getHeight();
    }

    private void updateHandleIndicator() {
        if (handleDot == null) {
            return;
        }
        boolean active = activity.isFastForward() || activity.nativeHeldGameInputState() != 0;
        handleDot.setVisibility(active ? View.VISIBLE : View.GONE);
    }

    private Drawable controlTileBackground(boolean active) {
        GradientDrawable idle = new GradientDrawable(
            GradientDrawable.Orientation.TOP_BOTTOM,
            active ? new int[]{TILE_ACTIVE_TOP, TILE_ACTIVE_BOTTOM}
                   : new int[]{TILE_TOP, TILE_BOTTOM});
        idle.setCornerRadius(dp(20));
        idle.setStroke(dp(1), active ? TILE_ACTIVE_BORDER : GameDialog.BORDER);

        GradientDrawable focused = new GradientDrawable(
            GradientDrawable.Orientation.TOP_BOTTOM,
            active ? new int[]{0xFF2B9BFF, 0xFF1585FF}
                   : new int[]{0x38FFFFFF, 0x22FFFFFF});
        focused.setCornerRadius(dp(20));
        focused.setStroke(dp(2), GameDialog.ACCENT_FOCUS);

        StateListDrawable states = new StateListDrawable();
        states.addState(new int[]{android.R.attr.state_focused}, focused);
        states.addState(new int[0], idle);
        return new RippleDrawable(ColorStateList.valueOf(0x36FFFFFF), states, null);
    }

    /** iOS Control Center style wide horizontal toggle tile (icon badge + stacked label). */
    private ToggleTileViews toggleTile(IconKind kind, int label, Runnable action) {
        LinearLayout tile = new LinearLayout(activity);
        tile.setOrientation(LinearLayout.HORIZONTAL);
        tile.setGravity(Gravity.CENTER_VERTICAL);
        tile.setPadding(dp(12), dp(12), dp(14), dp(12));
        tile.setMinimumHeight(dp(68));
        tile.setBackground(controlTileBackground(false));
        tile.setFocusable(true);
        tile.setOnClickListener(v -> action.run());
        GameDialog.addPressFeedback(tile);

        ImageView icon = new ImageView(activity);
        icon.setImageDrawable(new MenuIcon(kind, GameDialog.TEXT, dp(2)));
        icon.setScaleType(ImageView.ScaleType.FIT_CENTER);
        icon.setPadding(dp(9), dp(9), dp(9), dp(9));
        icon.setBackground(GameDialog.shape(activity, 0x24FFFFFF, 19, 0, 0));
        icon.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        LinearLayout.LayoutParams iconParams = new LinearLayout.LayoutParams(dp(38), dp(38));
        iconParams.setMarginEnd(dp(11));
        tile.addView(icon, iconParams);

        LinearLayout texts = new LinearLayout(activity);
        texts.setOrientation(LinearLayout.VERTICAL);
        TextView title = GameDialog.text(activity, activity.getString(label), 14, GameDialog.TEXT);
        title.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        title.setMaxLines(1);
        title.setEllipsize(TextUtils.TruncateAt.END);
        texts.addView(title);

        TextView subtitle = GameDialog.text(activity, "", 12, GameDialog.MUTED);
        subtitle.setMaxLines(1);
        subtitle.setEllipsize(TextUtils.TruncateAt.END);
        LinearLayout.LayoutParams subParams = new LinearLayout.LayoutParams(-1, -2);
        subParams.topMargin = dp(2);
        texts.addView(subtitle, subParams);
        tile.addView(texts, new LinearLayout.LayoutParams(0, -2, 1));

        return new ToggleTileViews(tile, icon, subtitle, kind);
    }

    /** Compact frosted horizontal pill for secondary tools (Screenshot, Report). */
    private LinearLayout toolPill(IconKind kind, int label, Runnable action) {
        LinearLayout pill = new LinearLayout(activity);
        pill.setOrientation(LinearLayout.HORIZONTAL);
        pill.setGravity(Gravity.CENTER);
        pill.setPadding(dp(12), dp(11), dp(12), dp(11));
        pill.setMinimumHeight(dp(48));
        pill.setBackground(GameDialog.buttonBackground(activity, 0x1AFFFFFF, 0x1EFFFFFF, 16));
        pill.setFocusable(true);
        pill.setOnClickListener(v -> action.run());
        GameDialog.addPressFeedback(pill);

        ImageView icon = new ImageView(activity);
        icon.setImageDrawable(new MenuIcon(kind, GameDialog.MUTED, dp(1.9f)));
        icon.setScaleType(ImageView.ScaleType.FIT_CENTER);
        icon.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        LinearLayout.LayoutParams iconParams = new LinearLayout.LayoutParams(dp(18), dp(18));
        iconParams.setMarginEnd(dp(8));
        pill.addView(icon, iconParams);

        TextView text = GameDialog.text(activity, activity.getString(label), 13.5f, GameDialog.TEXT);
        text.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        text.setMaxLines(1);
        text.setEllipsize(TextUtils.TruncateAt.END);
        pill.addView(text);
        return pill;
    }

    private LinearLayout footerButton(IconKind kind, int label, int fill, int border,
                                      int contentColor, Runnable action) {
        LinearLayout button = new LinearLayout(activity);
        button.setOrientation(LinearLayout.HORIZONTAL);
        button.setGravity(Gravity.CENTER);
        button.setPadding(dp(10), dp(12), dp(10), dp(12));
        button.setMinimumHeight(dp(50));
        button.setBackground(GameDialog.buttonBackground(activity, fill, border, 17));
        button.setFocusable(true);
        button.setOnClickListener(v -> action.run());
        GameDialog.addPressFeedback(button);

        ImageView icon = new ImageView(activity);
        icon.setImageDrawable(new MenuIcon(kind, contentColor, dp(2)));
        icon.setScaleType(ImageView.ScaleType.FIT_CENTER);
        icon.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        LinearLayout.LayoutParams iconParams = new LinearLayout.LayoutParams(dp(18), dp(18));
        iconParams.setMarginEnd(dp(8));
        button.addView(icon, iconParams);

        TextView text = GameDialog.text(activity, activity.getString(label), 14.5f, contentColor);
        text.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        text.setMaxLines(1);
        text.setEllipsize(TextUtils.TruncateAt.END);
        button.addView(text);
        return button;
    }

    private void updateTileState(ToggleTileViews tile, boolean active, String subtitle) {
        tile.root.setBackground(controlTileBackground(active));
        tile.icon.setBackground(GameDialog.shape(
            activity, active ? 0x38FFFFFF : 0x20FFFFFF, 19, 0, 0));
        tile.icon.setImageDrawable(new MenuIcon(tile.kind, GameDialog.TEXT, dp(2)));
        tile.subtitle.setText(subtitle);
        tile.subtitle.setTextColor(active ? 0xE6FFFFFF : GameDialog.MUTED);
    }

    private void refreshToggleStates() {
        if (fastForwardTile != null) {
            boolean fast = activity.isFastForward();
            updateTileState(fastForwardTile, fast, fast ? "2×" : "1×");
        }
        if (holdInputTile != null) {
            int held = activity.nativeHeldGameInputState();
            String label;
            if (held == 1) {
                label = activity.getString(R.string.pause_hold_touch_short);
            } else if (held == 2) {
                label = activity.getString(R.string.pause_hold_button_short);
            } else {
                label = activity.getString(R.string.pause_state_off);
            }
            updateTileState(holdInputTile, held != 0, label);
        }
    }

    void open() {
        if (overlay != null || host == null) {
            return;
        }
        closing = false;
        if (handle != null) {
            handle.setVisibility(View.GONE);
        }
        previewFrame = null;
        fullFrame = null;
        capturingFull = false;
        stickDirection = 0;
        activity.updateGameMenuState(true);

        FrameLayout pane = new FrameLayout(activity);
        overlay = pane;
        pane.setClickable(true);
        pane.setBackgroundColor(0xD80E0E11);

        ImageView backdrop = new ImageView(activity);
        backdrop.setScaleType(ImageView.ScaleType.CENTER_CROP);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            backdrop.setRenderEffect(
                RenderEffect.createBlurEffect(dp(20), dp(20), Shader.TileMode.CLAMP));
        }
        pane.addView(backdrop, new FrameLayout.LayoutParams(-1, -1));

        View scrim = new View(activity);
        scrim.setBackgroundColor(Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
            ? 0xA20C0C0F : 0xCE0C0C0F);
        scrim.setOnClickListener(v -> close());
        pane.addView(scrim, new FrameLayout.LayoutParams(-1, -1));

        ScrollView scroll = new ScrollView(activity);
        scroll.setFillViewport(true);
        scroll.setClipToPadding(false);
        scroll.setVerticalScrollBarEnabled(false);
        pane.addView(scroll, new FrameLayout.LayoutParams(-1, -1));

        FrameLayout centerWrap = new FrameLayout(activity);
        centerWrap.setPadding(dp(20), dp(20), dp(20), dp(20));
        centerWrap.setOnClickListener(v -> close());
        scroll.addView(centerWrap, new ViewGroup.LayoutParams(-1, -2));

        int availableWidth = Math.max(dp(280), host.getWidth() - dp(40));
        int cardWidth = Math.min(dp(420), availableWidth);
        LinearLayout card = new LinearLayout(activity);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setPadding(dp(20), dp(20), dp(20), dp(20));
        GradientDrawable cardBg = new GradientDrawable(
            GradientDrawable.Orientation.TOP_BOTTOM,
            new int[]{0xF2222228, 0xF416161A});
        cardBg.setCornerRadius(dp(28));
        cardBg.setStroke(dp(1), GameDialog.BORDER);
        card.setBackground(cardBg);
        card.setElevation(dp(22));
        card.setClickable(true);

        // Header: live mini-frame preview, game name, paused badge, close button.
        LinearLayout header = new LinearLayout(activity);
        header.setOrientation(LinearLayout.HORIZONTAL);
        header.setGravity(Gravity.CENTER_VERTICAL);

        ImageView thumb = new ImageView(activity);
        thumb.setScaleType(ImageView.ScaleType.CENTER_CROP);
        thumb.setBackground(GameDialog.shape(activity, 0x20FFFFFF, 10, 0x24FFFFFF));
        thumb.setClipToOutline(true);
        LinearLayout.LayoutParams thumbParams = new LinearLayout.LayoutParams(dp(48), dp(36));
        thumbParams.setMarginEnd(dp(12));
        header.addView(thumb, thumbParams);

        LinearLayout titleBox = new LinearLayout(activity);
        titleBox.setOrientation(LinearLayout.VERTICAL);
        String gameTitle = activity.gameName();
        if (gameTitle == null || gameTitle.isEmpty()) {
            gameTitle = BuildConfig.APP_NAME;
        }
        TextView titleView = GameDialog.text(activity, gameTitle, 17, GameDialog.TEXT);
        titleView.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        titleView.setMaxLines(1);
        titleView.setEllipsize(TextUtils.TruncateAt.END);
        titleView.setAccessibilityHeading(true);
        titleBox.addView(titleView);

        TextView statusView = GameDialog.text(
            activity, activity.getString(R.string.pause_status_paused), 12, GameDialog.MUTED);
        LinearLayout.LayoutParams statusParams = new LinearLayout.LayoutParams(-2, -2);
        statusParams.topMargin = dp(2);
        titleBox.addView(statusView, statusParams);
        header.addView(titleBox, new LinearLayout.LayoutParams(0, -2, 1));

        ImageView closeBtn = new ImageView(activity);
        closeBtn.setImageDrawable(new MenuIcon(IconKind.CLOSE, GameDialog.MUTED, dp(2)));
        closeBtn.setScaleType(ImageView.ScaleType.FIT_CENTER);
        closeBtn.setPadding(dp(10), dp(10), dp(10), dp(10));
        closeBtn.setBackground(GameDialog.buttonBackground(activity, 0x1EFFFFFF, GameDialog.BORDER, 18));
        closeBtn.setContentDescription(activity.getString(R.string.pause_resume));
        closeBtn.setFocusable(true);
        closeBtn.setOnClickListener(v -> close());
        GameDialog.addPressFeedback(closeBtn);
        LinearLayout.LayoutParams closeParams = new LinearLayout.LayoutParams(dp(36), dp(36));
        closeParams.setMarginStart(dp(10));
        header.addView(closeBtn, closeParams);
        card.addView(header, new LinearLayout.LayoutParams(-1, -2));

        // Row 1: Control Center wide toggle tiles (Fast Forward + Hold Buttons).
        fastForwardTile = toggleTile(IconKind.FAST_FORWARD, R.string.pause_fast_forward, () -> {
            activity.toggleGameSpeed();
            refreshToggleStates();
        });
        holdInputTile = toggleTile(IconKind.HOLD, R.string.pause_hold_buttons,
            this::toggleHeldInput);
        LinearLayout toggleRow = new LinearLayout(activity);
        toggleRow.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams toggleRowParams = new LinearLayout.LayoutParams(-1, -2);
        toggleRowParams.topMargin = dp(18);
        toggleRow.addView(fastForwardTile.root, new LinearLayout.LayoutParams(0, -1, 1));
        LinearLayout.LayoutParams holdParams = new LinearLayout.LayoutParams(0, -1, 1);
        holdParams.setMarginStart(dp(10));
        toggleRow.addView(holdInputTile.root, holdParams);
        card.addView(toggleRow, toggleRowParams);
        refreshToggleStates();

        // Row 2: Compact secondary tools (Screenshot + Send Problem Log).
        LinearLayout toolsRow = new LinearLayout(activity);
        toolsRow.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams toolsRowParams = new LinearLayout.LayoutParams(-1, -2);
        toolsRowParams.topMargin = dp(10);
        toolsRow.addView(toolPill(IconKind.SCREENSHOT, R.string.pause_screenshot,
            this::saveScreenshot), new LinearLayout.LayoutParams(0, -2, 1));
        LinearLayout.LayoutParams reportParams = new LinearLayout.LayoutParams(0, -2, 1);
        reportParams.setMarginStart(dp(10));
        toolsRow.addView(toolPill(IconKind.REPORT, R.string.pause_report,
            this::openReport), reportParams);
        card.addView(toolsRow, toolsRowParams);

        // Row 3: Footer actions (Quit on left, primary blue Resume on right).
        LinearLayout footer = new LinearLayout(activity);
        footer.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout.LayoutParams footerParams = new LinearLayout.LayoutParams(-1, -2);
        footerParams.topMargin = dp(16);
        LinearLayout quit = footerButton(IconKind.QUIT, R.string.pause_quit,
            GameDialog.DANGER_SOFT, GameDialog.DANGER_BORDER, GameDialog.DANGER_TEXT,
            this::quitToLibrary);
        LinearLayout resume = footerButton(IconKind.RESUME, R.string.pause_resume,
            GameDialog.ACCENT, 0x33FFFFFF, GameDialog.TEXT, this::close);
        footer.addView(quit, new LinearLayout.LayoutParams(0, -2, 1f));
        LinearLayout.LayoutParams resumeParams = new LinearLayout.LayoutParams(0, -2, 1.1f);
        resumeParams.setMarginStart(dp(10));
        footer.addView(resume, resumeParams);
        card.addView(footer, footerParams);

        FrameLayout.LayoutParams cardParams = new FrameLayout.LayoutParams(cardWidth, -2, Gravity.CENTER);
        centerWrap.addView(card, cardParams);

        pane.setAlpha(0f);
        card.setScaleX(0.94f);
        card.setScaleY(0.94f);
        host.addView(pane, new ViewGroup.LayoutParams(-1, -1));
        pane.animate().alpha(1f).setDuration(150)
            .setInterpolator(new DecelerateInterpolator()).start();
        card.animate().scaleX(1f).scaleY(1f).setDuration(170)
            .setInterpolator(new DecelerateInterpolator()).start();

        resume.requestFocus();
        // Capture only a small preview bitmap (~125 KB vs ~12.5 MB) for the
        // blurred backdrop and 48dp thumbnail so opening the menu never stalls
        // the UI/RenderThread on large bitmap upload + blur. Full-res capture
        // is deferred until Screenshot or Report is tapped.
        capture(PREVIEW_MAX_EDGE, bitmap -> {
            if (overlay != pane) {
                if (bitmap != null) {
                    bitmap.recycle();
                }
                return;
            }
            previewFrame = bitmap;
            if (previewFrame != null) {
                backdrop.setImageBitmap(previewFrame);
                thumb.setImageBitmap(previewFrame);
            }
        });
    }

    void close() {
        if (overlay == null || closing) {
            return;
        }
        closing = true;
        if (dialog != null) {
            dialog.dismiss();
        }
        final FrameLayout pane = overlay;
        pane.animate().alpha(0f).setDuration(110)
            .setInterpolator(new DecelerateInterpolator())
            .withEndAction(() -> {
                if (overlay == pane) {
                    finishClose();
                }
            }).start();
    }

    private void closeImmediate() {
        if (overlay == null) {
            return;
        }
        overlay.animate().cancel();
        if (dialog != null) {
            dialog.dismiss();
        }
        finishClose();
    }

    private void finishClose() {
        if (overlay == null) {
            return;
        }
        host.removeView(overlay);
        overlay = null;
        closing = false;
        fastForwardTile = null;
        holdInputTile = null;
        if (previewFrame != null) {
            previewFrame.recycle();
            previewFrame = null;
        }
        if (fullFrame != null) {
            fullFrame.recycle();
            fullFrame = null;
        }
        capturingFull = false;
        activity.updateGameMenuState(false);
        activity.hideSystemBars();
        if (handle != null) {
            updateHandleIndicator();
            handle.setVisibility(View.VISIBLE);
            handle.bringToFront();
        }
        surface.requestFocus();
    }

    private void quitToLibrary() {
        closeImmediate();
        activity.finish();
    }

    private void showDialog(GameDialog panel) {
        if (!isOpen()) {
            return;
        }
        if (dialog != null) {
            dialog.dismiss();
        }
        dialog = panel.dialog;
        dialog.setOnDismissListener(d -> {
            if (dialog == d) {
                dialog = null;
            }
            activity.hideSystemBars();
        });
        panel.show();
    }

    private void toggleHeldInput() {
        int result = activity.nativeToggleHeldGameInput();
        int message;
        switch (result) {
            case 1: message = R.string.pause_held_last_touch; break;
            case 2: message = R.string.pause_held_last_button; break;
            case 3: message = R.string.pause_released_input; break;
            default:
                Toast.makeText(activity, R.string.pause_hold_no_input, Toast.LENGTH_SHORT).show();
                return;
        }
        refreshToggleStates();
        Toast.makeText(activity, message, Toast.LENGTH_SHORT).show();
    }

    boolean handleKey(KeyEvent event) {
        if (!isOpen()) {
            return false;
        }
        int key = event.getKeyCode();
        if (key == KeyEvent.KEYCODE_BUTTON_B || key == KeyEvent.KEYCODE_BUTTON_START) {
            if (event.getAction() == KeyEvent.ACTION_UP) {
                close();
            }
            return true;
        }
        if (key == KeyEvent.KEYCODE_BUTTON_A) {
            if (event.getAction() == KeyEvent.ACTION_UP) {
                View focus = overlay.findFocus();
                if (focus != null) {
                    focus.performClick();
                }
            }
            return true;
        }
        return false;
    }

    boolean handleStick(MotionEvent event) {
        if (event.getActionMasked() == MotionEvent.ACTION_MOVE) {
            float x = event.getAxisValue(MotionEvent.AXIS_HAT_X);
            float y = event.getAxisValue(MotionEvent.AXIS_HAT_Y);
            if (x == 0 && y == 0) {
                x = event.getX();
                y = event.getY();
            }
            int direction = 0;
            if (Math.max(Math.abs(x), Math.abs(y)) > 0.55f) {
                direction = Math.abs(x) >= Math.abs(y)
                    ? (x < 0 ? View.FOCUS_LEFT : View.FOCUS_RIGHT)
                    : (y < 0 ? View.FOCUS_UP : View.FOCUS_DOWN);
            }
            if (direction != 0 && direction != stickDirection) {
                View focused = overlay.findFocus();
                View next = focused == null ? null : focused.focusSearch(direction);
                if (next != null) {
                    next.requestFocus(direction);
                }
            }
            stickDirection = direction;
        }
        return true;
    }

    private void ensureFullFrame(java.util.function.Consumer<Bitmap> consumer) {
        if (fullFrame != null) {
            consumer.accept(fullFrame);
            return;
        }
        if (capturingFull) {
            Toast.makeText(activity, R.string.pause_capture_pending, Toast.LENGTH_SHORT).show();
            return;
        }
        FrameLayout pane = overlay;
        capturingFull = true;
        capture(FULL_CAPTURE_MAX_EDGE, bitmap -> {
            if (overlay != pane) {
                if (bitmap != null) {
                    bitmap.recycle();
                }
                return;
            }
            capturingFull = false;
            fullFrame = bitmap;
            consumer.accept(bitmap);
        });
    }

    private void saveScreenshot() {
        ensureFullFrame(bitmap -> {
            if (bitmap == null) {
                Toast.makeText(activity, R.string.pause_capture_failed, Toast.LENGTH_SHORT).show();
                return;
            }
            GameReport.saveImage(activity, bitmap);
        });
    }

    private void openReport() {
        ensureFullFrame(bitmap -> GameReport.offer(
            activity, activity.gameName(), activity.gameBundleId(), bitmap, this::showDialog));
    }

    private void capture(int maxEdge, java.util.function.Consumer<Bitmap> result) {
        if (!surface.getHolder().getSurface().isValid() || surface.getWidth() <= 0
                || surface.getHeight() <= 0) {
            result.accept(null);
            return;
        }
        float scale = Math.min(1f, (float) maxEdge / Math.max(surface.getWidth(), surface.getHeight()));
        Bitmap bitmap = Bitmap.createBitmap(Math.max(1, Math.round(surface.getWidth() * scale)),
            Math.max(1, Math.round(surface.getHeight() * scale)), Bitmap.Config.ARGB_8888);
        try {
            PixelCopy.request(surface, bitmap, status -> {
                if (status == PixelCopy.SUCCESS) {
                    result.accept(bitmap);
                } else {
                    bitmap.recycle();
                    result.accept(null);
                }
            }, mainHandler);
        } catch (IllegalArgumentException e) {
            bitmap.recycle();
            result.accept(null);
        }
    }

    /** Crisp vector icons matching LauncherActivity's rounded-stroke style. */
    private static final class MenuIcon extends Drawable {
        private final IconKind kind;
        private final Paint stroke = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path path = new Path();
        private final RectF rect = new RectF();

        MenuIcon(IconKind kind, int color, float strokeWidth) {
            this.kind = kind;
            stroke.setColor(color);
            stroke.setStyle(Paint.Style.STROKE);
            stroke.setStrokeWidth(strokeWidth);
            stroke.setStrokeCap(Paint.Cap.ROUND);
            stroke.setStrokeJoin(Paint.Join.ROUND);
            fill.setColor(color);
            fill.setStyle(Paint.Style.FILL);
        }

        @Override
        public void draw(Canvas canvas) {
            Rect b = getBounds();
            float s = Math.min(b.width(), b.height());
            if (s <= 0) {
                return;
            }
            float cx = b.exactCenterX();
            float cy = b.exactCenterY();
            float u = s / 24f;
            path.reset();
            switch (kind) {
                case PAUSE:
                    rect.set(cx - 5.5f * u, cy - 6.5f * u, cx - 1.8f * u, cy + 6.5f * u);
                    canvas.drawRoundRect(rect, 1.5f * u, 1.5f * u, fill);
                    rect.set(cx + 1.8f * u, cy - 6.5f * u, cx + 5.5f * u, cy + 6.5f * u);
                    canvas.drawRoundRect(rect, 1.5f * u, 1.5f * u, fill);
                    break;
                case FAST_FORWARD:
                    path.moveTo(cx - 8f * u, cy - 6f * u);
                    path.lineTo(cx - 1f * u, cy);
                    path.lineTo(cx - 8f * u, cy + 6f * u);
                    path.close();
                    path.moveTo(cx + 1f * u, cy - 6f * u);
                    path.lineTo(cx + 8f * u, cy);
                    path.lineTo(cx + 1f * u, cy + 6f * u);
                    path.close();
                    canvas.drawPath(path, fill);
                    break;
                case HOLD:
                    canvas.drawCircle(cx, cy, 8.2f * u, stroke);
                    canvas.drawCircle(cx, cy, 3.2f * u, fill);
                    break;
                case SCREENSHOT:
                    rect.set(cx - 9f * u, cy - 6.5f * u, cx + 9f * u, cy + 7.5f * u);
                    canvas.drawRoundRect(rect, 2.5f * u, 2.5f * u, stroke);
                    canvas.drawCircle(cx, cy + 0.5f * u, 3.3f * u, stroke);
                    canvas.drawLine(cx - 3.5f * u, cy - 9f * u, cx + 3.5f * u, cy - 9f * u, stroke);
                    break;
                case REPORT:
                    rect.set(cx - 9f * u, cy - 6.5f * u, cx + 9f * u, cy + 6.5f * u);
                    canvas.drawRoundRect(rect, 2.5f * u, 2.5f * u, stroke);
                    path.moveTo(cx - 8f * u, cy - 5f * u);
                    path.lineTo(cx, cy + 1f * u);
                    path.lineTo(cx + 8f * u, cy - 5f * u);
                    canvas.drawPath(path, stroke);
                    break;
                case QUIT:
                    path.moveTo(cx - 1f * u, cy - 7.5f * u);
                    path.lineTo(cx - 7.5f * u, cy - 7.5f * u);
                    path.lineTo(cx - 7.5f * u, cy + 7.5f * u);
                    path.lineTo(cx - 1f * u, cy + 7.5f * u);
                    canvas.drawPath(path, stroke);
                    canvas.drawLine(cx - 2f * u, cy, cx + 8f * u, cy, stroke);
                    path.reset();
                    path.moveTo(cx + 4.5f * u, cy - 4f * u);
                    path.lineTo(cx + 8.5f * u, cy);
                    path.lineTo(cx + 4.5f * u, cy + 4f * u);
                    canvas.drawPath(path, stroke);
                    break;
                case RESUME:
                    path.moveTo(cx - 5f * u, cy - 7f * u);
                    path.lineTo(cx + 7.5f * u, cy);
                    path.lineTo(cx - 5f * u, cy + 7f * u);
                    path.close();
                    canvas.drawPath(path, fill);
                    break;
                case CLOSE:
                    float r = 6f * u;
                    canvas.drawLine(cx - r, cy - r, cx + r, cy + r, stroke);
                    canvas.drawLine(cx + r, cy - r, cx - r, cy + r, stroke);
                    break;
            }
        }

        @Override
        public void setAlpha(int alpha) {
            stroke.setAlpha(alpha);
            fill.setAlpha(alpha);
        }

        @Override
        public void setColorFilter(ColorFilter colorFilter) {
            stroke.setColorFilter(colorFilter);
            fill.setColorFilter(colorFilter);
        }

        @Override
        @SuppressWarnings("deprecation")
        public int getOpacity() {
            return PixelFormat.TRANSLUCENT;
        }
    }
}
