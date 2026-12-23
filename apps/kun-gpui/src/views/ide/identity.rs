use super::*;
use crate::terminal_view::TerminalView;
use kun_core::ai::SwitchActionInfo;

fn action_label(action: &SwitchActionInfo) -> String {
    let strategy = if action.strategy_display == "sudo -i" {
        format!("{}  ·  {}", action.target_user, action.strategy_display)
    } else {
        action.strategy_display.clone()
    };
    let mut label = if action.name == action.strategy_display || action.name == action.target_user {
        strategy
    } else {
        format!("{}  ·  {strategy}", action.name)
    };
    if action.is_default {
        label = format!("{}  ·  {label}", tr("登录时运行"));
    }
    label
}

pub(super) fn user_menu(
    state: &IdeState,
    terminal: Option<&TerminalView>,
    theme: &KunTheme,
    app: &WeakEntity<KunTerminalApp>,
) -> AnyElement {
    let Some(profile) = &state.profile else {
        return div().into_any_element();
    };
    let app = app.clone();
    let host = profile.id.clone();
    let login = profile.username.clone();
    let session = terminal.map(|view| view.session_id.clone());
    let user = match terminal {
        Some(view) => view.reported_user(),
        None => Some(state.user.as_str()),
    };
    let label = user
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{} {login}", tr("登录账号")));
    let tip = if terminal.is_some() {
        tr("切换终端用户")
    } else {
        tr("切换远端文件用户")
    };
    let file_switch = state.file_switch.clone();
    let button = micro_button(
        if terminal.is_some() {
            "ide-terminal-user"
        } else {
            "ide-user"
        },
        label.clone(),
    )
    .ghost()
    .icon(IconName::User)
    .px(px(4.0))
    .max_w(px(128.0))
    .tooltip(format!("{tip}  ·  {label}"))
    .dropdown_caret(true)
    .disabled(
        state.busy || terminal.is_some_and(|v| matches!(v.shell_os.as_str(), "windows" | "macos")),
    )
    .when(user == Some("root"), |b| {
        b.bg(theme.danger_soft)
            .text_color(theme.error_text())
            .tint(theme.danger_soft, theme.error_text())
    })
    .when(user.is_some_and(|u| u != "root" && u != login), |b| {
        b.bg(theme.primary_soft)
            .text_color(theme.accent_text())
            .tint(theme.primary_soft, theme.accent_text())
    });
    let current = user.map(str::to_owned);
    button
        .dropdown_menu(move |mut menu, _, cx| {
            let options = app
                .read_with(cx, |app, _| app.ide_switch_actions(&host))
                .unwrap_or_default();
            menu = menu.scrollable(true).label(tip);
            if session.is_some() {
                if options.is_empty() {
                    menu =
                        menu.item(PopupMenuItem::new(tr("此主机暂无切换用户命令")).disabled(true));
                }
            } else {
                let active = file_switch.is_none() && current.as_ref() == Some(&login);
                let item = IdeAction::SwitchFiles(host.clone(), None);
                let owner = app.clone();
                menu = menu.item(
                    PopupMenuItem::new(format!("{}  ·  {login}", tr("登录账号")))
                        .icon(Icon::new(if active {
                            IconName::Check
                        } else {
                            IconName::User
                        }))
                        .disabled(active)
                        .on_click(move |_, window, cx| dispatch(&owner, item.clone(), window, cx)),
                );
            }
            for action in options {
                let active = if session.is_some() {
                    current.as_ref() == Some(&action.target_user)
                } else {
                    file_switch.as_ref() == Some(&action)
                };
                let icon = if active {
                    IconName::Check
                } else if action.is_default {
                    IconName::UserCheck
                } else {
                    IconName::User
                };
                let label = action_label(&action);
                let item = if let Some(session) = &session {
                    IdeAction::SwitchTerminal(session.clone(), action)
                } else {
                    IdeAction::SwitchFiles(host.clone(), Some(action))
                };
                let owner = app.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .icon(Icon::new(icon))
                        .disabled(active)
                        .on_click(move |_, window, cx| dispatch(&owner, item.clone(), window, cx)),
                );
            }
            if session.is_none() {
                menu = menu.separator().item(menu_item(
                    tr("临时 sudo 用户…"),
                    IconName::User,
                    IdeAction::Prompt(IdePromptKind::User),
                    &app,
                ));
            }
            menu
        })
        .into_any_element()
}
