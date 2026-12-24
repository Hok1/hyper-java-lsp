# Java 首轮交接回执

Hok1/hyper-java-lsp，main，本地受测代码和样例提交 `b0da291efe76652c5c82421d0c2fa8d7bcbab7a1`，crate 0.1.0，默认配置，无自定义 features。Cargo.lock 已提交。H1 文档基线 `dd485a0ed70c4c8e945548fe229ffcf9d77cb7b5`，无 Core 运行时依赖。未修改公共协议。待 Core G0 提供可编译 SHA 后，由 Java 替换本地适配，对照同一夹具验证，再由 Desktop 联调。当前 API 仅用于本仓试验。

## 复现与证据

Windows 10.0.26300 x86_64 MSVC，i5-12500H。rustc / cargo 1.97.1，Clippy 0.1.97，rustfmt 1.9.0。首次准备构建依赖时使用了 Cargo 网络，以下命令使用本机已缓存依赖。

| 本机执行 | 结果 |
|---|---|
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy --workspace --all-targets --offline --locked -- -D warnings` | 通过 |
| `cargo test --workspace --locked --offline` | 24 个库集成测试及 8 个进程测试通过。单元和文档测试各 0 个 |
| `cargo build --release --offline --locked --lib --bins --examples` | 成功。Windows 链接器输出创建导入库的提示，rustc 报 linker_messages 警告。exe 1,390,592 字节，未压缩 |
| README 的 index 和 query | 3 个 Java 文件，目标 Api.run [21,24)，符合样例 |
| `./scripts/measure.ps1` | 运行 release 示例，覆盖写入 [measurements.json](measurements.json)，保留 [优化前基线](baseline.json) |

[共用夹具](fixtures.json)中 request 对应 response，implementation 对应 expectedImplementation。routes 仅生成第一条 Java 定义，Web 调用与双向匹配交给相应仓库。实际双模块样例在 [tests/sample](../tests/sample)，接口、实现和调用的文件 URI 按根替换。stdio 测了握手、关闭、全量打开覆盖、落盘确认和跨页引用。未执行工程构建脚本或启动 Maven。

## 原始采样摘要

| Java 文件数 | 三轮新建索引 ms | 三轮定义 P95 ms | 单文件覆盖 μs | 三轮采样工作集最高 MB |
|---|---|---|---|---|
| 1,000 | 25.904 / 25.348 / 26.555 | 0.373 / 0.389 / 0.470 | 59 / 58 / 83 | 6.947 / 6.947 / 6.947 |
| 10,000 | 266.217 / 275.024 / 261.097 | 5.481 / 5.303 / 4.093 | 59 / 64 / 57 | 19.542 / 19.571 / 19.812 |

每轮独立进程。4 个 Java 片段加生成的小类，索引计时不含输入生成和磁盘 I/O。每轮重复同一查询 100 次，核对完整目标，取排序后第 95 个时间。修改 Api 后另核对偏移。仅有一个独立定义样本用于性能测量，不能推算工程命中率。基线 10,000 文件最大采样工作集 25.649 MB。采样间隔目标 10 ms，实际间距见 JSON，短峰可能漏采。含示例驱动与共享页，privateBytes 为私有提交量。未测 Private Working Set、完整进程树、空闲残留、100 MB 组合上限或压缩包。

## 限制与后续验证

- 仅做静态近似。定义按可见性与接收者过滤，尚无完整 Java 类型系统、通配及静态导入、构造器、泛型替换、装箱优先级、覆盖分派和代理链分析。字段顺序、同名与多模块冲突仍可能误跳。语法错误和缺依赖未必都标记 partial。未达到准确率验收。
- POM 暂无完整父模型、属性、BOM、dependencyManagement、本地仓库、JDK 与 JAR 分析。未授权也未读取外部依赖。没有完整与空仓库的对照。
- Spring 多 Bean 只给候选。Qualifier、Primary、构造器注入、配置键、复杂映射、Lombok Builder 和 MyBatis resultMap、动态 SQL 等未完成。Mapper 使用只读 XML，不启用 DTD 解析。路由不发网络请求。
- 扫描和查询为同步内存实现。没有持久化热重启、增量文件事件、删除重命名校准、Core 租约或进程内抢占。库可取消，stdio 暂不支持请求中断、增量文本或全部 H1 操作。未知文件需重建。CLI 单次调用使用传入身份，跨进程快照有效性由调用方保证。路径检查不提供针对并发恶意目录替换的沙箱。
- 真实 PetClinic、mall、RuoYi-Vue、IDEA 对照、Worktree 和 Desktop 联调、断网沙箱、Linux/macOS、远程 CI、打包和许可证全文复核均未验证。已提供跨平台工作流，未推送、打标签或发布。
