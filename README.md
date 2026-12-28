# hyper-java-lsp

Rust 实现的离线 Java 导航服务，提供 `hyper_java_lsp` 库和 `hyper-java-lsp` 可执行程序。当前版本 0.1.4，MIT，禁止 Cargo 发布。详见[共享事实与可选持久化](docs/persisted-facts.md)与[泛型、重载及路由回执](docs/java-candidate-validation.md)。

## 构建和验证

使用 Rust 2024、Cargo 和可编译 Tree-sitter Java 的 C 工具链。首次构建需准备锁文件中的依赖，可在允许联网的构建机运行 `cargo fetch --locked`。分析期间无需网络、JDK 或 Maven。

~~~sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo test --workspace --locked --offline
cargo build --release --locked --offline --lib --bins --examples
cargo run --release --locked --offline -- --version
cargo run --release --locked --offline -- index --root tests/sample --json
cargo run --release --locked --offline -- --stdio
~~~

`index` 输出 Java 文件数，索引只在当前进程存活。CLI 每次从指定根重新构建，根与请求文件须由调用者授权。扫描 Java、XML 及 application 系列 YAML/properties，跳过符号链接、构建和依赖目录；单文件上限 2 MiB，扫描输入合计上限 16 MiB。请勿将不受信任的客户端直接连接到具有任意文件权限的进程。

独立 stdio 初始化仍沿用上述扫描规则。对已跟踪文件，didSave 按 64 KiB 块读回磁盘并重新打开核对，不再按 2 MiB 截断或跳过。块大小只限制读缓冲，解析仍需完整 UTF-8 快照和语法树。Tree-sitter 使用 32 位字节偏移。未改变 JSON-RPC 的 4 MiB 输入帧限制。Windows 读取前验证已打开句柄的规范路径。若保存内容不可读、已变化或不是 UTF-8，旧文件可能参与跨文件继承推断；在收到该文件完整保存或有效草稿之前，此独立 stdio 会话的导航返回 ContentModified（-32801）。关闭草稿不会解除失败基线的保护。此规则不影响编辑器保存操作或嵌入式 H1。

### 可复制的查询（PowerShell 7）

~~~powershell
$r = (Get-Content docs/fixtures.json -Raw | ConvertFrom-Json).request
$r.document.uri = ([uri](Resolve-Path tests/sample/app/src/main/java/Caller.java).Path).AbsoluteUri
$r | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8 target/request.json
./target/release/hyper-java-lsp query --root tests/sample --request target/request.json --json
~~~

预期 `Api.java` 第 0 行 UTF-16 区间 [21,24)。改用 `implementation` 可定位 `Service.java` 的 [43,46)。[进程测试](tests/process.rs)使用相同样例。stdio 要求本地 file 根 URI，支持完整文档同步及定义、实现和引用。日志和参数错误写入 stderr。

### 库和交接

嵌入优先使用 [JavaProvider](src/adapter/hosted.rs)。宿主传入已授权的工作区及共享服务，使用 Core 的 Request 和 Cancellation。完整可执行示例见 [tests/core_host.rs](tests/core_host.rs)，运行 `cargo test --locked --offline --test core_host`。

~~~rust
use hyper_java_lsp::JavaProvider;
use hyper_lsp_core::{Cancellation, HostServices, LanguageProvider, Request, collect};
use std::sync::Arc;

fn navigate(host: Arc<dyn HostServices>, request: &Request)
    -> hyper_lsp_core::Result<hyper_lsp_core::Page>
{
    let java = JavaProvider::new("W1", host);
    let handle = java.attach("W1", serde_json::Value::Null, 32_000_000)?;
    let page = collect(&java, &handle, request, &Cancellation::default());
    java.release(&handle, None, "done");
    Ok(page)
}
~~~

实际应用复用同一实例和句柄。用 `java.apply` 提交已授权编辑，用 `java.routes` 返回 Core Route 列表。独立 CLI、stdio 和旧调用者继续使用下列兼容接口。

参见 [tests/navigation.rs](tests/navigation.rs) 与 [examples/measure.rs](examples/measure.rs)。在授权根内提供相对路径和 UTF-8 内容，`create_provider` 接收内存 JSON，`from_sources` 逐文件消费迭代器。基础版本为 1，`change`、`confirm_saved`、`close` 分别管理会话编辑、宿主确认后的保存、撤销覆盖。查询可传原子取消令牌和扫描条目上限。分页默认 50，最多 200。

