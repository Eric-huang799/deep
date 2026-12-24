# Deep 0.12.0 语言与运行约定

本文主要说明单文件和普通项目。多包工程的声明、跨包调用与工作区命令见[工作区指南](WORKSPACE.md)。本地包、异步任务及文件读写见[应用手册](APPLICATIONS.md)。

本说明以随包源码和测试为准。Deep 源文件使用 UTF-8，可有开头的 BOM。一个文件对应一个同名模块。模块和函数名区分大小写，同一项目的模块名不能仅以大小写区分。模块名避开 Windows 设备文件名。`native` 模块由运行时保留。

下表描述标量核心。扩展声明及字段、泛型记录、列表、映射、Option、Result 和文本语法见[数据说明](DATA.md)。

## 1　语法速查

```ebnf
module      = "module" name ";" { function } ;
function    = "fn" name "(" [ params ] ")" "->" type
              { "requires" expr ";" } { "ensures" expr ";" } block ;
params      = name ":" type { "," name ":" type } ;
type        = "I64" | "Bool" | "F32x4" | "Pair" ;
block       = "{" { statement } "}" ;
statement   = ("let" | "var") name "=" expr ";"
            | name "=" expr ";"
            | conditional
            | "while" expr block
            | "break" ";"
            | "return" expr ";"
            | "assert" expr ";" ;
conditional = "if" expr block [ "else" (block | conditional) ] ;
call        = [ name "." ] name "(" [ expr { "," expr } ] ")" ;
primary     = integer | "true" | "false" | name | "result" | call | "(" expr ")" ;
expr        = disjunction ;
disjunction = conjunction { "||" conjunction } ;
conjunction = equality { "&&" equality } ;
equality    = relation { ("==" | "!=") relation } ;
relation    = sum { ("<" | "<=" | ">" | ">=") sum } ;
sum         = product { ("+" | "-") product } ;
product     = unary { ("*" | "/" | "%") unary } ;
unary       = { "!" | "-" } primary ;
```

标识符匹配 `[A-Za-z_][A-Za-z0-9_]*`。用 `//` 写行注释，可以包含中文。十进制整数字面量最多 19 个数字。表达式由上述基本项及下列运算符构成，优先级从高到低排列。

| 运算符 | 作用 |
|---|---|
| `-`、`!` | 一元取负、逻辑取反 |
| `*`、`/`、`%` | 乘法、向零截断除法、余数 |
| `+`、`-` | 加减 |
| `<`、`<=`、`>`、`>=` | 整数比较 |
| `==`、`!=` | 同类型相等、不等 |
| `&&` | 短路与 |
| `\|\|` | 短路或 |

同优先级二元运算左结合。短路只省去右侧的运行时求值，所有表达式与不可达语句仍经过静态检查。运算不做隐式类型转换。整数为有符号 64 位，溢出、除零会中止本次求值。

- 参数只读，`let` 定义不可重新赋值的局部名称，`var` 允许同类型赋值。局部变量必须初始化。不能遮蔽仍然可见的名称。
- `else if` 等价于在 `else` 块内再写一个 `if`，每级都计入嵌套深度。`break;` 退出最内层 `while`，从循环后的语句继续。即使在不可达分支中，循环外的 `break;` 也会触发 `E_BREAK`。为兼容旧程序，`Pair` 和 `break` 在原先的标识符位置仍可用作名称。
- 函数必须显式返回。单独的循环不构成一定返回的证据。调用同一模块函数用 `f(x)`，跨模块用 `other.f(x)`。无函数重载。
- `requires` 在函数入口执行，每个 `return` 都经过 `ensures`。后置条件能读取参数和 `result`，看不到函数体局部变量。`assert` 在原位置执行。这些布尔条件按当前输入检查。
- 项目基线中每个函数的 `requires` 和 `ensures` 都禁止调用函数，包括内建函数，防止通过替换依赖改变判定。要检查 `Pair` 的各分量，可在 `checks.deep` 中调用 `native.first` 和 `native.second`。支持[有限枚举与反例](VERIFICATION.md)。内建的记录字段、枚举成员和 Text 字面量可用于动态契约，详见[数据说明](DATA.md)。
- 支持递归、分支、循环、整数对和固定四路向量。新增 Text、record、enum 和有上限的 list，语法、调用和边界见[数据与输入](DATA.md)。尚无泛型、可变引用、持久化业务状态、GPU 或任意外部函数接口。

