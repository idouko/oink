package com.oink.android;

import android.app.Activity;
import android.content.SharedPreferences;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;

public class OinkPairingActivity extends Activity {
    private static final String CONTROL_ADDR = "127.0.0.1";
    private static final int CONTROL_PORT = 47830;

    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final Map<String, String> pairingCodes = new HashMap<>();
    private final Set<String> codeRequested = new HashSet<>();

    private LinearLayout nearbyList;
    private LinearLayout requestList;
    private LinearLayout sessionList;
    private View requestCard;
    private View sessionCard;
    private View codeCard;
    private TextView statusView;
    private EditText codeInput;

    private String token = "";
    private String activeSessionId = "";
    private String activeRevision = "";
    private int activeAttempt = 0;
    private boolean actionInFlight = false;
    private String lastRenderKey = "";

    private ScheduledExecutorService executor;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        setContentView(R.layout.activity_pairing);
        SharedPreferences prefs = getSharedPreferences("oink", MODE_PRIVATE);
        token = MainActivity.sanitize(prefs.getString("token", ""));

        nearbyList = findViewById(R.id.nearbyList);
        requestList = findViewById(R.id.requestList);
        sessionList = findViewById(R.id.sessionList);
        requestCard = findViewById(R.id.requestCard);
        sessionCard = findViewById(R.id.sessionCard);
        codeCard = findViewById(R.id.codeCard);
        statusView = findViewById(R.id.pairingStatus);
        codeInput = findViewById(R.id.codeInput);

