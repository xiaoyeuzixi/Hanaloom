use hanaloom_core::git_work::{studio::*, workspace::*};
use hanaloom_core::*;
use std::path::PathBuf;
use ts_rs::TS;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = ts_rs::Config::default();
    let declarations = [
        Theme::decl(&config),
        Language::decl(&config),
        WindowCloseBehavior::decl(&config),
        DesktopTools::decl(&config),
        View::decl(&config),
        SettingsTab::decl(&config),
        NavigationOrigin::decl(&config),
        PermissionMode::decl(&config),
        RuntimeKind::decl(&config),
        ReasoningEffort::decl(&config),
        ReasoningPreset::decl(&config),
        PresetPackage::decl(&config),
        CatalogPreview::decl(&config),
        PresetOrigin::decl(&config),
        PresetMatch::decl(&config),
        ModelPresetMatch::decl(&config),
        CapabilitySource::decl(&config),
        RunModelPreset::decl(&config),
        MemberBinding::decl(&config),
        ExtensionKind::decl(&config),
        ExtensionEntry::decl(&config),
        LocalSkill::decl(&config),
        ExtensionTool::decl(&config),
        Member::decl(&config),
        PromptMode::decl(&config),
        TeamPrompt::decl(&config),
        PromptLayer::decl(&config),
        SessionPrompts::decl(&config),
        Team::decl(&config),
        TaskMode::decl(&config),
        TaskSource::decl(&config),
        WorkTask::decl(&config),
        TaskRun::decl(&config),
        PlanPosition::decl(&config),
        TaskMemberActivity::decl(&config),
        TaskResults::decl(&config),
        Project::decl(&config),
        DeletionEntry::decl(&config),
        Session::decl(&config),
        ValidationSession::decl(&config),
        ChatDraft::decl(&config),
        Snapshot::decl(&config),
        LoginProfile::decl(&config),
        AccountSettings::decl(&config),
        AccountLabel::decl(&config),
        QuotaState::decl(&config),
        QuotaAmount::decl(&config),
        AccountQuota::decl(&config),
        AccountRow::decl(&config),
        Command::decl(&config),
        Mutation::decl(&config),
        AppError::decl(&config),
        AppUpdateAction::decl(&config),
        AppUpdateStatus::decl(&config),
        AppUpdateSnapshot::decl(&config),
        maintenance::RunCacheAction::decl(&config),
        maintenance::RunCacheResult::decl(&config),
        maintenance::VoicePackAction::decl(&config),
        maintenance::VoicePackStatus::decl(&config),
        maintenance::VoicePackSnapshot::decl(&config),
        maintenance::DictationEvent::decl(&config),
        ChatStatus::decl(&config),
        ChatRole::decl(&config),
        ChatEntry::decl(&config),
        DroppedAttachment::decl(&config),
        ChatImage::decl(&config),
        SearchProvider::decl(&config),
        SearchConnection::decl(&config),
        SearchEvidence::decl(&config),
        WebSource::decl(&config),
        WebPage::decl(&config),
        ExternalMcpAccess::decl(&config),
        ChangeGroup::decl(&config),
        WorkspaceQuery::decl(&config),
        StudioChoice::decl(&config),
        StudioHunk::decl(&config),
        StudioPick::decl(&config),
        StudioQuery::decl(&config),
        StudioAction::decl(&config),
        StudioChange::decl(&config),
        StudioFile::decl(&config),
        StudioVersion::decl(&config),
        StudioResult::decl(&config),
        StudioReceipt::decl(&config),
        StudioEvent::decl(&config),
        StudioRun::decl(&config),
        StudioTracking::decl(&config),
        DecisionRule::decl(&config),
        DecisionDraft::decl(&config),
        DecisionState::decl(&config),
        Decision::decl(&config),
        AnalysisMember::decl(&config),
        AnalysisSource::decl(&config),
        SourceKind::decl(&config),
        Finding::decl(&config),
        FindingKind::decl(&config),
        StudioAnalysis::decl(&config),
        WorkspaceEntry::decl(&config),
        WorkspaceRoot::decl(&config),
        WorkspaceChange::decl(&config),
        TurnFile::decl(&config),
        WorkspaceAction::decl(&config),
        WorkspaceResult::decl(&config),
        browser::BrowserKind::decl(&config),
        browser::BrowserCommand::decl(&config),
        browser::BrowserPage::decl(&config),
        browser::BrowserTab::decl(&config),
        browser::BrowserBounds::decl(&config),
        browser::BrowserControlCommand::decl(&config),
        browser::BrowserControlState::decl(&config),
        browser::TaskBrowserTarget::decl(&config),
        browser::BrowserTarget::decl(&config),
        desktop::DesktopWindow::decl(&config),
        desktop::DesktopCommand::decl(&config),
        desktop::DesktopTarget::decl(&config),
        desktop::DesktopState::decl(&config),
        control_history::ControlSurface::decl(&config),
        control_history::ControlOutcome::decl(&config),
        control_history::ControlReceipt::decl(&config),
        control_history::ControlHistoryPage::decl(&config),
        AgentLink::decl(&config),
        TeamPost::decl(&config),
        PlanMember::decl(&config),
        TeamPlan::decl(&config),
        AgentSignalKind::decl(&config),
        AgentSignal::decl(&config),
        AgentWait::decl(&config),
        AgentFlow::decl(&config),
        ChatRun::decl(&config),
        UsageModel::decl(&config),
        UsageTotals::decl(&config),
        ModelUsage::decl(&config),
        AgentUsage::decl(&config),
        RunUsagePoint::decl(&config),
        UsageOverview::decl(&config),
        RequestUsage::decl(&config),
        SessionUsage::decl(&config),
        ChatSupplement::decl(&config),
        QueueAction::decl(&config),
        QueuedMessage::decl(&config),
        QueueEdit::decl(&config),
        ChatPage::decl(&config),
        HistoryCursor::decl(&config),
        HistoryQuery::decl(&config),
        HistoryHit::decl(&config),
        HistoryResults::decl(&config),
        DocumentSection::decl(&config),
        DocumentPart::decl(&config),
        ConversationDocument::decl(&config),
        ChatStart::decl(&config),
        ChatStarted::decl(&config),
        TraceKind::decl(&config),
        StepPhase::decl(&config),
        ToolActivity::decl(&config),
        ActivityRow::decl(&config),
        RunTrace::decl(&config),
        MemberInspection::decl(&config),
        ApiProtocol::decl(&config),
        AuthKind::decl(&config),
        CredentialRef::decl(&config),
        ModelEntry::decl(&config),
        ModelCapabilities::decl(&config),
        Provider::decl(&config),
        ProviderReferenceKind::decl(&config),
        ProviderReferenceGroup::decl(&config),
        ModelSelection::decl(&config),
        ToolModels::decl(&config),
        ModelSettings::decl(&config),
        NativeModelSelection::decl(&config),
        NativeProfile::decl(&config),
        RuntimeEntry::decl(&config),
        IntegrationInventory::decl(&config),
        SaveProviderInput::decl(&config),
        ModelTestResult::decl(&config),
        ToolInstallation::decl(&config),
        ToolOperationKind::decl(&config),
        ToolOperation::decl(&config),
        ToolUpdateStatus::decl(&config),
        ToolUpdate::decl(&config),
    ];
    let mut output =
        String::from("// 由 Rust 契约生成，请运行 npm run types:generate，勿手动修改。\n\n");
    for declaration in declarations {
        output.push_str("export ");
        output.push_str(&declaration);
        output.push_str("\n\n");
    }
    output.pop();
    // 模型目录由 Rust 和前端共用。只生成反序列化时补齐的默认字段，避免复制整份目录。
    let raw: serde_json::Value =
        serde_json::from_str(include_str!("../../../../catalog/model-presets.json"))?;
    let mut defaults = serde_json::Map::new();
    let mut presets = Vec::new();
    for (i, preset) in reasoning_presets().iter().enumerate() {
        let item = raw["presets"][i].as_object().ok_or("模型预设须为对象")?;
        let fields = serde_json::to_value(preset)?;
        for (key, value) in fields.as_object().ok_or("模型预设须为对象")? {
            if !item.contains_key(key) {
                defaults.insert(key.clone(), value.clone());
            }
        }
        presets.push((item, fields));
    }
    // 目录升级时拒绝未知字段、依赖单条记录的默认值或其他无法由前端等价还原的转换。
    for (item, expected) in presets {
        let mut merged = defaults.clone();
        merged.extend(item.clone());
        if serde_json::Value::Object(merged) != expected {
            return Err("模型预设字段与前端目录不一致。".into());
        }
    }
    output.push_str(
        "\nimport catalog from \"../../../catalog/model-presets.json\" with { type: \"json\" };\n\n\
         export const presetVersion = catalog.version;\n\
         export const reasoningPresets = catalog.presets.map((preset) => ({\n",
    );
    for (key, value) in defaults {
        output.push_str(&format!("  {key}: {value},\n"));
    }
    output.push_str("  ...preset,\n} as ReasoningPreset));\n");
    // 派生器的字段文档可能留下行尾空格，统一清理后再比较或写盘。
    let output = output
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../app/src/generated/contracts.ts");
    if std::env::args().any(|a| a == "--check") {
        if std::fs::read_to_string(&path)? != output {
            return Err("类型契约已过期，请重新生成。".into());
        }
    } else {
        std::fs::create_dir_all(path.parent().ok_or("生成目录不存在")?)?;
        std::fs::write(path, output)?;
    }
    Ok(())
}
