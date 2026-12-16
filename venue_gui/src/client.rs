//! 场馆预订接口客户端（api3.dongxinwl.cn），行为与 Python 版 `venue_tool.client` 一致。

use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};

use crate::config::Config;
use crate::crypto;
use crate::slots::{TimeSlot, generate_random_string};

/// 服务端 RSA 公钥（加密 AES 密钥）。
pub const PUBLIC_KEY: &str = "MIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQCoWvVlSpiVZK3QCU8symtVeBRWE8YOjw006Xgi3qYIGC0U\
GgUKOoZb9fs9SsF4xcDTwQcos0/HUI0iGq1u9xG2HDsKvJeVhZUwMNkJF8wngsExly1K1aLp3i4Zx0YunFuz\
SxVu4uHR6+PTjgOLX0pdhKGdiQeWe+aFgQkdBNP8LQIDAQAB";

/// 客户端 RSA 私钥（解密响应中的 AES 密钥）。
pub const PRIVATE_KEY: &str = "MIICdwIBADANBgkqhkiG9w0BAQEFAASCAmEwggJdAgEAAoGBANgzjkc6JtaA2DxiamsWKGH7YECTo+7FI3kB\
vWe46hzTCRsDLLVpif6MPtZy19EkfubEeqO5GQ7QEtfdHbwPjQNfujrwbtHomcuVqTmm4rdr5yE9wARsX017\
nKbvielddGgqyJhfVYUyTnW2MpAWIux1faid1geGNjc3oZVLs5zTAgMBAAECgYEAtuU+WnEOQ+3xf3u+DONM\
vD7cWSTMzIPHE2nuYd1jZ4j7rfdMjhc/HrBjxCSZABtAo1XZbcF7OjW5ixVKPzpkjcTcxJXQxxzoFw3nbScJ\
0s2/8D6UFmRrpKTPq0+bbMRhfIA/MIjNmU+nro/84D4RiUDGFbyIJLhMz/EWcUTicLECQQDzPhpoVMT2/X6d\
afRq5mfTpg0KHecUE6ckTCMZ29OUKruV63cGgv3W48Qo6tm1GoveCewzB4/nc4VKXAwFOperAkEA44piSE8c\
X1TGgxuO6yfu8ViKYn/jwxbhZHfoD7NNGbgfBfw5xOGI//BoICXJUzHtzHDzBDzx5jkz3UZWiVTHeQJAVnTW\
cgrfT2LepBjK9Uwbz1CQBe6G+c3adL5TI5fM5jciIbFlxvy8OKsQR/Lhmstqt2sTdzfS4FNhJwL8isc+rQJB\
AJPBX/LulFD/XuzyL0taohnM0ggGXiNoLzKrfmD7oLxryJF9aRIFFo6EUUlW4DYK/Q0950DARqCmUpyEuVry\
V5kCQGAZHQwVsJVMrK46Z7KKkGT3EM6IPFHi2Ghi2vFVpSzoZUsWxFlRK3/Tqqh0UREbVzZWaHVdOW+OKRyd\
QedybSA=";

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
Chrome/132.0.0.0 Safari/537.36 NetType/WIFI MicroMessenger/7.0.20.1781(0x6700143B) \
WindowsWechat(0x63090a13) UnifiedPCWindowsWechat(0xf254160e) XWEB/18055 Flue";

/// 一个半小时时段的占用状态（对应接口 `fieldStatus`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotStatus {
    /// 可预订（接口 `fieldStatus = 1`）。
    Available,
    /// 已被预定（接口 `fieldStatus` 非 1）。
    Booked,
}

impl SlotStatus {
    /// `fieldStatus == 1` 视为可订，其余（含 2）视为已被预定。
    fn from_field_status(value: Option<&Value>) -> Self {
        match value.and_then(Value::as_i64) {
            Some(1) => SlotStatus::Available,
            _ => SlotStatus::Booked,
        }
    }
}

/// 场地在某个半小时时段的格况：价格与占用状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridCell {
    pub start_time: String,
    pub end_time: String,
    pub price: i64,
    pub status: SlotStatus,
}

/// 一块场地及其逐半小时格况。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub field_id: String,
    pub field_name: String,
    /// 代表价：取该场地首个正价格，供列表展示及无逐段数据时回退。
    pub price: i64,
    /// 逐半小时格况，同一响应内各场地按行对齐。
    pub cells: Vec<GridCell>,
}

impl Field {
    /// 第 `row` 个半小时的实际单价；越界或无有效价格时回退到代表价。
    pub fn price_at(&self, row: i64) -> i64 {
        usize::try_from(row)
            .ok()
            .and_then(|r| self.cells.get(r))
            .map(|c| c.price)
            .filter(|p| *p > 0)
            .unwrap_or(self.price)
    }

