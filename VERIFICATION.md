# 查看反例、影响范围和发布证据

Deep 0.10.0 能在指定整数范围内查找失败输入。每个新版本单独记录当时通过的测试、枚举范围和实际观察到的契约检查点。**即使所有输入都通过，通用证明状态仍为 `not_proven`**。另有[标量函数静态证明](PROOF.md)。它单独写入 `static_proofs`，全程序证明状态保持独立。

## 复现漏测的第 37 条记录

项目示例使用 [billing.deep](examples/verified/billing.deep) 计算分页和退款。普通测试只覆盖空订单及 101 条记录。若错误实现只在 37 条时少算一页，普通测试不会发现它。分页后置条件要求页数既要装下所有记录，也不能多出一整页。

```rust
fn pages(rows: I64) -> I64
    requires rows >= 0 && rows <= 10000;
    ensures result * 10 >= rows && result * 10 < rows + 10;
{
    if rows == 0 { return 0; }
    return (rows + 9) / 10;
}
```

在发行包根目录打开 PowerShell。第一条命令复制示例，目标目录需尚不存在。

```powershell
Copy-Item -Recurse examples/verified shop
.\deep.exe init shop v1
.\deep.exe impact shop billing.pages
.\deep.exe probe shop billing.pages -2 200
.\deep.exe patch shop v1 v2 billing.pages examples/patch/missed-page.body
```

最后一条命令预期退出码为 1。实际回执中的关键信息如下。

```json
{
  "ok": false,
  "code": "E_ENSURES",
  "context": "billing.pages",
  "line": 5,
  "column": 33,
  "message": "postcondition failed",
  "counterexample": {"function":"billing.pages","args":[37],"result":3},
  "probe": {"function":"billing.pages","args":[37]}
}
```

37 条记录需要 4 页，候选实现返回了 3。候选未发布，当前版本仍是 v1。再做一次不同的错误提交，然后换用正确实现。

```powershell
.\deep.exe patch shop v1 v2 billing.refund examples/patch/missed-cent.body
.\deep.exe patch shop v1 v2 billing.pages examples/patch/front.body
.\deep.exe evidence shop v1
.\deep.exe --compact evidence shop v2
.\deep.exe audit shop v2
```

第一条应报告 `E_PROPERTY`。原价为 10 分时，错误候选只退 1 分，独立的取整性质要求退 2 分。第二条正确候选可以继续使用 v2。最后一条重新执行并比较当次发布记录，确认 `evidence_match`。

## 如何指定搜索范围

在 [checks.deep](examples/verified/checks.deep) 的独立行放置以下标记。它们随整个 checks 模块冻结。对已绑定公钥的仓库，修改范围需走 [Owner 审批](OWNER.md)。

```text
// @sweep billing.pages -2 200
// @property checks.rounding 0 200
```

- `@sweep` 在给定闭区间内逐个调用函数，检查契约、断言和运行时错误。函数返回的数值不会自动与业务标准比较。普通 Bool 函数返回 false 可以是合法业务结果。
- `@property` 还要求返回值类型为 Bool，所有有效输入均返回 true。建议把性质函数写在冻结的 checks 中，并与被验实现使用不同算法。名称避开为零参数测试保留的 `checks.test_*`。
- 两个 I64 参数用两对上下界，例如 `// @sweep rates.fee 0 100 1 12`。先按第一维从小到大，再按第二维从小到大。第一次失败立即终止。每项只能指定 1 或 2 个 I64 参数。合计最多 32 项、4,096 个输入组合，包含被前置条件排除的输入。
- 目标函数自己的前置条件返回 false 时，对应输入计入 `excluded`。示例中 -2、-1 被排除，剩余 201 个输入全部计算。某一组没有有效输入时返回 `E_DOMAIN`。被调用函数的前置条件失败属于程序错误，会阻止发布。
- `probe` 可临时改变搜索范围，只在当前快照执行，不写入历史。若目标已声明为 `@property`，它也检查布尔结果。持久化范围通过初始化或签名提案写入 checks。普通提交、回退和重新定基线都要执行当前适用的检查。
- 入口、普通测试和所有枚举共用每后端 100 万条指令的预算。临时 `probe` 独享一次请求的预算。超出时返回 `E_FUEL`，没有通过结论。

普通 `run`、`call`、候选验收及枚举中，`E_REQUIRES`、`E_ASSERT` 和 `E_ENSURES` 都记录实际失败函数和实参。后置条件还能记录返回值。若有嵌套调用，`probe` 表示最外层搜索输入，`counterexample` 表示实际失败栈帧。失败的性质函数报告触发输入和 false。普通 `E_TEST` 仅报告失败用例。回执可能包含业务参数，宿主应控制其可见范围。

## 如何读发布记录

- `evidence` 读取发布时的留档。清单记录测试状态、证明状态和证据对象摘要。对象包含模块集合摘要、执行器版本、函数和依赖计数、指令消耗、测试名、输入域和检查点分组。每次成功发布先写入对象，再切换 HEAD。时间和缓存命中不进入证据。
- `observed` 为至少在一组输入上通过的不同检查点数量。检查点包括显式的 `requires`、`ensures` 和 `assert`。VM 记录执行位置，原生端参与返回值、错误和预算的一致性检查。没有逐指令比对两端执行轨迹。示例 6 个检查点中有 4 个通过，未调用的 `shipping` 留下 2 个 `not_observed`。这两个数字不等于分支覆盖率。
- `bounded_pass` 仅适用于列出的有效输入。即使 `observed` 等于检查点总数，仍可能有未覆盖的路径、未声明的要求或错误的业务规格。
- `audit` 按原始基线重新运行对应快照并比对完整的确定性报告。已吊销的源码不能借此执行。只读取 `evidence` 不需要执行历史代码。证据随发布清单进行内容校验，不具备第三方独立认证或防止整个目录被重写的能力。
- 旧版本没有当时的报告，`evidence` 会返回 `recorded:false`，`audit` 返回 `E_POLICY`。可用 `run` 重新执行。0.4.0 新发布的普通和 Owner 清单分别标记为 `deep-3`、`deep-4`。0.3.0 无法读取新增的发布，请先保留旧仓库副本。升级前检查旧 checks 是否恰好含有与新指令相同的独立注释行。

## 如何评估复杂联系

`impact DIR MODULE.FUNCTION [VERSION]` 根据编译器解析出的函数调用关系反向遍历，去重并处理环。影响数含目标自身。详细回执列出直接调用方与所有可能受影响的函数。精简回执保留数量、是否递归、入口是否受影响、涉及的普通测试与有界检查目标。它只描述静态可达关系，不能用来省略冻结测试。动态执行次数和外部系统依赖仍需单独测量。


验收记录绑定编译器版本。使用新编译器复核旧版记录可能因为版本字段不同而得到 `E_INTEGRITY`。应保留对应的旧版二进制和原始仓库副本用于原样复核。
