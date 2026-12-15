# YuoClipRust

Windows 11 x64 原生剪贴板管理器。操作习惯和图文瀑布流沿用 YuoClip，标题栏、搜索、可折叠导航和设置卡片参考同工作区 YuoTaskManager。程序逻辑和界面用 Rust 实现，直接调用 Win32 / GDI / DWM，SQLite 静态编入，不启动原版 YuoClip 或 YuoTaskManager，不使用 WPF、浏览器或 WebView。

## 直接使用

1. 双击 `dist\YuoClipRust.exe`。首次启动是空库，默认开始监听之后的复制操作，不抓取打开程序之前的剪贴板内容。关闭管理器会保留托盘进程；托盘左键打开管理器，右键可以暂停监听、设置或退出。
2. 在编辑器中复制内容，按 **Ctrl + 反引号**（通常是 Esc 下方的键）打开光标附近的快速面板。若旧版也在运行，它可能占用了同一快捷键。退出旧版或在 **设置 → 全局快捷键** 录制其他组合即可。
3. 直接输入关键词，按 ↑ / ↓ 选择并回车，或单击一条记录。Ctrl + 1～9 对应当前筛选结果的前九项。Esc 收起。快速面板被其他窗口抢走焦点时会收起，编辑中的内容不会因切换应用直接消失。
4. 需要迁移时，建议先退出原程序并备份。选择 **数据管理 → 导入旧版 YuoClip 或 Ditto**，手动指定旧版 `%LOCALAPPDATA%\YuoClip\yuoclip.db`、备份 `.db`、Ditto 数据库或 gzip `.zdb`。不自动接管或替换旧库。导入按内容合并，保留当前设置，重复导入会累加复制次数；旧库的分组按名称映射，不复制旧版设置和没有记录的空分组。

## 界面

以下为自动化测试中由程序实际绘制的界面，使用临时示例数据。图中截取 GDI 后备缓冲区，不含 DWM 外框和系统原生搜索输入框内的文字。

![管理器](docs/manager.png)

[快速面板](docs/quick.png) · [浅色右键菜单](docs/menu-light.png) · [深色右键菜单](docs/menu-dark.png) · [深色设置](docs/settings.png)

管理器和快速面板从创建时起就不带系统标题栏。调整窗口宽度时，卡片按顺序排到当前最短的一列。文字按内容预览一到三行，十六进制颜色显示色块，图片等比缩放，GIF 在列表里只显示首帧。快速面板默认 680 × 520，保留用户已保存的尺寸，前九张卡片显示快捷编号。

右键卡片打开记录操作，工具栏的“…”打开管理操作。右键分组、输入框、托盘及应用下拉菜单跟随明暗主题，支持方向键、回车、Esc 和长菜单滚动。**设置 → 常规 → 卡片悬停操作** 可开启复制、置顶、删除按钮，默认关闭，避免在快速粘贴时误触。

## 常用操作

| 操作 | 方式 |
| --- | --- |
| 搜索 | Ctrl+F 或 F3，匹配标题、正文、来源和文件路径；使用原生编辑框支持中文输入法 |
| 分类 / 筛选 | 左侧切换历史、置顶和类型；工具栏“筛选”可按时间、类型和置顶状态过滤，也能选择排序方式 |
| 新建 / 编辑 | Ctrl+N 或 F2；Tab 切换标题与正文，Ctrl+S 或 Ctrl+Enter 保存。编辑正文时会移除不再匹配的 HTML/RTF 表示 |
| 预览 | 管理器内按空格，或右键 → 预览。双击文本编辑，双击图片、音频或文件打开预览。音频在预览页点播放 / 停止 |
| 多选 | Ctrl 单击增减、Shift 单击选择已加载的连续范围；Ctrl+C 将多条文本按列表顺序用换行拼接；纯文件列表可合并，混合类型退回第一项 |
| 置顶 / 删除 | Ctrl+P 切换置顶，Del 删除。多选和置顶删除会确认。编辑框有焦点时优先编辑文字 |
| 分组 | 左栏“我的分组”旁的 + 新建，右键分组重命名、删除或录制分组快捷键；录制时 Delete 清除分组快捷键；选中记录右键可移动到分组 |
| 拖放 | 向管理器拖入本地文件或目录；在当前分组创建记录。图片保留原始编码，小文本同时存正文，音频和普通文件保留路径。不会自动读取历史中引用的任意文件 |
| 主题与捕获 | Ctrl+逗号进入设置。支持跟随系统 / 浅色 / 深色、强调色、快速面板背景、开机自启、排除进程、格式开关、容量及条数上限 |

