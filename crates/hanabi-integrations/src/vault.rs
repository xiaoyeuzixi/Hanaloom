use hanabi_core::AppError;
use zeroize::Zeroizing;

// 已保存的凭据以此名称索引，产品改名时仍沿用原键。
const SERVICE: &str = "HanaBi Orchestrator";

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
    match keyring::Entry::new(SERVICE, id).and_then(|e| e.delete_credential()) {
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
