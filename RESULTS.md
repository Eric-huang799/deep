# Deep 0.12.0 实测与复现

[返回发行说明](README.md) · [交接](HANDOFF.md) · [零干扰保证](GUARANTEES.md) · [威胁模型](THREAT_MODEL.md) · [维护约定](MAINTENANCE.md) · [Rattle 分项结果](experiment/rattle/README.md) · [测量目录](measurements)

**0.12.0 让 `prove` 的结论诚实可判定、错误给出下一步、函数尾表达式可用，并用测试证明数据不会变成代码。** 本版 `deep.exe` SHA-256 为 `92e522d65a376209bfa8dd6aa283f75b8ccb8f4f91dcc652e8490efc32ff60c4`。Release 与 Debug 各 **167** 项测试通过；v0 状态 `dcf7cb5c0e304923b3a7cb40ac6790f73ccbafaceabb1b3a2350da69e77173e8`、v3 状态 `2fdabe3edd7a4faf259e2f491ef5716c57e2d81803d5af8de0f0da659ef09caa`、示例锁 `d2a2e3928af14cbd97c54cd8fd9eaea41d28d946c7b15ea7ff5fadc3d0b9fa41` 与 0.9.0–0.11.0 相同；0.11.0 对新工作区的双向审计通过（`evidence:1` 字节未变）。

## 0.12.0 安全与维护验证

| 验证项 | 0.12.0 结果 |
|---|---|
| `prove` 严格语义 | `pages`（已证成）→ `{"ok":true,"proved":true,"verdict":"proved",...}`、退出 0；`by_two`（未证成）→ `{"ok":false,"proved":false,"verdict":"unknown","code":"E_PROOF",...}`、退出 1；`--advisory prove` 只把退出码恢复为 0；refuted 带 `verdict:"refuted"` 与 counterexample；`suggestion` 只在完整 prove 报告中 |
| 错误提示 | `let` 重赋值：`hint` 提 `let mut`；花括号构造未知/缺失字段：`available fields: a, b`；重复字段：`only once`；`?` 非 Option/Result：提示返回类型；未知字段/方法：列出该类型可用成员 |
| 尾表达式 | `fn add(a: i64, b: i64) -> i64 { a + b }`；`fn twice(x: i64) -> i64 { let y = add(x, x); y }`；根值 6。带 `;` 的裸表达式与嵌套分支中的裸值均被拒绝（不会悄悄成为返回） |
| 低注入 | `Text` 载荷 `a"b\c` + 换行 + `e); } fn pwned() -> i64 { return 999; } //` 经 workspace 输出、生成依赖、状态、`ws invoke`：`functions:7`、负载值长度 48、`root.deps.pwned` 与 `src.app.pwned` 均 `E_UNAUTHORIZED_CALL`；`call` 的代码形状参数原样作为数据返回；日志/JSON 中换行为 `\u000a` |
| 零干扰扫描 | `deep guarantees` 新增 `eval/plugins/ffi/shell/code_from_data:false`；`tests/guarantees.rs` 4 项：依赖白名单、无网络/遥测/动态加载/shell 标识、子进程仅 `src/worker.rs`、机器可读保证字段 |
| 发布/升级 | `ws_owner.ps1`：59 命令/30 拒绝/4 会话命令（`-OldExe 0.8.0` 时 66/32/4），`verified_signatures:8`；0.7.0/0.8.0 升级路径通过；五个演示通过 |

## 0.12.0 DSH 调用成本

```powershell
python -B experiment/agent_bench.py --exe .\deep.exe --output measurements/agent/summary.json
python -B experiment/check_release.py
```

方法同 0.11.0（见下文归档）：每次调用新进程，`warehouse-ws` 副本，中位数 7 次；常驻会话 5 条输入重复 5 次、按行平均。