    /// 第 `row` 个半小时是否可预订。
    pub fn available_at(&self, row: usize) -> bool {
        matches!(self.cells.get(row).map(|c| c.status), Some(SlotStatus::Available))
    }
}

/// 下单结果状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookingStatus {
    Success,
    AlreadyBooked,
    Failed,
}

/// 下单结果。
#[derive(Debug, Clone)]
pub struct BookingResult {
    pub status: BookingStatus,
    pub detail: String,
}

/// 构造公共请求头。`token` 按原样作为 authorization 发送（含 `Bearer ` 前缀）。
///
/// 不设置 `accept-encoding`：reqwest 会按已启用的解码特性自动声明并解压响应，
/// 避免声明了 `br`/`deflate` 却没有对应解码器导致响应乱码。
pub fn build_headers(token: &str) -> Result<HeaderMap> {
    let mut map = HeaderMap::new();
    let pairs: [(&str, &str); 11] = [
        ("authorization", token.trim()),
        ("user-agent", USER_AGENT),
        ("accept", "application/json, text/plain, */*"),
        ("content-type", "application/json"),
        ("origin", "https://mp-sport.dongxinwl.cn"),
        ("sec-fetch-site", "same-site"),
        ("sec-fetch-mode", "cors"),
        ("sec-fetch-dest", "empty"),
        ("referer", "https://mp-sport.dongxinwl.cn/"),
        ("accept-language", "zh-CN,zh;q=0.9"),
        ("priority", "u=1, i"),
    ];
    for (name, value) in pairs {
        map.insert(
            HeaderName::from_static(name),
            HeaderValue::from_str(value).map_err(|_| anyhow!("{name} 含有非法字符，请检查 token"))?,
        );
    }
    Ok(map)
}

/// 把时段转换成接口要求的 `bookList`。
pub fn build_book_list(slots: &[TimeSlot], field: &Field, columns_index: usize, batch_id: &str) -> Vec<Value> {
    slots
        .iter()
        .map(|slot| {
            let raw = format!("{}_{}_{}", field.field_id, slot.start_time, slot.end_time);
            json!({
                "rowspan": 1,
                "startTime": slot.start_time,
                "endTime": slot.end_time,
                "price": field.price_at(slot.rows_index).to_string(),
                "fieldStatus": 1,
                "uuid": STANDARD.encode(raw),
                "fieldId": field.field_id,
                "fieldName": field.field_name,
                "selected": false,
                "rowsIndex": slot.rows_index,
                "columnsIndex": columns_index,
                "batchId": batch_id,
            })
        })
        .collect()
}

/// 构造下单业务数据（加密前）。总价为 0 走免支付分支，否则走现金支付分支。
pub fn build_order_payload(cfg: &Config, date: &str, book_list: Vec<Value>, total_price: i64) -> Value {
    let mut payload = json!({
        "stId": cfg.store_id,
        "projectId": cfg.project_id,
        "bookDate": date,
        "bookList": book_list,
    });
    let obj = payload.as_object_mut().expect("payload 是对象");
    let mut put = |k: &str, v: Value| {
        obj.insert(k.to_string(), v);
    };
    if total_price != 0 {
        put("traceId", json!(generate_random_string(32)));
        put("originalAmount", json!(total_price));
        put("roleDiscountAmount", json!(0));
        put("cardDiscountAmount", json!(0));
        put("couponDiscountAmount", json!(0));
        put("totalAmount", json!(total_price));
        put("needCash", json!(total_price));
        put("cardList", json!([]));
        put("cash", json!({"payid": cfg.pay_id, "amount": total_price}));
    } else {
        for k in [
            "originalAmount",
            "roleDiscountAmount",
            "cardDiscountAmount",
            "couponDiscountAmount",
            "totalAmount",
            "needCash",
        ] {
            put(k, json!(0));
        }
        put("cardList", json!([]));
    }
    payload
}

/// 解密响应体：RSA 解出 AES 密钥，再 AES 解出业务 JSON。
pub fn decrypt_response(body: &Value, private_key: &str) -> Result<Value> {
    let en_key = body.get("enKey").and_then(Value::as_str).ok_or_else(|| anyhow!("响应缺少 enKey"))?;
    let en_data = body.get("enData").and_then(Value::as_str).ok_or_else(|| anyhow!("响应缺少 enData"))?;
    let aes_key = crypto::rsa_decrypt(en_key, private_key)?;
    let plain = crypto::aes_decrypt_ecb(en_data, &aes_key)?;
    serde_json::from_str(&plain).context("响应业务数据不是合法 JSON")
}

