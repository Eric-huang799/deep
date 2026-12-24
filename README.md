<p align="center">
  <img src="assets/deep-icon-256.png" alt="Deep icon" width="180">
</p>

# Deep

**一门为 DeepSeek Harness（以及同类 Agent 工作流）设计的编程语言：可验证、低注入、可长期维护，把“模型安全”放到语言和工具的核心。**

Deep 不是“又一个 Rust”。它把下面这些问题当成语言与运行时的一部分，而不是留给提示词、CI 或人的记性：

- 模型改了代码，**凭什么被接受**？
- 改坏了，**能不能只回退一个函数**，而不是整份代码？
- 它说“证明了”，到底是 **proved、refuted，还是 unknown**？
- 一段 `Text`、一个参数、一个日志字段，**会不会被当成代码执行**？
- 这次发布、这次验收，**以后还能不能复核**？

Deep 的回答是：小语言、纯函数、冻结接口、函数级版本、显式证明结论、双后端验收、可重放证据、离线单二进制。

> **独立项目**：Deep 是独立设计，不是 DeepSeek 官方产品。

[English overview](README.en.md) · [设计思路与取舍](DESIGN.md) · [语言手册](LANGUAGE.md) · [证明机制](PROOF.md) · [零干扰保证](GUARANTEES.md) · [威胁模型](THREAT_MODEL.md) · [维护约定](MAINTENANCE.md) · [测试结果](RESULTS.md)

---

## 为什么做 Deep

今天的 Agent 已经能写大量代码，但代码写得快并不等于**放心让它在真实项目里改**。通用语言把“验证、验收、回滚、证据”留在语言之外，于是每一次模型改动都变成一次高风险的手工审查：测试通过了吗？契约还在吗？哪一行需要回退？上次的结论现在还能复现吗？如果这段日志里混进了 `"); } fn pwned() ...`，它会被当作数据还是代码？

Deep 的选择是把这些变成语言事实：

1. **Agent 原生，而不是事后加壳**。函数是最小改动单位，接口/类型/契约/验收模块冻结；一次改动只替换函数体，验收通过才写入内容寻址历史。Agent 不需要“重新装环境”，一条命令就能调用、验证、回退。
2. **模型安全是核心设计约束**。Deep 把“模型改动”当作不可全信的输入：结论必须诚实（`proved`/`refuted`/`unknown` 分开）、失败不发布、双后端核对、证据可复核；同时把工具的能力面关到最小——不联网、不遥测、无远程策略/内容审查、无 `eval`/插件/FFI/shell、子进程只有自身、数据永不当代码。详见[威胁模型](THREAT_MODEL.md)和[零干扰保证](GUARANTEES.md)。
3. **为长期维护而设计**。依赖只有一个（`dynasmrt`，离线 vendored）；回执只增不改、格式与证据标记显式演进；每次发布有固定的测试、记录、基准、演示与文档清单。它不依赖本公司之外的注册表、模型服务或构建网格。
4. **从 Rattle 学到的，不是照抄的**。我们认可形式化验证的价值，也实测过 Anthropic Rattle 的 AnTT/Rattle：它证明了“验证能走到多远”，但依赖类型证明写作、超过四小时的链式自举、巨大的信任基座和单厂商发布形态，让它不适合作为 Agent 日常改动的底座。Deep 借它的优点（显式威胁模型、反例与下一步建议、缓存信任披露、Rust 风格表面写法），不借它的证明负担、FFI/unsafe 能力与自举形态。完整对照见[设计思路](DESIGN.md)与[Rattle 实测](experiment/rattle/COMPARISON.md)。

## 0.12.0：首个公开版本

这是 Deep 的第一个公开版本（内部迭代从 0.7 走到 0.12；证据格式从 0.9 起保持 `evidence:1`）。本版的关键变化：