| 操作（新进程） | 中位数 ms | 回执字节 |
|---|---:|---:|
| `--compact guarantees` | 9.2 | 623 |
| `--compact ws status .` | 14.1 | 701 |
| `--compact ws context . billing.app.quote` | 26.8 | 1110 |
| `--compact ws body . billing.app.quote` | 14.5 | 249 |
| `--compact ws evidence . billing` | 14.5 | 485 |
| `--compact --select billing ws run . v0` | 37.3 | 325 |
| `--compact ws invoke . v0 stock.app.parse text:bolt|4|275` | 28.0 | 246 |
| `--compact ws try-patch . v0 billing.app.quote reduced.body` | 30.8 | 275 |
| `--compact ws patch . v0 v1 billing.app.quote reduced.body` | 54.0 | 852 |
| `--compact ws init . v0` | 95.9 | 837 |

- 常驻 `ws serve`：每行 20.4 ms / 471 B（5 条输入，5 次）。这些是单机单次观测，不是吞吐基准。
- `guarantees` 字节由 458 增至 623，来自 `eval/plugins/ffi/shell/code_from_data` 与 `input` 字段；其余操作的字节数与 0.11.0 相同。
- 数据来源：[agent 摘要](measurements/agent/summary.json)、[records 摘要](measurements/records/summary.json)、[Release 测试日志](measurements/release-tests.txt)、[Debug 测试日志](measurements/debug-tests.txt)。

## 0.11.0（归档）DSH 调用成本

```powershell
python -B experiment/agent_bench.py --exe .\deep.exe --output measurements/agent/summary.json
python -B experiment/check_release.py
```

方法：`warehouse-ws` 在工作区中初始化到 v0；每次调用启动一个全新的 `deep.exe` 进程，计时含进程启动、命令执行、stdout 写出和退出；读操作在已初始化副本上运行，写操作（`init`/`try-patch`/`patch`）每次使用新的仓库副本。中位数取 7 次。常驻会话用 5 条输入（`status`、`context`、`body`、`evidence`、`run`，均带 `--select billing`）重复 5 次，按行平均。

| 操作（新进程） | 中位数 ms | 回执字节 |
|---|---:|---:|
| `--compact guarantees` | 11.5 | 458 |
| `--compact ws status .` | 15.4 | 701 |
| `--compact ws context . billing.app.quote` | 29.4 | 1110 |
| `--compact ws body . billing.app.quote` | 16.7 | 249 |
| `--compact ws evidence . billing` | 17.1 | 485 |
| `--compact --select billing ws run . v0` | 43.3 | 325 |
| `--compact ws invoke . v0 stock.app.parse text:bolt|4|275` | 32.4 | 246 |
| `--compact ws try-patch . v0 billing.app.quote reduced.body` | 32.6 | 275 |
| `--compact ws patch . v0 v1 billing.app.quote reduced.body` | 63.0 | 852 |
| `--compact ws init . v0` | 80.4 | 837 |

- 常驻 `ws serve`：每行 21.05 ms（min 20.4 / max 23.0），每行 471 字节；同样的 5 条命令各自新进程的中位数平均为 23.47 ms。会话省掉的主要是启动与重复加载，`run` 本身仍要重验，所以平均只快约 10%；主要收益在小回执的连续调用与按行 `--select` 的 token 裁剪。
- 这些数字只描述本机（Windows 11 x86-64）上单次工具往返，不含 tokenizer 重算，也不是吞吐基准；换机器或加载会变。
- 计时脚本同时核对每个回执成功；`check_release.py` 复核 agent 摘要绑定本版 exe，并要求全部操作有正的延迟与字节数。

## 0.11.0 Rust 表面与零干扰

| 验证项 | 0.11.0 结果 |
|---|---|
| Rust 风格工作区 | `mod`、`pub struct`、`String`/`i64`/`bool`、块注释（可嵌套）、`let mut`、`Item { count: 4, sku: "bolt" }` 与跨包端口一起通过两次验证，根值 4、`src.app.sum` 返回 5、`tests:2` |
| 错误路径 | 花括号构造缺字段/未知字段/重复字段报 `E_TYPE`；给不可变 `let` 赋值报 `E_IMMUTABLE`；未闭合块注释报 `E1002`；孤立 `*/` 报 `E1002` |
| 旧写法 | `module`/`record`/位置构造/`var` 的旧测试与示例保持不变；两种写法可混用 |
| 零干扰 | `deep guarantees` 返回 network/telemetry/remote_policy/content_refusal 均为 false、`deterministic:true`、`environment_controls:false`、`child_processes:["self"]`、`formats` 含 `deep-w6`、`evidence_marker:1`；`tests/guarantees.rs` 校验 `Cargo.toml` 只有 `dynasmrt`、`Cargo.lock` 全在白名单、`src/**/*.rs` 无网络/遥测标识 |
| 测试 | Release 与 Debug 各 **162** 项通过（0.10 为 154；新增 3 项 rust_surface、3 项 guarantees、1 项 agent_loop、1 项 parser 单元测试），默认跳过 1 项历史压力测试 |

