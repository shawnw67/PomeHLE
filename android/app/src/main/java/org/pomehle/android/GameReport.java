/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
package org.pomehle.android;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.provider.MediaStore;
import android.view.Gravity;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import java.io.File;
import java.io.IOException;
import java.io.OutputStream;
import java.io.RandomAccessFile;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.function.Consumer;

final class GameReport {
    private static final String EMAIL = "shawnw.me@gmail.com";
    private static final int HEADER_LIMIT = 48 * 1024;
    private static final int LOG_LIMIT = 512 * 1024;

    private GameReport() {}

    private static byte[] read(RandomAccessFile file, long offset, int length) throws IOException {
        file.seek(offset);
        byte[] data = new byte[length];
        file.readFully(data);
        return data;
    }

    private static String logSnapshot(Context context, String bundleId) throws IOException {
        File base = context.getExternalFilesDir(null);
        if (base == null) {
            base = context.getFilesDir();
        }
        for (String filename : new String[]{"PomeHLE_log.txt", "PomeHLE_log_previous.txt"}) {
            File path = new File(base, filename);
            if (!path.isFile()) {
                continue;
            }
            try (RandomAccessFile file = new RandomAccessFile(path, "r")) {
                long length = file.length();
                if (length == 0) {
                    continue;
                }
                int headerLength = (int) Math.min(length, HEADER_LIMIT);
                byte[] headerBytes = read(file, 0, headerLength);
                String header = new String(headerBytes, StandardCharsets.UTF_8);
                if (bundleId != null && !bundleId.isEmpty()
                        && !header.contains("\n- Identifier: " + bundleId + "\n")) {
                    continue;
                }
                if (length <= headerLength) {
                    return header;
                }
                if (length <= LOG_LIMIT) {
                    byte[] rest = read(file, headerLength, (int) (length - headerLength));
                    byte[] full = new byte[(int) length];
                    System.arraycopy(headerBytes, 0, full, 0, headerLength);
                    System.arraycopy(rest, 0, full, headerLength, rest.length);
                    return new String(full, StandardCharsets.UTF_8);
                }
                int tailLength = LOG_LIMIT - headerLength;
                byte[] tailBytes = read(file, length - tailLength, tailLength);
                int tailStart = 0;
                while (tailStart < tailBytes.length && tailBytes[tailStart] != '\n') {
                    tailStart++;
                }
                if (tailStart < tailBytes.length) {
                    tailStart++;
                } else {
                    tailStart = 0;
                }
                return header + "\n\n[Middle of log omitted]\n\n"
                    + new String(tailBytes, tailStart, tailBytes.length - tailStart,
                        StandardCharsets.UTF_8);
            }
        }
        return null;
    }

    static void offer(Activity activity, String gameName, String bundleId, Bitmap screenshot) {
        offer(activity, gameName, bundleId, screenshot, GameDialog::show);
    }

    static void offer(Activity activity, String gameName, String bundleId, Bitmap screenshot,
                      Consumer<GameDialog> presenter) {
        Context appContext = activity.getApplicationContext();
        new Thread(() -> {
            String log;
            try {
                log = logSnapshot(appContext, bundleId);
            } catch (IOException e) {
                log = null;
            }
            String snapshot = log;
            activity.runOnUiThread(() -> {
                if (activity.isFinishing() || activity.isDestroyed()) {
                    return;
                }
                if (snapshot == null || snapshot.isEmpty()) {
                    Toast.makeText(appContext, R.string.pause_no_log, Toast.LENGTH_LONG).show();
                    return;
                }
                showOfferDialog(activity, gameName, snapshot, screenshot, presenter);
            });
        }, "PomeHLE log reader").start();
    }