| 能力 | 当前边界 |
|---|---|
| Java | 类、接口、record、枚举、嵌套类型、构造器、字段与方法。显式导入、静态导入、装拆箱、泛型容器和链式调用的静态子集 |
| H1 | 定义、继承与实现、调用引用、字段类型、方法悬停、文档与工作区符号、路由均为子集 |
| Maven | 本地模块、父属性、BOM 作用域与 main/test 可见性 |
| 框架 | Spring 路由、注入候选和配置键，Lombok 访问器、Builder、Slf4j，MyBatis 语句双向定位、片段、属性与 resultMap 类型悬停 |
| 降级 | 未知操作 unsupported，过期 stale，取消 cancelled，查询预算不足 budgetExceeded，部分静态歧义 partial。标准客户端仅接收 exact 位置 |

H1 仍为草案。Cargo.toml 与 Cargo.lock 锁定 [Core SHA](docs/CORE_REVISION)，默认关闭 Core 的可选功能。兼容 JSON 接口与共享宿主复用 Java 语义实现。依赖版本与许可见[清单](docs/licenses.md)，本项目采用 [MIT](LICENSE)。

## 独立验证

默认构建不引入归档解压依赖。宿主需要为一次定义、类型定义或悬停查询提供显式授权源码条目时，使用 `--features sources-jar`，用法见 [tests/sources.rs](tests/sources.rs)。此入口只消费调用者提供的字节。每页均须由宿主重新确认授权并提供归档。仅搜索一个外部条目时，命中也只返回 partial / inferred，不能证明完整类路径。续页绑定条目 URI 和源码内容，游标不能代替授权，也不能与 query_with_dependency 混用。

~~~sh
cargo test --workspace --locked --offline --all-features
cargo run --release --locked --offline --example real -- target/real/mall-dcaa93b3150352e5044708d7211b5bed0af4509f mall
cargo run --release --locked --offline --example real -- target/real/RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981 ruoyi
~~~

[准备固定样本](docs/real-handoff.md)后运行。预期数据在 [tests/real.json](tests/real.json)，共享宿主实测在 [docs/core-measurements.json](docs/core-measurements.json)，独立模式基线在 [docs/real-measurements.json](docs/real-measurements.json)。默认 CI 运行离线小型夹具，真实工程另行获取。首轮合成基准保留在[历史回执](docs/handoff.md)中。

[Java G0 单查询复验、47 题直达分类与 Desktop G1 接入](docs/query-coverage.md)

[Q68–70 嵌入接口与本地 Core 依赖准备](docs/hosted.md)。首次构建请运行 cargo fetch --locked。

[独立 GitHub Release、构建复现与校验](docs/release.md)

### Java editor.v1 首批源代码能力

锁定 Core 6b9d646ab812585ccf73ab273484b62bfbf13b39。对同一个 JavaFacts::provider(session) 调用 attach 后，将返回的 Handle、同会话 ID、宿主代次回调和 Some(&provider) 交给 editor::Editor::new。保留绑定跨页使用，返回补丁前检查 revalidate 和宿主当前授权、版本及选区。示例见 tests/editor.rs。

支持显式源码成员补全、调用参数签名及嵌套、多行实参位置、唯一声明悬停、逐参数互不兼容的常见 Java 最终引用类型诊断和用户选择的字符串转换建议。仅对简单标识符提供转换，null 会转为字符串 "null"。Java 不直接写文件。未完成的成员访问使用临时语法探测。宿主尚未提供完整清单时，当前可见源文件不能代表项目完整覆盖。此阶段返回 Partial，不应将空列表解释为零问题。对可见源码中的顶层类型提供补全和同文档导入，名称冲突时使用全限定名。对具有唯一可见直接父类的自身调用，支持 public 和 protected 方法的悬停及签名提示。子类同名声明优先，未证明的继承重载不作诊断。Java 私有提取版本 9 会重建旧事实。外部依赖、继承重载、复杂表达式仍需后续覆盖。

### C2 授权工作区

