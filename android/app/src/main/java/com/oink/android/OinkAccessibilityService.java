package com.oink.android;

import android.accessibilityservice.AccessibilityService;
import android.accessibilityservice.GestureDescription;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.PixelFormat;
import android.graphics.PointF;
import android.graphics.Path;
import android.media.AudioManager;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.Settings;
import android.util.DisplayMetrics;
import android.util.Log;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.WindowManager;
import android.view.accessibility.AccessibilityEvent;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.atomic.AtomicReference;

/**
 * 免 root 模式：用无障碍服务接收宿主的 NDJSON 指令，
 * 通过悬浮光标 + dispatchGesture 模拟触摸/手势 + 输入法发送按键文本。
 */
public class OinkAccessibilityService extends AccessibilityService {
    private static final String TAG = "OinkAccessibility";
    private static final int PORT = 47820;

    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final AtomicReference<Socket> activeClient = new AtomicReference<>();

    private volatile boolean running = false;
    private ServerSocket serverSocket;
    private DatagramSocket discoverySocket;
    private Thread serverThread;
    private Thread discoveryThread;
    private boolean discoveryStarted = false;

    private WindowManager windowManager;
    private View cursorView;
    private WindowManager.LayoutParams cursorParams;
    private float cursorX;
    private float cursorY;
    private int screenW = 1280;
    private int screenH = 800;
    private float density = 1f;
    private int cursorSize = 32;

    private boolean dragging = false;
    private float dragStartX;
    private float dragStartY;
    private long dragStartTime;
    private final List<PointF> dragPoints = new ArrayList<>();

    private float scrollAccumX = 0f;
    private float scrollAccumY = 0f;
    private boolean scrollScheduled = false;
    private float magnifyAccum = 0f;

    private int metaState = 0;
    private boolean capsLock = false;

    @Override
    public void onServiceConnected() {
        super.onServiceConnected();
        running = true;
        windowManager = (WindowManager) getSystemService(WINDOW_SERVICE);
        initOverlay();
        startServer();
        toast("Oink 无障碍服务已启动，监听 " + PORT);
        Log.i(TAG, "service connected, port=" + PORT);
    }

    @Override
    public void onAccessibilityEvent(AccessibilityEvent event) {
        // 不需要监听窗口事件；本服务仅作为手势/按键执行端。
    }

    @Override
    public void onInterrupt() {
    }

    @Override
    public boolean onUnbind(android.content.Intent intent) {
        stopEverything();
        return super.onUnbind(intent);
    }

    @Override
    public void onDestroy() {
        stopEverything();
        super.onDestroy();
    }

    private void initOverlay() {
        if (cursorView != null) {
            return;
        }
        DisplayMetrics dm = new DisplayMetrics();
        windowManager.getDefaultDisplay().getRealMetrics(dm);
        screenW = dm.widthPixels;
        screenH = dm.heightPixels;
        density = dm.density;
        cursorX = screenW / 2f;
        cursorY = screenH / 2f;
        cursorSize = Math.max(16, Math.round(26f * density));
        cursorView = new CursorView(this);
        cursorParams = new WindowManager.LayoutParams(
                cursorSize,
                cursorSize,
                WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                        | WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE
                        | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                        | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
                PixelFormat.TRANSLUCENT);
        cursorParams.gravity = Gravity.TOP | Gravity.START;
        cursorParams.x = Math.round(cursorX - cursorSize * 0.12f);
        cursorParams.y = Math.round(cursorY - cursorSize * 0.06f);
        try {
            windowManager.addView(cursorView, cursorParams);
        } catch (Exception e) {
            Log.w(TAG, "add overlay failed", e);
            cursorView = null;
        }
    }

    private void updateCursorOverlay() {
        if (cursorView == null || cursorParams == null) {
            return;
        }
        cursorParams.x = Math.round(cursorX - cursorSize * 0.12f);
        cursorParams.y = Math.round(cursorY - cursorSize * 0.06f);
        try {
            windowManager.updateViewLayout(cursorView, cursorParams);
        } catch (Exception ignored) {
        }
    }

