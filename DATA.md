# 用 Deep 处理真实输入

[结算示例](examples/checkout/app.deep)由四个模块组成。入口读取客户名、会员类型和明细，[数据模块](examples/checkout/model.deep)校验并构造购物车，[计价模块](examples/checkout/pricing.deep)遍历明细，按等级选择折扣，[检查模块](examples/checkout/checks.deep)冻结三个测试并要求证明折扣合法。金额单位为分。

## 输入和结果

```text
王可|VIP|1250*2,300*1
```

表示两件 1,250 分的商品和一件 300 分的商品。`count` 表示明细行数。会员按总额的十分之一取整优惠，普通用户无折扣。

```json
{"customer":"王可","tier":"Member","count":2,"gross":2800,"discount":280,"payable":2520}
```

初版和更新后的报价分别为 2,520 分和 2,100 分。旧版不会被覆盖。详情见[运行引导](README.md)。

## 0.7.0 例子　把库存记录汇总成有序映射

[库存导入](examples/data070.deep)使用两个类型参数描述同一结构。一个实例把仓库名与库存映射放在一起，另一个实例保存错误原因和出错的位置。

```text
record Entry<K, V> { key: K, value: V }
type Inventory = Map<Text, I64, 64>;
type Snapshot = Entry<Text, Inventory>;
type Problem = Entry<Text, I64>;
type Import = Result<Snapshot, Problem>;
type Quantity = Option<I64>;
type Rows = List<Text, 65>;
```

在发行目录用 PowerShell 7 运行以下两行。

```powershell
.\deep.exe --compact run examples/data070.deep
.\deep.exe --compact call examples/data070.deep ingest 'text:上海|widget:1|bolt:TEN'
```

第一行使用输入 `上海|widget:3|bolt:10|Widget:7`，按大写 SKU 累加数量。第二行的第 2 条明细不能解析为数字。两次调用都成功，查看回执中的 `value` 可区分业务结果。

```json
{"ok":{"key":"上海","value":[{"key":"BOLT","value":10},{"key":"WIDGET","value":10}]}}
{"err":{"key":"invalid quantity","value":2}}
```

外层回执的 `ok` 表示 Deep 是否顺利执行。业务层的 `err` 是函数主动返回的数据。单次导入超过 64 条明细时，`Rows.split` 会触发容量错误 `E_BOUNDS`，此时外层回执的 `ok` 为 `false`。

### 泛型与冻结规则

- `record Entry<K, V>` 声明记录模板，允许 1 至 4 个不同的类型参数，每个参数都要在字段中使用。`type Snapshot = Entry<Text, Inventory>;` 在编译时创建具体的具名类型。可跨模块或前向引用，避免同包内类型、模块与函数重名。
- `List<T, N>`、`Map<K, V, N>`、`Option<T>`、`Result<T, E>` 是内置的泛型类型。使用 `type` 显式命名实例，再把实例名用在函数签名、字段或另一个实例的类型参数处。嵌套时先声明中间类型，如上面的 `Inventory` 与 `Snapshot`。本版不支持泛型函数、隐式类型实参推导和递归类型。
- 两个不同名称的实例即使使用相同参数也不能互换。模板本身不能用作值。`type Rows = List<Text, 65>;` 与 `list Rows(Text, 65);` 归一为同一个声明。模板、类型参数、实例、字段的名称与顺序以及容量在初始验收时冻结。只改参数名也会触发 `E_FROZEN`。换一版实现可用 `patch`，更改数据定义需新的基线。
- 模板和实例合计每包最多 128 个声明，展开后的类型深度最多 8 层。列表和映射容量均为 1 至 256。映射按每对键值两个数据槽计费，标签所带的一个有效载荷占一个槽，另计容器本身。单次请求和 JSON 展开上限继续适用。

### 有序映射

`map` 在下表中表示 `Inventory` 的值。所有写入操作都返回新值，原值可以继续读取。

