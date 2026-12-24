# 用一个版本管理多包计算

工作区用于输入输出明确、依赖单向的纯计算。每个包都是一个可以独立验收的 Deep 项目，包内保留普通模块、类型、契约和 `checks`。工作区选择一个根包作为最终输出，把各包的源码快照、输出和验收记录放进同一份发布清单。所有包在同一台机器、同一个可信宿主上运行。

## 0.10.0 类型化端口、调用与互认

清单可以声明带版本的记录类型，`output` 字段可以使用 `Text` 或 `记录名@版本`。包的私有函数不会进入 `deps`；只有 `output` 列出的零参数函数是导出面。详见[跨包接口手册](PORTS.md)和[仓库工作区示例](examples/warehouse-ws/deep.ws)。

```text
record Item@1 sku:Text count:I64 unit:I64
record Invoice@2 sku:Text count:I64 gross:I64 reserve:I64 available:I64 tier:Text
package stock
package orders stock
output stock item:Item@1
output orders order:Invoice@2
root orders
```

- 记录与类型声明只在工作区清单中生效：`record Name@V f:T ...`、`type Name@V = Option<T>`、`type Name@V = Result<T,E>`。每个记录 1–16 个字段；字段与别名元素允许标量、`Text` 或另一个已声明类型（命名嵌套最多 4 层、展开 ≤64 个值）；一份清单最多 256 个声明，`@` 后是规范十进制正整数。别名元素必须是单个已声明类型或标量，不能内联嵌套泛型。
- 生产者包内的源码类型名不带版本，宿主核对字段名、顺序和类型。消费包由宿主生成独立的同名结构类型，两个版本互不兼容。
- 记录声明属于冻结的图清单，修改它需要导出到新工作区。`deep.ws.lock` 覆盖整份清单，因此任何记录声明变化都会使旧锁失效。
- `deep ws invoke DIR VERSION PKG.MOD.FN [ARGS...]` 完整复验目标包后注入该版本上游输出并调用带参数的包内函数；参数同普通 `invoke`（`I64`、`Bool`、`a,b`、`text:VALUE`），不产生新版本，也不改变零参数导出面。\n- `deep --select PKG[,PKG] COMMAND ...` 是 0.9.0 起的全局回执选项：`outputs`、`values`、`validated` 只保留指定包，`value`、计数、状态摘要与诊断保持完整。未知包名报 `E_GRAPH`，状态本身不受影响。完整示例见 [PORTS 手册](PORTS.md) 与 [ergonomics 测试](tests/ergonomics.rs)。
- 0.9.0 与 0.10.0 的新版本都写 `deep-w6` 与 `"evidence":1`：两版在兼容特性上可以互相 `ws audit`、继续提交，无需升级；含新 `type` 行的清单会被 0.9.0 拒绝。0.7.0（`deep-w4`）与 0.8.0（`deep-w5`）工作区仍可读取状态、证据、源码并导出，但提交新版本前须用 `ws upgrade DIR BASE NEW [--owner PUB]` 全图重验并追加一个 `deep-w6` 版本；旧版本的历史重验使用其原程序。旧程序不能打开 `deep-w6` 版本。

## 用四个包看清回退范围

[示例](examples/market/deep.ws)中，基础价格同时影响零售价和供应成本。结算包从两者计算差值。每个包都有自己的 `checks.deep`。清单每行一个声明，依赖名写在使用方后面。

```text
package base
package retail base
package supply base
package settlement retail supply
root settlement
```

在发行包根目录打开 PowerShell，使用尚未占用的 `market` 目录。

```powershell
Copy-Item -Recurse examples/market market
.\deep.exe --compact ws init market v0
.\deep.exe ws impact market base.price.list
.\deep.exe ws patch market v0 v1 base.price.list examples/market/list.body
.\deep.exe ws merge market v0 v2 base.price.promo examples/market/promo.body
.\deep.exe ws rollback market v2 v3 v0 base.price.list
.\deep.exe ws patch market v3 v4 base.price.list examples/market/expensive.body
.\deep.exe ws status market
.\deep.exe ws audit market v2
.\deep.exe ws export market v2 market-at-v2
```