    private void startServer() {
        serverThread = new Thread(() -> {
            while (running) {
                try {
                    ServerSocket socket = new ServerSocket();
                    socket.setReuseAddress(true);
                    socket.bind(new InetSocketAddress("0.0.0.0", PORT));
                    serverSocket = socket;
                    Log.i(TAG, "TCP listening on " + PORT);
                    break;
                } catch (IOException e) {
                    Log.w(TAG, "bind " + PORT + " failed: " + e.getMessage());
                    toast("Oink 无障碍服务：端口 " + PORT
                            + " 被占用（可能 root 注入仍在运行），自动重试中…");
                    SystemClock.sleep(1500);
                }
            }
            if (!running) {
                return;
            }
            startDiscovery();
            while (running) {
                Socket client;
                try {
                    client = serverSocket.accept();
                } catch (IOException e) {
                    if (!running) {
                        break;
                    }
                    continue;
                }
                if (!activeClient.compareAndSet(null, client)) {
                    try {
                        BufferedWriter w = new BufferedWriter(new OutputStreamWriter(
                                client.getOutputStream(), StandardCharsets.UTF_8));
                        sendJson(w, new JSONObject().put("t", "error").put("msg", "busy"));
                    } catch (Exception ignored) {
                    }
                    try {
                        client.close();
                    } catch (IOException ignored) {
                    }
                    continue;
                }
                new Thread(() -> handleClient(client), "oink-client").start();
            }
        }, "oink-server");
        serverThread.start();
    }

    private void startDiscovery() {
        if (discoveryStarted) {
            return;
        }
        discoveryStarted = true;
        discoveryThread = new Thread(() -> {
            try {
                DatagramSocket socket = new DatagramSocket(null);
                socket.setReuseAddress(true);
                socket.setBroadcast(true);
                socket.bind(new InetSocketAddress("0.0.0.0", PORT));
                discoverySocket = socket;
                byte[] buf = new byte[2048];
                while (running) {
                    DatagramPacket packet = new DatagramPacket(buf, buf.length);
                    try {
                        socket.receive(packet);
                    } catch (IOException e) {
                        if (!running) {
                            break;
                        }
                        continue;
                    }
                    String text = new String(packet.getData(), packet.getOffset(),
                            packet.getLength(), StandardCharsets.UTF_8);
                    if (!text.contains("discover")) {
                        continue;
                    }
                    JSONObject reply = new JSONObject();
                    reply.put("t", "oink");
                    reply.put("name", deviceName());
                    reply.put("mode", "accessibility");
                    reply.put("port", PORT);
                    reply.put("token_required", !currentToken().isEmpty());
                    reply.put("id", "acc:" + androidId());
                    byte[] data = reply.toString().getBytes(StandardCharsets.UTF_8);
                    socket.send(new DatagramPacket(data, data.length,
                            packet.getAddress(), packet.getPort()));
                }
            } catch (Exception e) {
                Log.w(TAG, "UDP discovery failed", e);
            }
        }, "oink-discovery");
        discoveryThread.start();
    }

