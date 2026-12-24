# Java G0 复验与 Desktop G1 接入

Windows MSVC 本地复验。Java 0.1.0 代码 `10b199beca6341ffd4557bb4c173aaa3dca1bff1`，Core 0.1.0 固定 `c3364269ae39f4f2d31e91491e23af947de7364d`，default-features = false，无 Core features。Java 默认无特性，可选 sources-jar 启用 zip。Cargo.lock Git blob `ef1b579eaf404dca9e4b9868e67a0686b0cdc99c`，与上轮一致。H1 仍为草案，未改接口。公共辅助样例复制到 tests/support，仅供测试。

## 单查询完整性

[四个测试](../tests/query_coverage.rs) 使用真实 Core 和 MemoryHost。无关文件缺依赖时 Caller 的定义仍严格直达 Api。移除 Api 后返回 partial 空集。同名静态导入竞争时，交换顺序均仅给出一个推断候选。未知参数匹配两个重载时保留两个推断候选。搜索范围含语法缺口时引用和工作区符号保留已确认项并给出 partial 原因，同快照局部定义仍可直达。

## 真实工程

[逐题结果](query-coverage.json) 与[前三轮](core-measurements.json)的 case、items、outcome 逐项一致。每工程复跑一次，重复请求不增加题数。coreDirect 为真实 Page::direct 判定，路由无 Page 记 null。仅诊断样例记录该字段。

|工程|定义直达|实现直达|引用单项 / 多项|路由单项 / 多项|
|---|---:|---:|---:|---:|
|mall|10|9|3 / 0|0 / 1|
|RuoYi-Vue|17|4|1 / 1|1 / 0|

47/47 符合标注，定义与实现 40/40 可自动跳转，歧义候选题 0。45 个 Page 中 44 个满足 direct，引用始终按列表展示。两组多目标均为预期集合。该样本无法估算全工程准确率。本轮未重测内存，上轮峰值和限制见[接入回执](core-handoff.md)。

## G0 实测

Release 四入口均通过。`--version` 输出 hyper-java-lsp 0.1.0，`index --root tests/sample --json` 返回 3 个文件。`query --root tests/sample --request request.json --json` 和 `--stdio` 均返回唯一 Api.java，UTF-16 [0:21,0:24)。请求由 [process](../tests/process.rs) 按本机绝对 URI 构造。CLI 为 ok、完整、exact、无后页。独立库、共享宿主、CLI、stdio 的夹具目标一致。47 题分类来自共享宿主。

以下命令通过，默认 68 项，全特性 69 项，Release 进程 9 项。Release 链接器有 MSVC 导入库提示。未复验其他平台。

```sh
cargo fmt --all -- --check
cargo test --workspace --locked --offline -q
cargo test --workspace --locked --offline --all-features -q
cargo test --release --locked --offline --test process -q
cargo clippy --workspace --offline --locked --all-features --all-targets -- -D warnings
cargo clippy --workspace --offline --locked --no-default-features --all-targets -- -D warnings
cargo build --locked --offline --release --example real --bin hyper-java-lsp
target/release/examples/real target/real/mall-dcaa93b3150352e5044708d7211b5bed0af4509f mall
target/release/examples/real target/real/RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981 ruoyi
```

## Desktop G1

宿主传入已授权的 Arc<dyn HostServices>，每工作区复用一个实例和句柄。以下为调用片段，完整测试见 [core_host](../tests/core_host.rs)。

```rust
use hyper_java_lsp::JavaProvider;
use hyper_lsp_core::{LanguageProvider, collect};

let java = JavaProvider::new("W1", host);
let handle = java.attach("W1", serde_json::Value::Null, 32_000_000)?;
let page = collect(&java, &handle, &request, &cancel);
let target = page.direct(&request);
```

请求使用对应工作区、会话、独立请求 ID、绝对 URI、UTF-16、当前快照版本和 revision，首次游标为空。变更走同一句柄 apply。只在定义或实现请求仍有效且 target 有值时自动跳转。取消和过期结果丢弃，partial 展示原因和候选。路由走 java.routes。关闭会话调用 java.release(&handle, Some(session), "close")，退出工作区传 None。

租约 32 MB 为逻辑额度。Core 会话枚举与快照代次仍待补齐，详见上轮回执。Desktop 端到端联调及多仓冻结尚未验证。

### G1 自动直达前必须验证的两项宿主保护

依据 Core 决策 030d4eb，以下为 Desktop 准入要求，尚未在 Desktop 验收。

1. 会话清单覆盖 attach 前和其他句柄新建的未保存 B。S1 的 A 可找到 B，S2 不可见。验证磁盘删除仍保留草稿、关闭后恢复基础视图。宿主按会话补齐 Edit/Close 或提供受限视图。仅 list 无法证明枚举完整，缺失时标记不完整并禁用相关直达。
2. 查询 A 完成后、UI 提交前编辑目标 B，即使 A 版本与磁盘 revision 未变化也要拒绝旧页。编辑、关闭重开、配置和根切换统一登记代次，在同一提交序列核对根、会话、请求和代次。变化时丢页、清游标并重查。仅 Delivery.finish 与 Page::direct 不足以保护此竞态。无法覆盖所有写入源时禁用该路径自动直达。
