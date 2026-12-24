# Java 接入 Core 的交接回执

Hok1/hyper-java-lsp，main，0.1.0，受测代码与输入清单提交 `d89f454960de94c69fd1c48e1b93d4397b2b1a16`。[Core 代码](https://github.com/Hok1/hyper-lsp-core/tree/c3364269ae39f4f2d31e91491e23af947de7364d)固定为 `c3364269ae39f4f2d31e91491e23af947de7364d`，default-features = false，Cargo.lock 同步。Core 文档交接版本 eb204225ba5fc5b63e8179efd303b0f6068b2da5。H1 仍为草案，无公共协议修改。

## 接入方式

- 宿主为一个授权工作区创建一个 [JavaProvider](../src/adapter/hosted.rs)，构造参数为工作区 ID 与 Arc<dyn HostServices>。用 LanguageProvider::attach 传同一 ID、JSON null 和租约字节。相同实例与相同额度的重复附加共享一次 reserve 和一份缓存。不同额度在仍有使用者时返回 Conflict。释放最后一个句柄或丢弃最后一个句柄后归还租约。会话退出时明确调用 release(Some(session))，宿主保留其他使用者的基础数据。
- 导航使用 Core Request、Cancellation、collect、Delivery 和 Page。悬停明文走 Item.detail。JavaProvider::routes 返回 Vec<Route> 供 Core serve_with_routes 回调使用，分页由调用方负责。通过普通 LanguageProvider::query 请求 routes 返回 Unsupported。无跨语言合并。
- 共享模式不另建文件监听、线程池或数据库。按 Core 会话快照解析，变更后复用同 URI 同内容的提取记录，逐文件丢弃语法树。只保留一个活动快照，切换快照时游标保守失效。查询前后重新核对文件版本和内容。缓存互斥期间并发查询会等待，取消在获锁、文件边界和候选扫描时生效。
- [原 Provider](../src/adapter.rs) 继续服务旧 create_provider、from_sources、CLI、stdio 和可选 sources-jar。共享模式仍通过内部 JSON 调用同一 Java 解析查询逻辑，跨库边界只用 Core 类型。独立进程未迁移至 Core 的 cli feature。Core SQLite、持久化提交、调度、外部依赖读取仍未联调。

## 可复现证据

[宿主集成测试](../tests/core_host.rs)含 Core conformance::check_definition、共享租约、独立会话、重命名、取消和目标变更竞态、无效请求、游标、路由及悬停。真实工程准备方法见[上一轮](real-handoff.md)。Windows x64 MSVC，i5-12500H，系统 10.0.26300，rustc/cargo 1.97.1，Clippy 0.1.97，rustfmt 1.9.0。依赖已在 Cargo 本地缓存。

~~~powershell
cargo tree -i hyper-lsp-core --locked --offline
cargo fmt --all -- --check
foreach ($mode in '--no-default-features','--all-features') {
  cargo clippy --workspace --offline --locked --all-targets $mode -- -D warnings
  cargo test --offline --locked --workspace $mode -q
}
cargo build --release --locked --offline --lib --bins --examples
./scripts/real.ps1
./scripts/worktrees.ps1
~~~

上述命令通过。最小配置 64 项，全功能 65 项，其中宿主 10、导航 24、进程 9、语义 21，sources-jar 另 1 项。单元和文档测试各 0 项。默认 release Windows exe 1,566,208 字节。MSVC 创建导入库时 rustc 有 linker_messages 提示。未运行其他平台或远程 CI。

[实测程序](../examples/real.rs)走真实 MemoryHost + JavaProvider。每个工程三次独立进程，每点十次，固定 [47 个输入与期望](../tests/real.json)。对比[独立模式](real-measurements.json)、[首次接入](core-before.json)和[最终结果](core-measurements.json)，六组相应 rows 完整相等，包含目标 URI、UTF-16 范围、置信度、路由和顺序。mall dcaa93b3 共 23 题，RuoYi-Vue e7e15506 共 24 题。定义 27/27 直达，实现 13/13，引用 5 组排除声明，命中 6/6，额外目标 0。路由 2 组，其中 mall 的两个 Controller 均保留。样本内无误跳、漏查、无结果、仅推断命中或错误候选。未据此外推全项目正确率。Core 会话覆盖验证 22/17 行，另以独立 CLI 复测 [Worktree 17/22/17](worktrees.json)。

| 三轮指标 | mall | RuoYi-Vue |
|---|---|---|
| 输入文件数 | 648 | 297 |
| 读取、建宿主和首次索引 ms | 911.396 / 762.165 / 704.383 | 211.357 / 229.824 / 232.791 |
| 定义 P95 ms | 5.142 / 4.592 / 4.548 | 1.525 / 1.558 / 2.928 |
| 实现 P95 ms | 6.228 / 5.291 / 5.091 | 2.381 / 2.155 / 3.924 |
| 引用 P95 ms | 5.396 / 5.012 / 4.895 | 1.527 / 1.506 / 1.436 |
| 路由 P95 ms | 1.846 / 1.091 / 1.223 | 0.611 / 0.513 / 0.633 |
| 私有工作集采样峰值 MB | 19.202 / 19.317 / 19.194 | 6.754 / 6.885 / 6.746 |

首次索引从枚举后开始，含源码读取、附加及一次无命中符号查询，未清操作系统缓存。P95 按操作取最近秩，含宿主快照校验与结果转换。PrivateWorkingSetSize 含 Rust 驱动、Core 基础文本和 Java 索引，排除 PowerShell。1 MB = 1,000,000 字节，等待 12 ms，最大实测间距 30 ms，短峰可能漏采。首次接入 mall 峰值 22.680 MB，文件内共享限定名、32 位坐标与紧凑参数数组后为 19.317 MB。每轮预留 32 MB，并验证释放后能重新预留全部额度。预留是逻辑额度，Java 输入估算为 64 KiB 加每个文件 1024 字节和源码长度的 6 倍，无法强制约束第三方分配器。没有证明只授予 20 MB 即可运行 mall。未验证 Desktop 整树基线、100 MB 组合压力、长期残留、安装包和热重启。

## 需 Core 协调的接口问题

1. HostServices::list() 无 session 参数，MemoryHost 仅列举基础文件。仅在另一个句柄新建且尚未保存的目标无法由 Java 枚举。现有兼容补充当前请求 URI 和本 Java 句柄组 apply 过的会话 URI。建议增加会话可见文件枚举，复现方式为直接在根宿主 Edit 新 URI 后，从另一个已有文档查询其定义。
2. MemoryHost 的 Edit、Close 不推进磁盘 revision，订阅也没有覆盖层事件。Delivery 校验请求文档版本，但结果目标仅核对 revision。Java 目前逐文件二次比对，仍无法原子封闭最后一次读取到交付之间的外部编辑。建议提供会话级快照代次与交付校验，或不可变会话快照句柄。缺少这项能力使空闲热查询也随文件总量增长。
3. Handle 不带语言私有状态，当前以受限 HostServices 包装句柄跟踪每次附加与释放。Page.items 为 Vec<Item>，路由按现有独立回调交付，调用者需使用相应入口。以上为本地适配说明，未向 Core 提交修改。
