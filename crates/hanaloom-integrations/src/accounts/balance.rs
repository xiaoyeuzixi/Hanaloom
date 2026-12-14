use hanaloom_core::{AccountQuota, AppError, Provider, QuotaAmount, QuotaState};
use reqwest::Url;
use serde_json::Value;
use std::{io::Read, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Format {
    DeepSeek,
    Moonshot,
    OpenRouter,
    Compatible,
    NewApi,
}

pub(super) fn endpoint(provider: &Provider) -> Option<(Format, Url)> {
    let mut url = Url::parse(&crate::http::normalize_url(&provider.base_url).ok()?).ok()?;
    let base = url.path().trim_end_matches('/');
    let official = url.scheme() == "https" && url.port().is_none();
    let (format, path) = match (official, url.host_str()?, base) {
        (true, "api.deepseek.com", "" | "/v1" | "/anthropic") => {
            (Format::DeepSeek, "/user/balance".into())
        }
        (true, "api.moonshot.cn" | "api.moonshot.ai", "" | "/v1") => {
            (Format::Moonshot, "/v1/users/me/balance".into())
        }
        (true, "openrouter.ai", "/api/v1") => (Format::OpenRouter, "/api/v1/key".into()),
        _ => (Format::Compatible, format!("{base}/usage")),
    };
    url.set_path(&path);
    Some((format, url))
}

fn invalid() -> AppError {
    AppError::new("quota_unknown", "服务没有返回可识别的额度数据。")
}

fn amount(value: &Value) -> Option<String> {
    let text = match value {
        Value::Number(n) => n.to_string(),
        Value::String(s) if s.len() <= 50 => s.trim().to_owned(),
        _ => return None,
    };
    text.parse::<f64>().ok()?.is_finite().then_some(text)
}

fn parse(format: Format, value: &Value, currency: &str, at: u32) -> Result<AccountQuota, AppError> {
    let mut report = AccountQuota::new(QuotaState::Unknown, at, "");
    let mut add = |name: &str, v: &Value, unit: &str| {
        if let Some(remaining) = amount(v) {
            report.amounts.push(QuotaAmount {
                label: name.into(),
                remaining,
                unit: unit.into(),
                resets_at: None,
                expires_at: None,
            });
        }
    };
    let ready = match format {
        Format::Compatible => {
            let unit = value["unit"]
                .as_str()
                .or_else(|| value["currency"].as_str())
                .filter(|s| s.chars().count() <= 16)
                .unwrap_or("额度单位");
            let available = if amount(&value["balance"]).is_some() {
                &value["balance"]
            } else {
                &value["remaining"]
            };
            add("服务余额", available, unit);
            add("此连接可用额度", &value["quota"]["remaining"], unit);
            amount(available)
                .or_else(|| amount(&value["quota"]["remaining"]))
                .and_then(|s| s.parse::<f64>().ok())
                .ok_or_else(invalid)?
                > 0.0
        }
        Format::DeepSeek => {
            for item in value["balance_infos"].as_array().ok_or_else(invalid)? {
                let Some(unit) = item["currency"]
                    .as_str()
                    .filter(|s| matches!(*s, "CNY" | "USD"))
                else {
                    continue;
                };
                add("总余额", &item["total_balance"], unit);
                add("赠送余额", &item["granted_balance"], unit);
                add("充值余额", &item["topped_up_balance"], unit);
            }
            value["is_available"].as_bool().ok_or_else(invalid)?
        }
        Format::NewApi => {
            let data = &value["data"];
            if data["object"] != "token_usage" {
                return Err(invalid());
            }
            let wallet = &data["user_quota"]["total_available"];
            add("服务余额", wallet, "额度单位");
            let unlimited = data["unlimited_quota"] == true;
            if !unlimited {
                add("此连接可用额度", &data["total_available"], "额度单位");
            }
            let remaining = |v: &Value| amount(v).and_then(|s| s.parse::<f64>().ok());
            match (
                unlimited,
                remaining(wallet),
                remaining(&data["total_available"]),
            ) {
                (_, Some(n), _) if n <= 0.0 => false,
                (true, Some(n), _) => n > 0.0,
                (false, _, Some(n)) => n > 0.0,
                (true, None, _) => {
                    report.detail = "此连接未设上限，服务未提供钱包余额。".into();
                    return Ok(report);
                }
                _ => return Err(invalid()),
            }
        }
        Format::Moonshot => {
            let data = &value["data"];
            add("可用余额", &data["available_balance"], currency);
            add("代金券", &data["voucher_balance"], currency);
            add("现金余额", &data["cash_balance"], currency);
            amount(&data["available_balance"])
                .and_then(|s| s.parse::<f64>().ok())
                .ok_or_else(invalid)?
                > 0.0
        }
        Format::OpenRouter => {
            let data = &value["data"];
            if data.get("limit_remaining") == Some(&Value::Null) {
                report.detail = "此密钥未设金额上限，账户余额未提供。".into();
                return Ok(report);
            }
            add("密钥剩余额度", &data["limit_remaining"], "USD");
            amount(&data["limit_remaining"])
                .and_then(|s| s.parse::<f64>().ok())
                .ok_or_else(invalid)?
                > 0.0
        }
    };
    report.state = if ready {
        QuotaState::Available
    } else {
        QuotaState::Exhausted
    };
    report.observed_at = Some(at);
    Ok(report)
}

pub(super) fn query(
    provider: &Provider,
    format: Format,
    url: Url,
    at: u32,
) -> Result<AccountQuota, AppError> {
    let secret = crate::providers::resolve(provider)?;
    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| invalid())?;
    let currency = if url.host_str() == Some("api.moonshot.ai") {
        "USD"
    } else {
        "CNY"
    };
    let read = |format, url| read_balance(&client, &secret, format, url, currency, at);
    let first = read(format, url.clone());
    let missing = |r: &Result<AccountQuota, AppError>| {
        r.as_ref()
            .is_err_and(|e| matches!(e.code.as_str(), "quota_absent" | "quota_unknown"))
    };
    if format != Format::Compatible || !missing(&first) {
        return first;
    }
    let mut fallback = url;
    let base = fallback.path().trim_end_matches("/usage").to_owned();
    let deployment = base.strip_suffix("/v1").unwrap_or(&base);
    // 常见余额协议沿用同一域名及部署前缀。认证失败、限流或网络错误立即返回。
    let mut alternatives = vec![
        (Format::DeepSeek, format!("{base}/user/balance")),
        (Format::NewApi, format!("{deployment}/api/usage/token/")),
    ];
    if base.is_empty() {
        alternatives.insert(0, (Format::Compatible, "/v1/usage".into()));
    }
    for (kind, path) in alternatives {
        fallback.set_path(&path);
        let next = read(kind, fallback.clone());
        if !missing(&next) {
            return next;
        }
    }
    Ok(AccountQuota::new(
        QuotaState::Unsupported,
        at,
        "服务未提供可识别的余额接口。",
    ))
}

