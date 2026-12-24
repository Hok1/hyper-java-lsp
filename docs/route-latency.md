# Windows x64 · RuoYi 路由延迟回执

代码 a3f507999c10cdf2dd76ac462f5a10b7c1ed27e6，优化前 260b2eab885f8ab43bfce7f5f3cbd331a0ffe75a（功能 acdff0c），两侧均锁 Core 64d3ee84c6891f454077a622d8148971106ce01d。使用桌面测量夹具 project 的 275 个 Java 文件（993245 字节，含根下的辅助文件），未执行工程。仅测试 Java 端，未计 Web、Desktop 聚合、前台或图标绘制。

兼容入口为当前源码的 JavaProvider::new + MemoryHost，保持 v0.1.0 调用方式。共享入口为 JavaFacts::install + Runtime + session。没有另编已发布的旧标签、旧 Core 或桌面工程。两条路径都真实调用 JavaProvider::routes，H1 Routes，query "/"，内部每页 200。Java 返回完整集合；Desktop 的 601 上限和 HTTP Filter 在调用方，不在本测量。当前 H1 没有声明单文档路由范围，传 document 并不限制搜索。单文件栏为**只授权一个文件的独立实例**，不能当作现有 Desktop 支持当前文件优先的证据。

## 结果

[原始数据](route-measurements.json) 每组 3 个新进程，以下为毫秒中位数。先读盘、建宿主、附加，然后首次查询、热查、内存 Saved 修改一个方法路径再查。修改耗时含 apply，未写入项目。未清系统缓存，机器负载和磁盘波动较大。读盘含安全路径检查和枚举，单文件模式仍遍历目录。attach 不含 Desktop 授权或项目扫描。结果不宜与旧桌面端到端时间直接相减。

|全项目|首次 前→后|热查 前→后|单文件修改 前→后|优化后读盘 / 附加|
|---|---:|---:|---:|---:|
|Debug 兼容|1017.513 → 61.564|16.632 → 8.817|31.669 → 17.134|45.917 / 0.063|
|Debug 共享|1816.672 → 129.917|160.745 → 12.621|169.929 → 23.063|45.178 / 2.568|
|Release 兼容|215.838 → 27.014|1.099 → 1.907|4.138 → 4.572|124.033 / 0.016|
|Release 共享|356.943 → 49.998|20.417 → 2.339|21.241 → 6.717|106.023 / 0.477|

Debug 共享首次仍超 100 ms。Release 兼容热查和修改略慢，仍低于建议目标。SysUserController.java 隔离首查 Debug 兼容 16.005 → 5.552，共享 22.172 → 11.123；Release 兼容 5.353 → 3.088，共享 5.461 → 5.114。单文件 14 条，全项目 146 条。GET /system/user/list 为 exact，零基 UTF-16 行 59、列 [17,22)。修改为 /system/user/probe-list 后仍 146 条。

|全项目|三轮最大进程工作集 B 前→后|显式预留峰值 B 前→后|
|---|---:|---:|
|Debug 兼容|16723968 → 10858496|32000000 → 32000000|
|Debug 共享|20475904 → 11919360|39786875 → 36421128|
|Release 兼容|13418496 → 9023488|32000000 → 32000000|
|Release 共享|18657280 → 10113024|39786875 → 36421128|

进程峰值用 GetProcessMemoryInfo 的 PeakWorkingSetSize，含测试框架、共享驻留页和结果对照，排除 Python/Cargo。兼容值为成功 attach 的固定额度；共享为 Budget.peak()，含附加与提取，释放后归零。显式额度并非物理内存，更不能代替 Desktop 整树指标。

## 调用链和边界

[JavaProvider::routes](../src/adapter/hosted.rs) → with_engine → Provider::search。原先冷查为所有输入构建普通语义，旧缓存热查比较快，共享路径每次解码全部 Unit。Debug 全项目首次分段中位数如下。输入含枚举、读和准入，构建含语法树、语义、编解码等；注解为 Unit 的子集，不可重复求和。原有类型、导入、使用点及 Bean 交织在一次遍历，未虚构单独的类型解析耗时。

|路径|输入|构建|语法树|Unit 遍历（含注解）|注解|声明 / 编码 / 解码|结果生成|复核|
|---|---:|---:|---:|---:|---:|---:|---:|---:|
|兼容前|8.67|997.29|426.64|559.79|4.79|—|4.38|4.39|
|兼容后|4.69|52.07|41.25|7.12|2.19|—|2.36|2.31|
|共享前|9.04|1792.60|522.57|683.78|5.75|113.80 / 283.90 / 129.20|4.38|4.87|
|共享后|4.72|120.20|46.71|47.21|2.30|6.12 / 14.61 / 0.52|2.48|2.26|

- [筛选](../src/java.rs)只利用原有动词分支的必要条件 Mapping，不按 Controller 文件名或目录过滤。兼容入口冷查只遍历可能有映射的节点和声明上下文，沿用相同注解抽取。一个缓存槽标识投影，普通查询不能复用不完整 Unit，已有完整缓存继续使用。切回普通查询可能重解析。两条路径仍复核全部已读快照，没有启动预热。
- [共享编码 v2](../src/adapter/hosted/shared.rs) 在同一个 Core fact 中把 routes 从 Unit 移出单独存一次。首次仅 26 个候选文件完整提取，热查询只解码路由段，修改后累计 27 次解析。无第二份长期索引。剩余冷查瓶颈在同键首次仍需产生完整 Unit 与声明。若需要进一步拆分，应先评审 Core 同源按投影延迟物化和依赖代次，不擅自增加接口。
- [测试](../src/route_probe.rs) 先复现解析数过多，再比对独立完整引擎，包括超过 200 条、同路径重复、ANY、动态路径、非 Controller 命名、全限定和自定义注解、取消、过期及投影升级。原实现只直接识别六个简单 Mapping 注解名，未证明任意别名、组合注解或全限定名称可解析；新增识别规则时须同步调整必要条件。旧 Vec<Route> 无 Partial 字段，未新增 complete 声明，错误不转空。原有授权、预算、取消和晚到检查保留。没有测试 Desktop 交付竞态。
- 全量旧输出作参照，归一化仅去掉各宿主自有 revision，其余字段、顺序、数量逐项相等。基准引用保存在本机忽略目录，回执只记录摘要与数字。脚本 before/debug 会重建参照，只能在旧实现加同样计时探针后运行。计时仅 cfg(test)，单个 lib 测试目标，Release 使用默认 release profile。

~~~powershell
# ROOT 为获授权的 project 目录；先在基线加计时探针，再在候选上运行 after
python scripts/route-probe.py ROOT before debug
python scripts/route-probe.py ROOT before release
python scripts/route-probe.py ROOT after debug
python scripts/route-probe.py ROOT after release
cargo test -j1 --offline --locked --lib selective_routes
cargo test -j1 --offline --locked --lib --release selective_routes
cargo fmt --all -- --check
cargo clippy -j1 --offline --locked --lib --tests -- -D warnings
~~~

以上已执行，未运行全套集成测试。当前文件优先建议先由协调方确认显式范围、结果覆盖及后续全量合并，不能把文件子集当完整项目。未改 H1、Core、Desktop 或发布。
