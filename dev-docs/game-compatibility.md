# 游戏适配记录

以实际运行证据评级。L0 无法加载，L1 进程启动，L2 启动画面，
L3 主菜单，L4 进入实际游戏，L5 核心玩法基本正常，L6 稳定游玩且
主要功能正常，L7 性能、画面、音频、存档等均达到预期。未验证写
「未评级」。进入菜单不代表已完成适配。

## 红色警戒 iPhone 1.7.0

- 包名 `com.ea.candcra.row`，ARMv7，`cryptid=0`。IPA 解压成
  `Red Alert.app` 后导入华为测试机，确认 `Info.plist`、可执行文件和
  103,553,477 字节的 `data.vfs` 在位。
- 本轮已验证到 L3。华为用现有签名 APK `v1.3.2-6-ga2f6eda3`
  启动同一份解压游戏。正常启动时，客户机日志显示 `zh-Hans` 被
  筛掉并回退为 `en`，截图确认主菜单为英文。
- 对照仅加 `--preferred-languages=zh-Hans`，原 APK 日志确认收到
  `zh-Hans`。截图确认主菜单、战役和遭遇战等按钮显示为简体中文。
  这证明资源可用，未验证进入战役或实际操作。
- 设备解锁后，导入目录曾因 IPA 中的目录权限为 0700 而无法遍历。
  仅为这份测试副本补足读取和遍历权限后，游戏成功启动。
- 资源表只列出英、法、意、德、西、日六种语言的 `.lproj`，但
  `data.vfs` 内确有简体中文菜单和战役文本，可执行文件引用
  `AppleLanguages` 与 `zh-Hans`。当前根因判断是
  `NSLocale` 的目录筛选丢弃了中文，`NSUserDefaults` 因而把英文
  作为 `AppleLanguages` 提供给游戏。
- 工作区已有按包名、版本和资源大小验证的修复，保留既有回退。
  上一轮在干净构建目录运行的 Rust 单元测试为 307 项通过、1 项跳过。
- RA-001 初稿：CodeBuddy CLI 2.188.1 在隔离的公开源码快照中
  修改了语言筛选，报告其临时逻辑测试 11 项通过，未编译完整项目。
  Codex 审查为 REVISE。候选漏校验 `1.7.0`，还接收了未经实机
  验证的其他中文标签，且会在不需要中文时额外读取文件元数据。
- RA-001-R1：CodeBuddy 补上版本校验和精确 `zh-Hans` 匹配。
  隔离副本通过格式检查，临时 Rust 匹配用例报告 10 项通过。
  Codex 独立比对差异，并采用该判断，简化了额外常量和日志。
  RA-001 简体中文主菜单修复验收为 PASS，游戏兼容性评级仍是 L3。
- 本地验证：最终代码格式检查通过，Rust 单元测试 307 项通过、
  1 项跳过。独立 Android APK 构建成功，包名为
  `org.pomehle.android.hyperhlesync`，未打包 IPA。Gradle 首次打包
  误取旧目录中的原生库，已用新库重打包。APK 验证签名通过，
  解包的 `libPomeHLE.so` 与本次编译产物逐字节一致。
- 2026-12-03 华为 SUP-AL90a 验收：安装独立测试 APK 后，将已解压的
  游戏复制到测试版库。经启动器的快捷方式入口走统一启动方法，
  未传 `--preferred-languages`。运行日志显示系统偏好为
  `["zh-Hans"]`，截图确认主菜单显示「战役」「遭遇战」「选项」。
- 仍待用户验证实际战役、画面、音频、触控与存档。其他语言在修复
  版上未复测。
- RA-002 音频排查：用户在华为报告多处有杂音。运行日志确认旧版
  AudioQueue 兼容逻辑将音乐队列固定为 44.1 kHz 双声道 PCM。
  从同一份已解压 `.app` 检查到 3 首 MP3 是 44.1 kHz，
  `JapanCombat2Triumphal.mp3` 是 48 kHz。固定采样率会让该曲目
  播放偏慢、音调偏低。97 个 FX WAV 样本均为 11.025 kHz、
  8 位单声道，不能用上述音乐采样率差异解释全部反馈。
- 华为现有日志未报告解码失败，现场读取的 Android 混音欠载计数
  为零。游戏 AudioQueue 自身的断流重启只写调试日志，仍需在杂音
  出现时区分音乐和音效，并核对队列重启与实际送出的音频样本。

## 剩余游戏适配批次 B01

2026-12-03。目标 L6 以上。基线使用华为 SUP-AL90a 上的独立测试版
`org.pomehle.android.hyperhlesync`（`v1.3.2-7-gb7e0f056`）。通过启动器的
快捷方式入口打开解压后的 `.app`。实机触控和按键由用户操作。五个
候选文件均包含 `cryptid=0` 的受支持 ARM 切片。

| 游戏 | 本地版本 | 切片 | 真机实测评级 / macOS 验证 | 当前任务 |
| --- | --- | --- | --- | --- |
| Driver | 1.1.1 | ARMv6 | 真机 **L4**（Sharegroup FBO 修复后进入标题与主菜单，开始比赛并实际驾驶，撞墙与引擎音效正常） | 待验证存档与长期稳定性 |
| Real Racing 2 | 未记录 | ARMv7 | 真机 **L4**（RR2-001 修复后越过加载页进入主菜单，用户确认进入比赛正常） | 待验证赛事音乐、存档与长期稳定性 |
| Dungeon Hunter 2 | 1.0.0（repack） | ARMv6、ARMv7 | 真机 **L4**（用户操作进入游玩界面，确认一切正常） | 待验证存档、长期稳定性（P0001 已清零） |
| N.O.V.A. 3 | 1.0.5 | ARMv7 | 真机 **L5**（用户确认进入关卡并能操作，移动射击正常） | 待验证存档和长期稳定性（P0001 已清零） |
| Modern Combat 4 | 1.2.1 | ARMv7 | 真机 **L4**（进入「任务1 血红峰会」并可战斗；音频断续已修复并试听确认） | 待验证存档与长期稳定性（P0001 曾清零，残留 S0012 待观察） |
| 艾诺迪亚 3 | 1.4.6 | ARMv7、ARM64 | 真机 **L5**（战斗移动、攻击及存档读取正常） | 待验证其他玩法和长期稳定性 |
| Sacred Odyssey | 1.0.0 | ARMv7 | 真机 **L4**（用户操作进入游玩界面，确认一切正常） | 待验证存档、长期稳定性 |
| 9mm | 1.0.3 | ARMv7 | 真机 **L4**（用户操作进入游玩界面，确认一切正常） | 待验证存档、长期稳定性（P0001 已清零） |
| Real Racing 3 | 4.0.5 | ARMv7 | 真机 **L5**（RR3-001 修复后进入赛车学校引导并实际开赛，用户确认游玩无问题） | 待抽查长时间稳定性 |

- COMPAT-B01 PASS。CodeBuddy CLI 2.188.1 在隔离副本制作只读日志摘要，
  用三组模拟输入检查正常情况、未解析符号和明确崩溃。Lead 复核脚本，
  并用华为实际的 Driver 和艾诺迪亚 3 日志核对了输出。截图另行验收。
- 导入副本需允许应用读取。在华为上通过 ADB 导入时，ZIP 内原始 0700
  目录仅增加组权限仍会导致 `Could not read Info.plist: Permission denied`。
  仅对独立测试版中的新 `.app` 副本 `chmod -R a+rX` 后可正常读取。
- DH2-001。Android 解压报 `file005625.dat: Inconsistent information`。
  对本地源 IPA 的 11,336 个 ZIP 条目逐一读取发现 43 个错误，包含 CRC
  不匹配、无效压缩块和损坏的本地文件头。完整包到位后先校验再导入。
- INOTIA3-001。客体依赖 `/usr/lib/libc++.1.dylib` 和
  `/usr/lib/libstdc++.6.dylib`。PomeHLE 增补版本化 GNU 库，随后按
  两个安装名重复加载同一资源及同一地址 `0x3748a000`，触发
  `src/mem.rs:888 AddressUnavailable`。CodeBuddy 初版按底层资源去重。
  Lead 审查为 REVISE，要求初始化依赖也能解析被去重的别名。
- OBJC-001。两款游戏均触发 `src/objc/objects.rs:283`。Lead 独立解析
  `__objc_classlist`，N.O.V.A. 3 的第 29、49 项和 Modern Combat 4 的
  第 30、50 项分别重复了同一个 `GLLiveUtil` 类指针（从 0 起算）。修复
  范围是同一 Mach-O 内重复的地址，类名相同的不同对象仍按原规则处理。
- DRIVER-001 INVESTIGATE。日志显示 `render00.m4v` 开始播放并结束。
  素材检查为 480×320 H.264，视频 63.764 秒、AAC 64.555 秒。启动后
  12 秒截图为黑底和 Skip，播放结束后仍为黑底。后续须区分开场渲染和
  切换主菜单两段行为，拿到触控与实际游玩证据后再提高评级。
  用户在华为点 Skip 后仍黑屏，同次日志已有 `stop` 和
  `Movie playback finished`。备用 GLES1-on-GL2 在本机 EGL 上无法
  建立上下文，未获得另一渲染路径的对照画面。
- DRIVER-002 PASS（真机画面验证）。黑屏根因是 Sharegroup 内的
  framebuffer object 共享：主线程在 context A 里 `glGenFramebuffers`，
  把 `renderbufferStorage:fromDrawable:` 得到的 renderbuffer 作颜色附件，
  再建 320×480 的 `GL_DEPTH_COMPONENT16_OES` 深度附件；渲染线程在
  context B（`initWithAPI:sharegroup:` 传入 context A）里直接
  `glBindFramebufferOES(1)` 绘制。原生 GLES 的 FBO 不跨 context 共享，
  context B 里的名字 1 是空对象，`glCheckFramebufferStatus` 返回
  `0x8CD7`（INCOMPLETE_MISSING_ATTACHMENT），随后每个 `glClear` /
  `glDrawArrays` 都报 `0x506`（INVALID_FRAMEBUFFER_OPERATION），
  视频期间和视频之后都是黑屏，与 Skip 无关（`--print-fps` 显示渲染线程
  恢复后 55 FPS，只是在往坏掉的 FBO 里画）。
  修复：`gles_guest.rs` 按 sharegroup 记录每个 framebuffer 名字的附件
  配置（颜色/深度/模板，renderbuffer 或 texture），其它 context 绑定同名
  framebuffer 时重放附件并按版本号缓存；新增 `--trace-fbo` 诊断开关，
  `--trace-gl-errors` 遇到 0x506 时同时打印绑定的 framebuffer 和完整性
  状态。真机复测：启动无 0x506，视频播放正常，结束后进入 Driver 标题
  画面；用户触摸后进入主菜单并开始比赛，行驶、撞墙和音效均正常，
  评级升到 **L4**。
- DRIVER-003（语言）。这版 Driver 的标题与菜单默认日文。模拟器已按
  `NSLocale` 上报 `["en"]`，`--preferred-languages=fr` 实测游戏仍全日文，
  说明它不跟随 iOS 语言：文本在 `texts.bar`（英/法/日等多语言块），
  前端 `MenuMainT1.swf` 带 `Lang1`–`Lang6` 语言菜单
  （`FSCommand:en/fr/gr/it/sp/jp`），选择结果存在
  `Documents/config.dat`。要英文需在游戏内 Options → Language 切换。

### B01 第一轮修复和复测

- INOTIA3-001-R1 PASS。保留底层库资源的首个加载名，初始化排序按
  相同资源身份解析别名。Lead 复核完整 Rust crate，四个相关回归用例
  通过。华为日志确认 GNU C++ 只加载一次，且在游戏初始化前完成。
- OBJC-001 PASS。只跳过同一镜像里指向相同描述符的重复项，保留
  已登记对象的唯一性检查。实机两款 Gameloft 游戏均越过原崩溃点，
  日志展现 `CPU emulation begins now.`。
- 验证工具：Rust 311 项通过、1 项跳过，格式检查通过。先在临时目录
  运行生成的测试二进制，避免回环网络和根目录日志写权限影响结果。
  Android APK 与新编译 SO 逐字节核对，签名校验后安装华为，显示
  `Success`。红警由正常入口再次进入简体中文主菜单，维持 L3。
- INOTIA3-002。艾诺迪亚 3 已到客体初始化（至少 L1），下一崩溃为
  `NSBundle pathForResource:ofType:inDirectory:forLocalization:`
  未实现。CodeBuddy 负责补齐通用资源查找。
- NOVA3-002。N.O.V.A. 3 进入应用启动并创建 GLES 2 上下文（至少
  L1）。PC `0x35d31c` 解引用空地址，上游读出的 `0x7a4948` 是
  `_EAAccessoryDidConnectNotification` 的未链接槽。CodeBuddy 补齐
  ExternalAccessory 三项公开通知常量，待实机复测。