    private void handleClient(Socket socket) {
        try {
            socket.setTcpNoDelay(true);
            BufferedReader reader = new BufferedReader(new InputStreamReader(
                    socket.getInputStream(), StandardCharsets.UTF_8));
            BufferedWriter writer = new BufferedWriter(new OutputStreamWriter(
                    socket.getOutputStream(), StandardCharsets.UTF_8));
            boolean authed = false;
            String line;
            while ((line = reader.readLine()) != null) {
                JSONObject obj;
                try {
                    obj = new JSONObject(line);
                } catch (JSONException e) {
                    sendJson(writer, new JSONObject().put("t", "error").put("msg", "bad json"));
                    continue;
                }
                String type = obj.optString("t");
                if (!authed) {
                    if (!"hello".equals(type)) {
                        sendJson(writer, new JSONObject().put("t", "error").put("msg", "unauthenticated"));
                        break;
                    }
                    String token = currentToken();
                    String given = obj.optString("token", "");
                    if (!token.isEmpty() && !token.equals(given)) {
                        sendJson(writer, new JSONObject().put("t", "hello")
                                .put("ok", false).put("error", "unauthorized"));
                        break;
                    }
                    authed = true;
                    sendJson(writer, new JSONObject()
                            .put("t", "hello")
                            .put("ok", true)
                            .put("mode", "accessibility")
                            .put("name", deviceName())
                            .put("width", screenW)
                            .put("height", screenH));
                    continue;
                }
                if ("ping".equals(type)) {
                    sendJson(writer, new JSONObject().put("t", "pong"));
                    continue;
                }
                if ("hello".equals(type)) {
                    sendJson(writer, new JSONObject()
                            .put("t", "hello").put("ok", true)
                            .put("mode", "accessibility")
                            .put("name", deviceName())
                            .put("width", screenW).put("height", screenH));
                    continue;
                }
                final JSONObject message = obj;
                mainHandler.post(() -> handleMessage(message));
            }
        } catch (Exception e) {
            Log.w(TAG, "client error: " + e.getMessage());
        } finally {
            if (activeClient.compareAndSet(socket, null)) {
                mainHandler.post(this::resetState);
            }
            try {
                socket.close();
            } catch (IOException ignored) {
            }
        }
    }

    private void sendJson(BufferedWriter writer, JSONObject obj) throws IOException {
        writer.write(obj.toString());
        writer.write('\n');
        writer.flush();
    }

    private String currentToken() {
        SharedPreferences prefs = getSharedPreferences("oink", MODE_PRIVATE);
        String token = prefs.getString("token", "");
        return token == null ? "" : token.replaceAll("[^A-Za-z0-9]", "");
    }

    private String deviceName() {
        String model = Build.MODEL == null ? "" : Build.MODEL.trim();
        return model.isEmpty() ? "Android" : model;
    }

    private String androidId() {
        try {
            String id = Settings.Secure.getString(getContentResolver(), Settings.Secure.ANDROID_ID);
            return id == null ? "unknown" : id;
        } catch (Exception e) {
            return "unknown";
        }
    }

    private void handleMessage(JSONObject obj) {
        try {
            String type = obj.optString("t");
            switch (type) {
                case "move":
                    moveCursor((float) obj.optDouble("dx", 0), (float) obj.optDouble("dy", 0));
                    break;
                case "move_to":
                    setCursor((float) obj.optDouble("x", cursorX), (float) obj.optDouble("y", cursorY));
                    break;
                case "button":
                    handleButton(obj.optString("b"), obj.optBoolean("p"));
                    break;
                case "scroll":
                    handleScroll((float) obj.optDouble("dx", 0), (float) obj.optDouble("dy", 0));
                    break;
                case "key":
                    handleKey(obj.optInt("k", 0), obj.optBoolean("p"));
                    break;
                case "text":
                    OinkInputMethodService.commitText(obj.optString("s", ""));
                    break;
                case "action":
                    handleAction(obj.optString("a", ""));
                    break;
                case "gesture":
                    handleGesture(obj);
                    break;
                case "reset":
                    resetState();
                    break;
                default:
                    break;
            }
        } catch (Exception e) {
            Log.w(TAG, "handle message failed", e);
        }
    }

    private static float clamp(float v, float lo, float hi) {
        return Math.max(lo, Math.min(hi, v));
    }

    private void moveCursor(float dx, float dy) {
        cursorX = clamp(cursorX + dx, 0f, Math.max(0f, screenW - 1f));
        cursorY = clamp(cursorY + dy, 0f, Math.max(0f, screenH - 1f));
        if (dragging) {
            addDragPoint(cursorX, cursorY);
        }
        updateCursorOverlay();
    }

    private void setCursor(float x, float y) {
        cursorX = clamp(x, 0f, Math.max(0f, screenW - 1f));
        cursorY = clamp(y, 0f, Math.max(0f, screenH - 1f));
        if (dragging) {
            addDragPoint(cursorX, cursorY);
        }
        updateCursorOverlay();
    }

