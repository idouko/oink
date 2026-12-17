package com.oink.android;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.view.View;

/** 无障碍模式下绘制在悬浮层上的软件鼠标指针（白色箭头 + 黑色描边）。 */
public class CursorView extends View {
    private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint stroke = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path path = new Path();

    public CursorView(Context context) {
        super(context);
        fill.setColor(Color.WHITE);
        fill.setStyle(Paint.Style.FILL);
        stroke.setColor(Color.BLACK);
        stroke.setStyle(Paint.Style.STROKE);
        stroke.setStrokeWidth(2f * context.getResources().getDisplayMetrics().density);
        setLayerType(LAYER_TYPE_SOFTWARE, null);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        float w = getWidth();
        float h = getHeight();
        path.reset();
        path.moveTo(w * 0.12f, h * 0.06f);
        path.lineTo(w * 0.88f, h * 0.58f);
        path.lineTo(w * 0.52f, h * 0.64f);
        path.lineTo(w * 0.38f, h * 0.96f);
        path.close();
        canvas.drawPath(path, fill);
        canvas.drawPath(path, stroke);
    }
}