- MC4-001 PASS（实机验证）。`adapt_legacy_gnu_string_copy_constructor` 在华为上生效，日志确认越过静态初始化并进入 `didFinishLsdsaunchingNotificationReceived`。下一步在 `src/libc/sysctl.rs:176` 触发 `Unknown sysctl parameter (6, 4)`。
- MC4-002 PASS（待实机复测）。CodeBuddy 在 `src/libc/sysctl.rs` 补齐 `CTL_HW / HW_BYTEORDER (6, 4)`（`hw.byteorder = 1234`）及单元测试，Lead 独立审查通过。
- DRIVER-001-INV / DRIVER-001 PASS（待实机复测）。CodeBuddy 分析 `Driver` 二进制确认 `-[HeadBandClass LoadAndPlayMovie:]` 仅在 `MPMoviePlayerPlaybackDidFinishNotification` 回调中清零 `isMoviePlaying`（`0x377620`），而 Skip 调用 `[mMoviePlayer stop]` 时 `movie_player.rs` 传入 `notify: false` 导致 `_PlayRender` 线程在 `sleep(1)` 永久挂起。CodeBuddy 已修改 `src/frameworks/media_player/movie_player.rs`：`-stop` 停止活跃播放时投递结束通知、`-play` 重入同一 player 时不误发通知（兼容 NOVA2）、`-dealloc` 清理待发通知队列防悬垂指针，Lead 独立审查通过。
- DH2-001 UNBLOCKED & DH2-002 PASS（待实机复测）。`DungeonHunter2_v1.0.0_armv6+armv7_repack.ipa` 校验 11,352 项 0 错误，`cryptid=0`，已解压至华为 `DungeonHunter2.app`。基线运行显示已进入 GLES2 绘制，随后在 Gameloft 开场视频处因缺失 `-[UIViewController presentMoviePlayerViewControllerAnimated:]` 崩溃。CodeBuddy 已在 `src/frameworks/uikit/ui_view_controller.rs` 补齐该通用方法并处理 `shouldAutoplay`，Lead 独立审查通过。
- INOTIA3-002 PASS（实机验证）& INOTIA3-003 PASS（待实机复测）。艾诺迪亚 3 越过 `NSBundle` 查找并完成 GLES1 首帧绘制，随后在 `src/frameworks/foundation/ns_string.rs:132` 因非法 UTF-8 字节 `"zh-s\xff"` 触发 `.unwrap()` panic。CodeBuddy 将 `StringHostObject::decode` 改为返回 `Option` 并在 4 处 `initWith...:` 调用方失败时 `release` 后返回 `nil`（符合真实 iOS 行为），Lead 独立审查通过。
- NOVA3-002 PASS（实机验证）& NOVA3-003 PASS（待实机复测）。N.O.V.A. 3 越过通知常量后在启动阶段调用 `[EAAccessoryManager sharedAccessoryManager]` 崩溃。CodeBuddy 在 `src/frameworks/external_accessory.rs` 与 `src/frameworks.rs` 实现 `EAAccessoryManager` 单例（`connectedAccessories` 返回空数组）与 `EAAccessory` 类，Lead 清理未用导入和多余 `retain` 后审查通过。
- Sacred Odyssey（`KnightOdysseyFull.app`，`com.gameloft.KnightOdysseyFullEU` v1.0.0，ARMv7，`cryptid=0`）。`unzip -t` 9,466 项 0 错误，已解压至华为设备。现有测试版 APK 基线运行 15 秒无崩溃，完成 GLES2 3D 索引绘制（`glDrawElements count=1512`），日志有 `ProfileCOMMON_emul_{VS,FS}.glsl` 不存在警告，待实机目视画面与触控评级。
- 9MM-001 & 9MM-002 PASS（待实机复测）。`9mm_v1.0.3_armv7.ipa`（`com.gameloft.9mm` v1.0.3，ARMv7，`cryptid=0`）校验 206 项 0 错误，已解压至华为 `a9mm.app`。基线运行在 `sysctl(len=6)` 返回 -1 后于 `_strcpy` 触发空指针（`PC=0x3f4ad0, LR=0x106fe9`）。CodeBuddy 反汇编确认 `+[AppController getMacAddress]` 查询 `{CTL_NET(4), PF_ROUTE(17), 0, AF_LINK(18), NET_RT_IFLIST(3), if_nametoindex("en0")}` 失败后返回 `nil`，调用方未判空直接 `strcpy`。CodeBuddy 已在 `src/libc/sysctl.rs` 按 32 位 Darwin 标准布局实现 `if_msghdr`（`0x70`）+ `sockaddr_dl`（`0x14`）虚拟链路记录及单元测试，Lead 独立审查通过。
- B01 macOS 快速闭环（第 2–5 轮）：按用户建议先在 macOS 本地编译试跑并连续剥离多层启动/API 崩溃：
  - `MC4-003` / `MC4-004` / `MC4-005` PASS：在 `src/libc/sysctl.rs` 补齐 Darwin `CTL_HW` 剩余标准项（`HW_MACHINE_ARCH(12)`、`HW_L2SETTINGS(19)`、`HW_L2CACHESIZE(20)` 等）与 `CTL_KERN / KERN_BOOTTIME(1, 21)` 32 位 `timeval`；`MC4-006` PASS：在 `src/libc/arpa/inet.rs` 按 POSIX 规范修复 `inet_pton` 对非 IP 字符串返回 `0`（并支持 `AF_INET6`）而非 `.unwrap()` panic。Modern Combat 4 在 macOS 首次进入 GLES2 并存活 15 秒。
  - `NOVA3-004` PASS：在 `src/frameworks/uikit/ui_application.rs` 补齐 `-[UIApplication enabledRemoteNotificationTypes]` 返回 `0`。N.O.V.A. 3 在 macOS 存活 15 秒。
  - `9MM-003` PASS：在 `src/frameworks/foundation/ns_set.rs` 补齐 `+[NSSet setWithSet:]` 与 `initWithSet:`。9mm 在 macOS 播完片头并进入 GLES2 绘制，存活 15 秒。
  - `INOTIA3-004` / `INOTIA3-005` / `INOTIA3-006` / `INOTIA3-007` PASS：依次修复 `-[NSString initWithString:nil]` 防宿主 panic、`-[UIDevice identifierForVendor]` 返回稳定 `NSUUID`、`class_getMethodImplementation`/`class_replaceMethod` 复用 `imp_to_guest_ptr` 支持宿主 IMP、以及在 `src/frameworks/foundation/ns_http_cookie_storage.rs` + `src/frameworks/foundation.rs` 导出全部 13 个标准 `_NSHTTPCookie*` 常量（同时消除 DH2/SO/9mm 的未链接符号）。艾诺迪亚 3 在 macOS 存活 15 秒。
  - `GLES2-SHADER-001` PASS：在 `src/gles/gles2_glsl.rs` 将桌面 GLSL 1.20 `#if/#elif` 条件中的 `GL_ES`/`GL_FRAGMENT_PRECISION_HIGH` 替换为 `1`（NOVA3 macOS 着色器编译报错由 17 降至 0）；在 `src/gles/gles2_native.rs` 调整顶部预处理指令与注入 `precision` 的顺序，避免条件 `#extension` 落在非预处理语句后导致 Android 严格驱动报错（DH2 Shader 26）。
- 2026-12-03 华为 `SUP-AL90a` 实机验证（`org.pomehle.android.hyperhlesync`，`libPomeHLE.so` SHA-256 `60785fae…b5b4f` 三方核对一致）：
  - **5 款无崩溃达 L2**：`Dungeon Hunter 2`、`N.O.V.A. 3`、`9mm`、`Sacred Odyssey` 均完整渲染出标题画面（其中 DH2/9mm/SO 均显示中文「触摸屏幕继续」），`Driver` 开场视频 `render00.m4v` 正常出画面（不再黑屏）。注：DH2（2 个）、NOVA3（1 个）、9mm（1 个）仍有 `P0001: Extension directive must occur before any non-preprocessor tokens` 警告，不影响标题画面，进入 3D 关卡前需关注。
  - **2 款出启动画面后触发深层 API 缺口并已在 macOS 加长验证清零**：
    - `INOTIA3-008` PASS：华为显示森林「Now Loading…」后报 `NSHTTPCookie cookieWithProperties:` 未实现。CodeBuddy 在 `src/frameworks/foundation/ns_http_cookie_storage.rs` 补齐 `NSHTTPCookie` 类实现；macOS 复测 **30 秒零 panic**。
    - `MC4-007` PASS：华为显示 Gameloft Logo 后报 `NSLocale displayNameForKey:value:` 未实现。CodeBuddy 在 `src/frameworks/foundation/ns_locale.rs` 实现该方法。
    - `MC4-008` PASS：macOS 30 秒复测暴露 `std::basic_stringstream::C1` 同样受旧版 GNU `libstdc++` ARM32 ABI 返回值问题影响（破坏 `r0` 致 `ostream&` 为 `0x8`）。将 `src/mach_o.rs` 单函数补丁推广为 `adapt_legacy_gnu_cxx_ctors_dtors`，统一桥接内置 GNU `libstdc++` 的 654 个非栈传参 `C1/C2/D1/D2` 符号。
    - `MC4-009` PASS：macOS 40 秒复测暴露 39.3 秒时缺失 `_fabsf`，在 `src/libc/math.rs` 补齐 `fabsf`。macOS 复测 **45 秒零 panic**，播完片头并提交 `glDrawArrays` 与 `glDrawElements`。
- 2026-12-03 华为 `SUP-AL90a` 第二轮验证（`libPomeHLE.so` SHA-256 `8e92706f…88409`）：
  - `INOTIA3-009` PASS：艾诺迪亚 3 已在真机完整渲染出标题画面（「THE CHRONICLES OF INOTIA III — Touch to Start — V.1.4.6」），随后 `UITouch` 调用 `NSObject` 协议方法 `-self` 触发未实现。已在 `src/frameworks/foundation/ns_object.rs` 补齐 `+[NSObject self]` 与 `-[NSObject self]`。
  - `MC4-010` PASS：Modern Combat 4 复现 `0x1` 空页访问（`LR=0x1b157`），根因定位为 `src/frameworks/foundation/ns_string.rs` 的 `writeToFile:atomically:encoding:error:` 在成功时违规写 `*error = nil`（违反 Cocoa 仅在失败时写 `NSError**` 的契约）。已修复为仅在 `!success && !error.is_null()` 时写入 `*error`。
- 最新全量本地验证：`dev-scripts/format.sh --check` PASS；干净缓存 `cargo clippy -- --deny warnings` PASS；`cargo test --lib` **320 passed, 0 failed, 1 ignored**。待用户确认构建新版测试 APK 安装华为以复测全部 7 款游戏进主菜单（L3）与实际关卡（L4–L6）。

### 2026-12-03 继续验收

- Lead 审查先前 C++ 返回值适配时发现 `std::ctype<char>` 构造函数
  使用栈参数，而旧包装会改变参数位置。将桥接范围由按名称泛匹配的
  654 个符号收窄到已核实参数位于寄存器的 6 个字符串和字符串流
  构造函数。其余构造函数的 ARM32 返回值兼容性仍待按实际证据处理。
- 320 个 Rust 测试通过，1 个跳过，格式检查通过。按用户对本轮构建
  和安装的授权安装独立测试 APK。APK SHA-256 为
  `255405d22a2c17d71e59d34b6a109acc8090f6dcad350a81293fac6fe08bdddb`，
  APK 内原生库与本次编译产物逐字节一致。
- 华为实测 Modern Combat 4 已显示中文主菜单，运行日志无 panic，
  用户操作进入战役后画面出现红色线框，随后空地址访问崩溃。日志
  `/private/tmp/pomehle-game-batch.3Z7wt7/mc4-gameplay.log` 记录多个
  `P0001` 和 `S0012` 着色器编译错误，以及线程 2 的 `PC=0x1f7c48`
  空指针。`.//var/mobile/.../ModernCombat4.app/data/DATA_*.dat` 的
  相对路径访问反复失败，但手机上的四个文件均存在且大小与 IPA 一致。
  需确认游戏工作目录和真实 iOS 路径行为后定位，不能直接改变所有
  POSIX 相对路径的语义。着色器错误与崩溃的因果关系尚未确定。
- MC4 诊断版证实工作目录为游戏包，`.//var/...` 被按相对路径
  处理。针对包名、版本、可执行文件大小和四个已存在的只读资源包
  增加限定重试，等待实机验证。其余路径沿用正常 POSIX 语义。
- 诊断版采集了驱动收到的 shader 63 和 shader 39。前者的条件扩展
  指令落在精度声明之后，后者的两个全局初始化表达式依赖 uniform。
  已修正前导条件块处理，并仅对匹配已采集声明和读取方式的表达式
  做替换。324 个 Rust 测试通过、1 个跳过，格式检查通过。修复版
  APK SHA-256 `6dbecb86d214d5531dc84317710f8fb2db4a1ae48ea0242270155dcfaf6ae07d`
  已安装华为，关卡表现和其他 shader 变体仍待复测。
- 独立审查提醒：如果条件分支内部含 precision，且后续条件块包含
  extension，两者同时启用时仍可能触发 `P0001`。当前调整仅针对已
  捕获的 shader 验证，不能视作解决了所有指令顺序变体。
- 用户反馈 MC4 修复版画面正常，音频异常。旧关卡日志表明游戏使用
  Audio Unit，具体声音症状及修复版日志仍待采集。华为无线调试曾
  显示 offline，不能据旧版日志判断当前音频问题的根因。
- 华为实测艾诺迪亚 3 用户选择新存档后进入战斗，用户确认移动和
  攻击正常，也确认存档和读取正常，截图及日志已记录。其他玩法和
  长期运行待验证。
- 华为实测 N.O.V.A. 3 进入战役，用户确认移动和射击操作正常，
  截图显示三维场景。运行日志未发现 panic，仍有一处 `P0001`
  着色器错误。存档及长期稳定性待验证。
- 2026-12-10（NOVA3-AUDIO-01 / NOVA3-AUDIO-02）：用户反馈当前运行无声。华为扬声器的
  `STREAM_MUSIC` 实测为 0/15，音量键提高到 1/15；现场 `dumpsys media.audio_flinger`
  显示 `0 active tracks`。日志定位到两层根因：
  1. `NOVA3-AUDIO-01`：`./var/.../nova3.app/sounds_hi.gla` 打开失败（已修复
     `src/libc/posix_io.rs` 只读回退并修正 `log_once!` 编译错误）。
  2. `NOVA3-AUDIO-02`：反汇编 `nova3` 的 `_InitializeAudioUnit`（`0x66e350..0x66e66a`）
     证实 Gameloft VOX 引擎初始化 RemoteIO 时先配置输入总线（element 1）的
     `EnableIO(2003, Input)`、`StreamFormat(8, Output)` 与 `SetInputCallback(2005)`，
     以及查询 `AudioSessionGetProperty('rout')`。旧实现直接拒绝 `in_element != 0`
     返回 `paramErr (-50)` 且不支持 `2005`/`'rout'`，导致 VOX 重试 6 次后永久放弃
     初始化，从未调用 `AudioOutputUnitStart`。
  - 修复：在 `src/frameworks/audio_toolbox/audio_unit.rs` 接受 RemoteIO 输入总线
    （element 1）的上述三项属性（不干扰 bus 0 播放状态），在
    `src/frameworks/audio_toolbox/audio_session.rs` 实现 `kAudioSessionProperty_AudioRoute`
    （`'rout'`）返回 `"Speaker"`，并在 `src/libc/pthread/thread.rs` 修复退出时
    `pthread_join(NULL)` 返回 `ESRCH`。
  - 华为 `SUP-AL90a`（`172.20.10.6:5555`）实机验证（`org.pomehle.android.hyperhlesync`
    `v1.4.0-15-ga5cbe1fe`，10:52 安装）：零 `-50` / `'rout'` / `sounds_hi.gla` 报错，
    `AudioUnit` 稳定以 44.1 kHz 渲染入队（`queued=4..5`），`dumpsys media.audio_flinger`
    确认 `1 active track`（`PLAYING_APP_NAME=[org.pomehle.android.hyperhlesync]`，
    修复前为 `0 active`），用户确认主菜单有声音。
- 2026-12-10（NOVA3-ASIMD-01，战斗闪退修复 PASS）：声音恢复后进入战斗界面即闪退。
  - 根因：在 `src/cpu/dynarmic_wrapper/lib.cpp` 将 `UnpredictableInstruction` /
    `DecodeError` 映射为 `HaltReasonUndefinedInstruction` 以捕获完整客体现场后，
    定位崩溃位于 ARM32 NEON 音频 DSP 循环 `PC=0x00684860`（`0xf2908921`
    `vqdmlal.s16 q4, d0, d17`），紧随其后为 `0x00684884`（`0xf2980408`
    `vaddhn.i32 d0, q4, q4`）。`vendor/dynarmic` 的 A32 解码器（`asimd.inc`）将
    `VQDMLAL`/`VQDMLSL`、`VQDMULL`、`VADDHN`/`VRADDHN`、`VSUBHN`/`VRSUBHN`、
    `VQRSHL` 等 8 类指令注释未实现，落入 `DecodeArm` 后因 `cond=1111` 触发
    `UnpredictableInstruction` 并中止进程。
  - 修复：在 `src/cpu/dynarmic_wrapper/lib.cpp` 的 `ExceptionRaised` 中为上述
    Dynarmic A32 缺失的 8 类 ASIMD 指令实现软件回退（兼容 ARM32 与 Thumb-2 编码，
    正确维护饱和与 `FPSCR.QC` 标志位，无需修改 `vendor/dynarmic` 子模块），并在
    `src/cpu.rs` 新增单元测试 `test_unimplemented_asimd_fallback` 覆盖 N.O.V.A. 3
    的 `vqdmlal.s16` + `vaddhn.i32` 序列（`cargo test --lib` 336/336 通过）。
  - 华为 `SUP-AL90a`（`172.20.10.6:5555`）实机复测（`org.pomehle.android.hyperhlesync`
    `libPomeHLE.so` SHA-256 `2b0ec05d...`，11:19 安装）：用户确认进入战斗界面与音频
    表现完美，无闪退。

