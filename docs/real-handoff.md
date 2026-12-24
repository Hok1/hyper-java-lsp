# Java 第二轮交接回执

仓库 Hok1/hyper-java-lsp，main，0.1.0。受测代码和样例提交 `2760e64a0e4bf76755227740aae79e1135db71ad`。H1 草案参考 `dd485a0ed70c4c8e945548fe229ffcf9d77cb7b5`，未修改协议。Cargo.lock 已提交。默认无额外 feature，`sources-jar` 按需启用。仍由本仓适配器连接 H1，未锁定 Core 运行时。

## 实测结果

| 工程 | 定义单目标 | 实现单目标 | 引用集合 | HTTP 路由 | 最高私有工作集 |
|---|---:|---:|---:|---|---:|
| [mall](https://github.com/macrozheng/mall/tree/dcaa93b3150352e5044708d7211b5bed0af4509f) | 10/10 | 9/9 | 3/3 | GET /brand/listAll 两个目标均命中 | 18.375 MB |
| [RuoYi-Vue](https://github.com/yangzongzhuan/RuoYi-Vue/tree/e7e155063cfd8d6993625835b5bd3910260cc981) | 17/17 | 4/4 | 2/2 | GET /system/user/list 唯一目标命中 | 6.119 MB |

[人工选点](../tests/real.json)总计 47 个，覆盖 27 个定义、13 个实现、5 个引用集合和 2 个路由。固定 SHA，行号从 1 开始，程序从指定行寻找标识符并计算 UTF-16 区间，核对目标 URI、起止坐标、状态与置信度。引用排除声明，期望 6 个调用，实际 6 个，交集 6 个。单目标误跳、漏查、无结果、仅推断候选和错误候选均为 0。两个多目标集合分别是 RuoYi 的两处调用、mall 的两个 Controller，单列核对。重复十次不扩充分母。样本集中于品牌和用户链路，不能外推为总体精度达标。

- mall 的 listAllBrand 从 Controller 第 32 行定位接口第 17 行和实现第 31 行。deleteBrand 分别定位 Long 与 List<Long>，排除演示模块。独立 [Worktree 记录](worktrees.json)验证原根、插入五行的根、原根依次返回 17、22、17，核对绝对文件 URI。使用两个真实 Git Worktree，按 Java/XML 路径检出，三次独立 CLI 进程。另测同一 Provider 两会话的未保存覆盖。
- RuoYi 的 Controller 第 64 行、接口第 20 行、实现第 77 行、Mapper 第 21 行和 XML 第 60 行均命中。第 246 行通过泛型参数 T 绑定 this，落到第 77 行。第 515 行由嵌套调用返回值解析 Mapper 参数。
- 首次用例失败包括 long 与 Long 分派、Integer 拆箱、泛型代理链、增强 for 循环变量和跨模块测试依赖。回归覆盖见 [语义测试](../tests/semantics.rs) 和 [实测程序](../examples/real.rs)。

## 三轮独立进程采样

Windows 10.0.26300 x64，Intel i5-12500H，Rust MSVC 1.97.1，Cargo 1.97.1，Clippy 0.1.97，rustfmt 1.9.0。默认 release exe 1,553,920 字节。详见[原始计时与内存序列](real-measurements.json)。

| 指标 | mall | RuoYi-Vue |
|---|---|---|
| Java 文件数 / 总输入文件数 | 524 / 648 | 266 / 297 |
| 读取和新建索引 ms | 758.484 / 708.604 / 688.664 | 207.549 / 205.235 / 222.666 |
| 定义 P95 ms | 2.895 / 3.173 / 2.843 | 0.951 / 0.897 / 0.971 |
| 实现 P95 ms | 4.666 / 4.419 / 4.375 | 1.263 / 1.478 / 1.266 |
| 引用 P95 ms | 3.298 / 3.482 / 3.363 | 0.849 / 1.233 / 1.008 |
| 路由 P95 ms | 0.050 / 0.059 / 0.076 | 0.034 / 0.035 / 0.032 |
| 私有工作集最高 MB | 18.375 / 18.199 / 18.239 | 5.947 / 6.074 / 6.119 |

计时从文件枚举排序完成后开始，包含磁盘读取和解析。未清系统页缓存。查询为同进程库调用，十次每点，升序最近秩。PowerShell 通过 K32GetProcessMemoryInfo 的 PROCESS_MEMORY_COUNTERS_EX2 读取 PrivateWorkingSetSize，每次等待 12 ms，实际间隔见原始文件。1 MB = 1,000,000 字节。测量包含 Rust 用例驱动，排除外部 PowerShell。短峰可能漏采。未做 Desktop 同构基线扣除、全进程树、长时空闲及组合 100 MB 压力测试。无持久化，未测热重启校准。

## 复现

获取第三方测试源码和补齐 Cargo 缓存需要网络。已运行的分析不调用 Maven、注解处理器、项目脚本或网络服务。仅将样本放在忽略目录 target/real。以下为 PowerShell 7 x64 命令，解压到新目录，不覆盖已有工程。

~~~powershell
New-Item -ItemType Directory -Force target/real | Out-Null
$mall='dcaa93b3150352e5044708d7211b5bed0af4509f'
$ruoyi='e7e155063cfd8d6993625835b5bd3910260cc981'
curl.exe -fL "https://codeload.github.com/macrozheng/mall/tar.gz/$mall" -o target/real/mall.tar.gz
curl.exe -fL "https://codeload.github.com/yangzongzhuan/RuoYi-Vue/tar.gz/$ruoyi" -o target/real/RuoYi-Vue.tar.gz
foreach ($name in 'mall','RuoYi-Vue') {
  tar -xf "target/real/$name.tar.gz" -C target/real --include '*.java' --include '*.xml' --include '*.properties' --include '*.yml'
}
git init --bare target/real/mall.git
git -C target/real/mall.git remote add origin https://github.com/macrozheng/mall.git
git -C target/real/mall.git fetch --no-tags --depth=1 origin $mall
cargo fetch --locked
cargo fmt --all -- --check
foreach ($mode in '--no-default-features','--all-features') {
  cargo clippy --workspace --offline --locked --all-targets $mode -- -D warnings
  cargo test --offline --locked --workspace $mode
}
cargo build --release --locked --offline --lib --bins --examples
./scripts/real.ps1
./scripts/worktrees.ps1
~~~

实际获取 mall 还用了 Git 部分克隆。首次短 SHA ZIP 超时，最终分析使用完整 SHA 的 tar.gz。工作树使用 Git 同提交的 Java/XML 文件。两份报告会在复跑时覆盖。格式、两套 Clippy、默认 54 项与全功能 55 项集成测试、默认 release 均通过。单元与文档测试各 0 项。MSVC 链接器产生创建导入库的 linker_messages 提示。全平台依赖清单的第一次离线 metadata 缺 arbitrary，cargo fetch 补齐锁定包后重新生成成功。

## API、降级与缺口

- 保留此前查询接口。新增可选 `Provider::query_with_source`，宿主显式传入一个授权 jar URI、归档字节和条目预算，只在定义缺失时按需读取指定 Java 条目。测试对照无依赖与一个合成 sources.jar，另测越界、超限和不污染普通查询。未使用本机 .m2 或 JDK。完整本地仓库、JDK Class 声明与单类反编译未验收。
- Maven 支持工程内坐标、父属性、部分 dependencyManagement、BOM scope 和 test 可见性。尚无完整版本仲裁、profiles、exclusions、optional 和外部父模型。缺失 POM 或依赖时仍可能漏查或误跳。
- 新增显式静态导入、构造器、限定类型参数、装拆箱、部分泛型容器、方法返回值、继承实现、类型引用。仍缺完整 JLS 重载优先级、通配导入、泛型约束、跨层调用引用、任意局部变量流分析。
- Spring 支持限定名、Primary、注解构造器和 Bean 工厂的静态子集。application 文件仅提取简单键，宽松匹配，多环境保留候选。没有完整 YAML 语法或运行时 Profile 求值。Lombok 支持常见 fluent、Builder 和 Slf4j 跳转，未覆盖全部生成构造器和自定义模式。MyBatis 支持语句、include、resultMap、部分全限定类型、属性及简单参数，动态 SQL、类型别名和嵌套表达式仍不完整。
- 暂未接入 Core 共享缓存、租约、增量文件生命周期及进程抢占。标准 LSP 仍限定义、实现、引用和全文同步。未验证远程 CI、macOS/Linux、Desktop、IDEA、大规模精度集及发布包。未推送、发布或修改公共协议。
