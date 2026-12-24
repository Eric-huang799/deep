# Rattle 官方组件在 Windows x64 上的对照实验

已取得 [Rattle 官方源码](https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56)，并编译了供本次实验使用的 AnTT 平台适配版。用它实际检查 Rattle 的整数语义及证明，并运行参考前端的语法规则和完整的 `compile_crate` 入口。**尚无自举完成的 Rattle 编译器、已验证 O3 可执行文件、原生程序吞吐或百万行 Rattle 工程的数据**。下面的延迟和 Deep 的函数提交、业务执行度量不同，不能据此计算速度倍数。

## 证明检查

输入是上游 [RattleIntegers](https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/logic/semantics/integers) 的完整工程。五个本地模块包含 50 项声明，连同标准库和原生自然数库共 126 个模块、3,651 项声明。原始源码按字节复制，只调整复制后工程清单中的相对挂载路径。每次启动一个新的 `antt check -j 2` 进程。计时包括启动、读取工程、校验及回执，不含复制文件或写出候选的时间。

| 操作 | 正式次数 | 中位数 ms | 最小至最大 ms |
|---|---:|---:|---:|
| 禁用缓存的全量检查 | 3 | 1,672.61 | 1,629.66 至 1,754.70 |
| 已生成缓存，内容不变 | 7 | 200.44 | 193.06 至 208.30 |
| 更换一条算术证明 | 7 | 234.93 | 198.44 至 238.26 |
| 换成错误性质 | 1 | 244.74 | 单次 |
| 恢复原文 | 1 | 237.70 | 单次 |

禁用缓存运行使用 `--no-cache`。不清空 Windows 文件缓存。启用缓存后的首次构建耗时 2,648.41 ms，单列在记录中，未计入重复检查中位数。七次编辑均从原文件生成当前版本，只保留一条新增的 `omega` 证明，证明自然数满足 `n + k = k + n`，其中 k 依次为 1 至 7，声明名也随之改变。AnTT 缓存允许复用未变声明的结论。错误变更尝试证明 `n + 1 = n`，求解器指出 `n = 0`，命令退出码为 1。恢复原文再次通过。

[测量脚本](bench.py) · [摘要](measurements/summary.json) · [逐次记录](measurements/events.csv) · [禁用缓存](measurements/uncached.log) · [缓存命中](measurements/repeat.log) · [局部修改](measurements/one_proof.log) · [失败反例](measurements/wrong_proof.log)

## 参考前端

将和 [Deep 结算样例](../compute/calc.deep) 对应的三个函数写入 [calc.rt](calc.rt)，通过 [AnTT 驱动](syntax.antt.in) 调用上游的 [Grammar.file 和 Grammar.body](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/compiler/syntax/specs/Grammar.antt)。驱动对每个函数单独折叠空白，在 `antt nf --whole` 中确认文件语法和最外层函数体语法均被接受。每项先预热一次，再独立启动 5 个进程。每次都包含加载证明缓存、检查驱动与求值的时间。

| 输入 | 中位数 ms | 结果 |
|---|---:|---|
| 最小入口函数 | 307.14 | 语法通过 |
| 单笔结算 net | 346.32 | 语法通过 |
| 循环内联 direct | 360.86 | 语法通过 |
| 调用子函数 split | 343.67 | 语法通过 |
| 从 net 的除法表达式去掉右操作数 | 334.67 | 语法拒绝 |

语法规则单独处理 `split`，不解析被调用的 `net` 的实现。该表不包含生成程序和运行 16,000 笔订单的时间。一次性合并三段语法求值时第一版适配器遇到内存表增长限制，因此把每个函数独立测量。上游也明确了[参考前端未检查的内容](https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/reference)。

## 第二轮参考前端实测

第二次构建扩大 Windows 值表的固定分配上限，重新调用上游 [compile_crate](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/reference/src/Program/Crates.antt)。首次驱动将业务函数直接放入第一号 core，未定义的 drop 标识与父项均为 0，导致 `an unknown derive`。修订驱动先编译空 core，再编译只用原生整数的 app。上游检查规则保持原样。

| 输入 | 中位数 ms | 结果 |
|---|---:|---|
| 最小入口 | 561.10 | valid |
| net | 602.89 | valid |
| direct | 641.05 | valid |
| net 与 split | 666.86 | valid |
| 三个函数一起 | 724.05 | valid |
| 返回类型不匹配 | 558.76 | invalid: mismatched types |
| 除法缺少右操作数 | 542.99 | invalid: a syntax error |

