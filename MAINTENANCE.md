# Deep 长期维护约定

Deep 的目标是**长期可维护、低注入面、高安全**：小语言、单二进制、离线构建、显式证据、失败不发布。
这份文档规定以后改 Deep 时必须守住的兼容与安全约定。威胁与保证边界见 [THREAT_MODEL.md](THREAT_MODEL.md)。

## 1　兼容性政策

- **回执字段**：CLI、`ws serve`、JSON/JSONL 回执只**新增**字段，不删除、不改名、不改变已有字段的类型或含义。已有字段（`ok`、`code`、`versions`、`value`、`state`、`evidence_match` 等）是下游脚本的接口。
- **错误码**：`E_*` 的既有含义不变；新错误可以新增码。可选细节（如 0.12.0 的 `hint`、`static_proof.suggestion`、`proved`/`verdict`）是新增字段，**不要**把它们当成安全边界；安全决策看 `ok`、`proved`、`verdict` 与 `static_proof.status`。
- **`prove` 的严格性**：自 0.12.0 起 `ok:true` 仅当 `proved:true`；`unknown`/`refuted`/`no_contract` 默认 `ok:false`、退出码 1，并保留完整 `static_proof` 与 `code:"E_PROOF"`。`--advisory` 只把退出码恢复为 0，`proved:false` 与 `verdict` 不变。不要为了“兼容”把未证明变回 `ok:true`。
- **旧语法**：`module`/`record`/`I64`/位置构造等保持可用；`mod`/`struct`/`i64`/花括号构造等 Rust 风格是新增表面，不替换旧写法。旧程序在未改语义时应继续编译出相同的值。
- **旧快照**：`outputs/Deep-<版本>/` 与 `outputs/Deep-<版本>-Windows-x64.zip` 保留；需要复核旧证据时使用当时的二进制与原始仓库（[VERIFICATION.md](VERIFICATION.md)）。
- **格式版本**：
  - `deep-1` … `deep-w6`（工作区记录当前 `deep-w6`）不可在语义变化时悄悄重定义；需要变化时新增 `deep-w7` 并保留旧版读取/升级路径。
  - `"evidence":1` 是证据内容格式；只要证据里新增/改变字段或语义，就提升该标记，并确保旧二进制拒绝新证据、新二进制能识别旧证据或在文档中说明必须保留旧二进制。
  - `deep.ws` 的 `type`/模板语法变化同样按“旧版拒绝未知行”的方式演进。

## 2　不可动摇的安全与“低注入”约束

1. **不联网、不遥测、无远程策略、无内容审查**：`Cargo.toml` 依赖只有 `dynasmrt`；`Cargo.lock` 白名单；`src/` 禁止 socket/HTTP/TLS/遥测/动态库加载标识。新增依赖必须先做此审查。
2. **无 eval/插件/FFI/shell/动态代码**：`deep guarantees` 输出 `eval:false`、`plugins:false`、`ffi:false`、`shell:false`、`code_from_data:false`。数据（`Text`、端口、回执、参数）永不解释为代码。
3. **唯一子进程是自身的 Worker**：`Command::new` 只允许出现在 `src/worker.rs`；`tests/guarantees.rs::the_only_child_process_is_deep_itself` 会失败，任何新调用点都必须重新审阅威胁模型。
4. **环境变量不控制行为**：生产路径只读命令行、stdin、项目文件与本地密钥；测试用的 `DEEP_TEST_TMP` 不得进入生产逻辑。
5. **只写命令指定的位置**：写入目标来自命令参数；`init`/`export` 拒绝已存在目标；失败候选不移动 HEAD；历史只追加。
6. **`audit` 不信任旧验收结论**：`audit`/`rebuild`/`upgrade` 总是跳过磁盘缓存并用新 Worker 重验；缓存只复用通过校验的字节码（[CACHE.md](CACHE.md)）。不要为了性能让 `audit` 复用保存的证明摘要或测试结果。
7. **静态证明不夸大**：`unknown` 不是证明，`proved` 只对支持片段与前置条件成立；全程序 `proof` 保持 `not_proven`。明确区分 `verdict:"refuted"`（有反例）、`"unknown"`（未推出）与 `"proved"`。
8. **文本注入回归必须保留**：`tests/injection.rs` 的恶意 `Text` 载荷、生成依赖与回执转义测试；新增端口类型、桥接代码生成、JSON 编码路径时，补同类载荷（引号、反斜杠、换行、`\u000a`、`|`、`); }`、非 ASCII、空串）。
9. **失败要显式**：校验失败不发布、不写证据、不移动 HEAD；错误回执尽量有位置和有界提示（`hint`/`suggestion`），不要把“未验证”包装成“通过”。

## 3　依赖与构建