Desktop 在同步会话和授权快照后调用 `let p = java_facts.provider_with_files(session.clone(), files.clone());`，再调用 `p.attach(workspace, serde_json::Value::Null, working_bytes)?`。H1、Hosted 和 Editor 共用此绑定。files 实现 Core WorkspaceFiles，按 URI 严格递增枚举，限制 read 的授权范围，快照过期时 current 返回 false。跨页保持绑定，编辑或撤权后通过 Runtime 同步并重新绑定。普通 new 和 provider 仍只适用于驻留输入。

Mapper XML 的 H1 悬停返回原 XML 标识符的 UTF-16 范围。对 `resultMap` 的短类型名只采用可见 Mapper 方法的返回类型候选，保持 `Partial` 和 `Inferred`，同名候选按限定名区分。未能证明候选时不按文件名猜测。类声明摘要只展示已有事实中的类名、可确认的 public 修饰符、直接父类及限定名。

宿主用同一 Runtime 的 `JavaFacts::analysis()` 建立 Java v11 视图，用 `JavaFacts::mapper_analysis()` 建立已授权非 POM XML 的 java-mybatis v1 视图。两种视图可按 Core 批次一起提交。释放前丢弃输入和视图的外部引用。后台进度分别记录 Java、非 POM XML、其他配置，非 Mapper XML 的空事实也只表示已检查此输入。仅当本批全部成功且确认持久化时才计入持久就绪，不能用释放字节数、内存命中或文件总数推算。草稿不入库。清单查询重验授权，跨文件别名和模块可见性按当前快照计算。POM 和应用配置不属于此 XML 分区。

清单遍历失败直接报错。已绑定清单通过 Core file_facts 再授权并校验正文摘要，使用 persistent 特性和 Runtime::open_cached 可复用 facts_batch 写入的事实，不用 Saved 改写会话。草稿走会话内存。整份编码超额时重新申请工作及源码租约，按授权正文计算所需部分，租约不足仍返回错误。跨文件 H1 单次请求仍保留解码后的语义单元，无持久缓存时翻页可能重新解析。资源验收需另测 Desktop 进程树。复验用 `cargo test --locked --test manifest`。

### 手动块缩进

通过 editor.v1 的 Action::Format 传入 style 为 `default` 和当前换行符。返回 Partial，仅处理 Java 类、接口和语句块等直接子节点的行首缩进，默认四空格。保留现有换行和文本块内部内容。选区必须包含被替换的整段缩进。未知样式和语法错误返回 Unsupported。宿主先 revalidate，再用 apply_edits 校验原文，一次应用同文档变更。宿主将允许读取的祖先 .editorconfig 纳入清单，配置变化后重绑快照。支持 root、通用或 Java 后缀和文件名规则、indent_style、indent_size（1–256 空格）、tab_width 和 unset。混合宽度或无法确定的缩进匹配返回 Unsupported。暂不执行项目格式化工具或自动换行。

### 只读依赖与 E1 对接

已授权工作区内的模块沿用 `provider_with_files`、`visit_files` 和 `file_facts`。宿主提供带版本的 POM 和源码，Java 解析依赖可见性。支持嵌套具体类型的成员提示和 Map 取值链。通配符等未证明的类型保留 Partial。

外部源码需要 E1 单独授权。建议宿主按会话和授权代次提供模块、已选 Maven 坐标或 JDK 模块、全限定类型名到只读源码条目 URI 与内容版本的映射。查询只读取命中的条目，取消、撤权或版本变化后拒绝旧跳转。源码条目必须能由宿主重新校验并只读打开。不能把外部文件冒充可编辑工作区文件。

当前 Core 会话未提供上述外部清单及带版本的依赖读取。旧版可选 `sources-jar` 仅处理调用方显式提供的单次归档内容。合成测试使用工作区内的模块和 Java 声明，不代表已安装 JDK 或已接通外部仓库。语言库不扫描全局缓存、不执行 Maven。

可用独立库入口 `Provider::query_with_dependency(request, host, uri, cancel, limit)` 对宿主已选定的单个 UTF-8 源码条目查询定义、类型定义或悬停信息。仅本地结果为空且不完整时调用 `HostServices::read_dependency`，结果保留 Partial。宿主必须绑定同一工作区、会话和授权域，提供可信 URI，不能从请求或项目拼装路径。仅 revision 相同无法证明授权域一致。续页会重新检查授权和内容，宿主在打开目标前仍须重新校验。单条目最多 2 MiB，租约只计输入正文，解析临时内存另计。此入口不更改 editor.v1，也不代表 Desktop 已安装外部依赖。

