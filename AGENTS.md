# hyper-java-lsp 开发说明

你的工作范围为 Hok1/hyper-java-lsp。只在本仓提交，保持其他仓库和客户端独立。请依次阅读 [任务书](docs/agents/java.md)、[H1](docs/contract.md)、[样例](docs/fixtures.json)、[交接流程](docs/README.md)与[验收门禁](docs/acceptance.md)。

## 先完成可并行部分

从 Maven 双模块工程入手，实现接口定义、实现与引用查询，随后补齐 Spring、MyBatis 和 Lombok 静态分析。

用 Api、Service、Caller 样例验证定义和实现位置，区分同名重载；向 Desktop 和 Web 提供 GET /users/{id} 路由定义。

本仓包含 [Core H1 草案快照](https://github.com/Hok1/hyper-lsp-core/tree/dd485a0ed70c4c8e945548fe229ffcf9d77cb7b5/docs)。该提交仅含文档，不能作为 Cargo 依赖。公共接口变更先向 Core 提案，待 G0 提供可编译提交后再锁定具体版本。

## 交付要求

- 按本仓职责实现最小闭环，先用夹具覆盖成功、歧义、取消和过期结果。接口未冻结时隔离本地适配层，不把临时类型发布为正式协议。
- 保护工作区隔离和未保存内容，默认离线，禁止执行被分析项目的代码。外部依赖仅读取显式授权范围。
- Rust 代码就绪后执行格式检查、Clippy、单测及适用的集成测试，记录实际命令、版本、结果和缺口。没有运行的测试不能标为通过。
- 更新 README 中的真实构建和运行方式。PR 附交接回执，列出 API 影响、依赖 SHA、资源数据和降级行为。发布 crate、推送标签或对外发布版本须另获授权。
