# Java Q68–70 增量回执

本地代码 ed4aa794d72ac81b6c9e8ab9042cbf8277feab2d，基线 3cbe0007ccbfc7013ce4b78dd7c9be329f0c6f29。Core ac5c76afda7f66d0abe32e25f8e9d35a874f4aac，Cargo.lock、H1 与旧入口未变。Desktop 沿用[原接入方式](hosted.md)，本页更新关系能力。

## 局部证据

[Hosted 公共入口测试](../tests/hosted.rs) 每轮以 cargo test -j1 --offline --locked --test hosted -q 先复现、后修复。

|行为|修复前|修复后|
|---|---|---|
|Repo<T> 代入 Long|0 条，预期 1|仅 save(Long)，排除 String|
|X → Base<Long> → Mid<V> → Repo<List<U>>|0 条，预期 2|显式方法连到基类及接口，排除 String|
|Factory 返回 Root|0 条，预期 1|Leaf 经 Mid 到 Root 可证，Other 不连|
|Store<T extends Number>|0 条，预期 1|Long 通过，String 不连|
|存在嵌套同名 Api|空集断言失败|跳过可能冲突的简单名|

边界负例包含故意不合法的 Java 输入，模拟编辑中间态。原 fake.Long、其他包、重载、取消、代次与快照测试保留。新增相同工作区名的独立内存宿主和句柄交叉测试，外来游标、错误绑定和释放后的结果均拒绝，未创建磁盘 Worktree。

每页按受限会话快照建立限定名表，沿显式父类型逐层传入类型实参。参数按解析后的类型相等判断，返回值额外接受本地可证的名义子类及常见数值包装类到 Number。50,000 次遍历与方法比较预算，返回类型追溯最多 64 个不同类型。类间继承用于方法证明，不伪装成接口 Implements。仍返回有原因的 Partial。未声明的继承方法体、方法级类型变量、捕获转换、复杂泛型协变、外部类路径和嵌套类型遮蔽未完整覆盖。Desktop 应保留不完整提示，不能据空页断言不存在实现。

## 固定源码样本

本地 target/real 下两套既有解压快照，版本按原交付目录标识，未重新联网验证。每工程只读两个源文件。以下为运行前人工读取源码标注的名称范围，零基 UTF-16，右端不含。完整路径见 real_pairs。

|快照及文件|声明|接口 → 实现|
|---|---|---|
|mall dcaa93b3150352e5044708d7211b5bed0af4509f，PmsBrandService / PmsBrandServiceImpl|deleteBrand(Long)|32 [8,19) → 64 [15,26)|
|同上|deleteBrand(List<Long>)|37 [8,19) → 69 [15,26)|
|RuoYi-Vue e7e155063cfd8d6993625835b5bd3910260cc981，ISysRoleService / SysRoleServiceImpl|selectRoleById(Long)|59 [19,33) → 135 [19,33)|
|同上|deleteRoleById(Long)|137 [15,29) → 343 [15,29)|

两工程各 2/2 对，合计 4/4 对、8/8 方向唯一 exact 关系，错关联 0、额外候选 0、样本内未覆盖 0。结构签名、名称区间、源符号 ID、关系方向与目标 URI、区间均核对。关系页仍 Partial。这是局部关系命中率，未测 Desktop 自动直达或全工程召回。泛型链及协变专项证据来自小型手写 Java 反例。

## Windows 复跑

~~~sh
cargo fmt --all -- --check
cargo clippy -j1 --locked --offline --test hosted --test core_host --test semantics --test query_coverage -- -D warnings
cargo test -j1 --offline --locked --test hosted --test query_coverage --test core_host --test semantics -q
python scripts/hosted-memory.py
~~~

格式、Clippy 通过。常规 45 项通过，依赖快照的 1 项默认忽略，测量脚本另行显式执行 real_pairs 三次均通过。每次新建一个 Windows debug 测试进程，单测试线程，顺序运行相同四文件样本。GetProcessMemoryInfo 的 PeakWorkingSetSize 分别为 7,970,816、7,962,624、8,003,584 字节，最高 8.004 MB。含测试框架和共享驻留页，不含 Cargo、Python 和 Desktop。未测私有增量、整树 100 MB 门禁、压力或跨平台。
