third_party/portable-pty 说明：
基于 crates.io portable-pty 0.9.0，仅修改 src/win/psuedocon.rs：
ConPTY 子进程创建时增加 STARTF_USESHOWWINDOW | SW_HIDE，避免 Windows 安装版首次打开本地终端闪现控制台窗口。
根 Cargo.toml 通过 [patch.crates-io] 指向本目录。
