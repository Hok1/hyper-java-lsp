# RuoYi 离线路由交接

Java 代码 `9893c6acaa7f2f07685bf21968dc8ec30babf181`，Core `c3364269ae39f4f2d31e91491e23af947de7364d`，默认 Core features 关闭。Web 回执标注代码 `55f93429db62cb94382fbd35b1f1978a72d3d0bc`，前端 RuoYi-Vue3 `2bdbc4b845194759001237fe0a0472509a057e52`。两端独立固定。

## 数据来源与复跑

在 Java 仓执行 `python scripts/g2.py ../hyper-web-lsp/docs/g2`。需要本地缓存依赖和 target/real/RuoYi-Vue.tar.gz。脚本核对归档 SHA256 `efa904bae8cb012959088a7541ff4e13c2f8219e69cc5e0fc6a399b8bb11546f` 和 PAX comment 中的 RuoYi-Vue 提交 `e7e155063cfd8d6993625835b5bd3910260cc981`。直接读取 266 个普通 Java 文件，不解包、不执行项目、不请求网络。

[导出程序](../../examples/g2.rs) 使用 MemoryHost、32 MB 租约、JavaProvider::routes 空串查询，先写出 [147 条实际 H1 definition](java-definitions.json)，再读取 Web 的两个 JSON。[复核脚本](../../scripts/g2.py) 在 target/g2 生成同名文件。输入文件本次 SHA256 如下。

- web-calls.json `f641257630ea391b3f82a1c1b712877c48b76962eb2a094a5a1e7591547672ac`
- java-expected.json `6f5bacdc689ed82cb0ef3ba299347e56de8aa439dfbdc49ef55f57c4c3ebb7c6`，只作字段断言。

## Desktop 汇合与差异

将 Web docs/g2/web-calls.json 和本目录 java-definitions.json 配对。夹具共用 W1、revision 7、file:///fixture/。按来源映射到授权根，重新核验工作区与快照。不要直接打开虚拟 URI。

[逐项结果](comparison.json) 的 case、reverseCases 按 Web 顺序从 1 起，definitionIndex 和 compatibleIndices 按实际 Java 数组从 0 起。17 × 147 对全部运行 Core Route::compatible 两个方向。14 个调用只有一个兼容定义。第 1、7、8 项另有参数路径兼容，分别为用户 list、用户 deptTree 和角色 list。保留全部兼容项，按 H1 静态路径优先后 17/17 唯一，反向在 17 个调用中均只找到对应项。兼容本身不保证唯一，Desktop 仍需处理并列、动态和不完整结果。

首跑第 2、3、9、10 项的 POST、PUT 无路径注解起列为 5，预期为 4。补入 @ 后终点不变，17 项所有 H1 字段含 URI、UTF-16 半开区间均一致。每对单独修改调用的工作区、revision、方法或尾斜杠，具体取值见 variants。negativeMatches 按调用到定义、定义到调用排列，68/68 对均为双向 false。反例只检查原配对，不要求修改后在全库无其他合法目标。

Windows 本地 fmt、全特性全目标 Clippy（-D warnings）、全特性 69 项测试通过。未测 Desktop 实际聚合、网关重写或全项目召回率。未改 H1 和 Core。