fn read_balance(
    client: &reqwest::blocking::Client,
    secret: &str,
    format: Format,
    url: Url,
    currency: &str,
    at: u32,
) -> Result<AccountQuota, AppError> {
    let mut request = client.get(url);
    if !secret.is_empty() {
        request = request.bearer_auth(secret);
    }
    let response = request
        .send()
        .map_err(|_| AppError::new("quota_network", "额度服务暂时无法连接。"))?;
    match response.status().as_u16() {
        401 => {
            return Ok(AccountQuota::new(
                QuotaState::SignedOut,
                at,
                "凭据已失效，请更新登录或密钥。",
            ));
        }
        402 => {
            return Ok(AccountQuota::new(
                QuotaState::Exhausted,
                at,
                "服务已确认余额不足。",
            ));
        }
        429 => {
            return Err(AppError::new(
                "quota_throttled",
                "额度查询暂时限流，请稍后刷新。",
            ));
        }
        404 | 405 => {
            return Err(AppError::new(
                "quota_absent",
                "此服务未提供兼容的余额接口。",
            ));
        }
        200 => {}
        _ => {
            return Err(AppError::new(
                "quota_query",
                "额度查询失败，请检查此账号的查询权限和接口。",
            ));
        }
    }
    let mut bytes = Vec::new();
    response
        .take(128 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() > 128 * 1024 {
        return Err(invalid());
    }
    parse(
        format,
        &serde_json::from_slice(&bytes).map_err(|_| invalid())?,
        currency,
        at,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn balances_keep_units_and_missing_data_is_unknown() {
        let q=parse(Format::DeepSeek,&json!({"is_available":false,"balance_infos":[{"currency":"CNY","total_balance":"0.00","granted_balance":"0"}]}),"",1).unwrap();
        assert_eq!(q.state, QuotaState::Exhausted);
        assert_eq!(q.amounts[0].remaining, "0.00");
        assert_eq!(q.amounts[0].unit, "CNY");
        assert!(parse(Format::DeepSeek, &json!({"balance_infos":[]}), "", 1).is_err());
        assert_eq!(
            parse(
                Format::OpenRouter,
                &json!({"data":{"limit_remaining":null}}),
                "",
                1
            )
            .unwrap()
            .state,
            QuotaState::Unknown
        );
        assert_eq!(
            parse(
                Format::Moonshot,
                &json!({"data":{"available_balance":2.7}}),
                "CNY",
                1
            )
            .unwrap()
            .state,
            QuotaState::Available
        );
    }
}
