//! NGSOC/AISOC 平台 API 客户端（对齐 AutoAlarmAnalyzer-Go 的 internal/aisoc）。
//!
//! 已验证的接口链路：
//! - `GET  /api/v1/login/check`                     鉴权校验（返回用户名）
//! - `POST /api/v1/alarms/senior-search-data`       告警检索（envelope `{errCode, errMsg, data:{data, total}}`，自动翻页）
//!
//! 鉴权：请求头 `ngsoc-access-token`（平台 API 管理页生成的长期授权码；
//! 浏览器 Cookie 里的同名值是会话令牌，会过期，不作输入）。
//! 传输层：内网自签证书不校验、不走系统代理、强制 HTTP/1.1（对齐老网关行为）。

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use chrono::{Local, NaiveDateTime};
use serde_json::{json, Value};

use crate::model::AlertRecord;

/// disposeState 中文状态名 → 代码（对齐 Go 版映射）。
pub fn dispose_state_code(name: &str) -> Option<String> {
    match name.trim() {
        "待处置" => Some("1".into()),
        "处置中" => Some("2".into()),
        "不处置" => Some("3".into()),
        "误报" => Some("4".into()),
        "已处置" => Some("5".into()),
        "1" | "2" | "3" | "4" | "5" => Some(name.trim().to_string()),
        _ => None,
    }
}

/// 把用户填写的登录地址规整为平台 Base URL（对齐 Go 版 config.PlatformBase）：
/// 缺协议补 https://，去掉路径部分（如 `/login`），去尾部斜杠。
pub fn normalize_base(url: &str) -> String {
    let mut u = url.trim().to_string();
    if u.is_empty() {
        return String::new();
    }
    if !u.contains("://") {
        u = format!("https://{u}");
    }
    let parts: Vec<&str> = u.split('/').collect();
    let kept = if parts.len() > 3 { &parts[..3] } else { &parts[..] };
    kept.join("/").trim_end_matches('/').to_string()
}

/// 配置持久化：`~/.config/ngsoc-report/config.json`（地址 + 授权码，权限 0600）。
#[derive(Clone, Debug, Default)]
pub struct SavedConfig {
    pub aisoc_url: String,
    pub token: String,
}

pub fn config_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let mut p = PathBuf::from(home);
    p.push(".config");
    p.push("ngsoc-report");
    std::fs::create_dir_all(&p).ok()?;
    p.push("config.json");
    Some(p)
}

pub fn load_config() -> SavedConfig {
    let Some(path) = config_path() else {
        return SavedConfig::default();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return SavedConfig::default();
    };
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    SavedConfig {
        aisoc_url: v["aisoc_url"].as_str().unwrap_or("").to_string(),
        token: v["token"].as_str().unwrap_or("").to_string(),
    }
}

