# Q106 Java J1 / J2 验收矩阵

基线为 Java #27 和 Core ff1690cae0e8c672ab0d1d1867af7501a6a444ce。表中“历史实测”只覆盖当时提交与指定样本。“夹具”指可在 Windows CI 运行的合成用例。“待复验”不能计为当前版本通过。Desktop 的 UI、撤销栈、授权流程与进程树由集成验收单独记录。

| 入口与门禁 | 已实现和证据 | 不完整边界及待复验 |
|---|---|---|
| J1 定义与类型 V01/V08 | H1 definition、typeDefinition，显式导入、同名和重载夹具，历史 27 个真实定义 | 复杂推断、未解析外部类型和动态代理保留候选。当前版按 URI、UTF-16 范围复跑 |
| J1 实现与箭头 V01/V08 | implementation、Hosted structure/relations，接口与方法双向、泛型继承、协变、稳定分页。历史 13 个真实实现 | 关系方向依证据返回 Partial。若依 ISysUserService 双向箭头及重开待实机验证 |
| J1 引用与符号 V08/V12 | references、documentSymbol、workspaceSymbol，历史 5 组引用。清单尾部、草稿隔离和旧页见 [manifest](../tests/manifest.rs) | 不完整清单不能证明零引用。需复跑若依 266 文件释放后重开及实际编辑 |
| J1 补全与导入 V10 | editor.v1 Completion，显式成员、同名类冲突、单文档导入，历史若依 ExcelUtil 三个重载 | Partial。多接口竞争、复杂边界、依赖缺失仍有空缺。检查补丁一次撤销 |
| J1 悬停与签名 V10 | Hover、SignatureHelp，嵌套参数、重载、泛型父类和单一父接口夹具 | Partial。若依 BaseEntity 两个 setter 的四处调用仅静态核对。mall 仓储的合成父接口不代表实际外部依赖 |
| J1 诊断 V09/V10 | Diagnostics 支持文件、受影响文档与项目。历史若依接口草稿影响第三个实参。见 [编辑器用例](../tests/editor.rs) | Partial。仅有充分证据的参数类型冲突，空页不能表示无问题。取消、旧页和项目检查 UI 待实机验证 |
| J1 修复 V09/V10 | CodeActions 按版本、诊断 ID 和范围定位，仅给简单标识符提供可选择的 String.valueOf 转换 | Partial。null 转成字符串，需用户选择。验证编辑后旧修复失效、撤销、保存与重开 |
| J2 格式 V10 | Format 手动文档与选区缩进，读取已授权 .editorconfig 子集，保留文本块和换行 | Partial。不是完整 Java 排版器。需对照项目规则与真实选区差异 |
| J2 Maven、授权与 JAR V11/V12 | 父 POM、属性、BOM、main/test、显式测试制品夹具。单次 [源码归档](../tests/sources.rs) 与 [宿主授权源码](../tests/dependency.rs) | 单条依赖仅 Partial。实际 JDK、JAR、外部有效模型和授权撤回待 E1。禁止自行发现缓存、执行构建或下载 |
| J2 框架 V12 | [语义测试](../tests/semantics.rs) 覆盖 Spring 注入、配置、Lombok 访问器和 MyBatis 双向定位 | 别名和厂商限定映射保留候选。mall PmsProductDao 两处嵌套查询、若依 SysUserMapper 五个继承字段待真实动态复验 |
| J2 HTTP V12 | H1 Routes，历史若依 146 条与 GET /system/user/list 见 [路由回执](route-latency.md) | 动态路径、ANY 和重复路由分别检查。需逐项复跑 146 条及 Web 汇合，不能仅比较总数 |
| 跨阶段资源 V08 | [Core 弹性事实主线检查](https://github.com/Hok1/hyper-java-lsp/actions/runs/52016891807) 覆盖 3001 声明、冷写/重开/改单解析 1/0/1 | 属于合成测试。Desktop 未用 5 MB、常态 60 MB、峰值 100 MB 需独立测量 |

## 验收口径

[用户服务双会话验收入口](service-journey.md)覆盖公开对照、授权快照复跑和 Desktop 人工步骤。

[真实清单](../tests/real.json) 与 [复现方式](real-handoff.md) 使用 mall dcaa93b3150352e5044708d7211b5bed0af4509f 和 RuoYi-Vue e7e155063cfd8d6993625835b5bd3910260cc981。#20 的历史复跑 47/47，含 44 个严格直达、一个多引用集合与两组路由。新增问题另建分母。每次报告严格直达、候选、错误、遗漏、未覆盖与集合差异，标明提交、授权范围、冷暖状态和内存口径。

公开 CI 运行默认及全特性用例。真实项目经授权后单独执行忽略的测试，记录测试名与目标 SHA。授权或样本缺失时保留待验，不将合成类型、静态读码或先前结果纳入当前真实准确率。
