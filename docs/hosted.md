# Java Q68–70 本地交接

后续版本已扩展泛型与继承，见[增量回执](hosted-relations.md)。下文保留首轮基线。

Java 代码 `3cbe0007ccbfc7013ce4b78dd7c9be329f0c6f29`。Cargo.toml 和 Cargo.lock 固定 Core `ac5c76afda7f66d0abe32e25f8e9d35a874f4aac`，default-features=false，cargo tree 仅一份。该提交已在远端可用。Desktop 应统一全部消费者的 Core 来源。

## 接入

沿用同一 JavaProvider 实例与 attach 句柄。[局部示例](../tests/hosted.rs) 和 [实现](../src/adapter/hosted/views.rs) 使用独立 HostedProvider。旧 H1、LanguageProvider、CLI、Spring 路由不改。

```rust
let view = hyper_lsp_core::hosted::Hosted::new(&handle, session, &epoch, Some(&java));
let q = view.query(request_id, document, visible, 50);
let declarations = view.structure(&q, &cancel);
let links = view.relations(&q, &cancel);
```

保留 view，分别以 page.next_query(新请求 ID) 续页。宿主须覆盖所有编辑来源，提供会话可见文件，编辑目标、关闭重开、配置、授权和根变化推进 epoch。UI 串行提交前复核请求 ID、活动视图和 view.is_current。禁用无可靠代次保障的跳转。

## 覆盖与限制

- structure 仅解析请求 Java 快照。类、接口、枚举、record、普通构造器和方法使用语法树完整声明和名称两组 UTF-16 半开范围。ID 包含文档 URI（含模块路径）、包、父链、种类和可用签名，移动文件会改变 ID。可见窗口按声明相交，按源码顺序分页。未知类型保留 None。字段、枚举成员等未支持节点和解析缺损会降级，方法体内部局部声明不枚举。单文件上限 512 KiB、2048 行声明，另受租约预算限制。
- relations 在本句柄会话内一次批量读取，复核快照。每页重新计算，按源名称选区过滤，端点含文档版本与相同符号 ID。仅顶层类直接 implements、显式声明的同签名 public 实例方法和反向关系。按包及显式导入解析，保守跳过未知类型、泛型替换、协变返回和继承链。始终 Partial，不能据空页判定无实现。单批最多 512 个 Java 文件、源文本 min(租约/8, 4000000) 字节、8192 声明、50000 次方法比较。超预算降级。未做跨页索引缓存或大工程性能保证。

## Windows 局部实测

Brand 多行重载、嵌套同名、方法体和空行、非 BMP 字符、旧版本、续页代次失效、取消、语法缺损通过。接口两个实现返回 4 条反向边，A 返回 2 条正向边。无关包和 String 重载排除。显式跨包导入初测漏连，修复后仅 Impl.save(Long) 匹配，fake.Long 排除。真实 JavaProvider 运行小型内存源码，未运行被分析工程。

```sh
cargo fmt --all -- --check
cargo clippy -j1 --locked --offline --test hosted --test core_host --test query_coverage --test semantics -- -D warnings
cargo test -j1 --locked --offline --test hosted --test core_host --test query_coverage --test semantics -q
```

格式与 Clippy 通过。4 + 10 + 4 + 21 = 39 项通过，含旧导航和 Spring 路由。未复跑真实工程、G2 全量配对、全套 CLI、压力或 Desktop 联调。
