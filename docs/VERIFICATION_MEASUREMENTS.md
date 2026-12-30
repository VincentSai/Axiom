# 组装与编辑器诊断测量

在同一台 Windows 机器上使用 16 个逻辑处理器、Rust 1.100.1 和 Z3 5.5.0。Axiom 1.3.2 的基线为 `1fde739`，改动后包含验证 Profile v17。两端均用 `cargo build --release -p axiom-cli --locked` 构建。在临时源码副本中为 `ModuleCapabilityMap::from_module`、`SealedSolverBinary::seal_from_path`、持久工作进程和单次查询进程的创建点分别打点。每次启动独立 CLI，按顺序运行三次，工作线程上限为 4。表中耗时为毫秒，包括进程启动与文件读写。Z3 启动数仅计算求解进程，排除版本探测。

输入 A 由以下一行复制八次得到，i 依次替换为 0 到 7。输入 B 是仓库的 `examples/escrow_ledger.ax`。

```axiom
fn fooi(x: Int) -> Int ensures { result == x } { x }
```

```text
axiom pool assemble <input> --strict --db bench.json -o out.ax
axiom verify --strict <input>
```

| 命令与输入 | 版本 | 三次耗时 | 中位数 | 能力分析次数 | 封存次数 | Z3 单次 / 持久 |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| assemble A | 改前 | 2361, 1971, 2031 | 2031 | 8 | 8 | 8 / 0 |
| assemble A | 改后 | 666, 578, 561 | 578 | 1 | 1 | 0 / 4 |
| assemble B | 改前 | 2005, 1998, 2018 | 2005 | 8 | 8 | 8 / 0 |
| assemble B | 改后 | 593, 557, 577 | 577 | 1 | 1 | 0 / 4 |
| verify A | 改前 | 759, 765, 741 | 759 | 8 | 1 | 0 / 4 |
| verify A | 改后 | 778, 780, 779 | 779 | 1 | 1 | 0 / 4 |
| verify B | 改前 | 767, 752, 780 | 767 | 4 | 1 | 0 / 4 |
| verify B | 改后 | 766, 755, 746 | 755 | 1 | 1 | 0 / 4 |

组装的主要收益来自共享封存和持久进程。verify 原先已批量运行，能力分析次数下降，耗时变化方向不一致。这些数据只描述本机样本。

## 连续保存

用 `editor_diagnostics_test` 在同一进程内按下表顺序更新两组独立调用链。每步先执行编辑器诊断，再执行全量诊断并逐项比较报告。下表记录一次测试的实际调用数量与耗时，包含封存、求解及结果整理，排除编辑器 UI 和 JSON-RPC 传输。第一次更新包含冷启动。没有把本机延迟设为 CI 通过条件。

```text
cargo test --config 'profile.test.package.sha2.opt-level=3' --locked -p axiom-diagnostics --test editor_diagnostics_test -- --nocapture --test-threads=1
```

| 操作 | 增量重验数 | 全量重验数 | 增量 ms | 全量 ms |
| --- | ---: | ---: | ---: | ---: |
| 首次加载 | 4 | 4 | 809 | 457 |
| 修改被调函数体 | 2 | 4 | 302 | 441 |
| 修改其契约 | 2 | 4 | 301 | 431 |
| 原文再保存 | 0 | 4 | 118 | 458 |
| 切换 Profile | 4 | 4 | 434 | 455 |
