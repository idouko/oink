package com.oink.android;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.Service;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PixelFormat;
import android.graphics.RectF;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.Settings;
import android.util.Log;
import android.view.Gravity;
import android.view.View;
import android.view.WindowManager;

import java.io.BufferedInputStream;
import java.io.BufferedReader;
import java.io.DataInputStream;
import java.io.EOFException;
import java.io.InputStreamReader;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/**
 * Transparent full-screen overlay that paints cursor-trail cells sent by the
 * native node. The node renders frames with the shared oink-locator code; this
 * service only owns the Android window and marshals pixels to the UI thread.
 */
public class OinkTrailOverlayService extends Service {
    private static final int PORT = 47840;
    private static final int CURSOR_PORT = 47841;
    private static final int PROJECTION_PORT = 47842;
    private static final int MAX_LAYERS = 8;
    private static final int MAX_SIDE = 4096;
    private static final long MAX_PIXELS = 4_000_000L;
    private static final String CHANNEL = "oink-trail";
    private static final String TAG = "OinkOverlay";

    private WindowManager windowManager;
    private TrailView view;
    private final Handler uiHandler = new Handler(Looper.getMainLooper());
    private final Object overlayLock = new Object();
    private Frame pendingFrame;
    private boolean frameScheduled;
    private Frame pendingProjectionFrame;
    private boolean projectionScheduled;
    private float pendingCursorX;
    private float pendingCursorY;
    private boolean pendingCursorVisible = true;
    private boolean cursorDirty;
    private boolean cursorScheduled;
    private volatile boolean running = true;
    private Thread acceptThread;
    private ServerSocket serverSocket;
    private Thread cursorThread;
    private ServerSocket cursorServerSocket;
    private Thread projectionThread;
    private ServerSocket projectionServerSocket;

