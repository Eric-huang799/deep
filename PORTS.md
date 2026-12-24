# 跨包传递金额、资格、费用明细、文本与记录

在 [结算示例](examples/trade/deep.ws) 中，订单包同时提供售价和运费、优惠额、是否投保、两项手续费。风险包读取这些数据，决定是否放款。结算包读取两边的结果，返回一对金额，分别表示已付给商户的钱和待审核的钱。所有金额以分为单位。

0.8.0 增加 `Text` 与清单中声明、带版本号的**记录类型**；0.10.0 再增加 `Option` 与 `Result` 别名。记录、可选值和结果把订单、库存与错误一次传给下游；版本是类型名的一部分，`Invoice@1` 与 `Invoice@2` 是两种互不兼容的类型。

## 带版本的记录与文本

[仓库工作区](examples/warehouse-ws/deep.ws)用六个包走完库存解析、税率、计价、订单和两个订单版本：

```text
record Item@1 sku:Text count:I64 unit:I64
record Problem@1 code:I64 message:Text
record Stock@1 sku:Text quantity:I64
record Quote@1 gross:I64 reserve:I64
record Invoice@1 sku:Text count:I64 gross:I64 reserve:I64 available:I64
record Invoice@2 sku:Text count:I64 gross:I64 reserve:I64 available:I64 tier:Text

package tax
package stock
package billing stock tax
package orders stock billing
package orders2 stock billing
package desk orders orders2
output tax rate:I64
output stock item:Item@1 problem:Problem@1 ledger:Stock@1
output billing quote:Quote@1
output orders order:Invoice@1 error:Problem@1
output orders2 order:Invoice@2
output desk order:Invoice@2
root desk
```

在发行包根目录用 PowerShell 7 运行以下命令。`Typed-` 应在尚未使用的新目录或删除旧目录后运行。

```powershell
Copy-Item -Recurse examples/warehouse-ws typed
.\deep.exe --compact ws init typed v0 --locked
.\deep.exe --compact ws patch typed v0 v1 billing.app.quote examples/warehouse-ws/reduced.body
.\deep.exe --compact ws merge typed v0 v2 orders2.app.order examples/warehouse-ws/tier.body
.\deep.exe --compact ws patch typed v2 blocked billing.app.quote examples/warehouse-ws/bad.body
.\deep.exe --compact ws rollback typed v2 v3 v0 billing.app.quote
.\deep.exe --compact ws audit typed v3
.\deep.exe ws export typed v3 typed-snapshot
.\deep.exe --compact ws init typed-snapshot imported
```

| 版本 | 可用金额 | `billing.quote.reserve` | `desk.order.tier` | 说明 |
|---|---:|---:|---|---|
| v0 | 3,375 | 375 | `standard` | 记录、`Text` 和错误从上游传到根包 |
| v1 | 3,563 | 187 | `standard` | 只改计价函数，重验 4 包、复用 2 包 |
| v2 | 3,563 | 187 | `preferred` | 以 v0 为基准合并，保留 v1 的费率 |
| v3 | 3,375 | 375 | `preferred` | 只恢复计价函数；`@1` 与 `@2` 仍并存 |

失败的 `v2 blocked` 候选把留存额算成原价的两倍，被冻结的 `billing.checks.test_quote` 拒绝，错误码 `E_TEST`，HEAD 仍为 v2。导出的 `v3` 在新工作区初始化后状态摘要与导出前一致。

## 声明与读取

每个包保留无参数入口 `app.main()`，返回 `I64`、`Bool` 或 `Pair`；主值不能是 `Text` 或记录。一个包最多声明一行 `output`，含 1–16 个 `字段名:类型`，字段按声明顺序生成。字段类型可以是 `I64`、`Bool`、`Pair`、`Text` 或清单中声明的 `记录名@版本`。每个字段必须对应同名、无参数、类型完全匹配的 `app` 函数，`main` 不能重复声明为字段。**没有在 `output` 中列出的函数不会进入 `deps`**，下游无法调用，相当于包的私有成员。下游需要带参数调用某个包的函数时，用 `deep ws invoke DIR VERSION PKG.MOD.FN [ARGS...]`：宿主先完整复验该包，再注入该版本的上游输出并调用；参数格式与普通 `invoke` 相同（`I64`、`Bool`、`a,b`、`text:VALUE`），回执含 `package`、`entry`、`state` 与 `value`。这只是调用已发布函数，不改变版本，也不把导出面从零参数快照改成代码链接。

`record 名称@版本 字段:类型 ...` 一行声明一个可跨包的记录。名称在包内仍用普通 Deep 声明 `record Item { sku: Text, count: I64, unit: I64 }`，宿主核对字段名、顺序、类型完全一致后才接受；生产者源码里的类型名不带版本。不同包的源码各自声明自己的 `Item`，互不共享内部类型。

| [结算包](examples/trade/packages/payout/app.deep) 的表达式 | 静态类型 | v0 的意义 |
|---|---|---|
| `deps.invoice()` | `Pair` | 12,000 分售价和 500 分运费 |
| `deps.invoice__coupon()` | `I64` | 优惠 1,000 分 |
| `deps.invoice__fees()` | `Pair` | 180 分支付手续费、50 分操作费 |
| `deps.risk()` | `Bool` | 可以放款 |
| `deps.stock__item()` | 记录 `Item@1` | 字段 `sku`、`count`、`unit` |
| `deps.orders__order()` | 记录 `Invoice@1` | 与 `deps.orders2__order()` 的 `Invoice@2` 不能互换 |