- **`prove` 的结论可判定**：回执顶层给出 `proved` 与 `verdict`；未证成时默认 `ok:false`、退出码 1，并保留完整 `static_proof`、反例与 `suggestion`。`--advisory` 只用于“只取报告”的查询，不改变 `proved`。
- **错误给下一步**：例如不可变赋值提示 `let mut`，记录构造列出可用字段，`?` 提示返回类型，未知字段/方法列出当前类型可用成员。
- **函数尾表达式**：`fn add(a: i64, b: i64) -> i64 { a + b }` 可用；嵌套块仍要求显式 `return`。
- **低注入面的机械保证**：`deep guarantees` 增补 `eval/plugins/ffi/shell/code_from_data:false`；新增恶意 `Text` 载荷测试，验证数据不会变成函数、`ws invoke` 不会执行文本里的代码。
- **长期维护契约**：新增[威胁模型](THREAT_MODEL.md)与[维护约定](MAINTENANCE.md)，并把“未知不是已证明”写进回执语义。

## 快速开始

Windows x64。下载 Release 中的 `Deep-0.12.0-Windows-x64.zip`，解压到可写目录：

```powershell
.\TypedDemo.cmd test
.\deep.exe --version
.\deep.exe --compact guarantees
```

不需要先装 Rust 或 Python（演示使用随包 `deep.exe`）。也可以直接看[语言手册](LANGUAGE.md)或从源码构建：

```powershell
cargo build --release --offline
cargo test --offline
```

源码构建需要 Rust 1.89+ 与 MinGW 的 `x86_64-pc-windows-gnu` 链接器；依赖已 vendored，更多约定见[维护约定](MAINTENANCE.md)。仓库内附带的 `deep.exe` 是本次发布对应的二进制；SHA-256 为 `92e522d65a376209bfa8dd6aa283f75b8ccb8f4f91dcc652e8490efc32ff60c4`。

## 一段 Deep

```rust
mod billing;

fn pages(rows: i64) -> i64
    requires rows >= 0 && rows <= 10000;
    ensures result * 10 >= rows && result * 10 < rows + 10;
{
    if rows == 0 { return 0; }
    return (rows + 9) / 10;
}
```

```text
$ deep prove billing.deep pages
{"ok":true,"proved":true,"verdict":"proved","static_proof":{...}}

$ deep prove billing.deep by_two
{"ok":false,"proved":false,"verdict":"unknown","code":"E_PROOF",
 "message":"static proof is not established","static_proof":{...}}

$ deep --advisory prove billing.deep by_two    # 只取报告，退出码 0
```

Deep 的语言表面是精简的 Rust 风格：`mod`、`pub`、`struct`、`i64`/`bool`/`String`、`let mut`、花括号构造、块注释、尾表达式；没有指针/借用/生命周期，也不需要写证明项。它**真正做的是**：把契约、函数体、依赖、测试、证据与历史纳入同一个可复核的闭环。

## 核心能力

| 能力 | 说明 |
|---|---|
| 函数级发布会 | `init` 冻结接口/类型/契约/验收；`patch`/`merge` 只改函数体；`rollback` 只恢复某个函数；失败不移动 HEAD |
| 静态证明 | `prove` 对受支持的标量契约给出 `proved`/`refuted`/`unknown`；已证成/反例/未知明确区分，未知不会伪装成成功 |
| 验收与证据 | 双后端执行（VM + 本机 JIT）、冻结测试、边界枚举/性质检查；证据记录输入域与检查点，`audit` 重新执行并比对 |
| 工作区 | 多个包通过带版本声明记录/`Option`/`Result`/`Text` 导出协作；`ws invoke` 调用包内带参函数；`--select` 裁剪回执 |
| Agent 接口 | 单行 JSON/JSONL、`ws serve`、`--select`、`--compact`、错误码与 `hint`/`suggestion` |
| 本地与低注入 | 单 exe、离线、无网络/遥测/远程策略、无 eval/插件/FFI/shell、子进程只有自身、数据不成为代码 |