pub fn save_config(cfg: &SavedConfig) -> Result<()> {
    let Some(path) = config_path() else {
        bail!("无法定位用户配置目录（HOME 未设置）");
    };
    let text = serde_json::to_string_pretty(&json!({
        "aisoc_url": cfg.aisoc_url,
        "token": cfg.token,
    }))?;
    std::fs::write(&path, text).with_context(|| format!("写入配置失败: {}", path.display()))?;
    // 授权码是凭据，收紧文件权限（仅类 Unix 平台有意义）
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// NGSOC 平台客户端（API 授权码直连）。
pub struct Client {
    base: String,
    token: String,
    http: reqwest::blocking::Client,
}

impl Client {
    pub fn new(base_url: &str, token: &str) -> Result<Client> {
        let base = normalize_base(base_url);
        if base.is_empty() {
            bail!("NGSOC 登录地址不能为空");
        }
        let token = token.trim().to_string();
        if token.is_empty() {
            bail!("API 授权码不能为空（平台「API 管理」页生成的长期授权码）");
        }
        let http = reqwest::blocking::Client::builder()
            .danger_accept_invalid_certs(true) // 内网自签证书
            .no_proxy() // 内网直连
            .http1_only() // 老网关 h2 兼容问题，强制 HTTP/1.1
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()
            .context("初始化 HTTP 客户端失败")?;
        Ok(Client { base, token, http })
    }

    fn get(&self, path: &str, query: &str) -> reqwest::Result<reqwest::blocking::Response> {
        let url = format!("{}{}{}", self.base, path, query);
        self.http
            .get(&url)
            .header("accept", "application/json")
            .header("ngsoc-access-token", &self.token)
            .send()
    }

    fn post_json(&self, path: &str, payload: &Value) -> reqwest::Result<reqwest::blocking::Response> {
        let url = format!("{}{}", self.base, path);
        self.http
            .post(&url)
            .header("accept", "application/json")
            .header("content-type", "application/json")
            .header("ngsoc-access-token", &self.token)
            .json(payload)
            .send()
    }

    /// 网络失败重试节奏（秒），对齐 Go 版的快速节奏。
    const RETRY_WAITS: [u64; 3] = [2, 5, 10];

    /// 发送请求并解析 envelope，网络错误按节奏重试；401/403、errCode≠0 视为致命错误。
    fn do_json(&self, method: Method, path: &str, query: &str, payload: &Value) -> Result<Value> {
        let mut last_err: Option<String> = None;
        for attempt in 0..=Self::RETRY_WAITS.len() {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(Self::RETRY_WAITS[attempt - 1]));
            }
            let sent = match method {
                Method::Get => self.get(path, query),
                Method::Post => self.post_json(path, payload),
            };
            let resp = match sent {
                Ok(r) => r,
                Err(e) => {
                    last_err = Some(format!("{e}"));
                    continue;
                }
            };
            let status = resp.status();
            if status.as_u16() == 401 || status.as_u16() == 403 {
                return Err(anyhow!(
                    "鉴权失败（HTTP {}）：授权码无效或已失效。请使用平台「API 管理」页生成的长期授权码，\
                     而不是浏览器 Cookie 里的会话令牌。",
                    status.as_u16()
                ));
            }
            let data: Value = match resp.json() {
                Ok(v) => v,
                Err(e) => {
                    last_err = Some(format!("响应解析失败: {e}"));
                    continue;
                }
            };
            let err_code = match &data["errCode"] {
                Value::Number(n) => n.as_i64().unwrap_or(-1),
                Value::String(s) => s.trim().parse::<i64>().unwrap_or(-1),
                _ => -1,
            };
            if err_code != 0 {
                return Err(anyhow!(
                    "接口返回错误 errCode={} {} ({})",
                    err_code,
                    data["errMsg"].as_str().unwrap_or(""),
                    path
                ));
            }
            return Ok(data["data"].clone());
        }
        Err(anyhow!(
            "请求失败（已重试 {} 次）：{}{}：{}",
            Self::RETRY_WAITS.len(),
            self.base,
            path,
            last_err.unwrap_or_default()
        ))
    }

    /// 鉴权校验：返回平台用户名。
    pub fn login_check(&self) -> Result<String> {
        let data = self.do_json(Method::Get, "/api/v1/login/check", "", &Value::Null)?;
        Ok(data["username"].as_str().unwrap_or("").to_string())
    }

    /// 检索告警并转换为记录。返回 (记录, 未处置跳过条数)。
    ///
    /// `hours`：检索最近 N 小时；`states`：disposeState 代码列表；`max`：最多拉取条数。
    /// `progress(percent 0-60, 描述)` 回调用于进度展示。
    pub fn fetch_records(
        &self,
        hours: u32,
        states: &[String],
        max: usize,
        progress: &mut dyn FnMut(u8, String),
    ) -> Result<(Vec<AlertRecord>, usize)> {
        if hours == 0 {
            bail!("检索时间范围（小时）必须大于 0");
        }
        if states.is_empty() {
            bail!("处置状态筛选为空");
        }
        let size = max.clamp(20, 100);
        let mut records = Vec::new();
        let mut skipped = 0usize;
        let mut page = 1usize;
        #[allow(unused_assignments)] // total 在循环中更新，用于翻页判断
        let mut total = 0usize;
        loop {
            let payload = build_payload(hours, states, page, size);
            progress(
                ((records.len().min(max) as f32 / max as f32) * 55.0 + 5.0) as u8,
                format!("正在检索第 {} 页（已获取 {} 条）...", page, records.len()),
            );
            let data = self.do_json(Method::Post, "/api/v1/alarms/senior-search-data", "", &payload)?;
            let rows = data["data"].as_array().cloned().unwrap_or_default();
            total = data["total"].as_u64().unwrap_or(0) as usize;
            if rows.is_empty() {
                break;
            }
            for row in &rows {
                if records.len() >= max {
                    break;
                }
                match row_to_record(row) {
                    Ok(Some(r)) => records.push(r),
                    Ok(None) => skipped += 1, // 未处置（无 disposeTime）
                    Err(_) => skipped += 1,   // 单行字段异常不影响整体
                }
            }
            if records.len() >= max || rows.len() < size || records.len() >= total {
                break;
            }
            page += 1;
        }
        progress(60, format!("检索完成，共 {} 条告警", records.len()));
        Ok((records, skipped))
    }
}