| 版本 | 基础标价 | 优惠 | 结算 | 可以核对的事实 |
|---|---:|---:|---:|---|
| v0 | 100 | 10 | 171 | 两个价格函数都在 `base/price.deep` |
| v1 | 105 | 10 | 181 | 第一次修改标价 |
| v2 | 105 | 5 | 190 | 第二个编辑者仍以 v0 为基准，自动保留 v1 的标价 |
| v3 | 100 | 5 | 181 | 只恢复旧标价，优惠仍为 5 |
| v4 候选 | 120 | 5 | 219 | 基础包验收通过，结算上限 210 被突破。`E_TEST` 指向 `settlement`，HEAD 仍为 v3 |

发布后的权威源码保存在 `.deep-work` 下。输入目录只是初始导入源，之后直接改它不会改动版本。使用 `ws show` 或 `ws body` 取得指定版本的源码，用 `ws export` 导出完整可重新初始化的目录。目标目录必须为新目录。导出包括清单和各包的本地模块，省去生成的依赖模块、版本对象和缓存。

## 命令与边界

下表省略 `deep.exe [--compact] ws [--no-cache|--disk-cache]` 前缀。`DIR` 为工作区根目录，`V` 省略时取当前版本。普通项目的签名、吊销和范围探测仍走原来的无 `ws` 命令。

| 操作 | 用法与含义 |
|---|---|
| 旧版迁移 | `upgrade DIR BASE NEW [--owner PUB]` 将 0.4.1 至 0.8.0 的旧工作区全量重验并追加 `deep-w6` 发布 |
| 调用包函数 | `invoke DIR VERSION PKG.MOD.FN [ARGS...]` 复验目标包后调用带参数函数，注入上游输出 |
| 常驻会话 | `serve DIR` 启动后每行输入去掉 `ws` 和 `DIR` 的命令，`quit` 结束；行首 `--compact`、`--full`、`--select PKG[,PKG]` 只作用于当前行 |
| 批量发布 | `batch DIR BASE NEW PLAN` 同时替换多个函数体，整批只产生一个版本 |
| 首次发布 | `init DIR V [--owner PUB]` 从 `DIR/deep.ws` 和 `DIR/packages/包名/*.deep` 导入 |
| 查询 | `status DIR [V]` 读取清单和状态摘要，显示上一次验收结果。此次不会执行程序 |
| 复验 | `run DIR [V]` 全图重跑。`rebuild DIR [V]` 跳过磁盘字节码。`audit DIR [V]` 再把每份报告与原始证据对象逐字节对照 |
| 范围 | `impact DIR 包[.模块[.函数]]` 给出包级的保守依赖闭包，函数名用于确认目标存在 |
| 输入 | `show DIR 包.模块 [V]` 与 `body DIR 包.模块.函数 [V]` |
| 编辑上下文 | `context DIR 包.模块.函数 [V]` 读取函数签名、契约、正文、直接依赖声明、类型、静态报告和受影响的测试及包 |
| 验证补丁 | `try-patch DIR BASE 包.模块.函数 BODY` 双后端重验候选，返回 `published:false` 和候选状态摘要，不增加版本 |
| 严格提交 | `patch DIR BASE NEW 包.模块.函数 BODY` 要求 BASE 为 HEAD。`replace DIR BASE NEW 包.模块 FILE` 读完整模块，保持函数集合、冻结签名、契约和检查 |
| 并发编辑 | `merge DIR BASE NEW 包.模块.函数 BODY` 允许旧 BASE，合并规则见下文 |
| 恢复 | `rollback DIR BASE NEW OLD [包[.模块[.函数]]]` 省略目标则恢复全图，产生新版本 |
| 证据 | `evidence DIR 包 [V]`、`log DIR`、`export DIR V NEW_DIR` |
| 历史维护 | `checkpoint DIR`、`index-info DIR [--full]`，详见[索引说明](INDEX.md) |

`patch` 与 `merge` 只接收含外层大括号的函数体。`checks` 按字节冻结，`deps` 由宿主保留。工作区激活时不能切换到单后端发布。普通项目的 Owner 签署换代及吊销记录不会自动导入工作区。工作区只读取源文件，新建自己的冻结基线，0.6.0 可单独指定 Owner、签署发布、委派包权限与撤销授权。见[多包授权](WORKSPACE_OWNER.md)。已有 Owner 项目需要继续保留原治理路径，不能把重新导入的副本当作已获授权的历史。

预览不创建版本、源码对象、验收对象或签名。可配置的工作缓存仍可能变化。预览前后都检查当前版本，过期时请重新读取目标。普通的 `patch`、签署的 `apply` 都重新读取文件并完整验证。要锁定审阅的内容，应比较候选摘要和正式状态摘要，并在授权流程中使用签名提案。不能将预览回执作为提交凭证。小型严格修改把源码和验收记录留到取得写锁后，与清单并行刷盘，全部成功才原子替换 HEAD。发生故障时可能留下未引用对象。

