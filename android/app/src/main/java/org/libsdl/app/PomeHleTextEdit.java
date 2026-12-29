/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
package org.libsdl.app;

import android.content.Context;
import android.graphics.Color;
import android.graphics.Rect;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.text.Editable;
import android.text.InputType;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.style.ForegroundColorSpan;
import android.text.style.UnderlineSpan;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import android.widget.RelativeLayout;
import android.widget.TextView;

/**
 * Drop-in replacement for SDL's {@link DummyEdit} that fixes Android soft
 * keyboard visibility, CJK IME composition, Backspace, editor actions, and
 * dismiss lifecycle without patching the vendored SDL submodule.
 *
 * <p>Unlike SDL's {@link SDLInputConnection} (which mirrors committed text in a
 * dummy {@code EditText} and flushes uncommitted composing text straight to
 * {@code SDL_TEXTINPUT}, then tries to undo it with synthetic Backspaces),
 * {@link PomeHleInputConnection} keeps uncommitted IME composition strictly
 * local and only forwards committed text, Backspace, and Return to SDL. That
 * prevents pinyin composition from overflowing guest max-length limits or
 * deleting already-committed characters when a candidate is selected.
 */
public final class PomeHleTextEdit extends DummyEdit {
    private static TextView sPreviewBar;
    private static String sGuestText = "";
    private static String sComposingText = "";
    private static boolean sPreviewVisible = false;

    public PomeHleTextEdit(Context context) {
        super(context);
    }

    /**
     * Pre-installs this view as {@link SDLActivity#mTextEdit} before
     * {@code ShowTextInputTask} lazily allocates a plain {@link DummyEdit}.
     */
    public static void install(Context context) {
        if (SDLActivity.mLayout == null || SDLActivity.mTextEdit != null) {
            return;
        }
        sGuestText = "";
        sComposingText = "";
        sPreviewVisible = false;

        PomeHleTextEdit edit = new PomeHleTextEdit(context);
        edit.setVisibility(View.GONE);
        RelativeLayout.LayoutParams params = new RelativeLayout.LayoutParams(1, 1);
        SDLActivity.mTextEdit = edit;
        SDLActivity.mLayout.addView(edit, params);

        float density = context.getResources().getDisplayMetrics().density;
        int padH = Math.round(18 * density);
        int padV = Math.round(10 * density);
        int marginTop = Math.round(22 * density);
        int marginLeft = Math.round(40 * density);
        int minWidth = Math.round(200 * density);

        GradientDrawable bg = new GradientDrawable();
        bg.setColor(0xE8161A20);
        bg.setCornerRadius(12 * density);
        bg.setStroke(Math.max(2, Math.round(1.5f * density)), 0x99FFFFFF);

        TextView preview = new TextView(context);
        preview.setBackground(bg);
        preview.setTextColor(Color.WHITE);
        preview.setTextSize(TypedValue.COMPLEX_UNIT_SP, 20);
        preview.setTypeface(Typeface.DEFAULT_BOLD);
        preview.setSingleLine(true);
        preview.setGravity(Gravity.CENTER_VERTICAL | Gravity.START);
        preview.setPadding(padH, padV, padH, padV);
        preview.setMinWidth(minWidth);
        preview.setFocusable(false);
        preview.setClickable(false);
        preview.setVisibility(View.GONE);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            preview.setElevation(12 * density);
        }