    private void addDragPoint(float x, float y) {
        if (dragPoints.size() >= 128) {
            return;
        }
        if (dragPoints.isEmpty()) {
            dragPoints.add(new PointF(x, y));
            return;
        }
        PointF last = dragPoints.get(dragPoints.size() - 1);
        float step = Math.max(3f, 4f * density);
        if (Math.hypot(x - last.x, y - last.y) >= step) {
            dragPoints.add(new PointF(x, y));
        }
    }

    private void handleButton(String button, boolean pressed) {
        switch (button) {
            case "left":
                if (pressed) {
                    dragging = true;
                    dragStartX = cursorX;
                    dragStartY = cursorY;
                    dragStartTime = SystemClock.uptimeMillis();
                    dragPoints.clear();
                    dragPoints.add(new PointF(cursorX, cursorY));
                } else if (dragging) {
                    dragging = false;
                    long duration = SystemClock.uptimeMillis() - dragStartTime;
                    float dist = (float) Math.hypot(cursorX - dragStartX, cursorY - dragStartY);
                    if (dist < Math.max(6f, 8f * density)) {
                        if (duration >= 500) {
                            dispatchLongPress(cursorX, cursorY);
                        } else {
                            dispatchTap(cursorX, cursorY);
                        }
                    } else {
                        dispatchDrag(cursorX, cursorY, duration);
                    }
                    dragPoints.clear();
                }
                break;
            case "right":
                if (pressed) {
                    dispatchLongPress(cursorX, cursorY);
                }
                break;
            case "middle":
                if (pressed) {
                    performGlobalAction(GLOBAL_ACTION_RECENTS);
                }
                break;
            case "back":
                if (pressed) {
                    performGlobalAction(GLOBAL_ACTION_BACK);
                }
                break;
            case "forward":
                if (pressed) {
                    performGlobalAction(GLOBAL_ACTION_HOME);
                }
                break;
            default:
                break;
        }
    }

    private Path tapPath(float x, float y) {
        Path path = new Path();
        path.moveTo(x, y);
        return path;
    }

    private void dispatchTap(float x, float y) {
        dispatchStroke(tapPath(x, y), 50);
    }

    private void dispatchLongPress(float x, float y) {
        dispatchStroke(tapPath(x, y), 650);
    }

    private void dispatchDoubleTap(float x, float y) {
        dispatchTap(x, y);
        mainHandler.postDelayed(() -> dispatchTap(x, y), 120);
    }

    private void dispatchDrag(float endX, float endY, long duration) {
        Path path = new Path();
        if (dragPoints.isEmpty()) {
            path.moveTo(dragStartX, dragStartY);
        } else {
            path.moveTo(dragPoints.get(0).x, dragPoints.get(0).y);
            for (int i = 1; i < dragPoints.size(); i++) {
                PointF p = dragPoints.get(i);
                path.lineTo(p.x, p.y);
            }
        }
        PointF last = dragPoints.isEmpty() ? null : dragPoints.get(dragPoints.size() - 1);
        if (last == null || Math.hypot(endX - last.x, endY - last.y) > 0.5f) {
            path.lineTo(endX, endY);
        }
        dispatchStroke(path, Math.max(100L, Math.min(duration, 900L)));
    }

    private void dispatchStroke(Path path, long duration) {
        try {
            GestureDescription.Builder builder = new GestureDescription.Builder();
            builder.addStroke(new GestureDescription.StrokeDescription(
                    path, 0, Math.max(1L, duration)));
            boolean ok = dispatchGesture(builder.build(), null, null);
            if (!ok) {
                Log.w(TAG, "dispatchGesture returned false");
            }
        } catch (Exception e) {
            Log.w(TAG, "dispatchGesture failed", e);
        }
    }

    private void handleScroll(float dx, float dy) {
        scrollAccumX += dx;
        scrollAccumY += dy;
        if (!scrollScheduled) {
            scrollScheduled = true;
            mainHandler.postDelayed(this::flushScroll, 40);
        }
    }

