package com.oink.android;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.net.Uri;
import android.util.Base64;
import android.util.Log;

import java.io.BufferedReader;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.io.PrintWriter;
import java.net.InetAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.atomic.AtomicLong;

/**
 * App-process clipboard bridge for the native Oink node. The node cannot use
 * Android's clipboard service directly, so this localhost service exposes a
 * tiny authenticated line protocol for text and image content.
 */
public final class ClipboardBridge {
    private static final String TAG = "OinkClipboard";
    private static final int PORT = 47822;
    private static final Object LOCK = new Object();
    private static final AtomicLong count = new AtomicLong();
    private static volatile boolean running;
    private static volatile String token = "";
    private static volatile Context app;
    private static volatile ClipboardManager manager;
    private static volatile String lastSignature = "";
    private static volatile String ownSignature;

    private ClipboardBridge() {
    }

    /**
     * Starts the bridge once. A token change only updates authentication; the
     * active socket is kept so node restarts do not lose the change counter.
     */
    public static void start(Context context, String newToken) {
        synchronized (LOCK) {
            app = context.getApplicationContext();
            token = newToken;
            if (running) {
                return;
            }
            running = true;
            manager = (ClipboardManager) app.getSystemService(Context.CLIPBOARD_SERVICE);
            if (manager == null) {
                Log.w(TAG, "clipboard manager unavailable");
            } else {
                lastSignature = signature(readCurrent());
                manager.addPrimaryClipChangedListener(ClipboardBridge::onClipboardChanged);
            }
            Thread thread = new Thread(ClipboardBridge::serve, "oink-clipboard");
            thread.setDaemon(true);
            thread.start();
        }
    }

    private static void serve() {
        try {
            ServerSocket server = new ServerSocket(PORT, 8, InetAddress.getByName("127.0.0.1"));
            Log.i(TAG, "ready " + PORT);
            while (true) {
                try (Socket socket = server.accept()) {
                    socket.setTcpNoDelay(true);
                    BufferedReader in = new BufferedReader(
                            new InputStreamReader(socket.getInputStream(), StandardCharsets.UTF_8));
                    PrintWriter out = new PrintWriter(
                            new OutputStreamWriter(socket.getOutputStream(), StandardCharsets.UTF_8), true);
                    String auth = in.readLine();
                    if (auth == null || !auth.trim().equals("token " + token)) {
                        out.println("no");
                        continue;
                    }
                    out.println("ok");
                    String line = in.readLine();
                    if (line == null) {
                        continue;
                    }
                    line = line.trim();
                    if (line.equals("count")) {
                        out.println("count " + count.get());
                    } else if (line.equals("get")) {
                        replyGet(out);
                    } else if (line.startsWith("set ")) {
                        replySet(out, line.substring(4));
                    } else {
                        out.println("err unsupported");
                    }
                } catch (Throwable error) {
                    Log.w(TAG, "bridge connection failed", error);
                }
            }
        } catch (Throwable error) {
            Log.e(TAG, "bridge failed", error);
            running = false;
        }
    }

    private static void replyGet(PrintWriter out) {
        out.println("count " + count.get());
        try {
            Snapshot snapshot = readCurrent();
            if (snapshot.text != null) {
                out.println("text " + Base64.encodeToString(
                        snapshot.text.getBytes(StandardCharsets.UTF_8), Base64.NO_WRAP));
            } else if (snapshot.png != null) {
                out.println("png " + Base64.encodeToString(snapshot.png, Base64.NO_WRAP));
            } else {
                out.println("none");
            }
        } catch (Throwable error) {
            out.println("err " + error.getMessage());
        }
        out.println("end");
    }

    private static void replySet(PrintWriter out, String encoded) {
        try {
            String text = new String(Base64.decode(encoded, Base64.NO_WRAP), StandardCharsets.UTF_8);
            ownSignature = "text:" + text;
            ClipData clip = ClipData.newPlainText("Oink", text);
            manager.setPrimaryClip(clip);
            count.incrementAndGet();
            lastSignature = ownSignature;
            out.println("count " + count.get());
        } catch (Throwable error) {
            out.println("err " + error.getMessage());
        }
    }

    private static void onClipboardChanged() {
        ClipboardManager current = manager;
        if (current == null) {
            return;
        }
        String sig = signature(readCurrent());
        if (sig.equals(ownSignature)) {
            ownSignature = null;
            lastSignature = sig;
            return;
        }
        if (sig.equals(lastSignature)) {
            return;
        }
        lastSignature = sig;
        count.incrementAndGet();
    }

    private static String signature(Snapshot snapshot) {
        if (snapshot.text != null) {
            return "text:" + snapshot.text;
        }
        if (snapshot.uri != null) {
            return "uri:" + snapshot.uri;
        }
        return "empty";
    }

    private static Snapshot readCurrent() {
        Snapshot snapshot = new Snapshot();
        ClipboardManager current = manager;
        if (current == null) {
            return snapshot;
        }
        ClipData clip = current.getPrimaryClip();
        if (clip == null || clip.getItemCount() == 0) {
            return snapshot;
        }
        ClipData.Item item = clip.getItemAt(0);
        if (item.getText() != null) {
            snapshot.text = item.getText().toString();
            return snapshot;
        }
        Uri uri = item.getUri();
        if (uri != null) {
            snapshot.uri = uri.toString();
            try {
                Context context = app;
                if (context != null) {
                    String type = context.getContentResolver().getType(uri);
                    if (type != null && type.startsWith("image/")) {
                        try (InputStream input = context.getContentResolver().openInputStream(uri)) {
                            Bitmap bitmap = BitmapFactory.decodeStream(input);
                            if (bitmap != null) {
                                ByteArrayOutputStream output = new ByteArrayOutputStream();
                                bitmap.compress(Bitmap.CompressFormat.PNG, 100, output);
                                snapshot.png = output.toByteArray();
                            }
                        }
                    }
                }
            } catch (Throwable error) {
                Log.w(TAG, "clipboard image read failed", error);
            }
        }
        return snapshot;
    }

    private static final class Snapshot {
        String text;
        String uri;
        byte[] png;
    }
}
