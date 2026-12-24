# Java 二期 · Windows x64 本地交付

代码 acdff0cdc8f8e6449569c2797c3c14cc61fb7139，基线 408a6c3e261f271565de7efbf9d65b5793b6f03f。最终 SDK 64d3ee84c6891f454077a622d8148971106ce01d，Cargo.toml、Cargo.lock、docs/CORE_REVISION 一致。仅本地，不改 v0.1.0 标签。Core 未推送时须从本地已验证 Core Git 对象导入该精确提交。本机仅向已有 Cargo 对应 Git 数据库 fetch --no-tags 本地只读源的精确 SHA，再离线解析锁文件。无机器路径、全局 Git 改写或 Cargo patch。新环境先由协调方提供相同 SHA；cargo tree --locked --offline -i hyper-lsp-core 本次仅一份。

## 接入与所有权

[公开入口测试](../tests/shared_java.rs) 使用真实 JavaProvider。宿主每授权域、根、Worktree 建一个 Runtime，共用预算，每个运行时只安装一次 Java。每个活动会话复用自己的连接和 Provider。下面的额度仅用于小样本。

~~~rust
use hyper_java_lsp::JavaFacts;
use hyper_lsp_core::{Budget, LanguageProvider, shared::Runtime};
use std::sync::Arc;

let rt = Runtime::new("W", "file:///fixture/", Arc::new(Budget::new(16_000_000)))?;
let java = JavaFacts::install(&rt, 4_000_000)?;
let session = rt.session("A")?;
let provider = java.provider(session.clone());
let handle = provider.attach("W", serde_json::Value::Null, 4_000_000)?;
~~~

可信调用者通过 rt.apply 输入 Saved/Edit/Close/Deleted；仅已知外部依赖影响用 rt.invalidate(java.analysis(), &[consumer_uri])。查询使用 attach 返回的受限句柄、实际会话 ID、handle.revision()、当前文档版本、collect 或 Hosted。Runtime 的 Session 只读，不向其发送旧 apply/submit。无需 Java 维护另一份草稿清单。关闭附加后释放句柄、Provider 及连接；只调用 release(None) 但仍持有连接引用时 Core 事实租约可以继续存在。仍须在最终交付时核对当前请求、会话和代次。

[JavaFacts](../src/adapter/hosted/shared.rs) 以 java / 编码 1 / tree-sitter-java 0.23.5 / null 配置注册。计数器在真实 Parser::parse 前递增。一次未命中建立一棵树，分别遍历提取普通 Unit 和 Hosted File，树随后释放。Java 私有内存编码以 4 字节边界分开两段 JSON。只解码所需段，重新绑定当前文档版本。H1 仍返回名称选区，完整范围和签名由 structure 返回。无新协议字段。输出有界，单文件最大 512 KiB，工作量预估 65536 + 32 × 源字节，编码限额为工作量租约的一半，超限拒绝。第三方堆分配不是硬限额。

[共享 H1](../src/adapter/hosted.rs) 的 documentSymbol 只读取目标，不枚举其他文件。普通导航与路由使用同一 Java 提取结果，解码后的 engine 在请求结束释放。只有旧构造路径保留 Cached。共享 [structure/relations](../src/adapter/hosted/views.rs) 复用声明段。关系仍逐页枚举、校验、解码和绑定，Partial 原因保留。普通跨文件查询仍枚举并复核输入；POM、Mapper XML 和配置在共享模式按请求重建。未统一跨文件求解、持久化、重启复用、外部源码读取或旧 submit。运行时当前持有已输入的基础文本；未证明大工作区的内存上限。旧 JavaProvider::new、独立库和 CLI 继续可用。

## 失败与验证

