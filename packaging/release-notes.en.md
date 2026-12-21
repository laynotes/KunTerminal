### Resumable update downloads

- KunTerminal automatically retries interrupted downloads. When switching sources or choosing **Resume download**, it requests the remaining bytes. Servers without range support may restart the download.
- Partial downloads stay in memory. Cancelling, skipping the version, switching packages or quitting the app clears progress. KunTerminal checks the complete package’s size, SHA-256 and signature before installation.
- The update popup and Settings show the current source, percentage and download size. Fixed download errors and mirror retry messages appearing in Chinese in the English interface.

### Custom update sources

- Under **Settings → About & updates → Update settings**, move any built-in or custom mirror above GitHub. Update checks, downloads and resumed transfers follow the list order. Turning mirrors off uses only GitHub and preserves your order for later.
- When adding or editing an HTTPS mirror, choose **Test connection** before saving. **Test all** shows how long each source takes to fetch and verify the signed update manifest, or why the test failed.
- The default sources are GitHub, gh-proxy.com and gh-proxy.org. We removed ghfast.top. You can delete any source except GitHub. **Reset order** leaves deleted mirrors out of the list.

### Before upgrading

- Resumable downloads and the new source order take effect after you install this version. If your current app cannot finish the download, you can upgrade manually from GitHub Releases.
- Restarting ends existing terminal sessions and port forwards. Save your files and finish transfers first. For manual upgrades, quit the app completely before launching the new version.