## 数据与边界

- **数据独立**：默认 `%LOCALAPPDATA%\YuoClipRust\history.db` 和 `preferences.json`。可通过 `YUOCLIPRUST_DATA` 指定单独目录，按目录单实例。`--tray` 静默启动。不会读取旧版 `YUOCLIP_DATA`。开机启动仅在你主动打开后写入 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的 `YuoClipRust` 项；移动 EXE 前请先关闭开机启动。
- **隐私**：记录和备份在本地以未加密 SQLite 保存，不上传。按敏感标记和排除进程跳过捕获，但不是所有应用都会标记敏感内容。复制机密前请暂停监听或排除对应程序。清空历史不是磁盘安全擦除。备份不包含原文件本体、偏好设置或快捷键。
- **粘贴**：纯文本不超过 20 个 UTF-16 代码单元且无控制符时，优先使用 Unicode 直接输入。连续再选相同记录或其他格式会回写系统剪贴板并尝试 Ctrl+V，不恢复旧剪贴板。窗口、进程、线程或焦点不匹配时不发送按键，改为仅复制。若排队期间已有更新的剪贴板内容则取消旧写入。UAC 高权限窗口及不接受模拟输入的应用可能需手动粘贴。
- **格式与容量**：支持 Unicode、HTML、RTF、PNG/GIF、DIB/DIBV5、文件列表、WAVE 和可转移的注册格式，不保存进程私有句柄。历史文件回写指定复制意图，不重放剪切。自动捕获默认每条 16 MiB，最多 128 MiB。默认保留 5,000 条普通记录；置顶及分组记录受保护，导入大库前建议先调整上限。图片预览单边上限 16,384，总计不超过 16 Mi 像素，GIF 预览最多 120 帧、64 MiB。音频通过 Windows 系统 MCI 播放，可用格式取决于本机解码器和原文件是否还存在。
- **存储**：SQLite WAL + 参数化查询。摘要、全文检索和二进制内容分表，BLAKE3 去重，180 条分页。剪贴板 I/O、数据库写入、媒体解码分属工作线程。过滤输入防抖 120 ms，过期查询结果不会覆盖新结果。Rust 备份使用 SQLite 在线快照，导入使用事务，不直接用外部文件覆盖当前数据库。
- **瀑布流性能**：分页时只读 PNG、GIF、DIB 等图片的文件头以预留高度，未知比例使用固定占位并等比显示。保留访问过的卡片坐标，滚动时二分查找可见区域，不为每条历史创建控件。仅解码可见缩略图，优先大图预览和快速面板，丢弃过时的排队请求。两窗共享 360 像素长边的缩略图缓存，保留 128 个结果，超出时优先保留仍可见的图。仅为屏幕内的图复用缩放后的位图。

## 构建和验证

安装稳定版 Rust 的 `x86_64-pc-windows-msvc` 工具链、Visual Studio C++ 生成工具、Windows SDK。在本目录运行：

```powershell
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\build.ps1
```

`build.ps1` 先运行 `cargo test --locked`，然后静态链接 MSVC 运行库，输出 `dist\YuoClipRust.exe` 和 SHA-256。普通 `cargo build --release` 供本机开发，不保证静态链接运行库。

默认测试使用合成数据和临时库。`app::tests::desktop_workflow` 使用独立 Windows 桌面，不读写日常剪贴板。可选的 `app::tests::windows_workflow` 需要有创建独立窗口站的权限，它仅在确认站点非交互且剪贴板为空后才操作测试剪贴板，不发送真实按键。请单独运行：

```powershell
cargo test --locked --bin YuoClipRust -- --ignored --exact app::tests::windows_workflow
```

如只想看界面而不启用全局热键、托盘或剪贴板监听，使用独立的临时目录：

```powershell
$env:YUOCLIPRUST_DATA = Join-Path $env:TEMP ('YuoClip-demo-' + [guid]::NewGuid())
.\dist\YuoClipRust.exe --isolated
Remove-Item Env:YUOCLIPRUST_DATA
```

Windows 接口参考：[窗口站和剪贴板隔离](https://learn.microsoft.com/en-us/windows/win32/winstation/window-stations) · [创建窗口站的权限](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-createwindowstationw) · [Shell 文件复制和剪切语义](https://learn.microsoft.com/en-us/windows/win32/shell/clipboard)。
