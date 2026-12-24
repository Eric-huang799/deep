# Deep 0.12.0 交接

## 先运行一次

Windows x64 解压至可写目录。双击 [TypedDemo.cmd](TypedDemo.cmd)，或在 PowerShell 中运行 `.\TypedDemo.cmd test`。演示先用 `--select billing,desk` 初始化、用完整 `fn` 提交 `billing.app.quote`、回退后调用 `ws invoke ... stock.app.parse "text:bolt|4|275"`。故意出错的候选应报告 `E_TEST`（`billing.checks.test_quote`），HEAD 保持 v2。

| 版本 | 根值 | `billing.quote.reserve` | `desk.order.tier` | 重验包 | 复用包 |
|---|---:|---:|---|---:|---:|
| v0 | 3,375 | 375 | `standard` | 6 | 0 |
| v1 | 3,563 | 187 | `standard` | 4 | 2 |
| v2 | 3,563 | 187 | `preferred` | 2 | 4 |
| v3 | 3,375 | 375 | `preferred` | 4 | 2 |

v3 状态摘要为 `2fdabe3edd7a4faf259e2f491ef5716c57e2d81803d5af8de0f0da659ef09caa`，与 0.9.0–0.11.0 相同（证据格式与证据字节未变）。`ws invoke` 应返回 `value` 为 `{"ok":{"sku":"BOLT","count":4,"unit":275}}`。`.\WarehouseDemo.cmd test` 仍应给出 3,375、3,563、3,375 分与库存 `CLIP:5,WIDGET:11,螺栓:4`。

**注意 0.12.0 的命令语义变化**：`prove` 现在只有在 `proved:true` 时返回 `ok:true` 与退出码 0；`unknown`/`refuted`/`no_contract` 默认 `ok:false`、退出码 1，并在回执里保留完整 `static_proof`、`verdict`、`code:"E_PROOF"` 与 `suggestion`。仍要“只取报告”的查询用 `deep --advisory prove ...`（退出码 0，`proved`/`verdict` 不变）。工作区发布的全程序 `proof` 仍为 `not_proven`。