- 记录工作区流程未变：6 包、9 测试，v0/v1/v2/v3 根值 3,375/3,563/3,563/3,375，重验/复用 6/0、4/2、2/4、4/2；状态摘要 v0 `dcf7cb5c…`、v3 `2fdabe3e…`，示例锁 `d2a2e392…`。
- 0.7.0/0.8.0 升级路径仍分别通过（升级后 `a4cce5ea…`、`dcf7cb5c…`）；0.9.0 与 0.11.0 双向审计通过（`--compat-exe ..\Deep-0.9.0\deep.exe`）；另外手工验证 0.10.0 与 0.11.0 互相 `ws audit` 对方的工作区也通过，状态同为 `dcf7cb5c…`。
- 0.11.0 的证据格式仍为 `"evidence":1` 与 `deep-w6`；含新 Rust 表面语法的源码与旧版程序无法互相复核（旧版解析器不认识），需要保持旧版可审计时请保留旧程序与旧快照。
- 0.10.0 的 `WORKSPACE.md` 表格里有一处字面量 `\n` 排版错误，本版已修正（不影响行为）。

## 以下为 0.10.0 归档测量

下面这一节由 0.10.0 原版程序（SHA-256 `ae2d2aed034268ead294e4860041d65a3e175aeb23d0a69d606b48820f25bc5b`）采集，保留作对照，未在 0.11.0 上重跑。

## 0.10.0 类型化端口、调用与互认

```powershell
python -B experiment/records.py --exe .\deep.exe --old-exe ..\Deep-0.7.0\deep.exe --old080-exe ..\Deep-0.8.0\deep.exe --compat-exe ..\Deep-0.9.0\deep.exe
```

| 验证项 | 0.10.0 结果 |
|---|---|
| `Option`/`Result` 端口 | `Option<Item>` 的 `some/none`、`Result<Item,Problem>` 的 `ok/err` 跨包传递；消费者读 `.is_some`/`.value`/`.is_err`/`.error`，根值 15；回执为 `{"some":...}`、`{"none":true}`、`{"ok":...}`、`{"err":...}`；导出再导入状态一致 |
| 别名形状校验 | 元素是 `Problem` 而清单写 `Item`、别名是 `Option` 而清单写 `Result`、引用缺失类型、别名环、展开超过 64 值，均在 `ws init` 报 `E_GRAPH` |
| `ws invoke` | `ws invoke . v0 stock.app.parse text:bolt|4|275` 返回 `{"ok":{"sku":"BOLT","count":4,"unit":275}}`；`text:bad` 返回业务 `err`；未知函数、参数个数错误、未知包均拒绝；不产生版本 |
| 0.9.0 互认 | 0.9.0 与 0.10.0 各自创建 `examples/warehouse-ws` 工作区，对方 `ws audit` 均 `evidence_match:true`，状态摘要同为 `dcf7cb5c…`，无需 `ws upgrade` |
| 测试 | Release 与 Debug 各 154 项通过，默认跳过 1 项历史压力测试 |