### 大型 Java 事实

`JavaFacts::install` 使用 Core 的 `install_elastic`。宿主指定的 `working_bytes` 是分析临时租约，仍需为所有活跃批次的编码结果留出独立预算。Java 私有事实版本 10 新增显式限定泛型声明的位置、遮蔽标记及这些文件中的通配导入范围，沿用原分段布局。版本 11 补回旧缓存遗漏的超长声明及其成员，旧版本按需重建。仅对超过 4096 字节的完整标识使用稳定的 FNV-1a 128 位短标识，以限制子节点重复携带的父标识长度。名称、范围、签名完整保留，同一文件内标识冲突仍报告 Partial。先计数再按偏移直接写入共享输出，避免保留第二份完整字节数组。重开使用原有摘要、版本和权限校验。持久化仍需单个连续缓冲区及足够磁盘额度。宿主若批量租约不足，应释放已持有的结果并缩小批次重试，不能漏掉文件。

Windows 定向验证可运行 `cargo test --locked --offline -j1 --all-features --test manifest dense_durable_structure -- --nocapture`。测试覆盖 3,001 个声明、每页 200 项、冷写、正常重开、尾部修改和撤权。显式租约不包含 Tree-sitter 内部堆、SQLite 及进程开销。工作区未绑定清单时旧路径仍按源码大小估算驻留费用。

显式接收者的补全、悬停和签名提示可沿唯一可见的源码父类链查找 public 实例方法。具体泛型实参逐层替换，同签名优先子类，重载保留不同参数列表。遇到不可证明的覆盖方法、通配符、缺失父类或冲突时保留 Partial。此路径按层检查可见文件，不在会话中保留实例化类型。匿名类的自身调用、接口默认方法、复杂类型约束和完整重载推断仍有限制。

当接收者的源码接口只有一个直接父接口，或类没有显式父类且只实现一个接口时，编辑器沿这条链解析公开的实例方法，包括 default 方法。泛型参数按声明逐层绑定，子类型同签名覆盖优先。多个父接口、外部源码缺失或不确定的约束继续返回 Partial，不根据短名称选取父类型。

[Q106 J1/J2 验收矩阵](docs/j1-j2-matrix.md) 区分真实工程历史实测、公开夹具与待复验项。编辑器参数诊断支持唯一可见的直接泛型成员中由类或接口类型变量直接声明的参数。仅当实际类型和替换后的目标类型均为可证明不兼容的常见最终引用类型时才提示。重载、继承、受限类型参数或证据不足时保留 Partial。

### 持久候选与直接方法导航

Windows 启用 `persistent` 时，宿主在授权的保存批次中为 Java 和非 POM XML 分别调用对应分析器。Core 将候选键与原 v11 / Mapper v1 事实在同一事务写入。配置标识增加 direct1，旧配置按需重建，无需清库。

```rust,ignore
let mut provider = facts.provider_with_files(session.clone(), files);
let accelerated = provider.prepare_navigation(session_id, &cancel)?;
let handle = provider.attach(workspace, serde_json::Value::Null, working_bytes)?;
```

在宿主完成授权清单、每文件内容摘要与监听代次校准之后调用一次，再共享 Provider。返回 false 时仍走完整授权求解。返回错误不可标为就绪。缺少可信代次、旧宿主或未准备时不缩小范围。变更先更新受影响的保存事实，再重新绑定。遇到 Stale 丢弃旧结果并重新校准。撤权、取消和监听失联不得沿用旧凭据。

直接方法（包括带参重载，引用从声明发起）的定义、实现、引用可使用候选。两类凭据分别核验，未证明的文件和草稿始终保留，所有命中仍需按现有解析器确认。其余请求继续完整求解。准备时两类范围分别遍历清单，热查询无需重建范围。运行 `cargo test --locked --features persistent --test persistent navigation::` 验证。

Hosted 关系查询沿用同一份准备凭据。Java 提取配置切换到 `direct3`（记录类型参数与导入遮蔽，防止错误的子类型匹配），旧分区不能证明新键覆盖，首次索引需重建 Java 分区，v11 载荷和 Mapper 配置不变。按类型名取出可能的子类，再补齐祖先、签名、边界和同名遮蔽证据。简单名仅用于选文件，仍由原关系求解器核对完整类型并报告 Partial。未准备时完整遍历，凭据失效返回 Stale。
