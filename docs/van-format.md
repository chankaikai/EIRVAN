# .van 文件格式 1.0

ZIP 容器，类型 `application/vnd.eirvan.van+zip`。改扩展名为 `.zip` 即可取出正文。

```
mimetype                  首个条目，不压缩
manifest.json             format_major, format_minor, document_id, encoding, line_ending
document.md               纯 Markdown，UTF-8，LF
meta/blocks.json          [{ id, hash }]，按段落顺序
meta/annotations.json     [{ id, block, quote, kind, created_at_ms }]
history/versions.json     [{ id, created_at_ms, label, blocks: [{ id, hash }] }]
history/objects/<blake3>  段落内容，相同内容只存一份
assets/<blake3>.<ext>     图片、JSON 等附件，正文用相对路径引用
```

## 规则

- 段落：一个顶层 Markdown 元素加其后的空行；全部拼接等于原文。
- 哈希：BLAKE3，十六进制小写。读取时校验历史对象。
- `kind.type`：`highlight`、`comment`、`bookmark`。
- 兼容：`format_major` 更高则拒绝打开；不认识的条目原样写回。
  新增可忽略内容提升 minor，破坏性改动提升 major。
- 安全：解压总量上限 1 GiB；附件名只允许单层的字母、数字、`. - _`。
- 写入：先写同目录临时文件，再替换目标文件；流式写入，
  未变化的附件/历史对象/未知条目从原容器原样拷贝，不解压。
- 读取：打开只 unpack manifest、正文、meta 与版本表；附件、
  历史对象、未知条目延迟解包，引用/回溯时才读（格式不变，
  旧文件直接可读，新文件旧版本也可读）。

## 带密码的 .van（单文件密码）

整个 ZIP 容器加密为一个 blob，扩展名仍是 `.van`，靠文件头
区分：magic `EIRVAN-VAN-LOCK-1\n` + u32 小端头长 + JSON 头
（Argon2id KDF 参数/盐 + XChaCha20-Poly1305 nonce，与加密
文件夹、`.eshare` 同一套）+ 密文（明文即普通 .van 容器
字节）。AAD 为 `eirvan-van-lock-v1`。密码至少 8 位，忘了
无法恢复；打开输密码，保存（含自动保存）仍加密，密码只
存内存不落盘。移除密码即写回普通容器。文件上限 1 GiB，
头里 KDF 参数有上限防内存炸弹。带密码的 .van 不向插件
开放。实现：`crates/vault-crypto/src/van.rs`。