enum Method {
    Get,
    Post,
}

/// 构造 senior-search-data 检索 payload（对齐 Go 版 BuildSearchPayload；
/// 不带 maxSeq——过期值会把新告警全部过滤掉）。时间窗：最近 hours 小时。
pub fn build_payload(hours: u32, states: &[String], page: usize, size: usize) -> Value {
    let now_ms = Local::now().timestamp_millis();
    let start_ms = now_ms - hours as i64 * 3_600_000;
    let codes: Vec<&str> = states.iter().map(|s| s.as_str()).collect();
    json!({
        "view": "list",
        "queryParams": {
            "assetsGroupView": 1,
            "domainId": "-1",
            "timestamp": {"stime": start_ms, "etime": now_ms},
            "latestTimestamp": {"stime": start_ms, "etime": now_ms}
        },
        "fieldsList": [{
            "id": "g1", "operation": "and",
            "criteria": [{
                "id": "c1", "name": "disposeState", "relation": "in",
                "value": codes, "operation": "and"
            }]
        }],
        "page": page,
        "size": size,
        "orderBy": "-latestTimestamp"
    })
}

/// 检索行 → AlertRecord。
/// 返回 `Ok(None)` 表示该行尚未处置（缺 disposeTime），统计后跳过。
pub fn row_to_record(row: &Value) -> anyhow::Result<Option<AlertRecord>> {
    let latest_ms = ms_value(&row["latestTimestamp"])
        .or_else(|| ms_value(&row["timestamp"]))
        .ok_or_else(|| anyhow!("缺少 latestTimestamp"))?;
    let Some(dispose_ms) = ms_value(&row["disposeTime"]) else {
        return Ok(None); // 待处置/处置中，还没有处置时间
    };
    let latest = ms_to_naive(latest_ms);
    let dispose = ms_to_naive(dispose_ms);
    let text = |k: &str| row[k].as_str().unwrap_or("").trim().to_string();
    Ok(Some(AlertRecord {
        source: text("source"),
        dev_name: text("devName"),
        org: text("domainId"),
        triage_result: text("triageResult"),
        latest_ts: latest,
        name: text("name"),
        duration_minutes: (dispose - latest).num_seconds() as f64 / 60.0,
    }))
}

/// 时间字段容错解析：毫秒数（数字）或数字字符串。
fn ms_value(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .filter(|ms| *ms > 1_000_000_000_000), // 合理的毫秒时间戳下界（2001 年）
        Value::String(s) => s.trim().parse::<i64>().ok().filter(|ms| *ms > 1_000_000_000_000),
        _ => None,
    }
}

