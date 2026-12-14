use hanaloom_core::{
    AppError, Command, CredentialRef, ModelEntry, Mutation, Provider, SaveProviderInput, Snapshot,
    Store,
};
use zeroize::Zeroizing;

fn commit(
    store: &mut Store,
    expected_revision: u32,
    provider: Provider,
) -> Result<Snapshot, AppError> {
    store.apply(Mutation {
        expected_revision,
        command: Command::SaveProvider {
            provider,
            runtime_ids: None,
        },
    })
}

pub fn find(snapshot: &Snapshot, id: &str) -> Result<Provider, AppError> {
    find_ref(snapshot, id).cloned()
}

pub(crate) fn find_ref<'a>(snapshot: &'a Snapshot, id: &str) -> Result<&'a Provider, AppError> {
    snapshot
        .providers
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| AppError::new("provider_missing", "原模型服务已移除，请重新选择模型。"))
}

// 获取目录和保存使用同一套连接校验。只有保存路径可以写入凭据管理器。
fn connection(
    old: Option<&Provider>,
    input: &SaveProviderInput,
    key: &str,
) -> Result<Provider, AppError> {
    if old.is_some_and(|provider| !hanaloom_core::provider_assignable(provider)) {
        return Err(AppError::new(
            "native_readonly",
            "复用服务的连接参数由原工具管理。请重新复用，或新建独立服务。",
        ));
    }
    let base_url = crate::http::normalize_url(&input.base_url)?;
    if uuid::Uuid::parse_str(&input.id).is_err()
        || base_url.len() > 2048
        || key.len() > 16384
        || key.chars().any(char::is_control)
    {
        return Err(AppError::new(
            "invalid_provider",
            "请填写有效的服务名称、地址和密钥。",
        ));
    }
    let credential = if input.no_auth {
        CredentialRef::None
    } else if !key.is_empty() {
        CredentialRef::Vault {
            id: uuid::Uuid::new_v4().to_string(),
        }
    } else if let Some(old) = old.filter(|p| p.credential != CredentialRef::None) {
        if old.base_url != base_url
            || old.protocol != input.protocol
            || old.auth_kind != input.auth_kind
        {
            return Err(AppError::new(
                "credential_reentry",
                "更改地址或认证方式时，请重新填写密钥，或重新复用本机配置。",
            ));
        }
        old.credential.clone()
    } else {
        return Err(AppError::new(
            "credential_required",
            "请填写密钥；本地免密服务可选择无需密钥。",
        ));
    };
    Ok(Provider {
        id: input.id.clone(),
        name: input.name.trim().into(),
        base_url,
        protocol: input.protocol.clone(),
        auth_kind: input.auth_kind.clone(),
        credential,
        models: vec![],
        source: "manual".into(),
        tool_catalog_loaded: false,
    })
}

/// 只为这一次目录查询准备连接。尚未保存的密钥只随请求存活。
pub fn prepare_discovery(
    snapshot: &Snapshot,
    mut input: SaveProviderInput,
) -> Result<(Provider, Zeroizing<String>), AppError> {
    let key = Zeroizing::new(input.api_key.take().unwrap_or_default());
    let old = snapshot.providers.iter().find(|p| p.id == input.id);
    let provider = connection(old, &input, &key)?;
    let secret = if input.no_auth || key.is_empty() {
        resolve(&provider)?
    } else {
        key
    };
    Ok((provider, secret))
}

