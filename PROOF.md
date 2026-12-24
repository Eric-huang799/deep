# Deep 0.10.0 的契约证明与发布门禁

Deep 可在发布前证明一部分 `I64` 和 `Bool` 函数的断言、后置条件和算术安全。验证范围是该函数所有满足前置条件的输入。Owner 可以在冻结的 `checks.deep` 中把某个函数列为发布条件。只要有一条相关路径无法得到证明，发布就会被拒绝。

本版增加四变量线性关系、按输入区间细分的整数约束求解、计数循环归纳和跨模块多层调用分析。结论针对支持的源语言片段。规格是否正确、运行预算是否充足、整个应用的行为和机器码是否保持源语言语义，仍需另行检查。

## 先试一个能拦下底层错误的例子

[计费项目](examples/proof070)里，`app.total` 调用 `pricing.quote`，后者调用 `tariffs.units` 按次计费，再调用当前模块的 `service` 加上固定费用。冻结的测试只执行了 1 次的账单，另有一条 `// deep:prove app.total` 要求对 0 至 4,096 次的所有输入证明 `result == 3 * n + 7`。

在发行目录打开 PowerShell，使用新的 `fee-run` 目录。

```powershell
Copy-Item -Recurse examples/proof070 fee-run
.\deep.exe init fee-run v0
.\deep.exe prove fee-run app.total
.\deep.exe prove fee-run settlement.net
.\deep.exe prove fee-run bounds.distance
.\deep.exe prove fee-run bounds.square
.\deep.exe patch fee-run v0 blocked tariffs.units examples/proof070/bad.body
.\deep.exe log fee-run
.\deep.exe patch fee-run v0 v1 tariffs.units examples/proof070/direct.body
.\deep.exe prove fee-run app.total v1
.\deep.exe rollback fee-run v1 v2 v0 tariffs.units
.\deep.exe audit fee-run v2
```

[错误补丁](examples/proof070/bad.body)在输入 37 时返回 0。即使上层函数和接口完全没有改动，求证仍会进入新实现，检查被调方自己的后置条件。上面的 `blocked` 命令预期返回非零退出码和 `E_UNPROVEN`，当前版本仍为 v0。回执包含以下字段。

```json
{"counterexample":{"function":"app.total","args":[37],"result":null}}
```

这里的 37 是外层入口可复现错误的参数。内层契约已失败，外层尚未返回，因此 `result` 为 `null`。[直接相乘的改写](examples/proof070/direct.body)满足要求，可以发布为 v1。查看 v1 的证明时没有循环记录，恢复 v0 实现后可重新得到原来的证明。参见[真实发布测试](tests/proof070.rs)。

## 四种推导如何协作

### 四变量金额守恒

[结算入口](examples/proof070/settlement.deep)允许历史退款导致负余额。金额和退款各为 0 至 1 万亿，税额为 0 至 10 亿，运费为 0 至 100 万。即使单笔订单不足以覆盖退款，也必须守恒。

```rust
ensures result + refund == amount + tax + delivery;
```

[计算模块](examples/proof070/pricing.deep)先把金额与税费相加，再扣除退款、加上运费。检查器以调用者的实参代入每个被调函数，区分不同调用帧里的同名变量。每个线性表达式最多保留四个独立输入的系数。两次使用同一个输入会合并系数，计算差值时相同的项会抵消。这个例子无需逐金额枚举。

[数值域](src/proof/domain.rs)同时记录整数闭区间和可选的仿射关系。可表示的形式为 `a·x + lo ≤ d·value ≤ a·x + hi`，其中 `d > 0`。除以常数时，对向零截断的余数保留上下界，因此[分页](examples/proof/billing.deep)中 `(rows + 9) / 10` 的上下界也能证明。辅助系数按检查溢出的 i128 计算。超过容量或系数溢出时放弃该关系，保留区间，不会丢掉单独一个变量的贡献。源程序每一步仍须符合 I64 语义。无前置约束的 `a + b - b` 可能在第一步就溢出，不能借助代数抵消放行。

### 跨模块调用

[路径检查器](src/proof/paths.rs)按短路和分支顺序处理实参，先证明它们满足被调用者的前置条件，再沿实际函数体检查赋值、断言、可达返回和后置条件。不将另一个函数的契约当作未经检查的事实。多个返回路径在调用点保守合并。函数名按当前被调模块解析。最多沿六条调用边深入，循环依赖、递归和不受支持的内建调用遇到时会得到 `unknown`。

这些结论只覆盖当前调用点的实参范围。若要对某个被调函数的整个声明输入域提出独立要求，请在冻结清单中也列出该函数。工作区中对包内实现的证明不会自动跨越独立的包边界。

### 计数循环的自动归纳

[按次计费](examples/proof070/tariffs.deep)的核心如下。

```rust
var i = 0;
var fee = 0;
while i < n {
    assert fee == i * 3;
    fee = fee + 3;
    i = i + 1;
}
return fee;
```