### 复合值与内建函数

| 函数 | 说明 |
|---|---|
| `native.pair(a,b)` | 把两个 I64 组合成一个 Pair，顺序和精度均保留 |
| `native.first(p)` | 读取 Pair 中的第一个 I64 |
| `native.second(p)` | 读取 Pair 中的第二个 I64 |
| `native.f32x4(a,b,c,d)` | 四个 I64 转为 F32x4。大整数可能舍入 |
| `native.vector_add_f32(a,b)` | 两个 F32x4 逐项相加，任一结果非有限就失败 |
| `native.lane(v,i)` | 从第 0 到第 3 路读取，值必须是可表示为 I64 的有限整数 |

`Pair` 按值传递，可作参数、局部变量或返回值。`==` 与 `!=` 逐项比较，不支持大小比较、算术或单独修改其中一项。返回值在 JSON 的 `value` 字段中编码为 `{"first":11,"second":15}`。向量返回值编码为 JSON 数组。处理完整 I64 范围时请使用保留整数精度的 JSON 解析器。

命令行 `call` 接受 I64、小写布尔值或用英文逗号分隔的两个整数。Pair 必须作为一个参数传入，逗号两侧不要留空格。下面的 [分页和退款示例](examples/pair.deep) 先返回含两项结果的对象，再检查这两项是否都非负。

```powershell
.\deep.exe run examples/pair.deep
.\deep.exe call examples/pair.deep valid '11,15'
```

内建函数由 Rust 编译进可执行文件。Deep 源程序没有动态加载、裸指针、通用缓冲区 ABI 或对 SIMD 指令的强制要求。

### Rust 风格表面写法

0.11.0 起，下表写法与原有写法编译成同一棵 AST，两种写法可在同一文件里混用。它们只是表面语法，不改变类型系统、契约或工作区导出规则。

| Rust 风格 | 等价的原写法 | 说明 |
|---|---|---|
| `mod m;` | `module m;` | 文件顶部的模块声明 |
| `pub fn ...` / `pub struct ...` / `pub record ...` / `pub enum ...` / `pub type ...` | 去掉 `pub` | `pub` 只是可读标记；导出仍由工作区清单的 `output` 决定 |
| `struct P { a: i64, b: String }` | `record P { a: I64, b: Text }` | 其余字段与泛型规则见 [DATA.md](DATA.md) |
| `i64` / `bool` / `String` / `str` / `text` | `I64` / `Bool` / `Text` | 仅类型位置；这些名字不能再引用同名的自定义类型 |
| `let mut x = ...;` | `var x = ...;` | `let` 仍不可变；`mut` 只修饰 `let` |
| `P { b: true, a: 7 }` | `P(7, true)` | 字段顺序任意，按声明顺序重排；缺字段、重复字段、未知字段报 `E_TYPE` |
| `/* ... */`（可嵌套） | 无 | `//` 行注释不变；未闭合报 `E1002` |
| 函数体的尾表达式 `{ let y = x; y + 1 }` | `{ let y = x; return y + 1; }` | 只对函数体**最外层**生效；嵌套 `if`/`while`/`for`/`match` 块仍要求显式 `return`；尾表达式后带 `;` 报 `E1002` |

没有改变的部分：没有指针或引用，因此不需要所有权与借用检查；没有闭包、trait、泛型函数或 async；递归与 `?` 原本就支持（递归受调用层数与燃料限制）；`Option`/`Result` 仍按命名实例构造（`Maybe.some(v)`），没有 `Some(v)` 简写；`match`、方法调用、`?` 与 `for` 原本就有。语义、验收与版本规则仍是 Deep 的。

