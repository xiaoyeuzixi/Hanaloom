pub mod accounts;
pub mod catalog;
pub mod chat;
pub mod chat_service;
pub mod diagnostics;
pub mod extensions;
pub mod http;
pub mod installer;
pub mod native;
pub mod preset_feed;
mod process_guard;
pub mod providers;
pub mod research;
pub mod run_cache;
mod stdio_rpc;
pub mod tool_lifecycle;
pub mod tool_models;
pub mod vault;
#[cfg(windows)]
pub mod workspace_host;

pub fn inventory(
    presets: &[hanaloom_core::ReasoningPreset],
    runtimes: Vec<hanaloom_core::RuntimeEntry>,
) -> hanaloom_core::IntegrationInventory {
    let scan = native::scan();
    hanaloom_core::IntegrationInventory {
        runtimes,
        profiles: scan
            .profiles
            .into_iter()
            .map(|mut p| {
                p.public.model = p.current_model;
                p.public.preset_matches = hanaloom_core::PresetMatcher::for_service(
                    &p.public.protocol,
                    &p.base_url,
                    &p.public.id,
                    &[],
                    presets,
                )
                .project(&p.public.models);
                p.public
            })
            .collect(),
        warnings: scan.warnings,
    }
}
pub mod browser_tool;
pub mod desktop_tool;