    private static void showOfferDialog(Activity activity, String gameName, String log,
                                        Bitmap screenshot, Consumer<GameDialog> presenter) {
        GameDialog panel = new GameDialog(activity, R.string.pause_report);
        panel.message(activity.getString(R.string.pause_report_to, EMAIL));

        EditText description = new EditText(activity);
        description.setHint(R.string.pause_report_description);
        description.setHintTextColor(GameDialog.MUTED);
        description.setTextColor(GameDialog.TEXT);
        description.setTextSize(15);
        description.setMinLines(2);
        description.setMaxLines(5);
        description.setGravity(android.view.Gravity.START | android.view.Gravity.TOP);
        int padding = GameDialog.dp(activity, 12);
        description.setPadding(padding, padding, padding, padding);
        description.setBackground(GameDialog.shape(activity, GameDialog.FIELD_BG, 14, GameDialog.BORDER));
        panel.content(description);

        final GameDialog.IosSwitch attachSwitch = new GameDialog.IosSwitch(activity, false);
        if (screenshot != null) {
            LinearLayout attachRow = new LinearLayout(activity);
            attachRow.setOrientation(LinearLayout.HORIZONTAL);
            attachRow.setGravity(Gravity.CENTER_VERTICAL);
            attachRow.setMinimumHeight(GameDialog.dp(activity, 50));
            attachRow.setPadding(GameDialog.dp(activity, 14), GameDialog.dp(activity, 8),
                GameDialog.dp(activity, 14), GameDialog.dp(activity, 8));
            attachRow.setBackground(GameDialog.shape(activity, GameDialog.CARD, 14, 0x18FFFFFF));
            attachRow.setFocusable(true);
            attachRow.setOnClickListener(v -> attachSwitch.toggle());
            TextView attachLabel = GameDialog.text(
                activity, activity.getText(R.string.pause_attach_screenshot), 14.5f, GameDialog.TEXT);
            attachRow.addView(attachLabel, new LinearLayout.LayoutParams(0, -2, 1));
            attachRow.addView(attachSwitch, new LinearLayout.LayoutParams(-2, -2));
            panel.content(attachRow);
        }

        TextView preview = GameDialog.button(
            activity, activity.getText(R.string.pause_preview_log), false);
        GameDialog.addPressFeedback(preview);
        preview.setOnClickListener(v -> {
            GameDialog logPanel = new GameDialog(activity, R.string.pause_preview_log);
            logPanel.codeBlock(log);
            logPanel.action(android.R.string.ok, true, null);
            logPanel.show();
        });
        panel.content(preview);
        panel.action(android.R.string.cancel, false, null);
        panel.action(R.string.pause_open_email, true, () ->
            share(activity, gameName, description.getText().toString(), log,
                attachSwitch.isChecked() ? screenshot : null));
        presenter.accept(panel);
    }

    private static void share(Activity activity, String name, String description,
                              String log, Bitmap screenshot) {
        Context appContext = activity.getApplicationContext();
        new Thread(() -> {
            try {
                File directory = GameReportProvider.directory(appContext);
                if (!directory.isDirectory() && !directory.mkdirs() && !directory.isDirectory()) {
                    throw new IOException("Cannot create report directory");
                }
                File[] files = directory.listFiles();
                if (files != null) {
                    long cutoff = System.currentTimeMillis() - 24L * 60 * 60 * 1000;
                    for (File file : files) {
                        if (file.lastModified() < cutoff) {
                            file.delete();
                        }
                    }
                }
                ArrayList<Uri> attachments = new ArrayList<>();
                File text = File.createTempFile("PomeHLE-log-", ".txt", directory);
                Files.write(text.toPath(), log.getBytes(StandardCharsets.UTF_8));
                attachments.add(GameReportProvider.uri(appContext, text));
                if (screenshot != null) {
                    File picture = File.createTempFile("PomeHLE-screen-", ".png", directory);
                    try (OutputStream out = Files.newOutputStream(picture.toPath())) {
                        if (!screenshot.compress(Bitmap.CompressFormat.PNG, 100, out)) {
                            throw new IOException("Cannot encode screenshot");
                        }
                    }
                    attachments.add(GameReportProvider.uri(appContext, picture));
                }
                activity.runOnUiThread(() -> launchShare(activity, name, description, attachments));
            } catch (IOException e) {
                activity.runOnUiThread(() -> Toast.makeText(appContext, R.string.pause_report_failed,
                    Toast.LENGTH_LONG).show());
            }
        }, "PomeHLE problem report").start();
    }