- 记录工作区仍是 6 包、9 个测试：v0/v1/v2/v3 根值 3,375/3,563/3,563/3,375，重验/复用为 6/0、4/2、2/4、4/2；状态摘要与 0.9.0 相同（v0 `dcf7cb5c…`、v3 `2fdabe3e…`），示例锁仍为 `d2a2e392…`。
- 0.7.0 工作区升级（`--old-exe`）：原状态 `8c84c7eb…`，升级后 `a4cce5ea…`；0.8.0 升级（`--old080-exe`）：原状态 `b02b5c86…`，升级后 `dcf7cb5c…`（与全新初始化一致）；两条路径都验证旧程序无法打开升级后仓库、原副本可自行审计、新程序拒绝对旧版本直接 `audit`（`E_POLICY`）。
- 单次墙钟：`init --locked` 84.33 ms、`patch` 57.29 ms、`merge` 51.10 ms、被拒绝的 `patch` 30.34 ms、`rollback` 60.44 ms、`audit` 32.31 ms、`ws run` 35.31 ms。每项只测一次，含进程启动，不是配对基准。
- 证据格式未变（`"evidence":1`、`deep-w6`），状态摘要与 0.9.0 一致；0.9.0 的清单解析器会拒绝含新 `type` 行的清单。

## 以下为 0.9.0 归档测量

下面这一节由 0.9.0 原版程序（SHA-256 `953b3a9c7e8aa5165b51360c06f552dfdad1af7c14d0c03dda4f406f3a619709`）采集，保留作对照，未在 0.10.0 上重跑。

## 0.9.0 接口与升级

```powershell
python -B experiment/records.py --exe .\deep.exe --old-exe ..\Deep-0.7.0\deep.exe --old080-exe ..\Deep-0.8.0\deep.exe
```

| 验证项 | 0.9.0 结果 |
|---|---|
| 方法调用 | `s.trim()`、`s.contains`、`rows.push`、`counts.get_or`、`Option.unwrap_or` 与静态形式等价；未知方法按 `E_FIELD` / `E_UNKNOWN_NAME` 拒绝 |
| 完整 `fn` 补丁 | 接受；改变返回类型、参数名或契约时 `E_PATCH` 且 HEAD 不动 |
| `--select` 投影 | `--compact --select billing,desk ws init` 的 `outputs` 只剩这两个包，`verified:6`，状态摘要与全量一致；未知包 `E_GRAPH`；完整回执的 `values`/`validated` 同样投影 |
| 嵌套记录端口 | `Address@1 → Person@1 → Team@1` 跨包输出嵌套 JSON，根值 200,003；错误形状、缺声明、自引用/成环都在 `ws init` 报 `E_GRAPH` |
| 证据头 | 工作区与普通项目均为 `"evidence":1`，不再含 `"compiler"` |
| 0.7.0 工作区升级 | 原状态 `8c84c7eb…`，升级后 `a4cce5ea…`；旧程序不能打开升级后仓库，原始副本仍可审计 v0 |
| 0.8.0 工作区升级 | 原状态 `b02b5c86…`，升级后 `dcf7cb5c…`，与 0.9.0 从相同源码全新初始化的状态一致 |
| 测试 | Release 与 Debug 各 148 项通过，默认跳过 1 项历史压力测试 |

- 记录工作区仍是 6 包、9 个测试：v0/v1/v2/v3 根值 3,375/3,563/3,563/3,375，重验/复用为 6/0、4/2、2/4、4/2；v3 状态 `2fdabe3e…`，`ws export` 再初始化与 v3 相同；示例锁仍为 `d2a2e392…`。
- 单次墙钟：`init --locked` 128.45 ms、`patch` 45.88 ms、`merge` 53.27 ms、被拒绝的 `patch` 30.15 ms、`rollback` 61.78 ms、`audit` 32.86 ms、`ws run` 34.76 ms。每项只测一次，含进程启动，不是配对基准。
- `ws_owner.ps1` 不带旧程序时 59 条命令、30 次拒绝、8 次签名通过；`-OldExe` 指向 0.8.0 时 66 条命令、32 次拒绝通过，包含从 0.8.0 工作区全图升级和签名审计。0.7.0 工作区的升级由 `records.py --old-exe` 覆盖。
- 证据格式自 0.9.0 起与编译器版本解耦；0.9.0 仍用 `deep-w6` 标记本版生成的工作区版本。旧版本由原程序审计，或由 0.9.0 完整 `ws upgrade` 后再审计。

## 以下为 0.8.0 归档测量