完整命令见 `deep --help`；语言见[语言手册](LANGUAGE.md)，接口见[端口](PORTS.md)与[工作区](WORKSPACE.md)，证明细节见[证明机制](PROOF.md)，证据/审计见[验证与反例](VERIFICATION.md)，历史见[内容寻址缓存](CACHE.md)。

## 模型安全的边界（请读）

Deep 的“安全”有两层，**不包含**模型本身的对齐或内容审查：

- **对模型改动的安全**：诚实结论、冻结验收、双后端、证据、回滚、注入测试。它让模型生成的改动在 Deep 的核心里“可被拒绝、可被复核”。
- **对环境和工具的安全**：无网络/遥测、无远程策略/内容审查、无动态加载/执行、最小依赖、只写指定位置、本地密钥。它不替操作系统、宿主或被攻破的二进制背书。
- **不承诺**：Deep 没有对自身实现的形式化证明；`static_proof` 只覆盖支持的标量片段，`unknown` 不是证明；没有通用终止性/资源/侧信道证明；不替代模型安全/对齐研究。详见[THREAT_MODEL.md](THREAT_MODEL.md)。

## 验证状态（0.12.0）

- Release 与 Debug 测试各 **167** 项通过。
- 0.7.0/0.8.0 工作区升级路径通过；0.9.0–0.12.0 共用 `evidence:1`；0.11.0 与 0.12.0 双向审计通过。
- v0 状态 `dcf7cb5c0e304923b3a7cb40ac6790f73ccbafaceabb1b3a2350da69e77173e8`，v3 状态 `2fdabe3edd7a4faf259e2f491ef5716c57e2d81803d5af8de0f0da659ef09caa`；示例锁 `d2a2e3928af14cbd97c54cd8fd9eaea41d28d946c7b15ea7ff5fadc3d0b9fa41`。
- 五个演示、`ws_owner.ps1`（59 命令/30 拒绝；旧版升级场景 66/32）通过。
- Agent 调用成本（新进程中位数）：`guarantees` 9.2 ms/623 B、`try-patch` 30.8 ms/275 B、`patch` 54.0 ms/852 B、`init` 95.9 ms/837 B；常驻 `ws serve` 20.4 ms/行。
- 更详尽的记录、方法与日志见[测试结果](RESULTS.md)与 [measurements](measurements/)。

## 文档地图

- [设计思路与取舍](DESIGN.md)：为什么做、如何权衡、与 Rattle 的关系
- [语言手册](LANGUAGE.md)、[数据类型](DATA.md)、[证明机制](PROOF.md)、[验证与反例](VERIFICATION.md)
- [端口](PORTS.md)、[工作区](WORKSPACE.md)、[Owner 与签名](OWNER.md)、[工作区 Owner](WORKSPACE_OWNER.md)、[应用任务](APPLICATIONS.md)
- [零干扰保证](GUARANTEES.md)、[威胁模型](THREAT_MODEL.md)、[维护约定](MAINTENANCE.md)、[缓存](CACHE.md)、[JIT](JIT.md)、[服务器接口](SERVER.md)、[历史索引](INDEX.md)
- [交接与下一步](HANDOFF.md)、[测试结果](RESULTS.md)、[变更记录](CHANGELOG.md)、[贡献指南](CONTRIBUTING.md)、[安全报告](SECURITY.md)

## 状态、范围与许可证

Deep 仍是早期项目：Windows x64、纯函数内核、标量静态证明的窄片段；不支持网络、文件、FFI、unsafe、闭包/trait/泛型函数/async；这不是完整 Rust，也不打算成为完整 Rust。它适合“把可验证的业务规则做成小的、可函数级演进的程序”，不适合“通用系统编程”。

项目图标见 [assets/deep-icon.png](assets/deep-icon.png)（多尺寸版本与 Windows `.ico` 也在 `assets/`）。

本项目用 MIT 许可证发布，见 [LICENSE](LICENSE)。
