//! The list reflects saved providers only. Drafts live in the editor.
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button as NativeButton, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Disableable, Icon, Sizable};
use gpui_kit::{
    Anchor, AnyElement, App, Context, FontWeight, SharedString, WeakEntity, Window, div,
    prelude::*, px,
};
use kun_proto::AiApiProvider;

use super::{AiProviders, AiSettingsUi, KunTerminalApp, action_button};
use crate::brand::Brand;
use crate::i18n::{english, tr};
use crate::theme::KunTheme;
use crate::views::controls::{Button, brand_icon, compact_button, icon_button};

type ProviderAction = fn(&mut KunTerminalApp, String, &mut Window, &mut Context<KunTerminalApp>);

fn t(zh: &'static str, en: &'static str) -> &'static str {
    if english() { en } else { zh }
}

fn address_label(url: &str) -> &str {
    // Legacy addresses can include credentials. Don't repeat those in the
    // list, tooltips, or accessibility labels.
    let address = url.trim().split(['?', '#']).next().unwrap_or_default();
    if address.is_empty() {
        return tr("默认服务地址");
    }
    address.rsplit_once('@').map_or(address, |(_, host)| host)
}

pub(super) fn render(
    form: &AiSettingsUi,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    cx: &App,
) -> AnyElement {
    let catalog = cx.global::<AiProviders>();
    let add = action_button(
        compact_button("ai-add-provider", tr("新增提供商"))
            .primary()
            .icon(IconName::Plus)
            .disabled(catalog.saving),
        app,
        |app, window, cx| app.new_provider_draft(window, cx),
    );
    // api_providers() includes a virtual default for old single-provider
    // configs. An untouched profile should have no placeholder row.
    if !catalog.has_configured_api() {
        return div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .p(px(24.))
            .text_xs()
            .text_color(theme.secondary_text())
            .child(t("尚未添加 API 提供商", "No API providers yet"))
            .child(add)
            .into_any_element();
    }

    let providers = catalog.api_providers();
    let active_id = catalog.active_api_id();
    let header = div()
        .id("ai-provider-list-header")
        .test_support()
        .flex_shrink_0()
        .px(px(14.))
        .pt(px(10.))
        .pb(px(6.))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(6.))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.secondary_text())
                .child(format!(
                    "{} ({})",
                    t("已配置的提供商", "Configured providers"),
                    providers.len()
                )),
        )
        .child(add);
    let rows = div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .px(px(14.))
        .pb(px(14.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .children(providers.iter().map(|provider| {
            let active = catalog.using_openai() && active_id.as_ref() == Some(&provider.id);
            let model = if active && !catalog.current.openai_model.trim().is_empty() {
                catalog.current.openai_model.as_str()
            } else {
                provider.models.first().map(String::as_str).unwrap_or("")
            };
            provider_row(provider, model, active, form, app, theme, catalog.saving)
        }));
    div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(header)
        .child(rows.overflow_y_scrollbar().id("ai-provider-list-scroll"))
        .into_any_element()
}

fn provider_row(
    provider: &AiApiProvider,
    model: &str,
    active: bool,
    form: &AiSettingsUi,
    app: &WeakEntity<KunTerminalApp>,
    theme: &KunTheme,
    saving: bool,
) -> AnyElement {
    let id = &provider.id;
    let key = |kind: &str| SharedString::from(format!("ai-provider-{kind}-{id}"));
    let testing = form.testing_provider.as_ref() == Some(id);
    let brand = Brand::from_api_provider(
        &provider.kind,
        &provider.name,
        &provider.base_url,
        &provider.models,
    );
    let name = if provider.name.trim().is_empty() {
        tr(brand.label())
    } else {
        provider.name.trim()
    };
    let address = address_label(&provider.base_url);
    let model = if model.is_empty() {
        tr("未选择模型")
    } else {
        model
    };
    let summary = Button::new(
        NativeButton::new(key("row"))
            .xsmall()
            .w_full()
            .h(px(44.))
            .px(px(6.))
            .accessibility_label(name.to_owned()),
    )
    .ghost()
    .tooltip(format!("{name} · {model}\n{address}"))
    .disabled(saving || testing)
    .child(
        div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(brand_icon(brand, px(20.), theme).flex_shrink_0())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(name.to_owned()),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.secondary_text())
                            .truncate()
                            .child(address.to_owned()),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(theme.secondary_text())
                    .child(model.to_owned()),
            ),
    );
    let edit = {
        let id = id.clone();
        move |app: &mut KunTerminalApp, window: &mut Window, cx: &mut Context<KunTerminalApp>| {
            app.edit_provider(id.clone(), window, cx);
        }
    };
    let status = if active {
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(5.))
            .bg(theme.primary_soft)
            .text_color(theme.accent_text())
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .child(Icon::new(IconName::Check).size(px(13.)))
            .child(t("当前使用", "Active"))
            .into_any_element()
    } else {
        let activate_id = id.clone();
        action_button(
            compact_button(key("activate"), tr("设为当前"))
                .outline()
                .disabled(saving || testing),
            app,
            move |app, window, cx| app.activate_provider(activate_id.clone(), window, cx),
        )
        .into_any_element()
    };
    let menu = {
        let app = app.clone();
        let id = id.clone();
        let busy = form.testing_provider.is_some();
        icon_button(
            key("more"),
            IconName::Ellipsis,
            t("更多操作", "More actions"),
        )
        .loading(testing)
        .disabled(saving || testing)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let item = |label: &'static str, icon: IconName, action: ProviderAction| {
                let app = app.clone();
                let id = id.clone();
                PopupMenuItem::new(label)
                    .icon(Icon::new(icon))
                    .on_click(move |_, window, cx| {
                        let _ = app.update(cx, |app, cx| action(app, id.clone(), window, cx));
                    })
            };
            menu.item(
                item(
                    tr("测试连接"),
                    IconName::Activity,
                    KunTerminalApp::test_saved_provider,
                )
                .disabled(busy),
            )
            .item(item(
                t("复制配置", "Duplicate"),
                IconName::Copy,
                KunTerminalApp::duplicate_provider,
            ))
            .separator()
            .item(
                item(
                    tr("删除提供商"),
                    IconName::Trash,
                    KunTerminalApp::confirm_delete_provider,
                )
                .danger(),
            )
        })
    };

    div()
        .flex_shrink_0()
        .flex()
        .flex_wrap()
        .justify_end()
        .items_center()
        .gap(px(6.))
        .px(px(6.))
        .py(px(4.))
        .rounded(px(7.))
        .border_1()
        .border_color(theme.line_soft)
        .child(
            div()
                .flex_basis(px(256.))
                .flex_grow(1.)
                .min_w_0()
                .child(action_button(summary, app, edit.clone())),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(status)
                .child(action_button(
                    icon_button(key("edit"), IconName::Pencil, tr("编辑"))
                        .disabled(saving || testing),
                    app,
                    edit,
                ))
                .child(menu),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_summary_omits_url_credentials() {
        assert_eq!(
            address_label("https://user:pass@localhost:1234/v1?key=test#secret"),
            "localhost:1234/v1"
        );
        assert_eq!(
            address_label("https://example.org/v1?foo=bar"),
            "https://example.org/v1"
        );
        assert_eq!(address_label(""), tr("默认服务地址"));
    }
}
