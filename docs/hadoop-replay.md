# Hadoop 持久化生产路径复验

**覆盖一致，性能未达标。** [Windows x64 原始日志](https://github.com/Hok1/hyper-java-lsp/actions/runs/52156377177/job/161278907320)使用 Java `224e324da18be82a3f3ae85f6b945ef330472bcb` 与 Core `2e88061b19c1fad6585d2cd3a5ea0c49914c9f97`，事实版本 11。独立[复验分支](https://github.com/Hok1/hyper-java-lsp/tree/62c64723b2544a1ccf03c27a6bed7863543d17b4)先检查生产源码、Cargo 清单、锁文件、测试目录与 Core 版本记录没有差异，再添加测试入口。只读 [Apache Hadoop](https://github.com/apache/hadoop/tree/4d7825309348956336b8f06a08322b78422849b1)，未运行 Hadoop 或加载其外部依赖。

共 12,509 份输入，4,929,094 行，194,710,330 B。Java 11,992，其他 XML 402，POM 115。清单内 115 个不同 artifactId，静态扫描发现 200 个非本地字面依赖坐标和 2 个带变量的坐标。仅 Java 进入 facts_batch。每批最多 32 文件，经 Saved、facts_batch、release_saved 后关闭，重开同一空库起步的 Runtime，再用清单读取正文执行 H1 collect。冷建前已准备路径与锚点。

| 操作 | 本轮耗时 ms | 本操作累计正文读取 | 重开后累计解析 | 重开后累计命中 |
|---|---:|---:|---:|---:|
| 冷建 | 25,385 | — | — | — |
| 重开并绑定 | 39.245 | — | — | — |
| 定义 1 条 | 50,354.265 | 12,516 | 10,690 | 1,362 |
| 实现 3 条 | 49,593.236 | 12,520 | 21,375 | 2,669 |
| 引用首批 200 条 | 64,995.386 | 12,588 | 32,060 | 3,976 |
| 引用累计 400 条 | 115,802.856 | 25,140 | 42,745 | 5,283 |
| 引用累计 455 条 | 197,477.951 | 37,658 | 53,430 | 6,590 |

重开后先中途取消，返回 Cancelled 和零项，计数包括此次请求。引用三行从同一请求首页起累计。单次运行不能估计 P95。进程 CPU 采样 172,703.125 ms，峰值工作集 71,278,592 B，约每 15 ms 采样私有工作集最高 64,417,792 B。显式租约冷建峰值 14,175,862 B，重开后 17,828,092 B，租约拒绝均为零。没有测 Desktop 全语言进程树。

首个持久批次拒绝出现在第 1,299 次解析，主库 33,300,480 B。总磁盘预算 100 MB 下主库仅分配三分之一，成功写入 1,302 份，10,690 份未持久化。重开快不代表可快速跳转。后续每页都再次读取并求解。禁止将缓存未命中当作无候选。

## 离线核对

本页日志固定到历史 Core 2e88061 和当时的解析计数。请在 Java `69a072c2f90104be4972bff56ecc2467b71e8679` 的独立检出目录复验。后续版本的检查器会拒绝旧锁日志，请勿为重放旧数据改写当前 Core 锁。

用 Python 3.10+，在此版本仓库根目录将原始日志通过标准输入交给脚本。已有日志可直接替换第一行的 gh 调用。不要把私有工程日志提交到仓库。

~~~powershell
$log = gh run view 52156377177 -R Hok1/hyper-java-lsp --log
if ($LASTEXITCODE) { throw "log unavailable" }
$log | python -B scripts/check_hadoop.py
if ($LASTEXITCODE) { throw "invalid receipt" }
$log | python -B scripts/hadoop_controls.py
~~~

核对四种特性的唯一 Core 来源、固定清单、冷建与重开顺序、复用计数、取消、各页边界及覆盖。端点摘要依据[上一版生产输出](https://github.com/Hok1/hyper-java-lsp/actions/runs/52153571338)，包含有序操作、URI、UTF-16 范围及置信度。Clock.getTime 引用不含声明，381 处生产代码、74 处测试代码。三个指定锚点单独断言。摘要一致仅证明与基线相同，没有人工逐一验证所有端点。脚本通过表示证据一致，性能单列。更换 SDK、输入、日志格式或持久化策略均须重新审查基准。

复跑时在获授权的独立 Windows Runner 上使用[固定工作流](https://github.com/Hok1/hyper-java-lsp/blob/62c64723b2544a1ccf03c27a6bed7863543d17b4/.github/workflows/check.yml)，保持单任务编译、同版探针、干净数据库。不要在日常 CI 默认拉取工程。

## 生产准入

[Core 候选实验](https://github.com/Hok1/hyper-lsp-core/blob/74b2105/docs/evidence/hadoop.md)的双线程冷建 14.136 秒，首次引用 2.324 秒、热引用首批 P95 186.456 ms，缺少可信代次时全文复验 759.043 ms。该实验使用旧 SDK 和隔离库。真实活动目录可在身份、长度、修改时间均不变时被改写，也可能在枚举后新增文件。候选行不能独立证明零命中或唯一目标。

保留现有完整求解。只有宿主能证明同一授权下的清单及正文快照、Core 能在同一预算内存储并失效候选和明细时，才可评估生产接入。候选缺失或不可信时必须重新授权并完整求解，撤权、取消或代次失效时拒绝旧页。不得复用未验证的快照来缩短时间。

## Java 方法候选覆盖验收

[源码读取红测](https://github.com/Hok1/hyper-java-lsp/actions/runs/52205292550)基于 Java c2364ab8 和独立实验 Core 56b05688。12,509 个输入含 11,992 个 Java、402 个非 POM XML、115 个 POM。写入 12,394 条，重开后零提取且 459 个端点按序相同，但 5 次请求各枚举和读取 12,509 个不同文件。首定义 WorkspaceFiles::read 调用 12,516 次，合计 194,721,349 UTF-8 字节，SQLite 增量命中 12,310 次。取消探针在首定义前执行，不能把累计命中计作本次命中。此路径不具备可信就绪保证。实验 CI 预期在完整结果核对后因为全量工作而失败，不能用作生产通过证据。

[固定样本入口](https://github.com/Hok1/hyper-java-lsp/blob/fcd48ea65341cacfc3ca6efab293ed181107d76d/.github/workflows/check.yml)只读公开源码。已有该清单时，执行
```powershell
cargo test --release --locked --offline --lib -j1 hadoop_method_coverage -- --ignored --nocapture
```
普通 CI 运行 `every_negative_matches_the_full_solver_input`。测试限定在 method_filter 已证明的直接方法查询。源文件仍需完整 Unit。对其余 Java 文件，定义和实现需要所有同名非调用站点，含生成访问器。引用需要所有同名站点及同 owner 类型声明。始终传播语法缺口，实现额外保留全部 parents 和 base。正命中完整解码，交给现有的可见性、重载及静态导入求解。XML 和 POM 不在该排除证明内。测试逐文件序列化再比较负向结果与生产 method_target，统计候选数量。它不证明端到端查询已经选择性读取，也不在 Java 建立长期存储。

建议 Core 在同一事务内维护按角色和键反查 URI、继承边、语法缺口和未覆盖 URI 的索引。需要绑定授权域、工作树、会话、修订、配置和提取器版本。完整性凭证由宿主与 Core 校验，不能只依据 mtime、路径或本次未收到变更。查询按 URI 合并必要候选、草稿和缺行，保留原排序。没有完整性证明时保持全求解或诚实 Partial。逐文件执行 read_cached_facts 仍会读取正文，不能充当该接口。此方案尚未启用。
