package com.oink.android;

import android.Manifest;
import android.app.Activity;
import android.app.AlertDialog;
import android.app.WallpaperManager;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.drawable.Drawable;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.text.Editable;
import android.text.TextWatcher;
import android.util.DisplayMetrics;
import android.util.Log;
import android.view.View;
import android.view.inputmethod.InputMethodManager;
import android.widget.Button;
import android.widget.EditText;
import android.widget.TextView;
import android.widget.Toast;

import java.io.BufferedReader;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.NetworkInterface;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.security.SecureRandom;
import java.util.Collections;
import java.util.Enumeration;
import java.util.List;
import java.util.Locale;

public class MainActivity extends Activity {
    private static final String PORT = "47820";
    private static final String CONTROL_PORT = "47830";
    private static final String NODE_ASSET = "oink-android-node";
    private static final int STORAGE_REQUEST = 91;
    private static final int BADGE_OFF = 0;
    private static final int BADGE_OK = 1;
    private static final int BADGE_WARN = 2;

    private TextView ipView;
    private TextView rootBadge;
    private TextView nodeBadge;
    private TextView accBadge;
    private TextView imeBadge;
    private EditText tokenInput;
    private Button startButton;
    private Button stopButton;
    private Button openAccessibilityButton;
    private Button openImeButton;
    private Button pickImeButton;
    private Button startNodeButton;
    private Button stopNodeButton;
    private Button pairingButton;
    private Button helpButton;
    private Button overlayButton;

    private SharedPreferences prefs;
    private String lastIp = "未知 IP";
    private String lastProcOut = "";
    private boolean nodeRunning = false;
    private volatile boolean refreshing = false;
    private volatile boolean refreshQueued = false;
    private boolean rootBusy = false;
    private boolean nodeBusy = false;
    private boolean trailStartRequested = false;
    private boolean storageAsked = false;

    private final Handler uiHandler = new Handler(Looper.getMainLooper());
    private final Runnable periodicRefresh = new Runnable() {
        @Override
        public void run() {
            refresh();
            uiHandler.postDelayed(this, 2500);
        }
    };

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        setContentView(R.layout.activity_main);

        ipView = findViewById(R.id.ipText);
        rootBadge = findViewById(R.id.rootBadge);
        nodeBadge = findViewById(R.id.nodeBadge);
        accBadge = findViewById(R.id.accBadge);
        imeBadge = findViewById(R.id.imeBadge);
        tokenInput = findViewById(R.id.tokenInput);
        startButton = findViewById(R.id.startButton);
        stopButton = findViewById(R.id.stopButton);
        openAccessibilityButton = findViewById(R.id.openAccessibilityButton);
        openImeButton = findViewById(R.id.openImeButton);
        pickImeButton = findViewById(R.id.pickImeButton);
        startNodeButton = findViewById(R.id.startNodeButton);
        stopNodeButton = findViewById(R.id.stopNodeButton);
        pairingButton = findViewById(R.id.pairingButton);
        helpButton = findViewById(R.id.helpButton);
        overlayButton = findViewById(R.id.overlayButton);

        prefs = getSharedPreferences("oink", MODE_PRIVATE);
        String token = prefs.getString("token", null);
        if (token == null || token.isEmpty()) {
            token = String.format(Locale.US, "%06d", new SecureRandom().nextInt(1000000));
            prefs.edit().putString("token", token).apply();
        }
        tokenInput.setText(token);

        tokenInput.addTextChangedListener(new TextWatcher() {
            @Override
            public void beforeTextChanged(CharSequence s, int start, int count, int after) {
            }

            @Override
            public void onTextChanged(CharSequence s, int start, int before, int count) {
            }

            @Override
            public void afterTextChanged(Editable s) {
                String t = sanitize(s.toString());
                prefs.edit().putString("token", t).apply();
            }
        });