无签署的常驻会话可保留上次严格修改或定向回退的一个包的源码副本。仅当最新清单摘要和目标包仍一致时，下一次严格修改或回退才并行读取落盘源码和验收候选。读取时复算对象摘要，逐模块核对原文，二者都成功才进入发布锁。磁盘文件损坏或丢失会阻止发布。回归用例见[常驻会话测试](tests/workspace.rs)。多方 `merge` 仍使用独立的准备和校正流程。

## 并发到底保证什么

普通项目和工作区都提供显式 `merge`。提交者使用不同的版本标签，以同一份已发布的源码为共同基准。控制器比较目标函数从 `fn` 到结束大括号的原文，签名、契约、函数体或其内部空白变化都算冲突。普通项目跨越 Owner 验收基线也会拒绝。只有当前目标与 BASE 相同才把候选函数体应用到最新源码。目标曾改变又恢复成相同文本时按相同处理。它不会合并同一函数内的两段差异。

- 普通项目采用乐观发布。`merge` 在发布竞争后重新读取并重验，重试窗口 30 秒。未成功时保留诊断。`Repository::merge` 和常驻会话采用同一规则。
- 工作区先读入候选文件，基于已发布的不可变快照在锁外完成验收。拿锁后再次核对 HEAD。严格命令遇到版本移动即报过期。`merge` 最多再核对一次，确认创世清单与图未变，比较基准函数与最新函数，在最新源码上重新应用变更。
- 仅在同一条 `merge` 内，包名、本地源码摘要、冻结输出声明与生成的上游输入完全一致时，才可以保留锁外取得的该包验收结果。只要有一项变化就重验该包。锁内协调完成后，状态对象、新清单、临时 HEAD 分别刷盘，全部成功才替换正式 HEAD。最终的版本顺序是线性的。锁等待窗口为 60 秒。
- 完整回执中 `speculative_us` 包含锁外准备，`wait_us` 是获取锁的时间，`lock_us` 是锁内耗时，`retries` 为内部重新核对次数。`carried` 与 `discarded` 分别计入重验时保留与淘汰的准备结果。`verified` 与编译统计按最终验收集合计算，不能据此估算全部推测成本。
- 同目标冲突返回 `E_CONFLICT`，过期的严格提交返回 `E_STALE`，重复版本号返回 `E_LABEL`。彼此独立的源码也可能组合出错误，冻结检查会否决这一组合。只有已声明的约束可以起到这道保护作用。
- 失败时 HEAD 保持不变。候选对象与先验收通过的包缓存可能保留，后续可复用。一次原子替换 HEAD 发布整图。它没有跨机器事务或跨系统副作用回滚。

## 批量修改和常驻会话

`batch` 使用 UTF-8 计划文件。每行一个目标和一个相对文件路径，用空白分隔。路径以计划所在目录为起点，不能用绝对路径、父目录跳转和符号链接。函数体文件需要包含外层大括号。同名函数只能出现一次。计划上限 64 KiB，最多 64 项，函数体总量最多 2 MiB。适用于可信宿主提供的本地计划文件。

例如，发行包的 `examples/market/edits.plan` 同时更新标价与优惠。将示例复制为 `market2`，初始化 v0 后执行以下会话。

```powershell
Copy-Item -Recurse examples/market market2
.\deep.exe ws init market2 v0
.\deep.exe ws serve market2
```

```text
--compact batch v0 joined examples/market/edits.plan
status
--compact rollback joined restored v0 base.price.list
audit
quit
```

两项批量发布得到 190，恢复旧标价后为 181。所有修改先同时装入候选快照，沿依赖图重验并集，任一失败整批拒绝。BASE 必须是当前版本。没有发布过的中间组合不能按版本回看，仍然可以单独回退某个函数。会话每条指令都会检查当前工作区身份并读取最新 HEAD，接受 `--full` 和 `--compact` 单行切换。常驻热编译的保留范围见[缓存说明](CACHE.md)。

## 源码锁与应用任务

`ws lock DIR` 对 `deep.ws` 和各包导入的源码对象生成 `deep.ws.lock`，`ws check-lock DIR` 校对。初始化时使用 `ws init DIR VERSION --locked [--owner PUB]`，在导入后校对实际对象。无锁的旧初始化方式仍可用。工作区锁是导入清单，发布后以各版本自己的内容寻址对象为准。宿主应单独保护审阅过的锁及摘要。