## 新增游戏适配批次 B02（2026-12-10）

6 款新增 IPA 全部为未加密切片（`cryptid=0`），按 `AGENTS.md` 先在 macOS 本地清零全部启动崩溃，再编译安装 `org.pomehle.android.hyperhlesync`（`v1.4.0-16-g75042b02`，`libPomeHLE.so` SHA-256 `e4656825...`）并部署 6 个 `.app` 到华为 `SUP-AL90a`（`172.20.10.6:5555`）。

| 游戏（.app） | Bundle ID | 版本 | 切片 | macOS 验证 | 真机状态 |
| --- | --- | --- | --- | --- | --- |
| Warlords（`CTW.app`） | `com.touchdimensions.CTW` | 2.11 | ARMv7 | 10s 无 panic | 已部署，待真机实测 |
| Death Rally（`Death Rally.app`） | `com.remedy.deathrally` | 4.0.2 | ARMv7 | 10s 无 panic（修复 24/32-bit WAV 断言） | 已部署，待真机实测 |
| Texas Hold'em（`HoldEm.app`） | `com.apple.Holdem` | 1.1 | ARMv6 | 10s 无 panic，已 `glDrawArrays`（修复 `fopen` 复用地址残留 `file_streams`） | 已部署，待真机实测 |
| Fieldrunners（`Fieldrunners.app`） | `com.subatomicstudios.Fieldrunners` | 1.8.180368 | ARMv7(+ARM64) | 10s 无 panic，已 `glDrawArrays`（修复 `NSSelectorFromString(nil)`、`NSDictionary -valueForKey:nil`） | 已部署，待真机实测 |
| Fieldrunners 2（`Fieldrunners2.app`） | `fieldrunners2.iphone` | 1.9.180445 | ARMv7 | 15s 无 panic，已 `glDrawArrays` + `glDrawElements` + 32 kHz 音频 | 已部署，待真机实测 |
| 百鬼大战绘卷（`HyakkiTaisenEmaki.app`） | `com.sega.Mononoke` | 1.5.10 | ARMv7 | 20s 无 panic，Unity 4.5.3f3 加载完成并已 `glDrawElements` | 已部署，待真机实测 |

本批次通用修复清单（均已通过 `format.sh --check`、`lint.sh`、`cargo test --lib` 336/336）：
- `src/audio.rs`：非 8/16-bit 整型 WAV 回退给 Symphonia 解码（Death Rally）。
- `src/libc/stdio.rs`：`fopen` / `tmpfile` 遇到复用地址的残留 `file_streams` 条目时告警并覆盖（Texas Hold'em）。
- `src/frameworks/foundation/ns_objc_runtime.rs` + `src/frameworks/foundation.rs`：`NSSelectorFromString(nil)` 返回空 `SEL`；导出 `_NSFoundationVersionNumber`（`751.32`）。
- `src/frameworks/foundation/ns_dictionary.rs`：`-valueForKey:nil` 返回 `nil`；`NSDictionary`/`NSMutableDictionary` 的 `+allocWithZone:` 支持客体子类分配；将 `setDictionary:` 与 `addEntriesFromDictionary:` 上移至 `NSMutableDictionary`。
- `src/frameworks/foundation/ns_file_manager.rs`：`NSSearchPathForDirectoriesInDomains` 支持包含 `NSUserDomainMask` 的组合掩码（如 `NSAllDomainsMask`）；`-contentsAtPath:` 支持相对路径/空路径。
- `src/frameworks/foundation/ns_calendar.rs` + `src/frameworks/uikit/ui_local_notification.rs` + `src/frameworks/uikit.rs` + `src/frameworks/uikit/ui_view.rs`：导出全部 11 个 `NSCalendar` 标识常量、`_UILocalNotificationDefaultSoundName`、`UIAccessibilityTrait*` 64 位常量，补充 `UIView` 无障碍及 `setAnimationsEnabled:` / `areAnimationsEnabled` 桩方法。
- `src/frameworks/foundation/ns_character_set.rs`：实现 `-[NSCharacterSet isSupersetOfSet:]`（支持正/反集合全部 4 种组合）。
- `src/frameworks/foundation/ns_time_zone.rs`：实现 `+[NSTimeZone timeZoneForSecondsFromGMT:]` 及 `-secondsFromGMTForDate:`。
- `src/frameworks/foundation/ns_bundle.rs`：实现 `-[NSBundle localizedInfoDictionary]`。
- `src/frameworks/foundation/ns_url.rs` + `src/frameworks/foundation/ns_url_request.rs`：实现 `NSURL -user`/`-password`/`-parameterString`/`-getResourceValue:forKey:error:` 及 `NSMutableURLRequest -setAllHTTPHeaderFields:`。
- `src/frameworks/foundation/ns_property_list_serialization.rs`：支持序列化与反序列化早于 2001 年的 `NSDate`（负时间间隔）。
- `src/frameworks/foundation/ns_notification_center.rs`：`addObserverForName:object:queue:usingBlock:` 调用 `_Block_copy` 并在 `dealloc` 中 `_Block_release`，修复栈 block 触发后跳入野地址崩溃。
- `src/libc/mach_o.rs`：`_NSGetExecutablePath` 缓冲区不足时写回所需长度并返回 `-1`。
- `src/libc/pthread/cond.rs`：`pthread_cond_init` 容忍非空 `attr`。
- `src/libc/sysctl.rs`：补齐 `hw.physicalcpu_max`、`hw.logicalcpu_max`、`hw.activecpu`、`sysctl.proc_native`，未知 `sysctlbyname` 返回 `-1 (ENOENT)`。
- `src/libc/malloc.rs` + `src/mem.rs`：`malloc_size` 对空指针及非默认堆指针返回 `0`。
- `src/frameworks/core_motion.rs`：补充 `startAccelerometerUpdatesToQueue:withHandler:` 等队列回调方法。

### 真机复测 r2（BATCH02-ANDROID-FIX2，2026-12-10）

本轮修复重新编译后（`libPomeHLE.so` SHA-256 `b15d440e...`，APK `8b8ba4b3...`）对
4 个曾崩溃的游戏做零点击快捷方式启动复测（`am start -a
org.pomehle.android.action.PLAY`，Warlords/Death Rally/Fieldrunners 2 取 10 s、
百鬼取 15 s 后复制 `PomeHLE_log.txt`）。

| 游戏 | 结果 | 证据 |
| --- | --- | --- |
| Warlords | 新 panic | 已越过 `-[NSTimeZone localizedName:locale:]`，停在 `_PomeHLE_NSMutableDictionary does not respond to selector "keysSortedByValueUsingSelector:"`；无 draw |
| Death Rally | 未修复（同一 panic） | `src/mem.rs:368` 空页访问 0x0，PC/LR/栈帧与 r1 完全一致（`0x2c4d6` = `ldr r5,[r3],#12`，r3=0）；WAV 解码告警已消失，崩溃点不变；无 draw |
| Fieldrunners 2 | PASS | 无 panic，已 `glDrawArrays` + `glDrawElements`，32 kHz 音频正常 |
| 百鬼大战绘卷 | 无 panic，自行退出 | 已 `glDrawElements`；随后 6 次 `mmap(0x303f6000, 0x40000/0x41000, flags=0x1002)` 返回 `NoSpace` → `MAP_FAILED`，最后 `App called exit()` |

### 真机复测 r3（BATCH02-ANDROID-FIX3，2026-12-10）

`libPomeHLE.so` SHA-256 `adeba8ae...`（与 APK 内 `lib/arm64-v8a/libPomeHLE.so` 一致，
APK `083a8eab...`）零点击快捷方式启动复测 3 个剩余游戏（12 s，百鬼 18 s）：

| 游戏 | 结果 | 证据 |
| --- | --- | --- |
| Warlords | 新 panic | 已越过 `keysSortedByValueUsingSelector:` 与 `NSTimeZone localizedName:locale:`，停在 `UIPasteboard`（0x36474480）不响应 `"setPersistent:"`（`src/objc/messages.rs:244`）；无 draw |
| Death Rally | PASS | 原 `src/mem.rs:368` 空页 panic 消失；已 `glClearColor`/`glClear` + `glDrawElements`，进入 Prologue 场景并上传 2048x2048 PVRTC；仅一次 `glGetError 0x500` 告警，无 panic/退出 |
| 百鬼大战绘卷 | PASS | 无 panic/退出；Unity `Load Scene:100_TitleScene`，已 `glDrawElements`；r2 的 `mmap` `NoSpace` 改为在其它地址成功分配（3 次 hint 落空但均分配成功）；AudioQueue 初始化中 |

本轮构建前修复的两处编译/lint 阻塞：`ns_dictionary.rs` 导入 `crate::objc::SEL`；
`symphonia_formats.rs` 的 6 元组返回类型改为 `M4aAacPackets` 类型别名以过
`clippy::type_complexity`。

### 真机复测 r4（BATCH02-ANDROID-FIX4，2026-12-10）

构建产物：`libPomeHLE.so` SHA-256 `8cf10bf9...`（与 APK 内
`lib/arm64-v8a/libPomeHLE.so` 及 `jniLibs` 副本三方一致），APK `a168eaad...`。
`format.sh --check`、`lint.sh`、`cargo test --lib` 336/336 全部通过（修复了
`ui_pasteboard.rs` 未使用的 `msg_class` 导入）。Warlords 以零点击快捷方式启动，
取 15 s 日志（产物定稿后复测两次，结果一致）。

| 游戏 | 结果 | 证据 |
| --- | --- | --- |
| Warlords | 新 panic（FAIL） | 已越过 `UIPasteboard setPersistent:`，停在 `NSDate`（0x36473c80）不响应 `"encodeWithCoder:"`（`src/objc/messages.rs:244`）；15 s 内 0 次 draw。`NSDate` 只有 `initWithCoder:`，缺少 `encodeWithCoder:`（NSKeyedArchiver 保存路径会调用），下一轮补齐 |

Fieldrunners 1 macOS 诊断（`--print-fps --trace-gl-errors`，8 s，r7 日志）：
启动后 4–5 s 内连续 3 次 `glDrawArrays`（均为 `mode=0x5` 全屏 quad，count=4，
启动/加载画面），之后 8 s 内不再有 draw；0 条 `FPS:`（present 未持续）、
0 条 GL error；进程保持 ~99% CPU 且 `sample` 显示主线程约 93% 的采样落在
dynarmic JIT（客体代码自旋），不是阻塞在系统调用。结论：Fieldrunners 1 目前
只画出 3 帧启动画面便停在客体自旋，不连续渲染，且无 GL 错误。

### 真机复测 r5（BATCH02-ANDROID-FIX5，2026-12-10）

构建产物：先清理 `jniLibs/arm64-v8a/libPomeHLE.so` 与 `merged_jni_libs`/
`merged_native_libs`/`stripped_native_libs` 中间产物，再 `assembleRelease
--offline` 构建。`libPomeHLE.so` SHA-256 `f0bba41e…45c28`（`target/
aarch64-linux-android/release`、`jniLibs` 副本、APK 内 `lib/arm64-v8a` 三方
一致），APK SHA-256 `d3ffd853…ae32`。`format.sh --check`、`lint.sh`、
`cargo test --lib` 336/336 全部通过。Warlords 以零点击快捷方式启动，取 15 s
日志（`/tmp/pomehle-android-logs/warlords-r6.log`）。

| 游戏 | 结果 | 证据 |
| --- | --- | --- |
| Warlords | 新 panic（FAIL） | 已越过 `NSDate encodeWithCoder:`，停在 `NSFileManager`（0x36474020）不响应 `"enumeratorAtURL:includingPropertiesForKeys:options:errorHandler:"`（`src/objc/messages.rs:244`）；15 s 内 0 次 draw，下一轮补齐 |

### 真机复测 r8（WARLORDS-ANDROID-VERIFY，2026-12-10）

构建产物：先清理 `jniLibs/arm64-v8a/libPomeHLE.so` 与 `merged_jni_libs`/
`merged_native_libs`/`stripped_native_libs` 中间产物，再 `assembleRelease
--offline` 构建。`libPomeHLE.so` SHA-256 `a89a5672…b6d8a`（`target/
aarch64-linux-android/release`、`jniLibs` 副本、APK 内 `lib/arm64-v8a` 三方
一致），APK SHA-256 `4f0de8ac…82ab`。`format.sh`、`format.sh --check`、
`lint.sh` 全部通过，`cargo test --lib` 336 通过 / 1 跳过。Warlords 以零点击
快捷方式启动，取 15 s 日志（`/tmp/pomehle-android-logs/warlords-r8.log`）。

| 游戏 | 结果 | 证据 |
| --- | --- | --- |
| Warlords | 新 panic（FAIL） | 已越过 `NSFileManager enumeratorAtURL:includingPropertiesForKeys:options:errorHandler:`，停在 `NSNumberFormatter`（0x36937780）不响应 `"numberFromString:"`（`src/objc/messages.rs:244`）；15 s 内 0 次 draw。`ns_number_formatter.rs` 只有格式化方向，缺少解析方向的 `numberFromString:`，下一轮补齐 |

### 真机复测 r9（WARLORDS-ANDROID-VERIFY-2，2026-12-10）

构建前 `ns_number_formatter.rs` 的新 `numberFromString:` 存在借用冲突（`env` 被
`objc.borrow` 占用时又传给 `ns_string::to_rust_string`），`lint.sh` 的 clippy 直接
编译失败；改为先按既有 `stringFromNumber:` 的做法复制出 `style`/分隔符再调用，
并通过全部检查。构建产物：先清理 `jniLibs/arm64-v8a/libPomeHLE.so` 与
`merged_jni_libs`/`merged_native_libs`/`stripped_native_libs` 中间产物，再
`assembleRelease --offline` 构建。`libPomeHLE.so` SHA-256 `845d736c…2458`
（`target/aarch64-linux-android/release`、`jniLibs` 副本、APK 内
`lib/arm64-v8a` 三方一致），APK SHA-256 `15879b05…cd01`。`format.sh`、
`format.sh --check`、`lint.sh` 全部通过，`cargo test --lib` 336 通过 / 1 跳过。
Warlords 以零点击快捷方式启动，取 15 s 日志
（`/tmp/pomehle-android-logs/warlords-r9.log`）。

| 游戏 | 结果 | 证据 |
| --- | --- | --- |
| Warlords | 新 panic（FAIL） | 已越过 `NSNumberFormatter numberFromString:`，停在 `class_getProperty` 的 `todo!()`（`src/objc/classes.rs:1190`）；15 s 内 0 次 draw。该函数目前仅特判 `UIScreen scale` 返回 NULL，其余属性查询会 panic，下一轮补齐 |

### 真机复测 r10（WARLORDS-ANDROID-VERIFY-3，2026-12-10）

先清理 `jniLibs/arm64-v8a/libPomeHLE.so` 与 `merged_jni_libs`/`merged_native_libs`/
`stripped_native_libs` 中间产物，再 `assembleRelease --offline` 构建。`libPomeHLE.so`
SHA-256 `5225c253…4e3b`（`target/aarch64-linux-android/release` 与 APK 内
`lib/arm64-v8a` 一致），APK SHA-256 `bc245040…4a81`。`format.sh`、
`format.sh --check`、`lint.sh` 全部通过，`cargo test --lib` 336 通过 / 1 跳过。
无线调试需重启 adb server 才能连上 172.20.10.6:5555（端口一度不监听）。
Warlords 以零点击快捷方式启动，取 15 s 日志
（`/tmp/pomehle-android-logs/warlords-r10.log`）。