## 2　宿主与项目

`deep --help` 列出命令。文件模式的入口是本模块的 `main()`，`call` 可以指定其他函数。项目模式以 `app.main()` 为入口，且至少有一个 `checks.test_*() -> Bool`，所有测试必须返回 true。入口允许返回 false。验收测试和显式声明的布尔性质必须为 true。详见[反例、枚举与发布记录](VERIFICATION.md)。

单文件命令 `run FILE.deep`、`check FILE.deep` 和 `call FILE.deep FUNC [ARGS...]` 在参数格式正确但文件缺失时统一返回 `E_IO`。`check` 只编译。下表中的 DIR 为项目目录，BASE 为当前版本标签，NEW 为拟发布的唯一新标签。

| 命令 | 行为 |
|---|---|
| `init DIR LABEL [--owner PUB]` | 将 DIR 顶层模块作为首版。冻结基线上的函数接口、契约和 checks 模块。可在初始化时绑定 Owner 公钥 |
| `run DIR [VERSION]` | 按该版本当时的基线重新运行快照和所有验收用例。省略版本取当前 HEAD |
| `policy DIR [VERSION]` | 查看指定版本适用的基线、项目 ID 和 Owner 公钥指纹。未绑定公钥时 `owner_sha256` 为 null |
| `show DIR MODULE [VERSION]` | 读取已发布源码、版本与 SHA-256 |
| `body DIR MODULE.FUNCTION [VERSION]` | 提取已发布函数的完整函数体，含外层花括号 |
| `try DIR BASE FILE...` | 试验候选组合，保留现有 HEAD |
| `commit DIR BASE NEW FILE...` | 验收成功后写入新版本，一个模块一个完整源文件 |
| `try-patch DIR BASE MODULE.FUNCTION BODY_FILE` | 试验单个函数体，不发布 |
| `patch DIR BASE NEW MODULE.FUNCTION BODY_FILE` | 替换指定函数体。通过整项目验收后发布 NEW |
| `rollback DIR BASE NEW OLD [MODULE 或 MODULE.FUNCTION]` | 恢复 OLD 的全部实现、指定模块或指定函数体。同模块的其他修改在按函数回退时保留。保留当前 checks 和基线约束，重新验收后发布 NEW |
| `impact DIR MODULE.FUNCTION [VERSION]` | 计算静态直接调用方、反向可达集、冻结测试和受影响的枚举目标 |
| `probe DIR MODULE.FUNCTION MIN MAX [MIN2 MAX2]` | 在当前快照上双后端检查一至二维 I64 闭区间，不产生新版本 |
| `evidence DIR [VERSION]` | 读取发布时留档的测试、枚举和检查点状态，不执行代码 |
| `audit DIR [VERSION]` | 按原基线重跑验收并与发布记录逐项比对，遵守当前吊销状态 |
| `log DIR` | 按从新到旧的顺序列出历史版本、操作和对象 ID |
| `export DIR VERSION NEW_DIR` | 将指定版本源码写入新目录，不复制历史 |
| `propose DIR BASE NEW SOURCE_DIR PROPOSAL` | 验收完整的候选基线，生成待签名提案文件，不发布 |
| `rebaseline DIR BASE NEW SOURCE_DIR SIGNATURE` | 验证 Owner 签名并重新验收，成功后发布新基线 |
| `revoke DIR VERSION MODULE` | 根据历史版本定位当前未使用的模块源码哈希，禁止在本项目中执行或发布该内容 |
| `propose-lift DIR BASE NEW OLD MODULE PROPOSAL` | 为 OLD 中指定模块的本次吊销生成解除提案，不发布 |
| `unrevoke DIR BASE NEW OLD MODULE SIGNATURE` | 校验 Owner 签名，解除本次吊销，发布保留当前实现的新版本 |
| `serve DIR` | 常驻编译和执行进程，保持增量缓存 |