/// 毫秒时间戳 → 本地时间。
fn ms_to_naive(ms: i64) -> NaiveDateTime {
    use chrono::TimeZone;
    match Local.timestamp_millis_opt(ms) {
        chrono::LocalResult::Single(dt) => dt.naive_local(),
        _ => chrono::DateTime::UNIX_EPOCH.naive_local(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalize_base_variants() {
        assert_eq!(normalize_base("https://10.72.241.192/login"), "https://10.72.241.192");
        assert_eq!(normalize_base("https://10.72.241.192/"), "https://10.72.241.192");
        assert_eq!(normalize_base("10.72.241.192"), "https://10.72.241.192");
        assert_eq!(normalize_base(" 10.72.241.192:8443/login "), "https://10.72.241.192:8443");
        assert_eq!(normalize_base(""), "");
    }

    #[test]
    fn dispose_state_mapping() {
        assert_eq!(dispose_state_code("待处置").as_deref(), Some("1"));
        assert_eq!(dispose_state_code("已处置").as_deref(), Some("5"));
        assert_eq!(dispose_state_code("5").as_deref(), Some("5"));
        assert_eq!(dispose_state_code("其它"), None);
    }

    #[test]
    fn payload_shape() {
        let p = build_payload(
            24,
            &["1".to_string(), "5".to_string()],
            2,
            100,
        );
        assert_eq!(p["view"], "list");
        assert_eq!(p["page"], 2);
        assert_eq!(p["size"], 100);
        assert_eq!(p["orderBy"], "-latestTimestamp");
        let ts = &p["queryParams"]["timestamp"];
        let span = ts["etime"].as_i64().unwrap() - ts["stime"].as_i64().unwrap();
        assert_eq!(span, 24 * 3_600_000);
        let crit = &p["fieldsList"][0]["criteria"][0];
        assert_eq!(crit["name"], "disposeState");
        assert_eq!(crit["value"][0], "1");
        assert_eq!(crit["value"][1], "5");
        assert!(p.get("maxSeq").is_none(), "不应带 maxSeq");
    }

    #[test]
    fn row_parse_disposed() {
        // 2025-05-08 09:00 本地（用固定时区无关断言：只验证耗时与字段）
        let row = json!({
            "name": "Web弱口令登录",
            "triageResult": "有效告警:攻击成功",
            "domainId": "-1",
            "source": "SOC平台",
            "devName": "FW-01",
            "latestTimestamp": 1746666000000i64,
            "disposeTime": 1746666900000i64 // 15 分钟后
        });
        let rec = row_to_record(&row).unwrap().unwrap();
        assert_eq!(rec.name, "Web弱口令登录");
        assert_eq!(rec.dev_name, "FW-01");
        assert!((rec.duration_minutes - 15.0).abs() < 1e-9);
    }

    #[test]
    fn row_parse_undisposed_skipped() {
        let row = json!({ "name": "x", "latestTimestamp": 1746666000000i64 });
        assert!(row_to_record(&row).unwrap().is_none());
    }

    #[test]
    fn row_parse_bad_time_errors() {
        let row = json!({ "name": "x", "latestTimestamp": "abc", "disposeTime": 1 });
        assert!(row_to_record(&row).is_err());
    }

    #[test]
    fn ms_value_variants() {
        assert_eq!(ms_value(&json!(1746666000000i64)), Some(1746666000000));
        assert_eq!(ms_value(&json!(1746666000000.5)), Some(1746666000000));
        assert_eq!(ms_value(&json!("1746666000000")), Some(1746666000000));
        assert_eq!(ms_value(&json!(12345)), None); // 过小，非毫秒时间戳
        assert_eq!(ms_value(&json!(null)), None);
    }

    #[test]
    fn config_roundtrip() {
        // 不落盘：仅验证序列化形状
        let cfg = SavedConfig {
            aisoc_url: "https://10.1.1.1/login".into(),
            token: "abc".into(),
        };
        let v = json!({ "aisoc_url": cfg.aisoc_url, "token": cfg.token });
        let back: SavedConfig = SavedConfig {
            aisoc_url: v["aisoc_url"].as_str().unwrap().into(),
            token: v["token"].as_str().unwrap().into(),
        };
        assert_eq!(back.aisoc_url, "https://10.1.1.1/login");
    }
}
