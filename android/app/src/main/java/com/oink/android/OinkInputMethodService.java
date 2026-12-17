package com.oink.android;

import android.inputmethodservice.InputMethodService;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.KeyEvent;
import android.view.View;
import android.view.inputmethod.InputConnection;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.Set;

/**
 * 无界面（不显示软键盘）的输入法：作为当前输入法时，可以向前台应用的焦点输入框
 * 发送按键事件与文本（免 root 模式下键盘输入的通路）。
 */
public class OinkInputMethodService extends InputMethodService {
    private static volatile OinkInputMethodService instance;

    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final Set<Integer> pressedKeyCodes = new HashSet<>();

    public static OinkInputMethodService getInstance() {
        return instance;
    }

    @Override
    public void onCreate() {
        super.onCreate();
        instance = this;
    }

    @Override
    public void onDestroy() {
        releaseAll();
        instance = null;
        super.onDestroy();
    }

    @Override
    public View onCreateInputView() {
        return null;
    }

    @Override
    public View onCreateCandidatesView() {
        return null;
    }

    @Override
    public boolean onEvaluateInputViewShown() {
        return false;
    }

    @Override
    public boolean onEvaluateFullscreenMode() {
        return false;
    }

    @Override
    public void onFinishInput() {
        releaseAll();
        super.onFinishInput();
    }

    public static void sendKeyEvent(int usage, boolean pressed, int metaState) {
        OinkInputMethodService service = instance;
        if (service == null) {
            return;
        }
        final int keyCode = hidToKeyCode(usage);
        if (keyCode == 0) {
            return;
        }
        service.mainHandler.post(() -> service.dispatchKey(keyCode, pressed, metaState));
    }

    private void dispatchKey(int keyCode, boolean pressed, int metaState) {
        InputConnection ic = getCurrentInputConnection();
        if (ic == null) {
            return;
        }
        if (pressed) {
            pressedKeyCodes.add(keyCode);
        } else {
            pressedKeyCodes.remove(keyCode);
        }
        long now = SystemClock.uptimeMillis();
        KeyEvent event = new KeyEvent(
                now,
                now,
                pressed ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP,
                keyCode,
                0,
                metaState);
        ic.sendKeyEvent(event);
    }

    public static void commitText(String text) {
        OinkInputMethodService service = instance;
        if (service == null || text == null || text.isEmpty()) {
            return;
        }
        service.mainHandler.post(() -> {
            InputConnection ic = service.getCurrentInputConnection();
            if (ic != null) {
                ic.commitText(text, 1);
            }
        });
    }

    public static void releaseAllExternal() {
        OinkInputMethodService service = instance;
        if (service != null) {
            service.mainHandler.post(service::releaseAll);
        }
    }

    private void releaseAll() {
        InputConnection ic = getCurrentInputConnection();
        if (ic != null && !pressedKeyCodes.isEmpty()) {
            long now = SystemClock.uptimeMillis();
            for (Integer keyCode : new ArrayList<>(pressedKeyCodes)) {
                ic.sendKeyEvent(new KeyEvent(
                        now, now, KeyEvent.ACTION_UP, keyCode, 0, 0));
            }
        }
        pressedKeyCodes.clear();
    }

