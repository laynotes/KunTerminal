### Command history and frequency statistics

- **Command history is on by default.** Upgrades preserve a saved opt-out. All windows share the last 500 commands, encrypted on this device. Turn recording off in **Settings → Quick Actions**, or start a command with a space to skip it.
- **Frequency** shows commands used at least 5 times within the current filters. Sort by count or most recent use. Click **At least 5 uses** to change the minimum, or enter any value from 1 to 500 in **Quick Actions**. Returning from **Records** restores your filters and scroll position.
- Convert a history entry to a quick command or a single-line alias. Duplicate commands trigger a warning, and aliases created from history start disabled. Remove sensitive arguments before saving. Plain commands and aliases are stored separately as plain text in your configuration.

### AI provider management

- View and switch providers under **AI → Providers → API providers**. Add and edit providers in a separate dialog. Only the first provider defaults to active. Duplicating a provider omits the API key and custom headers.
- **Test connection** checks the model list endpoint and shows response time. Search the fetched list or enter a model name manually. Enable **Multimodal** to send images to compatible models.
- Advanced settings now include request timeouts and custom headers. API keys and header values are encrypted on disk. Changing the service address or provider type prevents reuse of the previous credentials.

### Settings and background sessions

- **Shortcuts** is now **Quick Actions**, with controls for command history, automatic alias application and keyboard shortcuts. You can still apply aliases manually to the current session when automatic application is off.
- SSH keepalive and reconnect settings, the concurrent transfer limit and terminal font now save automatically. The settings header is more compact, and the frequency control stays narrow on wide screens.
- Reopening a window with background sessions enabled no longer displays alias setup scripts. Fixed an issue that could remove existing aliases when the prompt was slow to return, and false conflict reports caused by command echo in Windows cmd.

### Before upgrading

- Save your files and finish transfers before restarting. Restarting ends existing terminal sessions and port forwards. For manual upgrades, quit the app completely before launching the new version so the background service is updated too.
