# Java 用户服务验收

当前提交只有跑过对应入口才能填入实测栏。历史 47/47 见[矩阵](j1-j2-matrix.md)。公开 CI 不含真实工程，以下脚本只适用于已获编译许可、缓存齐全的 Windows x64 验收机。只运行本仓 Rust 验收程序，不执行被分析工程。仅在快照已授权、目录隔离且无外部链接时执行真实部分，不上传源码或原始日志。

## 公开对照与本地复验

在仓库根目录运行 PowerShell。任一命令失败立即停止。记录提交、Core、工具链、通过和忽略数。真实用例必须看到对应测试名和非零通过数，零匹配不算通过。

```powershell
git rev-parse HEAD
Get-Content docs/CORE_REVISION
rustc -V
function Invoke-JavaAcceptance {
    cargo @args
    if ($LASTEXITCODE -ne 0) { throw "Java acceptance failed" }
}
Invoke-JavaAcceptance test --locked --offline -j1 --all-features --test editor service_journey_public '--' --exact
Invoke-JavaAcceptance test --locked --offline -j1 --all-features --test manifest --test sources --test dependency '--' --test-threads=1
```

真实输入沿用 tests/real.json 和下列固定快照。两个文件的编辑流程与整个清单的导航分开计分。调试构建仅用于正确性，计时须另报构建配置。

```powershell
$ry = 'target/real/RuoYi-Vue-e7e155063cfd8d6993625835b5bd3910260cc981'
$mall = 'target/real/mall-dcaa93b3150352e5044708d7211b5bed0af4509f'
Invoke-JavaAcceptance test --locked --offline -j1 --all-features --test editor service_journey_ruoyi '--' --ignored --exact
Invoke-JavaAcceptance test --locked --offline -j1 --all-features --test editor ruoyi_both_controllers '--' --ignored --exact
Invoke-JavaAcceptance test --locked --offline -j1 --all-features --test manifest ruoyi_batches '--' --ignored --exact --nocapture
Invoke-JavaAcceptance run --locked --offline -j1 --example real '--' $ry ruoyi
Invoke-JavaAcceptance run --locked --offline -j1 --example real '--' $mall mall
```

## Desktop 对照步骤

1. 在同一授权 Worktree 打开两个独立会话 A、B。用 SysUserController 第 108 行 selectUserById 跳到 ISysUserService 第 52 行，返回并检查补全、参数提示 Long。逐页核对实现 SysUserServiceImpl 第 127 行与全部引用 SysProfileController 第 99 行、SysUserController 第 108、226 行。行号从 1 开始，程序断言从 0 开始。
2. A 仅在接口草稿把参数 Long 改为 String，原签名页失效。A 的补全与签名应同步，B 仍见 Long。运行项目诊断，定位全部消费者。两文件夹具仅期待 Controller 两处，整仓另查 Profile 和实现，逐条列出缺失、误报与未支持项。不得把两文件数量当整仓总数。
3. A 对第一处选择 String.valueOf，预览并确认只改该参数，旧修复失效。两文件诊断依次为 0、2、1、2、0，加入 SysProfileController 的三文件用例为 0、3、2、3、0。最后两步是撤销调用方修改及丢弃接口草稿。B 始终无该冲突。Rust 入口用新版本回放正文，Desktop 另验一次 Ctrl+Z、光标与撤销栈，保存重开仅在授权副本执行。
4. 验证清单释放后分页到末页，比较完整 URI、UTF-16 区间和重复数。Windows persistent 的 ruoyi_batches 还会在重开后仅给 Profile 草稿首行插入换行，验证三处引用中仅一处移动一行，另一会话及关闭草稿后仍见原位置，累计只新增一次提取。manifest 中 dense_durable_structure 检查 3001 个声明，另查非驻留尾部、撤权和旧页。对照真实全量清单逐项标记严格直达、集合一致、候选、错跳、遗漏与未覆盖。Partial 空页不证明无错。
5. E1 只用授权夹具。拒绝、撤回、变更来源或跨入口续页均不得返回旧候选。单条来源命中仍为 Partial，打开目标前宿主再次核权。未授权时不得扫描 JDK、Maven 或归档目录。

## 资源回执

按[门禁](acceptance.md)在同构建同工程下测 Desktop 整棵进程树。每 80 ms 或更短间隔同步汇总 Private Working Set，减关闭功能的稳定基线中位数。至少三轮分别报告未使用残留、常态中位数、冷索引及交互峰值与采样盲区。目标分别为 5、60、100 MB，1 MB 为 1,000,000 字节。记录首次、热重开、单改、连续分页、取消和切换后的值。Core 租约、Rust 测试进程及磁盘另列。超限保留完整结果并报告阶段，不截断。
