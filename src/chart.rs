//! 内嵌 SVG 图表：每日平均耗时折线图与耗时散点图，均含 15 分钟阈值线。
//!
//! 图表以 SVG 文本内嵌到 HTML 中，由浏览器负责渲染（含中文字体），因此无需在
//! Rust 侧处理 matplotlib 式的字体嵌入问题，且矢量显示更清晰。

use chrono::NaiveDateTime;

use crate::model::{weekday_cn, THRESHOLD_MINUTES};

// 画布与边距（像素，SVG viewBox 坐标）
const W: f64 = 960.0;
const H: f64 = 430.0;
const MARGIN_L: f64 = 74.0;
const MARGIN_R: f64 = 30.0;
const MARGIN_T: f64 = 56.0;
const MARGIN_B: f64 = 96.0;

const PLOT_W: f64 = W - MARGIN_L - MARGIN_R;
const PLOT_H: f64 = H - MARGIN_T - MARGIN_B;

/// HTML/SVG 文本转义。
pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&#39;")
        .replace('"', "&quot;")
}

/// 折线图 x 轴标签：`2025-05-12 周一`。
pub fn day_label(t: NaiveDateTime) -> String {
    format!("{} {}", t.date().format("%Y-%m-%d"), weekday_cn(t))
}

/// 折线趋势图：`points` 为 (x 轴标签, 分钟数) 序列，已按时间排序。
pub fn trend_chart(title: &str, points: &[(String, f64)], color: &str) -> String {
    if points.is_empty() {
        return empty_chart(title);
    }
    let values: Vec<f64> = points.iter().map(|(_, v)| *v).collect();
    let (y_min, y_max) = value_range(&values);
    let (ticks, _step) = y_ticks(y_min, y_max);

    let n = points.len();
    let x = |i: usize| -> f64 {
        if n == 1 {
            MARGIN_L + PLOT_W / 2.0
        } else {
            MARGIN_L + (i as f64 / (n - 1) as f64) * PLOT_W
        }
    };
    let y = |v: f64| -> f64 { MARGIN_T + (y_max - v) / (y_max - y_min) * PLOT_H };

    let mut s = svg_head(title);
    s += &y_grid(&ticks, &y);

    // 阈值线（15 分钟）
    s += &threshold_line(y(THRESHOLD_MINUTES));
    // 坐标轴
    s += &axis_lines();

    // 折线
    let path = points
        .iter()
        .enumerate()
        .map(|(i, (_, v))| format!("{:.1},{:.1}", x(i), y(*v)))
        .collect::<Vec<_>>()
        .join(" L ");
    s += &format!("<path d='M {path}' fill='none' stroke='{color}' stroke-width='2'/>\n");

    // 数据点与 x 轴标签
    let label_step = n.div_ceil(12); // 最多约 12 个标签
    for (i, (label, v)) in points.iter().enumerate() {
        let (px, py) = (x(i), y(*v));
        s += &format!(
            "<circle cx='{px:.1}' cy='{py:.1}' r='4' fill='{color}'><title>{}：{} 分钟</title></circle>\n",
            escape_html(label),
            fmt_num(*v)
        );
        if i % label_step == 0 {
            let ty = H - MARGIN_B + 24.0;
            s += &format!(
                "<text x='{px:.1}' y='{ty:.1}' text-anchor='end' font-size='12' fill='#555' transform='rotate(-38 {px:.1} {ty:.1})'>{}</text>\n",
                escape_html(label)
            );
        }
    }

    s += "</svg>";
    s
}

