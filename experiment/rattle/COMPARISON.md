# Rattle 实测与 Deep 的设计取舍

对象：Anthropic Rattle 提交 `3237c1496bb7566637d2bacf51c67d8c984d4e56`（AnTT + Rattle reference front end）。这是设计对照，不是完整语言评测。

## 本沙箱实际跑过的

环境：WSL2 Ubuntu 24.04，8 vCPU / 7.9 GiB；没有 sudo/apt，用用户态 Zig 0.15.2 作为 C 编译器/链接器，rustup `nightly-2026-08-15`。从该提交源码构建 AnTT（`-p antt -p antt-core`）用 **2 分 46 秒**。

| 测试 | 结果 |
|---|---|
| `antt check lib` | 85 模块 / 2,178 声明全部接受；冷 1.08 s、热 0.02 s，峰值 RSS 约 188 MB |
| Rattle 整数逻辑证明（`rattle/logic/semantics/integers`，126 模块 / 3,651 声明） | 无缓存 1.53 s；缓存后 ~37 ms；新增一条 `omega` 证明 ~55–57 ms；错误证明 58.6 ms，退出码 1 |
| reference 前端 `compile_crate` | 最小入口 317.6 ms、单个函数/合并 347–471 ms；类型/语法错误约 295–300 ms，只有粗粒度消息 |
| AnTT 语料（2,293 个 `.core.antt`） | 主内核 `--kernel new`：accept 1,114/1,116、reject 1,177/1,177；`--kernel proved`（Linux）结论相同；2 个 accept 被拒是已知 `Prim` 命名空间限制 |

AnTT 的错误诊断很出色：错误证明会给出反例（`n = 0`）、已读假设、下一步建议（`omega h` / `grind`）；空洞会打印 `goal ?goal` 与目标上下文；`antt report` 是可机读 JSON，并明确标出缓存信任（`ON TRUST`）。

**没做到**：没有构建 self-hosted Rattle 编译器（官方需要 x86-64 Linux + AVX2、16 GiB 运行 / 32 GiB 构建、约 4–6 小时、Bazel + rustup + musl），所以没有运行编译后的 Rattle 程序，也没评测真实编译器的报错与 `--unproved`。reference 前端明确不检查可变性/移动等，不能把它当编译器结论。

## 对 Deep 的影响

**借鉴（已落地或列入路线图）**

- 显式威胁模型与已知缺口 → [THREAT_MODEL.md](../../THREAT_MODEL.md)。
- 失败时给反例与下一步 → `verdict`/`refuted`/`suggestion` 与错误 `hint`（0.12.0）。
- 缓存信任/复用的透明 → Deep 的 `audit` 重验、缓存只存字节码；进一步区分 `checked`/`trusted` 在路线图。
- Rust 风格表面写法 → `mod`/`pub`/`struct`/`let mut`/块注释/尾表达式（0.11–0.12）；`const`、`if`/`match` 表达式、`impl`、`for i in 0..n` 等在路线图。
- 能力门禁与本地可审计 → 单 exe、离线、无网络/遥测/动态代码、`deep guarantees` 与源码扫描。

**不照搬**

- 依赖类型/手写证明项：门槛高，不适合 Agent 日常改动；Deep 用自动求解器 + 明确的 `unknown`，不要求用户写证明。
- 全 Rust 系统语言、FFI/unsafe、从语言到机器码的完整验证、自举证明助手、Bazel/rustup 链：范围与信任基座过大；Deep 保持小内核、单二进制、离线。
- `--unproved` 宽松发布：Deep 未证成默认失败，草稿模式（未来）也必须不可发布。
- 单厂商策略/远程规则：Deep 不做内容审查、不引入远程策略。

## 结论

Rattle 展示了强验证的深度，也暴露了“强保证 + 大信任基座 + 专家证明负担 + 长构建”的组合不适合作为模型日常改代码的底座。Deep 的方向相反：小语言、快反馈、诚实的结论、可回放证据、低注入面，先保证“模型改的每一小步安全且可回退”，再逐步增强证明与表面语法。