    private static int hidToKeyCode(int usage) {
        switch (usage) {
            case 0x04: return KeyEvent.KEYCODE_A;
            case 0x05: return KeyEvent.KEYCODE_B;
            case 0x06: return KeyEvent.KEYCODE_C;
            case 0x07: return KeyEvent.KEYCODE_D;
            case 0x08: return KeyEvent.KEYCODE_E;
            case 0x09: return KeyEvent.KEYCODE_F;
            case 0x0A: return KeyEvent.KEYCODE_G;
            case 0x0B: return KeyEvent.KEYCODE_H;
            case 0x0C: return KeyEvent.KEYCODE_I;
            case 0x0D: return KeyEvent.KEYCODE_J;
            case 0x0E: return KeyEvent.KEYCODE_K;
            case 0x0F: return KeyEvent.KEYCODE_L;
            case 0x10: return KeyEvent.KEYCODE_M;
            case 0x11: return KeyEvent.KEYCODE_N;
            case 0x12: return KeyEvent.KEYCODE_O;
            case 0x13: return KeyEvent.KEYCODE_P;
            case 0x14: return KeyEvent.KEYCODE_Q;
            case 0x15: return KeyEvent.KEYCODE_R;
            case 0x16: return KeyEvent.KEYCODE_S;
            case 0x17: return KeyEvent.KEYCODE_T;
            case 0x18: return KeyEvent.KEYCODE_U;
            case 0x19: return KeyEvent.KEYCODE_V;
            case 0x1A: return KeyEvent.KEYCODE_W;
            case 0x1B: return KeyEvent.KEYCODE_X;
            case 0x1C: return KeyEvent.KEYCODE_Y;
            case 0x1D: return KeyEvent.KEYCODE_Z;
            case 0x1E: return KeyEvent.KEYCODE_1;
            case 0x1F: return KeyEvent.KEYCODE_2;
            case 0x20: return KeyEvent.KEYCODE_3;
            case 0x21: return KeyEvent.KEYCODE_4;
            case 0x22: return KeyEvent.KEYCODE_5;
            case 0x23: return KeyEvent.KEYCODE_6;
            case 0x24: return KeyEvent.KEYCODE_7;
            case 0x25: return KeyEvent.KEYCODE_8;
            case 0x26: return KeyEvent.KEYCODE_9;
            case 0x27: return KeyEvent.KEYCODE_0;
            case 0x28: return KeyEvent.KEYCODE_ENTER;
            case 0x29: return KeyEvent.KEYCODE_ESCAPE;
            case 0x2A: return KeyEvent.KEYCODE_DEL;
            case 0x2B: return KeyEvent.KEYCODE_TAB;
            case 0x2C: return KeyEvent.KEYCODE_SPACE;
            case 0x2D: return KeyEvent.KEYCODE_MINUS;
            case 0x2E: return KeyEvent.KEYCODE_EQUALS;
            case 0x2F: return KeyEvent.KEYCODE_LEFT_BRACKET;
            case 0x30: return KeyEvent.KEYCODE_RIGHT_BRACKET;
            case 0x31: return KeyEvent.KEYCODE_BACKSLASH;
            case 0x33: return KeyEvent.KEYCODE_SEMICOLON;
            case 0x34: return KeyEvent.KEYCODE_APOSTROPHE;
            case 0x35: return KeyEvent.KEYCODE_GRAVE;
            case 0x36: return KeyEvent.KEYCODE_COMMA;
            case 0x37: return KeyEvent.KEYCODE_PERIOD;
            case 0x38: return KeyEvent.KEYCODE_SLASH;
            case 0x39: return KeyEvent.KEYCODE_CAPS_LOCK;
            case 0x3A: return KeyEvent.KEYCODE_F1;
            case 0x3B: return KeyEvent.KEYCODE_F2;
            case 0x3C: return KeyEvent.KEYCODE_F3;
            case 0x3D: return KeyEvent.KEYCODE_F4;
            case 0x3E: return KeyEvent.KEYCODE_F5;
            case 0x3F: return KeyEvent.KEYCODE_F6;
            case 0x40: return KeyEvent.KEYCODE_F7;
            case 0x41: return KeyEvent.KEYCODE_F8;
            case 0x42: return KeyEvent.KEYCODE_F9;
            case 0x43: return KeyEvent.KEYCODE_F10;
            case 0x44: return KeyEvent.KEYCODE_F11;
            case 0x45: return KeyEvent.KEYCODE_F12;
            case 0x46: return KeyEvent.KEYCODE_SYSRQ;
            case 0x47: return KeyEvent.KEYCODE_SCROLL_LOCK;
            case 0x48: return KeyEvent.KEYCODE_BREAK;
            case 0x49: return KeyEvent.KEYCODE_INSERT;
            case 0x4A: return KeyEvent.KEYCODE_MOVE_HOME;
            case 0x4B: return KeyEvent.KEYCODE_PAGE_UP;
            case 0x4C: return KeyEvent.KEYCODE_FORWARD_DEL;
            case 0x4D: return KeyEvent.KEYCODE_MOVE_END;
            case 0x4E: return KeyEvent.KEYCODE_PAGE_DOWN;
            case 0x4F: return KeyEvent.KEYCODE_DPAD_RIGHT;
            case 0x50: return KeyEvent.KEYCODE_DPAD_LEFT;
            case 0x51: return KeyEvent.KEYCODE_DPAD_DOWN;
            case 0x52: return KeyEvent.KEYCODE_DPAD_UP;
            case 0x53: return KeyEvent.KEYCODE_NUM_LOCK;
            case 0x54: return KeyEvent.KEYCODE_NUMPAD_DIVIDE;
            case 0x55: return KeyEvent.KEYCODE_NUMPAD_MULTIPLY;
            case 0x56: return KeyEvent.KEYCODE_NUMPAD_SUBTRACT;
            case 0x57: return KeyEvent.KEYCODE_NUMPAD_ADD;
            case 0x58: return KeyEvent.KEYCODE_NUMPAD_ENTER;
            case 0x59: return KeyEvent.KEYCODE_NUMPAD_1;
            case 0x5A: return KeyEvent.KEYCODE_NUMPAD_2;
            case 0x5B: return KeyEvent.KEYCODE_NUMPAD_3;
            case 0x5C: return KeyEvent.KEYCODE_NUMPAD_4;
            case 0x5D: return KeyEvent.KEYCODE_NUMPAD_5;
            case 0x5E: return KeyEvent.KEYCODE_NUMPAD_6;
            case 0x5F: return KeyEvent.KEYCODE_NUMPAD_7;
            case 0x60: return KeyEvent.KEYCODE_NUMPAD_8;
            case 0x61: return KeyEvent.KEYCODE_NUMPAD_9;
            case 0x62: return KeyEvent.KEYCODE_NUMPAD_0;
            case 0x63: return KeyEvent.KEYCODE_NUMPAD_DOT;
            case 0x64: return KeyEvent.KEYCODE_BACKSLASH;
            case 0x65: return KeyEvent.KEYCODE_MENU;
            case 0x66: return KeyEvent.KEYCODE_POWER;
            case 0x67: return KeyEvent.KEYCODE_EQUALS;
            case 0x68: return KeyEvent.KEYCODE_F13;
            case 0x69: return KeyEvent.KEYCODE_F14;
            case 0x6A: return KeyEvent.KEYCODE_F15;
            case 0x6B: return KeyEvent.KEYCODE_F16;
            case 0x6C: return KeyEvent.KEYCODE_F17;
            case 0x6D: return KeyEvent.KEYCODE_F18;
            case 0x6E: return KeyEvent.KEYCODE_F19;
            case 0x6F: return KeyEvent.KEYCODE_F20;
            case 0x70: return KeyEvent.KEYCODE_F21;
            case 0x71: return KeyEvent.KEYCODE_F22;
            case 0x72: return KeyEvent.KEYCODE_F23;
            case 0x73: return KeyEvent.KEYCODE_F24;
            case 0x75: return KeyEvent.KEYCODE_HELP;
            case 0xE0: return KeyEvent.KEYCODE_CTRL_LEFT;
            case 0xE1: return KeyEvent.KEYCODE_SHIFT_LEFT;
            case 0xE2: return KeyEvent.KEYCODE_ALT_LEFT;
            case 0xE3: return KeyEvent.KEYCODE_META_LEFT;
            case 0xE4: return KeyEvent.KEYCODE_CTRL_RIGHT;
            case 0xE5: return KeyEvent.KEYCODE_SHIFT_RIGHT;
            case 0xE6: return KeyEvent.KEYCODE_ALT_RIGHT;
            case 0xE7: return KeyEvent.KEYCODE_META_RIGHT;
            default: return 0;
        }
    }
}