标签由 ASCII 字母或数字开头，可再包含点、下划线和连字符，最长 64 字节，不可重复。版本号表达项目历史，与语言版本相互独立。

**同一项目的修改采用乐观并发控制。** 发布前在文件锁内再次比对当前 HEAD，候选过期返回 `E_STALE`。另一个进程正在持锁时可能得到 `E_BUSY`。先刷新版本并重新检查修改，再提交。严格提交时相同 BASE 只能产生一个成功后继。一次 `commit` 可包含多个模块。显式 `merge DIR BASE NEW MODULE.FUNCTION BODY_FILE` 会根据当前版本重新检查目标函数，允许基于同一旧版提交不同函数，并在组合后重新验收。常驻会话和 `Repository::merge` 同样可用。

### 函数级补丁与规格变更

`BODY_FILE` 是一个 UTF-8 文件，只放一段带外层花括号的函数体，例如 `{ return (cents * 15 + 50) / 100; }`。允许开头有 BOM、两端有空白以及括号内有行注释。外部注释、函数声明、额外函数体都不允许。替换后仍要检查完整模块大小、所有函数类型、入口和冻结测试。函数体以外的源码字节保持不变。`checks` 不能通过补丁或回退替换。

基线固定函数的参数名、参数类型、返回类型和契约表达式，完整的 `checks.deep` 按字节冻结。普通模块中只改变空白或注释，不会改变接口及契约的结构。若 Owner 需要修订规格，已绑定公钥的项目可走 [签名提案与重新定基线流程](OWNER.md)。历史版本保留各自的基线。用 `run DIR OLD` 检查旧版本时使用旧基线，吊销状态仍以当前项目为准。用 `rollback` 把旧实现带回当前版本时，必须满足当前基线。

### 常驻会话与 Agent 接口

会话接受 `invoke`、`context`、`prove`、`run`、`show`、`body`、`try`、`try-patch`、`commit`、`patch`、`merge`、`rollback`、`log`、`policy`、`impact`、`probe`、`evidence` 和 `audit`，省略 DIR。`reload` 重新读取历史并清空进程缓存。精简重载返回当前版本和版本总数，完整重载返回全部历史，`quit` 或输入结束关闭会话。每条非空指令对应一行 JSON，关闭时也会收到结束消息。普通命令失败后可检查这一行的 `ok` 并继续。输入行上限 64 KiB，超过时会话报错退出。带空格的路径使用双引号，按启动时的工作目录解析。

`deep --compact serve DIR` 为整个会话选用精简成功回执。在会话中，行首的 `--compact` 或 `--full` 只覆盖当前命令，下一条恢复会话默认格式。切换回执格式不会清空编译缓存。工作区会话 `deep ws serve DIR` 还接受行首的 `--select PKG[,PKG]`，只裁剪当前行的 `outputs`/`values`/`validated`；未知包名报 `E_GRAPH`，不改变发布状态。

```text
--compact run
--full run
policy
quit
```

精简编译回执保留 `backend`，用 `compiled_count`、`reused_count` 取代函数名列表。执行成功时保留 `value` 并给出 `test_count`。项目操作按需给出 `version` 与 `changed`。省略计时、指令消耗和提交回执中的对象 ID 等明细。`show` 仍给出源码，`log` 仍给出历史及对象 ID。错误诊断、测试和发布条件保持一致。见 [百万行工程 Token 实测](RESULTS.md) 和[持久化缓存](CACHE.md)。

建议由可信控制器读取当前版本和相关代码，把变更写入独立候选目录。单函数修改用 `try-patch` 和 `patch`，完整模块修改用 `try` 和 `commit`。控制器要限制它接受的路径和命令。正式提交会重新读取文件，重新验收。如果控制器要求与预览完全一致，需要固定预览文件的内容。

### Rust 嵌入接口