下面两节由 0.8.0 原版程序（SHA-256 `e47ab02832b8cc7b5a32cb621edd06cdeab64ec256ec22d020c0935eeedacd21`）采集，保留作对照，未在 0.9.0 上重跑；其状态摘要属于当时的证据格式。

## 0.8.0 记录与文本端口

```powershell
python -B experiment/records.py --exe .\deep.exe --old-exe ..\Deep-0.7.0\deep.exe
```

| 步骤 | 根值 | 留存 | `tier` | `verified` | `reused_packages` |
|---|---:|---:|---|---:|---:|
| `init --locked` | 3,375 | 375 | `standard` | 6 | 0 |
| `patch billing.app.quote`（v1） | 3,563 | 187 | `standard` | 4 | 2 |
| `merge orders2.app.order`（v2） | 3,563 | 187 | `preferred` | 2 | 4 |
| `rollback billing.app.quote`（v3） | 3,375 | 375 | `preferred` | 4 | 2 |

- v0 的 `outputs.stock.item` 为 `{"sku":"WIDGET","count":3,"unit":1250}`，`stock.problem` 为 `{"code":1,"message":"invalid number"}`，`desk.order` 同时含 `@1` 与 `@2` 共有的字段和 `tier`。`orders.order` 与 `orders2.order` 是两个不同名义类型的记录，根包核对它们后构造自己的 `Invoice@2`。
- 错误候选把留存额算成原价的两倍，`billing.checks.test_quote` 返回 `E_TEST`，HEAD 保持在 v2。v3 的状态摘要为 `739d2074…`，`ws audit` 回执 `evidence_match:true` 且状态相同；`ws run v0` 恢复 v0 的状态摘要 `b02b5c86…`。
- `ws export v3` 后在新目录 `ws init` 得到与 v3 相同的状态摘要和全部 `outputs`。示例锁文件的 SHA-256 为 `d2a2e3928af14cbd97c54cd8fd9eaea41d28d946c7b15ea7ff5fadc3d0b9fa41`，`ws lock` 与 `ws check-lock` 一致，`--locked` 初始化通过。
- 兼容性：0.7.0 原版 `deep.exe`（SHA-256 `209cd2da8c9c4afe3ea7074e5998c48f0ff88edda627e5afc7d11adc7a66ae45`）创建的标量工作区可由 0.8.0 读取状态、证据、源码并导出；`ws patch` 等写入被拒绝，提示升级。`ws upgrade` 全图重验后追加 `deep-w5` 版本（值与原版本相同，摘要 `454d50da…`），0.8.0 可 `run`/`audit` 新版本。升级后的仓库旧程序无法打开；在升级前保留的原始副本上，0.7.0 审计其 `deep-w4` v0 仍为 `8c84c7eb…`。证据记录内嵌编译器版本，所以跨版本的历史重验始终用原程序，这一点与 0.6.0→0.7.0 相同。
- 签名的 0.7.0 工作区：0.7.0 用 Owner 公钥初始化 `market` 后，0.8.0 `ws propose market owner.pub up.txt upgrade v0 v1` → `Sign-DeepProposal.ps1` → `ws apply market owner.pub up.sig upgrade v0 v1` 全图重验并追加 v1（状态 `542a3ee9…`）；`ws audit v1` 通过，`ws policy v1` 显示 `verified_signatures:1`，工作区身份和 Owner 指纹不变。[Owner 工作流脚本](experiment/ws_owner.ps1)不带旧程序时 59 条命令、30 次拒绝、8 次签名通过；`-OldExe` 指定 0.7.0 时 66 条命令、32 次拒绝通过。
- 单次墙钟观测：`init --locked` 96.22 ms、局部 `patch` 44.50 ms、`merge` 41.33 ms、被拒绝的 `patch` 30.32 ms、`rollback` 61.36 ms、`audit` 32.30 ms、`ws run` 34.76 ms。每项只测一次，含进程启动，不是配对基准。
- `cargo test --release` 通过 142 项，默认跳过 1 项历史压力测试。新增 [ports 单元测试](src/store/workspace/ports.rs)、[记录集成测试](tests/records.rs) 共 5 项。

## 以下为 0.7.0 归档测量