| 表达式 | 结果 |
|---|---|
| `Inventory.empty()`、`map.len` | 创建空映射、读取键数 |
| `Inventory.put(map, key, n)` | 插入或替换。已满时可以修改已有键，新增键触发 `E_BOUNDS` |
| `Inventory.remove(map, key)` | 移除键，键不存在时保留原值 |
| `Inventory.contains(map, key)` | 判断键是否存在 |
| `map[key]`、`Inventory.get(map, key)` | 读取值，缺键触发 `E_KEY` |
| `Inventory.get_or(map, key, 0)` | 缺键时使用已求值的默认参数 |
| `Quantity.lookup(map, key)` | 返回 `Quantity.some(n)` 或 `Quantity.none()`。载荷类型必须与映射值类型一致 |
| `Inventory.key_at(map, i)`、`Inventory.value_at(map, i)` | 取第 i 项的键或值，从零开始。越界触发 `E_BOUNDS` |
| `for key in map { ... }` | 按顺序遍历进入循环时捕获的所有键。即便键类型是整数，循环变量也表示键本身 |

键可为 `I64`、`Bool`、`Pair` 或 `Text`，分别按有符号整数、假到真、二元组字典序、UTF-8 字节序排列。没有自动大小写折叠或 Unicode 归一化。映射按内容相等，插入顺序不影响相等比较、遍历顺序或序列化。JSON 使用 `key`、`value` 对象组成的数组，保留键的原始类型。查找采用二分法，更新复制有界序列。

### 用 Option 和 Result 处理失败

```text
type Number = Result<I64, Text>;
type Display = Result<Text, Text>;
type Maybe = Option<I64>;

fn add_fee(s: Text) -> Display {
    let n = Number.parse_i64(s)?;
    if n < 0 || n > 1000000 { return Display.err("amount outside range"); }
    return Display.ok(Text.from_i64(n + 7));
}
fn choose(s: Text) -> I64 {
    match Maybe.parse_i64(s) {
        Maybe.some(n) { return n; }
        Maybe.none { return 0; }
    }
}
```

- `Maybe.some(n)`、`Maybe.none()` 与 `Number.ok(n)`、`Number.err(reason)` 构造带标签的值。用 `x.is_some`、`x.is_none`、`x.is_ok`、`x.is_err` 判断分支。`x.value` 读取成功载荷，`x.error` 读取 Result 的错误载荷。访问不匹配的分支会得到 `E_UNWRAP`。
- `Maybe.unwrap_or(x, 0)` 或 `Number.unwrap_or(x, 0)` 返回成功值或默认值。普通函数参数都会先求值，若后备计算也可能失败，请改用分支或 `match`。
- `match` 要求同一类型的全部变体且不重复。带载荷的分支使用 `Maybe.some(n)`、`Number.ok(n)` 或 `Number.err(reason)`，绑定只在该分支中可见。没有载荷的分支可以写 `Maybe.none` 或 `Maybe.none()`。
- `let n = parse(s)?;` 或 `var n = parse(s)?;` 先把右侧求值一次。成功时绑定载荷，失败时提前返回当前函数的 `none` 或 `err`。传播只允许 Option 到 Option 或 Result 到具有相同错误类型的 Result，成功类型可以不同。提前返回也检查后置条件。`?` 只支持绑定语句末尾，不能截获溢出、越界或断言失败。
- `Option<I64>` 和 `Result<I64, Text>` 的实例提供 `parse_i64`。格式无效或溢出时分别返回 `none` 或 `err("invalid I64")`。需要忽略首尾空白时先调用 `Text.trim`。原有 `Text.parse_i64` 保留 `E_NUMERIC` 诊断。
- JSON 使用单个字段区分标签，例如 `{"some":0}`、`{"none":true}`、`{"ok":42}`、`{"err":"invalid I64"}`。没有隐式空值。

### 文本与集合标准库

