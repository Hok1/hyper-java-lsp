# Java 候选验证记录

代码 eae16b708ca004ec435ed8b4193344dba84aa933，Windows x64，Core c858cb3d92c7a27d12889955dde39d75f1a446bd，基线 c1fc0a783d4ae185798e080254811920713a31be。未变更公共契约、默认功能或 SQLite 管理。Java 私有提取版本从 2 变为 3，升级首次需重算旧事实，避免复用缺少构造实参信息的结果。

## 失败与保护

- [51603129176](https://github.com/Hok1/hyper-java-lsp/actions/runs/51603129176) 多级返回类型参数换序后预期一条、实际零条。逐层代换后仅匹配正确方法，错误泛型实参和同名不同参不连。继承遍历有界，返回路径上有额外类型上界、无法解析的外部类型、通配符、泛型方法等保留 Partial。
- [51603549779](https://github.com/Hok1/hyper-java-lsp/actions/runs/51603549779) 收集 208 条路由访问了 416 次。JavaProvider::routes 在已授权快照内直接生成类型化结果，访问 208 次，保留动态、ANY、同路径、过滤、取消和过期检查。H1 单页查询和 Core 分页不变。[两项修复验证](https://github.com/Hok1/hyper-java-lsp/actions/runs/51603907530)。
- [51604174150](https://github.com/Hok1/hyper-java-lsp/actions/runs/51604174150) 同类委托构造实参导致两个同名类型候选。仅在显式导入、隐式接收者、同文件完整匹配声明等条件满足时提升确定性。只存在宽化到 Object 等情形仍给候选。
- 本地定向命令为 cargo test -j1 --offline --locked --features persistent --lib --test hosted --test semantics -- --test-threads=1，共 34 通过。另运行 --test hosted -- --ignored --nocapture --test-threads=1，两项通过。远端代码检查见 [51604605856](https://github.com/Hok1/hyper-java-lsp/actions/runs/51604605856)。

## 真实样本

只读快照 mall dcaa93b3150352e5044708d7211b5bed0af4509f、RuoYi-Vue e7e155063cfd8d6993625835b5bd3910260cc981。人工标注零基 UTF-16 名称起点。每组只挂载接口与实现。旧版八方向回归未计入新增样本。

|新增签名|接口行、列|实现行、列|
|---|---|---|
|RedisService.del(String)|30,12|35,19|
|RedisService.del(List<String>)|35,9|40,16|
|ISysMenuService.selectMenuList(Long)|21,25|62,25|
|ISysMenuService.selectMenuList(SysMenu,Long)|30,25|74,25|

Hosted 旧入口和共享入口各 8/8 方向精确，0 错连、0 候选、0 漏查，关系页仍 Partial。两入口测同一批样本。共享每对文件两次解析，显式预算峰值分别 8033098 和 8021122 B。CLI implementation 正向 4/4。

另以临时小目录验证 RuoYi 四个 Java 源文件、SysMenuMapper.xml 和 ruoyi-system 的 pom.xml。Controller 只作为额外输入，未复现全 Maven 模块图。SysMenuMapper (19,25) 与 XML (35,16) 双向、服务 (80,34) 至 Mapper (19,25)、服务 (64,15) 至 (74,25) 共 4/4 精确，最后一题基线为单个 inferred。持久化 CLI 四次独立进程解析数 4/0/0/0，命中 0/4/4/4。

## 路由

沿用 [持久化测量流程](persisted-facts.md)，Debug 共享入口，275 个 Java 文件，每轮与旧 146 条完整结果逐项核对，仅忽略 revision。首查、热查、修改均不含读盘和 attach，单位 ms。修改仅改变内存中的 GET /system/user/list 为 /system/user/probe-list。

|模式|读盘|attach|首次|热查|单改|
|---|---|---|---|---|---|
|内存|67.6/51.0/48.7|2.589/2.832/2.616|142.050/136.142/138.396|11.847/11.741/11.060|24.773/24.918/22.578|
|空库|56.4/50.1/51.9|19.308/15.499/18.205|203.278/215.077/215.469|11.300/11.327/11.894|留给重开|
|重开|53.2/49.7/50.7|11.475/10.590/63.099|15.107/15.323/14.255|11.356/11.488/11.877|27.573/30.409/29.040|

三组最大进程峰值工作集 12234752/14000128/13770752 B。Core 显式预留峰值 36421128/36945416/36945416 B，最终归零。数据库 516096 B，重开命中 26、解析 0，单改解析和写入各 1。

同期重跑基线内存首查 123.2/127.2/133.1，空库 204.0/195.8/200.6，重开 15.8/16.4/17.6。结果生成从 2.08–2.65 降至 0.08–0.17，但冷查询整体没有提速。候选空库 JavaProvider::routes → with_engine → Shared::read → Session::view/facts 用时 191–203，其中树解析 45–47、Unit 提取 48–50、声明 6–8、编码 15–16。外层路由解码 0.94–1.26。重开 view/facts 3.70–3.91、解码 0.41–0.43。路径不调用 Hosted 关系求解，不能将 Unit 时间视为关系绑定。新增测试计时点可单独观察 links。

Core 调用包含查找、提取回调及写入。空库比内存的额外成本不能全部归为 SQLite。若继续优化，建议 Core 先提供只读测试计时，区分查找、写事务与同步耗时。保持取消、撤权和正常退出保证。未引入批写假设、预热或第二套长期缓存。Debug 首次仍超过 100 ms，本轮没有候选 Release 性能、Desktop 进程树或 UI 延迟数据。