下面到文末的数字都在 0.7.0 原版程序上采集，用于保留历史对照，未在 0.9.0 上重跑，不能当作 0.9.0 的耗时。归档快照与可执行文件在上一版发行目录，复核时使用当时的 `experiment/check_release_070.py`。

**此前全图验收耗时增加 9.22% 的问题在本机复测中已消除。** 本次对 0.6.0 和 0.5.0 分开做了两组配对测试，每组 10 轮中 0.7.0 都更快。局部提交与回退的中位数变化小，跨包并发吞吐低于历史记录。

机器为 Windows 11 x64、24 逻辑处理器。[工具版本与输入摘要](measurements/compute070/environment.json)和[工程模型](measurements/hot070/model.json)随包提供。时间均为实测，未锁频、未清空操作系统文件缓存。下文的耗时变化按两组中位数之比计算，不外推到别的硬件。大型工程由生成器产生，函数形态重复，主要考验依赖传播、验收、进程开销与历史管理。业务覆盖另用可运行的库存与计费应用检查。

## 百万行工程

主工程有 104,373 个函数，1,337,658 有效代码行，1,648,933 物理行，1,717 个模块，154 个包，536 条包间依赖。[模型及计数口径](MEGA_MODEL.md)

| 同源配对，单位 ms | 旧版中位数 | 本版中位数 | 结论 |
|---|---:|---:|---|
| [0.6.0 全图验收](measurements/fullcomparison/summary.json) | 1,009.18 | 607.32 | 耗时减少 39.82% |
| [0.5.0 全图验收](measurements/full050/summary.json) | 980.06 | 672.06 | 耗时减少 31.43% |
| [0.6.0 局部提交](measurements/edits/summary.json) | 42.31 | 42.80 | P95 从 52.67 降到 49.73 |
| [0.6.0 选择性回退](measurements/edits/summary.json) | 35.82 | 35.89 | P95 从 41.53 降到 40.10 |

全图两次实验分别生成字节一致的两个工程，初始化后预热一轮，每轮交替先后顺序，独立新进程执行 `ws run`，统计从启动至收到回执。逐次核对 154 个包的结果与 Python 参考值及验收数。两次测出的本版时间有波动，用各自同轮基线比较。优化包括对相同不可变源码快照合并固定与验收步骤，减少重复解析，工作进程并行启动，全图并发上限从 6 提到 12。不同新旧源码仍分别检查，保留 VM 和原生执行核对。局部路径上限保留 6。未测峰值内存，更多进程的资源成本需另行评估。

局部配对采用两个常驻进程，预热一次，交错完成 20 轮，每轮提交和恢复都校验包值与影响范围。提交中位编译数为 4，包含依赖产生的代码。恢复为 0，仍验收 4 个包。单独跑的[四模式测试](measurements/hot070/summary.csv)测得常驻局部提交和恢复分别为 39.34 和 35.14 ms，内存命中分别为 867 和 871。独立 CLI 为 109.78 和 105.50 ms。全图变更影响所有包，常驻提交和恢复为 844.84 和 844.95 ms，各 3 次。初始化一次 3.47 s。[只预验不发布](measurements/preview/summary.json)的中位数为 28.60 ms，P95 为 30.09 ms。

四种运行模式各走过 49 个版本，合计 96 次恢复、4 次预期失败且版本头不变、8 次审计。与归档的 0.6.0 历史逐版对照，49 × 154 个包主值一致。[多输出工程](measurements/structured/summary.json)另含 104,758 个函数和 256 个具名输出，检查批量提交、局部回退、7 包传播及组合违反总额限制时的拒绝。

[签名工作流](measurements/workspace-owner.json)执行 89 条命令，包含 35 次预期拒绝，覆盖原 Owner 授权升级、历史审计及撤权。大工程单次签名提案至应用，修改 230.75 ms，回退 211.84 ms，恢复后状态摘要与初始一致。另测 [0.6.0 大工程迁移](measurements/upgrade.json)、[0.4.1 迁移](measurements/upgrade041.json)与[十万条合成历史](measurements/history070.csv)。历史条数与函数数分开统计。

## 多 Agent 和 Token