| 调用 | 行为 |
|---|---|
| `Text.trim(s)` | 去掉首尾 Unicode 空白 |
| `Text.upper_ascii(s)`、`Text.lower_ascii(s)` | 只转换 ASCII 字母 |
| `Text.ends_with(s, suffix)` | 测试结尾 |
| `Text.replace(s, from, to)` | 从左到右替换所有不重叠匹配。搜索串为空触发 `E_TEXT` |
| `Rows.split(s, sep)`、`Rows.join(xs, sep)` | 仅适用于 Text 列表。分割保留首尾和中间空字段。分隔串为空时不能分割，连接允许空串 |
| `Rows.contains(xs, v)`、`Rows.reverse(xs)` | 测试元素存在、反转顺序 |
| `Rows.remove(xs, i)`、`Rows.concat(xs, ys)` | 删除一项、拼接同类型列表。越界或超过容量触发 `E_BOUNDS` |
| `Maybe.lookup(xs, i)` | 对 I64 列表安全读取，索引超范围返回 `none`。其他元素类型使用对应的 Option 实例 |
| `Numbers.sum(xs)` | 适用于 I64 列表，从左到右累加。空列表得零，任一步溢出触发 `E_OVERFLOW` |

[库存复验脚本](examples/data070_verify.py)使用 Python 标准库生成 1,000 条合法输入、9 条业务错误和 1 条超容量输入。它逐项比较结构化输出和独立汇总结果，检查版本、双后端模式及最终计数。可在发行目录运行 `python -B examples/data070_verify.py`。编译器的[语言回归测试](tests/data070.rs)另行覆盖类型冲突、错误传播、模板冻结、选择性回退及历史审计。

## 语法和边界

类型在模块声明之后、第一个函数之前声明，名称在同包内唯一，支持跨模块引用。相同字段、相同形状的不同声明仍是不同类型。声明顺序、字段、成员及上限在接受初版后冻结。类型名称请勿与模块、函数重名。内置 `Text` 会占用模块名，旧项目若已有同名模块，应在升级副本中先处理该冲突。旧函数名 `Text` 可用。

```text
enum Tier { Regular, Member }
record Item { cents: I64, quantity: I64 }
list Cart(Item, 64);
record Receipt { buyer: Text, tier: Tier, net: I64 }
```

