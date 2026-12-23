# Java Agent · Hok1/hyper-java-lsp

第一优先级语言。交付 hyper_java_lsp 库、hyper-java-lsp --stdio 与 CLI。仅依赖 Core 和必要第三方库，不引用 Desktop、Web 或其他 Provider。未冻结前使用本地简易记录，通过一个适配模块映射 H1。

## 里程碑

1. **源码闭环**：Tree-sitter Java 逐文件提取包、import、静态 import、类、接口、枚举、record、内部类、字段、构造器、方法、泛型、继承、实现和调用。先用 fixtures.json 的 Api/Service/Caller 测定义与实现。索引键要能区分模块、包、内部类和重载，不能只靠短名与参数个数。
2. **工程解析**：静态读取 Maven 多模块、父 POM、属性、dependencyManagement、BOM 和本地仓库。识别 src/main 与 src/test 可见性。设置路径由宿主提供，不记录凭据。解析 XML 禁用外部实体。默认不启动 Maven、不下载依赖、不运行注解处理器。JDK、sources.jar、Class 声明和单类反编译按需只读，内存不足时保留声明或降级。主动下载由宿主授权调度。
3. **类型与导航**：局部变量、参数、字段、this、继承、返回类型、链式调用、泛型容器、重载分派。实现定义、类型、实现、声明与调用引用、悬停、结构和工作区符号。泛型、动态代理或依赖不全时返回候选并给原因。不能用文本同名推断精确结果。
4. **框架增强**：Spring @Autowired、@Resource、@Inject、@Qualifier、@Primary、构造器、@Bean；合并 Controller 类路径与方法路径，输出 HTTP 定义。配置支持 @Value、@ConfigurationProperties、YAML、properties、多环境与宽松绑定。只返回键和位置，不导出敏感值。Lombok 常见 getter/setter、Data、Value、Builder、Accessors、构造器与 Slf4j 关联原字段或注解。
5. **MyBatis**：按 namespace 和 statement id 映射接口方法与 XML，覆盖 select/insert/update/delete、resultType、parameterType、resultMap、include、property、参数占位和 SQL 片段引用。别名冲突、动态 SQL、嵌套表达式给候选。实现 Java→XML 与 XML→Java，删除或迁移 namespace 时清理旧关系。

不做 Gradle、JPA 专属增强、MyBatis-Plus、Spring Cloud 或 OpenFeign。普通 Java 导航不排除使用这些框架的文件。不把原型 java-analyzer 或 JDT LS 设为常驻依赖。

## 联调样例

- mall PmsBrandController.listAllBrand 调用 → PmsBrandService 第 17 行 → PmsBrandServiceImpl 第 31 行。对应 Worktree 插入五行后回到第 22 行，切回原根仍为第 17 行。验证 deleteBrand(Long) 与 deleteBrand(List<Long>)。
- RuoYi 的 SysUserController → ISysUserService → SysUserServiceImpl → SysUserMapper → XML，并覆盖第 246 行 getAopProxy(this) 链式调用。按固定 SHA 检查，行号变化以签名为准。
- 向 Web 与 Desktop 交付同根 GET /system/user/list、参数路径、重复 Controller、不同方法负例。只生产定义事实。跨语言关联在 Desktop 实现。
- 回执附完整/空本地仓库差异、Lombok 生成成员、Spring 多 Bean、XML 双向、100 MB 全局压力下的降级原因和误跳统计。

## 完成条件

按 [公共接口](../contract.md) 和 [验收清单](../acceptance.md) 自测，使用 [共用样例](../fixtures.json)。回填 [总册](../README.md) 的交付回执。无法实现的能力列明部分结果和降级条件，未通过的指标附复现步骤。