        RelativeLayout.LayoutParams previewParams = new RelativeLayout.LayoutParams(
            RelativeLayout.LayoutParams.WRAP_CONTENT,
            RelativeLayout.LayoutParams.WRAP_CONTENT
        );
        previewParams.addRule(RelativeLayout.ALIGN_PARENT_TOP);
        previewParams.addRule(RelativeLayout.ALIGN_PARENT_LEFT);
        previewParams.topMargin = marginTop;
        previewParams.leftMargin = marginLeft;
        SDLActivity.mLayout.addView(preview, previewParams);
        sPreviewBar = preview;
    }

    /**
     * Updates the live floating text preview bar from native code so the user
     * can see characters being typed, composed, or deleted even when the guest
     * text view is a UIKit view not composited over the GLES/Vulkan surface.
     */
    public static void setPreviewText(final String text, final boolean visible) {
        final View root = SDLActivity.mLayout;
        if (root == null) {
            return;
        }
        root.post(new Runnable() {
            @Override
            public void run() {
                sGuestText = text == null ? "" : text;
                sPreviewVisible = visible;
                if (!visible) {
                    sComposingText = "";
                }
                refreshPreviewBarOnUiThread();
            }
        });
    }

    private static void setComposingPreviewOnUiThread(final String composing) {
        sComposingText = composing == null ? "" : composing;
        refreshPreviewBarOnUiThread();
    }

    private static void refreshPreviewBarOnUiThread() {
        if (sPreviewBar == null) {
            return;
        }
        if (!sPreviewVisible) {
            sPreviewBar.setVisibility(View.GONE);
            return;
        }
        SpannableStringBuilder sb = new SpannableStringBuilder();
        if (!sGuestText.isEmpty()) {
            sb.append(sGuestText);
        }
        if (!sComposingText.isEmpty()) {
            int start = sb.length();
            sb.append(sComposingText);
            int end = sb.length();
            sb.setSpan(new UnderlineSpan(), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            sb.setSpan(new ForegroundColorSpan(0xFF9CD6FF), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        int cursorStart = sb.length();
        sb.append("|");
        sb.setSpan(
            new ForegroundColorSpan(0xAAFFFFFF),
            cursorStart,
            sb.length(),
            Spanned.SPAN_EXCLUSIVE_EXCLUSIVE
        );
        sPreviewBar.setTextColor(Color.WHITE);
        sPreviewBar.setText(sb);
        sPreviewBar.setVisibility(View.VISIBLE);
        sPreviewBar.bringToFront();
    }

    private static void sendKey(int keyCode) {
        SDLActivity.onNativeKeyDown(keyCode);
        SDLActivity.onNativeKeyUp(keyCode);
    }

    private static void sendReturn() {
        if (!SDLActivity.onNativeSoftReturnKey()) {
            sendKey(KeyEvent.KEYCODE_ENTER);
        }
    }

    private void scheduleShowIme() {
        postDelayed(new Runnable() {
            @Override
            public void run() {
                if (!isFocused() || getVisibility() != View.VISIBLE) {
                    return;
                }
                InputMethodManager imm = (InputMethodManager) getContext()
                    .getSystemService(Context.INPUT_METHOD_SERVICE);
                if (imm != null) {
                    imm.showSoftInput(PomeHleTextEdit.this, InputMethodManager.SHOW_IMPLICIT);
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    WindowInsetsController controller = getWindowInsetsController();
                    if (controller != null) {
                        controller.show(WindowInsets.Type.ime());
                    }
                }
            }
        }, 60);
    }

    @Override
    protected void onFocusChanged(boolean gainFocus, int direction, Rect previouslyFocusedRect) {
        super.onFocusChanged(gainFocus, direction, previouslyFocusedRect);
        if (gainFocus && getVisibility() == View.VISIBLE) {
            scheduleShowIme();
        }
    }

    @Override
    protected void onVisibilityChanged(View changedView, int visibility) {
        super.onVisibilityChanged(changedView, visibility);
        if (changedView != this) {
            return;
        }
        if (ic instanceof PomeHleInputConnection) {
            ((PomeHleInputConnection) ic).resetComposing();
        } else {
            setComposingPreviewOnUiThread("");
        }
        if (visibility == View.VISIBLE) {
            scheduleShowIme();
        } else if (sPreviewBar != null && !sPreviewVisible) {
            sPreviewBar.setVisibility(View.GONE);
        }
    }

    @Override
    public boolean onKeyPreIme(int keyCode, KeyEvent event) {
        if (event.getAction() == KeyEvent.ACTION_UP && keyCode == KeyEvent.KEYCODE_BACK) {
            if (getVisibility() == View.VISIBLE) {
                if (ic instanceof PomeHleInputConnection) {
                    ((PomeHleInputConnection) ic).resetComposing();
                } else {
                    setComposingPreviewOnUiThread("");
                }
                // Notify the guest text responder to end editing (resigning first
                // responder and dismissing any in-game keyboard overlay) in addition
                // to telling SDL that the IME lost focus.
                sendReturn();
                SDLActivity.onNativeKeyboardFocusLost();
                return false;
            }
        }
        return super.onKeyPreIme(keyCode, event);
    }

    @Override
    public boolean onKey(View v, int keyCode, KeyEvent event) {
        if (keyCode == KeyEvent.KEYCODE_DEL) {
            if (event.getAction() == KeyEvent.ACTION_DOWN) {
                SDLActivity.onNativeKeyDown(KeyEvent.KEYCODE_DEL);
            } else if (event.getAction() == KeyEvent.ACTION_UP) {
                SDLActivity.onNativeKeyUp(KeyEvent.KEYCODE_DEL);
            }
            return true;
        }
        return super.onKey(v, keyCode, event);
    }

    @Override
    public InputConnection onCreateInputConnection(EditorInfo outAttrs) {
        ic = new PomeHleInputConnection(this);
        outAttrs.inputType = InputType.TYPE_CLASS_TEXT
            | InputType.TYPE_TEXT_FLAG_MULTI_LINE;
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI
            | EditorInfo.IME_FLAG_NO_FULLSCREEN
            | EditorInfo.IME_ACTION_DONE;
        return ic;
    }

    /**
     * InputConnection whose {@link Editable} holds only uncommitted IME
     * composing text. Committed text, Backspace, and Return are dispatched
     * directly to SDL without round-tripping through a mirrored buffer.
     */
    private static final class PomeHleInputConnection extends BaseInputConnection {
        private final Editable mComposing = Editable.Factory.getInstance().newEditable("");

        PomeHleInputConnection(View targetView) {
            super(targetView, true);
        }

        @Override
        public Editable getEditable() {
            return mComposing;
        }

        void resetComposing() {
            super.finishComposingText();
            if (mComposing.length() > 0) {
                mComposing.clear();
            }
            setComposingPreviewOnUiThread("");
        }

        private void syncComposingPreview() {
            setComposingPreviewOnUiThread(mComposing.toString());
        }

        private static void commitToNative(CharSequence text) {
            if (text == null || text.length() == 0) {
                return;
            }
            String s = text.toString();
            int start = 0;
            for (int i = 0; i < s.length(); i++) {
                if (s.charAt(i) == '\n') {
                    if (i > start) {
                        SDLInputConnection.nativeCommitText(s.substring(start, i), 0);
                    }
                    sendReturn();
                    start = i + 1;
                }
            }
            if (start < s.length()) {
                SDLInputConnection.nativeCommitText(s.substring(start), 0);
            }
        }

        private int deleteComposingCodePoints(int count) {
            int deleted = 0;
            while (deleted < count && mComposing.length() > 0) {
                int end = mComposing.length();
                int prev = Character.offsetByCodePoints(mComposing, end, -1);
                mComposing.delete(prev, end);
                deleted++;
            }
            if (mComposing.length() == 0) {
                super.finishComposingText();
            }
            syncComposingPreview();
            return deleted;
        }

        @Override
        public boolean setComposingText(CharSequence text, int newCursorPosition) {
            boolean ok = super.setComposingText(text, newCursorPosition);
            syncComposingPreview();
            return ok;
        }

        @Override
        public boolean finishComposingText() {
            String pending = mComposing.toString();
            boolean ok = super.finishComposingText();
            if (mComposing.length() > 0) {
                mComposing.clear();
            }
            setComposingPreviewOnUiThread("");
            if (!pending.isEmpty()) {
                commitToNative(pending);
            }
            return ok;
        }

        @Override
        public boolean commitText(CharSequence text, int newCursorPosition) {
            super.finishComposingText();
            if (mComposing.length() > 0) {
                mComposing.clear();
            }
            setComposingPreviewOnUiThread("");
            commitToNative(text);
            return true;
        }

        @Override
        public boolean sendKeyEvent(KeyEvent event) {
            int code = event.getKeyCode();
            if (code == KeyEvent.KEYCODE_DEL) {
                if (event.getAction() == KeyEvent.ACTION_DOWN) {
                    if (deleteComposingCodePoints(1) == 0) {
                        sendKey(KeyEvent.KEYCODE_DEL);
                    }
                }
                return true;
            }
            if (code == KeyEvent.KEYCODE_ENTER) {
                if (event.getAction() == KeyEvent.ACTION_DOWN) {
                    finishComposingText();
                    sendReturn();
                }
                return true;
            }
            return super.sendKeyEvent(event);
        }

        @Override
        public boolean deleteSurroundingText(int beforeLength, int afterLength) {
            if (beforeLength <= 0 && afterLength <= 0) {
                return true;
            }
            int remaining = beforeLength;
            if (remaining > 0 && mComposing.length() > 0) {
                int end = mComposing.length();
                int start = Math.max(0, end - remaining);
                mComposing.delete(start, end);
                remaining -= (end - start);
                if (mComposing.length() == 0) {
                    super.finishComposingText();
                }
                syncComposingPreview();
            }
            if (remaining > 0 && afterLength == 0) {
                for (int i = 0; i < remaining; i++) {
                    sendKey(KeyEvent.KEYCODE_DEL);
                }
            }
            return true;
        }

        @Override
        public boolean deleteSurroundingTextInCodePoints(int beforeLength, int afterLength) {
            if (beforeLength <= 0 && afterLength <= 0) {
                return true;
            }
            int deleted = beforeLength > 0 ? deleteComposingCodePoints(beforeLength) : 0;
            if (beforeLength > deleted && afterLength == 0) {
                for (int i = deleted; i < beforeLength; i++) {
                    sendKey(KeyEvent.KEYCODE_DEL);
                }
            }
            return true;
        }

        @Override
        public boolean performEditorAction(int editorAction) {
            switch (editorAction) {
                case EditorInfo.IME_ACTION_DONE:
                case EditorInfo.IME_ACTION_GO:
                case EditorInfo.IME_ACTION_SEND:
                case EditorInfo.IME_ACTION_SEARCH:
                case EditorInfo.IME_ACTION_NEXT:
                    finishComposingText();
                    sendReturn();
                    return true;
                default:
                    return super.performEditorAction(editorAction);
            }
        }
    }
}
