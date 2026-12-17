//! HTML 报告组装：统计摘要、每日平均趋势折线图、耗时散点图、样式化明细表格。
//!
//! 样式沿用 Python 版 `.dataframe` 主题（墨绿表头、斑马纹、超时整行标红），
//! 并修复原版 `to_html(escape=False)` 的注入隐患——所有单元格文本均转义。

use std::collections::BTreeMap;

use chrono::{Local, NaiveDate, NaiveDateTime};

use crate::chart::{day_label, escape_html, scatter_chart, trend_chart};
use crate::model::{AlertRecord, Group, ReportMode, Stats};

const CSS: &str = r#"
body { font-family: 'PingFang SC', 'Hiragino Sans GB', 'Microsoft YaHei', 'SimHei', sans-serif; margin: 0 auto; max-width: 1280px; padding: 24px 16px 60px; color: #222; background: #fff; }
h1 { font-size: 22px; border-bottom: 3px solid #009879; padding-bottom: 10px; }
h2 { font-size: 18px; margin-top: 48px; border-left: 6px solid #009879; padding-left: 10px; }
h3 { font-size: 15px; margin: 24px 0 8px; color: #555; }
p.meta { color: #666; font-size: 13px; }
.chart { text-align: center; margin: 12px 0 24px; }
.note { background: #fff8e1; border-left: 4px solid #f0a020; padding: 8px 12px; font-size: 13px; color: #665; }
.stats-table { border-collapse: collapse; margin: 14px 0 30px; font-size: 13px; min-width: 560px; }
.stats-table th, .stats-table td { border: 1px solid #ddd; padding: 8px 14px; }
.stats-table thead tr { background-color: #009879; color: #fff; }
.stats-table td.num { text-align: right; }
.stats-table tr.over-count td.over-cell { color: #cc0000; font-weight: bold; }
.dataframe { width: 100%; border-collapse: collapse; margin: 25px 0; font-size: 0.9em; font-family: sans-serif; min-width: 400px; box-shadow: 0 0 20px rgba(0, 0, 0, 0.15); overflow-x: auto; }
.dataframe thead tr { background-color: #009879; color: #ffffff; text-align: left; }
.dataframe th, .dataframe td { padding: 12px 15px; }
.dataframe tbody tr { border-bottom: 1px solid #dddddd; }
.dataframe tbody tr:nth-of-type(even) { background-color: #f3f3f3; }
.dataframe tbody tr:last-of-type { border-bottom: 2px solid #009879; }
.dataframe tbody tr:hover { background-color: #e0e0e0; transition: all 0.2s ease; }
.dataframe tr.over td { background-color: #ffcccc !important; color: #cc0000; font-weight: bold; }
.dataframe td.dur { border-left: 4px solid transparent; padding-left: 8px; }
.dataframe tr.over td.dur { border-left-color: #cc0000; }
"#;

/// 组装完整 HTML 报告。
pub fn build_html(records: &[AlertRecord], mode: ReportMode, warnings: &[String]) -> String {
    let primary: Vec<&AlertRecord> = records
        .iter()
        .filter(|r| mode.classify(r.latest_ts) == Group::Primary)
        .collect();
    let secondary: Vec<&AlertRecord> = records
        .iter()
        .filter(|r| mode.classify(r.latest_ts) == Group::Secondary)
        .collect();

    let now = Local::now().format("%Y-%m-%d %H:%M:%S");
    let mut html = String::with_capacity(256 * 1024);

    html.push_str("<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n");
    html.push_str("<title>NGSOC 告警处置耗时分析报告</title>\n<style>");
    html.push_str(CSS);
    html.push_str("</style>\n</head>\n<body>\n");
    html += &format!(
        "<h1>NGSOC 告警处置耗时分析报告</h1>\n<p class=\"meta\">生成时间：{now} ｜ 班次模式：{} ｜ 有效告警：{} 条</p>\n",
        mode_label(mode),
        records.len()
    );

    // 数据过滤警告（无效时间行 / 跳过的坏文件）
    for w in warnings {
        html += &format!("<p class=\"note\">{}</p>\n", escape_html(w));
    }

    // 统计摘要
    html += &stats_table(
        records,
        &primary,
        &secondary,
        mode,
    );

    // 三个分组：趋势图 + 散点图 + 明细表
    let all_refs: Vec<&AlertRecord> = records.iter().collect();
    let sections: [(&str, &str, &[&AlertRecord], &str); 3] = [
        ("全部告警", "", all_refs.as_slice(), "#1f77b4"),          // 蓝
        (mode.primary_label(), mode.primary_range(), &primary, "#2ca02c"),   // 绿
        (mode.secondary_label(), mode.secondary_range(), &secondary, "#9467bd"), // 紫
    ];
    for (title, range, recs, color) in sections {
        let heading = if range.is_empty() {
            title.to_string()
        } else {
            format!("{title}({range})")
        };

        html += &format!("<h2>{}</h2>\n", escape_html(&heading));

        // 每日平均处置耗时趋势图
        let trend = daily_avg(recs);
        let trend_pts: Vec<(String, f64)> = trend
            .iter()
            .map(|(d, v)| (day_label(d.and_hms_opt(0, 0, 0).unwrap()), *v))
            .collect();
        html += "<h3>每日平均处置耗时趋势图（15 分钟阈值线）</h3>\n<div class=\"chart\">\n";
        html += &trend_chart(&heading, &trend_pts, color);
        html += "\n</div>\n";

        // 处置耗时散点图
        let scatter_pts: Vec<(NaiveDateTime, f64)> =
            recs.iter().map(|r| (r.latest_ts, r.duration_minutes)).collect();
        html += "<h3>处置耗时散点图（15 分钟阈值线）</h3>\n<div class=\"chart\">\n";
        html += &scatter_chart(&heading, &scatter_pts, color);
        html += "\n</div>\n";

        // 明细表格
        html += &detail_table(recs);
    }

    html.push_str("</body>\n</html>\n");
    html
}

fn mode_label(mode: ReportMode) -> &'static str {
    match mode {
        ReportMode::DayNight => "白班/夜班 (8:30-20:30 / 20:30-次日8:30)",
        ReportMode::WorkHours => "上班/其余时间 (8:30-17:00 / 其余)",
    }
}

/// 每日平均处置耗时（分钟），按日期升序。
fn daily_avg(records: &[&AlertRecord]) -> Vec<(NaiveDate, f64)> {
    let mut acc: BTreeMap<NaiveDate, (f64, usize)> = BTreeMap::new();
    for r in records {
        let e = acc.entry(r.latest_ts.date()).or_insert((0.0, 0));
        e.0 += r.duration_minutes;
        e.1 += 1;
    }
    acc.into_iter()
        .map(|(d, (sum, n))| (d, sum / n as f64))
        .collect()
}

/// 统计摘要表。
fn stats_table(
    records: &[AlertRecord],
    primary: &[&AlertRecord],
    secondary: &[&AlertRecord],
    mode: ReportMode,
) -> String {
    let rows = [
        ("全部", Stats::of(records.iter())),
        (mode.primary_label(), Stats::of(primary.iter().copied())),
        (mode.secondary_label(), Stats::of(secondary.iter().copied())),
    ];
    let mut s = String::from("<h2>统计摘要</h2>\n<table class=\"stats-table\">\n<thead><tr><th>分组</th><th>有效条数</th><th>平均耗时(分钟)</th><th>最长耗时(分钟)</th><th>超时条数(&gt;15分钟)</th></tr></thead>\n<tbody>\n");
    for (label, st) in rows {
        let (avg, max) = match (st.avg_minutes, st.max_minutes) {
            (Some(a), Some(m)) => (format!("{a:.1}"), format!("{m:.1}")),
            _ => ("-".into(), "-".into()),
        };
        let over_cell = if st.over_count > 0 { " over-cell" } else { "" };
        s += &format!(
            "<tr class=\"{}\"><td>{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num{}\">{}</td></tr>\n",
            if st.over_count > 0 { "over-count" } else { "" },
            label,
            st.count,
            avg,
            max,
            over_cell,
            st.over_count
        );
    }
    s += "</tbody>\n</table>\n";
    s
}

/// 明细表格（超 15 分钟的行整行标红）。
fn detail_table(records: &[&AlertRecord]) -> String {
    if records.is_empty() {
        return "<p class=\"note\">（无数据）</p>\n".into();
    }
    let mut s = String::from("<table class=\"dataframe\">\n<thead><tr><th>告警来源</th><th>设备名称</th><th>组织</th><th>智能研判结论</th><th>告警最新一次时间</th><th>告警名称</th><th>处置耗时</th></tr></thead>\n<tbody>\n");
    for r in records {
        let cls = if r.is_over_threshold() { " class=\"over\"" } else { "" };
        s += &format!(
            "<tr{}><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td class=\"dur\">{:.1} 分钟</td></tr>\n",
            cls,
            esc(&r.source),
            esc(&r.dev_name),
            esc(&r.org),
            esc(&r.triage_result),
            r.latest_ts.format("%Y-%m-%d %H:%M:%S"),
            esc(&r.name),
            r.duration_minutes
        );
    }
    s += "</tbody>\n</table>\n";
    s
}

fn esc(s: &str) -> String {
    escape_html(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn rec(latest: NaiveDateTime, minutes: f64, name: &str) -> AlertRecord {
        AlertRecord {
            source: "SOC平台".into(),
            dev_name: "FW-01<b>".into(),
            org: "总部".into(),
            triage_result: "误报".into(),
            latest_ts: latest,
            name: name.into(),
            duration_minutes: minutes,
        }
    }

    fn t(day: u32, h: u32, m: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2025, 5, day)
            .unwrap()
            .and_hms_opt(h, m, 0)
            .unwrap()
    }

    #[test]
    fn escapes_cells() {
        let recs = vec![rec(t(12, 9, 0), 20.0, "<script>alert(1)</script>")];
        let html = build_html(&recs, ReportMode::DayNight, &[]);
        assert!(!html.contains("<script>alert(1)"), "原始脚本标签未转义");
        assert!(html.contains("&lt;script&gt;"));
    }

    #[test]
    fn highlights_over_threshold_row() {
        // 20 分钟的白班告警在「全部」和「白班」两张表中各出现一次 → 2 处标红
        let recs = vec![rec(t(12, 9, 0), 20.0, "超时告警"), rec(t(12, 10, 0), 5.0, "正常告警")];
        let html = build_html(&recs, ReportMode::DayNight, &[]);
        assert_eq!(html.matches("<tr class=\"over\">").count(), 2);
        assert!(html.contains("20.0 分钟"));
    }

    #[test]
    fn contains_three_sections_and_charts() {
        let recs = vec![rec(t(12, 9, 0), 20.0, "a"), rec(t(12, 23, 0), 3.0, "b")];
        let html = build_html(&recs, ReportMode::DayNight, &[]);
        assert!(html.contains("<h2>全部告警</h2>"));
        assert!(html.contains("<h2>白班时间段(8:30-20:30)</h2>"));
        assert!(html.contains("<h2>夜班时间段(20:30-8:30)</h2>"));
        assert_eq!(html.matches("<svg").count(), 6); // 3 组 × (趋势 + 散点)
        assert!(html.contains("统计摘要"));
        assert!(html.contains("15分钟阈值"));
    }

    #[test]
    fn work_hours_labels() {
        let recs = vec![rec(t(12, 9, 0), 20.0, "a"), rec(t(12, 18, 0), 3.0, "b")];
        let html = build_html(&recs, ReportMode::WorkHours, &[]);
        assert!(html.contains("<h2>上班时间段(8:30-17:00)</h2>"));
        assert!(html.contains("<h2>其余时间段(17:00-次日8:30)</h2>"));
    }

    #[test]
    fn warnings_rendered() {
        let recs = vec![rec(t(12, 9, 0), 20.0, "a")];
        let html = build_html(
            &recs,
            ReportMode::DayNight,
            &["发现 3 条无效时间数据，已自动过滤".to_string()],
        );
        assert!(html.contains("发现 3 条无效时间数据"));
    }

    #[test]
    fn daily_avg_splits_by_day() {
        let recs = vec![
            rec(t(12, 9, 0), 10.0, "a"),
            rec(t(12, 10, 0), 20.0, "b"),
            rec(t(13, 9, 0), 30.0, "c"),
        ];
        let refs: Vec<&AlertRecord> = recs.iter().collect();
        let avg = daily_avg(&refs);
        assert_eq!(avg.len(), 2);
        assert!((avg[0].1 - 15.0).abs() < 1e-9);
        assert!((avg[1].1 - 30.0).abs() < 1e-9);
    }
}