pub fn save(
    store: &mut Store,
    expected_revision: u32,
    mut input: SaveProviderInput,
) -> Result<Snapshot, AppError> {
    let key = Zeroizing::new(input.api_key.take().unwrap_or_default());
    let snapshot = store.snapshot()?;
    if snapshot.revision != expected_revision {
        return Err(AppError::new("conflict", "配置已变化，请刷新后保存。"));
    }
    let old = snapshot.providers.iter().find(|p| p.id == input.id);
    let mut provider = connection(old, &input, &key)?;
    if provider.name.is_empty() || input.name.chars().count() > 80 {
        return Err(AppError::new("invalid_provider", "请填写有效的服务名称。"));
    }
    if input.models.len() > 5000
        || input
            .models
            .iter()
            .any(|m| !matches!(m.source.as_str(), "manual" | "discovered") || m.name.len() > 512)
    {
        return Err(AppError::new(
            "invalid_model",
            "请检查模型数量、名称和来源。",
        ));
    }
    provider.models = merge(old.map_or(&[], |p| p.models.as_slice()), input.models);
    let credential = provider.credential.clone();
    let writing = !key.is_empty() && !input.no_auth;
    if writing && let CredentialRef::Vault { id } = &credential {
        crate::vault::put(id, &key)?;
    }
    let result = store.apply(Mutation {
        expected_revision,
        command: Command::SaveProvider {
            provider,
            runtime_ids: input.runtime_ids,
        },
    });
    match &result {
        Ok(_) => {
            if let Some(old) = old
                && old.credential != credential
            {
                cleanup(&old.credential);
            }
        }
        Err(_) => {
            if writing {
                cleanup(&credential);
            }
        }
    }
    result
}

fn cleanup(credential: &CredentialRef) {
    if let CredentialRef::Vault { id } = credential {
        let _ = crate::vault::remove(id);
    }
}

pub fn import_native(
    store: &mut Store,
    expected_revision: u32,
    native_id: &str,
) -> Result<Snapshot, AppError> {
    import_native_models(store, expected_revision, native_id, vec![])
}

pub fn import_native_models(
    store: &mut Store,
    expected_revision: u32,
    native_id: &str,
    additions: Vec<ModelEntry>,
) -> Result<Snapshot, AppError> {
    import_native_catalog(store, expected_revision, native_id, additions, false)
}