`ws task` 和 `ws fold` 可对一个已发布包执行带文本输入的任务，自动注入该版本的上游输出，复验该包后计算。完整运行条件见[应用手册](APPLICATIONS.md)。全图验收对同一份不可变输入合并固定接口与验收的传输开销。有源码修改或上游输出改变时仍独立传入基版。各个包都要运行测试并核对两种后端。

## 从 0.4.1 至 0.8.0 迁移（0.9.0 与 0.10.0 互认）

已登记 Owner 的旧工作区必须通过[签署升级](WORKSPACE_OWNER.md)保留原身份与授权。其余工作区请保留 **旧仓库副本和旧版可执行文件**，先在副本上运行 `deep.exe ws upgrade DIR BASE NEW [--owner PUB]`。新版检查每个包的源码与入口、冻结测试以及输出是否保持一致，完整重验成功才附加一个 `deep-w5` 版本，历史 `deep-w1` 至 `deep-w4` 对象保持原样。旧版程序无法理解新 HEAD。新程序可读取旧记录、查看与导出旧源码、在升级后把旧实现恢复至新版本。原版审计应使用旧程序和保留的旧仓库。跨升级的过期 `merge` 会报冲突。升级不会改写冻结图或自动添加输出字段。若需要更改图或导出模式，请导出后另建项目，保留原仓库。

0.7.0（`deep-w4`）与 0.8.0（`deep-w5`）工作区在升级前只能 `status`、`evidence`、`show`、`body`、`export` 等只读操作，`patch`/`merge`/`rollback`/`run`/`audit` 会报告需要 `ws upgrade`。升级全图重验后新版本写 `deep-w6`；旧版本的 `run`/`audit` 用对应原程序。0.8.0 工作区升级得到的 `deep-w6` 状态摘要与用 0.9.0 从相同源码全新初始化一致。[记录工作区复核脚本](experiment/records.py)在提供 `--old-exe`（0.7.0）和 `--old080-exe`（0.8.0）时检查两条升级路径。

## 依赖与运行模型

每个包具有 `app.main()` 和至少一个 `checks.test_*() -> Bool`。下游使用 `deps.base()` 获取基础价格，使用 `deps.invoice__insured()` 获取订单的具名字段。主值支持 `I64`、`Bool` 或 `Pair`，最多 16 个具名字段支持 `I64`、`Bool`、`Pair`、`Text` 或清单中带版本的记录，由受限 Worker 验证，经宿主以类型化字面量传入下游。没有命名输出时，JSON 中仍是 `value` 和 `values`。有命名输出时，`outputs` 按包列出字段，记录以同字段顺序的对象出现，精简回执也会保留它们。`F32x4` 只在包内使用。详见[跨包接口](PORTS.md)。

初始化拒绝缺失节点、重复边、大小写重名、环及根不可达的包。工作区冻结图结构。变更时沿反向依赖找出所有下游，按拓扑层逐层验收，即使某个中间输出碰巧不变也继续检查。复用其他包上次发布的内容寻址结果。这依赖可重复的纯函数和受信任的仓库。全图 `audit` 可检查其他包的对象及证据。

完整回执中 `values` 是所有包的结果，`validated` 列出此次重验的包。`functions` 是此次这些包的函数总数，含每条跨包边生成的桥接函数。`compiled + memory_hits + cache_hits = functions`。这三个数字衡量字节码编译和复用，恢复磁盘字节码后仍会生成本机代码。`tests` 和 `fuel` 也只累计此次执行。`state` 绑定包源码、结果及包含依赖输入摘要的验收报告。单独的发布 ID 还绑定图、版本、操作和父版本。恢复初版时 `state` 可以完全相同，发布 ID 仍然不同。

单包上限为 64 模块、1,024 函数、512 KiB 源码，包含自动生成的 `deps`。单个源文件上限 256 KiB。图清单最多 2 MiB、4,096 包、每包 512 个直接依赖。工作区最多 150,000 个版本，普通仓库 10,000 个，清单历史另有 512 MiB 预算。这里列的是拒绝阈值，实测规模见[测试报告](RESULTS.md)。超过或等于 16 个待验收包时最多启用 12 个独立 Worker，实际数受层宽与可用并行度约束。每个 Worker 均沿用原有资源限制，运行环境总占用会随并行度增加。