/// 加密请求体，返回 `(enkey 请求头值, 请求 JSON)`。
pub fn encrypt_request(payload: &Value, public_key: &str) -> Result<(String, Value)> {
    let aes_key = generate_random_string(32);
    let enkey = crypto::rsa_encrypt(&aes_key, public_key)?;
    let data = crypto::aes_encrypt_ecb(&serde_json::to_string(payload)?, &aes_key)?;
    Ok((enkey, json!({ "data": data })))
}

fn json_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// `/list` 解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldList {
    /// 场地列表（含逐半小时格况）。
    pub fields: Vec<Field>,
    /// 解密后的完整 `/list` 业务数据，用于排查真实字段名与可选时段。
    pub raw: Value,
}

/// 从单个时段条目解析价格（接口里是字符串，如 `"25"`）。
fn parse_price(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f.round() as i64)).unwrap_or(0),
        Some(Value::String(s)) => {
            let s = s.trim();
            s.parse::<i64>().ok().or_else(|| s.parse::<f64>().ok().map(|f| f.round() as i64)).unwrap_or(0)
        }
        _ => 0,
    }
}

/// 从解密后的 `/list` 数据中提取场地及其逐半小时格况。
///
/// 每块场地的 `timeList` 给出每个半小时的价格与 `fieldStatus`（1 可订、2 已订）；
/// 缺少 `timeList` 时格况为空、价格回退到 `fallback_price`。
pub fn parse_field_list(data: &Value, fallback_price: i64) -> Result<FieldList> {
    let list = data.get("fieldList").and_then(Value::as_array).ok_or_else(|| anyhow!("响应缺少 fieldList"))?;
    let mut fields = Vec::with_capacity(list.len());
    for item in list {
        let field_id = json_to_string(item.get("fieldId").ok_or_else(|| anyhow!("场地缺少 fieldId"))?);
        let field_name = json_to_string(item.get("fieldName").ok_or_else(|| anyhow!("场地缺少 fieldName"))?);
        let cells: Vec<GridCell> = item
            .get("timeList")
            .and_then(Value::as_array)
            .map(|time_list| {
                time_list
                    .iter()
                    .map(|t| GridCell {
                        start_time: t.get("startTime").map(json_to_string).unwrap_or_default(),
                        end_time: t.get("endTime").map(json_to_string).unwrap_or_default(),
                        price: parse_price(t.get("price")),
                        status: SlotStatus::from_field_status(t.get("fieldStatus")),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let price = cells.iter().map(|c| c.price).find(|p| *p > 0).unwrap_or(fallback_price);
        fields.push(Field { field_id, field_name, price, cells });
    }
    Ok(FieldList { fields, raw: data.clone() })
}

/// 场馆预订客户端（可克隆，线程安全）。
#[derive(Clone)]
pub struct VenueClient {
    http: Client,
    cfg: Config,
}

impl VenueClient {
    pub fn new(token: &str, cfg: Config) -> Result<Self> {
        let http = Client::builder()
            .default_headers(build_headers(token)?)
            .timeout(Duration::from_secs(cfg.request_timeout_seconds))
            .build()
            .context("创建 HTTP 客户端失败")?;
        Ok(Self { http, cfg })
    }

    /// 查询指定日期（`YYYY-MM-DD`）的场地列表。
    ///
    /// 金额优先取接口值，接口未提供时回退到配置里的默认价。
    pub fn fetch_fields(&self, date: &str) -> Result<FieldList> {
        let resp = self
            .http
            .post(format!("{}/list", self.cfg.base_url))
            .json(&json!({
                "stId": self.cfg.store_id,
                "scheduleDate": date,
                "projectId": self.cfg.project_id,
            }))
            .send()
            .context("请求场地列表失败")?;
        let status = resp.status();
        let text = resp.text().unwrap_or_default();
        if !status.is_success() {
            return Err(anyhow!("参数错误（HTTP {}）：{text}", status.as_u16()));
        }
        let body: Value = serde_json::from_str(&text).map_err(|_| anyhow!("响应解析失败：{text}"))?;
        let data = decrypt_response(&body, PRIVATE_KEY).map_err(|e| anyhow!("响应解析失败：{e}；原文：{text}"))?;
        parse_field_list(&data, self.cfg.booking.price)
    }

    /// 对单个场地提交订单；网络异常或解析失败返回 `Failed`。
    pub fn submit(&self, date: &str, slots: &[TimeSlot], field: &Field, columns_index: usize) -> BookingResult {
        // 把实际提交的参数一并带进结果，方便对照服务端返回排查（如行/列错位导致的“已被预定”）。
        let request = format!(
            "场地「{}」({})，日期 {}，列 {}，单价 {}，时段 {}",
            field.field_name,
            field.field_id,
            date,
            columns_index,
            field.price,
            slots
                .iter()
                .map(|s| format!("{}-{}[行{}]", s.start_time, s.end_time, s.rows_index))
                .collect::<Vec<_>>()
                .join("、")
        );
        let fail = |detail: String| BookingResult {
            status: BookingStatus::Failed,
            detail: format!("{detail} ｜ 请求参数：{request}"),
        };

        let batch_id = uuid::Uuid::new_v4().to_string();
        let book_list = build_book_list(slots, field, columns_index, &batch_id);
        let total: i64 = slots.iter().map(|s| field.price_at(s.rows_index)).sum();
        let payload = build_order_payload(&self.cfg, date, book_list, total);
        let (enkey, body) = match encrypt_request(&payload, PUBLIC_KEY) {
            Ok(v) => v,
            Err(e) => return fail(format!("加密失败: {e}")),
        };
        let enkey = match HeaderValue::from_str(&enkey) {
            Ok(v) => v,
            Err(e) => return fail(format!("enkey 非法: {e}")),
        };

        let resp = match self
            .http
            .post(format!("{}/submitPay", self.cfg.base_url))
            .header("enkey", enkey)
            .json(&body)
            .send()
        {
            Ok(r) => r,
            Err(e) => return fail(format!("网络错误: {e}")),
        };
        let status = resp.status();
        let text = resp.text().unwrap_or_default();
        if !status.is_success() {
            return fail(format!("HTTP {}：{text}", status.as_u16()));
        }
        if text.contains("已被预定") {
            return BookingResult {
                status: BookingStatus::AlreadyBooked,
                detail: format!("{text} ｜ 请求参数：{request}"),
            };
        }
        let parsed = serde_json::from_str::<Value>(&text)
            .map_err(anyhow::Error::from)
            .and_then(|b| decrypt_response(&b, PRIVATE_KEY));
        match parsed {
            Ok(v) => BookingResult {
                status: BookingStatus::Success,
                detail: format!("{v} ｜ 请求参数：{request}"),
            },
            Err(_) => fail(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs8::{DecodePrivateKey, EncodePublicKey};
    use rsa::{Pkcs1v15Encrypt, RsaPrivateKey};

    fn field(price: i64) -> Field {
        Field { field_id: "F1".into(), field_name: "硬地场5".into(), price, cells: vec![] }
    }

    fn slots() -> Vec<TimeSlot> {
        crate::slots::get_half_hour_slots("16:00", "17:00", 7).unwrap()
    }

    #[test]
    fn 请求头包含授权且保持原样() {
        let h = build_headers("Bearer abc").unwrap();
        assert_eq!(h["authorization"], "Bearer abc");
        assert_eq!(h["origin"], "https://mp-sport.dongxinwl.cn");
        // 不手工声明 accept-encoding，由 reqwest 自动处理响应解压
        assert!(h.get("accept-encoding").is_none());
        assert_eq!(h.len(), 11);
    }

    #[test]
    fn 非法_token_报错() {
        assert!(build_headers("a\nb").is_err());
    }

    #[test]
    fn book_list_字段与_uuid() {
        let list = build_book_list(&slots(), &field(25), 2, "batch");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["price"], "25");
        assert_eq!(list[0]["rowsIndex"], 18);
        assert_eq!(list[0]["columnsIndex"], 2);
        assert_eq!(list[0]["batchId"], "batch");
        let raw = STANDARD.decode(list[0]["uuid"].as_str().unwrap()).unwrap();
        assert_eq!(raw, b"F1_16:00_16:30");
    }

    #[test]
    fn 付费分支带_trace_与_cash() {
        let cfg = Config::default();
        let p = build_order_payload(&cfg, "2026-12-10", vec![], 50);
        assert_eq!(p["stId"], "100026001004");
        assert_eq!(p["totalAmount"], 50);
        assert_eq!(p["cash"]["payid"], "4");
        assert_eq!(p["cash"]["amount"], 50);
        assert_eq!(p["traceId"].as_str().unwrap().len(), 32);
    }

    #[test]
    fn 免费分支无_trace_与_cash() {
        let cfg = Config::default();
        let p = build_order_payload(&cfg, "2026-12-10", vec![], 0);
        assert!(p.get("traceId").is_none());
        assert!(p.get("cash").is_none());
        assert_eq!(p["needCash"], 0);
        assert_eq!(p["cardList"], json!([]));
    }

    #[test]
    fn 解析场地列表_支持数字_id_且缺_time_list_时回退() {
        let data = json!({"fieldList": [{"fieldId": 7, "fieldName": "硬地场5"}, {"fieldId": "8", "fieldName": "硬地场3"}]});
        let parsed = parse_field_list(&data, 0).unwrap();
        assert_eq!(parsed.fields[0].field_id, "7");
        assert_eq!(parsed.fields[1].field_name, "硬地场3");
        // 接口未提供 timeList，格况为空、价格回退默认价
        assert!(parsed.fields[0].cells.is_empty());
        assert_eq!(parsed.fields[0].price, 0);
        assert!(!parsed.fields[0].available_at(0));
        assert_eq!(parse_field_list(&data, 20).unwrap().fields[0].price, 20);
        assert!(parse_field_list(&json!({}), 0).is_err());
    }

    #[test]
    fn 解析场地列表_含逐半小时格况与状态() {
        let data = json!({"fieldList": [{
            "fieldId": 100026001004001_i64,
            "fieldName": "硬地场1",
            "timeList": [
                {"startTime": "07:00", "endTime": "07:30", "price": "25", "fieldStatus": 2},
                {"startTime": "07:30", "endTime": "08:00", "price": "25", "fieldStatus": 1},
            ],
        }]});
        let f = &parse_field_list(&data, 0).unwrap().fields[0];
        assert_eq!(f.field_id, "100026001004001");
        assert_eq!(f.field_name, "硬地场1");
        assert_eq!(f.cells.len(), 2);
        // fieldStatus=2 视为已订、=1 视为可订
        assert_eq!(f.cells[0].status, SlotStatus::Booked);
        assert_eq!(f.cells[1].status, SlotStatus::Available);
        assert!(!f.available_at(0));
        assert!(f.available_at(1));
        assert_eq!(f.cells.iter().filter(|c| c.status == SlotStatus::Booked).count(), 1);
        assert_eq!(f.price, 25);
    }

    #[test]
    fn 逐段价格不同时按行取价() {
        let data = json!({"fieldList": [{"fieldId": "1", "fieldName": "A", "timeList": [
            {"startTime": "17:30", "endTime": "18:00", "price": "25", "fieldStatus": 1},
            {"startTime": "18:00", "endTime": "18:30", "price": "30", "fieldStatus": 1},
        ]}]});
        let f = &parse_field_list(&data, 0).unwrap().fields[0];
        assert_eq!(f.price, 25); // 代表价取首个正价格
        assert_eq!(f.price_at(0), 25);
        assert_eq!(f.price_at(1), 30);
        assert_eq!(f.price_at(9), 25); // 越界回退代表价
    }

    #[test]
    fn 请求加密后服务端可还原() {
        let server = RsaPrivateKey::new(&mut rand::thread_rng(), 1024).unwrap();
        let pub_b64 = STANDARD.encode(server.to_public_key().to_public_key_der().unwrap().as_bytes());
        let payload = json!({"a": 1, "b": "中文"});
        let (enkey, body) = encrypt_request(&payload, &pub_b64).unwrap();
        let aes_key = String::from_utf8(
            server.decrypt(Pkcs1v15Encrypt, &STANDARD.decode(enkey).unwrap()).unwrap(),
        )
        .unwrap();
        assert_eq!(aes_key.len(), 32);
        let plain = crypto::aes_decrypt_ecb(body["data"].as_str().unwrap(), &aes_key).unwrap();
        assert_eq!(plain, r#"{"a":1,"b":"中文"}"#);
    }

    #[test]
    fn 响应解密往返() {
        // 内置私钥对应的公钥：由私钥推导
        let client_priv = RsaPrivateKey::from_pkcs8_der(&STANDARD.decode(PRIVATE_KEY).unwrap()).unwrap();
        let pub_b64 = STANDARD.encode(client_priv.to_public_key().to_public_key_der().unwrap().as_bytes());
        let aes_key = generate_random_string(32);
        let body = json!({
            "enKey": crypto::rsa_encrypt(&aes_key, &pub_b64).unwrap(),
            "enData": crypto::aes_encrypt_ecb(r#"{"fieldList":[]}"#, &aes_key).unwrap(),
        });
        let data = decrypt_response(&body, PRIVATE_KEY).unwrap();
        assert_eq!(data, json!({"fieldList": []}));
    }

    #[test]
    fn 响应缺字段报错() {
        assert!(decrypt_response(&json!({"enKey": "x"}), PRIVATE_KEY).is_err());
    }
}