fn import_native_catalog(
    store: &mut Store,
    expected_revision: u32,
    native_id: &str,
    additions: Vec<ModelEntry>,
    replace_tool_catalog: bool,
) -> Result<Snapshot, AppError> {
    let candidate = crate::native::scan()
        .profiles
        .into_iter()
        .find(|p| p.public.id == native_id && p.public.importable)
        .ok_or_else(|| {
            AppError::new(
                "native_missing",
                "该配置不能直接复用，请重新扫描或在原工具中完成 API 配置。",
            )
        })?;
    let snapshot = store.snapshot()?;
    let old = snapshot
        .providers
        .iter()
        .find(|p| matches!(&p.credential,CredentialRef::Native {id} if id == native_id));
    let models = candidate.public.models.clone();
    let existing: Vec<_> = old
        .into_iter()
        .flat_map(|p| &p.models)
        .filter(|m| !replace_tool_catalog || m.source != "native")
        .cloned()
        .collect();
    let base_url = crate::http::normalize_url(&candidate.base_url)?;
    let tool_catalog_loaded = replace_tool_catalog
        || old.is_some_and(|p| {
            p.tool_catalog_loaded
                && p.base_url == base_url
                && p.protocol == candidate.public.protocol
                && p.auth_kind == candidate.auth_kind
        });
    let provider = Provider {
        id: old
            .map(|p| p.id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        name: candidate.public.name,
        base_url,
        protocol: candidate.public.protocol,
        auth_kind: candidate.auth_kind,
        credential: CredentialRef::Native {
            id: native_id.into(),
        },
        models: merge(&merge(&existing, models), additions),
        source: "native".into(),
        tool_catalog_loaded,
    };
    commit(store, expected_revision, provider)
}

/// 只发现一个原生连接；网络阶段不持有 Store，结果按发起版本提交。
pub async fn discover_native(native_id: String) -> Result<(Provider, Vec<ModelEntry>), AppError> {
    let candidate = tokio::task::spawn_blocking(move || {
        crate::native::scan()
            .profiles
            .into_iter()
            .find(|p| p.public.id == native_id && p.public.importable)
            .ok_or_else(|| {
                AppError::new(
                    "native_missing",
                    "此连接没有可复用的 API 凭据，请先在原工具中配置。",
                )
            })
    })
    .await
    .map_err(|_| AppError::new("worker", "读取工具配置失败。"))??;
    let provider = Provider {
        id: String::new(),
        name: candidate.public.name,
        base_url: crate::http::normalize_url(&candidate.base_url)?,
        protocol: candidate.public.protocol,
        auth_kind: candidate.auth_kind,
        credential: CredentialRef::Native {
            id: candidate.public.id,
        },
        models: vec![],
        source: "native".into(),
        tool_catalog_loaded: false,
    };
    let models = crate::http::discover(&provider, &candidate.secret).await?;
    Ok((provider, models))
}

pub fn finish_native_discovery(
    store: &mut Store,
    revision: u32,
    provider: &Provider,
    models: Vec<ModelEntry>,
) -> Result<Snapshot, AppError> {
    // 重读并核对认证与目的地，拒绝将旧目录提交到已更换的连接。
    let _secret = resolve(provider)?;
    let CredentialRef::Native { id } = &provider.credential else {
        return Err(AppError::new("native_missing", "缺少原生配置引用。"));
    };
    import_native_models(store, revision, id, models)
}

pub fn finish_tool_discovery(
    store: &mut Store,
    revision: u32,
    provider: &Provider,
    models: Vec<ModelEntry>,
) -> Result<Snapshot, AppError> {
    let _secret = resolve(provider)?;
    let CredentialRef::Native { id } = &provider.credential else {
        return Err(AppError::new("native_missing", "缺少原生配置引用。"));
    };
    // 成功刷新后替换旧工具目录；接口目录和手工型号保留在服务设置中。
    import_native_catalog(store, revision, id, models, true)
}

pub fn resolve(provider: &Provider) -> Result<Zeroizing<String>, AppError> {
    match &provider.credential {
        CredentialRef::None => Ok(Zeroizing::new(String::new())),
        CredentialRef::Vault { id } => crate::vault::get(id),
        CredentialRef::Native { id } => {
            let candidate = crate::native::scan()
                .profiles
                .into_iter()
                .find(|p| &p.public.id == id)
                .ok_or_else(|| AppError::new("native_missing", "原工具配置已移除，请重新复用。"))?;
            resolve_candidate(provider, candidate)
        }
    }
}

pub fn resolve_candidate(
    provider: &Provider,
    candidate: crate::native::NativeCandidate,
) -> Result<Zeroizing<String>, AppError> {
    // 原配置改变目的地址后，必须重新导入，不能把新凭据交给旧地址。
    if !candidate.public.importable
        || crate::http::normalize_url(&candidate.base_url)? != provider.base_url
        || candidate.public.protocol != provider.protocol
        || candidate.auth_kind != provider.auth_kind
        || !matches!(&provider.credential,CredentialRef::Native {id} if id == &candidate.public.id)
    {
        return Err(AppError::new(
            "native_changed",
            "原生连接配置已变化，请在设置中重新复用后测试。",
        ));
    }
    Ok(candidate.secret)
}

pub use hanaloom_core::merge_models as merge;

pub fn add_models(
    store: &mut Store,
    revision: u32,
    id: &str,
    additions: Vec<ModelEntry>,
) -> Result<Snapshot, AppError> {
    let mut provider = find(&store.snapshot()?, id)?;
    provider.models = merge(&provider.models, additions);
    commit(store, revision, provider)
}

pub fn remove(store: &mut Store, revision: u32, id: &str) -> Result<Snapshot, AppError> {
    let old = find(&store.snapshot()?, id)?;
    let result = store.apply(Mutation {
        expected_revision: revision,
        command: Command::RemoveProvider {
            provider_id: id.into(),
        },
    })?;
    cleanup(&old.credential);
    Ok(result)
}