| 游戏 | 结果 | 证据 |
| --- | --- | --- |
| Warlords | 新 panic（FAIL） | 已越过 `class_getProperty`（现在记录 `TODO: ... -> NULL`），停在 `UAConfig`（0x36937790）不响应 `"setValuesForKeysWithDictionary:"`（`src/objc/messages.rs:244`）；15 s 内 0 次 draw，崩溃发生在 Urban Airship 初始化阶段、首帧之前。`src/` 内没有任何 KVC 字典赋值实现，需新增 `NSObject setValuesForKeysWithDictionary:`（按字典键逐个走 `setValue:forKey:`），下一轮补齐 |

### 真机复测 r11（WARLORDS-ANDROID-VERIFY-4，2026-12-10）

`lint.sh` 首次运行因 `ns_object.rs` 一行 81 列注释失败，折行后 `format.sh`、
`format.sh --check`、`lint.sh` 全部通过，`cargo test --lib` 336 通过 / 1 跳过。
先清理 `jniLibs/arm64-v8a/libPomeHLE.so` 与 `merged_jni_libs`/
`merged_native_libs`/`stripped_native_libs` 中间产物，再 `assembleRelease
--offline` 构建。`libPomeHLE.so` SHA-256 `790cca17…751f`（`target/
aarch64-linux-android/release`、`jniLibs` 副本、APK 内 `lib/arm64-v8a` 三方
一致），APK SHA-256 `29158a3f…0063`。Warlords 以零点击快捷方式启动，取 15 s
日志（`/tmp/pomehle-android-logs/warlords-r11.log`）。

| 游戏 | 结果 | 证据 |
| --- | --- | --- |
| Warlords | 新 panic（FAIL） | 已越过 `UAConfig setValuesForKeysWithDictionary:`（Airship 打印 App Key/Secret 无效告警后继续），完成第二次 EAGL 上下文创建与 16x16 纹理上传，停在 `src/libc/sys/mman.rs:55` 的 `assert_eq!(offset, 0)`（left=90112 / 0x16000）；15 s 内 0 次 draw。需支持文件映射的非零 offset，下一轮补齐 |

### 真机复测 r12（WARLORDS-ANDROID-VERIFY-5，2026-12-10）

`format.sh`、`format.sh --check`、`lint.sh` 全部通过，`cargo test --lib` 336 通过 /
1 跳过。先清理 `jniLibs/arm64-v8a/libPomeHLE.so` 与 `merged_jni_libs`/
`merged_native_libs`/`stripped_native_libs` 中间产物，再 `assembleRelease
--offline` 构建（Rust 侧 40.16 s 重新编译）。`libPomeHLE.so` SHA-256
`ccc05408…f045a6`（`target/aarch64-linux-android/release`、`jniLibs` 副本、APK
内 `lib/arm64-v8a` 三方一致），APK SHA-256 `c6dcbc99…c0413ef7`。本次无线调试
已在线，无需重启 adb server。Warlords 以零点击快捷方式启动，取 15 s 日志
（`/tmp/pomehle-android-logs/warlords-r12.log`）。

| 游戏 | 结果 | 证据 |
| --- | --- | --- |
| Warlords | 新 panic（FAIL） | 已越过 `mman` 非零 offset（多次 heap grow 后完成 64x64 PVRTC 纹理上传，`glViewport`/`glScissor`/`glClear` 均生效），停在 `src/frameworks/core_foundation/cf_url.rs:189` 的 `assert_eq!(style, kCFURLPOSIXPathStyle)`（left=2 / right=0，即收到 `kCFURLWindowsPathStyle`）；15 s 内 0 次 draw，崩溃发生在首帧绘制前。需让 `CFURLCreateWithFileSystemPath` 容忍非 POSIX 路径风格（按 Windows 风格转换或直接按路径字符串建 URL），下一轮补齐 |

### 真机复测 r13（WARLORDS-ANDROID-VERIFY-6，2026-12-10）

`format.sh`、`format.sh --check`、`lint.sh` 全部通过，`cargo test --lib` 336 通过 /
1 跳过。先清理 `jniLibs/arm64-v8a/libPomeHLE.so` 与 `merged_jni_libs`/
`merged_native_libs`/`stripped_native_libs` 中间产物，再 `assembleRelease
--offline` 构建。`libPomeHLE.so` SHA-256
`f8328dc1ee4f1283c25b97ac7eb43b5372c60bcb40d43be5cdea4a9833adf4c7`
（`target/aarch64-linux-android/release`、`jniLibs` 副本、APK 内
`lib/arm64-v8a` 三方一致），APK SHA-256
`37b9a679924763cf8006e2341f40e000b451e30e72d4361990d6c0caf26e2842`。本次无线调试
已在线，无需重启 adb server。Warlords 以零点击快捷方式启动，取 15 s 日志
（`/tmp/pomehle-android-logs/warlords-r13.log`）。

| 游戏 | 结果 | 证据 |
| --- | --- | --- |
| Warlords | 新 panic（FAIL） | 已越过 `CFURLCreateWithFileSystemPath` 非 POSIX 风格（不再断言，按 POSIX 处理），完成 `glViewport`/`glScissor`/`glClearColor`/`glClear`（0x4100）并多次 heap grow、读取 `playersettings.txt` 后，停在 `src/frameworks/core_animation/ca_display_link.rs:67` 的 `assert!(frameInterval >= 1)`（客体传入 0）；15 s 内 0 次 draw，崩溃仍在首帧绘制前。需让 `setFrameInterval:` 把 0 钳制为 1（或忽略 0），下一轮补齐 |

### 真机复测 r14（WARLORDS-ANDROID-VERIFY-7，2026-12-10）

`format.sh`、`format.sh --check`、`lint.sh` 全部通过，`cargo test --lib` 336 通过 /
1 跳过。先清理 `jniLibs/arm64-v8a/libPomeHLE.so` 与 `merged_jni_libs`/
`merged_native_libs`/`stripped_native_libs` 中间产物，再 `assembleRelease
--offline` 构建。`libPomeHLE.so` SHA-256
`056d1d09b7dff0418a57e7ade0ce3f8692eff1ccead12df293b2bcd841cd6534`
（`target/aarch64-linux-android/release`、`jniLibs` 副本、APK 内
`lib/arm64-v8a` 三方一致），APK SHA-256
`c0b1a1ebe56aae281c54cddf065950ad510457e4a1e827b80700de204ab55da9`。本次无线
调试已在线，无需重启 adb server。Warlords 以零点击快捷方式启动，取 15 s 日志
（`/tmp/pomehle-android-logs/warlords-r14.log`）。

| 游戏 | 结果 | 证据 |
| --- | --- | --- |
| Warlords | 新 panic（FAIL） | 已越过 `CADisplayLink setFrameInterval:`（0 钳制为 1），完成 `glViewport`/`glScissor`/`glClearColor`/`glClear` 后首次提交 `glDrawArrays(mode=0x4, count=6)`，随后进入 Airship/`NSURLConnection` 网络初始化，停在 `NSMutableURLRequest`（0x318999d0）不响应 `"copyWithZone:"`（`src/objc/messages.rs:244`）；需为 `NSURLRequest`/`NSMutableURLRequest` 实现 `copyWithZone:`（NSCopying），下一轮补齐 |

### 真机复测 r15（WARLORDS-ANDROID-VERIFY-8，2026-12-10）

`format.sh`、`format.sh --check`、`lint.sh` 全部通过，`cargo test --lib` 336 通过 /
1 跳过。先清理 `jniLibs/arm64-v8a/libPomeHLE.so` 与 `merged_jni_libs`/
`merged_native_libs`/`stripped_native_libs` 中间产物，再 `assembleRelease
--offline` 构建。`libPomeHLE.so` SHA-256
`1dbea89a661e479d6491a64743269414ac2d703b295137ef53d2099ef1a3f6f0`
（`target/aarch64-linux-android/release`、`jniLibs` 副本、APK 内
`lib/arm64-v8a` 三方一致），APK SHA-256
`33678d305bdf86f15019622de4d94474c4e8169a9b24805039adeab50c18c286`。本次无线
调试已在线，无需重启 adb server。Warlords 以零点击快捷方式启动，取 15 s 日志
（`/tmp/pomehle-android-logs/warlords-r15.log`）。

| 游戏 | 结果 | 证据 |
| --- | --- | --- |
| Warlords | 新 panic（FAIL） | 已越过 `NSMutableURLRequest copyWithZone:`，Airship/`NSURLConnection` 初始化后首次提交 `glDrawArrays(mode=0x4, first=0, count=6)`，随后停在 `_PomeHLE_NSMutableSet`（0x3189e660）不响应 `"minusSet:"`（`src/objc/messages.rs:244`）；15 s 内进程存活（pid 5928）。`ns_set.rs` 只有 `unionSet:`，缺少 `minusSet:`（`intersectSet:` 同类），下一轮补齐 |

### 真机复测 r16（WARLORDS-ANDROID-VERIFY-9，2026-12-10）

`format.sh`、`format.sh --check`、`lint.sh` 全部通过，`cargo test --lib` 336 通过 /
1 跳过。先清理 `jniLibs/arm64-v8a/libPomeHLE.so` 与 `merged_jni_libs`/
`merged_native_libs`/`stripped_native_libs` 中间产物，再 `assembleRelease
--offline` 构建。`libPomeHLE.so` SHA-256
`05423a589b49ca24f0c129796d67b65f1ba232547f7c90958789b27a062f2521`
（`target/aarch64-linux-android/release`、`merged_native_libs`、APK 内
`lib/arm64-v8a` 三方一致），APK SHA-256
`f6b928b03180f496b2516bee34598fa04c051ef26cf0406dc4e8072f58279126`。本次无线
调试已在线，无需重启 adb server。Warlords 以零点击快捷方式启动，取 15 s 日志
（`/tmp/pomehle-android-logs/warlords-r16.log`）。

| 游戏 | 结果 | 证据 |
| --- | --- | --- |
| Warlords | 新 panic（FAIL） | 已越过 `NSMutableSet minusSet:`/`intersectSet:`，Airship/`NSURLConnection` 初始化后首次提交 `glDrawArrays(mode=0x4, first=0, count=6)`，随后停在 `_PomeHLE_NSMutableSet`（0x369352d0）不响应 `"enumerateObjectsUsingBlock:"`（`src/objc/messages.rs:244`）；15 s 内进程存活。`ns_set.rs` 已有 `minusSet:`/`intersectSet:`，缺少 block 枚举 `enumerateObjectsUsingBlock:`，下一轮补齐 |

### 真机复测 r17（WARLORDS-ANDROID-VERIFY-10，2026-12-10）

`format.sh`、`format.sh --check`、`lint.sh` 全部通过，`cargo test --lib` 336 通过 /
1 跳过。先清理 `jniLibs/arm64-v8a/libPomeHLE.so` 与 `merged_jni_libs`/
`merged_native_libs`/`stripped_native_libs` 中间产物，再 `assembleRelease
--offline` 构建。`libPomeHLE.so` SHA-256
`f4b639345764de21dd7022819e145cf6bd765fcd8f20539ef1a60dcefb2a28fd`
（`target/aarch64-linux-android/release`、`jniLibs` 副本、APK 内
`lib/arm64-v8a` 三方一致），APK SHA-256
`504ed7aafa2051f509d65ac4670f7e44862b12ab5a96a55b3dad1a508b6ff01b`。本次无线
调试已在线，无需重启 adb server。Warlords 以零点击快捷方式启动，取 15 s 日志
（`/tmp/pomehle-android-logs/warlords-r17.log`）。

| 游戏 | 结果 | 证据 |
| --- | --- | --- |
| Warlords | PASS | 已越过 `NSMutableSet enumerateObjectsUsingBlock:`（新增 `enumerateObjectsWithOptions:usingBlock:`），Airship/`NSURLConnection` 初始化后提交 `glDrawArrays(mode=0x4, first=0, count=6)`；15 s 内无 panic/退出（pid 5933 存活），日志停在正常加载阶段（探测 `fontsx20.gorilla`、多次 heap grow、读取 `playersettings.txt`、`SCNetworkReachability` 测试域名），末行为 `objc_getProperty` atomic TODO 提示 |

### 真机复测 r18（WARLORDS-RETINA-SCALE-001，2026-12-10）

- 现象：用户真机反馈 Warlords 进入主菜单后只有 2× 放大画面、点击右下角只能点出半个设置弹窗（`Mo...` / `Sound`），看不到底部的 `New Game` / `Load` 按钮。
- 根因定位：反汇编 `CTW` 中的 `Ogre::EAGLWindow`（`0x75ed64..0x75edb0` 与 `0x75f8a2..0x75f8c4`）确认 Ogre 1.7.4 仅在 `[[[UIDevice currentDevice] systemVersion] floatValue] >= 4.0` 时才置 `mIsContentScalingSupported = true` 并调用 `[mView setContentScaleFactor:2.0]`。PomeHLE 默认 `systemVersion` 为 `"2.0"`，导致 `CAEAGLLayer` 保持 1×（`320×568` renderbuffer），而游戏按 `ogre_iphone5.cfg`（`Content Scaling Factor=2.0`）以 `glViewport(0, 0, 640, 1136)` 渲染，画面被裁切为左上角 1/4（视觉 2× 放大）。
- 修复：先实测全局默认 `"9.3.5"` 发现两处关键问题：（1）`NSString -floatValue`（`src/frameworks/foundation/ns_string.rs`）未在第二个小数点处截断，导致 `"7.1.2"`/`"9.3.5"` 解析返回 `0.0`；（2）iOS 8+ 改变了 `UIScreen.bounds` 横竖屏语义，Warlords（`DTPlatformVersion = 8.1`）在 `systemVersion >= 8.0` 时发生 90° 旋转拉伸。最终修复 `ns_string.rs` 的 `parse_float_prefix`（正确解析 `"7.1.2"` -> `7.1` 及科学计数法前缀），将 `Options::default().system_version` 全局默认值设为 `"7.1.2"`，并在 `src/lib.rs` 中当 App `Info.plist` 的 `MinimumOSVersion` 高于全局默认时自动上报对应版本（仍允许配置文件与 `--system-version=` 覆盖；同步更新 `OPTIONS_HELP.txt` 与单测）。
- 真机验证：华为 SUP-AL90a（`172.20.10.6:5555`）实测截屏确认完整 Retina 主菜单正常显示（Autumn Dynasty Warlords 标题、`New Game`、`Load`、右下角按钮及右上角 `2.11` 完整清晰，无裁切、无 panic）。

### 真机复测 r19（HYAKKI-BLUE-SCREEN-001，2026-12-10）

- 现象：百鬼大战绘卷（`com.sega.Mononoke` v1.5.10，Unity 4.5.3f3）片头结束后进入 `010_Logo` / `100_TitleScene` / `110_Intro` / `120_NameEntry` 均以 30 FPS 正常运行但全屏恒定纯蓝 `(127, 127, 255, 255)`。
- 根因定位：
  1. 提取帧缓冲与纹理转储证实该纯蓝色正是 Unity 内置 4×4 `bumpTexture`（`texture=1`）。
  2. `--trace-fbo` 与反汇编 `HyakkiTaisenEmaki`（`DisplayConnection recreateSurface:`、`UnityView onUpdateSurfaceSize:`、`PresentSurfaceGLES`、`UnityBlitToSystemFB`）确认：Unity 用 `CGAffineTransformMakeRotation(±M_PI_2)` 将 `UnityView` 旋转横屏时，`f32::cos(FRAC_PI_2) = -4.37e-8` 经 `CALayer setFrame:` 矩阵求逆引入极小浮点误差，导致 `UnityView onUpdateSurfaceSize:` 截断（`vcvt.u32.f32`）得到 `targetH = 639`，而 `DisplayConnection` 取整（`roundf`）得到 `systemH = 640`。
  3. 仅差 1 像素（`639 != 640`）触发了 Unity 4.5.3f3 的离屏 `targetFB`（`1136×639`）+ `UnityBlitToSystemFB` 路径；该路径把原始 GL 纹理 ID（`13`）直接写入 `LowerResBlitTexture->m_TexID`，在 `GfxDeviceGLES20::SetTexture` 中命中 `g_TextureIDMap[13] = 1`（`bumpTexture`），每帧把纯蓝法线贴图铺满全屏。