[快速上手](README.md) · [语言手册](LANGUAGE.md) · [证明机制](PROOF.md) · [零干扰保证](GUARANTEES.md) · [威胁模型](THREAT_MODEL.md) · [维护约定](MAINTENANCE.md) · [DSH 调用成本](RESULTS.md#0120-dsh-调用成本) · [跨包接口](PORTS.md) · [工作区手册](WORKSPACE.md)

仓库提供源码、依赖、两个 Windows 可执行文件、五个演示、原始测量和重跑脚本；首个公开版本为 0.12.0。历史版本（0.7.0–0.11.0）仅在作者本地保留作对照；兼容性测试仍保留在 `measurements/` 与 `experiment/records.py` 中。不要在唯一的旧仓库上直接升级。原签名工作区升级必须经过原 Owner 授权。

## 本版改了什么

- **诚实的 `prove` 结论**（[proof.rs](src/proof.rs)、[engine.rs](src/engine.rs)、[lib.rs](src/lib.rs)）：`Report` 新增 `verdict()`/`proved()`/`suggestion()`；`prove` 回执顶层加 `proved`/`verdict`，未证成时加 `code:"E_PROOF"`、`message`，并在完整 `static_proof` 中带 `suggestion`；`--advisory` 全局选项只把退出码恢复为 0。`show()` 依据 `"proved":false` 把 `ok` 置为 false 并让 `cli_entry` 退出 1。`static_proof` 的 brief（嵌入证据与 `context`）**不加** `suggestion`，保证 0.9.0–0.12.0 证据字节兼容（0.11.0 双向审计实测通过）。
- **下一步提示**（[model.rs](src/model.rs)、[lib.rs](src/lib.rs) 的 `diagnostic`、[bytecode.rs](src/bytecode.rs)、[data.rs](src/data.rs)、[parser.rs](src/parser.rs)）：`Error` 新增 `hint: Option<String>` 与 `.hint(...)`；错误 JSON 末尾追加可选 `hint`。覆盖：`E_IMMUTABLE` → `let mut`；记录构造未知/缺失/重复字段（列出可用字段 / 只可出现一次）；`?` 非 Option/Result 返回（提示返回类型）；未知字段/方法（列出该类型可用成员）；`for` 非 List/Map；`?` 缺匹配变体。全部为可选字段，不改变既有码/消息。
- **函数尾表达式**（[parser.rs](src/parser.rs) 的 `body_block`/`starts_statement`）：函数体最外层末尾的裸表达式降为 `return expr;`；`let`/`var`/`if`/`while`/`for`/`match`/`return`/`assert`/`break`/赋值仍走语句；嵌套块仍要求语句，不会把分支值悄悄当作返回；尾表达式后带 `;` 报 `E1002`。`function()` 改用 `body_block(1)`。
- **低注入面与行为承诺**（[lib.rs](src/lib.rs) 的 `guarantees`、[tests/guarantees.rs](tests/guarantees.rs)、[tests/injection.rs](tests/injection.rs)）：新增 `eval:false`、`plugins:false`、`ffi:false`、`shell:false`、`code_from_data:false` 与 `input` 说明；源码扫描加入 `dlopen`/`LoadLibrary`/`libloading`/`sh -c`/`cmd /c`；新测试 `the_only_child_process_is_deep_itself` 断言 `Command::new` 只出现在 `src/worker.rs`。`tests/injection.rs` 用含引号、反斜杠、换行与 `"); } fn pwned() -> i64 { return 999; } //` 的 `Text` 走通 workspace 输出（`\u000a` 转义）、生成依赖、状态、`ws invoke`、`functions:7` 与 `value:48`，并验证 `root.deps.pwned`/`src.app.pwned` 不可调用；`call` 的代码形状参数原样作为数据返回。
- **长期维护文档**：新增 [THREAT_MODEL.md](THREAT_MODEL.md)（信任基座、假设、`proved` 精确含义、证据/审计边界、低注入性质、已知缺口、维护规则）与 [MAINTENANCE.md](MAINTENANCE.md)（回执只增不改、`prove` 严格性、依赖/子进程/注入测试门禁、格式/证据标记升级、发布检查清单、文档地图）。`GUARANTEES.md`/`README.md`/`LANGUAGE.md`/`PROOF.md` 同步更新；三个演示横幅更新到 0.12.0。
- **测试与兼容**：新增 `tests/injection.rs`（2 项）；`tests/proof.rs` 新增 `prove_receipts_name_the_verdict_and_fail_when_not_proved`（1 项），原有未知证明两处改用 `--advisory` 并检查 `proved:false`/`verdict:refuted`；`tests/rust_surface.rs` 新增 `a_final_expression_is_the_function_value`（1 项）与字段/`let mut`/`?` 的 hint 断言；`tests/guarantees.rs` 新增子进程断言（1 项）。总计 **Release 与 Debug 各 167 项**。`experiment/check_release.py` 的 `same_format` 改为对照 **0.11.0** 双向审计（`ARCHIVED_110`），`release_and_debug_each=167`，并检查新增 guarantee 字段；`experiment/records.py` 用 `--compat-exe` 对照 0.11.0 二进制通过，0.7.0/0.8.0 升级路径不变，v0/v3 状态与之前一致。
- **为 DeepSeek Harness 测速**（[experiment/agent_bench.py](experiment/agent_bench.py)、[measurements/agent/summary.json](measurements/agent/summary.json)）：新 exe 上 `guarantees` 9.2 ms/623 B、`status` 14.1/701、`context` 26.8/1110、`body` 14.5/249、`evidence` 14.5/485、`run --select billing` 37.3/325、`invoke` 28.0/246、`try-patch` 30.8/275、`patch` 54.0/852、`init` 95.9/837；常驻会话每行 20.4 ms/471 B。`guarantees` 字节数因新增字段由 458 增至 623。

## 接手代码

| 目标 | 代码和测试入口 | 不能破坏的行为 |
|---|---|---|
| 证明结论的诚实性 | [proof.rs](src/proof.rs)（`verdict`/`proved`/`suggestion`）、[engine.rs](src/engine.rs) 模式 T/F、[lib.rs](src/lib.rs) `show`/`--advisory`、[tests/proof.rs](tests/proof.rs) | `ok:true` 仅当 `proved:true`；`unknown`/`refuted`/`no_contract` 默认非零；`static_proof` brief 不新增字段（证据字节兼容）；`--advisory` 不改变 `proved`/`verdict` |
| 错误提示 | [model.rs](src/model.rs) `Error.hint`、[lib.rs](src/lib.rs) `diagnostic`、[bytecode.rs](src/bytecode.rs)、[data.rs](src/data.rs)、[parser.rs](src/parser.rs) | `code`/`message` 含义不变；新增 `hint` 可选；提示不得改变错误码或接受/拒绝结果 |
| 尾表达式 | [parser.rs](src/parser.rs) `body_block`/`starts_statement`、[tests/rust_surface.rs](tests/rust_surface.rs) | 只对函数体最外层；嵌套块仍语句；旧函数语义与 AST 等价；带 `;` 的裸表达式报 `E1002` |
| 低注入保证 | [lib.rs](src/lib.rs) `guarantees`、[tests/guarantees.rs](tests/guarantees.rs)、[tests/injection.rs](tests/injection.rs)、[GUARANTEES.md](GUARANTEES.md) | 依赖白名单；`Command::new` 仅 `src/worker.rs`；无网络/遥测/eval/插件/FFI/shell；`Text`/参数/回执数据不成为代码；新增生成器补同类载荷 |
| 长期维护 | [THREAT_MODEL.md](THREAT_MODEL.md)、[MAINTENANCE.md](MAINTENANCE.md) | 回执只增不改；格式/证据标记升级规则；每次发布测试/记录/bench/demo/文档/快照清单；`unknown` 不是 proof |
| 证据与兼容 | [coverage.rs](src/coverage.rs)、[store.rs](src/store.rs)、[workspace.rs](src/store/workspace.rs)、[experiment/records.py](experiment/records.py) | 0.9.0–0.12.0 共用 `evidence:1`/`deep-w6`；`suggestion` 只进完整 prove 报告，不进证据；失败不移动 HEAD |
| 类型化端口/工作区/函数补丁 | [ports.rs](src/store/workspace/ports.rs)、[engine.rs](src/engine.rs)、[data.rs](src/data.rs)、[patch.rs](src/patch.rs) | 端口冻结；`Option`/`Result` 标签与元素校验；只替换 body；引用规则不变 |
| 证明与后端 | [证明器](src/proof.rs)、[整数求解](src/proof/solver.rs)、[JIT](src/jit_scalar.rs)、[差分脚本](experiment/loop_diff.py) | 未证成的强制义务阻止发布；反例先经 VM 重放；双后端一致；`suggestion` 只是建议 |
| 历史与索引 | [index 测试](tests/index.rs)、[checkpoint](tests/checkpoint.rs) 等 | 索引是派生物；完整复核不信任摘要；旧证据使用原版二进制 |

## 下一轮优先项

1. **草稿/探索模式**。当前 `try-patch` 仍跑完整验收（0.11 的 32.6 ms，0.12 的 30.8 ms）；Rattle 的 `.dev --only`/`--allow-holes` 值得借鉴，但 Deep 应做显式 `--draft`（不写证据/版本/HEAD、`draft:true,published:false`），发布门槛不变。这需要新增“只做基础检查”的验证路径，不能简单跳过现有验收。
2. **Rust 表面的下一步**。本版只做了函数尾表达式；`const`、作为表达式的 `if`/`match`、`loop { break v }`、`impl` 方法、`for i in 0..n`、`Pair` 解构仍在清单里（见设计评审第四节）。`if`/`match` 表达式需要把分支值降为临时变量，工作量比尾表达式大；不要为了像 Rust 引入跳过后端/证明的路径。
3. **证明能力与规范层**。`prove` 现在给出 `suggestion`；下一步可导出每个义务的假设/目标、支持用户提供循环不变量/引理提示，以及“冻结的 spec 函数/引理层”（让 `ensures` 能表达更丰富但可判定的性质，业务函数仍不能调用 replaceable 函数）。保持“自动求解器 + 明确 unknown”，不要搬 Rattle 的手写证明语言。
4. **死代码/缓存信任透明度**。Deep 的缓存只缓存字节码，`audit` 重验；可在回执中显式列出 `checked`/`trusted` 字段，作为对 Rattle “按信任接受判定”的回应。0.12 尚未改任何证据字段；若加，必须评估是否提升证据标记。
5. **`deep test`**。`checks` 目前只在验收/工作区验证中跑；`deep test FILE|DIR [--only]` 的独立命令仍在待办。需要明确它与 `run`/`audit` 的证据关系。
6. **Rattle 对照**。本轮未重跑 Rattle；[Rattle 实测与对比](experiment/rattle/COMPARISON.md)与[实验目录](experiment/rattle/README.md)是本轮设计评审依据。完整 Rattle 编译器未在本沙箱构建（需 32 GiB/4–6 h），测试结论限于 AnTT/reference 前端/语料。
7. **测量债**。0.7.0 的百万行工程、Token、证明与服务器测量仍属 0.7.0；0.8.0–0.11.0 保留在 `RESULTS.md` 归档节。本版新增/重测的是 agent_bench 与 records/check_release。
8. **证据兼容政策**。0.9.0–0.12.0 共用 `"evidence":1`/`deep-w6`；`prove` 的 `ok`/退出语义变化不进入证据，但脚本行为会变。若改变证据字段含义、计数口径或燃料消耗，必须递增 `"evidence"` 标记。

## 发布复核

`python -B experiment/check_release.py` 校验本版 exe、记录工作区摘要（v0 `dcf7cb5c…`、v3 `2fdabe3e…`）、示例锁（`d2a2e392…`）、测试日志（167×2）、0.7.0/0.8.0 升级路径、**0.11.0 双向审计**、agent 摘要与 `deep guarantees`；`python -B experiment/records.py --exe .\deep.exe --old-exe ..\Deep-0.7.0\deep.exe --old080-exe ..\Deep-0.8.0\deep.exe --compat-exe ..\Deep-0.11.0\deep.exe` 重跑全部断言；`python -B experiment/agent_bench.py --exe .\deep.exe --output measurements/agent/summary.json` 重测调用成本。

本版 `deep.exe` 的 SHA-256 为 `92e522d65a376209bfa8dd6aa283f75b8ccb8f4f91dcc652e8490efc32ff60c4`；0.7.0/0.8.0/0.9.0/0.10.0/0.11.0 原版分别为 `209cd2da…`、`e47ab028…`、`953b3a9c…`、`ae2d2aed…`、`71e85f8d…`。

已用随包 vendor 依赖离线编译主程序与开票服务，重跑 Release/Debug 测试（各 167 项）、records（含 0.7.0/0.8.0 升级与 0.11.0 双向审计）、五个演示与 `ws_owner.ps1`（59/30/4；`-OldExe 0.8.0` 时 66/32/4；均 `legacy_upgrade`/`historical_audit` 视参数而定）。当前测试范围是单机 Windows x64；没有完整 Rattle 编译器或 Rattle 程序运行结果；Deep 仍是标量纯函数内核，静态证明只覆盖支持片段。