- 初始 JavaFacts 未定义，公共入口测试编译失败。实现后 S1 documentSymbol + S2 structure 同一保存文件仅解析 1 次，旁边的无关文件未解析；并发两入口也为 1 次。
- A、B 同版本不同草稿和 C 基础合计 3 次；关闭 A 后仍 3 次。双文件初读 2 次，同内容保存仍 2，修改另一文件后 3，仅失效 Java 指定消费者后 4，另一 provider 的 Arc 身份不变。
- 删除临时清单后，7507a5b 上 A 新建 OnlyDraftA 的 workspaceSymbol 实际为空。仅切至 64d3ee84，同一用例通过。A 新建时 B、C 均不可见；B 在同 URI 写不同内容后独立可见；保存后 C 见基础，关闭 A 回到基础，删除后 B 保留草稿直到关闭。跨会话读取与越权写入被拒绝。Java 临时清单回调已删除，旧 MemoryHost 兼容路径维持原样。
- 保存或显式失效后的旧 Hosted 页拒绝，取消和小预算不启动解析。未知实参保留列 20、37 两个 inferred 候选，删除依赖后 Partial 空集。普通定义和 Spring 路由共享提取。泛型、多级继承、边界、协变和嵌套遮蔽同时比较新旧关系及人工断言。Maven、MyBatis、旧接口和进程回归通过，未声称完整框架语义已迁入 Core。

~~~sh
cargo fmt --all -- --check
cargo clippy -j1 --offline --locked --test shared_java --test hosted --test core_host --test navigation --test query_coverage --test semantics --test process -- -D warnings
cargo test -j1 --offline --locked --test shared_java --test hosted --test core_host --test navigation --test query_coverage --test semantics --test process -- --test-threads=1
python scripts/hosted-memory.py
~~~

最终锁定版 fmt、Clippy 通过；常规 86 项通过，另两个 ignored 测试由脚本各启动三次且通过。MSVC 提示创建导入库。未跑全特性、全仓压力、远端 CI、Desktop 或发布。

## 真实小样本实测

[沿用四文件、SHA 和人工区间](hosted-relations.md)，每工程两个文件：[real_pairs 和 shared_pairs](../tests/hosted.rs) 均检查结构、关系及 H1 documentSymbol。mall 两个 deleteBrand 重载，RuoYi 两个角色服务方法，共 4 对、8/8 方向唯一 exact、错关联 0、漏查 0、额外候选 0。重复运行不增加样本数。共享路径每工程完整执行仅解析 2 次。没有测全工程召回率。

同一 Windows debug 测试二进制，单线程，按旧、新交替各三次新进程。每个数组为同一工程四个方向的 structure + relations 耗时（微秒，含局部断言），每方向随后再查 H1，H1 不计入耗时。首项为新建 Provider 后首查，非清 OS 缓存；后三项是不同方向、共享同一文件集。首查中位数取 3 个值，其余取 9 个值。

|工程与路径|三轮原始微秒|首查中位 ms|后续中位 ms|
|---|---|---:|---:|
|mall 旧|[[6021,10073,5933,7332],[6044,7801,5537,7771],[6786,7963,5556,8208]]|6.044|7.771|
|mall 共享|[[14908,1573,1488,1415],[13759,687,1468,1137],[14418,1439,1511,1511]]|14.418|1.468|
|RuoYi 旧|[[10609,17091,10661,17870],[11414,15386,11972,16983],[11501,17711,10857,15881]]|11.414|15.881|
|RuoYi 共享|[[24992,1416,2856,3982],[25418,2834,2624,3215],[25781,2602,2657,2891]]|25.418|2.834|

Windows GetProcessMemoryInfo PeakWorkingSetSize 字节，含测试进程、共享页和两个工程的顺序执行，排除 Cargo/Python。旧路径 9129984、9146368、9084928；共享 9523200、9490432、9519104。最大值相差 +376832 B。独立 Core 显式租约峰值 mall 8010216、RuoYi 8021188 B，查询结束持有 4030928、4066056 B，含 4000000 B 附加预留；拒绝 0，释放所有连接后为 0。与 Desktop 私有工作集增量 100 MB 门禁口径不同。

首查同时提取两组事实并编码，测得首查较慢、峰值较高。下一步应先量化编码和重复解码开销，再评审紧凑编码、按候选读和跨库失效语义。保持可选入口，不默认替换旧调用，不承诺磁盘命中。