- 修复：在 `src/frameworks/core_graphics/cg_affine_transform.rs` 的 `CGAffineTransform::make_rotation` 中对直角整数倍（`±FRAC_PI_2`、`±PI` 等）吸附为精确的 `0.0`/`±1.0` 并新增单元测试，消除 1 像素截断误差，使 Unity 直接渲染至系统 FBO（macOS 验证 `1136×639` 离屏纹理彻底消失）。
- 真机验证：华为 SUP-AL90a（`172.20.10.6:5555`，`hyperhlesync` 测试包，`libPomeHLE.so` SHA-256 `86d949a9…2434cfc` 三方一致）实测截屏确认蓝屏彻底消除，完整清晰渲染「百鬼大戦絵巻（源平大戦絵巻2）」Retina 标题画面（`画面をタップしてスタート`、`©SEGA`、卷轴美术与文字均正常，无 panic）。
- 后续实测：用户点击标题画面进入后续场景时，Mono Boehm GC 重映射堆块调用 `mprotect(0x31f2a000, 217088, PROT_READ|PROT_WRITE)`，因 `src/libc/sys/mman.rs` 的 `mprotect` 桩固定返回 `-1`（`ENOTSUP`）导致 GC 主动调用 `abort()` 崩溃。已改为校验页对齐与 `prot` 位后以 no-op 返回 `0`。
- 后续实测 2：用户完成新手卡组选择（`StarterSelect.OnYes()` -> `PlayerData.saveData()`）时，Mono `System.IO.File.Delete(".../Documents/hsdata.dat__")` 抛出 `UnauthorizedAccessException` 并触发未捕获异常退出。根因：`src/libc/posix_io/stat.rs` 的 `fstat_inner` 仅设置 `S_IFREG` / `S_IFDIR` 而未填充权限位（`0o000`），Mono 见 `st_mode & S_IWUSR == 0` 便将所有文件判为只读拒绝删除。已为 `ResourceFile` 补齐 `0o444`、普通文件补齐 `0o644`、目录补齐 `0o755`，并补全 `src/libc/unistd.rs` `unlink()` 的 `errno` 映射。
- 最终真机确认（`192.168.1.38:5555`，`libPomeHLE.so` SHA-256 `3c212c4e…2eae0d3a`）：用户实测反馈「完美 一切正常」（标题、剧情、命名、选卡组存档及后续游玩均正常，无蓝屏/无崩溃）。

### 真机复测 r20（DEATHRALLY-MSAA-RESOLVE-001，2026-12-10）

- 现象：Death Rally（`com.remedy.deathrally` v4.0.2，OpenGL ES 1.1）在安卓真机进入序章沙漠五车画面后「卡住不动」，点击无反应。
- 根因定位：
  1. 实机 `--print-fps` 证实游戏主循环实际以 **60.00 FPS** 持续运行且未卡死，但 `screencap` 跨 2 秒 MD5 完全一致。
  2. 反汇编 `EAGLView swapBuffers`（`0x2a985`）与 `AppDelegate draw`（`0x22940`）确认：首帧后游戏启用 MSAA（`prepareMSAA`），将后续所有帧绘制到 `msaaFrameBuffer`，并在每帧结束调用 `glBindFramebufferOES(GL_READ_FRAMEBUFFER_APPLE, msaaFrameBuffer)`、`glBindFramebufferOES(GL_DRAW_FRAMEBUFFER_APPLE, _framebuffer)` 与 `glResolveMultisampleFramebufferAPPLE()`，再对 `_renderbuffer` 调用 `presentRenderbuffer:`。
  3. 安卓原生 ES 1.1 后端（`src/gles/gles1_native.rs`）未追踪 `GL_READ_FRAMEBUFFER_APPLE` / `GL_DRAW_FRAMEBUFFER_APPLE` 且 `ResolveMultisampleFramebufferAPPLE` 回退为 no-op，导致 `msaaFrameBuffer` 中的后续帧从未拷贝到 `_renderbuffer`，画面永远停在启用 MSAA 前的首帧。
  4. 另查明 `GameViewController loadView`（`0x22591`）调用 `0x216a8` 判断 `systemVersion >= "7.0"`：在默认 `7.1.2` 下不再交换 `UIScreen.bounds` 宽高，创建了竖屏 `640×1136` 的 `EAGLView`，导致菜单旋转 90° 且上下裁切。
- 修复：
  1. 在 `src/gles/gles1_native.rs` 实现 `GL_APPLE_framebuffer_multisample` 兼容：追踪 `GL_READ_FRAMEBUFFER_APPLE` / `GL_DRAW_FRAMEBUFFER_APPLE` 绑定并支持 `GL_READ_FRAMEBUFFER_BINDING_APPLE` / `GL_MAX_SAMPLES_APPLE` 查询；在 `ResolveMultisampleFramebufferAPPLE` 中将单采样降级的 `read_framebuffer` 通过临时纹理与全屏四边形安全 blit 至 `draw_framebuffer`（完整保存/恢复所有 ES 1.1 状态）。
  2. 在 `PomeHLE_default_options.txt` 为 `com.remedy.deathrally` 添加 `--system-version=6.1.3`，使其走横屏 `1136×640` 2× Retina 路径。
- 真机验证：华为 SUP-AL90a（`192.168.1.38:5555`，`hyperhlesync` 测试包）实测日志确认 `First glViewport(0, 0, 1136, 640)`、60.00 FPS 稳定运行、无 `ResolveMultisampleFramebufferAPPLE` 告警，截屏确认完整横屏 2× Retina 菜单清晰渲染无裁切，待用户实机操控确认完整游玩体验。

### 架构重构与真机回归 r21（IOS-VERSION-UNIFIED-001，2026-12-10）

- 目标：将 iOS 兼容逻辑改为统一按「有效 iOS 版本」驱动，移除 `PomeHLE_default_options.txt` 中为单个游戏伪报版本的特判（移除了 `com.ea.realracing3.bv` 的 `--system-version=4.3` 和 `com.remedy.deathrally` 的 `--system-version=6.1.3`），且不在 iOS ≥ 7.0 启用 RR3 旧的竖屏 EAGL 跳过自动旋转逻辑。
- 实现：
  - 新增 `src/ios_version.rs`：定义 `IosVersion`、`IosVersionProfile`（iOS 2.0–7.1.2）、`CompatUpperBound`（仅接受明确可信上限，如 `--max-ios-version=`，不将 `MinimumOSVersion` 或 SDK 版本当上限）及 `resolve_effective_ios_version()`；冲突或超出已实现范围时明确报错，不伪报版本继续运行。
  - 单一真源统一接入：`UIDevice -systemVersion`、`_kCFCoreFoundationVersionNumber`、`_NSFoundationVersionNumber`、`NSProcessInfo -operatingSystemVersionString`、`sysctl`（`kern.osrelease`/`kern.osversion`/`kern.version`）、`uname`、`WatchConnectivity` 及 `libc++.1.dylib`（iOS ≥ 5.0 门控）全部读取 `effective_ios_version`。
  - 启动日志统一输出最终有效版本、选择理由及每个系统库实际加载路径（如 `Loaded system dylib "/usr/lib/libz.1.dylib" from "PomeHLE_dylibs/libz.1.dylib" (effective iOS 7.1.2)`）。
  - `src/frameworks/uikit/ui_view/ui_window.rs`：`should_skip_legacy_portrait_eagl_autorotation()` 仅允许在有效版本 `< 7.0` 生效；`>= 7.0` 走正常 iOS 7+ 自动旋转并调用 `layoutSubviews`。
  - `src/frameworks/foundation/ns_bundle.rs`：补齐 iOS 7.0+ API `-[NSBundle appStoreReceiptURL]`（`< 7.0` 返回 `nil`，`>= 7.0` 返回 `<sandbox>/StoreKit/receipt` URL）。
- 自动化测试结果：
  - `dev-scripts/format.sh --check`、`dev-scripts/lint.sh` 全部通过（exit 0）。
  - `cargo test --lib`：**348 通过、0 失败、1 跳过**，覆盖：无上限保持全局默认 `7.1.2`、可信上限低于默认时正确降级至最高已实现版本（如 `6.5 -> 6.1.3`）、`MinimumOSVersion` 与上限/最高实现版本/显式覆盖冲突时明确报错、`iOS 6.1.3` 与 `7.0` 分支边界（`ui_window` 自动旋转门控与系统 profile 切换）及 `libc++` iOS 5.0 边界。
- 真机对照结果（华为 SUP-AL90a `192.168.1.38:5555`，`libPomeHLE.so` SHA-256 `9f25cf22…0b06b9d` 三方一致）：
  - **Real Racing 3**（`com.ea.realracing3.bv` v4.0.5，`MinimumOSVersion=6.1`，无 `--system-version` 特判）：有效版本 `7.1.2`（理由：`global default 7.1.2 (no compatibility upper bound)`），实测加载 6 个共享系统库（`libz`、`libxml2`、`libsqlite3`、`libc++`、`libstdc++`、`libgcc_s`），未触发旧 `Skipping landscape autorotation`，`First glViewport(0, 0, 1136, 640)`，无 panic，正常渲染完整横屏 2× Retina 加载页与动态菊花。
  - **Warlords**（`com.touchdimensions.CTW` v2.11，`MinimumOSVersion=4.3`）：有效版本 `7.1.2`，实测加载 `libsqlite3`/`libstdc++`/`libgcc_s`，无 panic，正常渲染完整横屏 2× Retina 主菜单（`New Game`/`Load`/`2.11`）。
  - **Death Rally**（`com.remedy.deathrally` v4.0.2，`MinimumOSVersion=4.3`，`DTSDKName=iphoneos8.1`）：有效版本 `7.1.2`，实测加载 `libsqlite3`/`libz`/`libstdc++`/`libgcc_s`，60.00 FPS 且画面已不再卡死、方向已转正，但因该版本 `GameViewController -loadView` 在 `systemVersion >= 7.0` 时假设 `UIScreen.bounds` 已为横屏（实际为 iOS 8 SDK 行为），仍按 `640×1136` 排布导致横向拉伸。
- 待验证的历史真机行为点：
  1. `ui_window.rs` 中 `< 7.0` 下的 `has_preallocated_portrait_eagl` 跳过逻辑尚未在 iOS 6.x 真机上逐一核实是否为所有 iOS 6.x 通用行为，当前仅收窄至 `< 7.0` 而不扩大。
  2. Death Rally 4.0.2（以 iOS 8.1 SDK 构建但在代码里写 `>= 7.0`）在真实 iOS 7.1.2 设备上的实际表现待核实；若需无特判运行，需待 PomeHLE 实现 iOS 8+ 方向相关的 `UIScreen.bounds` 或为该应用提供经证实的兼容上限（`--max-ios-version=6.1.3`）。

### Info.plist 自动版本选择与 RR3 6.x/7.x 纹理过滤矩阵验证 r22（IOS-VERSION-PLIST-AUTO-001，2026-12-10）

- 实现：
  - `src/bundle.rs` 新增 `dt_platform_version()`、`dt_sdk_name()`；`src/ios_version.rs` 新增 `parse_iphoneos_sdk_name()` 与 `AppPlistVersions`，在加载系统库之前按 `用户显式覆盖 -> 合法 DTPlatformVersion -> DTSDKName(iphoneosX.Y) -> 全局默认` 自动选择 `system_version`（不因全局默认更低而截断，仍保留 `MinimumOSVersion` 校验；超出最高已实现配置 `7.1.2` 时明确记录 `Warning: Auto-selected ... falling back to 7.1.2` 并回退，不静默伪报）。
  - `src/lib.rs` 启动日志完整输出原始 `DTPlatformVersion`/`DTSDKName`/`MinimumOSVersion`、最终 `system_version`、选用的版本 profile（Darwin/Build/CF/NSFoundation/libc++）及选择/回退理由。
- 自动化测试结果：
  - `dev-scripts/format.sh --check`、`dev-scripts/lint.sh` 全部通过（exit 0）。
  - `cargo test --lib`：**350 通过、0 失败、1 跳过**，覆盖 `DTPlatformVersion` 优先于 `DTSDKName`、缺失/非法值回退、更高 SDK 版本不被低全局默认截断、未实现版本明确记录并回退、显式覆盖 + `MinimumOSVersion` 校验、以及 `6.x`/`7.0` 边界。
- 真机对照结果（华为 SUP-AL90a `192.168.1.38:5555`，`libPomeHLE.so` SHA-256 `cd134dc6…d542d79` 三方一致）：
  - **RR3 固定 `--landscape-left` 与 ES 2.0/3.2 后端的四格纹理过滤矩阵**：
    - `6.1.3 + --fix-texture-min-filter`：3D 赛道沥青与护栏出现明显高频锯齿/噪点（`GL_LINEAR_MIPMAP_LINEAR` 被替换为 `GL_LINEAR`）。
    - `6.1.3 + --no-fix-texture-min-filter`：3D 赛道沥青与 Silvia S15 车身顺滑无锯齿，正常进入「欢迎来到《真实赛车》」主菜单。
    - `7.1.2 + --fix-texture-min-filter`：同样出现明显沥青/沙石高频噪点（与 6.x 现象完全一致）。
    - `7.1.2 + --no-fix-texture-min-filter`：3D 赛道与车辆顺滑无锯齿、无黑贴图。
    - 结论：纹理过滤影响与 iOS 版本（6.x/7.x）无关，仅由 RR3 自身携带真实 mipmap 决定；不将其变成 6.x 全局默认，保留 RR3 的 `--no-fix-texture-min-filter`，移除已可替代的 `--system-version=4.3`。
  - **多游戏自动选择实机验证（无 CLI 版本覆盖）**：
    - `RealRacing3.app`：`DTPlatformVersion=9.0, DTSDKName=iphoneos9.0, MinimumOSVersion=6.1` -> 明确记录未实现并回退 `7.1.2`，6 个共享系统库正常加载，3D 赛道流畅渲染。
    - `HyakkiTaisenEmaki.app`：`DTPlatformVersion=8.0, DTSDKName=iphoneos8.0, MinimumOSVersion=4.3` -> 明确记录未实现并回退 `7.1.2`，标题卷轴完整 2× Retina 渲染。
    - `HoldEm.app`：`DTPlatformVersion=(none), DTSDKName=(SDK_NAME), MinimumOSVersion=(none)` -> 非法 `DTSDKName` 正确回退全局默认 `7.1.2`，`320×480` 正常渲染。

### iOS 8.0–9.3.5 实现与四款真机验证 r23（IOS9-RR3-001，2026-12-10）