/// 散点图：`points` 为 (时间, 分钟数) 序列。
pub fn scatter_chart(title: &str, points: &[(NaiveDateTime, f64)], color: &str) -> String {
    if points.is_empty() {
        return empty_chart(title);
    }
    let values: Vec<f64> = points.iter().map(|(_, v)| *v).collect();
    let (y_min, y_max) = value_range(&values);
    let (ticks, _step) = y_ticks(y_min, y_max);

    let t0 = points.iter().map(|(t, _)| *t).min().unwrap();
    let t1 = points.iter().map(|(t, _)| *t).max().unwrap();
    // 时间跨度不足时左右各扩 1 小时，避免单点/同刻无法定位
    let (x0, x1) = if t1 - t0 < chrono::Duration::minutes(1) {
        (
            t0 - chrono::Duration::hours(1),
            t1 + chrono::Duration::hours(1),
        )
    } else {
        (t0, t1)
    };
    let span = (x1 - x0).num_seconds() as f64;
    let x =
        |t: NaiveDateTime| -> f64 { MARGIN_L + ((t - x0).num_seconds() as f64 / span) * PLOT_W };
    let y = |v: f64| -> f64 { MARGIN_T + (y_max - v) / (y_max - y_min) * PLOT_H };

    let mut s = svg_head(title);
    s += &y_grid(&ticks, &y);

    // X 轴时间刻度（6 个）
    for k in 0..=5u64 {
        let t = x0 + chrono::Duration::seconds((span * k as f64 / 5.0) as i64);
        let tx = x(t);
        let ty = H - MARGIN_B + 24.0;
        s += &format!(
            "<text x='{tx:.1}' y='{ty:.1}' text-anchor='end' font-size='12' fill='#555' transform='rotate(-38 {tx:.1} {ty:.1})'>{}</text>\n",
            t.format("%m-%d %H:%M")
        );
    }

    // 阈值线（15 分钟）
    s += &threshold_line(y(THRESHOLD_MINUTES));
    // 坐标轴
    s += &axis_lines();

    // 散点：少量点时带悬停提示；点数多时切紧凑模式（无 <title>、统一 <g> 填充），
    // 避免数万级告警时报告体积失控、浏览器渲染卡顿
    const COMPACT_ABOVE: usize = 2000;
    if points.len() <= COMPACT_ABOVE {
        for (t, v) in points {
            let (px, py) = (x(*t), y(*v));
            let over = if *v > THRESHOLD_MINUTES { "超时" } else { "正常" };
            s += &format!(
                "<circle cx='{px:.1}' cy='{py:.1}' r='3.5' fill='{color}' fill-opacity='0.75'><title>{} ｜ 处置耗时：{} 分钟（{}）</title></circle>\n",
                t.format("%Y-%m-%d %H:%M:%S"),
                fmt_num(*v),
                over
            );
        }
    } else {
        s += &format!("<g fill='{color}' fill-opacity='0.7'>");
        let mut circles = String::with_capacity(points.len() * 48);
        for (t, v) in points {
            let (px, py) = (x(*t), y(*v));
            circles += &format!("<circle cx='{px:.1}' cy='{py:.1}' r='2.5'/>");
        }
        s += &circles;
        s += "</g>";
    }

    s += "</svg>";
    s
}

// ---------- 公共小部件 ----------

fn svg_head(title: &str) -> String {
    format!(
        "<svg viewBox='0 0 {W} {H}' xmlns='http://www.w3.org/2000/svg' style='max-width:100%;height:auto'>\
<style>text{{font-family:'PingFang SC','Hiragino Sans GB','Microsoft YaHei','SimHei',sans-serif}}</style>\
<text x='{}' y='26' text-anchor='middle' font-size='17' font-weight='bold' fill='#333'>{}</text>\n",
        W / 2.0,
        escape_html(title)
    )
}

fn empty_chart(title: &str) -> String {
    format!(
        "{}<text x='{}' y='{:.1}' text-anchor='middle' font-size='15' fill='#999'>无数据</text></svg>",
        svg_head(title),
        W / 2.0,
        MARGIN_T + PLOT_H / 2.0
    )
}

fn axis_lines() -> String {
    format!(
        "<line x1='{MARGIN_L}' y1='{MARGIN_T}' x2='{MARGIN_L}' y2='{:.1}' stroke='#333' stroke-width='1.5'/>\
<line x1='{MARGIN_L}' y1='{:.1}' x2='{:.1}' y2='{:.1}' stroke='#333' stroke-width='1.5'/>\n",
        H - MARGIN_B,
        H - MARGIN_B,
        W - MARGIN_R,
        H - MARGIN_B
    )
}

fn threshold_line(ty: f64) -> String {
    format!(
        "<line x1='{MARGIN_L}' y1='{ty:.1}' x2='{}' y2='{ty:.1}' stroke='red' stroke-width='1.2' stroke-dasharray='6,4'/>\
<text x='{}' y='{:.1}' font-size='12' fill='red'>15分钟阈值</text>\n",
        W - MARGIN_R,
        MARGIN_L + 6.0,
        ty - 5.0
    )
}

fn y_grid(ticks: &[f64], y: &dyn Fn(f64) -> f64) -> String {
    let mut s = String::new();
    for tv in ticks {
        let ty = y(*tv);
        s += &format!(
            "<line x1='{MARGIN_L}' y1='{ty:.1}' x2='{}' y2='{ty:.1}' stroke='#dddddd' stroke-width='1'/>\n",
            W - MARGIN_R
        );
        s += &format!(
            "<text x='{}' y='{:.1}' text-anchor='end' font-size='13' fill='#555'>{}</text>\n",
            MARGIN_L - 8.0,
            ty + 4.0,
            fmt_num(*tv)
        );
    }
    s
}