- `record` 有 1 至 16 个具名字段，按声明顺序构造，如 `Item(1250, 2)`，用 `item.cents` 或 `Item.cents(item)` 读取。记录可以跨函数传递，作为参数、返回值或列表元素。划入不同名义类型的记录不能互换。
- `enum` 有 1 至 64 个不带载荷的变体。`Tier.Member` 为其中一个值。`match` 必须列全同一枚举的成员，禁止缺失或重复。编译时降低成条件分支，受语句嵌套预算约束，最外层最多 23 个分支。更大的枚举仍能用相等比较。
- `list Cart(Item, 64);` 为列表命名，指定元素与硬上限。容量范围 1 至 256。列表支持 `Cart.empty()`、`Cart.push(xs, x)`、`Cart.set(xs, i, x)`、`Cart.len(xs)`、`Cart.get(xs, i)`，也可用 `xs.len`、`xs[i]`。索引从零开始。越界或满容量继续追加会得到 `E_BOUNDS`。
- 记录字段和列表元素可使用 `I64`、`Bool`、`Pair`、`Text` 和其他已声明的数据类型。每包最多 128 个声明，不允许递归，数据类型深度最多 8 层。`F32x4` 目前仅限独立计算。
- `for row in items { ... }` 在进入循环时捕获列表值。循环中即使重新赋值给原变量，已有迭代的范围保持不变。支持 `break`。集合更新会返回新值，旧值继续有效。`==` 和 `!=` 比较同类型的完整内容。
- `Text` 使用 UTF-8，最多 4,096 字节。字面量用双引号，支持 `\"`、`\\`、`\n`、`\r`、`\t`。`.len` 和 `Text.len(s)` 计算 Unicode 标量个数，组合字符可能算多个。`Text.slice(s, start, end)` 使用左闭右开区间。`Text.find(s, pattern)` 找不到时返回 -1。还有 `Text.starts_with`、`Text.contains`、`Text.concat`、`Text.parse_i64`、`Text.from_i64`。数字格式错误或超出 I64 返回 `E_NUMERIC`。
- 0.9.0 起，内置数据操作也可以写成方法形式：`s.trim()`、`s.contains("|")`、`xs.push(v)`、`map.get_or(k, 0)`、`opt.unwrap_or(0)`，与 `Text.trim(s)` 等静态形式等价。对裸标识符，`a.f(...)` 先按模块函数查找（模块优先），找不到且 `a` 是局部变量时再按接收者类型解析方法；括号表达式和链式调用（如 `(s).contains("|")`、`rows.push(x).len`）直接按方法解析。接收者类型没有该方法或参数个数不符时分别报 `E_FIELD`、`E_ARITY`。
- 运行时在本次请求内为相等的数据值保留相同标识。每个展开后的数据值最多 16 KiB JSON，每个请求最多 65,536 个唯一数据值、200,000 个数据槽、12 MiB 的唯一值 JSON。指令预算和 Worker 资源限制仍有效。容量上限不等于所有层都能同时填满。
- 普通项目可以直接返回记录、枚举、列表、映射、Option、Result 和文本。工作区包间的主值仍是 `I64`、`Bool` 或 `Pair`；最多 16 个具名字段支持 `I64`、`Bool`、`Pair`、`Text` 和清单中带版本的记录。记录必须在工作区清单中用 `record 名称@版本 字段:类型 ...` 声明，`Option`/`Result` 元素用 `type 名称@版本 = Option<T>` / `Result<T,E>` 声明；字段或元素可以是上述标量、`Text` 或另一个已声明类型（命名嵌套最多 4 层，展开后不超过 64 个值）。端口不支持枚举、列表或映射。版本是类型身份的一部分，两个版本不能互换。记录、`Option`/`Result` 与 `Text` 只在 `output` 字段中跨包，`app.main()` 仍返回标量。详见[跨包接口](PORTS.md)。含 `first`、`second` 字段的本地记录不是 `Pair`，需按字段拆成标量输出或声明为端口记录。

## 调用已发布函数

| 接口 | 语义 |
|---|---|
| `deep call FILE.deep FN [ARGS...]` | 单文件调用，传文本时使用 `text:内容` |
| `deep invoke DIR VERSION MOD.FN [ARGS...]` | 固定到已发布版本，接受 I64、Bool、Pair、Text。记录与列表可在被调函数里构造 |
| `deep stream DIR VERSION MOD.FN` | 每条 UTF-8 输入行作为一个 Text 参数。逐行返回 JSON，文件结束额外返回一行含 `rows` 和 `rejected` 的汇总 |
| `deep context DIR MOD.FN [VERSION]` | 取得声明、契约、正文、类型、直接依赖的签名、反向影响、受影响测试和静态报告 |
| `Repository::invoke` | Rust 程序可直接传版本、函数名及参数字符串，无需拼命令行 |

`stream` 数据行不会作为会话命令执行。单行应在 4,096 字节以内。业务错误逐行返回，其他行仍可处理。读流错误、过长行和版本头过期可能结束流，调用方应检查每条回执及结束计数。对不可信业务数据应固定调用入口。不要把控制器的 `serve` 或仓库文件权限开放给输入方。

`invoke` 与 `stream` 采用已发布源码及当时的规格，遵守当前吊销状态，执行目标函数及可达契约。它们不会再次运行整套 `checks`，也不产生新版本。默认逐输入双后端执行。文件、网络、数据库、时钟与持久化由外部宿主管理。多行输入之间不会保留业务状态。

`context` 会给出直接依赖的声明，最多 64 项、32 KiB 声明文本，`dependencies_omitted` 给出截断数。`ws context` 额外给出影响的包。处理已有函数且已经知道契约时使用 `body` 更省字。修改完需独立提交和验收，静态报告反映查询版本。
