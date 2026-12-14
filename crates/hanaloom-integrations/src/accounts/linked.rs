use super::ChatService;
use hanaloom_core::{AccountQuota, AppError, QuotaAmount, QuotaState};
use serde_json::Value;
use std::{io::Read, path::PathBuf, process::Stdio, sync::mpsc, time::Duration};

fn executable() -> Result<PathBuf, AppError> {
    let name = if cfg!(windows) {
        "cockpit-cli.exe"
    } else {
        "cockpit-cli"
    };
    let mut dirs = Vec::new();
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(base);
        dirs.extend([
            base.join("cn.hanaloom.desktop/tools/account-reader/bin"),
            base.join("cn.hanabi.orchestrator/tools/account-reader/bin"),
            base.join("Cockpit Tools"),
        ]);
    }
    if let Ok(home) = crate::native::user_home() {
        dirs.extend([home.join(".local/bin"), home.join(".cargo/bin")]);
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path).filter(|p| p.is_absolute()));
    }
    dirs.into_iter()
        .map(|p| p.join(name))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            AppError::new(
                "account_connector",
                "未检测到账号管理命令。请在 Cockpit Tools 的设置中安装命令行工具，然后重新同步。",
            )
        })
}

fn failure() -> AppError {
    AppError::new(
        "account_connector",
        "未能连接本机账号管理服务，请确认桌面服务正在运行，然后重试。",
    )
}

pub fn available() -> bool {
    executable().is_ok()
}

pub fn activate(service: &ChatService, id: &str) -> Result<String, AppError> {
    activate_checked(service, id, None)
}

pub fn activate_checked(
    service: &ChatService,
    id: &str,
    epoch: Option<u64>,
) -> Result<String, AppError> {
    let (target, key) = parts(id).ok_or_else(failure)?;
    let enabled = service.with_store(|s| {
        Ok(s.is_linked_account(id)? && !s.snapshot()?.accounts.disabled.iter().any(|v| v == id))
    })?;
    if !enabled {
        return Err(AppError::new("account_unavailable", "账号已停用或已移除。"));
    }
    let q = service.refresh_account_checked(id, true, epoch)?;
    if q.state != QuotaState::Available {
        return Err(AppError::new(
            "account_unavailable",
            "无法确认此账号仍有可用额度，请先刷新额度。",
        ));
    }
    service.with_store(|s| {
        if epoch.is_some() {
            s.external_collaboration_epoch(epoch)?;
        }
        if !s.is_linked_account(id)?
            || s.dispatch_snapshot()?
                .accounts
                .disabled
                .iter()
                .any(|v| v == id)
        {
            return Err(AppError::new("account_unavailable", "账号已停用或已移除。"));
        }
        Ok(())
    })?;
    let result = call(&["switch", target, key])?;
    if result["accountId"]
        .as_str()
        .is_some_and(|returned| returned != key)
    {
        return Err(failure());
    }
    Ok("已向原工具提交账号切换。".into())
}

fn call(args: &[&str]) -> Result<Value, AppError> {
    let mut cmd = crate::installer::process(&executable()?);
    let mut child = cmd
        .arg("account")
        .args(args)
        .arg("--json")
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| failure())?;
    let guard = crate::process_guard::ProcessGuard::attach(&child).inspect_err(|_| {
        let _ = child.kill();
        let _ = child.wait();
    })?;
    let stdout = child.stdout.take().ok_or_else(failure)?;
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let count = stdout.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes);
        let _ = sender.send(
            count
                .ok()
                .filter(|n| *n <= 4 * 1024 * 1024)
                .and_then(|_| serde_json::from_slice::<Value>(&bytes).ok()),
        );
    });
    let result = receiver
        .recv_timeout(Duration::from_secs(20))
        .ok()
        .flatten();
    if result.is_none() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|_| failure())?;
    drop(guard);
    let output = result.filter(|_| status.success()).ok_or_else(failure)?;
    Ok(output.get("data").cloned().unwrap_or(output))
}

