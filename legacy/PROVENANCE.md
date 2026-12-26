# 来源

`flowriter-core/` 复制自 chankaikai/Flowriter 提交 `eb84b89` 的 `crates/flowriter-core`。

相对原版的改动：

- 删去独立的 `[workspace]` 声明，并入本仓库 workspace。
- `history.rs` 的快照和里程碑标签改用 `eirvan_storage::atomic_write`。
- `collab.rs`：主机端接受连接后设回阻塞模式。原版在 Windows 上收不到客人的修改。

新功能不要直接写在这里。通过 `modules/` 下的适配层调用。