- 实现：
  - `src/ios_version.rs`：新增 iOS `8.0`、`8.1`、`8.4.1`、`9.0`、`9.3.5` 真机版本配置（Darwin `14.0.0`/`15.0.0`/`15.6.0`、Build、CF/NSFoundation 版本号），将 `MAX_IMPLEMENTED_IOS_VERSION` 提升至 `9.3.5`（全局默认保持 `7.1.2` 用于缺失 SDK 元数据的旧应用）。
  - iOS 8.0+ 方向相关坐标空间完整闭环：
    - `src/frameworks/uikit/ui_screen.rs`：`>= 8.0` 时 `UIScreen.bounds` 随界面方向切换（横屏 `568×320`），`UIScreen.nativeBounds` 恒定保持物理竖屏像素（`640×1136`）。
    - `src/frameworks/uikit/ui_view/ui_window.rs`：`>= 8.0` 时 `UIWindow` 已处于界面方向，不对根视图叠加 ±90° `CGAffineTransform`，直接同步 frame 并触发 `layoutSubviews`。
    - `src/frameworks/opengles/eagl.rs` 与 `src/frameworks/core_animation/composition.rs`：`>= 8.0` 时呈现基旋转取 `Matrix::identity()`，避免与已横屏的 `UIWindow` 重复旋转。
    - `src/window.rs`：`>= 8.0` 时触控坐标直接映射到旋转后的界面尺寸（`size_rotated_unscaled()`）。
  - `src/frameworks/foundation/ns_process_info.rs`：补齐 iOS 8.0+ `NSOperatingSystemVersion`、`-operatingSystemVersion` 与 `-isOperatingSystemAtLeastVersion:`。
- 自动化测试：`format.sh --check`、`lint.sh` 均 exit 0；`cargo test --lib` **351 通过、0 失败、1 跳过**（含 `ios_9_profile_selected_for_sdk_9_0`、`10.0 -> 9.3.5` 显式回退测试）。
- 真机验证（华为 SUP-AL90a `192.168.1.38:5555`，`libPomeHLE.so` SHA-256 `54fb7a99…e1e91ef6` 三方一致，全部零 CLI 版本覆盖）：
  - **Real Racing 3**：自动选择 **iOS 9.0**（Darwin `15.0.0`, Build `13A344`, CF `1240.10`, NSFoundation `1240.10`，无回退），`First glViewport(0, 0, 1136, 640)`，无 panic，3D 赛道与 Silvia S15 顺滑渲染。
  - **Death Rally**：自动选择 **iOS 8.1**，`First glViewport(0, 0, 1136, 640)`，60.00 FPS，菜单清晰居中无拉伸、无单游戏特判。
  - **Warlords**：自动选择 **iOS 8.1**，`First glViewport(0, 0, 1136, 640)`，30.01 FPS，完整 2× Retina 主菜单无方向错乱。
  - **Hyakki（百鬼大战绘卷）**：自动选择 **iOS 8.0**，`First glViewport(0, 0, 1136, 640)`，30.00 FPS，完整 2× Retina 标题卷轴正常渲染。

### Death Rally 触控无响应修复与真机验证 r24（DR-HITTEST-001，2026-12-10）

- 复现环境（零版本覆盖）：
  - 包名 `com.remedy.deathrally`，版本 `4.0.2`，选中架构 `armv7`，`MinimumOSVersion=4.3`，`DTSDKName=iphoneos8.1`，`DTPlatformVersion=8.1`。
  - 最终 `system_version`：`8.1`（来源：`Info.plist DTPlatformVersion="8.1"`，profile `8.1` / Darwin `14.0.0` / Build `12B411` / CF `1141.14` / `libc++=true`）。
  - 宿主与后端：华为 `SUP-AL90a`（`192.168.1.38:5555`），`Native OpenGL ES 1.1`（`OpenGL ES-CM 1.1 B280 / HUAWEI / Maleoon 920A`），`First glViewport(0, 0, 1136, 640)`，60.00 FPS。
- 失败点与根因：
  - 启动后游戏停在序章 `PAUSED` 菜单，点击 `RESUME` 画面像素零变化。
  - macOS 本地调试日志证实游戏在主窗口 `0x36478660`（可见，含 `EAGLTouchScreenView`）之后创建了第二个 `UIWindow`（`0x364790e0`，承载 `iPodLibraryMediaPickerController`），且从未调用 `makeKeyAndVisible` / `setHidden:false`（保持默认 `hidden = true`）。
  - PomeHLE 共享 UIKit 实现两处缺失：`src/frameworks/uikit/ui_touch.rs` 倒序遍历 `windows` 时未跳过隐藏/透明/禁用交互的 `UIWindow`，`src/frameworks/uikit/ui_view.rs` 的 `-[UIView hitTest:withEvent:]` 也未对接收者自身检查 `isHidden || alpha < 0.01 || !isUserInteractionEnabled`，导致隐藏的顶层窗口吞掉了全部触摸事件。
- 改动位置（纯共享 UIKit 实现，无游戏名/Bundle ID 特判）：
  - `src/frameworks/uikit/ui_touch.rs`：`handle_touches_down` 选窗时跳过 `isHidden`、`alpha < 0.01` 或 `!isUserInteractionEnabled` 的 `UIWindow`。
  - `src/frameworks/uikit/ui_view.rs`：`-[UIView hitTest:withEvent:]` 入口对 `this` 执行与真机一致的 `isHidden || alpha < 0.01 || !isUserInteractionEnabled` 检查。
- 自动化与真机验证（`libPomeHLE.so` SHA-256 `f5810d7b458c7da64f14a0b945c9db9c3c79aaf638eb67b6f44ccf134ecf3040` 三方一致，`format.sh --check` / `lint.sh` 通过，`cargo test --lib` 351 通过 / 0 失败 / 1 跳过）：
  - **Death Rally**（默认自动选 iOS `8.1`）：单次 200ms 按压 `RESUME` `(1125, 180)` 后成功退出暂停菜单，进入序章沙漠五车竞速画面（`dr_2.png`，60.00 FPS，无报错/panic），达到 **L4（进入实际游戏）**。
  - **回归（CTW / Warlords）**（默认自动选 iOS `8.1`，同 UIWindow/hitTest 路径）：`First glViewport(0, 0, 1136, 640)`，加载阶段 FPS 爬升 `1.42 → 5.64 → 32.10`，无报错/panic。
- 尚未验证（需用户真机多步操作）：序章实操驾驶/射击、完成第一局比赛、存档后重启读档、长时间稳定性与音频完整性，以及启动即自动弹出 `PAUSED` 菜单的偶发/必现成因。

### Fieldrunners 黑屏修复与 iOS 11.2 实现 r25（FR-IOS11-001，2026-12-11）

- 复现环境（零版本覆盖）：
  - 包名 `com.subatomicstudios.Fieldrunners`，版本 `1.8.180368`，选中架构 `armv7`，`MinimumOSVersion=8.0`，`DTSDKName=iphoneos11.2`，`DTPlatformVersion=11.2`。
  - 修复前因 PomeHLE 最高仅实现至 `9.3.5`，自动回退至 `9.3.5`；补齐 iOS 10.0–11.2 后自动选中 **iOS 11.2**（Darwin `17.3.0`，Build `15C114`，CF `1450.14`，NSFoundation `1450.14`，`libc++=true`）。
- 失败点与根因（纯共享 UIKit/Foundation 逻辑，无游戏名/Bundle ID 特判）：
  - Fieldrunners 启动后在 `default.sav` 检查完立即黑屏卡死在客体代码 `0x10726`（空 `std::map` 下 `size - 1 = 0xffffffff` 触发死循环）。
  - 客体调用栈 `0x10625 (~SoundEngine)` ← `0xfbf7 (SoundEngine::shutdown)` ← `0xb7c1 (-[EAGLView dealloc])` ← 宿主启动 `NSAutoreleasePool drain` 证实：`src/frameworks/uikit/ui_application.rs` 加载 `MainWindow.nib` 时丢弃了 `instantiateWithOwner:options:` 返回的 `top_level_objects`，而该应用的 `AppDelegate` outlet（`setWindow:`/`setGlView:`）为非强引用（`assign`），导致 `UIWindow` 及其子视图 `EAGLView` 在启动池释放时就被提前销毁。
  - 在真机切到自动 iOS 11.2 回归 **Fieldrunners 2**（`DTPlatformVersion=11.2`）时，额外暴露 `-[NSMutableURLRequest setHTTPShouldUsePipelining:]` 未实现导致 panic（iOS 4.0+ 标准 Foundation API）。
- 改动位置：
  - `src/ios_version.rs`：新增 iOS `10.0`、`10.3.3`、`11.0`、`11.2` 真机版本配置，将 `MAX_IMPLEMENTED_IOS_VERSION` 提升至 `11.2.0`，补齐单测（含 `11.2` 自动匹配与 `12.0 -> 11.2` 回退）。
  - `src/options.rs`：更新 `MinimumOSVersion > MAX_IMPLEMENTED_IOS_VERSION` 单测上限为 `12.0`。
  - `src/frameworks/uikit/ui_application.rs`：`UIApplicationMain` 保留主 nib（`NSMainNibFile`）的 `top_level_objects`（覆盖所有 iOS 版本真实行为）。
  - `src/frameworks/foundation/ns_url_request.rs`：补齐 `NSURLRequest -HTTPShouldUsePipelining` 与 `NSMutableURLRequest -setHTTPShouldUsePipelining:`，并在 `copyWithZone:` / `mutableCopyWithZone:` 中保留。
- 真机验证（华为 `SUP-AL90a` `172.20.10.6:5555`，`org.pomehle.android.hyperhlesync`，全部零版本覆盖）：
  - **Fieldrunners 1**（自动 iOS `11.2`）：黑屏完全解除，稳定 ~34.7 FPS；启动弹出宣传框后单次点击 `CANCEL` `(960, 1180)` 成功进入高清横屏主菜单（`PLAY`/`RESUME`/`HELP`/`SCORES`/`MORE`，`fr_2.png`），无报错/panic，达到 **L3（主菜单）**。
  - **Fieldrunners 2 回归**（自动 iOS `11.2`）：原 `setHTTPShouldUsePipelining:` panic 清除，`First glViewport(0, 0, 640, 960)`，已提交 `glDrawArrays` + `glDrawElements`，无报错/panic。
- 尚未验证（需用户真机操作）：Fieldrunners 1 实际进关布塔玩法、音频与存档读档。

### 真机复测 r19（WARLORDS-STRING-ABI-001，2026-12-10）

- 现象：Warlords 2.11 能进入主菜单（L3），进入地图时在 `0x48a5a`
  读取空指针而崩溃，涉及 `confirmEndTurnText` 的初始空文本。
- 根因：华为调试器在字符串赋值前确认，游戏把 `std::string(const char*, const allocator&)`
  的返回值作为 `std::string` 对象地址传入。随应用提供的 GNU libstdc++ 在 `r0`
  留下的是字符缓冲区的地址。把该地址当作对象读取时，空字符串首部的零值被
  误当成数据指针。
- 修复：`src/mach_o.rs` 将这个重载的 C1/C2 构造函数加入已验证的 ARM32
  兼容包装，调用原构造函数后在 `r0` 恢复 `this`。三个参数均由寄存器传递。
- 首轮真机验证：用户确认进入地图，「结束回合」提示显示正常（L4）。
  随后保存游戏时在 `std::ios_base` 析构时读取 `0x2c` 崩溃。
