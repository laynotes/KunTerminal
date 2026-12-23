//! Keep queue validation and dispatch on the same locally discovered model.
use gpui_kit::App;
use kun_proto::AIProviderSettings;

pub(super) fn effective_provider(mut provider: AIProviderSettings, cx: &App) -> AIProviderSettings {
    if !provider.mode.trim().eq_ignore_ascii_case("openai")
        && let Some(cli) = kun_core::ai::preferred_local_cli(
            &provider.local_command,
            &cx.global::<crate::app::ai_settings::AiProviders>().local,
        )
    {
        provider.local_command = cli.command.to_owned();
    }
    provider
}
