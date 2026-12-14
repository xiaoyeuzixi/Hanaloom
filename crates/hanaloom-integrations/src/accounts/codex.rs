use hanaloom_core::{AccountQuota, AppError, QuotaAmount, QuotaState, ToolInstallation};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

pub(super) fn program(tool: &ToolInstallation) -> Result<Command, AppError> {
    crate::installer::tool_program(tool)
}

pub(super) fn masked(identity: &str) -> String {
    identity
        .split_once('@')
        .filter(|(_, domain)| !domain.is_empty())
        .map(|(name, domain)| {
            format!(
                "{}***@{}",
                name.chars().next().unwrap_or('*'),
                domain.chars().take(100).collect::<String>()
            )
        })
        .unwrap_or_default()
}

fn bucket(report: &mut AccountQuota, data: &Value, scope: &str) -> QuotaState {
    let mut available_window = false;
    let mut exhausted_window = false;
    for (field, name) in [("primary", "主周期"), ("secondary", "次周期")] {
        let window = &data[field];
        let Some(used) = window["usedPercent"].as_f64().filter(|v| *v >= 0.0) else {
            continue;
        };
        let label = match window["windowDurationMins"].as_u64() {
            Some(0) | None => name.into(),
            Some(n) if n % 1440 == 0 => format!("{} 天", n / 1440),
            Some(n) if n % 60 == 0 => format!("{} 小时", n / 60),
            Some(n) => format!("{n} 分钟"),
        };
        report.amounts.push(QuotaAmount {
            label: format!("{scope}{label}"),
            remaining: (100.0 - used).max(0.0).to_string(),
            unit: "%".into(),
            resets_at: window["resetsAt"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok()),
            expires_at: None,
        });
        available_window |= used < 100.0;
        exhausted_window |= used >= 100.0;
    }
    let credits = &data["credits"];
    let unlimited = credits["unlimited"] == true;
    let positive = credits["hasCredits"].as_bool() == Some(true);
    if let Some(balance) = credits["balance"]
        .as_str()
        .filter(|s| s.len() <= 50 && s.parse::<f64>().is_ok_and(f64::is_finite))
    {
        report.amounts.push(QuotaAmount {
            label: format!("{scope}剩余积分"),
            remaining: balance.into(),
            unit: "积分".into(),
            resets_at: None,
            expires_at: None,
        });
    } else if unlimited {
        report.amounts.push(QuotaAmount {
            label: format!("{scope}积分"),
            remaining: "不限".into(),
            unit: String::new(),
            resets_at: None,
            expires_at: None,
        });
    }
    if data["rateLimitReachedType"].is_string() || data["spendControlReached"] == true {
        QuotaState::Exhausted
    } else if positive || unlimited || (available_window && !exhausted_window) {
        QuotaState::Available
    } else if exhausted_window {
        QuotaState::Exhausted
    } else {
        QuotaState::Unknown
    }
}

pub(super) fn read(
    tool: &ToolInstallation,
    directory: &Path,
    at: u32,
) -> Result<AccountQuota, AppError> {
    if !directory.is_dir() {
        return Ok(AccountQuota::new(QuotaState::SignedOut, at, "尚未登录。"));
    }
    let mut cmd = program(tool)?;
    let scratch =
        tempfile::tempdir().map_err(|_| AppError::new("quota_directory", "无法准备额度查询。"))?;
    cmd.args(["app-server", "-c", "model_provider=\"openai\""])
        .env("CODEX_HOME", directory)
        .current_dir(scratch.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::tool_models::with_rpc(&mut cmd, Duration::from_secs(18), |call| {
        let info = call("account/read", json!({"refreshToken":false}))?;
        let account = &info["account"];
        if account.is_null() {
            return Ok(AccountQuota::new(QuotaState::SignedOut, at, "尚未登录。"));
        }
        if account["type"] != "chatgpt" {
            return Ok(AccountQuota::new(
                QuotaState::Unsupported,
                at,
                "当前使用的是其他认证方式。订阅额度须登录 ChatGPT 后查询。",
            ));
        }
        let mut report = AccountQuota::new(QuotaState::Unknown, at, "");
        report.identity = masked(account["email"].as_str().unwrap_or_default());
        report.plan = account["planType"].as_str().unwrap_or_default().to_owned();
        report.login_key = Some(hanaloom_core::personal_login_key(
            "codex",
            account["email"].as_str().unwrap_or_default(),
            &report.plan,
        ));
        if let Ok(result) = call("account/rateLimits/read", json!({})) {
            let main = result
                .pointer("/rateLimitsByLimitId/codex")
                .filter(|v| v.is_object())
                .unwrap_or(&result["rateLimits"]);
            report.state = bucket(&mut report, main, "");
            if let Some(buckets) = result["rateLimitsByLimitId"].as_object() {
                for (key, data) in buckets {
                    if key != "codex"
                        && key.len() <= 100
                        && data != main
                        && bucket(&mut report, data, &format!("{key} · ")) == QuotaState::Exhausted
                    {
                        report.unavailable_models.push(key.clone());
                    }
                }
            }
            if matches!(report.state, QuotaState::Available | QuotaState::Exhausted) {
                report.observed_at = Some(at);
            }
        }
        if report.state == QuotaState::Unknown {
            report.detail = "已登录，暂未取得可判定的订阅额度。".into();
        }
        report.models = crate::tool_models::model_pages(call, "openai").unwrap_or_default();
        Ok(report)
    })
    .map_err(|_| {
        AppError::new(
            "quota_native",
            "读取 Codex 登录状态失败，请检查工具后刷新。",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn subscription_and_credits_are_separate_entitlements() {
        let mut q = AccountQuota::new(QuotaState::Unknown, 1, "");
        let mut data = json!({"primary":{"usedPercent":80,"windowDurationMins":300,"resetsAt":42},
            "secondary":{"usedPercent":20},"credits":{"hasCredits":false,"balance":"0"}});
        assert_eq!(bucket(&mut q, &data, ""), QuotaState::Available);
        assert_eq!(q.amounts[0].remaining, "20");
        assert_eq!(q.amounts[0].resets_at, Some(42));
        data["secondary"]["usedPercent"] = json!(100);
        assert_eq!(bucket(&mut q, &data, ""), QuotaState::Exhausted);
        data["credits"]["hasCredits"] = json!(true);
        assert_eq!(bucket(&mut q, &data, ""), QuotaState::Available);
        data["spendControlReached"] = json!(true);
        assert_eq!(bucket(&mut q, &data, ""), QuotaState::Exhausted);
        assert_eq!(bucket(&mut q, &json!({}), ""), QuotaState::Unknown);
    }
}
