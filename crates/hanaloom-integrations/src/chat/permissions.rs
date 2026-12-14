use hanaloom_core::{AppError, PermissionMode, permits_project_mode};

pub(super) fn validate(
    runtime: &str,
    requested: &PermissionMode,
    has_project: bool,
) -> Result<(), AppError> {
    if permits_project_mode(runtime, requested, has_project) {
        return Ok(());
    }
    Err(AppError::new(
        "permission_unsupported",
        "当前系统上的此 Agent 无法提供所选的工作范围。",
    ))
}

/// 原生沙箱的工作区始终是实际传入的工作目录。无项目时使用本轮独立目录。
pub(super) fn sandbox_mode(requested: &PermissionMode) -> &'static str {
    match requested {
        PermissionMode::ReadOnly => "read-only",
        PermissionMode::Workspace => "workspace-write",
        PermissionMode::Full => "danger-full-access",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PermissionMode::*;

    #[test]
    fn permission_is_explicit_even_without_a_project() {
        assert_eq!(sandbox_mode(&ReadOnly), "read-only");
        assert_eq!(sandbox_mode(&Workspace), "workspace-write");
        assert_eq!(sandbox_mode(&Full), "danger-full-access");
        for project in [false, true] {
            for mode in [ReadOnly, Workspace, Full] {
                assert!(validate("codex", &mode, project).is_ok());
                assert!(validate("unregistered", &mode, project).is_err());
            }
        }
    }
}
