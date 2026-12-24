# 从一个包到可重复运行的应用

[仓库开票示例](examples/warehouse)把费率、计费、库存和订单入口分成四个包。宿主决定可读取的文件、写入的位置和并行度，Deep 函数只处理输入值。批量计算会检查版本和验收材料，按输入顺序保存结果。双击 [WarehouseDemo.cmd](WarehouseDemo.cmd) 会在发行目录下新建演示项目。

## 从源码建库

在发行目录用 PowerShell 7 执行，以下各个输出名均须尚不存在。

```powershell
$src = 'examples/warehouse'
.\deep.exe pkg tree $src
.\deep.exe pkg check $src
.\deep.exe --compact pkg build $src store v0
.\deep.exe prove store app.hold
.\deep.exe task store v0 app.invoice "$src/orders.txt" bills.jsonl 4
Get-Content bills.jsonl -Encoding utf8
```

首笔输入 `widget|3|1250` 表示 3 件单价为 1,250 分的商品。留存款 375 分，可用金额 3,375 分。

```json
{"ok":{"sku":"WIDGET","quantity":3,"gross":3750,"reserve":375,"available":3375}}
```

这是 `Result` 的业务值。对于可处理的业务错误，函数可以返回 `{"err":"invalid number"}`，后续行仍可正常计算。若发生断言或契约失败、越界、超限、后端分歧或文件错误，任务失败，不生成新的目标文件。诊断中的 `row` 从 1 开始，`batch_row` 是当前批内行号。

### 包和锁文件

[应用清单](examples/warehouse/deep.pkg)可列出多个直接依赖。

```text
package warehouse 1.0.0
use billing 1.2.0
use stock 1.0.0
```

应用内的 `src/*.deep` 保存本地模块。所有依赖，无论直接或间接，均从同一应用根目录下的 `deps/包名/精确版本/deep.pkg` 和同级 `src/*.deep` 读取。示例中 `billing` 引用 `tax`。没有网络拉取和安装脚本。依赖名使用小写 ASCII 标识符，版本用三段无前导零的无符号整数。环、同名不同版本、重复依赖、仅大小写不同的模块名、依赖抢占 `app` 或 `checks` 会被拒绝。

`pkg tree` 解析当前源码并列出依赖。首次建库或有意换版时，检查所有来源后执行 `pkg lock DIR` 生成或更新 `deep.lock`。锁定所有清单和源码原始字节，注释和换行也在范围内。`pkg check` 只重算锁并核对。`pkg build DIR NEW_DIR VERSION [--owner PUB]` 校对锁后用同一批内容创建普通项目，运行完整验收。编译或验收失败时可能留有新的构建目录，只有已发布的 HEAD 有效。源码包锁用于导入，后续已发布修改通过历史清单和内容摘要追踪。锁与源码若能由同一人任意替换，宿主还需单独保存已审核的锁摘要。

这里的依赖解析会将源码组成一个普通项目，模块名在项目内全局可见，未做每包私有可见性或泛型函数实例化。上限为 64 个包、24 层、512 条导入、共 64 个模块和 512 KiB 源码。更大的应用用下文的工作区。

## 并行处理与状态恢复

| 任务 | 入口契约 | 输出格式 |
|---|---|---|
| `task DIR VERSION MOD.FN INPUT OUTPUT [JOBS]` | 一个 `Text` 入参，返回 Deep 值 | 每行一个 JSON 值，保持输入顺序 |
| `fold DIR VERSION MOD.FN INPUT OUTPUT [PREVIOUS]` | `(state: Text, row: Text) -> Text` | 最后一行计算后的原始 UTF-8 状态，可以再次读入 |

```powershell
.\deep.exe fold store v0 stock.move "$src/orders.txt" stock-1.txt
.\deep.exe fold store v0 stock.move "$src/more.txt" stock-2.txt stock-1.txt
Get-Content stock-2.txt -Encoding utf8
```

第二次增加 6 件 WIDGET 和 4 件 CLIP，最终有 WIDGET 11 件、CLIP 5 件、螺栓 4 件。不传前次状态时从空字符串开始。`fold` 严格串行，保留业务顺序。行和状态值各不超过 4,096 个 UTF-8 字节，输入支持 LF 和 CRLF。单行内的引号、空格和会话指令样式文本都是数据。状态格式由应用负责，跨版本续算需自行保证兼容。

`task` 默认使用至多 4 个执行进程，可显式选择 1 至 8 个。每个进程先核验一次程序和验收记录。每批最多 32 行，每个进程最多挂起两个批次，按行重置数据区和指令预算，逐行比较 VM 与 native 的值、错误和剩余预算。单次进程响应有 5 秒上限，复杂批次可能超时。输出先写到目标同目录的临时文件，写完刷盘后取得发布锁，复核当前 HEAD、源码及证据，再以不替换已有目标的方式发布。进程意外退出可能留下临时文件。

输入文件由调用方提供，程序运行期间请使用不变的副本。宿主需保护目录、文件和程序路径。任务绑定版本，不能保证文件被外部修改时仍有一致的输入快照。任务成功后另外发布的回退也不会删除或改写先前导出的业务结果。

### 异步宿主 API

Rust 的 `Repository::spawn_task` 和 `spawn_fold` 返回 `Job`，调用者可以同时做其他工作，用 `is_finished()` 查询状态或用 `wait()` 获取回执。`cancel()` 请求协作式取消，在最终发布前检查。进入最后发布步骤后不能保证中止。丢弃句柄不会自动取消。详见 [Rust API](src/api.rs) 及[并发、取消和错误测试](tests/tasks.rs)。

[本机开票服务](SERVER.md)使用独立 Rust 示例接入版本库和网络，演示固定项目身份和启动审计。只面向本机联调，Deep 客户函数没有网络或任意路径访问权限。

## 扩展到多包工作区

工作区导入使用 `deep.ws` 和 `packages/包名/*.deep`，每包有独立测试。`ws lock DIR` 生成 `deep.ws.lock`，`ws check-lock DIR` 核对，`ws init DIR v0 --locked` 比较实际导入的数据再发布。已导入的工作区可运行以下两类任务。

```powershell
.\deep.exe ws task graph r2 depot.app.funded sample reports.jsonl 4
.\deep.exe ws fold graph r4 depot.stock.move orders inventory.txt
```

这里的 `graph`、`sample` 和 `orders` 可以用 `python -B experiment/application.py trial --large` 生成，再进入 `trial` 目录并换用正确的可执行文件路径。任务从指定版本的工作区状态注入上游包的主值和具名输出，重新验收执行包并核对证据。上游沿用该版本已经发布的值，整图复验用 `ws audit`。包间值限于 `I64`、`Bool` 与 `Pair`。文本、集合与复杂记录可在包内和任务边界处理。

[实测](RESULTS.md) · [工作区](WORKSPACE.md) · [Owner 与包授权](WORKSPACE_OWNER.md) · [表达能力和上限](DATA.md)