宿主可用 [`deep::Repository`](src/api.rs) 直接读取项目、生成提案、试运行、发布和回退。打开项目时传入匹配版本的可信 `deep.exe`，用于启动隔离的求值进程。宿主保存了项目 ID 时，使用 `open_pinned` 核对项目身份。每个写入者使用单独的会话，严格提交时，其他写入者发布后先调用 `reload` 重新读取版本。`compact(true)` 设置本会话的精简模式。返回 `Reply` 的方法将成功 JSON 放入 `Ok`，将失败 JSON 放入 `Err`。

### 诊断表

示例诊断可能包含以下字段。

```json
{"ok":false,"code":"E_TEST","context":"checks.test_refund","line":8,"column":4,"message":"acceptance check returned false"}
```

源码位置从 1 开始，列以字节计。没有可用位置时返回 0 或省略位置。宿主错误通常只含 `code` 与 `message`。单条 CLI 指令失败的进程退出码为 1。

0.12.0 起，部分错误还会带可选 `hint` 字段（例如不可变赋值提示 `let mut`，记录构造列出可用字段，`?` 提示返回类型需为 Option/Result，未知字段/方法列出当前类型的成员）。`hint` 与证明报告的 `suggestion` 只是下一步建议，不是新的语义承诺；脚本仍应以 `ok`、`code`、`proved`/`static_proof.status` 为准。

