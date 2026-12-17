package com.oink.android;

import android.view.InputDevice;
import android.view.MotionEvent;
import android.os.SystemClock;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.PrintWriter;
import java.lang.reflect.Method;
import java.net.InetAddress;
import java.net.ServerSocket;
import java.net.Socket;

/**
 * Root-only pointer injector. It runs as a small app_process daemon and turns
 * the node's absolute pointer commands into MotionEvents with SOURCE_MOUSE.
 * Android then applies no InputReader pointer acceleration to these events,
 * and the visible cursor is painted by the overlay service at the same
 * coordinates. Keyboard, gestures and text remain in the Rust helper.
 */
public final class MouseInjector {
    private static final int DEFAULT_PORT = 47821;
    // Async: move/button events are queued in order by InputDispatcher. Waiting for
    // dispatch completion blocks the socket reader, so a click behind a burst of
    // hover moves can wait for every earlier event to finish.
    private static final int INJECT_MODE_ASYNC = 0;
    private static final int BUTTON_PRIMARY = MotionEvent.BUTTON_PRIMARY;
    private static final int BUTTON_SECONDARY = MotionEvent.BUTTON_SECONDARY;
    private static final int BUTTON_TERTIARY = MotionEvent.BUTTON_TERTIARY;
    private static final int BUTTON_BACK = MotionEvent.BUTTON_BACK;
    private static final int BUTTON_FORWARD = MotionEvent.BUTTON_FORWARD;

    private static Object inputManager;
    private static Method injectMethod;
    private static Method setButtonState;
    private static int width = 1280;
    private static int height = 800;
    private static int x = 0;
    private static int y = 0;
    private static int buttons = 0;
    private static long downTime = 0;

    public static void main(String[] args) {
        try {
            if (args.length < 1) {
                System.err.println("usage: MouseInjector <token> [port] [width] [height]");
                return;
            }
            String token = args[0];
            int port = args.length > 1 ? Integer.parseInt(args[1]) : DEFAULT_PORT;
            if (args.length > 3) {
                width = Math.max(1, Integer.parseInt(args[2]));
                height = Math.max(1, Integer.parseInt(args[3]));
            }
            x = width / 2;
            y = height / 2;

            Class<?> managerClass = Class.forName("android.hardware.input.InputManager");
            inputManager = managerClass.getMethod("getInstance").invoke(null);
            injectMethod = managerClass.getMethod(
                    "injectInputEvent", android.view.InputEvent.class, int.class);
            try {
                setButtonState = MotionEvent.class.getMethod("setButtonState", int.class);
            } catch (Throwable ignored) {
                setButtonState = null;
            }

            ServerSocket server = new ServerSocket(port, 4, InetAddress.getByName("127.0.0.1"));
            System.out.println("oink-mouse ready " + port);
            System.out.flush();
            while (true) {
                try (Socket socket = server.accept()) {
                    socket.setTcpNoDelay(true);
                    BufferedReader in = new BufferedReader(
                            new InputStreamReader(socket.getInputStream(), "UTF-8"));
                    PrintWriter out = new PrintWriter(socket.getOutputStream(), true);
                    String auth = in.readLine();
                    if (auth == null || !auth.trim().equals("token " + token)) {
                        out.println("no");
                        continue;
                    }
                    out.println("ok");
                    String line;
                    while ((line = in.readLine()) != null) {
                        line = line.trim();
                        if (line.isEmpty()) {
                            continue;
                        }
                        if (line.equals("reset")) {
                            releaseButtons();
                            injectHoverExit();
                        } else {
                            handle(line);
                        }
                    }
                } catch (Throwable error) {
                    System.err.println("oink-mouse: " + error);
                } finally {
                    releaseButtons();
                    injectHoverExit();
                }
            }
        } catch (Throwable error) {
            error.printStackTrace();
        }
    }

