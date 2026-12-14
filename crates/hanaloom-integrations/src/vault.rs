use hanaloom_core::AppError;
use zeroize::Zeroizing;

// 新凭据使用当前名称。旧版用户不需要重新输入密钥。
const SERVICE: &str = "Hanaloom";
const PREVIOUS_SERVICE: &str = "HanaBi Orchestrator";

#[cfg(windows)]
pub fn put(id: &str, secret: &str) -> Result<(), AppError> {
    keyring::Entry::new(SERVICE, id)
        .and_then(|e| e.set_password(secret))
        .map_err(|_| {
            AppError::new(
                "credential_store",
                "无法写入 Windows 凭据管理器，密钥未保存。",
            )
        })
}

#[cfg(windows)]
pub fn get(id: &str) -> Result<Zeroizing<String>, AppError> {
    keyring::Entry::new(SERVICE, id)
        .and_then(|e| e.get_password())
        .or_else(|error| match error {
            keyring::Error::NoEntry => keyring::Entry::new(PREVIOUS_SERVICE, id)?.get_password(),
            other => Err(other),
        })
        .map(Zeroizing::new)
        .map_err(|_| {
            AppError::new(
                "credential_missing",
                "凭据不存在或无法读取，请重新填写密钥。",
            )
        })
}

#[cfg(windows)]
pub fn remove(id: &str) -> Result<(), AppError> {
    // 删除时先处理旧索引，避免新凭据删除后回退到过期值。
    for service in [PREVIOUS_SERVICE, SERVICE] {
        remove_from(service, id)?;
    }
    Ok(())
}

#[cfg(windows)]
fn remove_from(service: &str, id: &str) -> Result<(), AppError> {
    match keyring::Entry::new(service, id).and_then(|e| e.delete_credential()) {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(AppError::new(
            "credential_store",
            "Windows 凭据清理未完成。",
        )),
    }
}

#[cfg(not(windows))]
pub fn put(_: &str, _: &str) -> Result<(), AppError> {
    Err(AppError::new("platform", "当前凭据后端仅支持 Windows。"))
}
#[cfg(not(windows))]
pub fn get(_: &str) -> Result<Zeroizing<String>, AppError> {
    Err(AppError::new("platform", "当前凭据后端仅支持 Windows。"))
}
#[cfg(not(windows))]
pub fn remove(_: &str) -> Result<(), AppError> {
    Err(AppError::new("platform", "当前凭据后端仅支持 Windows。"))
}
