# 使用说明：配置键与快捷键

> 配置文件：`%APPDATA%\ZeroLaunch\config.toml`（首次运行自动生成默认值）。
> 保存后约 1 秒内自动生效（热重载），无需重启；无效值会回退默认并写日志警告（同目录 `logs\zerolaunch.log`）。
> 置顶记录在独立数据文件 `%APPDATA%\ZeroLaunch\pinned.toml`，不属于配置。

## 快捷键（默认，均可在设置窗或配置改）

| 按键 | 作用 |
| --- | --- |
| `Alt+E`（默认全局热键） | 呼出 / 隐藏搜索框 |
| `Enter` | 打开/启动选中结果行 |
| `↑` / `↓`，`Tab` / `Shift+Tab` | 上下切换选中行（到头循环） |
| `PgUp` / `PgDn`、鼠标滚轮 | 结果翻页 / 滚动 |
| `Alt+Enter` | 命令模式（`>`）下换行拼接，组成多行脚本 |
| `Esc` | 隐藏窗口（进程保留，托盘常驻） |
| 行上右键 | 行菜单：复制名称/路径、打开所在目录、置顶/取消置顶、删除（仅文件，进回收站并先确认） |

## 输入路由规则

优先级从高到低：

1. `>` 开头 → 命令模式（`cmd.exe /c`；`>` 单字符显示用法提示）
2. 现存路径 → 直接打开（支持 `~`、`%VAR%`、成对引号；真实文件/目录永远优先）
3. 算术表达式（如 `2+3*4`、`sqrt(2)`）→ 即时计算
4. 网址/邮箱（严格形态，见下节）→ 顶部出「用浏览器打开 …」/「发送邮件到 …」行，Enter 直达
5. 其余文本 → 搜索（应用名/拼音全拼/首字母 + 文件名〔需 Everything〕；纯字母查询同时参与中文文件名拼音匹配）

## 网址/邮箱识别范围

**可识别**（大小写不敏感；输入内不得含空格）：

- `http://`、`https://` 开头的网址；
- `mailto:` 开头或标准邮箱地址（`user@example.com` 形态）；
- 完整四段 IPv4，可带端口与路径（`127.0.0.1`、`192.168.1.1:8080/x`）；
- 常见后缀的裸域名（`baidu.com`、`example.co.uk`），打开时自动补 `https://`。
  后缀白名单（单一来源=程序内置，与代码一致）：
  `com` `cn` `net` `org` `io` `dev` `top` `xyz` `com.cn` `co.jp` `co.uk` `org.cn` `edu` `gov` `app`

**不识别（按普通搜索处理）**——仅列易误解项：

- 两段/三段数字（`1.2.3`、`10.0`）不是 IP，不识别；
- 不在后缀白名单的点号词不识别（如 `readme.txt`、`a.b`），`ftp://` 开头同样不收。

## 配置键全表

### general — 常规

| 键 | 默认 | 说明 |
| --- | --- | --- |
| `general.language` | `"system"` | 界面语言：`system`（跟随系统）/ `zh-CN` / `en` |
| `general.theme` | `"light"` | 主题：`light` / `dark` |
| `general.autostart` | `true` | 开机自启（写 HKCU Run 键） |
| `general.show_on_startup` | `true` | 程序启动时即显示搜索框 |
| `general.hide_on_focus_loss` | `true` | 窗口失焦自动隐藏 |
| `general.ignore_hotkey_fullscreen` | `true` | 检测到全屏应用时暂时屏蔽全局热键 |
| `general.editor_path` | notepad 全路径 | 「编辑」类结果使用的程序；无效值回退 notepad |

### hotkey — 全局热键

| 键 | 默认 | 说明 |
| --- | --- | --- |
| `hotkey.binding` | `"Alt+E"` | 呼出/隐藏热键。支持 字母/数字/F1–F24 + Ctrl/Alt/Shift/Win 组合；可在设置窗「快捷键」页点「录制」直接按下录入；与其他程序冲突时会红显并保持原热键 |

### search — 搜索

| 键 | 默认 | 说明 |
| --- | --- | --- |
| `search.pinyin` | `true` | 拼音全拼/首字母匹配（应用名与中文文件名〔后者需行已进入候选〕；如 `jsq` 命中「计算器」） |
| `search.mode` | `"in"` | 文件搜索语义：`in`（包含）/ `regex`（正则，交由 Everything 执行） |
| `search.max_results` | `50` | 本地结果初始上限（可在结果里「显示更多」渐进展开） |
| `search.debounce_ms` | `50` | 输入防抖毫秒数 |

### everything — Everything 集成（可选）

| 键 | 默认 | 说明 |
| --- | --- | --- |
| `everything.enabled` | `true` | 开启后经本机 Everything 服务查文件；未安装/未运行时其余能力不受影响 |
| `everything.max_results` | `30` | 文件结果条数上限 |

### cmd — 命令模式（`>`）

| 键 | 默认 | 说明 |
| --- | --- | --- |
| `cmd.executable` | `"cmd.exe"` | 命令解释器 |
| `cmd.arguments` | `"/c"` | 解释器前置参数 |
| `cmd.show_console` | `true` | 命令在可见控制台窗口执行 |
| `cmd.working_dir` | `""`（= `%USERPROFILE%`） | 工作目录 |
| `cmd.allow_multiline` | `true` | 允许多行脚本（临时 `.cmd` 执行） |
| `cmd.pause_on_exit` | `false` | 可见控制台执行完是否暂停 |

### ui — 外观与布局

| 键 | 默认 | 说明 |
| --- | --- | --- |
| `ui.width_ratio` | `0.50` | 主窗宽度占工作区宽度比例（0.1–1.0） |
| `ui.top_ratio` | `0.25` | 主窗纵坐标位置比例 |
| `ui.total_height_ratio` | `0.40` | 主窗总高度比例 |
| `ui.font_size` | `18` | 字体大小（逻辑像素，最小 8；行高等几何随之联动） |
| `ui.scrollbar` | `true` | 自绘滚动条开关 |

### history — 输入历史

| 键 | 默认 | 说明 |
| --- | --- | --- |
| `history.last_query` | `"select_all"` | 再次呼出时上次输入的处理：`select_all`（保留并全选，直接输入即替换）/ `keep`（保留，光标在尾）/ `clear`（清空） |

## 写值注意

- TOML 字符串里 Windows 路径需**双反斜杠**（`"C:\\tools\\x.exe"`）或用单引号包裹。
- 程序对用户配置**只读不写**（自动修复仅在内存中），设置窗保存时才写回；手工改错可整段删除
  `config.toml` 让程序重建默认。

## 更多

- 里程碑变更记录见 [CHANGELOG.md](../CHANGELOG.md)。
- 许可：MIT（见 LICENSE）；第三方依赖声明见 [THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md)。