    private static void launchShare(Activity activity, String name, String description,
                                    ArrayList<Uri> attachments) {
        if (activity.isFinishing() || activity.isDestroyed()) {
            return;
        }
        String shownName = name == null || name.isEmpty() ? BuildConfig.APP_NAME : name;
        String trimmed = description == null ? "" : description.trim();
        String details = shownName + "\n"
            + "PomeHLE " + BuildConfig.VERSION_NAME + "\n"
            + Build.MANUFACTURER + " " + Build.MODEL + " · Android " + Build.VERSION.RELEASE;
        Intent intent = new Intent(attachments.size() == 1
            ? Intent.ACTION_SEND : Intent.ACTION_SEND_MULTIPLE);
        intent.setType("message/rfc822");
        intent.putExtra(Intent.EXTRA_EMAIL, new String[]{EMAIL});
        intent.putExtra(Intent.EXTRA_SUBJECT, "PomeHLE · " + shownName);
        intent.putExtra(Intent.EXTRA_TEXT, trimmed.isEmpty() ? details : trimmed + "\n\n" + details);
        ClipData clip = ClipData.newRawUri("PomeHLE report", attachments.get(0));
        if (attachments.size() == 1) {
            intent.putExtra(Intent.EXTRA_STREAM, attachments.get(0));
        } else {
            intent.putParcelableArrayListExtra(Intent.EXTRA_STREAM, attachments);
            clip.addItem(new ClipData.Item(attachments.get(1)));
        }
        intent.setClipData(clip);
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        try {
            // Only prefill the draft, Android's mail app owns the send action.
            activity.startActivity(intent);
        } catch (ActivityNotFoundException e) {
            GameDialog panel = new GameDialog(activity, R.string.pause_report);
            panel.message(activity.getString(R.string.pause_report_no_mail, EMAIL));
            panel.action(android.R.string.cancel, false, null);
            panel.action(R.string.pause_copy_email, true, () -> {
                ClipboardManager clipboard = activity.getSystemService(ClipboardManager.class);
                if (clipboard != null) {
                    clipboard.setPrimaryClip(ClipData.newPlainText("PomeHLE", EMAIL));
                }
                intent.setType(attachments.size() == 1 ? "text/plain" : "*/*");
                try {
                    activity.startActivity(Intent.createChooser(intent, null));
                } catch (ActivityNotFoundException ignored) {
                    Toast.makeText(activity.getApplicationContext(), R.string.pause_report_failed,
                        Toast.LENGTH_LONG).show();
                }
            });
            panel.show();
        }
    }

    static void saveImage(Activity activity, Bitmap screenshot) {
        Context appContext = activity.getApplicationContext();
        new Thread(() -> {
            Uri uri = null;
            boolean saved = false;
            try {
                ContentValues values = new ContentValues();
                values.put(MediaStore.Images.Media.DISPLAY_NAME,
                    "PomeHLE-" + System.currentTimeMillis() + ".png");
                values.put(MediaStore.Images.Media.MIME_TYPE, "image/png");
                values.put(MediaStore.Images.Media.RELATIVE_PATH, Environment.DIRECTORY_PICTURES + "/PomeHLE");
                values.put(MediaStore.Images.Media.IS_PENDING, 1);
                uri = appContext.getContentResolver().insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values);
                if (uri == null) {
                    throw new IOException("Cannot create screenshot");
                }
                try (OutputStream out = appContext.getContentResolver().openOutputStream(uri)) {
                    if (out == null || !screenshot.compress(Bitmap.CompressFormat.PNG, 100, out)) {
                        throw new IOException("Cannot write screenshot");
                    }
                }
                values.clear();
                values.put(MediaStore.Images.Media.IS_PENDING, 0);
                saved = appContext.getContentResolver().update(uri, values, null, null) > 0;
            } catch (IOException | SecurityException e) {
                // Leave the media collection intact if encoding or storage fails.
            } finally {
                if (!saved && uri != null) {
                    appContext.getContentResolver().delete(uri, null, null);
                }
            }
            int message = saved ? R.string.pause_screenshot_saved : R.string.pause_capture_failed;
            activity.runOnUiThread(() -> Toast.makeText(appContext, message, Toast.LENGTH_SHORT).show());
        }, "PomeHLE screenshot").start();
    }
}
