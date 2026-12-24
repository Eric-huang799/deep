# warehouse-ws：六个包传递记录、文本和错误

| 包 | 导出 | 私有内容 |
|---|---|---|
| `tax` | `rate:I64` | 税率函数 |
| `stock` | `item:Item@1`、`problem:Problem@1`、`ledger:Stock@1` | 行解析、记录构造 |
| `billing stock tax` | `quote:Quote@1` | 读取 `Item@1` 和税率，计算留存额 |
| `orders stock billing` | `order:Invoice@1`、`error:Problem@1` | 读取 `Quote@1`，构造 `Invoice@1`，复制错误记录 |
| `orders2 stock billing` | `order:Invoice@2` | 同一订单的第二个记录版本，增加 `tier` |
| `desk orders orders2` | `order:Invoice@2` | 核对 `@1` 与 `@2` 的公共字段，保留新版本 |

根值 v0 为 3,375（原价 3,750、留存 375）。`reduced.body` 把留存改为原价的二十分之一，得到 3,563；`reduced-full.body` 是同一修改的完整 `fn` 写法，可直接提交给 `patch`（0.9.0 起）；`tier.body` 把 `Invoice@2.tier` 改为 `preferred`；`bad.body` 把留存算成原价的两倍，被 `billing.checks.test_quote` 拒绝。

```powershell
Copy-Item -Recurse examples/warehouse-ws typed
.\deep.exe --compact --select billing,desk ws init typed v0 --locked
.\deep.exe --compact ws patch typed v0 v1 billing.app.quote examples/warehouse-ws/reduced-full.body
.\deep.exe --compact ws merge typed v0 v2 orders2.app.order examples/warehouse-ws/tier.body
.\deep.exe --compact ws patch typed v2 blocked billing.app.quote examples/warehouse-ws/bad.body
.\deep.exe --compact ws rollback typed v2 v3 v0 billing.app.quote
.\deep.exe --compact ws audit typed v3
.\deep.exe ws export typed v3 typed-snapshot
.\deep.exe --compact ws init typed-snapshot imported
```

`deep.ws.lock` 由 `ws lock` 生成，覆盖 `deep.ws`（含所有 `record` 行）和六个包的源码。记录声明的语法与限制见根目录 [PORTS.md](../../PORTS.md)。