[8 个独立进程、每组 5 轮](measurements/parallel070/summary.json)。以成功修改数除以整组墙钟耗时。旧版吞吐取自 0.6.0 归档，未同轮配对，无法分离版本与机器负载的影响。

| 操作 | 成功修改 | 发布数 | 0.7.0 修改/秒 | 0.6.0 历史修改/秒 |
|---|---:|---:|---:|---:|
| 跨店铺独立合并 | 40/40 | 40 | 14.184 | 16.792 |
| 同模块不同函数 | 40/40 | 40 | 8.261 | 7.733 |
| 同一函数竞争 | 5/40 | 5 | 3.704 | — |
| 跨店铺批量 | 40/40 | 5 | 23.641 | — |
| 同模块批量 | 40/40 | 5 | 59.783 | — |

同一函数的另外 35 次请求全部明确报告冲突。两种错误批次都未部分发布。跨店铺独立合并比历史低 15.53%，有 35 次内部重试，提交锁等待中位数 120.94 ms。下一轮优先复测该项并分解排队成本。批量修改一次产生一个版本，不能代替需要逐次审批的场景。

[同样 8 次编辑的实际交互量](measurements/mega_tokens/tokens.csv)，按 `o200k_base` 对命令、候选、计划、读取和写入回执计数。完整模块读取和替换为 213,040 Token，完整读取加函数补丁为 123,164，读取函数体加补丁为 **3,376，节省 98.42%**，三者都发布 8 次。合并为单次批量发布为 2,534。数字不含模型推理、规划和外层提示，也没有把别的语言作为 Token 基线。单个目标读模块、函数体、带依赖的 `context` 分别为 15,157、181、524 Token。

## 契约能证明到哪一步

[静态验证](PROOF.md)新增四变量线性关系、整数区间细分、计数循环归纳与跨模块调用检查。冻结的 `// deep:prove` 对指定入口生效，未能证明时阻止发布。错误在下层函数时可用入口参数复现。[跨层实例](measurements/proof070.json)包含对 4,097 个计数输入的核验、区间细分和错误参数 37。

[五组生成测试](measurements/proof-grid.txt)合计 2,283 个程序、58,046 组有限域输入。VM 对照判定的 780 个有效程序全部得到证明，1,503 个无效程序均返回了经执行确认的反例。未发现错误放行。文件中的 `proof_grid` 是同一批 1,134 个程序的旧分析器对照，计数时只纳入 `solver_grid`，有效程序证明数从 302 增至 442。样本全部符合预期不能证明分析器完备或可靠，也不涵盖任意循环、递归、容器或机器码生成。整个应用保留 `not_proven`。

## 软件开发与业务实测

[四包仓库应用](APPLICATIONS.md)使用本地包锁、泛型记录、定容集合、结构化错误、文本和文件任务。用固定种子 7801 产生 8,192 条订单，每档 5 次，双后端执行，按输入顺序逐行对照 Python 并核对输出摘要。[完整结果](measurements/application/summary.json)

| 工作进程 | 中位数 ms | 每秒处理行数 |
|---:|---:|---:|
| 1 | 180.43 | 45,403 |
| 4 | 90.95 | 90,072 |
| 8 | 86.93 | 94,233 |

同一批 512 行的单次端到端对照，逐行 `stream` 为 1,066.95 ms，单工作进程 `task` 为 57.65 ms。两者的输入输出方式和调用开销不同。这组只检验机制，不能视作普遍加速比。状态任务分段恢复与一次性运行一致，错误输入第 8,193 行被拒绝，既有文件不被覆盖。

另将业务接入 155 包、104,385 函数、1,337,739 有效行的工作区。修改传播到 5 个包，5 个历史版本各执行 512 笔，输出摘要按 A → B → C → B → A 恢复。另有[库存数据核对](measurements/inventory.json)与[本地开票服务测试](measurements/server.json)。后者 123 个回环连接，正常 100、业务错误 7、其他拒绝 15、旧版本拒绝 1，响应中位数 5.80 ms，P95 为 25.93 ms。网络由 Rust 示例承载，未做生产并发或公网安全测试。

## 纯计算

