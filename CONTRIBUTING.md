# 贡献指南

Deep 是一个面向 Agent 工作流的小语言与本地验收工具。欢迎 issue 与 PR，但请先记住它的边界：**小、离线、可审计、低注入**。

## 开始之前

- 先读 [DESIGN.md](DESIGN.md)、[THREAT_MODEL.md](THREAT_MODEL.md)、[MAINTENANCE.md](MAINTENANCE.md)。
- 本版只在 **Windows x64** 上验证；其他平台的问题请先说明平台与构建方式。
- 涉及安全/注入/证明语义的改动，请先开 issue 讨论；不要直接提“放宽检查”的 PR。
- 不接受：联网/遥测/远程策略、`eval`/插件/FFI/shell、动态代码执行、为了性能跳过验收或 `audit` 复用旧结论、去掉 `guarantees` 门禁的改动。

## 开发流程

```powershell
cargo build --release --offline
cargo test --release --offline
cargo test --offline
python -B experiment/records.py --exe .\deep.exe --old-exe <0.7.0>\deep.exe --old080-exe <0.8.0>\deep.exe --compat-exe <0.11.0>\deep.exe
python -B experiment/agent_bench.py
python -B experiment/check_release.py
```

每个 PR 至少：

1. 为新行为/错误字段加测试（保持旧语法与旧回执字段兼容）。
2. 更新对应文档（语言/证明/保证/威胁模型/维护约定）。
3. 跑 Release 与 Debug 测试；若改了性能路径，更新 agent_bench。
4. 若改变证据字段含义/格式/计数，提升 `evidence` 标记并说明旧版本如何复核。
5. 若新增依赖/子进程/动态加载能力，必须更新 `tests/guarantees.rs`、`deep guarantees`、`GUARANTEES.md` 与 `THREAT_MODEL.md`。

## 提交

- 一个 PR 聚焦一件事；附带复现、测试结果与兼容性说明。
- 涉及 `prove` 的语义变更，请同时更新 [PROOF.md](PROOF.md) 与 `tests/proof.rs`。
- 涉及 `Text`/端口/回执生成的改动，请补 `tests/injection.rs` 的恶意载荷测试。
- 不要提交私钥、个人路径或未公开数据；测试密钥只能用于临时测试目录。

## 行为

讨论技术问题，不攻击个人；安全/隐私问题按 [SECURITY.md](SECURITY.md) 私下报告。
