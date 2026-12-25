<div align="center">

<img src="docs/images/icon.png" alt="Magpie 图标" width="96">

# Magpie

**相机卡拷贝校验与选片工具，适用于 Windows。**

[下载](https://github.com/ELjagi623/Magpie/releases/latest) · [功能](#功能) · [开始使用](#开始使用) · [从源码构建](#从源码构建)

[English](README.md) · **简体中文**

</div>

Magpie 把存储卡拷贝到按日期命名的项目文件夹，逐个文件校验，并告诉你哪些已经备份过。拷完可以直接在同一个窗口里评级选片。所有处理都在本机完成。

![备份对比与拷贝设置](docs/images/copy.png)

## 功能

### 拷卡

- **自动识别**常见相机的存储结构（DCIM、索尼 XAVC 与 XDCAM、AVCHD、佳能 Cinema），也可以手动添加磁盘或文件夹
- **拷贝即校验**：每个目标文件重新从磁盘读出并比对哈希（默认 BLAKE3）
- **备份对比**：区分新素材、已备份、选片时已删除、曾拷贝但本地未找到
- **按拍摄日期拷贝**；一张卡上有多次拍摄时，可以分到多个项目
- **暂停、继续、取消**：取消只删除本次写入的文件；中断的拷贝可以续传
- **绝不覆盖**已有文件，拷贝过程中只读取存储卡

![已暂停的拷贝](docs/images/copying.png)

### 文件夹结构

默认全部存入一个文件夹，也可以保留卡内原目录，或自定义模板：在节点编辑器里把文件类型连到文件夹。使用多台相机时，按拍摄信息区分相机并分开存放。

![文件夹结构编辑器](docs/images/folder-structure.png)

### 选片

- 网格、列表、单张视图，支持全屏预览
- 星级、色标，按类型、相机、日期、镜头等筛选
- RAW 与 JPEG 之间同步标记
- 失焦筛查（试验性）
- 删除的照片进回收站

![选片界面](docs/images/cull.png)

<sub>截图为英文界面，软件支持中文；图中照片是程序生成的示例图。</sub>

## 开始使用

系统要求：Windows 10 或 11（64 位）。

1. 从[最新版本](https://github.com/ELjagi623/Magpie/releases/latest)下载 `Magpie_<版本号>_x64-setup.exe` 并运行。
2. 首次启动时选择素材存放位置。
3. 插入存储卡，填写项目名称，点击**开始拷贝**。
4. 校验通过后，可在同一页面清卡，或切换到**选片**。

> [!NOTE]
> 安装包没有代码签名。如果 Windows 提示“已保护你的电脑”，点**更多信息 → 仍要运行**。界面依赖 WebView2（Windows 11 自带），缺少时安装程序会联网下载。

> [!WARNING]
> 目前是早期版本。快速格式化尚未在真实存储卡上测试过，暂停、取消和拷贝中拔卡也还没有在真机上验证。请先用不重要的卡试用，清卡前确认备份完整。

## 文件处理方式

| 情况 | 处理 |
| --- | --- |
| 目标位置已有同名文件 | 内容相同则跳过，内容不同则自动加后缀 |
| 文件校验失败 | 列出失败的文件，可以重新拷贝 |
| 清卡 | 可选删除素材文件或快速格式化；没有确认备份的文件会列出数量，需要额外确认 |
| 项目文件夹 | 只有你的素材，以及给 RAW 打分后生成的 XMP 文件。设置、记录和校验清单保存在用户目录 |

## 从源码构建

需要：最新稳定版 [Rust](https://rustup.rs/)（含 MSVC 生成工具）和 WebView2。

```powershell
git clone https://github.com/ELjagi623/Magpie.git
cd Magpie
cargo install tauri-cli --version "^2" --locked
cargo tauri build
```

安装包生成在 `target\release\bundle\nsis\`。开发运行用 `cargo tauri dev`，测试用 `cargo test --workspace`。

| 目录 | 内容 |
| --- | --- |
| `crates/core` | 识别、拷贝、校验、备份对比、选片、清卡 |
| `crates/platform` | Windows 磁盘接口，以及测试用的模拟实现 |
| `crates/cli` | 命令行入口 |
| `app/src-tauri` | [Tauri 2](https://tauri.app/) 外壳 |
| `app/ui` | 原生 HTML、CSS、JavaScript 界面 |