    @Override
    public void onCreate() {
        super.onCreate();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M && !Settings.canDrawOverlays(this)) {
            running = false;
            stopSelf();
            return;
        }
        startForegroundCompat();
        windowManager = (WindowManager) getSystemService(WINDOW_SERVICE);
        view = new TrailView(this);
        WindowManager.LayoutParams params = new WindowManager.LayoutParams(
                WindowManager.LayoutParams.MATCH_PARENT,
                WindowManager.LayoutParams.MATCH_PARENT,
                overlayType(),
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                        | WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE
                        | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                        | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
                PixelFormat.TRANSLUCENT);
        params.gravity = Gravity.TOP | Gravity.START;
        try {
            windowManager.addView(view, params);
        } catch (Exception e) {
            running = false;
            stopSelf();
            return;
        }
        acceptThread = new Thread(this::acceptLoop, "oink-trail-overlay");
        acceptThread.start();
        cursorThread = new Thread(this::acceptCursorLoop, "oink-cursor-overlay");
        cursorThread.start();
        projectionThread = new Thread(this::acceptProjectionLoop, "oink-projection-overlay");
        projectionThread.start();
    }

    private int overlayType() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            return WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY;
        }
        return WindowManager.LayoutParams.TYPE_PHONE;
    }

    private void startForegroundCompat() {
        Notification.Builder builder;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            NotificationManager manager = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
            if (manager != null) {
                manager.createNotificationChannel(new NotificationChannel(
                        CHANNEL, "Oink 光标轨迹", NotificationManager.IMPORTANCE_LOW));
            }
            builder = new Notification.Builder(this, CHANNEL);
        } else {
            builder = new Notification.Builder(this);
        }
        Notification notification = builder
                .setSmallIcon(R.drawable.ic_launcher)
                .setContentTitle("Oink")
                .setContentText("光标轨迹悬浮层运行中")
                .build();
        startForeground(0x4f494e4b, notification);
    }

    private void acceptLoop() {
        try {
            ServerSocket server = new ServerSocket();
            server.setReuseAddress(true);
            server.bind(new InetSocketAddress(InetAddress.getByName("127.0.0.1"), PORT));
            serverSocket = server;
            while (running) {
                try (Socket socket = server.accept()) {
                    socket.setTcpNoDelay(true);
                    handle(socket, false);
                } catch (Exception ignored) {
                    if (!running) {
                        break;
                    }
                }
            }
        } catch (Exception ignored) {
        }
    }

    private void handle(Socket socket, boolean projection) {
        try {
            DataInputStream in = new DataInputStream(new BufferedInputStream(socket.getInputStream()));
            while (running) {
                int count = in.readInt();
                if (count == 0) {
                    postLayers(Collections.emptyList(), SystemClock.uptimeMillis(), projection);
                    continue;
                }
                if (count < 0 || count > MAX_LAYERS) {
                    return;
                }
                int scale = in.readInt();
                if (scale <= 0 || scale > 16) {
                    return;
                }
                List<Layer> layers = new ArrayList<>();
                try {
                    for (int layer = 0; layer < count; layer++) {
                        int x = in.readInt();
                        int y = in.readInt();
                        int width = in.readInt();
                        int height = in.readInt();
                        if (x < 0 || y < 0 || width <= 0 || height <= 0
                                || width > MAX_SIDE || height > MAX_SIDE
                                || (long) width * height > MAX_PIXELS) {
                            recycle(layers);
                            return;
                        }
                        byte[] pixels = new byte[width * height * 4];
                        in.readFully(pixels);
                        Bitmap bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888);
                        // The node sends premultiplied ARGB pixels with R/B
                        // swapped on the wire, so these bytes are already in the
                        // RGBA memory layout of an ARGB_8888 Bitmap. Copying the
                        // buffer avoids a per-pixel Java conversion on every frame.
                        bitmap.copyPixelsFromBuffer(ByteBuffer.wrap(pixels));
                        RectF dest = new RectF(
                                (float) x * scale,
                                (float) y * scale,
                                (float) (x + width) * scale,
                                (float) (y + height) * scale);
                        layers.add(new Layer(bitmap, dest));
                    }
                } catch (Exception e) {
                    recycle(layers);
                    throw e;
                }
                postLayers(layers, SystemClock.uptimeMillis(), projection);
            }
        } catch (EOFException ignored) {
        } catch (Exception ignored) {
        }
    }

    private void acceptProjectionLoop() {
        try {
            ServerSocket server = new ServerSocket();
            server.setReuseAddress(true);
            server.bind(new InetSocketAddress(InetAddress.getByName("127.0.0.1"), PROJECTION_PORT));
            projectionServerSocket = server;
            while (running) {
                try (Socket socket = server.accept()) {
                    socket.setTcpNoDelay(true);
                    handle(socket, true);
                } catch (Exception ignored) {
                    if (!running) {
                        break;
                    }
                }
            }
        } catch (Exception ignored) {
        }
    }

    private void acceptCursorLoop() {
        try {
            ServerSocket server = new ServerSocket();
            server.setReuseAddress(true);
            server.bind(new InetSocketAddress(InetAddress.getByName("127.0.0.1"), CURSOR_PORT));
            cursorServerSocket = server;
            while (running) {
                try (Socket socket = server.accept()) {
                    socket.setTcpNoDelay(true);
                    BufferedReader reader = new BufferedReader(
                            new InputStreamReader(socket.getInputStream(), "UTF-8"));
                    String line;
                    while (running && (line = reader.readLine()) != null) {
                        String[] parts = line.trim().split("\\s+");
                        if (parts.length == 2) {
                            try {
                                float x = Float.parseFloat(parts[0]);
                                float y = Float.parseFloat(parts[1]);
                                postCursor(x, y, true);
                            } catch (NumberFormatException ignored) {
                            }
                        } else if (parts.length == 1 && parts[0].equals("hide")) {
                            postCursor(0f, 0f, false);
                        }
                    }
                } catch (Exception ignored) {
                }
            }
        } catch (Exception ignored) {
        }
    }

    private static void recycle(List<Layer> layers) {
        for (Layer layer : layers) {
            layer.bitmap.recycle();
        }
    }

    private void postLayers(List<Layer> layers, long receivedAt, boolean projection) {
        List<Layer> dropped = null;
        synchronized (overlayLock) {
            if (projection) {
                if (pendingProjectionFrame != null) {
                    dropped = pendingProjectionFrame.layers;
                }
                pendingProjectionFrame = new Frame(layers, receivedAt);
                if (projectionScheduled) {
                    if (dropped != null) {
                        recycle(dropped);
                    }
                    return;
                }
                projectionScheduled = true;
            } else {
                if (pendingFrame != null) {
                    dropped = pendingFrame.layers;
                }
                pendingFrame = new Frame(layers, receivedAt);
                if (frameScheduled) {
                    // A UI-thread flush is already queued. It will paint the newest
                    // frame, so discard the older pending one instead of building
                    // an unbounded queue of stale frames.
                    if (dropped != null) {
                        recycle(dropped);
                    }
                    return;
                }
                frameScheduled = true;
            }
        }
        if (dropped != null) {
            recycle(dropped);
        }
        if (projection) {
            uiHandler.post(this::flushProjection);
        } else {
            uiHandler.post(this::flushFrame);
        }
    }

    private void flushFrame() {
        Frame next;
        synchronized (overlayLock) {
            frameScheduled = false;
            next = pendingFrame;
            pendingFrame = null;
        }
        if (next == null) {
            return;
        }
        if (view == null || !running) {
            recycle(next.layers);
            return;
        }
        long waited = SystemClock.uptimeMillis() - next.receivedAt;
        if (waited > 50) {
            Log.w(TAG, "overlay frame waited " + waited + "ms before rendering");
        }
        view.setLayers(next.layers);
    }

    private void flushProjection() {
        Frame next;
        synchronized (overlayLock) {
            projectionScheduled = false;
            next = pendingProjectionFrame;
            pendingProjectionFrame = null;
        }
        if (next == null) {
            return;
        }
        if (view == null || !running) {
            recycle(next.layers);
            return;
        }
        long waited = SystemClock.uptimeMillis() - next.receivedAt;
        if (waited > 50) {
            Log.w(TAG, "projection frame waited " + waited + "ms before rendering");
        }
        view.setProjectionLayers(next.layers);
    }

    private void postCursor(float x, float y, boolean visible) {
        synchronized (overlayLock) {
            pendingCursorX = x;
            pendingCursorY = y;
            pendingCursorVisible = visible;
            cursorDirty = true;
            if (cursorScheduled) {
                return;
            }
            cursorScheduled = true;
        }
        uiHandler.post(this::flushCursor);
    }

    private void flushCursor() {
        float x;
        float y;
        boolean visible;
        synchronized (overlayLock) {
            cursorScheduled = false;
            if (!cursorDirty) {
                return;
            }
            cursorDirty = false;
            x = pendingCursorX;
            y = pendingCursorY;
            visible = pendingCursorVisible;
        }
        if (view != null && running) {
            view.setCursorState(x, y, visible);
        }
    }

    @Override
    public void onDestroy() {
        running = false;
        try {
            if (serverSocket != null) {
                serverSocket.close();
            }
        } catch (Exception ignored) {
        }
        try {
            if (cursorServerSocket != null) {
                cursorServerSocket.close();
            }
        } catch (Exception ignored) {
        }
        try {
            if (projectionServerSocket != null) {
                projectionServerSocket.close();
            }
        } catch (Exception ignored) {
        }
        if (windowManager != null && view != null) {
            try {
                windowManager.removeView(view);
            } catch (Exception ignored) {
            }
        }
        if (view != null) {
            recycle(view.layers);
            view.layers = Collections.emptyList();
            recycle(view.projectionLayers);
            view.projectionLayers = Collections.emptyList();
        }
        List<Layer> pending;
        List<Layer> pendingProjection;
        synchronized (overlayLock) {
            pending = pendingFrame == null ? null : pendingFrame.layers;
            pendingFrame = null;
            pendingProjection = pendingProjectionFrame == null ? null : pendingProjectionFrame.layers;
            pendingProjectionFrame = null;
        }
        if (pending != null) {
            recycle(pending);
        }
        if (pendingProjection != null) {
            recycle(pendingProjection);
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    static class TrailView extends View {
        List<Layer> layers = Collections.emptyList();
        List<Layer> projectionLayers = Collections.emptyList();
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.FILTER_BITMAP_FLAG);
        private final Paint cursorFill = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint cursorStroke = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Path cursorPath = new Path();
        private float cursorX;
        private float cursorY;
        private boolean cursorVisible;

        TrailView(android.content.Context context) {
            super(context);
            cursorFill.setStyle(Paint.Style.FILL);
            cursorFill.setColor(0xffffffff);
            cursorStroke.setStyle(Paint.Style.STROKE);
            cursorStroke.setColor(0xff111111);
            cursorStroke.setStrokeWidth(1.5f);
        }

        void setLayers(List<Layer> next) {
            List<Layer> old = layers;
            layers = next;
            recycle(old);
            invalidate();
        }

        void setProjectionLayers(List<Layer> next) {
            List<Layer> old = projectionLayers;
            projectionLayers = next;
            recycle(old);
            invalidate();
        }

        void setCursor(float x, float y) {
            cursorX = x;
            cursorY = y;
            cursorVisible = true;
            invalidate();
        }

        void setCursorVisible(boolean visible) {
            cursorVisible = visible;
            invalidate();
        }

        void setCursorState(float x, float y, boolean visible) {
            cursorX = x;
            cursorY = y;
            cursorVisible = visible;
            invalidate();
        }

        @Override
        protected void onDraw(Canvas canvas) {
            super.onDraw(canvas);
            for (Layer layer : projectionLayers) {
                canvas.drawBitmap(layer.bitmap, null, layer.dest, paint);
            }
            for (Layer layer : layers) {
                // The node sends cell-resolution bitmaps; scale them here so
                // the frame is smaller and the upload stays cheap.
                canvas.drawBitmap(layer.bitmap, null, layer.dest, paint);
            }
            if (cursorVisible) {
                cursorPath.reset();
                cursorPath.moveTo(cursorX, cursorY);
                cursorPath.lineTo(cursorX, cursorY + 23.0f);
                cursorPath.lineTo(cursorX + 6.0f, cursorY + 17.0f);
                cursorPath.lineTo(cursorX + 9.5f, cursorY + 25.0f);
                cursorPath.lineTo(cursorX + 12.5f, cursorY + 23.5f);
                cursorPath.lineTo(cursorX + 9.0f, cursorY + 16.0f);
                cursorPath.lineTo(cursorX + 16.0f, cursorY + 16.0f);
                cursorPath.close();
                canvas.drawPath(cursorPath, cursorFill);
                canvas.drawPath(cursorPath, cursorStroke);
            }
        }
    }

    static class Layer {
        final Bitmap bitmap;
        final RectF dest;

        Layer(Bitmap bitmap, RectF dest) {
            this.bitmap = bitmap;
            this.dest = dest;
        }
    }

    static class Frame {
        final List<Layer> layers;
        final long receivedAt;

        Frame(List<Layer> layers, long receivedAt) {
            this.layers = layers;
            this.receivedAt = receivedAt;
        }
    }
}