检查器引入只用于推导的迭代次数 `t`。入口有 `i = 0` 和 `fee = 0`。假设第 `t` 次迭代前 `i = t` 且 `fee = 3t`，检查一次符号执行后两个变量分别成为 `t+1` 和 `3(t+1)`，同时核对循环内的断言与算术安全。断言也必须被证明。界限 `n` 不变，剩余次数 `n−t` 每轮减一，退出时可代入 `t = n`。零次执行也在覆盖范围内。

[归纳规则](src/proof/induction.rs)处理 `while i < bound` 每次加一和 `while i > bound` 每次减一。计数器和被修改的外层局部量在当前分析路径上必须有精确初值。界限使用未被写入的变量或整数字面量。允许直线循环体中的局部声明、断言和每个外层变量一次常量步进。归纳关系为 `初值 + 步长 × t`。含 `break`、循环体分支、重复赋值、可变界限、嵌套循环、步长二等写法超出当前规则。即使实际终止，也可能得到 `unknown`。数学上的终止性不保证在某次运行的剩余指令预算内完成。

### 整数约束细分和反例

对精度不足的部分整数性质，[求解器](src/proof/solver.rs)在已有输入范围内按最宽维度二分，两个子区间既无空隙又无重叠。对无法直接表示的关联前置条件，先取得覆盖所有可能合法输入的外包区间，再在每个子区间重新检查原始前置条件。只有合法输入集非空、全部子区域都完成证明或确认无合法输入时，才可能放行。

- [平方函数](examples/proof070/bounds.deep)输入 −100 万至 100 万。整个区间跨越零，直接把两个乘数按独立变量处理会丢失信息。将区间分成两个同号区域即可覆盖 2,000,001 个输入。
- [距离函数](examples/proof070/bounds.deep)要求 `0 ≤ x,y ≤ 10` 且 `x ≤ y`。121 个候选点中有 66 个合法输入。报告给出精确的合法输入区域，运行复核覆盖全部 66 个点。验收脚本另查了其余 55 个应拒绝的点。
- 求解时按失败路径的候选输入、区间端点和接近零的点尝试 VM 执行。只有实际执行触发契约或算术错误时才回报具体反例。没有找到反例不表示证明通过。超出求解范围、过程不完备或预算耗尽都会保留 `unknown`。

这套内置整数求解器适合范围、分段和部分非线性约束。它不具备通用 SMT 求解器的推理能力。大范围关联前置条件、任意量词或高维非线性关系仍可能无法证明。

## 如何读取回执

单文件命令为 `prove FILE.deep FUNCTION`，项目命令为 `prove DIR MODULE.FUNCTION [VERSION]`。从 0.12.0 起，**顶层 `proved` 与 `verdict` 是判断依据**：

- `proved:true` → `ok:true`、退出码 0；`static_proof.status` 为 `proved`。
- `proved:false` → 默认 `ok:false`、退出码 1，并带 `code:"E_PROOF"`、`message` 与完整的 `static_proof`；`verdict` 是 `refuted`（有反例）、`unknown`（未推出）或 `no_contract`（没有后置条件/断言可证）。
- `deep --advisory prove ...` 只保留查询习惯：退出码 0，回执中的 `proved`/`verdict` 不变。自动化程序不应依赖 `ok:true` 来判断“已证明”。

| 字段 | 含义 |
|---|---|
| `proved`/`verdict` | 顶层布尔结论：`proved` 仅当 `status == "proved"`；`verdict` 取值 `proved`、`refuted`、`unknown`、`no_contract` |
| `status:"proved"` | 在支持的语义范围内，对所有允许输入推出所检查的断言和后置条件，并排除了分析路径上的算术错误 |
| `unknown` | 尚未证明。可能已有明确反例，也可能是推理规则或预算的限制 |
| `no_contract` | 缺少后置条件和断言。只有前置条件无法获得证明 |
| `method` | `interval-v2` 为区间和线性推理，`induction-v1` 含计数归纳，`partition-v1` 表示启用了约束细分 |
| `reason`、`line`、`column` | 成功时标出目标函数，未完成时标出阻塞的操作、调用点或检查点 |
| `suggestion` | 未证成时的下一步建议（补/强前置条件、放宽后置条件、补循环不变量、简化预算等）；已证成时省略。它只是建议，不改变 `status`/`verdict` |
| `obligations` | 入口前提记为 `assumed`，断言、后置条件和算术操作是证明目标。`unreachable` 表示抽象分析未访问该检查点 |
| `input_regions` | 通过复核后的精确输入域。行内为按参数顺序排列的闭区间笛卡尔积，多行取并集。布尔值用 0 和 1 表示 |
| `leaf_functions`、`call_depth`、`callee_checks` | 沿用已有字段名，包含成功分析到的被调函数，不限于直接调用。另记录最大深度、被调用者契约和断言的抽象访问次数 |
| `loop_invariants` | 记录计数器、迭代范围、初值、步长及归纳和退出检查。零次迭代时 `step` 为 `null`。局部归纳成功仍需查看外层状态 |
| `solver`、`partitions` | 求解结果和叶区域记录。`proved` 区域只对其中满足原始前提的输入作出结论。`excluded` 区域没有合法输入。失败时记录可能不完整 |
| `counterexample` | VM 已复现的入口参数。完整证明查询另列出实际失败的函数和错误码 |
| `vm_replay`、`vm_samples` | 显式证明和强制门禁的独立重放数量、模式、摘要与逐条样本 |
| `static_gates`、`static_proofs` | 版本记录中的冻结清单和单函数摘要，可用 `evidence` 查询 |
| `static_proved`、`static_unknown`、`static_no_contract`、`static_required` | 按函数计数。强制验证项与其它计数有重叠 |