    private void flushScroll() {
        scrollScheduled = false;
        float dx = scrollAccumX;
        float dy = scrollAccumY;
        scrollAccumX = 0f;
        scrollAccumY = 0f;
        if (Math.abs(dx) < 0.01f && Math.abs(dy) < 0.01f) {
            return;
        }
        float px = clamp(dx * 18f * density, -screenW * 0.6f, screenW * 0.6f);
        float py = clamp(dy * 18f * density, -screenH * 0.6f, screenH * 0.6f);
        float cx = clamp(cursorX, 0f, Math.max(0f, screenW - 1f));
        float cy = clamp(cursorY, 0f, Math.max(0f, screenH - 1f));
        float sx = cx - px / 2f;
        float ex = cx + px / 2f;
        float sy = cy - py / 2f;
        float ey = cy + py / 2f;
        float margin = 8f * density;
        if (sx < margin) {
            float adj = margin - sx;
            sx += adj;
            ex += adj;
        }
        if (ex > screenW - margin) {
            float adj = ex - (screenW - margin);
            sx -= adj;
            ex -= adj;
        }
        if (sy < margin) {
            float adj = margin - sy;
            sy += adj;
            ey += adj;
        }
        if (ey > screenH - margin) {
            float adj = ey - (screenH - margin);
            sy -= adj;
            ey -= adj;
        }
        Path path = new Path();
        path.moveTo(sx, sy);
        path.lineTo(ex, ey);
        long duration = (long) (80f + Math.min(400f, (Math.abs(px) + Math.abs(py)) * 0.6f));
        dispatchStroke(path, duration);
    }

    private void handleKey(int usage, boolean pressed) {
        if (usage == 0x7F || usage == 0x80 || usage == 0x81) {
            if (pressed) {
                adjustVolume(usage);
            }
            return;
        }
        switch (usage) {
            case 0xE0:
            case 0xE4:
                metaState = setMeta(metaState, KeyEvent.META_CTRL_ON, pressed);
                break;
            case 0xE1:
            case 0xE5:
                metaState = setMeta(metaState, KeyEvent.META_SHIFT_ON, pressed);
                break;
            case 0xE2:
            case 0xE6:
                metaState = setMeta(metaState, KeyEvent.META_ALT_ON, pressed);
                break;
            case 0xE3:
            case 0xE7:
                metaState = setMeta(metaState, KeyEvent.META_META_ON, pressed);
                break;
            default:
                if (usage == 0x39 && pressed) {
                    capsLock = !capsLock;
                    metaState = capsLock
                            ? (metaState | KeyEvent.META_CAPS_LOCK_ON)
                            : (metaState & ~KeyEvent.META_CAPS_LOCK_ON);
                }
                break;
        }
        OinkInputMethodService.sendKeyEvent(usage, pressed, metaState);
    }

    private static int setMeta(int state, int bit, boolean pressed) {
        return pressed ? (state | bit) : (state & ~bit);
    }

    private void adjustVolume(int usage) {
        AudioManager manager = (AudioManager) getSystemService(Context.AUDIO_SERVICE);
        if (manager == null) {
            return;
        }
        int stream = AudioManager.STREAM_MUSIC;
        if (usage == 0x80) {
            manager.adjustStreamVolume(stream, AudioManager.ADJUST_RAISE, AudioManager.FLAG_SHOW_UI);
        } else if (usage == 0x81) {
            manager.adjustStreamVolume(stream, AudioManager.ADJUST_LOWER, AudioManager.FLAG_SHOW_UI);
        } else {
            boolean muted = manager.isStreamMute(stream);
            manager.adjustStreamVolume(
                    stream,
                    muted ? AudioManager.ADJUST_UNMUTE : AudioManager.ADJUST_MUTE,
                    AudioManager.FLAG_SHOW_UI);
        }
    }