    private static void handle(String line) {
        String[] parts = line.split("\\s+");
        switch (parts[0]) {
            case "move": {
                if (parts.length >= 3) {
                    x = clamp(Math.round(Float.parseFloat(parts[1])), width - 1);
                    y = clamp(Math.round(Float.parseFloat(parts[2])), height - 1);
                }
                if (buttons != 0) {
                    inject(MotionEvent.ACTION_MOVE, buttons, true);
                } else {
                    inject(MotionEvent.ACTION_HOVER_MOVE, 0, false);
                }
                break;
            }
            case "down": {
                if (parts.length < 2) {
                    return;
                }
                if (parts.length >= 4) {
                    x = clamp(Math.round(Float.parseFloat(parts[2])), width - 1);
                    y = clamp(Math.round(Float.parseFloat(parts[3])), height - 1);
                }
                int mask = buttonMask(parts[1]);
                if (mask == 0 || (buttons & mask) != 0) {
                    return;
                }
                boolean first = buttons == 0;
                buttons |= mask;
                if (first) {
                    downTime = SystemClock.uptimeMillis();
                    inject(MotionEvent.ACTION_DOWN, buttons, true);
                } else {
                    inject(MotionEvent.ACTION_MOVE, buttons, true);
                }
                break;
            }
            case "up": {
                if (parts.length < 2) {
                    return;
                }
                if (parts.length >= 4) {
                    x = clamp(Math.round(Float.parseFloat(parts[2])), width - 1);
                    y = clamp(Math.round(Float.parseFloat(parts[3])), height - 1);
                }
                int mask = buttonMask(parts[1]);
                if ((buttons & mask) == 0) {
                    return;
                }
                buttons &= ~mask;
                if (buttons == 0) {
                    inject(MotionEvent.ACTION_UP, 0, true);
                    downTime = 0;
                } else {
                    inject(MotionEvent.ACTION_MOVE, buttons, true);
                }
                break;
            }
            case "scroll": {
                if (parts.length >= 3) {
                    injectScroll(Float.parseFloat(parts[1]), Float.parseFloat(parts[2]));
                }
                break;
            }
            default:
                break;
        }
    }

    private static int buttonMask(String name) {
        switch (name) {
            case "left":
                return BUTTON_PRIMARY;
            case "right":
                return BUTTON_SECONDARY;
            case "middle":
                return BUTTON_TERTIARY;
            case "back":
                return BUTTON_BACK;
            case "forward":
                return BUTTON_FORWARD;
            default:
                return 0;
        }
    }

    private static void releaseButtons() {
        if (buttons != 0) {
            inject(MotionEvent.ACTION_CANCEL, 0, true);
            buttons = 0;
            downTime = 0;
        }
    }

    private static void injectHoverExit() {
        try {
            inject(MotionEvent.ACTION_HOVER_EXIT, 0, false);
        } catch (Throwable ignored) {
        }
    }

    private static void injectScroll(float dx, float dy) {
        try {
            long now = SystemClock.uptimeMillis();
            MotionEvent.PointerProperties[] properties = new MotionEvent.PointerProperties[1];
            properties[0] = new MotionEvent.PointerProperties();
            properties[0].id = 0;
            properties[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;
            MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[1];
            coords[0] = new MotionEvent.PointerCoords();
            coords[0].x = x;
            coords[0].y = y;
            coords[0].setAxisValue(MotionEvent.AXIS_X, x);
            coords[0].setAxisValue(MotionEvent.AXIS_Y, y);
            coords[0].setAxisValue(MotionEvent.AXIS_VSCROLL, dy);
            if (dx != 0) {
                coords[0].setAxisValue(MotionEvent.AXIS_HSCROLL, dx);
            }
            MotionEvent event = MotionEvent.obtain(now, now, MotionEvent.ACTION_SCROLL,
                    1, properties, coords, 0, buttons, 1.0f, 1.0f, 0, 0,
                    InputDevice.SOURCE_MOUSE, 0);
            injectEvent(event);
        } catch (Throwable ignored) {
        }
    }

    private static void inject(int action, int buttonState, boolean useDownTime) {
        try {
            long now = SystemClock.uptimeMillis();
            long start = useDownTime && downTime != 0 ? downTime : now;
            MotionEvent.PointerProperties[] properties = new MotionEvent.PointerProperties[1];
            properties[0] = new MotionEvent.PointerProperties();
            properties[0].id = 0;
            properties[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;
            MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[1];
            coords[0] = new MotionEvent.PointerCoords();
            coords[0].x = x;
            coords[0].y = y;
            coords[0].setAxisValue(MotionEvent.AXIS_X, x);
            coords[0].setAxisValue(MotionEvent.AXIS_Y, y);
            MotionEvent event = MotionEvent.obtain(start, now, action,
                    1, properties, coords, 0, buttonState, 1.0f, 1.0f, 0, 0,
                    InputDevice.SOURCE_MOUSE, 0);
            injectEvent(event);
        } catch (Throwable ignored) {
        }
    }

    private static void injectEvent(MotionEvent event) {
        try {
            if (setButtonState != null) {
                try {
                    setButtonState.invoke(event, event.getButtonState());
                } catch (Throwable ignored) {
                }
            }
            injectMethod.invoke(inputManager, event, INJECT_MODE_ASYNC);
        } catch (Throwable ignored) {
        } finally {
            event.recycle();
        }
    }

    private static int clamp(int value, int max) {
        return value < 0 ? 0 : Math.min(value, Math.max(0, max));
    }
}