        startButton.setOnClickListener(v -> startSharing());
        stopButton.setOnClickListener(v -> stopSharing());
        openAccessibilityButton.setOnClickListener(v ->
                startActivity(new Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)));
        openImeButton.setOnClickListener(v ->
                startActivity(new Intent(Settings.ACTION_INPUT_METHOD_SETTINGS)));
        pickImeButton.setOnClickListener(v -> {
            InputMethodManager imm = (InputMethodManager) getSystemService(INPUT_METHOD_SERVICE);
            if (imm != null) {
                imm.showInputMethodPicker();
            }
        });
        startNodeButton.setOnClickListener(v -> startNode());
        stopNodeButton.setOnClickListener(v -> stopNode());
        pairingButton.setOnClickListener(v -> startActivity(new Intent(this, OinkPairingActivity.class)));
        helpButton.setOnClickListener(v -> showHelp());
        overlayButton.setOnClickListener(v -> {
            if (!Settings.canDrawOverlays(this)) {
                startActivity(new Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                        Uri.parse("package:" + getPackageName())));
            } else if (nodeRunning) {
                startTrailService();
            } else {
                Toast.makeText(this, "请先启动 Oink 原生连接节点", Toast.LENGTH_SHORT).show();
            }
        });

        refresh();
    }

    @Override
    protected void onResume() {
        super.onResume();
        uiHandler.removeCallbacks(periodicRefresh);
        if (checkSelfPermission(Manifest.permission.READ_EXTERNAL_STORAGE)
                == PackageManager.PERMISSION_GRANTED) {
            exportWallpaper();
        } else if (!storageAsked) {
            storageAsked = true;
            requestPermissions(new String[]{Manifest.permission.READ_EXTERNAL_STORAGE}, STORAGE_REQUEST);
        }
        refresh();
        uiHandler.postDelayed(periodicRefresh, 2500);
    }

    @Override
    protected void onPause() {
        super.onPause();
        uiHandler.removeCallbacks(periodicRefresh);
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == STORAGE_REQUEST && grantResults.length > 0
                && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
            exportWallpaper();
        }
    }

    private void refresh() {
        if (refreshing) {
            refreshQueued = true;
            return;
        }
        refreshing = true;
        new Thread(() -> {
            try {
                lastIp = findIp();
                lastProcOut = suOutput("pgrep -x oink-injector");
                nodeRunning = isNodeControlOpen();
            } finally {
                refreshing = false;
            }
            runOnUiThread(() -> {
                render();
                if (refreshQueued) {
                    refreshQueued = false;
                    refresh();
                }
            });
        }).start();
    }

    private void render() {
        boolean suAvailable = lastProcOut != null;
        boolean rootRunning = suAvailable && !lastProcOut.trim().isEmpty();
        boolean accessibilityEnabled = isAccessibilityEnabled();
        boolean imeEnabled = isImeEnabled();
        boolean imeSelected = isImeSelected();
        setBadge(rootBadge,
                !suAvailable ? "无法检测" : (rootRunning ? "运行中" : "未启动"),
                !suAvailable ? BADGE_WARN
                        : (rootRunning && accessibilityEnabled ? BADGE_WARN
                        : (rootRunning ? BADGE_OK : BADGE_OFF)));
        setBadge(nodeBadge, nodeRunning ? "运行中" : "未启动",
                nodeRunning ? BADGE_OK : BADGE_OFF);
        setBadge(accBadge, accessibilityEnabled ? "已启用" : "未启用",
                accessibilityEnabled ? BADGE_OK : BADGE_OFF);
        String imeText = imeSelected ? "已选择" : (imeEnabled ? "已启用" : "未启用");
        setBadge(imeBadge, imeText,
                imeSelected ? BADGE_OK : (imeEnabled ? BADGE_WARN : BADGE_OFF));
        ipView.setText(lastIp + " · 端口 " + PORT);
        startButton.setEnabled(!rootBusy && !rootRunning && !accessibilityEnabled);
        stopButton.setEnabled(!rootBusy && rootRunning);
        startNodeButton.setEnabled(!nodeBusy && !nodeRunning);
        stopNodeButton.setEnabled(!nodeBusy && nodeRunning);
        startButton.setVisibility(rootRunning ? View.GONE : View.VISIBLE);
        stopButton.setVisibility(rootRunning ? View.VISIBLE : View.GONE);
        startNodeButton.setVisibility(nodeRunning ? View.GONE : View.VISIBLE);
        stopNodeButton.setVisibility(nodeRunning ? View.VISIBLE : View.GONE);
        pickImeButton.setVisibility(imeEnabled && !imeSelected ? View.VISIBLE : View.GONE);
        boolean overlayGranted = Settings.canDrawOverlays(this);
        overlayButton.setText(!overlayGranted ? "开启悬浮光标轨迹"
                : (nodeRunning ? "悬浮光标轨迹已开启" : "悬浮光标轨迹已授权"));
        if (nodeRunning) {
            startTrailService();
        } else {
            trailStartRequested = false;
        }
    }

    private void startTrailService() {
        if (!nodeRunning || !Settings.canDrawOverlays(this) || trailStartRequested) {
            return;
        }
        trailStartRequested = true;
        Intent intent = new Intent(this, OinkTrailOverlayService.class);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            startForegroundService(intent);
        } else {
            startService(intent);
        }
    }

    /**
     * Export a thumbnail of the current system wallpaper into the node data
     * directory. The native node watches that file and publishes it on its
     * wallpaper stream.
     */
    private void exportWallpaper() {
        new Thread(() -> {
            Bitmap source = null;
            Bitmap thumbnail = null;
            try {
                WallpaperManager manager = WallpaperManager.getInstance(this);
                Drawable drawable = manager.getDrawable();
                if (drawable == null) {
                    Log.w("OinkWallpaper", "wallpaper drawable is null");
                    return;
                }
                DisplayMetrics metrics = new DisplayMetrics();
                getWindowManager().getDefaultDisplay().getRealMetrics(metrics);
                int width = drawable.getIntrinsicWidth() > 0
                        ? drawable.getIntrinsicWidth() : metrics.widthPixels;
                int height = drawable.getIntrinsicHeight() > 0
                        ? drawable.getIntrinsicHeight() : metrics.heightPixels;
                if (width <= 0 || height <= 0) {
                    return;
                }
                source = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888);
                Canvas canvas = new Canvas(source);
                drawable.setBounds(0, 0, width, height);
                drawable.draw(canvas);
                float scale = Math.min(1f, 480f / Math.max(width, height));
                int thumbWidth = Math.max(1, Math.round(width * scale));
                int thumbHeight = Math.max(1, Math.round(height * scale));
                thumbnail = Bitmap.createScaledBitmap(source, thumbWidth, thumbHeight, true);
                ByteArrayOutputStream bytes = new ByteArrayOutputStream();
                int quality = 88;
                thumbnail.compress(Bitmap.CompressFormat.JPEG, quality, bytes);
                while (bytes.size() > 40 * 1024 && quality > 40) {
                    bytes.reset();
                    quality -= 16;
                    thumbnail.compress(Bitmap.CompressFormat.JPEG, quality, bytes);
                }
                File dir = new File(getFilesDir(), "oink-node");
                if (!dir.exists() && !dir.mkdirs()) {
                    return;
                }
                File image = new File(dir, "wallpaper.jpg");
                File imageTemp = new File(dir, "wallpaper.jpg.tmp");
                try (FileOutputStream out = new FileOutputStream(imageTemp)) {
                    out.write(bytes.toByteArray());
                    out.flush();
                }
                if (!imageTemp.renameTo(image)) {
                    image.delete();
                    imageTemp.renameTo(image);
                }
                File meta = new File(dir, "wallpaper.json");
                File metaTemp = new File(dir, "wallpaper.json.tmp");
                try (FileOutputStream out = new FileOutputStream(metaTemp)) {
                    out.write(("{\"width\":" + thumbWidth + ",\"height\":" + thumbHeight + "}")
                            .getBytes(java.nio.charset.StandardCharsets.UTF_8));
                    out.flush();
                }
                if (!metaTemp.renameTo(meta)) {
                    meta.delete();
                    metaTemp.renameTo(meta);
                }
                Log.i("OinkWallpaper", "exported " + width + "x" + height
                        + " -> " + thumbWidth + "x" + thumbHeight
                        + ", " + bytes.size() + " bytes");
            } catch (Exception e) {
                Log.w("OinkWallpaper", "export failed", e);
            } finally {
                if (source != null && source != thumbnail) {
                    source.recycle();
                }
                if (thumbnail != null) {
                    thumbnail.recycle();
                }
            }
        }, "oink-wallpaper").start();
    }

    private void setBadge(TextView badge, String text, int state) {
        badge.setText(text);
        int bg;
        int fg;
        if (state == BADGE_OK) {
            bg = R.drawable.bg_badge_ok;
            fg = getColor(R.color.oink_success);
        } else if (state == BADGE_WARN) {
            bg = R.drawable.bg_badge_warn;
            fg = getColor(R.color.oink_warn);
        } else {
            bg = R.drawable.bg_badge_off;
            fg = getColor(R.color.oink_muted);
        }
        badge.setBackgroundResource(bg);
        badge.setTextColor(fg);
    }

    private void showHelp() {
        String token = sanitize(tokenInput.getText().toString());
        String message = "Mac 端打开 Oink → 附近设备 → 选择本机配对。\n"
                + "先在本页启动“Oink 原生连接”节点。\n\n"
                + "旧版 Host：\n"
                + "oink-kbshare-host --addr " + lastIp + ":" + PORT + " --token " + token + "\n"
                + "oink-kbshare-host --adb --token " + token + "\n\n"
                + "免 root：启用无障碍服务与 Oink 输入法，使用悬浮光标点击、手势与文字输入。";
        new AlertDialog.Builder(this)
                .setTitle("使用说明")
                .setMessage(message)
                .setPositiveButton("关闭", null)
                .show();
    }

    private boolean isNodeControlOpen() {
        try (Socket socket = new Socket()) {
            socket.connect(new InetSocketAddress("127.0.0.1", Integer.parseInt(CONTROL_PORT)), 300);
            return true;
        } catch (Exception ignored) {
            return false;
        }
    }

    private int findNodePid() {
        File proc = new File("/proc");
        File[] entries = proc.listFiles();
        if (entries == null) {
            return -1;
        }
        for (File entry : entries) {
            if (!entry.isDirectory() || !entry.getName().matches("\\d+")) {
                continue;
            }
            File cmdline = new File(entry, "cmdline");
            try {
                byte[] data = java.nio.file.Files.readAllBytes(cmdline.toPath());
                String command = new String(data, java.nio.charset.StandardCharsets.UTF_8);
                if (command.contains("oink-android-node") && !command.contains("oink-android-node.log")) {
                    int pid = Integer.parseInt(entry.getName());
                    if (pid != android.os.Process.myPid()) {
                        return pid;
                    }
                }
            } catch (Exception ignored) {
            }
        }
        return -1;
    }

    private void startNode() {
        String token = sanitize(tokenInput.getText().toString());
        if (token.length() < 4) {
            Toast.makeText(this, "令牌至少 4 位字母或数字", Toast.LENGTH_SHORT).show();
            return;
        }
        prefs.edit().putString("token", token).apply();
        ClipboardBridge.start(getApplicationContext(), token);
        nodeBusy = true;
        startNodeButton.setEnabled(false);
        stopNodeButton.setEnabled(false);
        new Thread(() -> {
            try {
                int oldPid = findNodePid();
                if (oldPid > 0) {
                    Runtime.getRuntime().exec(new String[]{"sh", "-c", "kill " + oldPid}).waitFor();
                    Thread.sleep(300);
                }
                File binary = new File(getFilesDir(), NODE_ASSET);
                extractAsset(NODE_ASSET, binary);
                File dataDir = new File(getFilesDir(), "oink-node");
                File log = new File(getFilesDir(), "oink-node.log");
                DisplayMetrics metrics = new DisplayMetrics();
                getWindowManager().getDefaultDisplay().getRealMetrics(metrics);
                ProcessBuilder builder = new ProcessBuilder(
                        binary.getAbsolutePath(),
                        "--data-dir", dataDir.getAbsolutePath(),
                        "--name", Build.MODEL + " Android",
                        "--inject-addr", "127.0.0.1:" + PORT,
                        "--inject-token", token,
                        "--control-addr", "127.0.0.1:" + CONTROL_PORT,
                        "--control-token", token,
                        "--width", String.valueOf(metrics.widthPixels),
                        "--height", String.valueOf(metrics.heightPixels),
                        "--xdpi", String.valueOf(metrics.xdpi),
                        "--ydpi", String.valueOf(metrics.ydpi));
                builder.directory(getFilesDir());
                // oink-foundation resolves storage paths from HOME; Android app
                // processes do not get a HOME from init, so provide the app
                // files directory explicitly.
                builder.environment().put("HOME", getFilesDir().getAbsolutePath());
                builder.environment().put("XDG_DATA_HOME", dataDir.getAbsolutePath());
                builder.environment().put("XDG_CACHE_HOME", new File(getCacheDir(), "oink-node").getAbsolutePath());
                builder.environment().put("XDG_STATE_HOME", new File(getFilesDir(), "oink-node-state").getAbsolutePath());
                builder.redirectErrorStream(true);
                builder.redirectOutput(ProcessBuilder.Redirect.appendTo(log));
                builder.start();
                Thread.sleep(1800);
                nodeRunning = isNodeControlOpen();
                int pid = findNodePid();
                String message;
                if (nodeRunning) {
                    message = "Oink 原生节点已启动" + (pid > 0 ? "（PID " + pid + "）" : "");
                } else {
                    message = "启动失败，日志：" + tail(log, 600);
                }
                final String msg = message;
                runOnUiThread(() -> {
                    Toast.makeText(this, msg, Toast.LENGTH_LONG).show();
                    nodeBusy = false;
                    startNodeButton.setEnabled(!nodeRunning);
                    stopNodeButton.setEnabled(nodeRunning);
                    refresh();
                });
            } catch (Exception e) {
                runOnUiThread(() -> {
                    Toast.makeText(this, "启动失败：" + e.getMessage(), Toast.LENGTH_LONG).show();
                    nodeBusy = false;
                    startNodeButton.setEnabled(!nodeRunning);
                    stopNodeButton.setEnabled(nodeRunning);
                    refresh();
                });
            }
        }).start();
    }

    private void stopNode() {
        nodeBusy = true;
        startNodeButton.setEnabled(false);
        stopNodeButton.setEnabled(false);
        new Thread(() -> {
            int pid = findNodePid();
            if (pid > 0) {
                try {
                    Runtime.getRuntime().exec(new String[]{"sh", "-c", "kill " + pid}).waitFor();
                } catch (Exception ignored) {
                }
            }
            try {
                Thread.sleep(500);
            } catch (InterruptedException ignored) {
            }
            nodeRunning = isNodeControlOpen();
            final String msg = pid > 0 ? (nodeRunning ? "仍在运行，请稍后重试" : "已停止") : "未运行";
            runOnUiThread(() -> {
                Toast.makeText(this, msg, Toast.LENGTH_SHORT).show();
                nodeBusy = false;
                startNodeButton.setEnabled(!nodeRunning);
                stopNodeButton.setEnabled(nodeRunning);
                if (!nodeRunning) {
                    trailStartRequested = false;
                    stopService(new Intent(this, OinkTrailOverlayService.class));
                }
                refresh();
            });
        }).start();
    }

    private static String tail(File file, int maxChars) {
        try {
            byte[] data = java.nio.file.Files.readAllBytes(file.toPath());
            String text = new String(data, java.nio.charset.StandardCharsets.UTF_8);
            return text.length() <= maxChars ? text : text.substring(text.length() - maxChars);
        } catch (Exception e) {
            return "(无日志)";
        }
    }

    private boolean isAccessibilityEnabled() {
        String enabled = Settings.Secure.getString(
                getContentResolver(), "enabled_accessibility_services");
        return containsComponent(enabled, OinkAccessibilityService.class);
    }

    private boolean isImeEnabled() {
        String enabled = Settings.Secure.getString(
                getContentResolver(), "enabled_input_methods");
        return containsComponent(enabled, OinkInputMethodService.class);
    }

    private boolean isImeSelected() {
        String current = Settings.Secure.getString(
                getContentResolver(), "default_input_method");
        return containsComponent(current, OinkInputMethodService.class);
    }

    private boolean containsComponent(String settingValue, Class<?> serviceClass) {
        if (settingValue == null) {
            return false;
        }
        String full = getPackageName() + "/" + serviceClass.getName();
        String shortForm = getPackageName() + "/." + serviceClass.getSimpleName();
        for (String item : settingValue.split(":")) {
            if (item.equals(full) || item.equals(shortForm)) {
                return true;
            }
        }
        return false;
    }

    private void startSharing() {
        if (isAccessibilityEnabled()) {
            Toast.makeText(this,
                    "请先在系统无障碍设置中关闭 Oink 无障碍键鼠，再启动 root 模式（两种模式共用 47820 端口）",
                    Toast.LENGTH_LONG).show();
            return;
        }
        String token = sanitize(tokenInput.getText().toString());
        if (token.length() < 4) {
            Toast.makeText(this, "令牌至少 4 位字母或数字", Toast.LENGTH_SHORT).show();
            return;
        }
        tokenInput.setText(token);
        prefs.edit().putString("token", token).apply();
        File outFile = new File(getFilesDir(), "oink-injector");
        setRootBusy(true);

        new Thread(() -> {
            try {
                extractInjector(outFile);
                String cmd = "pkill -x oink-injector; sleep 0.2;"
                        + " cp '" + outFile.getAbsolutePath() + "' /data/local/tmp/oink-injector"
                        + " && chmod 755 /data/local/tmp/oink-injector"
                        + " && (nohup /data/local/tmp/oink-injector --bind 0.0.0.0 --port " + PORT
                        + " --token " + token + " > /data/local/tmp/oink-injector.log 2>&1 &)"
                        + " ; sleep 0.6"
                        + " ; (pgrep -x oink-injector || cat /data/local/tmp/oink-injector.log)";
                String out = suOutput(cmd);
                String message;
                if (out == null) {
                    message = "su 不可用：请确认设备已 root 并授予本应用 root 权限";
                } else if (out.trim().matches("\\d+")) {
                    DisplayMetrics metrics = new DisplayMetrics();
                    getWindowManager().getDefaultDisplay().getRealMetrics(metrics);
                    String apk = getPackageCodePath();
                    String mouseCmd = "old=$(cat /data/local/tmp/oink-mouse.pid 2>/dev/null);"
                            + " [ -n \"$old\" ] && kill \"$old\" 2>/dev/null;"
                            + " CLASSPATH='" + apk + "'"
                            + " nohup app_process /system/bin com.oink.android.MouseInjector "
                            + token + " 47821 " + metrics.widthPixels + " " + metrics.heightPixels
                            + " > /data/local/tmp/oink-mouse.log 2>&1 &"
                            + " echo $! > /data/local/tmp/oink-mouse.pid; sleep 0.5;"
                            + " cat /data/local/tmp/oink-mouse.pid";
                    String mouseOut = suOutput(mouseCmd);
                    String mousePid = mouseOut == null ? "" : mouseOut.trim();
                    message = "已启动注入进程（PID " + out.trim() + "）";
                    if (mousePid.matches("\\d+")) {
                        message += "，鼠标注入 PID " + mousePid;
                    } else {
                        message += "；鼠标注入器启动异常";
                    }
                } else {
                    message = "启动失败：" + out.trim();
                }
                final String msg = message;
                runOnUiThread(() -> {
                    Toast.makeText(this, msg, Toast.LENGTH_LONG).show();
                    setRootBusy(false);
                    refresh();
                });
            } catch (Exception e) {
                runOnUiThread(() -> {
                    Toast.makeText(this, "启动失败：" + e.getMessage(), Toast.LENGTH_LONG).show();
                    setRootBusy(false);
                    refresh();
                });
            }
        }).start();
    }

    private void stopSharing() {
        setRootBusy(true);
        new Thread(() -> {
            String out = suOutput(
                    "old=$(cat /data/local/tmp/oink-mouse.pid 2>/dev/null);"
                            + " [ -n \"$old\" ] && kill \"$old\" 2>/dev/null;"
                            + " pkill -x oink-injector; sleep 0.3;"
                            + " (pgrep -x oink-injector >/dev/null 2>&1 && echo still-running) || echo stopped");
            final String msg = out == null
                    ? "su 不可用"
                    : (out.contains("stopped") ? "已停止" : "停止失败：" + out.trim());
            runOnUiThread(() -> {
                Toast.makeText(this, msg, Toast.LENGTH_SHORT).show();
                setRootBusy(false);
                refresh();
            });
        }).start();
    }

    private void setRootBusy(boolean busy) {
        rootBusy = busy;
        if (busy) {
            startButton.setEnabled(false);
            stopButton.setEnabled(false);
        }
    }

    private void extractInjector(File outFile) throws Exception {
        extractAsset("oink-injector", outFile);
    }

    private void extractAsset(String name, File outFile) throws Exception {
        try (InputStream in = getAssets().open(name);
             OutputStream out = new FileOutputStream(outFile)) {
            byte[] buf = new byte[8192];
            int n;
            while ((n = in.read(buf)) > 0) {
                out.write(buf, 0, n);
            }
        }
        if (!outFile.setExecutable(true, false)) {
            // root 下执行时不依赖文件自身权限，失败也不阻塞
        }
    }

    /** 执行 root 命令并返回输出；su 不可用时返回 null。 */
    private String suOutput(String cmd) {
        try {
            Process p = new ProcessBuilder("su", "-c", cmd)
                    .redirectErrorStream(true)
                    .start();
            StringBuilder sb = new StringBuilder();
            try (BufferedReader reader = new BufferedReader(
                    new InputStreamReader(p.getInputStream()))) {
                String line;
                while ((line = reader.readLine()) != null) {
                    sb.append(line).append('\n');
                }
            }
            p.waitFor();
            return sb.toString();
        } catch (Exception e) {
            return null;
        }
    }

    private String findIp() {
        try {
            List<NetworkInterface> interfaces = Collections.list(NetworkInterface.getNetworkInterfaces());
            String fallback = null;
            for (NetworkInterface iface : interfaces) {
                if (!iface.isUp() || iface.isLoopback()) {
                    continue;
                }
                Enumeration<InetAddress> addresses = iface.getInetAddresses();
                while (addresses.hasMoreElements()) {
                    InetAddress addr = addresses.nextElement();
                    if (!(addr instanceof Inet4Address) || addr.isLoopbackAddress()) {
                        continue;
                    }
                    String name = iface.getName();
                    if (name.startsWith("wlan") || name.startsWith("eth") || name.startsWith("en")) {
                        return addr.getHostAddress();
                    }
                    if (fallback == null) {
                        fallback = addr.getHostAddress();
                    }
                }
            }
            if (fallback != null) {
                return fallback;
            }
        } catch (Exception ignored) {
        }
        return "未知 IP";
    }

    static String sanitize(String s) {
        return s == null ? "" : s.replaceAll("[^A-Za-z0-9]", "");
    }
}
