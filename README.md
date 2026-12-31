> git `e8269b8` · 2026-12-31 · v0.1.2 · ZeroLaunch — Windows 轻量快捷启动器

# ZeroLaunch

中文 | [English](README.en.md) — A lightweight, single-file quick launcher for Windows: native Win32 shell, no WebView.

按一次全局热键，呼出居中的搜索框：应用、文件、命令、算式在同一个输入框里直达。
单文件 exe（约 1.3MB），无安装、无后台服务、无 WebView。

## 为什么选 ZeroLaunch

- **单文件 ≈1.3MB**：下载即用，拷走即迁移；依赖全部静态链接，无 VC 运行库要求。
- **常驻内存低**：隐藏稳态工作集约 2MB 量级；项目以 WorkingSet ≤20MB 为硬门禁逐版实测。
- **原生壳**：纯 Win32 + GDI 自绘列表 + 系统 EDIT（输入法零成本），不引入任何 GUI 框架。
- **统一搜索**：开始菜单应用、路径直达、命令脚本、算术表达式、网址/邮箱直达、（可选）Everything 文件索引。
- **中文友好**：拼音全拼/首字母匹配应用名与中文文件名（如 `jsq` → 计算器）、内置中英文双语界面（跟随系统或手动切换）。
- **秒级生效**：全局热键自定义（支持录制式录入）、外观/搜索参数改完即生效，无需重启。

## 快速开始

### 直接运行

从 Releases 下载 `zerolaunch.exe`，双击运行。默认热键 **Alt+E** 呼出搜索框，再按一次隐藏。
配置与置顶数据存于 `%APPDATA%\ZeroLaunch\`（首次运行自动生成默认 `config.toml`）。

### 从源码构建

需要 Windows 10/11 与 Rust 工具链（`rust-toolchain.toml` 已钉住 stable 通道）：

```powershell
cargo build --release --locked
# 产物：target\release\zerolaunch.exe（发布脚本 scripts/build-release.ps1 会同步到 dist\）
```

## 基本使用

输入即路由（优先级从高到低）：

| 输入 | 行为 |
| --- | --- |
| `>` 开头 | 命令模式：执行 `cmd.exe /c …` 脚本（`>` 单独输入显示用法提示） |
| 现存路径（支持 `~`、`%VAR%`、成对引号） | 直接打开文件/目录 |
| 算术表达式（如 `2+3*sin(pi/4)`） | 即时计算并显示结果 |
| 网址/邮箱（严格形态，见下） | 顶部出「用浏览器打开 …」/「发送邮件到 …」行，Enter 直达 |
| 其他任何文本 | 搜索：应用（含拼音/模糊）+ 文件（需 Everything 在跑） |

可识别的网址/邮箱：`http://` `https://` 开头；`mailto:` 开头或标准邮箱；完整四段 IP（可带端口/路径，如
`127.0.0.1`、`192.168.1.1:8080/x`）；常见后缀裸域名。不识别（走搜索）：`1.2.3`、`10.0` 这类非四段数字形态、
后缀白名单外的点号词（`readme.txt`）、`ftp://`。完整规则与后缀清单见 [docs/usage.md](docs/usage.md)。

搜索框内常用按键：

| 按键 | 作用 |
| --- | --- |
| `Enter` | 打开/启动选中结果行 |
| `↑` / `↓`、`Tab` / `Shift+Tab` | 上下切换选中行（循环） |
| `PgUp` / `PgDn`、滚轮 | 翻页 / 滚动结果 |
| `Alt+Enter` | 命令模式下换行拼接多条命令（多行脚本） |
| `Esc` | 隐藏窗口（保留进程，托盘常驻） |

其他入口：

- **结果行右键**：复制名称/路径、打开所在目录、置顶、删除（仅文件，进回收站且先确认）等。
- **托盘图标**：显示、打开设置、关于、退出。
- **设置窗口**：外观（主题/字号/比例）、语言、热键（可点「录制」直接按下新组合键）、命令行区、
  Everything 开关等，改动即时写回配置并生效。
- **配置文件**：`%APPDATA%\ZeroLaunch\config.toml`，全部键表与默认值见 [docs/usage.md](docs/usage.md)，
  保存后约 1 秒内自动热重载。

## 项目结构

```
crates/
  zr-core/   跨平台核心：路由、搜索/排序、拼音、配置模型、主题、i18n（零 Windows API）
  zr-win/    Windows 壳：窗口/自绘列表/托盘/热键/Everything IPC/图标缓存
  zr-app/    装配层：CLI 入口、日志、单实例、把 core 与 win 接成可执行程序
assets/      应用图标资源
docs/        使用与开发文档
scripts/     构建/体检/门禁脚本
```

## 已知限制

- 仅覆盖开始菜单快捷方式（`.lnk`）发现的应用，**不含 UWP / Microsoft Store 应用**（计划中）。
- 文件搜索依赖本机运行中的 [Everything](https://www.voidtools.com/)（未开启/未安装时其余能力不受影响）。
- 主窗口几何在启动时计算一次；不记忆窗口位置/大小，不支持 RTL 布局。
- 不提供插件系统。
- UI 层为 Win32 专属（`zr-core` 保持 100% 跨平台，未来可换壳）。

## 许可与边界

- 本项目以 **MIT** 协议开源（见 [LICENSE](LICENSE)）。
- 第三方依赖许可声明见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)（全部依赖兼容 MIT；唯一注意项 `nucleo-matcher` 为 MPL-2.0，未修改使用）。
- 交互风格参考 [Wox](https://github.com/Wox-launcher/Wox)，但 Wox 为 GPL-3.0 协议——
  **本项目零代码、零资源移植**，仅产品理念层面的参考。

