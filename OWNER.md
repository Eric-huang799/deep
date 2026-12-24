# 项目所有者如何修订规格

一个项目可以有多代规格。每次换代都是一次新发布，已发布的快照和当时使用的验收条件仍然保留。普通 Agent 能更新实现。修改已冻结的接口、契约或测试，需要初始化时绑定的 Owner 授权。

## 1　建立可信起点

示例假设已按[密钥说明](owner/README.md)在独立的 Windows 账户中创建了名为 `owner.pub` 的公钥和名为 `owner.dpapi` 的私钥，并把公钥复制到发行包目录。私钥留在 Owner 的可信目录。项目名、提案和签名文件都使用尚未占用的路径。以下 PowerShell 命令在发行包根目录运行。

```powershell
Copy-Item -Recurse examples/orders owned
.\deep.exe init owned 1.2.1 --owner owner.pub
.\deep.exe policy owned
.\deep.exe patch owned 1.2.1 1.2.2 billing.pages examples/patch/front.body
.\deep.exe patch owned 1.2.2 1.2.3 billing.refund examples/patch/back.body
```

在受信任位置记录 `project`、`owner_sha256` 和最新已接受的发布 ID。公钥及每个项目独立生成的随机标识写入创世清单。同一公钥从同一份源码再次初始化，也会得到不同的项目 ID。旧版客户端无法识别 0.4.0 起发布的 `deep-4` Owner 清单。

**已有项目如何迁移**　0.1 至 0.3 的普通历史仍可打开。未绑定公钥的仓库不允许事后由任意调用者认领。Owner 可先导出审定版本，再用自己的公钥初始化一个新仓库。旧历史保留在原目录。导出只带源码，迁移时需要独立保存旧历史、保留并检查吊销清单。不要把原仓库的授权状态视为自动迁移。

## 2　把业务修复写成新验收条件

初版允许两种边界取整。修复完成后，Owner 希望以后必须将 101 条数据分成 11 页，99 分钱的退款必须为 15 分。以下操作在新目录中用更严格的 [checks.deep](examples/strict/checks.deep) 替换旧测试。

```powershell
.\deep.exe export owned 1.2.3 reviewed
Copy-Item examples/strict/checks.deep reviewed/checks.deep
.\deep.exe propose owned 1.2.3 1.3.0 reviewed change.txt
Get-Content change.txt
```

`reviewed` 是候选版本的**完整源码目录**。缺少模块代表删除模块。提案在独立求值进程内固定新接口和测试，并执行双后端验收。失败时不写出提案。成功时只生成提案，不改变当前版本。

Owner 在可信环境中核对项目 ID、父发布 ID、目标版本，以及自己审阅过的完整源码集合。可在可信仓库副本上独立运行相同的 `propose`，比对两个提案的 SHA-256。提案按照模块名排序，记录每份源码的原始字节摘要。下面的命令可以逐项检查。文件的增删以及 BOM、换行和空白都影响结果。

```powershell
Get-ChildItem reviewed -Filter *.deep -File | Sort-Object Name | Get-FileHash
(.\deep.exe log owned | ConvertFrom-Json).history[0]
Get-FileHash change.txt
```

## 3　审批和发布

Owner 只签署自己已核验的提案。在 [签署说明](owner/README.md) 中按第 2 节流程，用可信副本的 `Sign-DeepProposal.ps1` 和 Owner 独占的私钥签署 `change.txt`。将生成的 64 字节签名以 `approval.sig` 交给控制器，私钥无需交给 Deep。

```powershell
.\deep.exe rebaseline owned 1.2.3 1.3.0 reviewed approval.sig
.\deep.exe policy owned
.\deep.exe policy owned 1.2.2
.\deep.exe run owned 1.2.2
.\deep.exe rollback owned 1.3.0 1.3.1 1.2.1 billing.pages
.\deep.exe run owned
```

预期当前基线为 1.3.0，历史 1.2.2 仍使用 1.2.1 的基线。倒数第二条命令故意恢复旧分页，触发 `E_TEST`。最终仍在 1.3.0，页数与退款为 11 和 15。

发布时从同一份内存中的候选源码重新计算提案，核验签名后再次执行完整验收。签名覆盖操作类型、项目、父发布、目标版本和全部候选模块。改动一个空格也需要重新审批。锁内再次比较 HEAD。之后每次打开仓库都会校验历史中的治理签名。希望撤销一次错误规格变更时，导出先前的完整快照，重新提案并签署为新版本。

## 4　误吊销后如何恢复

以下例子沿用上面的仓库。吊销针对指定版本中某个已不再活跃的模块的精确源码字节。对仍在使用的源码返回 `E_ACTIVE`。

```powershell
.\deep.exe revoke owned 1.2.1 billing
.\deep.exe propose-lift owned 1.3.0 1.3.1 1.2.1 billing lift.txt
```

核对 `source` 对应的模块摘要、事件 `incident`、父发布及目标版本，再由 Owner 单独签署 `lift.txt`。使用新的签名文件名。

```powershell
.\deep.exe unrevoke owned 1.3.0 1.3.1 1.2.1 billing lift.sig
.\deep.exe run owned 1.2.1
```

解除会对当前实现重新验收，发布一个源码不变的新版本，并保留审批记录。再次吊销同一份源码会产生新事件，旧许可不会自动生效。恢复读取旧版本的执行权限不代表旧实现能通过当前基线。未绑定 Owner 的旧仓库维持原有单向吊销规则。

## 信任边界

- Windows CNG 执行 ECDSA P-256 与 SHA-256 验签。签名可以证明特定项目的 Owner 批准了这份提案。它无法检测业务要求是否正确。普通实现提交不要求签名。
- DPAPI 密钥文件受当前 Windows 用户保护。同账户进程若能读取文件，可能有能力使用私钥。将 Owner 和 Agent 隔离在不同账户或机器，保护好脚本、求值程序、审批环境和仓库写权限。
- `open_pinned` 和会话重载核对项目根。仅固定根无法发现有人把整个目录回退到同根的较早状态。吊销标记也依赖可信文件系统。需要检测此类改动时，在仓库外保存最新发布 ID、审批和吊销记录并核对。此版没有远程审计、密钥轮换、多签或防回滚硬件。


以上流程适用于普通 `.deep` 项目。多包 `.deep-work` 暂无工作区级的签名操作，不能通过重新导入目录继承或证明所有者授权。