| 诊断 | Agent 应检查 |
|---|---|
| `E1001` | 源码含不支持的字符，检查给定位置 |
| `E1002` | 语法不完整、保留字用作名称或词法单元不符合预期 |
| `E1003` | 整数字面量过长或超出 I64 范围 |
| `E1004` | 源码长度、词法单元数、标识符长度、表达式或块深度超过限制 |
| `E_USAGE` | 检查命令、选项、引号和参数个数 |
| `E_ARGUMENT` | 检查 `call` 参数的整数范围、布尔拼写或整数对格式 |
| `E_KEY` | 映射中不存在该键，先使用 contains 或安全查找 |
| `E_UNWRAP` | 访问 Option 或 Result 的非活动分支 |
| `E_CANCELLED` | 宿主在提交结果前请求取消任务 |
| `E_PACKAGE` | 包名、精确版本、依赖图或模块布局不符合要求 |
| `E_LOCKFILE` | 锁文件缺失或与依赖和源码不一致 |
| `E_IO` | 检查输入路径、访问权限、文件编码和写入目标 |
| `E_PROJECT` | 检查项目目录是否有效、是否已经初始化 |
| `E_EXISTS` | 目标项目已有发布历史，避免重复初始化 |
| `E_MODULE` | 检查文件名、模块名、扩展名及模块是否存在或重复 |
| `E_ENTRY` | 文件或项目缺少适用的无参数入口函数 |
| `E_DUPLICATE` | 函数名重复，或参数和局部变量使用了冲突名称 |
| `E_UNKNOWN_NAME` | 变量或参数未定义，检查可见范围和拼写 |
| `E_TYPE` | 参数、操作数、赋值、条件或返回值类型不匹配 |
| `E_ARITY` | 函数调用的实参数量与声明不符 |
| `E_IMMUTABLE` | 试图给只读参数或 `let` 绑定重新赋值 |
| `E_MISSING_RETURN` | 存在没有返回值的执行路径 |
| `E_BREAK` | `break;` 只能出现在 `while` 内部 |
| `E_UNAUTHORIZED_CALL` | 调用了缺失的函数或未开放的宿主接口 |
| `E_REQUIRES` | 输入违反前置条件 |
| `E_ENSURES` | 结果违反后置条件 |
| `E_ASSERT` | 函数内的断言失败 |
| `E_DOMAIN` | 检查有界输入的类型、上下界、数量和前置条件，至少需要一组有效输入 |
| `E_PROPERTY` | 指定的布尔性质返回 false，请按反例和位置复查实现 |
| `E_TEST` | 检查验收函数数量、签名和返回值 |
| `E_OVERFLOW` | 整数运算超出 I64 范围 |
| `E_DIV_ZERO` | 除数或取余运算的右操作数为零 |
| `E_SCHEMA` | 数据声明重复、未知类型、递归类型或超出声明上限 |
| `E_MATCH` | 枚举分支不完整、重复或混用不同枚举 |
| `E_FIELD` | 未声明的字段或数据操作 |
| `E_SCOPE` | 签名者缺少包授权或授权操作无效 |
| `E_TEXT` | 字符串未闭合、转义或控制字符无效 |
| `E_UNPROVEN` | 指定的静态证明未通过，或缺少冻结的后置条件 |
| `E_PROOF` | `prove` 的顶层结论不是 `proved`；读取 `proved`/`verdict`/`static_proof`/`suggestion`，或显式使用 `--advisory` 只取报告 |
| `E_BOUNDS` | 向量、列表或文本索引越界，或者超出列表容量 |
| `E_NONFINITE` | 向量加法产生非有限值 |
| `E_NUMERIC` | 读取的向量分量不能表示为 I64 整数 |
| `E_FUEL` | 指令预算耗尽，检查循环终止条件与计算量 |
| `E_CALL_DEPTH` | 调用层数超过限制，检查递归深度 |
| `E_LIMIT` | 检查文件类型、输入大小、会话行长、参数、局部槽位或版本数等限制 |
| `E_VERSION` | 找不到指定的历史版本 |
| `E_LABEL` | 新版本标签格式无效或已被占用 |
| `E_GRAPH` | 依赖图、命名字段或跨包输出类型无效 |
| `E_CONFLICT` | 同一目标函数或验收基线发生变化，请重新检查 |
| `E_STALE` | 项目已有新版本或 BASE 过期，刷新后重新检查修改 |
| `E_BUSY` | 暂时无法取得发布锁，稍后刷新并重试 |
| `E_PATCH` | 目标函数不存在、重名或补丁未恰好包含一个带花括号的函数体 |
| `E_FROZEN` | 检查是否试图更改冻结的接口、契约、验收模块或占用保留模块 |
| `E_POLICY` | 检查双后端要求、基线契约、验收模块和吊销目录 |
| `E_OWNER` | 检查项目 ID 是否匹配、是否已绑定有效公钥以及系统能否完成 Owner 相关操作 |
| `E_SIGNATURE` | 签名格式或验证失败，重新核对提案、项目、父版本和候选文件 |
| `E_ACTIVE` | 目标源码正在使用，先替换当前实现再吊销 |
| `E_REVOKED` | 该精确源码哈希已被吊销 |
| `E_NOT_REVOKED` | 指定模块当前没有生效的吊销记录 |
| `E_INTEGRITY` | 版本链、对象哈希或仓库记录异常，停止发布并核查仓库 |
| `E_SANDBOX` | 求值进程隔离或启动握手失败，检查运行环境 |
| `E_WORKER` | 求值进程无法正常答复，重载会话后重新验收 |
| `E_TIMEOUT` | 求值请求超时，检查输入和资源使用情况后重载会话 |
| `E_BYTECODE` | 内部字节码或操作数栈异常，保存最小复现程序 |
| `E_JIT` | 机器码布局检查、生成或调用失败，记录环境和输入 |
| `E_BACKEND_MISMATCH` | 双后端结果、诊断或剩余预算不一致，停止发布并保留样本 |

## 3　增量编译与提交

前端完成解析、名称解析与静态类型检查后生成栈字节码。解释器直接执行字节码。x86-64 即时编译器对同一份字节码检查控制流、栈高与槽位，再生成当前进程内的机器码。整数运算、比较、跳转、短路逻辑、契约检查和指令计数在生成代码中执行。跨函数调度和整数对、四路向量内建函数通过 Rust 运行时完成。没有任意原生模块、磁盘字节码或机器码加载入口，不生成独立程序 EXE。