每个 `checks.deep` 最多指定 16 条不同的 `// deep:prove module.function`，每条独占一行。目标必须有冻结的 `ensures`，防止通过删除函数体内的断言绕过验收。缺失目标、没有冻结后置条件和未获证明均返回 `E_UNPROVEN`。

发布时非强制函数采用成本更低的静态摘要，不做输入细分或额外 VM 重放。遇到无约束整数直传给有范围要求的参数时，可以快速返回未知。只有无调用依赖的未强制函数才复用已有实现的摘要。显式 `prove` 和强制门禁都重新分析当前实现，所以可能证明一个仅在快速摘要中显示为未知的性质。动态测试和双后端验收仍要通过，项目级 `proof` 保持 `not_proven`。

## 预算与复验

| 检查 | 上限 |
|---|---|
| 单次路径分析 | 128 个契约与断言检查点，96 个分析绑定，64 个路径预算，4,096 步 |
| 调用与循环 | 调用深度 6 条边，最多 32 条循环归纳记录 |
| 约束细分 | 最多 8 个参数、511 个节点、131,072 步累计分析预算，细分产生的新输入域最多 128 个区域 |
| 反例尝试 | 最多 96 个不同输入，共 65,536 条 VM 指令 |
| 成功后的 VM 重放 | 最多 128 个合法输入和 32 个域外邻值。普通预算 16,384 条指令，含计数循环时为 1,000,000 条 |

[VM 重放](src/proof/replay.rs)在输入域不超过 128 个元组时使用 `all_reported_inputs`，更大范围用 `sample` 覆盖边界和邻近值。重放结果不一致或预算耗尽时降为 `unknown`。重放成功不能提升原本未获证明的结论。重放也不会增加业务测试的动态覆盖计数。

每个 `vm_samples` 元素以无额外空格的 JSON 加一个 LF 编码，然后按顺序拼接并计算 SHA-256。`solver.sha256` 对 `partitions` 中的紧凑 JSON 按 LF 连接后计算摘要，末尾没有 LF。摘要用于核对记录完整性。独立核对还应检查具体性质、分区覆盖和结果。

```powershell
python -B examples/proof_replay.py --out replay.json
python -B examples/proof070_replay.py --out replay070.json
cargo test --locked --offline --release --test proof --test proof070
cargo test --locked --offline --release --lib proof:: -- --nocapture --test-threads=1
```

[基础复验](examples/proof_replay.py)独立核对分页、留存金额、分档和计数共 29 条输入，并确认步长二的循环仍未证明。[跨模块复验](examples/proof070_replay.py)执行 165 条命令，另由 Python 核对 4,097 个归纳状态、平方区域覆盖、全部 121 个距离输入、四变量金额边界、37 的实际错误、拒绝后的 HEAD 与三版审计。两个脚本只依赖 Python 标准库，需要新输出文件。

## 有限域回归的实测结果

[原有算术网格](src/proof/tests.rs)的 1,134 项中，单独使用快速区间分析能证明 302 项，另有 140 项在限定范围内正确但未获证明。开启求解后这 140 项也全部获得证明。其余 692 项各有可执行的反例。下表将该组和[新增回归](src/proof/properties.rs)按完整检查口径统计，`proof_grid` 是同一批算术样本的快速分析对照，避免重复计入。

| 生成集 | 项数 | VM 穷举输入 | 正确并证明 | 错误且重放反例 |
|---|---:|---:|---:|---:|
| 有符号算术与性质 | 1,134 | 19,278 | 442 | 692 |
| 嵌套调用、同名绑定、实参别名与分支 | 768 | 26,112 | 196 | 572 |
| 增减计数、断言、错误步进与溢出 | 250 | 4,250 | 80 | 170 |
| I64 两端与危险除数 | 35 | 630 | 14 | 21 |
| 四变量系数、参数顺序与偏移变异 | 96 | 7,776 | 48 | 48 |
| 合计 | 2,283 | 58,046 | 780 | 1,503 |

这五组有限生成集未观察到错误性质被证明。测试另覆盖矛盾前提、不可达断言、求解预算、辅助系数溢出、第五项关系丢失、损坏的重放依据及下游门禁。这里的独立对照使用 VM 和 Python 例子。检查器自身、编译器和机器指令还没有经过机器验证，有限测试不能保证其它程序没有推导错误。