/// Y 轴范围：下界到 0（含负值则到最小值），上界留 12% 余量并至少覆盖阈值。
fn value_range(values: &[f64]) -> (f64, f64) {
    let vmin = values.iter().cloned().fold(f64::INFINITY, f64::min);
    let vmax = values
        .iter()
        .cloned()
        .fold(f64::NEG_INFINITY, f64::max)
        .max(THRESHOLD_MINUTES);
    let y_min = vmin.min(0.0);
    let mut y_max = vmax * 1.12 + 0.5;
    if (y_max - y_min).abs() < 1e-9 {
        y_max = y_min + 1.0;
    }
    (y_min, y_max)
}

/// 生成 y 轴刻度值与步长。
fn y_ticks(y_min: f64, y_max: f64) -> (Vec<f64>, f64) {
    let step = nice_step(y_max - y_min, 5);
    let mut v = (y_min / step).ceil() * step;
    let mut ticks = Vec::new();
    while v <= y_max + 1e-9 {
        ticks.push(v);
        v += step;
    }
    (ticks, step)
}

/// 1/2/5 阶梯的漂亮步长。
fn nice_step(range: f64, ticks: usize) -> f64 {
    if range <= 0.0 {
        return 1.0;
    }
    let raw = range / ticks.max(1) as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let r = raw / mag;
    let n = if r <= 1.0 {
        1.0
    } else if r <= 2.0 {
        2.0
    } else if r <= 2.5 {
        2.5
    } else if r <= 5.0 {
        5.0
    } else {
        10.0
    };
    n * mag
}

fn fmt_num(v: f64) -> String {
    let v = if v.abs() < 1e-9 { 0.0 } else { v }; // 避免 -0.0
    format!("{v:.1}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn t(h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2025, 5, 12)
            .unwrap()
            .and_hms_opt(h, 0, 0)
            .unwrap()
    }

    #[test]
    fn trend_chart_contains_threshold_and_points() {
        let pts = vec![
            ("2025-05-12 周一".to_string(), 10.0),
            ("2025-05-13 周二".to_string(), 18.5),
        ];
        let svg = trend_chart("测试趋势", &pts, "#1f77b4");
        assert!(svg.starts_with("<svg"));
        assert!(svg.contains("15分钟阈值"));
        assert_eq!(svg.matches("<circle").count(), 2);
    }

    #[test]
    fn empty_chart_renders_placeholder() {
        assert!(trend_chart("空", &[], "#1f77b4").contains("无数据"));
        assert!(scatter_chart("空散点", &[], "#9467bd").contains("无数据"));
    }

    #[test]
    fn chart_title_escaped() {
        let svg = trend_chart("趋势<b>", &[("a".into(), 1.0)], "#1f77b4");
        assert!(svg.contains("趋势&lt;b&gt;"));
    }

    #[test]
    fn scatter_chart_points_and_escaping() {
        let pts = vec![(t(9), 12.0), (t(15), 30.0)];
        let svg = scatter_chart("散点", &pts, "#2ca02c");
        assert_eq!(svg.matches("<circle").count(), 2);
        assert!(svg.contains("处置耗时"));
        // escape_html 对标题与属性文本生效
        assert_eq!(escape_html("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&#39;");
    }

    #[test]
    fn scatter_compact_mode_drops_tooltips() {
        let pts: Vec<(NaiveDateTime, f64)> = (0..2501)
            .map(|i| (t(9) + chrono::Duration::seconds(i * 10), (i % 40) as f64))
            .collect();
        let svg = scatter_chart("大批量散点", &pts, "#9467bd");
        assert!(!svg.contains("<title>"), "紧凑模式不应有 tooltip");
        assert_eq!(svg.matches("<circle").count(), 2501);
    }

    #[test]
    fn nice_step_values() {
        assert!((nice_step(1.0, 5) - 0.2).abs() < 1e-9);
        assert!((nice_step(4.0, 5) - 1.0).abs() < 1e-9);
        assert!((nice_step(12.0, 5) - 2.5).abs() < 1e-9);
        assert!((nice_step(100.0, 5) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn day_label_has_weekday() {
        assert!(day_label(t(9)).ends_with("周一"));
    }
}
