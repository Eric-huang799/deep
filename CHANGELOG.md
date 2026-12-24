# 变更记录

## 0.12.0 — 2026-12-24 — 首个公开版本

**定位**：为 DeepSeek Harness 类 Agent 工作流设计的可验证、低注入、可长期维护的编程语言；模型安全为核心。

### 保持诚实的结论

- `prove` 回执顶层新增 `proved` 与 `verdict`（`proved`、`refuted`、`unknown`、`no_contract`）。
- 未证成默认 `ok:false`、退出码 1，并保留完整 `static_proof`、`code:"E_PROOF"` 与 `suggestion`。
- `--advisory` 全局选项只恢复查询退出码 0，不改变 `proved`/`verdict`。
- 静态证明报告新增下一步 `suggestion`；不写入证据 brief，保持 0.9.0–0.12.0 证据字节兼容。

### 诊断与语言

- 错误新增可选 `hint`：不可变赋值提示 `let mut`；记录构造列出可用字段；`?` 提示返回类型；未知字段/方法列出可用成员。
- 函数体最外层支持尾表达式；嵌套块仍要求显式 `return`；带分号的裸表达式报 `E1002`。
- 修正文档中“Deep 不支持递归”的错误说明：递归原本支持，受调用深度/燃料限制。

### 安全与低注入

- `deep guarantees` 新增 `eval:false`、`plugins:false`、`ffi:false`、`shell:false`、`code_from_data:false` 与 `input` 说明。
- 源码扫描新增 `dlopen`/`LoadLibrary`/`libloading`/`sh -c`/`cmd /c`；`Command::new` 只允许出现在 `src/worker.rs`。
- 新增 `tests/injection.rs`：恶意 `Text` 端到端转义与“不成为函数”的验证；`call` 的代码形状参数作为数据往返。
- 新增 [THREAT_MODEL.md](THREAT_MODEL.md) 与 [MAINTENANCE.md](MAINTENANCE.md)，补全 [GUARANTEES.md](GUARANTEES.md)、[README.md](README.md)、[README.en.md](README.en.md)、[DESIGN.md](DESIGN.md) 的公开说明。

### 兼容与验证

- Release 与 Debug 各 167 项测试通过；0.7.0/0.8.0 升级路径、0.11.0 双向审计、五个演示、`ws_owner.ps1`（59/30；旧版场景 66/32）通过。
- 证据格式 `"evidence":1`、工作区类型 `deep-w6` 未变；`deep.exe` SHA-256 `92e522d65a376209bfa8dd6aa283f75b8ccb8f4f91dcc652e8490efc32ff60c4`。
- 发布包：`Deep-0.12.0-Windows-x64.zip`（Windows x64）。

### 已知边界

- 仅 Windows x64；无网络/文件/FFI/unsafe/闭包/trait/泛型/async；静态证明只覆盖受支持的标量片段；`unknown` 不是证明。
- 不替代模型对齐/内容安全；不进行内容审查；`deep guarantees` 是行为承诺，不是对实现/宿主的形式化证明。
- 项目图标见 `assets/deep-icon.png`；多尺寸 PNG 与 Windows `.ico` 位于 `assets/`。

## 内部迭代（未单独公开发布）

0.7.0–0.11.0 的内部迭代包括：函数级补丁与回滚、双后端与证据/审计、工作区与带版本记录端口、`ws serve`/`--select`、Rust 风格表面写法、`deep guarantees` 与 agent 调用成本测量。对应结果保留在本仓库的 [RESULTS.md](RESULTS.md) 与 `measurements/`。
