# 零干扰保证

Deep 的目标是成为一个**可预测的本地工具**：它的行为完全由你给的命令、项目文件和本地密钥决定。它不联网、不埋点、不回传，也不根据内容或远程状态拒绝对话。这条边界由 [tests/guarantees.rs](tests/guarantees.rs) 和 [检查脚本](experiment/check_release.py) 每次发布时机检，而不只是文档承诺。

## `deep guarantees`

```powershell
.\deep.exe --compact guarantees
```

返回一行 JSON（节选，字段随版本增加但不会删改含义）：

```json
{"ok":true,"version":"0.12.0","platform":"windows","network":false,"telemetry":false,"remote_policy":false,"content_refusal":false,"deterministic":true,"environment_controls":false,"eval":false,"plugins":false,"ffi":false,"shell":false,"code_from_data":false,"child_processes":["self"],"file_writes":"only inside the repository or target directory named by the command","formats":["deep-1","deep-2","deep-3","deep-4","deep-w1","deep-w2","deep-w3","deep-w4","deep-w5","deep-w6"],"evidence_marker":1,"secrets":"read locally, never sent","input":"typed arguments and project files only; values are never interpreted as code"}
```

行为承诺只管“工具如何行为”，不管“程序的业务正确性”；正确性/信任边界见 [THREAT_MODEL.md](THREAT_MODEL.md)，长期维护规则见 [MAINTENANCE.md](MAINTENANCE.md)。

## 每条保证的机制与边界

| 保证 | 机制 | 边界（不承诺的部分） |
|---|---|---|
| 不联网 | `Cargo.toml` 的唯一依赖是 `dynasmrt`（无网络代码）；`Cargo.lock` 只含白名单 crate；`src/` 扫描不到 socket/HTTP/TLS/遥测库标识 | 你的浏览器/其他进程不受影响；Deep 自身不建立网络连接，也没有“在线验证”入口 |
| 无遥测、无上报 | 没有上报代码、没有分析依赖、没有需要用户同意的“诊断数据”选项 | 崩溃时操作系统的错误报告由系统决定，不读取项目内容 |
| 无远程策略 / 远程停用 | 所有决定来自本地文件（`deep.ws`、`checks.deep`、历史对象、Owner 公钥）与本地密钥；没有远程配置、时间锁、许可证检查 | 你需要自己保管本地密钥；拿到密钥的人可以按授权规则操作 |
| 无内容审查 / 不按内容拒绝 | 错误只有技术代码（`E_*`）；不读取、不解释、不上传任何业务文本 | 语言的能力边界（无 I/O、容量上限）仍然存在，超限就是明确的 `E_LIMIT`/`E1004` |
| 确定性 | 同一源码、同一版本、同一输入和同一后端得到相同回执；`--compact` 回执不含时间字段（默认回执附带 `elapsed_us`） | 非 compact 回执的时间、以及不同 CPU 的墙钟，当然不同 |
| 环境变量不控制行为 | 生产二进制只用命令行参数、stdin 与项目文件；`DEEP_TEST_TMP` 只在单元测试的 `#[cfg(test)]` 代码中读取 | Rust 运行时的 `RUST_BACKTRACE` 只影响崩溃输出 |
| 无 eval、无插件、无 FFI、无 shell | 语言与实现没有动态求值/加载入口；`Cargo.lock` 白名单；源码扫描禁止 `dlopen`/`LoadLibrary`/`libloading`/`sh -c`/`cmd /c` | 这不是对二进制被篡改或宿主被攻破的保护；`Text` 仍是业务数据，宿主需控制回执与参数可见范围 |
| 数据永不当代码 | 参数、`Text` 值、端口输出与生成依赖都经过既有转义；[tests/injection.rs](tests/injection.rs) 用引号、反斜杠、换行和代码形状尾部（`"); } fn pwned()...`）验证不新增函数、不被执行 | 只覆盖已测试的值类型/端口/回执路径；新增生成器必须补同类载荷 |
| 子进程只有自身 | 唯一子进程是 `deep.exe __worker`，经管道执行受限工作；`deep sandbox` 报告它的限制；`tests/guarantees.rs` 规定 `Command::new` 只允许出现在 `src/worker.rs` | 宿主仍需保护程序与项目目录；Windows Job Object 不是多租户沙箱 |
| 只写指定位置 | 写入目标只来自命令给出的仓库/目录：`init`/`export` 拒绝已存在目标（`E_EXISTS`），`patch` 等只改版本历史与对象；缓存位于仓库内 | 不保护你有意使用的其他工具 |
| 历史可逆、不自动删除 | 发布为内容寻址追加；`rollback` 追加一个恢复版本；失败候选不移动 `HEAD` | 不能撤销你手动删除的仓库文件；吊销由本地 Owner 操作 |
| 所有限制显式 | 固定上限以 `E_LIMIT`/`E1004` 等错误码返回；文档列在 [LANGUAGE.md](LANGUAGE.md) 与 [DATA.md](DATA.md) | 语言有意保持小：无任意循环、无闭包/递归、无 I/O |

## 验收门槛是本地且可检查的

“冻结接口、只改函数体、双后端一致、测试必须通过、失败不发布” 这些约束**不是**内容审查，而是项目自己写下的验收规则，公开在项目文件与代码中：

- 冻结的 `checks.deep`、类型与契约就在仓库里，你可以阅读、修改并通过正式流程换代。
- 每个候选版本必须通过 VM 与本机后端的一致执行，并落入可复核的证据对象；`audit` 重新执行并逐字节比较。
- 失败给出具体错误码、位置和反例，不给出含糊的“被拒绝”。
- 所有历史版本都可读；`rollback` 是显式恢复，从不悄悄改写旧版本。

如果将来要为 Deep 增加需要“信任外部服务”的能力，按本项目的政策，那应当是显式的新格式/新版本/新标记，并在这里更新承诺与机械检查；不能悄悄塞进现有路径。

## 复核

```powershell
cargo test --locked --offline --release --test guarantees
python -B experiment/check_release.py
```

`tests/guarantees.rs` 做三件事：断言依赖只有 `dynasmrt`、断言 `Cargo.lock` crate 全在白名单内、扫描 `src/**/*.rs` 不含网络/遥测/内容服务标识；并核对 `deep guarantees` 的输出字段。`check_release.py` 在发行产物上再运行一次 `deep guarantees`。