        findViewById(R.id.backButton).setOnClickListener(v -> finish());
        findViewById(R.id.refreshButton).setOnClickListener(v -> refreshNearby());
        findViewById(R.id.submitCodeButton).setOnClickListener(v -> submitCode());
    }

    @Override
    protected void onResume() {
        super.onResume();
        lastRenderKey = "";
        executor = Executors.newSingleThreadScheduledExecutor();
        executor.scheduleWithFixedDelay(this::pollOnce, 0, 1000, TimeUnit.MILLISECONDS);
        refreshNearby();
    }

    @Override
    protected void onPause() {
        super.onPause();
        if (executor != null) {
            executor.shutdownNow();
            executor = null;
        }
    }

    private JSONObject api(JSONObject request) throws Exception {
        try (Socket socket = new Socket()) {
            socket.connect(new InetSocketAddress(CONTROL_ADDR, CONTROL_PORT), 1200);
            socket.setSoTimeout(2500);
            BufferedReader in = new BufferedReader(
                    new InputStreamReader(socket.getInputStream(), StandardCharsets.UTF_8));
            BufferedWriter out = new BufferedWriter(
                    new OutputStreamWriter(socket.getOutputStream(), StandardCharsets.UTF_8));
            JSONObject hello = new JSONObject();
            hello.put("token", token);
            out.write(hello.toString());
            out.write('\n');
            out.flush();
            String authLine = in.readLine();
            if (authLine == null) {
                throw new Exception("节点没有响应");
            }
            JSONObject auth = new JSONObject(authLine);
            if (!auth.optBoolean("ok", false)) {
                throw new Exception("控制鉴权失败：" + auth.optString("error"));
            }
            out.write(request.toString());
            out.write('\n');
            out.flush();
            String line = in.readLine();
            if (line == null) {
                throw new Exception("节点关闭了连接");
            }
            JSONObject reply = new JSONObject(line);
            if (!reply.optBoolean("ok", false)) {
                throw new Exception("节点返回错误：" + reply.opt("error"));
            }
            return reply;
        }
    }

    private void refreshNearby() {
        if (executor == null) {
            return;
        }
        executor.execute(() -> {
            try {
                JSONObject request = new JSONObject();
                request.put("method", "refresh_nearby");
                request.put("params", new JSONObject().put("operation_id", UUID.randomUUID().toString()));
                api(request);
                pollOnce();
            } catch (Exception e) {
                showError(e);
            }
        });
    }

    private void pollOnce() {
        try {
            JSONObject nearby = api(new JSONObject().put("method", "nearby"));
            JSONObject pairings = api(new JSONObject().put("method", "pairings"));
            JSONObject nearbyReply = nearby.optJSONObject("reply");
            JSONObject pairingReply = pairings.optJSONObject("reply");
            if (nearbyReply == null || pairingReply == null) {
                throw new Exception("节点返回格式异常");
            }
            mainHandler.post(() -> render(nearbyReply, pairingReply));
        } catch (Exception e) {
            showError(e);
        }
    }

    private void showError(Exception e) {
        mainHandler.post(() -> {
            statusView.setText("未连接到原生节点");
            statusView.setTextColor(getColor(R.color.oink_error));
        });
    }

    private void render(JSONObject nearby, JSONObject pairings) {
        JSONArray rows = nearby.optJSONArray("rows");
        JSONArray requests = pairings.optJSONArray("requests");
        JSONArray sessions = pairings.optJSONArray("sessions");
        String key = String.valueOf(rows) + "|" + String.valueOf(requests) + "|"
                + String.valueOf(sessions) + "|" + pairingCodes + "|" + activeSessionId;
        statusView.setText("已连接 · Mac 版 Oink 可发现本机");
        statusView.setTextColor(getColor(R.color.oink_success));
        requestCard.setVisibility(requests != null && requests.length() > 0 ? View.VISIBLE : View.GONE);
        sessionCard.setVisibility(sessions != null && sessions.length() > 0 ? View.VISIBLE : View.GONE);
        if (key.equals(lastRenderKey)) {
            return;
        }
        lastRenderKey = key;

        renderNearby(rows);
        renderRequests(requests);
        renderSessions(sessions);
    }

    private void renderNearby(JSONArray rows) {
        nearbyList.removeAllViews();
        if (rows == null || rows.length() == 0) {
            addEmpty(nearbyList, "未发现附近设备");
            return;
        }
        LayoutInflater inflater = LayoutInflater.from(this);
        for (int i = 0; i < rows.length(); i++) {
            JSONObject row = rows.optJSONObject(i);
            if (row == null) {
                continue;
            }
            String device = row.optString("device");
            String name = row.optString("name", "(未知设备)");
            String os = row.optString("os", "");
            boolean reachable = row.optBoolean("reachable", true);
            boolean compatible = row.optBoolean("compatible", true);
            String address = row.optString("selected", "");
            View item = inflater.inflate(R.layout.item_nearby, nearbyList, false);
            TextView nameView = item.findViewById(R.id.deviceName);
            TextView detailView = item.findViewById(R.id.deviceDetail);
            StringBuilder detail = new StringBuilder(os);
            if (!address.isEmpty() && !"null".equals(address)) {
                if (detail.length() > 0) {
                    detail.append(" · ");
                }
                detail.append(address);
            }
            if (!reachable) {
                detail.append(detail.length() > 0 ? " · 不可达" : "不可达");
            }
            if (!compatible) {
                detail.append(detail.length() > 0 ? " · 不兼容" : "不兼容");
            }
            nameView.setText(name);
            detailView.setText(detail);
            detailView.setVisibility(detail.length() == 0 ? View.GONE : View.VISIBLE);
            Button pair = item.findViewById(R.id.pairButton);
            boolean available = !actionInFlight && reachable && compatible;
            pair.setText(reachable && compatible ? "配对" : "不可用");
            pair.setEnabled(available);
            pair.setOnClickListener(v -> startPairing(device, name));
            nearbyList.addView(item);
        }
    }

    private void startPairing(String device, String name) {
        if (device.isEmpty()) {
            return;
        }
        try {
            JSONObject params = new JSONObject();
            params.put("operation_id", UUID.randomUUID().toString());
            params.put("target", new JSONObject()
                    .put("type", "nearby_device")
                    .put("device", device));
            JSONObject request = new JSONObject()
                    .put("method", "start_pairing")
                    .put("params", params);
            runAction("已向 " + name + " 发起配对", request);
        } catch (Exception e) {
            Toast.makeText(this, "请求构造失败：" + e.getMessage(), Toast.LENGTH_SHORT).show();
        }
    }

    private void renderRequests(JSONArray requests) {
        requestList.removeAllViews();
        if (requests == null || requests.length() == 0) {
            return;
        }
        LayoutInflater inflater = LayoutInflater.from(this);
        for (int i = 0; i < requests.length(); i++) {
            JSONObject request = requests.optJSONObject(i);
            if (request == null) {
                continue;
            }
            String id = request.optString("id");
            String revision = request.optString("revision");
            JSONObject peer = request.optJSONObject("peer");
            String name = peer == null ? "未知设备" : peer.optString("name", "未知设备");
            String os = peer == null ? "" : peer.optString("os", "");
            View item = inflater.inflate(R.layout.item_request, requestList, false);
            TextView title = item.findViewById(R.id.requestTitle);
            TextView detail = item.findViewById(R.id.requestDetail);
            title.setText("来自 " + name + " 的配对请求");
            detail.setText(os);
            detail.setVisibility(os.isEmpty() ? View.GONE : View.VISIBLE);
            Button accept = item.findViewById(R.id.acceptButton);
            accept.setEnabled(!actionInFlight);
            accept.setOnClickListener(v -> {
                try {
                    JSONObject params = new JSONObject()
                            .put("pair_id", id)
                            .put("expected_revision", revision);
                    runAction("已接受配对请求", new JSONObject()
                            .put("method", "accept_pairing")
                            .put("params", params));
                } catch (Exception e) {
                    showToast("操作失败：" + e.getMessage());
                }
            });
            Button decline = item.findViewById(R.id.declineButton);
            decline.setEnabled(!actionInFlight);
            decline.setOnClickListener(v -> {
                try {
                    JSONObject params = new JSONObject()
                            .put("pair_id", id)
                            .put("expected_revision", revision);
                    runAction("已拒绝配对请求", new JSONObject()
                            .put("method", "decline_pairing")
                            .put("params", params));
                } catch (Exception e) {
                    showToast("操作失败：" + e.getMessage());
                }
            });
            requestList.addView(item);
        }
    }

    private void renderSessions(JSONArray sessions) {
        sessionList.removeAllViews();
        boolean activeFound = false;
        String firstId = "";
        String firstRevision = "";
        int firstAttempt = 0;
        if (sessions != null) {
            for (int i = 0; i < sessions.length(); i++) {
                JSONObject session = sessions.optJSONObject(i);
                if (session == null) {
                    continue;
                }
                String direction = session.optString("direction");
                int phase = session.optInt("phase", -1);
                if (!"incoming".equals(direction) || phase != 2) {
                    continue;
                }
                String id = session.optString("id");
                String revision = session.optString("revision");
                int attempt = 4 - session.optInt("attempts_left", 4);
                if (firstId.isEmpty()) {
                    firstId = id;
                    firstRevision = revision;
                    firstAttempt = attempt;
                }
                if (id.equals(activeSessionId)) {
                    activeFound = true;
                    activeRevision = revision;
                    activeAttempt = attempt;
                }
            }
        }
        if (!activeFound) {
            activeSessionId = firstId;
            activeRevision = firstRevision;
            activeAttempt = firstAttempt;
        }
        codeCard.setVisibility(activeSessionId.isEmpty() ? View.GONE : View.VISIBLE);

        if (sessions == null || sessions.length() == 0) {
            return;
        }
        LayoutInflater inflater = LayoutInflater.from(this);
        for (int i = 0; i < sessions.length(); i++) {
            JSONObject session = sessions.optJSONObject(i);
            if (session == null) {
                continue;
            }
            String id = session.optString("id");
            String direction = session.optString("direction");
            boolean incoming = "incoming".equals(direction);
            int phase = session.optInt("phase", -1);
            JSONObject peer = session.optJSONObject("peer");
            JSONObject verified = peer == null ? null : peer.optJSONObject("verified");
            String name = verified == null ? "未知设备" : verified.optString("name", "未知设备");
            boolean terminal = !session.isNull("terminal");

            View item = inflater.inflate(R.layout.item_session, sessionList, false);
            TextView title = item.findViewById(R.id.sessionTitle);
            TextView detail = item.findViewById(R.id.sessionDetail);
            TextView codeView = item.findViewById(R.id.sessionCode);
            Button cancel = item.findViewById(R.id.cancelButton);

            title.setText(incoming ? (name + " 请求配对") : ("正在与 " + name + " 配对"));
            String status;
            if (terminal) {
                status = "配对未完成，请重试";
            } else if (incoming && phase == 2) {
                status = id.equals(activeSessionId) ? "在下方输入配对码" : "点按此会话输入配对码";
            } else if (!incoming && phase == 1) {
                status = "等待对方输入配对码";
            } else if (phase == 0) {
                status = "等待确认…";
            } else if (phase == 1) {
                status = "正在建立连接…";
            } else if (phase < 6) {
                status = "正在验证…";
            } else {
                status = "正在完成配对…";
            }
            detail.setText(status);

            if (!incoming && phase == 1 && !terminal) {
                codeView.setVisibility(View.VISIBLE);
                String code = pairingCodes.get(id);
                if (code == null || code.isEmpty()) {
                    codeView.setText("······");
                    requestCode(id);
                } else {
                    codeView.setText(code);
                }
            } else {
                codeView.setVisibility(View.GONE);
            }

            if (incoming && phase == 2 && !terminal) {
                item.setClickable(true);
                item.setOnClickListener(v -> {
                    activeSessionId = id;
                    activeRevision = session.optString("revision");
                    activeAttempt = 4 - session.optInt("attempts_left", 4);
                    lastRenderKey = "";
                    codeInput.requestFocus();
                });
            }

            if (!terminal && phase >= 0 && phase < 7) {
                cancel.setVisibility(View.VISIBLE);
                cancel.setEnabled(!actionInFlight);
                cancel.setOnClickListener(v -> {
                    try {
                        JSONObject params = new JSONObject()
                                .put("pair_id", id)
                                .put("expected_revision", session.optString("revision"));
                        runAction("已取消配对", new JSONObject()
                                .put("method", "cancel_pairing")
                                .put("params", params));
                    } catch (Exception e) {
                        showToast("操作失败：" + e.getMessage());
                    }
                });
            } else {
                cancel.setVisibility(View.GONE);
            }
            sessionList.addView(item);
        }
    }

    private void requestCode(String id) {
        if (codeRequested.contains(id)) {
            return;
        }
        codeRequested.add(id);
        executor.execute(() -> {
            try {
                JSONObject reply = api(new JSONObject()
                        .put("method", "pairing_code")
                        .put("params", new JSONObject().put("pair_id", id)));
                JSONObject codeView = reply.optJSONObject("reply");
                if (codeView != null) {
                    String code = codeView.optString("six_digits", "");
                    mainHandler.post(() -> {
                        pairingCodes.put(id, code);
                        lastRenderKey = "";
                    });
                }
            } catch (Exception e) {
                codeRequested.remove(id);
            }
        });
    }

    private void submitCode() {
        String code = codeInput.getText().toString().trim();
        if (!code.matches("\\d{6}")) {
            showToast("请输入 6 位配对码");
            return;
        }
        if (activeSessionId.isEmpty()) {
            showToast("请先选择配对会话");
            return;
        }
        try {
            JSONObject params = new JSONObject()
                    .put("pair_id", activeSessionId)
                    .put("expected_revision", activeRevision)
                    .put("attempt", activeAttempt)
                    .put("code", code);
            runAction("已提交配对码", new JSONObject()
                    .put("method", "submit_pairing_code")
                    .put("params", params));
        } catch (Exception e) {
            showToast("操作失败：" + e.getMessage());
        }
    }

    private void runAction(String successMessage, JSONObject request) {
        if (actionInFlight) {
            return;
        }
        actionInFlight = true;
        executor.execute(() -> {
            try {
                api(request);
                mainHandler.post(() -> {
                    showToast(successMessage);
                    lastRenderKey = "";
                });
            } catch (Exception e) {
                showToast("操作失败：" + e.getMessage());
            } finally {
                mainHandler.post(() -> actionInFlight = false);
            }
        });
    }

    private void addEmpty(LinearLayout container, String text) {
        TextView empty = new TextView(this);
        empty.setText(text);
        empty.setTextSize(13);
        empty.setTextColor(getColor(R.color.oink_muted));
        empty.setPadding(dp(4), dp(8), dp(4), dp(4));
        container.addView(empty);
    }

    private void showToast(String message) {
        mainHandler.post(() -> Toast.makeText(this, message, Toast.LENGTH_SHORT).show());
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }
}