- 唯一直接依赖：`dynasmrt = "4"`；`Cargo.lock` 白名单在 `tests/guarantees.rs`。引入新 crate 要说明必要性、离线 vendoring、漏洞/网络/遥测审查，并更新白名单测试。
- 构建使用离线 vendored 依赖；不建议引入 Bazel/额外工具链/运行时安装器。当前验证的宿主是 Windows x64 + MinGW 链接；构建使用 Rust `x86_64-pc-windows-gnu` 目标。
- 新平台需要单独更新 `THREAT_MODEL.md`；JIT 的机器码生成/栈布局按平台审查，且必须在 VM 对照下测试。
- 所有新功能要在 `work/vXXX` 中开发；`outputs/Deep-<版本>/` 只放经过验收的快照与 zip。

## 4　变更流程（每次发布都做）

1. **改代码与测试**：至少为每个新错误/回执字段/语法形式加测试；保持旧语法不回归。
2. **构建**：
   ```powershell
   cargo build --release --offline
   cargo test --release --offline   # 与 debug 测试都要通过
   cargo test --offline
   ```
3. **记录**：`experiment/records.py`（workspace 状态/证据/锁哈希必须可解释），`experiment/check_release.py`（测试总数需更新；`guarantees` 检查需通过）。
4. **性能/Agent 成本**：`experiment/agent_bench.py`，把新 `measurements/agent/summary.json` 纳入记录；回执字段/字节数不应无理由回退。
5. **示例与脚本**：`TypedDemo.cmd`、`WarehouseDemo.cmd`、`WorkspaceDemo.cmd`、`Demo.cmd`、`CheckoutDemo.cmd`（以及 `ws_owner.ps1`）都应通过；更新帮助文本中的版本号。
6. **文档**：`README.md`（新增段落）、`HANDOFF.md`（本轮状态与下一步）、`RESULTS.md`（数字及命令）、`LANGUAGE.md`（语法）、`PROOF.md`（`prove` 语义）、`GUARANTEES.md`（行为承诺）、本文件/`THREAT_MODEL.md`（信任变化时）。
7. **快照**：复制 `work/vXXX` 到 `outputs/Deep-<版本>/`，只保留发布所需内容（不含 `target/`/临时日志），同步 `images/` 等；生成 `outputs/Deep-<版本>-Windows-x64.zip`；记录 exe SHA-256 与文件数。
8. **复验**：从快照运行 demo、`deep guarantees`、`check_release.py`；确认 `deep.exe` 与 `weight` 哈希一致。

## 5　代码与证明的“维护边界”

- `src/worker.rs` 是唯一子进程边界；`src/sandbox.rs`/Job Object 是宿主保护。不要把沙箱称为多租户隔离。
- `src/proof.rs`、`src/proof/`、`src/assurance.rs` 是静态证明/验收核心。改它们时同步 `PROOF.md`、`THREAT_MODEL.md` 与反例/`unknown` 测试；“证明器没覆盖”必须保持 `unknown`，不能凭空 `proved`。
- `src/parser.rs` 的尾表达式只适用于**函数体最外层**（0.12.0）；嵌套 `if`/块体仍要求语句/`return`。若以后推广到表达式上下文，需同时更新 `LANGUAGE.md`、类型规则与测试，避免把分支值误当作返回。
- `src/data.rs`/端口/桥接代码生成与 JSON 编码是注入面；任何格式化生成都使用既有的转义与往返测试。
- `src/store/`、`src/history_index.rs`、`checkpoint` 是历史/证据的持久层；改变对象格式/哈希字段需提升格式版本并保留旧快照。
- `tests/guarantees.rs` 与 `tests/injection.rs` 是安全契约的机械门禁；不要为了方便而放宽，必要时**增加**断言。

## 6　弃用与恢复

- 不删除旧错误码、旧字段、旧语法而不经过新的 `deep-*`/`evidence` 标记与文档说明；弃用前至少保留一个完整版本的兼容读取。
- `rollback` 是追加恢复版本，不改写历史；失败候选永远不写证据、不移动 HEAD。`--advisory` 只影响 `prove` 退出码，不影响验收/发布。
- 如果发现某个保证/文档为假：先加一个会失败的测试（记录证据），再修实现或修改承诺；在 `THREAT_MODEL.md`/`GUARANTEES.md` 记下边界变化，最后才更新版本与快照。

## 7　文档地图

| 改什么 | 读/改哪里 |
|---|---|
| 行为保证/注入面 | `GUARANTEES.md`、`deep guarantees`、`tests/guarantees.rs`、`tests/injection.rs`、本文 |
| 信任基座/已知缺口 | `THREAT_MODEL.md` |
| 语言表面/错误 | `LANGUAGE.md`、`src/parser.rs`、`src/bytecode.rs`、`tests/rust_surface.rs` |
| 静态证明 | `PROOF.md`、`src/proof.rs`/`proof/`、`tests/proof.rs`、`tests/proof070.rs` |
| 证据/审计 | `VERIFICATION.md`、`CACHE.md`、`src/assurance.rs`、`src/store/`、`src/checkpoint` 相关测试 |
| Agent 成本 | `experiment/agent_bench.py`、`measurements/agent/summary.json`、`RESULTS.md` |

**判断新改动是否合格**：它是否让 `deep guarantees` 更真实、让失败更显式、让旧证据可复核、让注入面更小、让 agent 的下一步更清楚；若答案是否定的，就不要合并。