下游直接写 `let item = deps.stock__item(); return item.count * item.unit;`。宿主为接收包生成类型名（如 `stock__Item_v1`）并在 `deps` 模块中声明，字段访问与本地记录一致。生成的类型名计入该包 128 项数据类型上限；同一接收包内两个依赖若生成同名类型会在初始验收时报 `E_GRAPH`。要把记录继续传给包内函数，可在包内声明结构相同的本地记录再显式构造。

- 记录名、版本、字段名、顺序和类型在初始化时冻结在清单中。`@` 后是规范十进制正整数，不接受 `@0`、`@01` 或符号。每个记录 1–16 个字段，一份清单最多 256 个记录声明。
- 记录字段可以是 `I64`、`Bool`、`Pair`、`Text`，也可以是清单中任一声明类型（记录、`Option` 或 `Result` 别名）。命名嵌套最多 4 层（记录字段与别名元素都计入），展开后每个输出最多 64 个值（`Option` 计 1 个标签加负载，`Result` 计 1 个标签加较长的分支）；声明可任意顺序书写，循环引用、未声明引用会被拒绝。不支持 `List`、`Map` 或枚举作为端口字段。输出引用未声明的名称、生产者声明与清单不符（含别名种类或元素类型不符）、字段类型错误都会在初始验收时报 `E_GRAPH`。
- 版本是类型身份的一部分，`@1` 的旧消费者不会因为清单里同时存在 `@2` 而改变。要新增版本，在清单里保留旧声明并新增 `record Name@2 ...`，由另一个生产者包导出；旧输出继续引用 `@1`。本次基线冻结整个图，已发布工作区不能原地修改记录声明，需要导出到新工作区。
- `Text` 以 UTF-8 原值传递，空格、`|`、中文以及 `\n`、`\r`、`\t` 都能保留。其他 C0 控制字符（例如 NUL）无法稳定写入生成的 Deep 源码，验收时返回 `E_GRAPH`。空串是合法值。
- 直接依赖只能沿清单中声明的边访问。`deps` 由宿主生成，`__` 是包名和字段名之间的两个下划线。字段由上游执行并验收，下游获得不可修改的结果。改变 `deps` 或直接修改已导入工作区旁边的 `deep.ws` 不会更改已发布的接口。调整字段或记录声明需导出源码、修改清单并初始化新工作区。

## Option 与 Result

`type MaybeItem@1 = Option<Item@1>` 的值在回执中是 `{"some":{"sku":"x","count":2}}` 或 `{"none":true}`；`type Outcome@1 = Result<Item@1,Problem@1>` 的值是 `{"ok":{...}}` 或 `{"err":{...}}`。消费包无需知道宿主生成的类型名即可用实例方法读取：

```text
let a = deps.src__maybe();
let c = deps.src__outcome();
if a.is_some { total = total + a.value.count; }
if c.is_err { total = total + c.error.code; }
```

完整示例见 [type_ports 测试](tests/type_ports.rs)：`Option` 的 `some/none`、`Result` 的 `ok/err` 都跨包传递，消费者用 `.is_some`/`.value`/`.is_err`/`.error` 读取，根包在 `v0` 得到 15。别名也可作为记录字段，例如 `record Order@1 item:MaybeItem@1`；生产者的 `record Order { item: MaybeItem }` 与宿主生成的嵌套类型逐层核对。

## 读回结果与故障定位

- `value` 是根包的主值，完整验收回执中的 `values` 列出每包的主值。`Pair` 使用带 `first`、`second` 两个有符号 64 位整数的对象。读取边界整数时，客户端应使用能精确处理 64 位整数的 JSON 解析器。
- 包声明了字段时，工作区的 `outputs` 按包名分组，如 `outputs.invoice.coupon`。记录输出是同字段顺序的对象，例如 `outputs.stock.item` 为 `{"sku":"WIDGET","count":3,"unit":1250}`；`Text` 按 JSON 字符串输出。`ws evidence DIR invoice V` 的 `outputs` 直接列出该包字段。状态和验收证据绑定声明与实际结果。`ws audit` 可复核历史版本。
- 所有声明的函数都会执行，包括下游未使用的字段。它们共享上游包的执行预算和双后端验收。输出中的后置条件失败返回 `E_ENSURES`。错误中可按 `package` 与 `context` 定位失败包和函数。
- 重名、未知包、缺失函数、带参数或类型不符的函数、生成的名字超过 128 字节及同一接收包内的名字碰撞会触发 `E_GRAPH`。例如同时依赖 `a` 和 `a__x`、且包 `a` 导出 `x` 时，二者都会占用 `deps.a__x`。
- 每条依赖边生成一个主值函数，再为每个字段生成一个函数。它们占用接收包的源码、模块与函数预算。若生成函数超过 1,022 个，清单已无空间留给 `app.main` 和一项必要的测试，系统直接拒绝。原有包内限制也继续生效。

命名字段用于工作区边界。包内函数可使用[文本、枚举、记录与列表](DATA.md)。跨包接口支持 `I64`、`Bool`、`Pair`、`Text`、带版本记录和 `Option`/`Result` 别名；`List`、`Map` 和枚举请拆成多个标量/记录字段输出。示例中的费率与审批规则只用于演示软件行为。

## 自动验证

[跨进程回归用例](tests/ports.rs)覆盖字段独立变化、极值、冻结接口、拒绝发布和历史恢复；[记录与文本用例](tests/records.rs)覆盖记录跨包、两个版本的并存、错误记录、文本中的分隔符与换行、冻结清单、导出再导入和锁文件。可在包根目录运行以下两组测试，或直接运行[记录工作区复核脚本](experiment/records.py)。

```powershell
cargo test --release --offline --locked --lib ports::
cargo test --release --offline --locked --test ports --test records
python -B experiment/records.py --exe .\deep.exe
```