- 追加修复：`std::ostringstream` 的 D2 析构函数返回时 `r0` 为 0，游戏以它
  加上 `0x2c` 计算虚基类地址。将该流的 D1/D2 析构函数纳入同一包装，
  保留隐藏 VTT 参数及原析构逻辑，并按 ARM32 C++ ABI 返回 `this`。
  [ARM C++ ABI](https://github.com/ARM-software/abi-aa/blob/main/cppabi32/cppabi32.rst)
- 本地验证：两轮均为 Rust 单测 338 通过 / 1 跳过。
- 第二轮真机验证越过了 `0x2c` 崩溃。此次读取缺失的 `autosave.sav` 后，
  游戏尝试以无效长度调整字符串并调用 `abort()`。设备上确认第 1 槽是前一次
  崩溃留下的 0 字节文件，已重命名备份。
- 最终真机验证（华为 SUP-AL90a）：用户确认第 1 槽可保存和读回，日志无新 panic，
  新存档为 65,141 字节。地图及存读通过，已确认 L4，长期游玩待验证。

### 2026-12-03 GLES2-SHADER-002

- 复核 GLES2-SHADER-001 留下的风险：条件分支内声明 precision、后面
  另有一个 `#if ... #extension ... #endif` 块时，precision 仍会排在
  extension 之前，严格驱动照样报 `P0001`。`#else/#elif` 分支保持原
  布局，避免把声明移出分支后改变实际生效的 precision。
- 改为两段式发射：第一段输出完整指令结构（含条件块里的 `#extension`），
  第二段按原 guard 输出 precision。新增用例
  `hoists_extension_past_conditional_precision`。
- 本地验证：着色器用例 13 项、`cargo test --lib` **325 通过 / 1 跳过**、
  `cargo clippy --lib -- --deny warnings` 与 `cargo fmt --check` 通过。
  真机未复测，华为当时无线调试端口未开（`No route to host`）。
- 仓库改名后本地构建脚本缓存会内嵌旧 `CARGO_MANIFEST_DIR`，
  导致 `cc`/`cmake` 仍指向旧路径；处理方式见 AGENTS.md。

### 2026-12-03 GLES2-SHADER-003（P0001 收尾）

- 真机复测发现 DH2 仍剩 1 个 P0001：shader5 里游戏自己在 body 中部
  （`#if TEXTURE_TYPE==TEXTURE_3D / #if GL_ES` 内）写了 `#extension
  GL_OES_texture_3D`，被提升的 `precision highp float/int` 排到了它之前。
- 新增 `extract_body_extensions`：把 rest 中纯 `#if/#ifdef/#ifndef` 链内的
  `#extension` 连同 guard 提升到 precision 之前；含 `#else/#elif` 的分支
  保守不动（静态无法确定激活分支，且多为非 GLES 分支会被预处理器跳过）。
- 给 `glCompileShader` 加了失败时 dump 处理后源码（带行号）的诊断，
  这次就是靠它一眼看到第 28 行的游戏自带 extension。
- 华为真机（SUP-AL90a，hyperhlesync 测试包）复测 P0001 全部清零：
  DH2 2→0、9mm 1→0、NOVA.3 1→0、MC4 1→0、Driver 1→0、RR2 1→0，
  均无真实 panic，画面正常（DH2/NOVA.3 标题、9mm 剧情、MC4 进任务载入）。

### 2026-12-03 AUDIO-PREBUFFER-001（MC4 音频断续）

- 用户反馈 MC4 音频一卡一卡断断续续。诊断（新增一次性 render 日志）：
  rate=44100=hw_rate（**排除采样率**），游戏自设 `max_slice=1024`，
  run loop 间隔 5–16ms，单次补帧跟得上 elapsed。
- 根因：音频由主线程 run loop 驱动（`ns_run_loop.rs`），每次只补 1 个
  buffer，队列余量仅 10–30ms；MC4 主循环卡顿（加载/战斗）时队列播空
  underrun → 停播 → 等下一轮才恢复，表现为断续。
- 修复：`render_audio_unit` 增加预缓冲——按 `AL_BUFFERS_QUEUED` 深度，
  每轮补到目标 6 个 buffer（首个仍按 elapsed 追时间，后续按 max_slice）。
  单次 callback 仍 ≤ max_slice/2048（Ace Combat Xi 的 2048 约束不受影响，
  只改 buffer 个数不改单个大小）。`last_render_time`/`is_running_handler`
  只在循环后写回一次，避免 still_rendering 的 dispose 检测误判。
- 真机验证：队列从 0 一次补到 6，稳态维持 ~5 个（约 116ms 余量），
  真实 panic=0。326 单测、clippy --deny warnings、cargo fmt 全通过。
- 代价：引入约 116ms 音频延迟（对音乐无感，枪声等音效略有延迟）。
  若某游戏延迟敏感可把 PREBUFFER_TARGET 调小。其余游戏回归待复测。

### 2026-12-03 AUDIO-PREBUFFER-002（预缓冲引入的崩溃回归）

- 现象：带预缓冲的包跑起来后崩溃退出。日志定位到
  `audio_unit.rs:1588 assert_eq!(GetError(), 0)`，值为 40961
  （`0xA001 = AL_INVALID_NAME`），发生在稳态 `queued=3 produce=3` 之后。
- 根因：预缓冲循环内每轮结束都 `DeleteBuffers(al_buffers)`，被删掉的句柄
  仍留在 `al_buffers` 池里；第二轮 `pop()` 出来交给 `alBufferData` 即报
  AL_INVALID_NAME。原始单次渲染不受影响，因为函数随即返回、池子不再被读。
- 修复：循环内只 `pop()` 复用或 `GenBuffers` 新建，不再删除；
  循环结束后统一 `DeleteBuffers` 剩余项并 `clear()`（放在独立作用域里重新
  `make_al_context_current`，否则 `at_state` 的前部借用会与循环内的
  `mach_absolute_time`/`call_render_notifies` 等可变借用冲突，报 E0499）。
- 真机验证（hyperhlesync 测试包）：MC4 主菜单 → 战役 → 任务1 载入 → 战斗
  内连续运行 75 秒以上，真实 panic=0；队列稳态 4–5 个，掉到 4 时
  `produce=2` 补回；画面、HUD、字幕、中文均正常渲染。

### 2026-12-03 NSFM-001（Inotia 2 启动即崩：fileSystemAttributesAtPath:）

- 现象：Inotia 2 启动到 AudioSession 初始化之后立刻 panic：
  `Object 0x3001e1f0 (class "NSFileManager") does not respond to selector
  "fileSystemAttributesAtPath:"`（`objc/messages.rs:244`）。
- 原因：`fileSystemAttributesAtPath:` 是 iPhone OS 2.0 就废弃的 API，
  PomeHLE 的 NSFileManager 只实现了 `attributesOfFileSystemForPath:error:`，
  没补这个旧式写法。老 Com2uS/Cocos 游戏常用它查剩余磁盘空间来决定能否存档。
- 修复：新增 selector，内部直接转发到
  `attributesOfFileSystemForPath:error:`（后者本来就不失败，返回
  NSFileSystemSize/NSFileSystemFreeSize）。
- 真机验证（hyperhlesync 测试包）：启动 30 秒左右进标题
  「The Chronicles of Inotia: A Wanderer of Luone / TOUCH TO START」，
  点击进主菜单（STORY MODE / MATCH UP MODE / RANKING / SETTINGS / HELP），
  再进 STORY MODE 的 CONTINUE / NEW GAME 子菜单，全程 panic=0。
  日志中可见转发命中：`attributesOfFileSystemForPath:error:` 的 log_once 被打印。
- 备注：启动前约 30 秒是黑屏（此期间在跑广告 SDK/存档检查），标题画面随后出现，
  不是崩溃。

### 2026-12-03 PVRTC-001（MHP2G 遇到大型怪物时卡一下）

- 反馈（OnePlus PKG110 / Android 15 / Adreno 750，Podroid v1.3.2）：
  怪物猎人 P2G 首次遇到大型怪物 boss 时卡顿一下，随后恢复正常。
- 分析：MHP2G 的怪物纹理是 PVRTC（启动日志里第一张就是
  `glCompressedTexImage2D(2048x2048, 0x8c02)`，即
  `COMPRESSED_RGBA_PVRTC_4BPPV1_IMG`）。Adreno 和 Mali 都不广播
  `GL_IMG_texture_compression_pvrtc`，所以每张纹理都要在 CPU 上软解成
  RGBA 再上传：2048x2048 解出来是 16 MiB。解码走单线程 PVRTDecompress，
  macOS 单核实测 55–58 ms/张，手机上只会更慢，几张贴图叠起来就是肉眼可见
  的停顿；解完缓存进 GPU 后不再重复，所以"卡一下又正常"。
- 修复：给 PVRTDecompress 加并行入口 `PomeHLE_decompress_pvrtc_mt`，按
  word 行切分。每次 (wordY, wordX) 迭代只写四个 word 各自的一个象限，
  任意两次迭代不写同一个像素，所以切分无 race。Rust 侧
  `decode_pvrtc_with_alpha` 默认用 min(4, 核数) 个线程；小于 64x64 的
  纹理仍走单线程，`POMEHLE_PVRTC_SINGLE_THREAD=1` 可关掉并行。
- 正确性：多线程与单线程输出逐字节一致（新增单测
  `pvrtc_parallel_decode_matches_single_thread`，另用 C++ 侧对照测过
  2048x2048/1024x512/256x8/8x256 等尺寸，4bpp 与 2bpp 都测）。
- 真机（SUP-AL90a，Mali）：2048x2048 4bpp 解码 25–27 ms（4 线程），
  上传 6–9.5 ms，合计约 32–36 ms/张；单线程同机推算约 90 ms。
  纹理画面正常，无花屏。macOS 上 58 ms → 16 ms（3.5x）。
- 新增诊断日志：解码或上传耗时 >=25 ms 时打印尺寸、线程数、解码/上传
  各自耗时，方便把"卡一下"的反馈直接归因到解码还是上传。
- 仍可能残留的一次性开销：首次执行怪物 AI/动画代码时的 dynarmic JIT
  编译。若并行解码后仍有轻微停顿，需要单独加 JIT 编译诊断来区分。

### 2026-12-03 INOTIA2-003（角色命名：缺 selector + 多字符输入断言）

- 反馈（samsung SM-A356E / Android 17 / PomeHLE v1.4.0）：Inotia 2 在角色
  命名输入框敲字后崩溃。日志末段先有三条 UITextField TODO（
  `setBorderStyle:3` / `setKeyboardType:0` / `setReturnKeyType:9`）。
- 第一处：`_PomeHLE_NSString_CFConstantString_UTF8` 不响应
  `stringByReplacingCharactersInRange:withString:`（原 v1.4.0 未实现）。
  游戏在 `textField:shouldChangeCharactersInRange:replacementString:` 里
  用它拼编辑后的文本。补在 `ns_string.rs` 的 NSString 实现中：对 range
  做 clamp（与 `substringWithRange:` 一致，不抛 NSRangeException），再用
  `substringToIndex:` / `substringFromIndex:` / `stringByAppendingString:`
  组合；length 为 0 时即纯插入。
- 第二处（补完上面后在真机复测暴露）：`ui_text_field::handle_text` 里
  `assert_eq!(txt_len, 1)` 假定宿主一次只送一个 UTF-16 单元。文本经
  SDL_TEXTINPUT 进来，Android 输入法 commitText 会把整词（或整段组合）
  一次提交，四字符就触发断言（`left: 4, right: 1`）。
- 修复：`handle_text` 接受任意非空串，整段作为 replacementString，range
  取 (当前长度, 0)；空串直接返回。`handle_backspace` 同时改成按
  `char` 边界删除（`len_utf16`），避免对代理对只删半个单元。
- 验证：`cargo build`、`cargo test --lib`（327 passed / 1 ignored）、
  `format.sh --check`、`lint.sh` 均通过。真机命名流程待复测。

### 2026-12-03 INOTIA2-004（默认名字确认时字符串被当数组用）

- 反馈（samsung SM-A356E / Android 17 / PomeHLE v1.4.0）：角色命名界面
  直接确认默认名字后崩溃。
- 日志末端：`Panic at src/objc/messages.rs:244: Object 0x30023740 (class
  "_PomeHLE_NSString") does not respond to selector
  "componentsJoinedByString:"!`。崩溃前依次有 `Inotia2[0] en`、
  `fileSystemAttributesAtPath:`、三次 Flurry `logEvent:`、首次
  `glTexParameteri`/`glScissor`。
- 分析：`componentsJoinedByString:` 是 NSArray 的方法，真机上接收者一定
  是数组；PomeHLE 里它却是 `_PomeHLE_NSString` 实例。也就是某个本该返回
  NSArray 的 API 把 NSString 交给了游戏，或游戏手里的数组对象被字符串
  顶替（引用计数/对象重用）。`componentsSeparatedByString:`、
  `pathComponents`、`NSSearchPathForDirectoriesInDomains`、
  `preferredLocalizations` 等常见来源都已确认返回数组，暂未定位到具体
  调用点；反馈用户在另一台设备上，无法本地复现，先做容错。
- 修复（容错，非根因）：在 NSString 上实现
  `componentsJoinedByString:`，返回接收者自身的 copy 并打印警告。单元素
  数组 join 的结果本来就等于该元素本身，所以名字路径能继续；警告行会记
  录接收者与分隔符，便于后续结合用户日志定位真正的类型错误。
- 验证：`cargo build`、`cargo test --lib`（327 passed / 1 ignored）、
  `format.sh --check`、`lint.sh` 均通过。真机验证待反馈用户。

### 2026-12-03 RA-003（背景音乐变电流声：AudioFile 交回压缩帧，AudioQueue 解码）

- 反馈：红警 iPad 版与 iPhone 版背景音乐变成电流声（用户邮件反馈，没有
  日志，反馈机不在手上）。
- 复现（macOS 本地跑 `Red Alert.app`，主菜单会自动播 BGM）：把
  `AudioQueueEnqueueBuffer` 的入队字节按顺序 dump 出来，44.1 kHz 立体声
  下持续满电平、频谱接近平坦，确实是噪声；同时每次入队只有 256 字节。
- 根因：游戏用 `AudioFileOpenURL` 打开 `audio/Music/*.mp3`，再按 **64 个
  包** 为单位调 `AudioFileReadPacketData`，把读到的数据直接塞进
  `AudioQueueNewOutput`（ASBD 里格式硬编码成 `.mp3`）。真机 Audio File
  Services 对压缩文件返回的是压缩包，AudioQueue 负责解码；PomeHLE 的
  `AudioFile::open_for_reading` 会先解码成 PCM，于是“一个包”变成 4 字节
  PCM，64 包 = 256 字节，游戏按 64×1152 帧做缓冲和进度记账，立刻错乱，
  送进队列的就是垃圾。
- 修复（两处）：
  1. `AudioFileOpenURL` 对 `com.ea.candcra` 走新增的
     `open_for_reading_with_compressed_mp3`，MP3 以压缩帧形式返回（其它
     游戏仍返回 PCM，避免影响依赖 PCM 的调用方）。
  2. `AudioQueue` 普通播放路径补上 MPEG 解码：`requested_format_id` 为
     `.mp3`/`mp3 ` 时用 `parse_mp3_frame_header` 扫描整帧、`FrameDecoder`
     逐帧解码后交给 OpenAL；只有连续 8 个缓冲区都不像 MPEG 才退回 PCM，
     避免 PCM 数据里偶然出现的 `0xFF 0xEx` 被误判。
- 验证：本地跑红警主菜单，日志出现 `decoding MPEG audio`，dump 出的
  解码结果与 `HellMarch1.mp3`（afconvert 解码）在偏移 43008 样本处相关
  系数 0.76，确认是原曲而不是噪声。解码输出的采样率取自 MPEG 帧头，
  因此 RA-002 记录的 48 kHz 曲目也会按原速播放。`cargo build`、`cargo test --lib`、
  `format.sh --check`、`lint.sh` 均通过；真机听感待下个版本由反馈用户
  确认（只能在邮件里让对方等版本）。

### 2026-12-04 B01 三款进入游玩确认

- 用户真机确认：Dungeon Hunter 2、9mm、Sacred Odyssey 均已越过标题画面
  进入游玩界面，操作一切正常。三款评级由 L2 提到 **L4**（进入实际游戏）。
- 三者此前的 `P0001` 着色器告警已在 GLES2-SHADER-003 清零，本轮未见
  新崩溃或渲染异常。
- 未升到 L5 的原因：核心玩法深度、存档和长期运行尚未单独验证。
- 仍未完成：Driver 停在 L2（Skip 黑屏修复待复测），Real Racing 2 /
  Real Racing 3 尚无真机评级。

### 2026-12-04 RR2 加载页卡死修复（RR2-001）

- 现象：开场视频播完后停在 REAL RACING 2 加载页，右下加载标持续旋转
  但永不进入主菜单；`--print-fps` 只有 2–5 FPS，主客户机线程 100% CPU，
  10 分钟后截图与 1 分钟时逐字节相同。
- 定位：`run_inner` 每 2 秒采样客户机 PC，稳定落在
  `FMOD::CodecAudioQueue::setupAudioQueue`（`0x0025003c`）附近；给
  AudioQueue 入口加日志后，85 秒内 `AudioQueueNewOutput` 被调用
  184,658 次，形成「建队列 → 分配两块 buffer → Stop → Start →
  入队 → Dispose」的紧循环。
- 根因：菜单音乐是 CAF 容器里的 AAC（`aac `，22050 Hz，2 声道，
  1024 帧/包）。`AudioFileOpenWithCallbacks` 把文件整体解成 PCM 后再
  交给 FMOD，属性 `dfmt` 报成 `lpcm`、`pkub` 报成 4 字节、包数按帧数
  计算；FMOD 因此按「一包 4 字节」反复读取第 0 包，离线渲染请求
  0 帧，拿不到数据就把队列销毁重建。
- 修复（均在模拟器侧，未改动游戏文件）：
  1. `AudioFile` 新增 `CompressedAac`，直接解析 CAF 的 `desc`、`kuki`、
     `pakt`（VBR 包长用大端 VLQ 编码）和 `data`（跳过 4 字节 edit
     count），按真实包边界切出 AAC 访问单元。
  2. `dfmt` 返回 `aac `，`pkub`/包数/字节数均按真实包表回答；
     `kAudioFilePropertyMagicCookieData` 改为返回 `kuki` 里的 39 字节
     ESDS cookie（此前一律返回 unsupported）。
  3. FMOD 因此用 `aac ` 格式创建 AudioQueue，把压缩包入队；已有的
     `AudioQueueOfflineRender` AAC 分支用 `FrameDecoder::new_aac`
     逐包解码成 PCM，回调与播放恢复正常。
- 证据：修复后同一路径只创建 1 个 AudioQueue，入队缓冲 337 字节、
  `OfflineRender frames=256` 持续输出，成功进入主菜单；用户随后确认
  进入比赛正常（L4）。
- 排除项：`3cae90a3` 的 Sharegroup FBO 修复、`e0f923a6` 的音频改动、
  沙盒存档、网络访问均与本卡死无关（逐项回退或关闭后现象不变）。
- 待验证：赛事音乐（`RR2_Racing_*` 同为 AAC-CAF）、存档。

### 2026-12-04 RR3 启动崩溃修复（RR3-001）

- 现象：Real Racing 3（`com.ea.realracing3.bv` 4.0.5）启动约 45 秒后
  进程消失，日志尾部为
  `Panic at src/objc/classes.rs:658: Missing implementation for class
  _Podroid_NSMutableDictionary!`。
- 定位：给 `link_class_inner` 的失败分支临时加宿主 backtrace 后，
  调用链落在 `NSKeyedUnarchiver::unarchive_key`。该类名在
  `RealRacing3.app` 全 bundle（二进制 + 数据文件，含 UTF-16 形式）中
  都搜不到，最终在沙盒
  `PomeHLE_sandbox/com.ea.realracing3.bv/.../Nimble/live/persistence/*.dat`
  里找到：这些是 Podroid 模拟器写下的归档，`$classname` 带
  `_Podroid_` 前缀。
- 根因：未知类名在归档解码路径上直接 panic；Apple 的实现只是找不到
  类、解码失败，不会终止进程。
- 修复（模拟器侧）：
  1. `NSKeyedUnArchiver` 遇到未知类名时先按最后一个 `_` 拆出候选类名
     （`_Podroid_NSMutableDictionary` → `NSMutableDictionary`）再查，
     仍找不到才沿用原有的 panic 行为；命中时打 warning 日志。
  2. `objc_getClass` 改为符合 Apple 语义，未知类返回 `nil` 而非 panic
     （抗篡改探测会故意查不存在的类）。
  3. `link_class_inner` 的致命失败分支保留一条宿主 backtrace 日志，
     便于下次定位调用来源。
- 证据：同一份 Podroid 存档下重跑，日志出现 12 次
  `_Podroid_NSMutableDictionary` 和 4 次 `_Podroid_NSMutableArray`
  的 fallback warning，随后正常继续加载资源，进程存活并进入
  「赛车学校 / 基础 / 立即开始您的赛车生涯！」引导界面；用户触控
  通过引导后进入 Silverstone 赛道实际开赛（圈数 1/1、计时、
  9th / 32 MPH HUD 均正常显示），期间无 panic，退出时走正常的
  app-will-terminate 流程。
- 排除项：类名不是游戏二进制里的字面量，也不是 `objc_getClass`
  查询路径；只改 `objc_getClass` 返回 `nil` 时崩溃依旧。
- 待验证：存档写入与长期稳定性。

### 2026-12-05 DoDonPachiR 崩溃与白块（DDPR-001）

- 现象：怒首領蜂大復活（CAVE）启动即崩，`Panic at src/mem.rs:368:
  Attempted null-page access at 0x0`（PC `0x1366e`）；修好后约 2 分钟能进
  主菜单、可实际游玩，但画面出现大片白色矩形（「白块」），菜单、HUD、
  自机周围都有，遮住原本的图案。
- 定位（崩溃）：
  1. 该作 AudioUnit 的 ASBD 是**非交错 int32 立体声**
     （16000 Hz / 32 bit / 2ch / bytes_per_frame 4），
     `audio_unit.rs` 只把 float32 planar 当双缓冲，int32 planar 被当成
     交错读，guest 回调写到空指针。
  2. `NSThread` 只有 `isExecuting` 之类的状态，`-cancel` / `-isCancelled`
     没实现，音频线程停不下来。
- 定位（白块）：游戏把打包在 `data*.bin` 里的 16 位图集页交给
  CoreGraphics 转换——`CGBitmapContextCreate`（1024x1024，5 bpc，
  `kCGBitmapByteOrder16Little | kCGImageAlphaNoneSkipFirst`）+
  `CGContextDrawImage` 到 32 位预乘 BGRA 缓冲，再把该缓冲
  `glTexImage2D(GL_RGBA, GL_UNSIGNED_BYTE)` 上传。我们的 16 位→RGBA
  转换固定写 `alpha=255`，把最高位的 1-bit alpha 丢掉，整张图集变成
  不透明，于是「白底遮罩」被原样画出来。
- 修复（模拟器侧）：
  1. `audio_toolbox/audio_unit.rs`：新增 planar int32 判定，
     与 float32 共用 `planar_stereo`，新增 `interleave_int32_stereo()`
     （i32>>16 → i16 交错，`AL_FORMAT_STEREO16`），并补单测。
  2. `foundation/ns_thread.rs`：`NSThreadHostObject` 增加 `cancelled`，
     实现 `-cancel` / `-isCancelled`。
  3. `core_graphics/cg_bitmap_context.rs`：16 位页先扫一遍最高位，
     该位在整页里既有 0 又有 1 时按 **ARGB1555** 取 1-bit alpha，
     全 0/全 1 时仍按不透明 RGB555 处理（避免影响真正用 RGB555 的 App）。
  4. `opengles/gles_guest.rs`：`current_bound_texture` 不再用
     `GLuint::try_from(GLint)`，高位为 1 的纹理名（HiSilicon/Mali 会
     返回 `0xFFFFFF03` 这类名字）不再被误判成 `None`。
- 证据：macOS 本地构建 `./target/release/PomeHLE DoDonPachiR.app` 复现
  完全相同的白块，排除 Android 驱动因素；`CGContextDrawImage` 前目的
  缓冲 alpha 采样全 0、之后全 255（改后为 0/255 混合，约与图集白底
  占比一致）；改后 macOS 上主菜单、结算画面、实机弹幕画面全部正常；
  真机（SUP-AL90a）安装后进入实机游玩，分数/HUD/敌机均正常，无 panic。
- 排除项：PVRTC（全程 `glCompressedTexImage2D` 调用 0 次）、纹理上传
  失败（`glGetError` 全 0）、alpha test / `glTexEnv`（二进制根本不
  import）、ES2 上下文（该作是纯 ES1 固定管线）、上传空纹理。
- 待验证：长时间游玩、音效与 BGM、iPad 版资源分支。

### 2026-12-05 CAVE 组联测（Espgaluda2 / Mushihimesama 2 / DaiOuJou）

DDPR-001 修完后同一套 CAVE 引擎的其它三款复测：

- **Espgaluda2**：启动到「ASAGI SMARTPHONE MODE」演示，精灵、HUD、
  背景全部正常，无白块、无 panic。评级 **L4**（进入实际游玩）。
- **Mushihimesama 2**（`mushi2AC`）：先是启动即崩
  `NSNumberFormatter does not respond to selector "setGroupingSeparator:"`，
  补齐后又缺 `stringForObjectValue:`。修复见下；之后进入
  「Original Mode」演示，画面正常，无 panic。评级 **L4**。
  再往后还崩过一次 `CGContextClipToRect` 的 `todo!()`（该函数原先只
  接受「整张画布」这一种矩形，其它一律 panic）：改成把矩形按当前 CTM
  变换成设备空间路径压进 clip 栈，当前路径不受影响，裁剪由
  `put_pixel` 统一执行。修完后标题画面（含 CAVE WORLD / GAME CENTER
  按钮与版权行）和 Original Mode 实机都正常。
- **DaiOuJou**（`daioujou`）：不再在 NOW LOADING 后退出，进入实机
  弹幕关卡（分数 400 万+、MAX 65 HIT、SHOT/LASER/BOMB HUD 全正常），
  无白块、无 panic。评级 **L4**。

`NSNumberFormatter` 补齐（`foundation/ns_number_formatter.rs`）：

- 新增 `groupingSeparator` / `decimalSeparator` / `groupingSize` /
  `usesGroupingSeparator` / `minimumFractionDigits` /
  `maximumFractionDigits` 的存取器（含 retain/release），以及
  `stringForObjectValue:`（转调 `stringFromNumber:`）。
- `NSNumberFormatterDecimalStyle` 改为按上述设置做真正的千分位分组与
  小数位裁剪，而不是写死「3 位小数 + 去尾零」。
- 补单测 `decimal_style_groups_and_trims`（分组、负号、分组关闭、
  groupingSize=0、组大小 2 的前导短组）。

### 2026-12-05 BioShock（UDK）

2026-12-07 复查：用户反馈片头视频右侧仍有绿线，且之前的修复后字幕
消失，因此原先「清零后该列变黑」不应视作已通过验收。审查发现 drawable
初始化会修改并遗留 viewport，清除也受 scissor 和颜色写入掩码影响。本次
保留并恢复这些 GL 状态及独立的读取帧缓冲绑定；Android release 原生库
编译通过，基于现有测试 APK、相同调试签名重新打包安装到华为。绿线及字幕
的实际效果尚待用户在片头验证，不能据此认定根因或修复已确认。工作区原有的
present 纹理初始化改动保留，尚未验证其有效性。

2026-12-07 后续：用户确认绿线仍在。华为截图显示它位于 16:9 画面
右边缘。读取设备的 `PlaneSequence.m4v` 后，发现容器显示尺寸为
1279×720，H.264 解码帧为 1280×720；实测原解码结果的最右两列含绿色，
而绿色列在原始 H.264 数据中也能复现。现仅在显示宽度为奇数且解码宽度
恰好多一列时去掉填充，并用相邻像素消除共享色度造成的边缘污染；普通
尺寸不受影响。真实片头解码测试输出 1279×720，抽查右边缘不再有绿像素；
单元测试与 Android 原生构建通过。新 APK 尚待真机验证；该视频本身没有
内嵌字幕轨，用户反馈字幕缺失仍需另行确认其来源与显示路径。

2026-12-10（BIO-SUB-01）：用户在华为真机确认绿线消失，片头字幕仍缺失。
本地旧的 BioShock 沙盒在 `Documents/BioshockConfig/Subtitles.ini` 中保留了
开场独白和飞机对白的条目，其 `Bioshock.ini` 则设置了 `DialogSubtitles=False`
和 `ArtSubtitles=False`。这份配置并非华为当前配置。独立审查确认，当前绿线修复
仅修改解码画面像素，未修改运行时字幕读取和显示逻辑。先核对手机上的游戏字幕
设置，再在对白字幕开启但仍不可见时检查游戏的字幕绘制及视频覆盖层。华为原无线
调试地址离线，当前未修改字幕代码或手机游戏配置。

2026-12-10（BIO-MENU-01）：用户报告退出到主菜单时报错崩溃。华为旧无线
地址重连失败，尚无这次崩溃栈。主菜单会重新建立循环背景影片；审查发现
同一播放器重复调用 `play` 时会先释放现有的持有引用，再重新持有该对象，
如果该引用是最后一个就会提前销毁播放器。尚未确认此次转场走到该分支。
下一步保留 `PomeHLE_log.txt`、`PomeHLE_log_previous.txt` 和对应进程的
Android 崩溃日志，用实际调用栈区分播放器回收、图形资源重建等路径。

热点恢复后已取得实际日志。BIO-MENU-01 崩溃发生在 `swscanf` 的 `LC_CTYPE`
断言，客体二进制中实参指向日期格式 `%d/%d/%d %02d:%02d:%02d`。移除与该
ASCII 数字解析无关的 `C` locale 限制，并增加 UTF-8 locale 下的 ARM 客体回归
用例。旧版复现同一断言，修正版正确解析各字段并以状态 0 退出。Android 原生
库编译通过，测试 APK 验签、核对库文件后已覆盖安装到华为，待用户重试主菜单。
更广泛的宽字符扫描语义仍有既存限制。BIO-SUB-01 同时确认华为的 BioShock
配置也关闭了 `DialogSubtitles`，手机上的配置仍由用户在游戏内切换。

BIO-SUB-01 后续：用户开启字幕后仍复现，华为配置确认 `DialogSubtitles=True`
且 `ArtSubtitles=True`。检查本机安装的 1.3.5 二进制，确认游戏先用
`dispatch_async` 创建片头电影视图，再通过 `playEndingMovieSubtitle:` 将字幕
UILabel 添加到同一个 GLView 并置顶。主运行循环原先会先处理 selector，导致两者
同轮到达时视频视图盖在字幕上。兼容修复仅在 BioShock 该回调即将执行时提前处理
主队列。ARM 客体回归用例验证同轮执行的相对顺序，旧版为字幕在先、修正版为视频
在先。Android 构建、APK 验签与动态库比对均通过，已覆盖安装到华为，待用户
重看片头确认字幕画面。

BIO-SUB-01 验收：华为日志确认 `PlaneSequence.m4v` 先播放、游戏字幕回调随后
运行，用户确认字幕可见。样式仍有差异：游戏为该标签设置浅灰色文字、未设置背景，
当前 PomeHLE 的 UILabel 默认填白；文本 backing store 按点数分配后放大，且真机
日志确认使用系统字体替代 Century Gothic。暂停菜单还会模糊后方画面。本次只核对
样式，未修改渲染代码。

BIO-SUB-STYLE-01：从华为暂停菜单保存的 PNG 确认，原游戏帧中也存在白底和字形
模糊。给 BioShock 片头回调创建的 UILabel 使用透明背景和 2 倍像素密度。让
CALayer 按 contentsScale 分配绘制位图并映射逻辑坐标，UIKit 文字按对应密度栅格化
字形。电影合成时保留至少 2 倍密度，避免平滑模式先把文字缩回低分辨率。ARM 客体
检查验证背景 alpha 为 0、位图为 224×60，且字形相邻像素含不同覆盖率。Android
编译和 APK 验签通过，已覆盖安装华为，待获取修正后的菜单截图进行真机对照。

`com.2k.bioshock` 1.3.5，iPhone 5 profile，ES 2.0。三项修复后从黑屏走到
主菜单和开场（飞机客舱）场景。

- `glGetAttachedShaders` 在 ES 2.0 原生后端是 `todo!()`，启动即 panic；
  改为转发给真实驱动。
- **UDK 把 `precision highp float;` 写在版权块注释里**，驱动不认，于是
  Adreno 报 `S0033: no default precision defined for function 'Square'`，
  所有片元着色器编译失败、场景全黑。修复：判断「有没有默认 float 精度」
  时先剥注释（保留换行，行号不变）；注入时优先沿用注释里写明的限定符
  （这里是 `highp`，该 shader 用 RGB 打包深度，中等精度会出问题）。补丁
  流程也改成先剥注释再打，否则按行的指令搬移会把注释里的声明搬成死代码。
- 新建 drawable renderbuffer 后清零：iOS 上新分配的 drawable 读出来是
  黑色，而 Adreno 会留自己的填充图案，游戏没画到的列会透出纯绿（
  BioShock 每帧都不碰最后 1 列，放大约 3 像素的绿色竖线）。清零后该列
  变黑。

已知问题（待观察/待修）：

- 开场 `PlaneSequence.m4v` 走 `MPMoviePlayerController`，我们只是桩，
  视频和它的字幕不会出现。
- 字幕条渲染成白底浅色字（应为深色半透明底 + 白字），疑似该 overlay 的
  混合/纹理 alpha 处理有误。
- 默认 `--parallel-guest` 下启动阶段偶发
  `Message retain to 0x… has a null class`（objc 对象在多 guest 线程下被
  提前释放）。`--parallel-guest=1` 连跑多次不复现，暂时用它规避。

### 待验证

- Real Racing 3 长时间稳定性抽查（RR3-001 已修启动崩溃，实机开赛并由用户确认无问题，L5）。
- Inotia 2 默认名字确认后是否还能继续进入游戏（INOTIA2-004）。
- Inotia 2 角色命名：输入、退格、确认后名字带进游戏（INOTIA2-003）。
- 红警 iPad/iPhone 版背景音乐是否恢复，含 48 kHz 的
  `JapanCombat2Triumphal.mp3`（RA-003）。
- Driver 存档与长时间运行（DRIVER-002/003 已确认标题、主菜单、比赛与音效）。
- Real Racing 2 进入比赛与赛事音乐（RR2-001 已修加载页卡死，主菜单 L3）。
- Dungeon Hunter 2、9mm、Sacred Odyssey 的存档与长时间运行。
- 预缓冲改动对其他 AudioUnit 游戏（NOVA.3/RR2/Driver 等）的回归。
- 各游戏 L3 关卡存档可恢复（本次重启测试已清过应用数据）。
- 前台视频 `MC4 调试记录.mov`。

### 已确认

- 2026-12-03：MC4 音频断续已由用户真机试听确认修复（预缓冲 + 崩溃回归
  修复版）。AUDIO-PREBUFFER-001/002 收尾。
