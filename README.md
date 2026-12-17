# NGSOC 告警处置耗时分析报告工具（Rust 版）

原 Python 项目（`ngsoc.py`、`1tu.py`、`1zhou-gpt.py`、`1zhou-update.py`、`GUI/ngsoc_gui_*.py`）
的单一二进制重构版：读取威胁告警 Excel（单文件或整个目录），计算处置耗时
（`disposeTime − latestTimestamp`），超 15 分钟标红，按班次拆分统计，生成内嵌
SVG 图表与样式化表格的 HTML 报告。

一个二进制同时提供 **GUI**（egui，替代 PyQt5）与 **CLI** 两种使用方式，
不再依赖 pandas / matplotlib / PyQt5 / PyInstaller。

## 构建

需要 Rust 1.85+（edition 2024）：

```bash
cargo build --release
# 产物：target/release/ngsoc-report
```

## 使用

### GUI（无参数直接运行）

```bash
ngsoc-report
```

- 「选择单个文件」/「选择目录」，或直接把 `.xlsx` 拖进窗口
- 选择报表模式（白班/夜班、上班/其余时间）
- 点「生成HTML报告」→ 选择保存位置

### CLI

```bash
# 单文件，默认白班/夜班模式
ngsoc-report run --input 威胁告警_20250919084346.xlsx

# 目录批量（目录下所有 .xlsx，自动跳过 ~$ 临时文件与坏文件）
ngsoc-report run --input ./威胁告警导出目录/ -m work-hours -o 报告.html
```

选项：`--mode day-night|work-hours`（默认 `day-night`）、`--output <文件>`（缺省
`./NGSOC_报告.html`，已存在时自动追加时间戳）。

> Linux 下 GUI 需要系统库 `libxkbcommon` 及 X11/Wayland 客户端库（桌面发行版一般自带）；
> 仅用 CLI 生成报告则无需任何图形库。各平台预编译二进制见 GitHub Releases。

## 报告内容

- **统计摘要**：全部 / 白班 / 夜班 的有效条数、平均、最长、超时条数
- 每个分组（全部、白班、夜班）各含：
  - 每日平均处置耗时**趋势折线图**（15 分钟阈值虚线）
  - 处置耗时**散点图**（悬停显示明细；数据量 > 2000 点时自动切紧凑模式以控制体积）
  - **明细表格**（告警来源、设备名称、组织、智能研判结论、告警最新一次时间、
    告警名称、处置耗时），超 15 分钟的行整行标红

## 与原 Python 版的行为对齐与差异

对齐：

- Excel 解析：第 1 行表头，**第 2 行固定跳过**（对应 pandas `skiprows=[1]`），第 3 行起为数据
- 列名别名：`disposeTime/处置时间/告警处置时间`、`latestTimestamp/最新时间/告警最新一次时间` 等，缺失时报错并列出尝试过的别名
- 时间解析失败的行丢弃并在报告中提示条数；目录模式下坏文件跳过并记录警告
- 班次边界：白班含 08:30 整；20:30 整归夜班；上班模式 08:30–17:00（不含 17:00 整）

有意差异（改进）：

- 输出为完整 HTML 文档（原版是 HTML 片段）；所有单元格做 HTML 转义（原版 `escape=False` 有注入隐患）
- 图表为内嵌 SVG，由浏览器渲染（中文清晰、无需嵌字体）；原版是 matplotlib PNG
- 超大数据量时散点图省略悬停提示，避免数百 MB 报告
- 统计摘要为新增（对应 `ngsoc.py` 的终端输出，改放入报告）

## 开发

```
src/
  main.rs    CLI 入口（clap）；无参数 → GUI
  model.rs   AlertRecord、班次划分、统计
  excel.rs   calamine 读取：表头别名、跳行、时间解析（文本/Excel 序列数）、目录批量
  chart.rs   SVG 折线图与散点图
  report.rs  HTML 组装（CSS 沿用原版 .dataframe 主题）
  gui.rs     egui 界面：拖拽导入、后台线程 + 进度条、保存对话框
```

```bash
cargo test    # 22 个单元测试（班次边界、Excel 解析、图表几何、HTML 转义等）
cargo clippy  # 零警告
```