每组先预热一次，再独立启动 5 次 `antt nf --whole -j 1` 求值到判定字符串。最小入口首次建立缓存为 6,680.94 ms。正式计时包括进程启动、加载缓存、检查驱动、求值。入口涵盖解析、声明、类型检查、转换和布局检查，按需求值到返回判定。使用三项原生扩展及 AnTT 缓存信任。未加载完整标准库、生成机器码或运行订单，未计量 Rattle 原生程序性能。

[驱动](driver.antt.in) · [复测](reference.py) · [逐次记录](measurements/reference/events.csv) · [汇总](measurements/reference/summary.json) · [分配调整](room.py) · [变更记录](measurements/room.json)

运行 `pwsh -File ./build.ps1 -Directory ./fresh2 -Reference` 可复现两轮。`python -B verify_evidence.py` 离线核对随附统计。

## 核心测试集核对

对官方 [fixtures/accept 和 fixtures/reject](https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56/antt/fixtures) 下全部 2,293 个 `.core.antt` 文件运行两个入口。只比较它们的接受与拒绝行为。102 个样例显式含有公理，首次运行提示所需的公理列表后，脚本按样例参数传入 `--allow-axioms`，名称保存在逐条记录中。不可把这一做法应用于真实发布的自动放行。

- `antt check --no-cache -j 1` 接受 1,116 项，拒绝 1,177 项，全部符合文件头的预期。
- `antt-core --kernel new -j 1` 接受 1,114 个应通过样例，拒绝了全部 1,177 个应失败样例。另两个正例 `OwnConstructorNamedPrimTwin` 和 `UsersNameUnderPrimTwin` 触发该入口的 `Prim` 命名空间限制。这两个入口共享检查逻辑，不能充当两个独立证明器。仅 Linux 可用的 `--kernel proved` 未参加测试。
- 样例集首轮与其他编译工作有部分时间重叠，其时间列只供排查。上方正式证明耗时与语法实验均单独执行。

[核心入口](check_core.py) · [逐文件记录](measurements/core.csv) · [直接复验](verify_corpus.py) · [复验结果](measurements/recheck.json)

## 运行条件和复现

本机 Windows 11 x86-64，没有已注册的 WSL Linux 发行版。官方[构建说明](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/README.md)写明其目标系统为具备 AVX2 的 x86-64 Linux，源码自举在给出的 12 核、32 GiB 环境约需 4 至 6 小时。官方还提供 [zlib 测量脚本](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/examples/zlib/benchmark/README.md)，需要 Linux 环境，未在此运行。

上游仓库固定在 `3237c1496bb7566637d2bacf51c67d8c984d4e56`。已取得的官方源码归档 SHA-256 为 `919674c8809430e0242fc113d16859e9d9b52cc4a16a9ed868e15900b471eb4f`，归档中有 Windows 保留名和符号链接。脚本直接从 Git 对象读取所需文件，解析链接，将 `con.rs` 存为 `construct.rs`。平台适配还包括进程控制、Windows 定位读取、以当前程序文件摘要标识缓存、导入文件夹变更时保守失效，以及 Windows 只读写的内存保留与提交。部分 Unix 进程监控接口在 Windows 不可用。映射适配器只接受受限大小的立即提交请求，限制了可运行的工作量。

[移植脚本](port.py) · [内存适配层](win_mapping.rs) · [十份修改文件的前后摘要](measurements/patches.json)

用带有 GNU Windows x64 目标的 Rust 1.100.1、MinGW-w64 GCC 15.2、Python 3.12、Git 和 PowerShell 7，在本目录运行以下脚本。选择短的全新目录，需要访问 GitHub 和 Cargo 仓库。本次编译使用 Cargo.lock 所列 21 个外部 crate 的本地校验副本。复现脚本通过 Cargo 自带的锁文件校验获取相同版本，`release` 保留上游的溢出检查，LTO 关闭，12 个代码生成单元，主线程栈 32 MiB。

```powershell
pwsh -File ./build.ps1 -Directory ./fresh
```

若已有构建，可以只执行以下命令。输出目录必须是新目录。

```powershell
$bin = 'fresh/out/x86_64-pc-windows-gnu/release'
python -B bench.py "$bin/antt.exe" fresh/tree rerun
python -B check_core.py "$bin/antt-core.exe" fresh/tree corpus2
python -B verify_corpus.py "$bin/antt.exe" fresh/tree corpus2/core.csv corpus2/recheck.json
```

平台适配版只用于本地受信任样例的实验，没有官方 Windows 支持。此目录提供本实验的脚本、驱动、修改记录和报告。上游源码、工具二进制和依赖均不随 Deep 主发行包分发。原作及第三方声明见上游 [LICENSE](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/LICENSE)、[NOTICE](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/NOTICE) 和 [AnTT NOTICE](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/antt/NOTICE.md)。