同样的 16,000 笔整数结算，热测种子 2345，期望值 744291008。[同机配对](measurements/paired/summary.json)预热 20 轮，交错 121 轮并核对结果和指令消耗。拆函数原生计算 0.1535 → 0.1401 ms，耗时降低 8.73%，110 轮更快。双后端 1.6467 → 1.5820 ms，耗时降低 3.93%，96 轮更快。另有[循环差分](measurements/loop_diff.json)和[失败候选回放](measurements/witness.txt)。

| 拆函数结算，中位数 ms | 热计算 | 热请求往返 | 新进程往返 |
|---|---:|---:|---:|
| Rust | 0.0751 | 0.1076 | 16.43 |
| Node.js | 0.1195 | 0.2604 | 64.51 |
| Deep 原生 | 0.1407 | 1.9233 | 30.76 |
| Deep 双后端 | 1.6029 | 3.3603 | 34.08 |
| CPython | 2.7776 | 2.8408 | 107.80 |

[主测](measurements/compute070/summary.csv)与[独立复跑](measurements/repeat070/summary.csv)均预热 20 轮，热测 61 轮，新进程 17 轮。各运行时的隔离、错误检查与进程协议不同。这里 Deep 原生热计算仍落后 Rust 与 Node.js，默认双后端的请求往返也慢于 Python。

## Rattle 对照的范围

已取得上游源码并在 Windows x64 上适配 AnTT。[专项实验和复现入口](experiment/rattle/README.md)包括原始记录与适配范围。整数证明工程共 126 个模块、3,651 项声明，禁用缓存检查中位数 1,672.61 ms，缓存不变 200.44 ms，修改一条证明 234.93 ms。另用直接检查入口验证 2,293 个官方核心样例，接受和拒绝符合预期，含显式传入公理的 102 项。另一个核心入口有两个正例未通过。

以准备好的空 core 包调用上游参考前端，三个结算函数合并检查通过，5 次正式测量中位数 724.05 ms，另两份类型错误和语法错误样例均被拒绝。该时间包含 AnTT 启动、读取缓存、检查驱动与求值。尚未生成同题原生可执行程序，不能用它与 Deep 的业务执行或百万行验收计算速度比。

## 复现命令

在解压后的目录中用 PowerShell 7 执行。离线核验可直接读取随包数据，测试源码需要 Rust 和 Windows 链接器。两个构建模式各通过 137 条测试，默认忽略的十万条历史压力测试已单独运行。测量用 Python 3.12，跨语言比较另需 Node.js 和 Rust，Token 与预验计数使用 tiktoken 及对应词表。旧版目录应与本发行目录同级，输出使用未占用的位置。

```powershell
python -B experiment/check_release.py
cargo test --offline --locked --release
cargo test --offline --locked
cargo test --offline --locked --release --lib proof:: -- --nocapture --test-threads=1
cargo test --offline --locked --release --lib synthetic_index_100k -- --ignored --nocapture --test-threads=1
$old = '../Deep-0.6.0/deep.exe'
python -B experiment/paired_full.py $old ../full060
python -B experiment/paired_full.py ../Deep-0.5.0/deep.exe ../full050
python -B experiment/paired_edits.py $old ../edits
python -B experiment/hot_bench.py ../hot
python -B experiment/hot_bench.py --compare ../Deep-0.6.0/measurements/hot060 ../hot/results
python -B experiment/parallel_bench.py --repo ../hot/initial --out ../parallel
python -B experiment/mega_tokens.py --repo ../hot/initial --out ../tokens
python -B experiment/preview.py ../hot/initial ../preview
python -B experiment/structured.py ../structured
python -B experiment/application.py ../application --large
python -B experiment/paired.py $old ../pairs
python -B experiment/compute/measure.py --deep ./deep.exe --out ../compute
python -B examples/proof070_replay.py --exe ./deep.exe --out ../proof070.json
python -B examples/data070_verify.py --exe ./deep.exe --out ../data070.json
python -B experiment/server_verify.py --exe ./deep.exe --server ./invoice_server.exe --out ../server.json
./experiment/ws_owner.ps1 -Scratch ../owner-test -Exe ./deep.exe -OldExe $old -Large
```