命令前可写 `--backend verify`、`--backend native` 或 `--backend vm`。默认 verify 分别执行同一入口和各验收函数，逐次比较结果、错误和剩余预算。每个后端使用相等的初始预算。`E_BACKEND_MISMATCH` 表示出现分歧。共享前端和内建可能使两个后端同时产生错误，因此仍需独立业务用例。单后端会话不允许发布，返回 `E_POLICY`。

1. 常驻进程按模块名与源码内容复用语法树。内容改变的模块重新解析。
2. 逐函数比较忽略位置的语法树和所有直接被调函数的签名。相同则复用字节码与对应机器码，更新位置映射。调用使用限定名动态解析，没有跨函数内联。
3. 每个函数最多保留最近三个变体。根据语法节点、签名和机器码页面估算占用，按 48 MiB 软目标优先淘汰历史变体。普通命令间不保留缓存。仅改变注释或空白通常只触发解析，冻结的 checks 模块按原始字节锁定。
4. 所有项目发布重新执行入口和全部验收用例。缓存仅提供计算产物，不赋予发布资格。`compiled`、`reused`、`parsed` 分别给出重新编译的函数、复用的函数、重新解析的模块。首次固定契约有独立的解析步骤，未计入后续 `build_us`。
5. 每个版本清单都引用上个清单及模块源码的 SHA-256。对象按内容去重，未变模块共享存储。写入临时文件、同步文件，再用同目录重命名更新 HEAD。发布中断可能遗留无引用对象。没有进行真实断电测试，也不保证网络文件系统的事务语义。

## 4　安全边界与限制

- Deep 源码没有文件、网络、环境变量、进程、任意 FFI 和动态执行指令。解释器运行在清空环境变量的独立子进程中，宿主通过管道收发数据。
- 单文件最多 256 KiB，项目总计最多 512 KiB、64 个模块、1024 个函数。每模块至多 65536 个词法单元，标识符最长 128 字节。表达式深度 32，块深度 24。
- 每次执行共享 100 万条字节码预算，包括入口及验收用例。最多 128 帧，每个函数含结果槽至多 4096 个局部槽位。宿主对一次 Worker 请求设置 5 秒超时。普通项目历史最多 10,000 个版本，工作区最多 150,000 个版本。见[历史索引与检查点](INDEX.md)。
- 运行控制器把 Worker 加入私有 Windows Job Object，最多一个活动进程、进程内存上限 256 MiB，关闭最后一个 Job 句柄会终止该进程。嵌套 Job 时不附加 UI 限制。Worker 在接收程序前降低完整性并为求值线程设置受限令牌，回查系统状态。失败返回 `E_SANDBOX`，不降级。执行 `deep sandbox` 可以查看本机报告。参见微软的 [Job Object](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects)、[完整性控制](https://learn.microsoft.com/en-us/windows/win32/secauthz/mandatory-integrity-control)和[受限令牌](https://learn.microsoft.com/en-us/windows/win32/secauthz/restricted-tokens)说明。
- Worker、前端、JIT、仓库、控制器和运行账户均在信任范围内。线程限制只覆盖当前求值线程。未实现系统级网络过滤、系统调用白名单、独立审计进程或全程序形式化证明。标量子集支持[静态契约证明](PROOF.md)。不能据此断言所有文件或 IPC 路径都被封锁。请勿用于多租户或恶意代码执行。
- 仓库内的哈希校验能检测对象与引用不符，无法阻止拥有目录写权限的人重写整个历史。撤销针对这个仓库内的精确源码字节。更改源码会产生不同哈希，读取和导出历史仍允许。它不提供语义级封禁或全机撤销。
- Owner 签名用于批准重新定基线和解除吊销。普通实现提交不需要 Owner 签名。后续添加的辅助函数只有纳入新基线才会冻结接口与契约。检查器无法证明业务规格充分。版本回退只影响本地代码快照，不能撤销任何外部系统中的操作。