    private void handleAction(String action) {
        switch (action) {
            case "back":
                performGlobalAction(GLOBAL_ACTION_BACK);
                break;
            case "home":
                performGlobalAction(GLOBAL_ACTION_HOME);
                break;
            case "recents":
                performGlobalAction(GLOBAL_ACTION_RECENTS);
                break;
            case "notifications":
                performGlobalAction(GLOBAL_ACTION_NOTIFICATIONS);
                break;
            case "quicksettings":
                performGlobalAction(GLOBAL_ACTION_QUICK_SETTINGS);
                break;
            case "power":
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                    performGlobalAction(GLOBAL_ACTION_LOCK_SCREEN);
                } else {
                    performGlobalAction(GLOBAL_ACTION_POWER_DIALOG);
                }
                break;
            case "screenshot":
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                    performGlobalAction(GLOBAL_ACTION_TAKE_SCREENSHOT);
                }
                break;
            case "volume_up":
                adjustVolume(0x80);
                break;
            case "volume_down":
                adjustVolume(0x81);
                break;
            case "mute":
                adjustVolume(0x7F);
                break;
            default:
                break;
        }
    }

    private void handleGesture(JSONObject obj) {
        String gesture = obj.optString("g", "");
        String phase = obj.optString("phase", "");
        if ("swipe".equals(gesture)) {
            if (!"ended".equals(phase)) {
                return;
            }
            float progress = (float) obj.optDouble("progress", 0);
            String axis = obj.optString("axis", "");
            if ("vertical".equals(axis)) {
                performGlobalAction(progress < 0 ? GLOBAL_ACTION_RECENTS : GLOBAL_ACTION_HOME);
            } else if ("horizontal".equals(axis)) {
                performGlobalAction(GLOBAL_ACTION_BACK);
            } else if ("pinch".equals(axis)) {
                performGlobalAction(GLOBAL_ACTION_HOME);
            }
        } else if ("magnify".equals(gesture)) {
            magnifyAccum += (float) obj.optDouble("amount", 0);
            if ("ended".equals(phase) || "cancelled".equals(phase)) {
                flushMagnify();
            } else if (Math.abs(magnifyAccum) >= 0.3f) {
                flushMagnify();
            }
        } else if ("smart_magnify".equals(gesture)) {
            dispatchDoubleTap(cursorX, cursorY);
        }
    }

    private void flushMagnify() {
        float acc = magnifyAccum;
        magnifyAccum = 0f;
        if (Math.abs(acc) < 0.01f) {
            return;
        }
        float r0 = 80f * density;
        float r1 = Math.max(12f * density, r0 * (1f + acc));
        float cx = clamp(cursorX, r0 + 2f, Math.max(r0 + 2f, screenW - r0 - 2f));
        float cy = clamp(cursorY, r0 + 2f, Math.max(r0 + 2f, screenH - r0 - 2f));
        Path p1 = new Path();
        p1.moveTo(cx - r0, cy);
        p1.lineTo(cx - r1, cy);
        Path p2 = new Path();
        p2.moveTo(cx + r0, cy);
        p2.lineTo(cx + r1, cy);
        try {
            GestureDescription.Builder builder = new GestureDescription.Builder();
            builder.addStroke(new GestureDescription.StrokeDescription(p1, 0, 220));
            builder.addStroke(new GestureDescription.StrokeDescription(p2, 0, 220));
            dispatchGesture(builder.build(), null, null);
        } catch (Exception e) {
            Log.w(TAG, "dispatch pinch failed", e);
        }
    }

    private void resetState() {
        dragging = false;
        dragPoints.clear();
        scrollAccumX = 0f;
        scrollAccumY = 0f;
        scrollScheduled = false;
        magnifyAccum = 0f;
        metaState = 0;
        capsLock = false;
        OinkInputMethodService.releaseAllExternal();
    }

    private void stopEverything() {
        if (!running && serverSocket == null && discoverySocket == null) {
            return;
        }
        running = false;
        if (serverSocket != null) {
            try {
                serverSocket.close();
            } catch (IOException ignored) {
            }
            serverSocket = null;
        }
        if (discoverySocket != null) {
            discoverySocket.close();
            discoverySocket = null;
        }
        Socket client = activeClient.getAndSet(null);
        if (client != null) {
            try {
                client.close();
            } catch (IOException ignored) {
            }
        }
        if (cursorView != null && windowManager != null) {
            try {
                windowManager.removeView(cursorView);
            } catch (Exception ignored) {
            }
            cursorView = null;
        }
    }

    private void toast(String message) {
        mainHandler.post(() -> android.widget.Toast.makeText(
                getApplicationContext(), message, android.widget.Toast.LENGTH_SHORT).show());
    }
}
