# Java v0.1.4 共享事实与可选持久化

Windows x64，Core 8e1b28e568a1364865430d124597695585d1404b。默认库和预编译 CLI 使用内存。需要磁盘复用时从同版源码构建，预先创建仅当前用户可访问的项目外专用目录。以下 PowerShell 示例中的环境变量为该目录的绝对路径和宿主分配的稳定授权域 ID。

~~~powershell
cargo build --locked --features persistent
.\target\debug\hyper-java-lsp.exe index --root tests/sample --cache-dir $env:JAVA_FACTS_DIR --scope $env:JAVA_GRANT --json
.\target\debug\hyper-java-lsp.exe query --root tests/sample --request $env:H1_REQUEST --cache-dir $env:JAVA_FACTS_DIR --scope $env:JAVA_GRANT --json
~~~

请求 URI 须属于当前根。stdout 保留原结果，stderr 报告 JSON 命中、解析、写入、磁盘状态和租约峰值。未编译功能或 stdio 指定缓存参数会报错。CLI 每次重读授权源码，使用共享提取器还原一次性查询所需 Unit 和路由。Maven、XML、配置和跨文件求解仍按当前输入处理。缓存含符号、表达式和路径等敏感事实，目录禁止共享、上传或放在项目内。

宿主每授权域及 Worktree 持有一个 Core Runtime。默认 new，显式启用 persistent 后可使用 open_cached。调用一次 JavaFacts::install_configured，提供非秘密的稳定分析配置标识。宿主 apply 已授权 Rescan 或 Saved，按会话调用 java.provider(rt.session(id)?)，按原 H1 或 Hosted 接口查询。仅以 Edit 传草稿。依赖变化时调用 rt.invalidate(java.analysis(), affected_uris)，撤权使用 try_revoke。关闭须释放 Provider、会话及 Runtime。拒绝旧目录时先重新确认权限，再用新目录或内存冷启动。检查 cache_stats 的 reserved_bytes 和 last_error 识别磁盘降级。无 Java 私有长期数据库。

## v0.1.4 有界批量事实

Windows x64 启用 persistent 后，宿主可对同一 Runtime 已授权的已保存文件分组，每组 1 至 32 个不同 URI。先用 session.view(java.analysis(), uri) 创建当前会话的视图，再调用 session.facts_batch(&views, &cancel)。同会话的 JavaProvider 可直接复用这些事实。此路径由宿主按需调用，普通查询不自动预热。保留原预算和 Java 提取版本 3，不另建语言索引。

先消费本批结果并释放引用，再按记录的代次调用 release_saved。遇到取消、过期、草稿、预算不足或写入失败时不得将该组计作完整覆盖。各组独立提交，宿主在交付前仍须核对完整授权清单。测试 batched_java_facts_feed_routes_across_restarts 对两个文件核对批量和单项事实引用、路由结果、释放及重开后的解析次数。

## 分批释放已保存源码

v0.1.3 保持 Java 提取版本 3 和 H1 不变。宿主按授权清单分批提交 Saved。在查询前记录 session.revision()，消费本批结果、释放源码快照和输入引用后调用 runtime.release_saved(&session, revision, &uris, &cancel)。成功返回移除的 UTF-8 字节数，进程工作集需单独测量。Conflict 时保留本批预留，Stale 时重新核实输入。不要以 Deleted 或局部 Rescan 模拟释放。

成功后旧请求过期。驻留清单只反映当前可见输入，宿主须保留完整授权清单，跨批上下文不足时不得将局部结果当成完整工程。下次使用同一 URI 前重新授权并核实当前内容，再提交 Saved。启用 persistent 且磁盘命中时复用同版本事实。纯内存或未命中时需要重新分析。

Windows 测试 cargo test --locked --features persistent --test persistent released_routes_require_fresh_saved_input 验证同一 Runtime、同一 JavaProvider 下释放后旧请求失效，当前查询看不到已释放文件，重新提交相同源码命中，修改路径后重新解析。此前的跨进程与双文件重启测试继续保留。

## v0.1.1 的 Windows Debug 定向验证

以下为旧版实测。v0.1.2 采用 Java 提取版本 3，旧事实首次需要重算。[候选代码实测](java-candidate-validation.md)使用 Core v0.1.1。更新 Core 后的相容性由 Windows CI 验证，未重复本机工程计时。

cargo test -j1 --locked --offline --features persistent --test persistent 验证 CLI 两个独立进程 index → query，首次 3 次解析，重开 3 命中、0 解析，定义列 21。Hosted 两会话同一保存文件各轮合计解析次数依次为 1、0、1、1、1、0，对应冷启动、重开、改签名、显式失效、配置变化和新配置重开。另测取消、草稿不增加写入、跨域拒绝和撤权。mall 和 RuoYi 既有四对八方向在旧入口与共享内存入口均通过。

RuoYi 275 文件，route_probe::timing，ROUTE_MODE=shared，ROUTE_ROOT 指向授权快照，ROUTE_COMPARE 指向本地既有结果。每轮独立进程，内存组不设 ROUTE_DB，空库组设专用 ROUTE_DB 和 ROUTE_SKIP_EDIT，重开组复用目录并取消 ROUTE_SKIP_EDIT。每页 200，三轮均与历史 146 条完整结果一致（忽略 revision）。修改只在进程内更改 SysUserController 的 GET /system/user/list 路径。

| 模式 | 读源码 ms | 创建及挂载 ms | 首查 ms | 热查 ms | 修改后 ms |
|---|---|---|---|---|---|
| 内存 |129.147/85.907/106.327|4.824/3.876/5.622|181.272/213.691/200.249|13.759/25.945/20.638|32.115/28.023/26.704|
| 空库 |106.466/105.273/115.829|22.645/18.447/29.175|296.560/324.134/295.685|20.717/26.160/16.279|跳过|
| 重开 |110.283/100.439/115.230|17.413/14.366/14.670|29.206/29.003/30.922|19.968/21.696/23.982|39.930/45.421/50.826|

每轮空库写 26，重开命中 26、解析 0，修改后仅解析并写入 1。库 516096 B。内存组、空库组、重开组三轮最大进程 PeakWorkingSetSize 分别为 12525568、14163968、13664256 B。Core 显式租约峰值为 36421128、36945416、36945416 B，释放后均归零。空库写入有额外开销，首次、热查、增量未稳定满足 100/20/50 ms。未复测 Release 性能、Desktop 进程树或 UI 延迟。
