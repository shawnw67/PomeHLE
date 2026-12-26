# PomeHLE

[简体中文](README.md) | [English](README.en.md)

[![GitHub Release](https://img.shields.io/github/v/release/shawnw67/PomeHLE?style=flat&logo=github&color=1f6feb)](https://github.com/shawnw67/PomeHLE/releases)
[![GitHub Stars](https://img.shields.io/github/stars/shawnw67/PomeHLE?style=flat&logo=github&color=gold)](https://github.com/shawnw67/PomeHLE)
[![GitHub Issues](https://img.shields.io/github/issues/shawnw67/PomeHLE?style=flat&logo=github&color=lightgrey)](https://github.com/shawnw67/PomeHLE/issues)
[![License](https://img.shields.io/github/license/shawnw67/PomeHLE?style=flat&logo=github&color=blue)](LICENSE)
[![Platform](https://img.shields.io/badge/Platform-Android-blue?style=flat)](https://github.com/shawnw67/PomeHLE/releases)

**PomeHLE** 是 [touchHLE](https://github.com/touchHLE/touchHLE) 的非官方分支，面向早期 iOS 游戏，增加了特定游戏兼容修复、Android 启动器、存档导入导出、模拟机型选择及原生手柄支持。

本分支由 [shawnw67](https://github.com/shawnw67) 维护，包含 AI 辅助开发的代码，与上游 touchHLE 独立维护。

## 分支功能

- **游戏适配**：针对 P2G、罪恶都市、Inotia 1 / 2、Resident Evil Mercenaries VS. 和 Dead Rising Mobile 等游戏补充接口、修复兼容问题。
- **Android 启动器**：安装 IPA、长按管理游戏、查看和分享日志，设置页面提供模拟机型、游戏联网和更新检查等选项。
- **存档迁移**：通过 ZIP 导入、导出游戏存档，导入前备份已有存档。
- **机型与分辨率选择**：按屏幕比例自动选择，也可设置全局机型或为单个游戏指定机型。
- **手柄支持**：实现游戏使用的 GameController 接口，已对 P2G 和罪恶都市进行实机测试；保留触屏映射和虚拟光标等输入方式。
- **P2G 画面扩展**：可选扩展横向视野，触控布局保持在中间的 16:9 操作区域；默认模式支持摇杆拖入黑边后继续操作。
- **音频与生命周期修复**：包含 P2G 背景音乐循环、罪恶都市部分音效噪声，以及退出和 Android 切后台恢复等路径的修复。

各版本改动见 [Release 说明](https://github.com/shawnw67/PomeHLE/releases)。[CHANGELOG.md](CHANGELOG.md) 目前主要保留上游历史记录，不是 UF 分支完整的发布日志。

## 兼容范围

PomeHLE 使用高层模拟：执行游戏的 ARM 代码，并自行实现游戏需要的 iOS 系统接口，不需要启动完整的 iOS 系统。

仅支持 **32 位 ARM（armv6 / armv7）应用**。基础兼容范围来自上游的 iPhone OS 2–4 时代应用，本分支为部分 iOS 5 / 6 时代游戏增加了支持；这不代表这些系统版本的所有应用都能运行。

选择 iPhone 5s、iPhone 6 等模拟机型，改变的是设备信息、屏幕尺寸和渲染配置，**不会启用 arm64 模拟，也不会将模拟器升级为对应版本的 iOS**。宽屏和高清资源能否启用，取决于具体 IPA 版本及游戏实现。

| 重点适配游戏 | UF 分支的适配内容 |
| --- | --- |
| 怪物猎人 Portable 2nd G（P2G） | Retina、角色命名输入、存档相关兼容、原生手柄、可选扩展视野、音乐循环 |
| Grand Theft Auto: Vice City | OpenGL ES 2.0、1.4 版本兼容、分辨率适配、音频、原生手柄及退出处理 |
| Inotia 1 / 2 | 游戏运行所需的兼容修复 |
| Resident Evil Mercenaries VS. | 游戏运行、角色渲染及退出相关修复 |
| Dead Rising Mobile | 游戏运行及渲染相关兼容修复 |

同名游戏的不同版本、语言包或修改包可能有不同表现。上述列表不表示所有流程、联网功能和所有设备均已验证。上游的 [应用兼容数据库](https://appdb.touchhle.org/) 可作参考，但不会完整反映本分支的新增适配。

### 适配清单

下图汇总了目前的适配情况：上方为做过专用适配的游戏及其修复内容，下方为随附预设与其他兼容修复涉及的标题。

[历史适配图（2026-11-29）](res/compatibility-2026-11-29.jpg)

## 下载与安装

从本仓库 [Releases](https://github.com/shawnw67/PomeHLE/releases) 下载 Android ARM64 APK。新版发布文件使用 `PomeHLE_vX.Y.Z_Android_AArch64.apk` 命名；旧版安装包保留发布时的名称。

目前仅发布 Android 安装包。macOS、Windows 和 Linux 用户可自行从源码构建。

项目不提供游戏 IPA。请自行准备合法取得且可用于模拟的已解密应用；发行包不包含游戏文件。

### Android

1. 安装 APK 并打开应用。
2. 点击“安装 IPA”，选择 `.ipa` 文件。
3. 在列表中点击游戏启动，长按游戏可打开管理菜单。
4. 通过设置图标调整全局选项，或长按游戏单独选择模拟机型。

PomeHLE 包名为 `org.pomehle.android`，数据目录为：

```text
/storage/emulated/0/Android/data/org.pomehle.android/files/
```

常用子目录：

```text
PomeHLE_apps/          游戏文件
PomeHLE_sandbox/       游戏沙盒与存档
PomeHLE_save_exports/  存档导出目录（选择应用内目录导出时）
PomeHLE_save_backups/  导入前备份的旧存档
```

从 Podroid（`org.podroid.android`）或更早的 UFtouchHLE 迁移时，请先保留旧应用：在旧版长按每款游戏并将存档导出到共享位置，然后在 PomeHLE 中重新导入游戏和对应存档。设置需要重新配置。确认迁移完成后再考虑卸载旧版；新旧包名不同，存档不会自动迁移。较新的 Android 系统可能限制文件管理器访问 `Android/data`，优先使用应用内导入、导出功能。

“允许游戏联网”控制被模拟游戏的网络访问；“自动检查更新”是独立设置。检测到新发行版后，可打开对应下载页面。

### Windows / macOS

打开发布包中的应用，将 `.ipa` 或 `.app` 放入 `PomeHLE_apps` 目录后，通过内置游戏选择器运行。Windows 请先完整解压 ZIP，保留附带的字体、动态库和配置文件。

也可以在终端指定游戏路径：

```powershell
# Windows
.\PomeHLE.exe "路径\游戏.ipa"
```

```sh
# macOS：在包含 PomeHLE 可执行文件和配套资源的目录中运行
./PomeHLE "路径/游戏.ipa"
```

更多参数见 [OPTIONS_HELP.txt](OPTIONS_HELP.txt)，目录安排及构建方式见 [构建文档](dev-docs/building.md)。

## 存档迁移

Android 启动器中长按游戏，选择“导出存档”生成 ZIP。在另一台设备导入同一游戏后，长按游戏选择“导入存档”，再选择该 ZIP。

导入时已有存档会先移入 `PomeHLE_save_backups`。迁移时尽量使用相同游戏版本及相同 Bundle ID；不同地区或版本的存档不保证通用。存档 ZIP 不包含游戏本体。

桌面版游戏数据保存在 `PomeHLE_sandbox` 中。手动迁移前请退出游戏并备份原目录。

## 模拟机型与画面设置

Android 设置支持全局选择“自动”或指定机型，也可以长按游戏单独设置。当前配置包括：

| 机型 | 横屏像素尺寸 |
| --- | --- |
| iPhone 3GS | 480 × 320 |
| iPhone 4 / 4S | 960 × 640 |
| iPhone 5 / 5s | 1136 × 640 |
| iPhone 6 | 1334 × 750 |
| iPhone 6 Plus | 2208 × 1242 |
| iPad 2 | 1024 × 768 |
| iPad Retina | 2048 × 1536 |

这些是模拟屏幕配置，实际游戏渲染尺寸可能不同；不支持对应屏幕的游戏会使用兼容尺寸。更高分辨率会增加渲染开销，也不会增加 IPA 中没有的纹理资源。

`PomeHLE_default_options.txt` 的游戏默认配置和 `PomeHLE_options.txt` 的自定义参数仍然生效，启动器传入的机型选择也会参与最终配置。请以启动日志中的 `Device:` 信息为准。

P2G 的扩展视野可在长按菜单的“画面与按键布局”中选择，通过扩展视野利用更宽的屏幕，并将触控操作区保持在中间。遇到画面或操作异常时可切回默认布局。

## 手柄

通过蓝牙或 USB 将手柄连接到运行模拟器的设备，再启动游戏。已用实际手柄验证 P2G 和罪恶都市原生输入；其他蓝牙或有线手柄取决于系统及 SDL 是否能正确识别其按键和轴。

### P2G：Xbox / 标准布局

| 按键 | 游戏操作 |
| --- | --- |
| 左摇杆 | 移动 |
| 右摇杆 | 镜头 |
| A | 回避（对应 ×） |
| B | 攻击／互动；收武器后采集、剥取（对应 ○） |
| X | 收武器／使用道具（对应 □） |
| Y | 攻击（对应 △） |
| LB | L 键：镜头归位及组合操作 |
| RB | R 键：奔跑及武器相关动作 |
| LT | Select |
| RT | Start |

推满左摇杆是普通移动，奔跑需配合 RB。具体动作随武器和当前状态变化，采集、剥取前通常需要先用 X 收武器。

### 罪恶都市

支持游戏原生手柄路径，左摇杆控制移动，右摇杆控制镜头。其余操作随步行、驾驶等状态变化，以游戏提示为准。支持方向键下 + B 打开地图、方向键上 + B 切换镜头。

其他未使用原生手柄接口的游戏，可以使用触屏映射、虚拟光标或倾斜控制映射，参数见 [OPTIONS_HELP.txt](OPTIONS_HELP.txt)。

## 问题反馈

请向 [本仓库 Issues](https://github.com/shawnw67/PomeHLE/issues) 提供：

- PomeHLE 版本、设备型号和系统版本。
- 游戏名称、版本、Bundle ID，以及模拟机型和画面布局。
- 复现步骤、`PomeHLE_log.txt`，必要时附上 `PomeHLE_log_previous.txt`。
- 画面问题附截图，手柄问题附型号及蓝牙／USB 连接方式。

Android 启动器可查看、分享运行日志；罪恶都市还提供性能和声音对比测试入口。

## 构建与开发

依赖安装及完整流程见 [dev-docs/building.md](dev-docs/building.md)。获取本分支源码：

```sh
git clone --recurse-submodules https://github.com/shawnw67/PomeHLE.git PomeHLE
cd PomeHLE
```

macOS 本地编译与测试：

```sh
export CMAKE_POLICY_VERSION_MINIMUM=3.5
cargo build --release
cargo test --release --lib
python3 dev-scripts/macos-integration-tests.py
```

准备好 Android SDK、NDK、Rust 目标及 Gradle 后，可运行签名脚本：

```sh
dev-scripts/build-android-uf.sh /path/to/your.keystore
```

脚本交互式询问签名密码。请使用自己的密钥；覆盖安装已有发行版需要相同包名和签名证书。

当前只发布 Android APK：本地签名构建，上传到 Release 草稿，审核并填写英文说明后手动发布。

本分支包含 AI 辅助代码。上游 touchHLE 不接受 AI 生成的代码，请勿将本分支代码作为贡献提交到上游。本分支的修改和讨论请留在本仓库。

## 许可证与致谢

touchHLE © 2023–2026 touchHLE project contributors。本分支保留上游及各依赖的版权与许可证声明。

touchHLE 自身源码采用 **Mozilla Public License 2.0**；由于依赖的许可证兼容要求，发行二进制采用 **GNU GPL v3 或更高版本**。附带动态库的条款见 [PomeHLE_dylibs](PomeHLE_dylibs/)。PomeHLE 不附带任何字体：文字使用 App 自带字体或宿主系统已安装的字体绘制。完整依赖版权信息可在应用设置或通过 `--copyright` 参数查看。

感谢上游 touchHLE 及下方所有贡献者，以及 dynarmic、SDL、OpenAL Soft、Symphonia、Rust 生态及所有相关开源项目，也感谢协助测试、反馈问题的用户。

本分支的部分改动由 AI 辅助完成（Anthropic Claude），相关提交带有 `Co-Authored-By` 标注。

### 贡献者

**维护者**

<a href="https://github.com/shawnw67" title="shawnw67"><img src="https://github.com/shawnw67.png?size=96" width="48" height="48" alt="shawnw67"></a>

**本分支 PR 贡献者**

<a href="https://github.com/Dearly-Not-Beloved" title="Dearly-Not-Beloved"><img src="https://github.com/Dearly-Not-Beloved.png?size=96" width="48" height="48" alt="Dearly-Not-Beloved"></a>
<a href="https://github.com/cochi-agent" title="cochi-agent"><img src="https://github.com/cochi-agent.png?size=96" width="48" height="48" alt="cochi-agent"></a>

**问题反馈与测试**

Robert Junn Robillos（Inotia 2 兼容性反馈）

用户 3884917076（MHP2G 大型怪物卡顿反馈）

**AI 协作**（参与了本分支的部分改动）

<a href="https://github.com/claude" title="Claude (AI)"><img src="https://github.com/claude.png?size=96" width="48" height="48" alt="Claude"></a>

DeepSeek V4.1 Flash

**全部代码贡献者（[GitHub Contributors](https://github.com/shawnw67/PomeHLE/graphs/contributors)，含上游 [touchHLE](https://github.com/touchHLE/touchHLE)）**

<a href="https://github.com/ciciplusplus" title="ciciplusplus"><img src="https://github.com/ciciplusplus.png?size=96" width="48" height="48" alt="ciciplusplus"></a>
<a href="https://github.com/hikari-no-yume" title="hikari-no-yume"><img src="https://github.com/hikari-no-yume.png?size=96" width="48" height="48" alt="hikari-no-yume"></a>
<a href="https://github.com/alborrajo" title="alborrajo"><img src="https://github.com/alborrajo.png?size=96" width="48" height="48" alt="alborrajo"></a>
<a href="https://github.com/shawnw67" title="shawnw67"><img src="https://github.com/shawnw67.png?size=96" width="48" height="48" alt="shawnw67"></a>
<a href="https://github.com/abnormalmaps" title="abnormalmaps"><img src="https://github.com/abnormalmaps.png?size=96" width="48" height="48" alt="abnormalmaps"></a>
<a href="https://github.com/acieslewicz" title="acieslewicz"><img src="https://github.com/acieslewicz.png?size=96" width="48" height="48" alt="acieslewicz"></a>
<a href="https://github.com/apexad" title="apexad"><img src="https://github.com/apexad.png?size=96" width="48" height="48" alt="apexad"></a>
<a href="https://github.com/zazatree" title="zazatree"><img src="https://github.com/zazatree.png?size=96" width="48" height="48" alt="zazatree"></a>
<a href="https://github.com/nitinseshadri" title="nitinseshadri"><img src="https://github.com/nitinseshadri.png?size=96" width="48" height="48" alt="nitinseshadri"></a>
<a href="https://github.com/hujerhoe" title="hujerhoe"><img src="https://github.com/hujerhoe.png?size=96" width="48" height="48" alt="hujerhoe"></a>
<a href="https://github.com/teromene" title="teromene"><img src="https://github.com/teromene.png?size=96" width="48" height="48" alt="teromene"></a>
<a href="https://github.com/nighto" title="nighto"><img src="https://github.com/nighto.png?size=96" width="48" height="48" alt="nighto"></a>
<a href="https://github.com/bognarit80" title="bognarit80"><img src="https://github.com/bognarit80.png?size=96" width="48" height="48" alt="bognarit80"></a>
<a href="https://github.com/mcd-3" title="mcd-3"><img src="https://github.com/mcd-3.png?size=96" width="48" height="48" alt="mcd-3"></a>
<a href="https://github.com/KiritoDv" title="KiritoDv"><img src="https://github.com/KiritoDv.png?size=96" width="48" height="48" alt="KiritoDv"></a>
<a href="https://github.com/RMZeroFour" title="RMZeroFour"><img src="https://github.com/RMZeroFour.png?size=96" width="48" height="48" alt="RMZeroFour"></a>
<a href="https://github.com/cochi-agent" title="cochi-agent"><img src="https://github.com/cochi-agent.png?size=96" width="48" height="48" alt="cochi-agent"></a>
<a href="https://github.com/okzyrox" title="okzyrox"><img src="https://github.com/okzyrox.png?size=96" width="48" height="48" alt="okzyrox"></a>
<a href="https://github.com/atasro2" title="atasro2"><img src="https://github.com/atasro2.png?size=96" width="48" height="48" alt="atasro2"></a>
<a href="https://github.com/JCR64" title="JCR64"><img src="https://github.com/JCR64.png?size=96" width="48" height="48" alt="JCR64"></a>
<a href="https://github.com/Skryptonyte" title="Skryptonyte"><img src="https://github.com/Skryptonyte.png?size=96" width="48" height="48" alt="Skryptonyte"></a>
<a href="https://github.com/mistydemeo" title="mistydemeo"><img src="https://github.com/mistydemeo.png?size=96" width="48" height="48" alt="mistydemeo"></a>
<a href="https://github.com/DCNick3" title="DCNick3"><img src="https://github.com/DCNick3.png?size=96" width="48" height="48" alt="DCNick3"></a>
<a href="https://github.com/dylanpdx" title="dylanpdx"><img src="https://github.com/dylanpdx.png?size=96" width="48" height="48" alt="dylanpdx"></a>
<a href="https://github.com/GeffDev" title="GeffDev"><img src="https://github.com/GeffDev.png?size=96" width="48" height="48" alt="GeffDev"></a>
<a href="https://github.com/jagotu" title="jagotu"><img src="https://github.com/jagotu.png?size=96" width="48" height="48" alt="jagotu"></a>
<a href="https://github.com/Dearly-Not-Beloved" title="Dearly-Not-Beloved"><img src="https://github.com/Dearly-Not-Beloved.png?size=96" width="48" height="48" alt="Dearly-Not-Beloved"></a>
<a href="https://github.com/Oscar1640" title="Oscar1640"><img src="https://github.com/Oscar1640.png?size=96" width="48" height="48" alt="Oscar1640"></a>
<a href="https://github.com/Xertes0" title="Xertes0"><img src="https://github.com/Xertes0.png?size=96" width="48" height="48" alt="Xertes0"></a>
<a href="https://github.com/chyyran" title="chyyran"><img src="https://github.com/chyyran.png?size=96" width="48" height="48" alt="chyyran"></a>
<a href="https://github.com/TylerJaacks" title="TylerJaacks"><img src="https://github.com/TylerJaacks.png?size=96" width="48" height="48" alt="TylerJaacks"></a>
<a href="https://github.com/celerizer" title="celerizer"><img src="https://github.com/celerizer.png?size=96" width="48" height="48" alt="celerizer"></a>
<a href="https://github.com/upintheairsheep" title="upintheairsheep"><img src="https://github.com/upintheairsheep.png?size=96" width="48" height="48" alt="upintheairsheep"></a>

本项目与 Apple Inc. 无关联，也未获其背书。iPhone、iOS、iPod touch 和 iPad 等名称属于其各自权利人。请仅运行合法取得的软件。