pub fn sync(service: &ChatService, epoch: Option<u64>) -> Result<String, AppError> {
    let platforms = call(&["platforms"])?;
    let mut success = 0;
    let mut failed = 0;
    for target in platforms
        .as_array()
        .ok_or_else(failure)?
        .iter()
        .filter_map(Value::as_str)
    {
        // 桌面端和 CLI 共用国内版账号库，只同步一次，避免显示重复账号。
        if target == "codebuddy_cn_cli" || !valid_target(target) {
            continue;
        }
        let rows = match call(&["list", target]) {
            Ok(Value::Array(rows)) => rows,
            _ => {
                failed += 1;
                continue;
            }
        };
        let mut accounts = Vec::new();
        for r in rows {
            if !is_login(target, &r) {
                continue;
            }
            let Some(id) = r["id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256 && !s.starts_with('-'))
            else {
                continue;
            };
            let name = r["name"]
                .as_str()
                .filter(|v| !v.is_empty())
                .or_else(|| r["email"].as_str())
                .unwrap_or(target);
            let name = if name.contains('@') {
                super::codex::masked(name)
            } else {
                name.chars().take(80).collect()
            };
            let plan: String = r["plan"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(80)
                .collect();
            let personal = hanaloom_core::personal_login_key(
                target,
                r["email"].as_str().unwrap_or_default(),
                &plan,
            );
            let family = if target == "antigravity_ide" {
                "antigravity"
            } else {
                target
            };
            let identity_key = if personal.is_empty() {
                format!("{family}:{id}")
            } else {
                personal
            };
            accounts.push((format!("linked:{target}:{id}"), name, plan, identity_key));
        }
        service.with_store(|s| {
            if epoch.is_some() {
                s.external_collaboration_epoch(epoch)?;
            }
            s.replace_linked_accounts(target, &accounts)
        })?;
        success += 1;
    }
    if success == 0 {
        return Err(failure());
    }
    (service.accounts_changed)(None);
    let total = service.with_store(|s| Ok(super::list(s)?.len()))?;
    Ok(format!(
        "已识别 {total} 个登录账号。{}",
        if failed > 0 {
            format!("另有 {failed} 个平台暂时无法读取。")
        } else {
            String::new()
        }
    ))
}

fn valid_target(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && !s.starts_with('-')
}

fn is_login(platform: &str, row: &Value) -> bool {
    let normalized = |s: &str| s.trim().to_ascii_lowercase().replace([' ', '_', '-'], "");
    let mode = normalized(
        row["authMode"]
            .as_str()
            .or_else(|| row["auth_mode"].as_str())
            .unwrap_or_default(),
    );
    let plan = normalized(row["plan"].as_str().unwrap_or_default());
    if row["isApiKey"] == true
        || [&mode, &plan].iter().any(|v| {
            matches!(
                v.as_str(),
                "apikey" | "api" | "gateway" | "desktopgateway" | "provider" | "第三方api"
            )
        })
    {
        return false;
    }
    if !mode.is_empty() {
        return matches!(
            mode.as_str(),
            "oauth" | "desktopoauth" | "setuptoken" | "chatgpt" | "devicecode" | "sso"
        );
    }
    // 这两个工具的旧清单也包含服务密钥。缺少认证类型时只接受登录邮箱。
    if matches!(platform, "codex" | "claude_manager") {
        return row["email"]
            .as_str()
            .and_then(|s| s.split_once('@'))
            .is_some_and(|(user, domain)| {
                !user.is_empty() && !domain.is_empty() && !domain.contains('@')
            });
    }
    row["email"]
        .as_str()
        .or_else(|| row["name"].as_str())
        .is_some_and(|s| !s.trim().is_empty())
}
pub(super) fn parts(id: &str) -> Option<(&str, &str)> {
    let (platform, key) = id.strip_prefix("linked:")?.split_once(':')?;
    (valid_target(platform) && !key.is_empty() && !key.starts_with('-')).then_some((platform, key))
}

fn timestamp(v: &Value) -> Option<u32> {
    let seconds = if let Some(n) = v.as_u64().or_else(|| v.as_str()?.parse().ok()) {
        if n > 10_000_000_000 { n / 1000 } else { n }
    } else {
        let date = chrono::DateTime::parse_from_rfc3339(v.as_str()?).ok()?;
        u64::try_from(date.timestamp()).ok()?
    };
    u32::try_from(seconds).ok().filter(|s| *s > 0)
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse::<f64>().ok())
        .filter(|n| n.is_finite())
}

/// 只映射公开的额度维度。共享套餐、模型限制和临时限速各自保留，缺字段时保留未知。
fn parse(platform: &str, snapshot: &Value, at: u32) -> AccountQuota {
    let data = &snapshot["data"];
    let mut q = AccountQuota::new(QuotaState::Unknown, at, "");
    let mut add =
        |label: &str, n: Option<f64>, unit: &str, reset: Option<u32>, expiry: Option<u32>| {
            if let Some(v) = n {
                q.amounts.push(QuotaAmount {
                    label: label.chars().take(90).collect(),
                    remaining: v.to_string(),
                    unit: unit.into(),
                    resets_at: reset,
                    expires_at: expiry,
                });
            }
        };
    for (field, label) in [
        ("hourly", "短周期"),
        ("weekly", "周周期"),
        ("fiveHour", "5 小时"),
        ("sevenDay", "7 天"),
        ("sevenDaySonnet", "Sonnet 周周期"),
        ("extraUsage", "额外用量"),
    ] {
        if let Some(v) = data.get(field) {
            add(
                label,
                number(&v["remainingPercent"])
                    .or_else(|| number(&v["usedPercent"]).map(|p| (100.0 - p).max(0.0))),
                "%",
                timestamp(&v["resetAt"]),
                None,
            );
        }
    }
    for (field, label) in [
        ("remainingCredits", "剩余积分"),
        ("totalRemainingCredits", "剩余积分"),
        ("overageCreditsRemaining", "额外积分"),
        ("resetCreditsAvailable", "可用重置次数"),
    ] {
        add(
            label,
            number(&data[field]),
            if field == "resetCreditsAvailable" {
                "次"
            } else {
                "积分"
            },
            None,
            if field == "resetCreditsAvailable" {
                timestamp(&data["resetCreditsNextExpiresAt"])
            } else {
                None
            },
        );
    }
    let expiry = timestamp(&data["nextExpiryAtMs"]);
    if let Some(n) = number(&data["expiringCredits"]) {
        let label = data["expiringWithinHours"]
            .as_u64()
            .map_or_else(|| "即将到期".into(), |hours| format!("{hours} 小时内到期"));
        add(&label, Some(n), "积分", None, expiry);
    } else {
        add(
            "24 小时内到期",
            number(&data["expiringWithin24hCredits"]),
            "积分",
            None,
            expiry,
        );
    }
    let reset = timestamp(&data["resetAt"])
        .or_else(|| timestamp(&data["resetDate"]))
        .or_else(|| timestamp(&data["billingPeriodEndAt"]))
        .or_else(|| timestamp(&data["planResetAt"]));
    for credit in data["credits"].as_array().into_iter().flatten().take(200) {
        let label = credit["credit_type"].as_str().unwrap_or("积分");
        add(label, number(&credit["credit_amount"]), "积分", None, None);
    }
    let plan = &data["plan"];
    add(
        "套餐剩余",
        number(&plan["usedPercent"]).map(|n| (100.0 - n).max(0.0)),
        "%",
        timestamp(&plan["resetDate"]),
        None,
    );
    for (field, reset_field, label) in [
        ("dailyRemainingPercent", "dailyResetAt", "日额度"),
        ("weeklyRemainingPercent", "weeklyResetAt", "周额度"),
    ] {
        add(
            label,
            number(&plan[field]),
            "%",
            timestamp(&plan[reset_field]),
            None,
        );
    }
    for (field, label) in [
        ("purchasedRemaining", "充值积分"),
        ("giftedRemaining", "赠送积分"),
    ] {
        add(label, number(&data[field]), "积分", reset, None);
    }
    for (field, label, unit) in [
        ("credits", "积分", "积分"),
        ("bonus", "奖励积分", "积分"),
        ("basic", "基础配额", ""),
        ("tokenSpend", "Token 预算", "美分"),
        ("editPredictions", "编辑预测", "次"),
    ] {
        let v = &data[field];
        let left = number(&v["remaining"])
            .or_else(|| number(&v["remainingCents"]))
            .or_else(|| Some(number(&v["total"])? - number(&v["used"])?));
        add(label, left, unit, reset, None);
    }
    add("剩余配额", number(&data["remaining"]), "", reset, None);
    let provider = &data["providerUsage"];
    add(
        "服务配额",
        number(&provider["quotaRemaining"]),
        "",
        None,
        None,
    );
    for field in ["packages", "models", "windows"] {
        let pairs: Vec<(&str, &Value)> = if let Some(array) = data[field].as_array() {
            array
                .iter()
                .take(200)
                .map(|v| {
                    (
                        v["name"]
                            .as_str()
                            .or_else(|| v["modelName"].as_str())
                            .unwrap_or("配额"),
                        v,
                    )
                })
                .collect()
        } else {
            data[field]
                .as_object()
                .into_iter()
                .flatten()
                .take(200)
                .map(|(k, v)| (k.as_str(), v))
                .collect()
        };
        for (label, v) in pairs {
            let reset = timestamp(&v["resetAt"])
                .or_else(|| timestamp(&v["reset_time"]))
                .or_else(|| timestamp(&v["resetDate"]))
                .or(reset);
            if let Some(n) = number(&v["remainingPercent"]).or_else(|| number(&v["percentage"])) {
                add(label, Some(n), "%", reset, None);
                if field == "models" && n <= 0.0 {
                    q.unavailable_models.push(label.to_owned());
                }
            } else {
                add(
                    label,
                    number(&v["remaining"]),
                    if field == "packages" { "积分" } else { "次" },
                    reset,
                    None,
                );
            }
        }
    }
    if data["unlimited"] == true {
        q.amounts.push(QuotaAmount {
            label: "配额".into(),
            remaining: "不限".into(),
            unit: String::new(),
            resets_at: None,
            expires_at: None,
        });
    }
    if provider["quotaUnlimited"] == true {
        q.amounts.push(QuotaAmount {
            label: "服务配额".into(),
            remaining: "不限".into(),
            unit: String::new(),
            resets_at: None,
            expires_at: None,
        });
    }
    let overall = number(&data["remaining"])
        .or_else(|| number(&data["remainingCredits"]))
        .or_else(|| number(&data["totalRemainingCredits"]))
        .or_else(|| number(&provider["quotaRemaining"]))
        .or_else(|| number(&data["credits"]["remaining"]));
    let windows: Vec<f64> = ["hourly", "weekly", "fiveHour", "sevenDay"]
        .iter()
        .filter_map(|key| {
            let window = &data[*key];
            number(&window["remainingPercent"])
                .or_else(|| number(&window["usedPercent"]).map(|used| 100.0 - used))
        })
        .collect();
    let state = match snapshot["status"].as_str() {
        Some("available") if data["forbidden"] == true => QuotaState::Unknown,
        Some("available")
            if data["unlimited"] == true
                || provider["quotaUnlimited"] == true
                || overall.is_some_and(|n| n > 0.0) =>
        {
            QuotaState::Available
        }
        Some("available") if overall.is_some_and(|n| n <= 0.0) => QuotaState::Exhausted,
        Some("available") if !windows.is_empty() && windows.iter().all(|r| *r > 0.0) => {
            QuotaState::Available
        }
        Some("available") if windows.iter().any(|n| *n <= 0.0) && data["extraUsage"].is_null() => {
            QuotaState::Exhausted
        }
        Some("unavailable") => QuotaState::Unsupported,
        _ => QuotaState::Unknown,
    };
    q.state = state;
    q.observed_at = timestamp(&snapshot["updatedAt"]);
    q.detail = match snapshot["status"].as_str() {
        Some("stale") => "上次读数，当前额度待确认。".into(),
        Some("failed") => "平台查询失败。".into(),
        Some("unavailable") => "此平台未提供额度。".into(),
        _ if q.amounts.is_empty() => format!("{platform} 未提供可识别的额度明细。"),
        _ if state == QuotaState::Unknown => "按额度池查看，本平台未返回统一可用状态。".into(),
        _ => String::new(),
    };
    q
}

pub(super) fn query(id: &str, force: bool, at: u32) -> Result<AccountQuota, AppError> {
    let (platform, account) = parts(id).ok_or_else(failure)?;
    let mut args = vec!["quota", platform, account];
    if force {
        args.push("--refresh");
    }
    let response = call(&args)?;
    if response["accountId"].as_str() != Some(account) {
        return Err(failure());
    }
    Ok(parse(platform, &response["quota"], at))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn login_list_excludes_keys_and_gateway_profiles() {
        assert!(!is_login(
            "codex",
            &json!({"email":"api@example.invalid","plan":"API_KEY"})
        ));
        assert!(!is_login(
            "claude_manager",
            &json!({"email":"gateway","plan":"Gateway"})
        ));
        assert!(!is_login("codex", &json!({"name":"本机配置"})));
        assert!(is_login(
            "codex",
            &json!({"email":"user@example.invalid","plan":"plus"})
        ));
        assert!(is_login(
            "claude_manager",
            &json!({"authMode":"desktop_oauth"})
        ));
    }

    #[test]
    fn expiry_and_window_reset_have_independent_times() {
        let report = parse(
            "codebuddy_cn",
            &json!({
                "status":"available", "data": {
                    "remainingCredits":31, "expiringCredits":8, "expiringWithinHours":24,
                    "nextExpiryAtMs":1735689600000_u64
                }
            }),
            1,
        );
        assert_eq!(report.state, QuotaState::Available);
        let expiring = &report.amounts[1];
        assert_eq!(expiring.remaining, "8");
        assert_eq!(expiring.expires_at, Some(1735689600));
        assert_eq!(expiring.resets_at, None);
        assert_eq!(
            timestamp(&json!("2025-01-01T08:00:00+08:00")),
            expiring.expires_at
        );
        assert_eq!(timestamp(&json!("下个月")), None);
    }

    #[test]
    fn model_pools_keep_their_own_balance_and_reset() {
        let data = json!({"credits":[{"credit_type":"AI","credit_amount":"12"}],
            "models":[{"name":"model-a","percentage":0,"reset_time":"2025-01-01T00:00:00Z"},
                      {"name":"model-b","percentage":83}]});
        let q = parse("antigravity", &json!({"status":"available","data":data}), 1);
        assert_eq!(q.state, QuotaState::Unknown);
        assert_eq!(q.unavailable_models, vec!["model-a"]);
        assert!(
            q.amounts
                .iter()
                .any(|a| a.label == "AI" && a.remaining == "12")
        );
        assert!(
            q.amounts
                .iter()
                .any(|a| a.label == "model-a" && a.resets_at == Some(1735689600))
        );
        let q = parse(
            "codex",
            &json!({"status":"stale","data":{"remaining":14}}),
            1,
        );
        assert_eq!(q.state, QuotaState::Unknown);
    }
}
