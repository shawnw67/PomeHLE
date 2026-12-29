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

### Fieldrunners 2 iOS 11.2 联网/SDK 启动链修复 r26（FR2-IOS11-001，2026-12-15）

- 现象：在自动选中 **iOS 11.2**（`DTPlatformVersion="11.2"`）后，`Fieldrunners2.app`（v1.9.180445，`fieldrunners2.iphone`）进入 Chartboost/联网初始化阶段依次触发 5 处共享 Foundation / libc 缺失崩溃（无单游戏特判）：
  1. `-[NSMutableURLRequest setNetworkServiceType:]` 未实现。
  2. `src/libc/dlfcn.rs` `dlopen()` 对未实现的系统框架直接 `assert!` 崩溃，而非按 POSIX/Darwin 规范返回 `NULL`。
  3. `-[NSNumber encodeWithCoder:]` 对 `LongLong` 变体触发 `unimplemented!`。
  4. `-[NSProcessInfo globallyUniqueString]` 未实现。
  5. `-[NSURLSessionConfiguration setNetworkServiceType:]` 未实现。
  6. `-[NSString canBeConvertedToEncoding:]` 未实现。
  7. 缺少外部常量符号 `_NSURLSessionTransferSizeUnknown`（`int64_t = -1`），未解析时被留为 `0x0` 导致在 `0x294b46` 解引用空指针崩溃。
- 改动位置（全部为通用标准 Foundation / Darwin libc 实现）：
  - `src/frameworks/foundation/ns_url_request.rs`：补齐 `networkServiceType`、`allowsCellularAccess`、`mainDocumentURL` 及其 setter 与拷贝/释放。
  - `src/libc/dlfcn.rs`：`dlopen` 遇到未知库记录警告并返回 `NULL`，`dlsym`/`dlclose` 安全处理 `NULL` 句柄。
  - `src/frameworks/foundation/ns_value.rs`：`-[NSNumber encodeWithCoder:]` 补齐全部 10 种数值变体（含 `LongLong` / `UnsignedLongLong` / `Float` 等）。
  - `src/frameworks/foundation/ns_process_info.rs`：实现 `-[NSProcessInfo globallyUniqueString]`。
  - `src/frameworks/foundation/ns_url_session.rs` & `src/frameworks/foundation.rs`：补齐 `NSURLSessionConfiguration` 标准属性（`networkServiceType`、`HTTPShouldUsePipelining`、`HTTPShouldSetCookies`、`HTTPCookieAcceptPolicy`、`HTTPMaximumConnectionsPerHost`、`isDiscretionary`、`sessionSendsLaunchEvents`、`waitsForConnectivity`），并导出 `_NSURLSessionTransferSizeUnknown` 与 `_NSURLErrorFailingURLErrorKey`。
  - `src/frameworks/foundation/ns_string.rs`：实现 `-[NSString canBeConvertedToEncoding:]`。
  - `src/frameworks/foundation/ns_array.rs`：实现 `-[NSArray filteredArrayUsingPredicate:]` 与 `-[NSMutableArray filterUsingPredicate:]`。
- 验证：`rustfmt --check` 通过，`cargo test --lib` **402 通过 / 0 失败 / 19 跳过**；`hyperhlesync` APK（`libPomeHLE.so` SHA-256 `547768ae…6e339737` 三方一致）安装至华为真机（`172.20.10.6:5555`），零版本覆盖下自动选中 **iOS 11.2**，20 秒实测稳定 **60.00 FPS**（`58.76–60.07`），无 panic/致命错误。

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

### 2026-12-15 INOTIA2-005（安卓软键盘重弹、回车确认与退格删字修复）

- 现象（华为 `SUP-AL90a`，`Inotia2Luone` v1.1.7，自动 iOS `5.0`）：
  1. 角色命名界面反复点击输入框后软键盘无法再弹起，顶部白条 `UITextField` 卡住无法关闭（日志连续 17 次 `textInputOpen:`）。
  2. 首轮修复后可以输入并确认进入游戏，但按安卓软键盘退格键无法删除已输入字符。
- 根因（纯共享 UIKit / Android SDL 输入逻辑，无游戏特判）：
  - `src/frameworks/uikit/ui_view/ui_control/ui_text_field.rs`：`becomeFirstResponder` 在 `editing == true` 时直接返回，安卓用户收起键盘后未触发 `resignFirstResponder` 导致再也唤不起软键盘；单行 `UITextField` 的 `handle_text` 未将安卓多行 IME 提交的 `"\n"`/`"\r"` 转为 `handle_return`；`handle_backspace` 对 `substringToIndex:` 返回的 autoreleased `NSString` 存在多余 `release`。
  - SDL2 安卓端 `SDLInputConnection` 未覆写 API 24+ `deleteSurroundingTextInCodePoints`，在空缓冲区/无选区时 `deleteSurroundingText` 不发退格，且 `sendKeyEvent(KEYCODE_DEL)` 携带 `SOURCE_UNKNOWN` 时被 `SDLActivity.handleKeyEvent` 丢弃。
- 修复：
  - `src/frameworks/uikit/ui_view/ui_control/ui_text_field.rs`：`editing == true` 时仍重调 `window.start_text_input()`；`handle_text` 遇 `"\n"`/`"\r"` 自动触发 `handle_return`；移除 `handle_backspace` 多余 `release`。
  - `src/window.rs`：补充 `KpEnter` 映射为 `TextInputEvent::Return`。
  - `android/app/src/main/java/org/libsdl/app/PomeHleTextEdit.java` & `MainActivity.java`：不改 `vendor/SDL` 子模块，预装 `PomeHleTextEdit` 完整处理 `KEYCODE_DEL`、`deleteSurroundingText`、`deleteSurroundingTextInCodePoints` 与 `performEditorAction`。
- 验证：`rustfmt --check` 通过，`cargo test --lib` 402 通过 / 0 失败 / 17 跳过；`hyperhlesync` APK（`libPomeHLE.so` SHA-256 `1b6cd4ea…6e4b30a` 三方一致）安装至华为真机后，用户实测确认输入、退格删字、确认并进入游戏均正常。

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

BIO-MENU-02：用户反馈华为真机上 BioShock 1.3.5 主菜单点不了。截图和调试日志确认
触控命中链路本身正常：点 New Game 时 `UIWindow hitTest` 返回的是 `UIButton`，
但 `UIControl::touchesBegan` 打印 `enabled=false` 并直接返回。继续回溯发现
`-[IPhoneAppDelegate showMainMenu:]` 创建两组重叠菜单按钮：前 8 个保持可用，
后 10 个调用 `setEnabled:NO` 并 `setHidden:YES`（它们是隐藏的重复菜单项，与可见按钮
占据相同坐标）。`UIButton::hitTest:withEvent:` 和 `UISwitch::hitTest:withEvent:`
为让事件直达控件而覆盖了 `UIView` 的实现，却漏掉了 `isHidden`、`alpha` 和
`isUserInteractionEnabled` 判断，导致命中测试穿透到隐藏的禁用按钮，真实可见且
可用的按钮永远收不到触摸。修复：在 `UIView` 抽出 `allows_hit_test()` 统一可见性
门控，并在 `UIButton`、`UISwitch` 的 `hitTest` 覆盖中复用（同时 `UIView` 自身也改用它），
另加 `canHandleRequest:` 对标准 `http`/`https`/`file` scheme 返回 true，使离线失败
后端能正常创建连接并通过 `connection:didFailWithError:` 通知调用方（避免 PlayHaven
等调用方因 canHandleRequest 为 false 直接跳过请求而悬挂）。真机 Huawei
SUP-AL90a（Android 12）重新构建安装后，冷启动到主菜单点击 New Game 打开难度菜单，
再点击进入 Loading/0-Lighthouse 新游戏加载；截图及日志见
`dev-docs/arm64-evidence/bioshock-menu-final-*.png`、`bioshock-menu-final.log`。
`cargo test --lib` 434 passed / 0 failed / 20 ignored；APK SHA-256
`879e05d850c0654df917835ea0b58f97f15b618e7951c3263466bdcc7e89ce93`。未提交、未推送。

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
- 2026-12-15：Inotia 2 角色命名（键盘重弹、输入、退格删字、回车确认）已由用户华为真机实测确认正常（INOTIA2-003/005 收尾）。

### Fieldrunners 地图选择透明度与十六进制扫描（FR-MAP-001，2026-12-11）

- `com.subatomicstudios.Fieldrunners` 1.8.180368，armv7，iOS 11.2，华为 Maleoon 920A / GLES1 Native。地图选择页的标题、边框显示，中间地图被整片黑色覆盖。菜单截图及启动日志临时保存在 `/private/tmp/pomehle-fieldrunners-black/`。
- 根因：游戏的图像加载逻辑根据 `CGImageGetAlphaInfo` 判断 JPEG 是否自带 alpha；此前所有载入图像都返回 PremultipliedLast，导致实际没有 alpha 的 JPEG 被误报，游戏跳过配对蒙版并以不透明覆盖层遮住地图。原生 CoreGraphics 对游戏 JPEG 返回 NoneSkipLast。已修复图像真实 alpha 元数据，保留 RGBA 像素布局；合成 JPEG、PNG、调色板透明 PNG、位图快照测试与完整 Rust 测试（390 通过，8 忽略）通过。
- 用户在华为覆盖安装版本 `5a8ecd7b...` 后确认地图已显示。点击地图后触发 `-[NSScanner scanHexInt:]` 的十六进制前缀断言，正在修复；此时仅确认地图选择可显示，玩法和音频未验收。
- 后续点击地图的崩溃定位于 `NSScanner scanHexInt:`：原先遇合法 `0x` 直接断言。现按 Foundation 探针实现前缀、溢出饱和、失败时恢复扫描位置和空输出指针；Rust 完整测试 391 通过、8 忽略。包含两处修复的测试 APK SHA-256 `d6b63ccac923ba8efae44e1f15887fb728523243f8b4f3360189464000446d9a` 已覆盖安装并启动，待用户选择地图复测。
- 用户确认新版本地图列表已显示；点选后报告没有进入，运行日志未见新 panic。暂停菜单截图确认 `GRASSLANDS` 位于左上角，其他部分地图显示 `LOCKED`/`BUY`；等待确认点击未锁定地图后的效果，不能宣称已进关。

### Fieldrunners ARM64 实验路径横屏修正（FR-ARM64-001，2026-12-11）

- `com.subatomicstudios.Fieldrunners` 1.8.180368，同一 armv7+arm64 `.app`，macOS 实验窗口，PomeHLE ARM64 guest（iOS 11 目标），隔离存档。
- 游戏为横屏（Info.plist `UIInterfaceOrientationLandscapeRight`，支持左右横屏）。此前 ARM64 窗口按 320x480 竖屏布局，已修正：guest framebuffer/EAGL drawable 按 plist 切到 480x320；`statusBarOrientation` 返回 3/4；`shouldAutorotateToInterfaceOrientation:` 返回 YES；ARM64 呈现不再重复 `rotation_matrix()`；鼠标使用 iOS 8 直通坐标；`GL_MAX_TEXTURE_SIZE` 提到 4096。
- 真实 SDL 窗口 + 宿主机鼠标已验证：标题页横屏正向，Cancel 关闭 `fr2_upsell`，PLAY 进入地图选择，Grasslands（guest `105,111`）进入地图配置，Start（guest `245,275`）加载首局并出现 `game_hud` HUD。
- 当时首个阻塞：首局世界地图全黑，`loading` popup 背景未绘制；已由 FR-ARM64-002 修复颜色数组状态，地图现可见。仍未放塔、未验证第一波推进，不能标记为可玩。
- 证据：`dev-docs/arm64-evidence/fieldrunners-arm64-landscape-*.png`、`fieldrunners-arm64-landscape-2026-12-11.log`；详细记录 `dev-docs/arm64.md` 第 9 节。
- 回归：`cargo test --lib` 392 通过/8 忽略；最小 ARM64 App 1 通过；同包 ARMv7 Fieldrunners 与 ARMv6 HoldEm 标题/菜单正常；双架构包默认仍走 ARMv7。

### Fieldrunners ARM64 首局地图可见（FR-ARM64-002，2026-12-11）

- 同一 `com.subatomicstudios.Fieldrunners` 1.8.180368 双架构 `.app`，macOS 实验窗口，隔离存档。
- 首局 `game_hud` 黑地图的根因不是 FBO：地图纹理 51 的全屏 draw 已提交到主 FBO 2，但 `glEnableClientState`/`glDisableClientState` 未记录 `GL_COLOR_ARRAY`，`color_at()` 在颜色数组关闭时仍读取残留指针，得到 alpha 0，地图被混合丢弃。
- 修复为按 `GL_COLOR_ARRAY` 启停选择 `current_color` 或 `color_pointer`；新增 `gles64::tests::color_array_enable_controls_color_source`。
- 真实窗口已从标题页经 PLAY、Grasslands、Start 进入地图与 HUD，地图持续可见；严格回归 `arm64_fieldrunners_strict_start_draws_visible_map` 通过（`green_pixels=58753`，166.72s）。第一波推进和放塔未验收，不能标记为可玩。
- 证据：`dev-docs/arm64-evidence/fieldrunners-arm64-first-game-map-visible-2026-12-11.png`、同名 `.log`；详细记录 `dev-docs/arm64.md` 第 10 节。
- 后续用户点击 GRASSLANDS 后未进关。Android 退出记录显示进程被 LOW_MEMORY 终止；隔离复现时 Graphics 基本稳定，Native Heap 由约 40 MB 持续增长，监控在约 1.8 GB PSS 主动结束测试。临时原生分配采样显示反复创建 NSString 对象，调用栈进入 `NSScanner scanUpToString:`。该方法在 EOF 错误返回 true 且不推进，导致调用方无限循环。原生 Foundation 探针确认 EOF 和跳过空白后未扫描到内容时返回 false 并恢复原位置；已修复，等待隔离版真机复测。证据 `/private/tmp/pomehle-fieldrunners-black/alloc-live.log`、`memory-watch.jsonl`、`exit-info.txt`；临时采样代码构建后已移除。
- 隔离修复版 `bc7d02bf...` 真机复测：用户确认地图可以点击、进入加载；监控观察 PSS 约 300 MB，没有复现原先快速增长。随后因 `NSScanner scanFloat:` 未实现 panic；正在补齐浮点扫描，尚未进入实际关卡。
- 后续实现 `NSScanner scanFloat:` / `scanDouble:`，覆盖十进制、指数、失败位置、空指针及 4/8 字节输出；完整自动测试 395 通过、9 忽略。隔离 APK `6f9559d5...` 已启动，待机 PSS 约 267 MB，尚未收到进入关卡反馈，因此不宣称复测通过。测试结束后覆盖安装正常存档版 APK `3e72c57a3c51f007be225afc601813c88d659b14ad61530036db1f98d39e5f7d`；不含临时采样器或隔离沙盒路径。用户需在正常版重新进入 GRASSLANDS 验证。
- 用户在正常存档版复测进入关卡后出现 `Message nodePool ... has a null class`。ARMv7 调用点直接读取 `xmlNode->doc->_private`；原 libxml2 封装在 node->doc 放置不可解引用的 opaque handle，游戏把错误内容作为 Objective-C 对象。正在实现通用 32 位 xmlDoc 访客内存镜像和释放管理，尚未验证。

### Fieldrunners ARM64 首局放塔阻塞（FR-ARM64-003，2026-12-12 修正）

- 同一 `com.subatomicstudios.Fieldrunners` 1.8.180368 armv7+arm64 `.app`，macOS
  实验横屏窗口，隔离存档。冷启动 PLAY → Grasslands → Start 后地图与 HUD 可见。
- 触摸链已通：测试视图坐标第一座塔按钮 `(205,442)`；`touchesBegan` 触发
  `onButtonPressBuildTower...`，写入 `_towerCursorIndex=0`；拖出按钮触发
  `onButtonExitBuildTower...` 和 `buildTower...`，创建 `_towerCursor` 并调用
  `-[Map isValidBuildLocation:]`。
- 修正上一版错误结论：`_selectedTowerTileGridIndex == -1` 是建塔模式的正常
  前置条件，不是阻塞。`buildTower` 在 `0x1000e9714` 对 `selected != -1` 返回，
  只有 `-1` 才继续。
- 当前第一个可复现阻塞：`_isValidBuildLocation` 始终为 false。96 个视图坐标
  候选点（x 40..280、y 40..440，步长 40）逐点按下塔按钮、直接拖到该点、松手，
  `buildTower` 都创建了 cursor，但 valid 均为 0；`touchesEnded` 走非法分支，
  释放 cursor，没有 `buyTower:`，金币不变、地图无塔。
- 移动阶段也不重算 valid：`GameHudForm touchesMoved` 在 `0x1000ed390` 读
  `_modifyTowerMenu._trackParentPos`，false 直接返回；`buildTower` 设的是
  `_buildTowerMenu._trackParentPos`。probe 读 `_name` 确认两者分别是
  `BuildParent` 和 `ModifyTower`，不是同一对象。
- 证据：`dev-docs/arm64-evidence/fieldrunners-arm64-tower-blocked-2026-12-12.png`、
  同名 `.log`、`fieldrunners-arm64-tower-probe-2026-12-12.log`；细节见
  `dev-docs/arm64.md` 10.7。
- 回归：`cargo test --lib` 通过；首局地图回归通过；最小 ARM64 App、同包 ARMv7
  Fieldrunners、ARMv6 HoldEm 未受本轮诊断/文档改动影响。未提交、未推送。
- 修复 `nodePool` 崩溃：libxml2 解析/新建文档返回的 32 位 guest 文档镜像与 `node->doc` 共用同一地址，保留 guest 写入的 `_private`；补充文档/节点释放及常见树修改时的镜像维护。文档尾部及部分树修改仍未完全模拟。XML 文档与节点生命周期定向测试通过；完整自动测试 398 通过、10 忽略。隔离 APK `e5ee9620b29cb46c940f6b62fc74bd0b6acfeb962bf2a11f3000563d8aa44d59` 已启动并监控，待用户验证关卡；未确认后续关卡问题。正常存档版已构建待安装，SHA-256 `5300c19c9508687435d67cfa4f5018b7d5704aaa8fd299eac0434213111bfe5f`。
- XML 修复隔离测试进程以 status 0 正常退出，日志未记录新 panic，未收到用户进入关卡的结果，不能据此评定可玩。已覆盖安装正常存档版 APK `5300c19c9508687435d67cfa4f5018b7d5704aaa8fd299eac0434213111bfe5f`；关卡实际显示、操作、音频待用户复测。

### Fieldrunners ARM64 首局落塔、开火、非法落点（FR-ARM64-004，2026-12-15）

- 同一 `com.subatomicstudios.Fieldrunners` 1.8.180368 armv7+arm64 `.app`，隔离存档，
  正式 tick + 真实触摸路径（`arm64_fieldrunners_strict_tower_placement`，
  `--ignored`，334 s）。**本轮实测到：落塔、金币扣除、第一波推进、塔开火。**
  - 拖到 `(3,6)`：`_towerList` 由 0 变 1（游戏帧循环在松手后第 3 tick 提交），
    `_resources` 15 → 10，扣的正是这座塔的 cost 5。
  - 60 s 观察窗内 189 次伤害事件，敌人被打死；玩家 `_health` 20 → 20 未变。
- 根因与修复（都是共享缺口，非游戏特判）：
  - **塔不开火**：ARM64 HLE 没有 libm，未知符号兜底返回 `x0 = 0`，
    `-[Vector2f computeAngleBetweenVector:]` 末尾 `fcvt d0,s0; bl _acos` 恒得 0，
    炮塔永远对不准。已在宿主符号表补 libm（按 Apple ARM64 ABI 走 `d0/d1`、
    `s0/s1`，`_lround` 返回 `x0`）。
  - **寻路/合法落点**：`CFBinaryHeap` 的 compare 回调在结构体偏移 32（不是 24），
    `CFBinaryHeapCreate` 第 4 参是 `const CFBinaryHeapCompareContext *`、回调第三参取
    其 `info`。之前按 FIFO 实现，ARM64 路径已改成真最小堆；32 位
    `cf_binary_heap.rs` 未动。
  - **触摸集合**：`NSSet`/`NSMutableSet` 补装
    `countByEnumeratingWithState:objects:count:`。
- 非法落点（`arm64_fieldrunners_strict_tower_rejection`）：
  - **已占格子**：游戏自己报 `isValidBuildLocation=0`，松手后塔数、金币都不变
    ——“拒绝且不扣钱”成立。
  - **道路格子**：Grasslands 路足够宽，单座塔压上去仍有路可走，
    `-[Map isValidBuildLocation:]` 重跑 A* 后判**合法**，敌人路径绕行。测试改为
    断言不变量（拒绝则塔数/金币不变；接受则恰好加一座并扣它自己的 cost）。
  - 更正 FR-ARM64-003 的扫描结论：“tile y=7/y=9 全部非法”是在堆还是 FIFO 时测的，
    而 `isValidBuildLocation:` 每次都要重跑 A*，当时它的答案本身不可信。
- 仍存在的缺口（不影响本轮结论，未修）：HUD 金币/文字未绘制
  （`drawInRect:withFont:lineBreakMode:alignment:` 未实现）；
  `_projectileList`（map+88）全程为空但伤害确实发生，弹道列表位置未查清；
  墙钟 API（`_CFAbsoluteTimeGetCurrent`、`_mach_timebase_info` 等）全缺，
  真实窗口约 1.71 倍速；本轮无声。
- 证据：`dev-docs/arm64-evidence/fieldrunners-arm64-strict-tower-placement-pass-2026-12-15.log`、
  `...-tower-fires-after-libm-2026-12-15.log`、
  `...-strict-tower-rejection-road-accepted-2026-12-15.log`、
  `fieldrunners-arm64-tower-placed-2026-12-15.png`；细节见 `dev-docs/arm64.md` §13。
- 未提交、未推送。ARM64 实验默认关闭，双架构包默认仍走 ARMv7。

### Fieldrunners ARM64 真实窗口真鼠标（FR-ARM64-005，2026-12-15）

- 同一 `.app`、隔离存档、`POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_WINDOW=1`，
  CGEvent 真鼠标：冷启动 → CANCEL → PLAY → Grasslands → START → 地图与 HUD 可见 →
  点一次解暂停 → **拖塔到 (3,6) 落地** → 再拖同一格被游戏拒绝（`valid=0`）→
  第一波推进并被打完（`_waveIndex` 0 → 1）。
- 更正：上一版把“倒计时恒 10”记成阻塞点，实际是地图还在 LOADING 时就点了触摸；
  地图出来后再点一次即解暂停，模拟器无缺口。
- 窗口截图里看不到塔体（(3,6) 在树冠下），金币数字也不显示
  （`drawInRect:withFont:lineBreakMode:alignment:` 未实现）；扣钱与开火由严格回归核对。
- 证据：`dev-docs/arm64-evidence/fieldrunners-arm64-window-*-2026-12-15.png`、
  `fieldrunners-arm64-window-real-mouse-touch-2026-12-15.log`；见 `dev-docs/arm64.md` §13.7。
- 未提交、未推送。

### Fieldrunners ARM64 文字绘制与本地化（FR-ARM64-006，2026-12-15）

- 补齐共享缺口后，HUD 与菜单文字真实可见：金币 `15`、分数 `0`、生命 `20`、塔价
  `$5 / $10 / $20 / $70`、地图配置页的 `MAP SELECTION / EASY / NORMAL / HARD /
  DESCRIPTION / MODES / Classic / Extended / Endless / START`，首局提示为
  "Touch the screen to begin play"（此前全部不显示）。
- 根因四个：选择器未实现；`fontWithName:size:` 把 double 位模式低 32 位当 float（字号恒 0）；
  `_calloc` 未实现导致 `RawTextureData set_data:` 拿到 0、`glTexImage2D` 的 `ptr=0x0`；
  blitter 少了 32 位的行翻转（CG 原点左下、内存行自上而下）。
- 同轮带出两个共享缺口：`localizedStringForKey:value:table:` 从不加载 `.strings`
  （新增 `bplist00` 读取器 + 复用 32 位解析器）；`format_string` 忽略宽度 / 精度 / 标志，
  `%02d` 产出 `OfficialMapName1` 而表里是 `OfficialMapName01`，地图名查不到。
- 更正 FR-ARM64-005 的备注：「金币数字不显示」已由本条目修复，真实窗口现在可以目视核对扣钱。
- 验证：7 个新单元测试、诊断探针 `arm64_fieldrunners_text_probe`（约 96 s）、
  严格回归 `arm64_fieldrunners_strict_start_draws_visible_map`（约 170 s，含文字断言）；
  全量 `cargo test --lib` 409 通过 / 0 失败 / 20 跳过；`cargo fmt --check` 干净。
- 仍不宣称可玩或通用 iOS 11 兼容：本条目只说明文字渲染链路已通。
- 详见 `dev-docs/arm64.md` §14；证据在 `dev-docs/arm64-evidence/fieldrunners-arm64-text-*.log/png`。
- 未提交、未推送。

### Fieldrunners ARM64 启动后缺口层与默认关闭的实验开关（FR-ARM64-007，2026-12-16）

- 上一轮补的 Foundation/UIKit 选择器让四个严格回归同时 halt（35–45 s）。根因不是拦截，
  而是新注册的 `NSUUID` / `NSTimeZone`：`+[NSUUID UUID]`、`+[NSTimeZone localTimeZone]`
  一成功，Flurry / HockeyApp 初始化走得更深，撞上集合对象没有 backing store
  （`+alloc` 只写 isa、`-init` 直接返回 receiver），`-count`、`-appendBytes:length:`、
  快速枚举全返回 nil，guest 把 nil 当对象解引用（`read64 at 0x28`）。去掉这两个类后探针恢复。
- 本轮补齐：`ensure_backing`（数组 / 字典 / 集合 / 数据 / 数字）、`+arrayWithObject:`、
  `+dictionaryWithObject:forKey:`、`+numberWithUnsignedLong:`、KVO 空实现、`+distantPast`、
  `-timeIntervalSinceReferenceDate`、`-addObserverForName:object:queue:usingBlock:`、
  `-initWithLocaleIdentifier:`、`-applicationState`、`-stringByTrimmingCharactersInSet:`、
  `+bundleForClass:`、NSUserDefaults `-valueForKey:`、`-bundleIdentifier`、`-executablePath`、
  `+cancelPreviousPerformRequestsWithTarget:selector:object:`、`-URLsForDirectory:inDomains:`，
  以及 double 返回值写 d0。
- 整层放在 `POMEHLE_ARM64_DEEP_FOUNDATION=1` 后面，默认关闭；默认行为保持已验证的
  标题页 → 选图 → 地图 → 落塔 / 非法落点 / 开火 / 第一波。
- 打开后的第一个可复现阻塞：HockeyApp 的
  `___assert_rtn -[BITPLCrashReporter setCrashCallbacks:] PLCrashReporter.m:810 callbacks->version == 0`，
  之后进不了标题页。另有结构性缺口：`NSOperationQueue` / `NSDateFormatter` / `UIColor` 是
  `stub_class`，`+mainQueue`、`-setDateFormat:`、`+colorWithRed:green:blue:alpha:` 拿不到实现。
- 顺带修掉一个真实分发 bug：`install_native` 写入的 `imp: 0` 占位方法会让被过滤掉的原生方法
  分发到地址 0；guest 方法搜索与 `respondsToSelector:` 现在都忽略 `imp == 0`。
- 验证（默认行为）：标题探针 97.18 s、地图严格回归 172.37 s（`green_pixels=58687`）、
  落塔 344.90 s（`damage_events=189`）、非法落点 365.01 s、最小 ARM64 App、
  全量 `cargo test --lib` 410 通过 / 0 失败 / 20 跳过、`cargo fmt --check` 无差异；
  32 位窗口回归：同包 ARMv7 Fieldrunners 标题页、ARMv6 HoldEm 菜单，文字均正常。
- 详见 `dev-docs/arm64.md` §15；证据在 `dev-docs/arm64-evidence/arm64-deep-foundation-*.log`、
  `*-window-deep-round-2026-12-16.png`。
- 未提交、未推送。

### Fieldrunners ARM64 deep foundation 打开后的阻塞链（FR-ARM64-008，2026-12-16）

- 默认关闭的 `POMEHLE_ARM64_DEEP_FOUNDATION=1` 路径上，前一轮遗留的 PLCrashReporter
  `setCrashCallbacks:` `callbacks->version == 0` 断言根因是 ObjC 非脆弱 ivar 没有按
  libobjc `moveIvars` 滑动：`BITCrashManager._crashCallBacks` 静态偏移 56 与父类
  `BITHockeyBaseManager._appIdentifier`(56) 重叠。现已按访客父类运行时布局滑动访客子类
  ivar（跳过 HLE/stub 父类）。
- 其后依次修复：libclosure 块 `__block` 栈单元未复制到 heap（补 copy helper 调用、
  `__Block_object_assign` / `__Block_object_dispose`、extended byref ahead-of-stack
  转发）；weak 运行时 `_objc_copyWeak` 槽到槽语义与 `_objc_initWeak` / `_objc_storeWeak` /
  `_objc_loadWeakRetained`；deep 层 Foundation/UIKit 导数数据符号（如 `_NSLocaleIdentifier`）
  被绑成 trampoline 代码字节的问题（改为真实字符串对象指针槽）；deep 层缺失的
  `NSUUID` / `NSTimeZone` / `UIColor` / `NSOperationQueue` / `NSDateFormatter` /
  `NSMutableString` / `NSJSONSerialization` 及一批 Foundation/UIKit 选择器。
- 验证（2026-12-16）：deep-ON 标题探针 84.17 s（`title_screen -> map_selection`，
  `unrecognized=[]`）；deep-ON 严格地图回归 170.73 s（`green_pixels=58687`，`draws=14`，
  `unrecognized=[]`）；默认 deep-off 标题探针 83.35 s、严格地图回归 170.69 s；
  最小 ARM64 App 0.17 s；`cargo test --lib` 412 通过 / 0 失败 / 20 跳过；
  两个修改文件 `rustfmt --check` 无差异。
- 本轮未重跑 deep-ON 的落塔 / 非法落点严格回归与真实 macOS 窗口触摸；仅证明 deep
  foundation 层能把 Fieldrunners 带到标题页 / 选图 / 地图，不宣称通用 iOS 11 兼容或可玩。
- 详见 `dev-docs/arm64.md` §16；证据在 `dev-docs/arm64-evidence/arm64-deep-foundation-fix7-*.log`。
- 未提交、未推送。


### Fieldrunners ARM64 deep foundation 首局玩法对照与真实窗口（FR-ARM64-009，2026-12-16）

- 固定同一 Fieldrunners 1.8.180368 双架构包，deep-ON/`POMEHLE_ARM64_DEEP_FOUNDATION=1`
  与 deep-OFF 严格对照（同一测试二进制、各自由空基线复制的隔离存档）均通过：
  `strict_tower_placement` 均在 tile `(3,6)` 落塔，`resources 15 -> 10 (cost 5)`，
  `damage_events=189`，`lives 20 -> 20`；`strict_tower_rejection` 均拒绝已占格
  `valid=0 resources=10 towers=[153]`，道路结果 `towers=[153,228] resources=6 spent=4 cost=5`。
  未发现 deep-ON 独有玩法回归。注意 `_projectileList` 诊断计数两边都为 0，开火证据来自
  敌人扣血/击杀。
- deep-ON 真实 macOS 横屏窗口（真 CGEvent 鼠标，隔离存档）冷启动：
  CANCEL 推广弹窗 → PLAY → Grasslands → 等待 `state=1 countdown=10.0000` 后点屏幕解暂停
  → 拖 $5 塔 `291,288 -> 53.33,138.67` 得 `valid=1 resources 15->10 towers 0->1`
  → 再拖同格 `valid=0 resources=10 towers=1` → 第一波 `wave=0` 敌人 health
  `32.6 -> 26.6 -> ... -> -1.0`、resources `10->11`，随后 `wave=1 resources=12`。
  截图/日志前缀 `fieldrunners-arm64-deep-on-*-2026-12-16.png`、
  `arm64-s17-deep-on-window-2026-12-16.log`。
- 回归：最小 ARM64 App 通过（`touchCount after one touch: 1`）；默认 ARMv7 同包
  Fieldrunners 与 ARMv6 HoldEm 真实窗口标题/菜单正常（分别 `Loading armv7 slice` /
  `Loading armv6 slice`）；`cargo test --lib` 412 通过 / 0 失败 / 20 跳过；
  `rustfmt --check src/arm64_session.rs src/arm64_window.rs` 无差异。
- 第二款纯 ARM64 App（Reynard 0.22.1 build 2222a37，com.minh-ton.Reynard，thin arm64，
  MinimumOSVersion 13.0）冷启动首次失败：241 次 `Skipping ObjC class ... ObjC read at
  0x10064 is unmapped` 后 guest 在 `0x500000e84` 以 `MemoryError read64 at 0x40` 崩溃
  （`_$s10Foundation3URLVMa`/`_objc_release`/`_SecTaskCreateFromSelf`），未到首屏；
  未据此铺开新框架。
- 详见 `dev-docs/arm64.md` §17；证据在 `dev-docs/arm64-evidence/arm64-s17-*`。
- 未提交、未推送。


### Terraria 4.4.14 纯 ARM64 实验窗口首次启动（FR-ARM64-010，2026-12-16）

- 固定包 `~/Downloads/f81235f8221923cb012276fb89cf3d85.ipa`：Terraria 4.4.14
  （build 101081，com.505games.terraria，MinimumOSVersion 11.0，横屏，thin arm64 主程序
  70,704 字节 Unity launcher，内嵌 thin arm64 `UnityFramework` / `PlayFabParty`）。
- 初始失败：`Image has no __objc_classlist section`（exit 1）。已做最小通用修复：
  `Objc64Runtime::load_image` 将缺少 `__objc_classlist` 视为 0 个 ObjC 类并补单测；无游戏特判。
- 修复后首个阻塞：`NSBundle` 的 `-isLoaded`/`-load`/`-principalClass` 未识别，当前 ARM64
  session 不加载 `.app/Frameworks`，`UnityFramework` 未加载、`runUIApplicationMain...` 未进入；
  窗口纯黑，未到可交互首屏/点击。按范围未铺开内嵌 framework 加载。
- 证据：`dev-docs/arm64.md` §18、`dev-docs/arm64-evidence/arm64-s18-terraria-*`、
  `terraria-arm64-window-black-2026-12-16.png`。`cargo test --lib` 413 passed / 0 failed / 20 ignored。
- 未提交、未推送。

### ARM64 最小内嵌 framework 加载链路与 Terraria 复测（FR-ARM64-011，2026-12-16）

- 实现最小多镜像加载：`mach_o64` 支持 dylib/bundle filetype 与独立 slide 基址，
  `dyld64` 拆分 `rebase_image`/`bind_symbols`，`objc64` 增加镜像类名加载与 bundle 对象路径，
  `arm64_session` 增加 `GuestImageRecord`、包内 framework 依赖递归、rebase→ObjC→bind→`+load`→
  `__mod_init_func` 顺序、`NSBundle` 的 `+bundleWithPath:`/`-isLoaded`/`-load`/`-principalClass`
  拦截及失败缓存；无宿主 `dlopen`、无游戏名/Bundle ID 特判。
- 自制 `tests/arm64_framework_app/build/FrameworkTestApp.app` 通过：guest 真实路径加载内嵌
  `Tiny.framework`，`isLoaded` false→true，`load` YES，`principalClass` 为真实类
  `TinyAnswer@0x200008140`，调用 `answer` 得 4242，`initializerCount`/`loadCount` 均为 1，
  重复 `load` 不重复映射/初始化；缺失或非 Mach-O framework 明确失败。独立映射
  `0x200000000`，`first_missing=None`。
- Terraria 4.4.14（build 101081，deep-off，隔离存档）仍未通过：`UnityFramework` 映射到
  `0x200000000` 后，其依赖 `PlayFabParty` 映射到 `0x203000000`，绑定 2779 个符号、545 个
  未解析、首个 `__ZNKSt11logic_error4whatEv`；第 313 个 `__mod_init_func` 初始化器调用
  未实现的 C++ stdlib 符号导致 `MemoryError`（`write64 at 0x20`）。`NSBundle -load` 返回 NO、
  `principalClass` nil，未进入 `runUIApplicationMainWithArgc:argv:`；窗口 480x352 纯黑，
  未到首屏/点击。
- 回归：`cargo test --lib` 414 passed / 0 failed / 20 ignored；最小 ARM64 App 通过且
  `touchCount=1`；Fieldrunners ARM64 deep-off 严格进图/落塔/拒绝四项通过（严格日志另含
  §8.1 已标注过时的历史 interaction 诊断失败）；默认 ARMv7 Fieldrunners 与 ARMv6 HoldEm
  真实窗口正常；`rustfmt --edition 2021 --check` 相关文件通过。
- 证据：`dev-docs/arm64.md` §19、`dev-docs/arm64-evidence/arm64-s19-*`；最终
  `target/debug/PomeHLE` SHA-256 `210e2063ab537fd376921ceda0cb57b915f53e67ad579f33a9cda7c41f8b2ab7`。
  未改原包/真实存档，ARM64 实验与 deep foundation 默认关闭不变，双架构默认 ARMv7；
  未提交、未推送。

### MC4 片头后黑屏排查（MC4-MENU-20261214）

- 用户确认 Fieldrunners 正常。MC4 1.2.1 在华为热点设备上播放片头后黑屏，视频结束通知和 GL draw 已出现，当前日志没有明确 panic。菜单截图为全黑；与 12 月 10 日启动黑帧场景类似，尚不能断言何时回归。
- 游戏寻找 `swf_mainmenu.swf`，随后以 `.//var/.../data/3629518052.sobfs` 回退；手机存在该文件，文件头为 Flash `FWS`。两份启动 `.obfs` 文件也存在，但其相对路径读取失败。
- 隔离测试依次允许符合严格条件的数字 `.sobfs`、`.obfs` 只读重试：前者读取失败由 16 次降为 0，纹理解码增加，但 45 秒与 120 秒截图仍为全黑、进程存活。该假设未证实为黑屏根因，已撤回本轮特定游戏路径扩展；未更改其他既有代码。
- 视频停止时实际视频视图会移除；modal 展示和 dismiss 均为空实现，不能单凭 dismiss TODO 断言遮罩残留。下一步应比较 drawable 原始内容与合成结果，并跟踪片头结束后的视图及绘制状态。历史成功场景旧日志不可用，回归起点未确认。
- 证据：`/private/tmp/pomehle-mc4-black-20261214/retest`、`long-run`、`retest2`；测试时原存档目录校验无变化。已恢复安装原正常测试版 APK，SHA-256 `5300c19c9508687435d67cfa4f5018b7d5704aaa8fd299eac0434213111bfe5f`。

- 真机图形跟踪显示片头后持续绘制；慢路径读回画面约 72.6 万像素非黑。图层树诊断证实游戏层在可见窗口，主线程持续合成，但该全屏层 `opacity=255`，导致全屏直接呈现条件不成立。`CALayer.setOpacity:` 未遵守 Apple 规定的 0–1 边界；现改为存储及隐式动画前截断，UIView alpha 通过同一 setter 生效，NaN 行为不作推测。
- 隔离修复版 `43b55e866452e042487f4dcfe4dd8aa302ae140a80aec72c6d5b41fafc70b2be` 华为复测：片头结束后截图显示 MC4 标题及“触摸屏幕”，无 panic；尚未验证主菜单、关卡、输入和音频。正常存档版 APK `051b2514f465f30bf6af695fefb21be105386bcbf0e11819e3280e7c149b3061` 已覆盖安装；隔离测试原存档未改变。相关证据在 `/private/tmp/pomehle-mc4-black-20261214/opacity`、`tree`、`readback`。未提交、未推送。

### MC4 点击标题后黑屏与崩溃（2026-12-15）

- 当前报错来自临时的离线诊断 APK。点击标题触发广告请求，原先连接返回 nil，游戏停在黑屏。诊断版补发失败回调后，客体在 PC `0x228272` 访问空地址。反汇编确认它读取未导入的 `_NSErrorFailingURLStringKey`（重定位槽 `0x92806c`）。资源路径重试、强制合成和旧系统版本对照均仍黑屏，已撤回本轮资源路径试验。
- Foundation 导出旧错误键及现有同值别名。在离线时也允许构造请求，复用异步失败回调并带上失败 URL；执行路径仍报告真实离线错误。
- 华为正常存档版 APK `fcbdc00eae3b7e368d916a327d7846d2e754c7b09c37f75f9fcd03fd54e06b23` 已覆盖安装。使用自动 iOS 7.1，在点击标题后看到广告失败并恢复到已有检查点。游戏内截图确认关卡画面、字幕及 HUD，日志无 panic，达到 L4；关卡音频和战斗操作未验证。游戏自动更新了 `SaveGame.bin`，检查点哈希未变，启动前主存档已由游戏转存为备份，备份副本哈希已核对。
- 库测试 401 通过、16 忽略。截图、调用栈、APK 及存档校验在 `/private/tmp/pomehle-mc4-resume`。未提交、未推送。

### PunchBox DNF 横屏回归（2026-12-15）

- 华为前台为 `com.punchboxstudios.dnfdixiachengyuyongshi` 1.0.1（`raki.app`）。包声明只支持横屏，自动选 iOS 6.0。旧测试版虽然以横屏窗口启动，但根视图初始化时分配的是 320×568 的 EAGL 缓冲。窗口跳过横屏布局，标题图案侧转且被拉伸。
- 游戏的 `EAGLView.layoutSubviews` 会释放旧缓冲并在下一帧按当前尺寸重建。iOS 6 下，允许已接受横屏的根控制器在拥有自定义布局的 EAGL 视图上执行旋转并重新布局。保留无自定义布局的回退和现有系统选择规则，不改游戏配置。
- APK SHA-256 `631df7f2bd95c40e2412f2daded4f127b7bdcfed9c5de172bdbb5baa0b2d3ae8` 已覆盖安装华为；从正常库入口打开，仍是自动 iOS 6.0，游戏内截图显示正常横屏标题及触摸提示，同一段日志无 panic。证据在 `/private/tmp/pomehle-dnf-orientation/before` 和 `fixed`。原版方向对照和最终方向边界测试通过；未验证关卡和触控映射，未提交或推送。

### Nexon DNF 鬼剑士的存档页缺图（2026-12-15）

- 华为同一存档页显示鬼剑士标志、返回键和文字，但背景、按钮底图及角色均消失。游戏为 `com.nexonmobile.dnfswordman` 1.2.2，自动 iOS 4.3，视口 480×320。反汇编确认 `Documents` 资源打开失败后会主动从游戏包回退；相关素材实际存在。临时对照旧默认 iOS 7.1.2 仍缺图。
- 游戏按 `CGImageGetAlphaInfo` 选择 RGBX 位图，把 `CGContextDrawImage` 的结果直接上传为 RGBA 纹理。未写入的 X 字节为零，纹理因而全透明。同样的正常绘制在原生 Core Graphics 会把覆盖像素的 X 字节写为 255。PomeHLE 修正 RGBX/XRGB 正常图像绘制的填充写入，覆盖大、小端字节序，保留未覆盖像素。
- 修复版 APK SHA-256 `7a4d007836fa13b59cb1326ff2b85628e134b28c5a043cb5dde0665e7bce3696` 覆盖安装华为。从正常入口回到同一存档页，背景、四个角色预览、选中框和按钮底图恢复。库测试 402 通过、17 忽略。原生参考和实机截图在 `/private/tmp/pomehle-dnf-swordman`。未进入实际关卡，未提交或推送。

### 2026-12-15 NFSS2-001（《极品飞车：变速2》启动崩溃链与主菜单黑屏修复）

- 基本信息：`com.ea.nfss2.inc`（`nfss2_iphone_NA.app`）v1.2.93，加载 `armv7` 切片；`Info.plist`：`DTPlatformVersion="5.0"`、`DTSDKName="iphoneos5.0"`、`MinimumOSVersion="3.0"`，自动选择有效 iOS 版本 `5.0`（零版本覆盖、零包名特判）；真机华为 `SUP-AL90a`（Maleoon 920A，Native OpenGL ES 2.0 + Core Animation ES 1.1 合成器）。
- 失败点与纯共享框架修复：
  1. `NSInvocation setArgument:atIndex:` 遇 `@encode(SEL)`（`:`）panic -> 在 `src/frameworks/foundation/ns_invocation.rs` 补齐 `:` 及标量类型编码（`c`/`C`/`B`/`s`/`S`/`i`/`I`/`l`/`L`/`q`/`Q`/`d`）的存储、寄存器计数与参数写入。
  2. `+[NSObject superclass]` 缺失（`AS_RequestData`）-> 在 `src/frameworks/foundation/ns_object.rs` 实现 `+[NSObject superclass]` 与 `-[NSObject superclass]`。
  3. `-[NSObject dictionaryWithValuesForKeys:]` 缺失（`AS_RequestData`）-> 在 `src/frameworks/foundation/ns_object.rs` 实现标准 KVC `dictionaryWithValuesForKeys:`。
  4. `+[NSArray allocWithZone:]` 断言不支持子类分配 -> 在 `src/frameworks/foundation/ns_array.rs` 使 `NSArray` / `NSMutableArray` 支持自定义子类分配（与 `NSDictionary` 一致），并在基类补齐 `objectEnumerator`、`reverseObjectEnumerator` 与 `NSFastEnumeration`。
  5. `AS_NSDictionaryJSONSerializable`（`NSDictionary` 自定义子类）调用 `allKeys` 失败 -> 在 `src/frameworks/foundation/ns_dictionary.rs` 基类补齐基于 `keyEnumerator` 的通用 `allKeys` 与 `NSFastEnumeration`。
  6. `[UIImage imageNamed:nil]` 触发 `objects.rs:325` 空对象 `unwrap()` -> 在 `src/frameworks/uikit/ui_image.rs` 对 `name == nil` 提前返回 `nil`。
  7. 启动后 60 FPS 播放音乐但仅显示左上角 Origin 图标、主菜单全黑 -> 图层树与读回诊断证实 `read_renderbuffer` 正常读回 640×960 非黑帧（最大 RGB `[255,255,255]`），但 `CAEAGLLayer` 同时带有初始 `displayIfNeeded` 留下的全黑 `cg_context`，导致 `src/frameworks/core_animation/composition.rs` 在上传 `presented_pixels` 后紧接着被 `cg_context` 覆盖回全黑（且 UV 翻转判断也受 `cg_context` 干扰）。修复为 `presented_pixels` 存在时跳过 `contents`/`cg_context` 覆盖并始终使用翻转 UV，同时补充 `upload_rgba8_pixels` 的 `GL_CLAMP_TO_EDGE` 并在 `draw_opaque` 时跳过多余的 `GL_COMBINE`。
  8. 点击菜单进入比赛后黑屏 -> Origin 叠层隐藏后切回 GLES2 直呈快路径（`present_renderbuffer_es2`），诊断证实 `CopyTexSubImage2D` 已正确拷出非黑像素（`src_mid == tex_mid == [19,21,21,45]`），但缓存的全屏四边形 VBO（`quad_vbo=1`）被游戏侧在切换场景时清理/覆盖为 `vbo_size=0`。在 `src/frameworks/opengles/eagl.rs` 的 `ensure_present_objects` / `ensure_present_program` 补充 `IsBuffer` + 大小校验及 `IsTexture` / `IsFramebuffer` / `IsProgram` 失效自动重建。
- 同步修复（来自前一份 `PomeHLE_log_previous.txt` 中 Fieldrunners 2 的延迟崩溃）：在 `src/frameworks/foundation/ns_calendar.rs` 补齐 `+[NSCalendar autoupdatingCurrentCalendar]`。
- 验证：`rustfmt --edition 2021 --check` 通过，`cargo test --lib` 402 通过 / 0 失败 / 19 跳过；`hyperhlesync` APK（`libPomeHLE.so` 三方 SHA-256 `50a1a8c350b51714f628f998ce0a9aaa552d84cf42ff0c8278e33547020d3404` 一致）安装至华为真机后，0 覆盖启动到达主菜单，点击 `QUICK RACE TRIALS` 后不再黑屏，已正常显示 **SPRINT Loading...** 赛道加载画面（截屏 `/tmp/pomehle-android-logs/nfss2-fix/nfss2_race_fixed.png`）。加载末尾触发一次 `Attempted null-page access at 0x9`（`ServerTime::isServerTimeValid`，`s_instance = 0x1`），待复测与进一步定位。未提交、未推送。

- 2026-12-15 后续：华为 Wi-Fi 当前崩溃为同一游戏。日志 `/private/tmp/pomehle-live-crash/org.pomehle.android.hyperhlesync-PomeHLE_log.txt` 的主线程 PC `0x91fe0` 在 `midp::Manager::update` 访问一个 vtable 为 0 的对象。前一次 `...PomeHLE_log_previous.txt` 的 PC `0x5d868` 在 `m3g::IndexBuffer::setIndices`，因 `OpenGLESManager::m_gl` 为 1 而访问空页。
- 反汇编发现有确切的越界候选：`OpenGLESManager::removeBuffer` 不检查写入索引，256 项的 `s_buffersToBeDeleted` 位于 `0x415c50`。第 256 次写入落到 `m_gl`（`0x416050`），第 318 次写入落到先前也出现值 1 的 `ServerTime::s_instance`（`0x416148`）。这能解释两处指针损坏，但尚无运行时证据证明队列达到上述索引，也不能单凭此解释主线程 player 对象 vtable=0。下一步应在隔离存档环境监测 `removeBuffer` 和 `flushDeletedTextures` 的队列长度、线程、GL 上下文及越界写入者，再确定修复方式。
- 当前故障未修复；未修改或安装 APK，未重启游戏。旧日志与可执行文件已只读备份到 `/private/tmp/pomehle-live-crash`。CodeBuddy 因沙箱拒绝监听 localhost（EPERM）无法启动，独立只读审查由工作智能体完成。
- 2026-12-15 本轮隔离复现：华为 `192.168.1.38:5555`、`NFS Shift 2` v1.2.93、默认 iOS 5.0；测试版使用单独的 `PomeHLE_nfss2_probe` 和 `probe_nfss2_...` SQLite 命名空间，未改写原始存档。最初复制出来的 SQLite 文件属主为 shell，应用无法打开；修正**副本**权限后再次复现同一 `0x91fe0` 崩溃。日志 `/private/tmp/pomehle-live-crash/stack-race.log`、`aq-race.log`。
- 动态证据：`Manager::update` 遍历 `Player` 时读取空虚表。引用计数和释放调用栈表明 `TrackObject::destroy → MediaManager::freeMedia` 后，主线程音频播放器通知路径对对象最后一次 `_decRef`（旧值 1），`PlayerIPhoneCoreAudio` 析构并 free；管理器随后仍持有该对象指针。`Mem::free_in_heap` 默认清零小块堆内存，因此出现空虚表；目前不能断定让释放内存不清零能安全修复根因。一次崩溃现场的图形删除队列长度为 24；不足以证实此前猜测的 256 项越界。
- 音频队列探针发现同一队列连续出现 `stopped` 通知，与 [Apple 音频队列状态通知说明](https://developer.apple.com/documentation/audiotoolbox/kaudioqueueproperty_isrunning) 中的状态变化行为不一致。试验仅在状态实际改变时通知的共享修正：Android 构建成功，但同场景仍以同一 `0x91fe0`、同样的音频播放器释放路径崩溃（`/private/tmp/pomehle-live-crash/fix-race.log`），因此作为本次修复 **REJECT** 并已撤回；不得宣称已经解决，也不应仅靠关闭释放清零隐藏问题。
- 后续：追踪 AudioQueue 属性通知向游戏主线程投递时的对象持有关系、`midp::Manager` 两个 Player 容器的生命周期及线程时序；对照真实 iOS 或已知可工作的旧版，确认回调时序，再做通用修复和音频游戏回归。调查结束已覆盖安装回原 `hyperhlesync` APK（`/private/tmp/pomehle-live-crash/current.apk`），诊断副本权限已收紧；未改原始存档、未推送。
### 2026-12-15 NFSS2-002（AudioQueue IsRunning 通知改为 run loop 投递，游戏进入实际比赛）

- 根因（共享框架，非游戏特判）：PomeHLE 在 `AudioQueueStart` / `AudioQueueStop` 内部**同步**调用 `kAudioQueueProperty_IsRunning` 监听器。Core Audio 的属性监听回调由队列的 run loop 投递，同步调用会让应用代码在"启动/停止队列的那一次调用"里重入。NFSS2 的 `midp::Manager::update`（run loop 定时器任务）持有 `s_Manager_lock` 遍历自己的 Player 向量并调用 `PlayerIPhoneCoreAudio::update(flag)` → `[AudioQueueAction startQueue:/pauseQueue:]` → `AudioQueueStart/AudioQueuePause`，同步通知于是把 `midp::AudioQueue_property → propertyCB → Player::stop()/notifyListeners` 嵌进遍历循环，客体在循环中销毁 Player，随后 `Manager::update` 在 `0x91fe0` 读到空虚表。
- 修改（仅 `src/frameworks/audio_toolbox/audio_queue.rs`）：
  1. `AudioQueueHostObject` 增加 `pending_is_running_notification`；`notify_aq_is_running` 只记录状态变化，由 `handle_audio_queue`（run loop）投递；监听器已移除或队列已销毁则不投递。
  2. 仅在运行状态**真正变化**时通知：`AudioQueueStart` 已运行、`AudioQueueStop` 已停止（例如 `AudioQueuePause` 之后）不再重复通知。
  3. `AudioQueueRemovePropertyListener` 在移除监听器前先投递挂起的变化，避免"同一函数内停止队列并注销监听"的应用永久丢失该通知。
- 实机验证（华为 `192.168.1.38:5555`，`org.pomehle.android.hyperhlesync`，默认 iOS 5.0，零版本覆盖）：启动后进入比赛并持续运行，完整 3D 赛道与 HUD（POS/TIME/PTS/转速/时速），截图 `/private/tmp/pomehle-live-crash/async-aq-run1.png`、`final-run.png`；此前同一路径在加载末尾即崩溃。这是本轮确认的进展。
- 仍未解决：比赛结束回到菜单（Origin 叠层重新出现）时仍会崩溃，本轮观察到两种形态：
  - `midp::Manager::update` 第二循环读到已释放 Player（PC `0x91fe0`，与此前相同）；
  - `-[AudioQueueCloser closeQueue:]`（PC `0x90e70`）读到已被复用为字符串数据的 20 字节结构体。
- 完整生命周期探针（只记录 Player 的引用计数，环形缓冲不再被无关事件冲掉）给出的记账：
  `createPlayer` 分配 → `+1`(调用者) `+1`(Manager 向量 `addElement`) `+1`(MediaManager) `−1` → 2；`MediaManager::freeMedia`（线程 3）`+1`/`−1`/`−1` → 1；主线程 `closeQueue:` 再 `−1` → 0 并析构，而 Manager 向量仍持有该指针（崩溃时 dump：该条目 `vtable=0x0 refcount=0`）。
  结论：客体在 `PlayerIPhoneCoreAudio::close()` 里用 `performSelectorOnMainThread:withObject:waitUntilDone:NO` 异步排入 `closeQueue:`，结构体只保存**裸** Player 指针；`closeQueue:` 的 `decRef` 释放的正是 Manager 向量持有的那一份引用，Manager 侧没有对应移除，因此 `closeQueue:` 先跑还是 `Manager::update` 先跑都会出问题。这是客体自身的引用计数/时序缺陷，尚未找到可在共享框架内安全修复的方式；不得用"释放内存不清零"掩盖。
- 上一轮的"仅在状态变化时通知"试验是在**同步**投递下做的，因此无效；本轮改为 run loop 投递后才生效。
- 验证：`cargo test --lib` 409 通过 / 0 失败 / 20 跳过；`dev-scripts/format.sh --check` 干净；最终 APK `/private/tmp/pomehle-live-crash/nfss2-aq-final.apk` 已覆盖安装到华为并复测进入比赛。未提交、未推送。
- 注意：本轮诊断探针曾临时把 `SANDBOX_DIR` 改为 `PomeHLE_nfss2_probe`，期间另一个本地会话的回归测试把沙箱写到了仓库根的 `PomeHLE_nfss2_probe/`；探针代码已全部还原（`src/paths.rs`、`src/libc/stdlib.rs`、`src/libc/libkern/os_atomic.rs`、`src/environment.rs`、`src/frameworks/libsqlite3.rs`），该目录为遗留物，未删除。证据日志在 `/private/tmp/pomehle-nfss2-probe2/`。
### 2026-12-15 NFSS2-003（回菜单崩溃定位与定向引用保持，比赛→菜单全流程通过）

- 上一条（NFSS2-002）遗留的崩溃已定位为客体自身的引用计数缺口，并用一个带守卫的定向规避补上。
- 完整记账（探针只记录 Player 引用计数，环形缓冲不再被无关事件冲掉）：
  `Manager::createPlayer` 分配 → `+1`(调用者) `+1`(Manager 向量 `addElement`) `+1`(`MediaManager::loadMedia`) `−1`(调用者引用转交) → 2，即 {Manager 向量, MediaManager 向量}；
  `MediaManager::freeMedia`（线程 3）`+1`(临时) `−1`(MediaManager 向量) → 调用 `Player::close()` → `−1`(临时) → 1；
  主线程 `-[AudioQueueCloser closeQueue:]` 再 `−1` → 0 并析构，而 Manager 向量仍持有该指针。
  反汇编确认 `PlayerIPhoneCoreAudio::close()`（`0x8fa5c`）与 `-[AudioQueueStructObject initWithAudioQueue:]`（`0x8e444`）都**没有**为挂起的 `closeQueue:` 取引用，`closeQueue:` 释放的正是 Manager 向量那一份，因此无论 `closeQueue:` 先跑还是 `Manager::update` 先跑都会出问题（前者让 `Manager::update` 读到已释放 Player，后者让 `closeQueue:` 读到已复用为字符串的结构体）。
- 规避（`src/frameworks/foundation/ns_object.rs`，仅 `com.ea.nfss2.inc` + 选择子 `closeQueue:` 时生效）：在 `performSelectorOnMainThread:withObject:waitUntilDone:` 入队时，为参数对象（`AudioQueueStructObject`，结构体指针在唯一 ivar、偏移 4）里 `+0x10` 的 Player 引用计数加一。不打补丁、不调用客体函数；vtable 必须落在应用数据段、基类偏移 ≤ 0x1000、计数 ≤ 0xffff，任一不满足即跳过。挂起的 `closeQueue:` 随后释放这一份，Manager 的定时器按既有逻辑在计数降到 1 时移除并析构 Player，两条路径都不再碰到已释放内存。
- 实机验证（华为 `192.168.1.38:5555`，`hyperhlesync`，默认 iOS 5.0）：启动 → 自动进入比赛 → 跑完 → 回到主菜单（`SHIFT 2 UNLEASHED` 标题与 `QUICK RACE TRIALS / CAREER / RACE FRIENDS / SINGLE RACE`），全程 0 panic；规避共触发 34 次（日志 `Applying game-specific hack for NFS Shift 2: retained player ...`）。截图 `/private/tmp/pomehle-live-crash/retain-run.png`、`retain-tap2.png`。此前的 `0x91fe0` / `0x90e70` 崩溃不再出现。
- 未验证：手动点击菜单开始比赛（一次 `input tap` 后仍停在菜单，疑似该游戏菜单的输入路径未被这次点击命中），关卡内操作与音频听感未验证。
- 验证：`cargo test --lib` 410 通过 / 0 失败 / 20 跳过；`dev-scripts/format.sh --check` 干净；APK `/private/tmp/pomehle-live-crash/nfss2-retain.apk` 已覆盖安装。未提交、未推送。

### 2026-12-16 NFSS2-004（Shift 2 加速音效失真，真机听感已确认）

- 环境与复现：华为 SUP_AL90a，独立测试版，解压安装的 NFS Shift 2 1.2.93，生效 iOS 5.0。Quick Race Trials → SHIFT CUP → 第一场，踩油门。用户在隔离存档上先确认失真，修复后同场确认油门声正常。此项 PASS，已进入比赛，未重评整款游戏的长期稳定性。
- 根因：游戏在 0x91bfc 和 0x91c38 查询 ffmt、dfmt，只有 WAVE + lpcm 走 PlayerIPhoneOpenAL，其他走 PlayerIPhoneCoreAudio。旧实现将普通 WAV 也报为 caff，发动机循环样本走了没有动态调音路径的 AudioQueue。修前比赛日志有 16 个单声道队列，没有客体 alBufferData 或 AL_PITCH。
- 修改：src/audio.rs 在解析时保留 WAV/CAF 容器，含高位深 WAV 转 PCM16 和 CAF 内 AAC。src/frameworks/audio_toolbox/audio_file.rs 按容器回答文件类型，取代 Mirror’s Edge 的包名判断。其他未识别容器仍使用旧的 CAF 回退。未修改游戏、音量、系统版本或已存在的退出崩溃修复。
- 对照：修后捕获 32 次 OpenAL 上传，13 个 22050 Hz 单声道 PCM16 缓冲区与 R34 发动机样本长度对应（文件长度减 4096 字节）。前 1000 次 AL_PITCH 调用均为 1.0，记录上限使本轮无法从数值证明后续变调幅度。听感结论来自用户真机对照。临时证据在 /private/tmp/shift-audio-pkg/ 的 race6.log、after5.log、engines.txt。
- CodeBuddy NFSS2-004-R 只读复核：提醒 WAV 非对齐字节读取、短读和旧包名特判的回归风险。Lead 核对 hound 的 seek 会乘声道数，整帧定位无误。该游戏从 0 按实际 PCM 字节数整段读取，未调整其他读取契约。非对齐读、其他解码后端回退和 Mirror’s Edge 真机交叉验证待单独跟进。
- 验证：最终 cargo test --lib 411 通过、0 失败、20 忽略，涉及 Rust 文件格式和 diff 检查通过。移除本轮临时隔离及音高探针后重新构建并覆盖安装，手机与本地 fix.apk 的 SHA-256 均为 cecd22d1187a74f925b4f50de3d0bbbc0b317bdd5f7944ab3bde3956317ea55b。最终包未再次操作真实存档。

### Terraria ARM64 PlayFabParty 第 313 初始化器与 std::string ABI（FR-ARM64-012，2026-12-16）

- 固定 Terraria 4.4.14（build 101081）纯 ARM64 包、deep-off、隔离存档复测。PlayFabParty 第 313 个模块初始化器（RVA `0x298184`）原先因 libc++ `basic_string` 初始化/拷贝/析构未实现，在 pair 拷贝构造返回 `x0=0` 后触发 `write64 at 0x20`。
- 在 `src/arm64_session.rs` 按 guest 侧 24 字节 alternate-layout 实现 `basic_string::__initEPKcm`、`C1ERKS5_`、`D1Ev` 的通用 HLE（短串内联、长串独立 guest heap buffer、深拷贝、24 字节析构范围）；并补齐 #313 字符串键 map 比较实际调用的 `_memcmp` 无符号字节比较。无包名/Bundle ID 特判，未写 guest 字段之外的数据，未调用游戏内部方法。
- 新增 `tests/arm64_cpp_string_app/`（iOS ARM64 SDK、`-nostdlib++`）验证短/长/堆字符串、拷贝独立所有权、修改源 buffer 不影响副本、带 `0xA5` guard 的相邻析构安全与 `memcmp` 顺序；`arm64_cpp_basic_string_abi_matches_guest_layout` 通过。
- Terraria 复测确认 #313 进入并返回 `x0=0`，旧故障消失；#314–#317 通过，随后停在 #318（RVA `0x325d20`，`__GLOBAL__sub_I_XrneGlobal.cpp`）的 `___cxa_guard_acquire`（未实现返回 0 被当作已初始化，`BumblelionLogger::GetInstance()` 返回零初始化静态存储，随后 `read64 at 0x40`）。PlayFabParty 仍未完成加载；UnityFramework 未进入初始化；`NSBundle -load` 返回 NO，未进入 `runUIApplicationMainWithArgc:argv:`，窗口仍为 480×352 黑窗。
- 回归：`cargo test --lib` 415 passed / 0 failed / 20 ignored；自制 C++ ABI 测试通过；Tiny.framework 重复加载/坏包测试通过；最小 ARM64 App 启动＋一次触摸通过；Fieldrunners ARM64 四个严格测试按名逐个通过（冷启动选图、地图可见、落塔与第一波、同格拒绝）；同包默认 ARMv7 Fieldrunners 与 ARMv6 HoldEm 真实窗口通过；rustfmt 检查通过。最终构建 SHA-256 `4fb16f62f19f481a863c69ad1db4940b6750684a378f9c7b8a00c7f7ad1570a5`，证据归档在 `dev-docs/arm64-evidence/arm64-s20-*`，详见 `dev-docs/arm64.md` §20。未提交、未推送。

### Terraria ARM64 PlayFabParty 第 318 初始化器：C++ guard HLE 与 UnityFramework #37（FR-ARM64-013，2026-12-16）

- 固定 Terraria 4.4.14（build 101081）纯 ARM64 包、deep-off、隔离存档。上一轮 PlayFabParty #318（RVA `0x325d20`，`BumblelionLogger::GetInstance`）因 `___cxa_guard_acquire` 未实现（未知 SVC 返回 0 被当成已初始化）在零初始化静态存储上触发 `read64 at 0x40`。
- 在 `src/arm64_session.rs` 实现通用 C++ 局部静态 guard HLE，仅操作 guest guard byte 0：`___cxa_guard_acquire`（`0x01` 已初始化返回 0；`0x02` 正在初始化返回明确错误；否则置 `0x02` 返回 1）、`___cxa_guard_release`（清 `0x02` 置 `0x01` 返回 0）、`___cxa_guard_abort`（清 `0x02` 返回 0），并注册到已知 ARM64 HLE 符号。无包名/Bundle ID 特判，未跳过初始化器、未伪造返回值或预写 guest 对象。新增 `POMEHLE_ARM64_CPP_TRACE=1` 可选 trace（默认关闭）。
- 新增 `tests/arm64_cpp_guard_app/`（真实 iOS ARM64 SDK、`-nostdlib++`）测试编译器生成的函数局部 static、acquire/abort 重试、release 后重复 acquire 返回 0、独立 guard、相邻 `0xA5` canary 不被破坏；`arm64_cpp_guard_acquire_release_abort_match_guest_abi` 通过（1 passed）。最终二进制 SHA-256 `3b233c758599680e9d4ba2cd918a7935a2bda2091ccaa149a3c72c96593966dd`。
- Terraria 复测：PlayFabParty（base/slide `0x203000000`，`bound=2779 direct=43 unresolved=538`，`objc_classes=1`）321 个 module initializer 全部返回；#318 acquire `state 0x00→0x02 returned_x0=0x1`、release `0x02→0x01 returned_x0=0x0`、leave `returned_x0=0x0`，旧 `read64 at 0x40` 消失；`loaded framework ... module_initializers=321 principal="AudioFocusHandleObjC"@0x203668ce0`。
- 随后 UnityFramework 完成映射（`0x200000000`）与绑定（`classes=61 bound=2235 direct=734 unresolved=656 first_missing=Some("_NDR_record")`），initializer #1–#36 返回，#37（RVA `0x16c6f8`）失败：`_dispatch_semaphore_create` 与 `_abort` 未实现返回 0，走了失败路径并在 `0x8` 触发 `write32`（`Error(MemoryError)`）。`NSBundle -load` 返回 NO，`-principalClass` 为 `""@0x0`，**未进入 `runUIApplicationMainWithArgc:argv:` / Unity 启动**，实验窗口仍为 480×352 黑窗（`arm64-s21-terraria-window-black.png`）。下一阻塞：`_dispatch_semaphore_create/signal/wait` 与 `_abort` 的通用语义，本轮未修。
- 回归：`cargo test --lib` 416 passed / 0 failed / 20 ignored；自制 string ABI、guard ABI、Tiny.framework、最小 ARM64 App 触摸测试通过；Fieldrunners ARM64 四个严格测试按名逐个通过（87.25s / 180.00s / 459.91s / 544.19s）；同包默认 ARMv7 Fieldrunners 与 ARMv6 HoldEm 真实窗口及截图通过；rustfmt 检查通过。证据归档在 `dev-docs/arm64-evidence/arm64-s21-*`，详见 `dev-docs/arm64.md` §21。未提交、未推送。

### GC-01 · 2026-12-16 · P2G 外接手柄 · 部分验证，实体回归待测

[分组实测日志](controller-gc01.log) 中的 PASS 只代表相应检查。没有实体手柄，未评定游戏兼容性等级。CodeBuddy GC-01 只读排查后，Lead 复核 Android 输入、SDL、NSNotificationCenter、GCController 和版本选择路径，未找到按应用身份限制原生手柄输入的条件。

- 华为 SUP_AL90a 已解压的原包 1.00.02 只有 ARMv7。另一个包 1.00.10（build 1.00.09）含 ARMv7 和 ARM64。两者完整可执行文件 SHA-256 不同，ARMv7 的 hxGamepadManager 方法地址也不同。两者均弱链接 GameController 类和连接、断开常量。两份 isOSVersionEnable 均比较 7.0。未验证翻译来源。
- 原版命中内置 7.0、网络和 GameKit 配置，改 ID 的包未命中该项。手机 PomeHLE_options.txt 未见对应游戏覆盖。测试版不允许 run-as，未核实私有偏好和游戏内选项。没有复制用户存档。所有桌面对照都在独立新沙盒执行，启动阶段均未找到 terms.dat。原版、仅改身份的临时对照、实际变体统一使用空默认配置、空用户配置和显式 runtime_os 7.0。未改动用户的 Info.plist、版本选择规则或偏好。
- stock / identity 使用同一原版二进制，临时副本只替换标识字段。variant 使用手机上的不同程序。固定同一 macOS 宿主、同一构建、SDL 虚拟手柄、ARMv7。三者均请求原生手柄并枚举到设备，未观察到读取 profile 或完成输入回调。不能从该启动阶段推断菜单或任务内行为。较早的长序列有窗口失焦，已保留错误行，另行串行复查。未复现改 ID 导致的发现差异。未用包名或触屏坐标兜底。
- 已证实的独立缺陷是旧构建会在 iOS 6.1 暴露 GCController，在 7.0 提供 8.0 才有的按压变化回调，且单纯观察连接通知就会关闭触控映射。现在用已解析系统版本控制类、弱引用通知常量、dlopen 及选择器。数据来源与 UIDevice 一致，不直接读取构建 SDK。查询有效 profile 才切到原生输入，最后一台断开后恢复映射。扩展 profile 检查 SDL 双摇杆及双扳机轴绑定，标准 profile 不暴露额外控件。未新增游戏配置。

| runtime_os | 自制 ARMv7 App 实测 | 依据 |
| --- | --- | --- |
| 6.1 | 旧版错误暴露类，新版动态查找和类消息均不可用 | GameController 自 iOS 7 引入 |
| 7.0 | 两个 ID 的同一程序哈希均通过。连接通知、枚举、按下与松开、轴及 profile 回调、断开和重连正常，未暴露 pressedChangedHandler | GCController.h、GCControllerButtonInput.h |
| 8.0 | 上述事件通过，另确认按压变化回调 | [Apple pressedChangedHandler](https://developer.apple.com/documentation/gamecontroller/gccontrollerbuttoninput/pressedchangedhandler) |

复测命令为 `python3 dev-scripts/controller-smoke-test.py --native-fixture --fixture-os 7.0 --delay 0`，可切换 6.1 / 8.0，或加 `--fixture-id net.example.pad-demo`。P2G 观测使用 `--app <解压目录> --isolated-options --delay 6 --timeout 39 --expect 'App enumerated a connected GameController' -- --system-version=7.0`。短对照将输入间隔改为 160 ms。运行时保持窗口在前台。Rust 单元 417 通过、20 忽略、0 失败，含映射解析、焦点、拖动、坐标和触发器回归。未实际触摸手机或验证已有映射在游戏内的手感。

待测时使用同一华为、同一构建、同一实体手柄，确认两包均走 ARMv7 和相同的 runtime_os。对照游戏内手柄选项和机型设置，依次记录 Android 输入源、SDL 设备、App 枚举、profile 查询、轮询或回调、菜单确认与返回、进任务移动和攻击、断开重连后按键松开及触屏。若前两层相同而 profile 读取不同，优先追踪游戏进入控制器模式的条件。不要迁移或覆盖存档。

自动选择补测（auto）中，实际变体由现有解析器依据 DTPlatformVersion 选出 8.4（系统资料表回退到 8.1），游戏也枚举到控制器。手柄层只读取已解析的 8.4。此项不能证明游戏内响应，也未验证 64 位 guest。Android 独立测试包 `test-builds/PomeHLE-GC01.apk` 已离线构建、签名验证通过，包内原生库与本次 Gradle 编译产物哈希一致。未覆盖安装到手机。

### 2026-12-16 Death Rally 4.0.2 车库 UI 缺失 / 卡住：原生 ES 1.1 MSAA 解析泄露 GL_INVALID_ENUM（DR-GL-001）

- 现象（华为 SUP_AL90a，hyperhlesync）：暂停菜单点 QUIT RACE 后进入车库主菜单，只剩顶部 FULL GAME/OPTIONS/SOCIAL 与 3D 场景，底部标签栏、左右进度/RANK 条缺失，触控无响应；macOS 同存档同操作 UI 完整。
- 根因：`src/gles/gles1_native.rs` 的 `ResolveMultisampleFramebufferAPPLE` 每帧模拟 blit 时用 `gles1_on_gl2::CAPABILITIES`（含 desktop-only 枚举）和 CLIP_PLANE1..5 做 `glIsEnabled/glDisable` 保存恢复；华为 Maleoon ES 1.1 驱动对 `GL_MULTISAMPLE`/`GL_SAMPLE_*`/`GL_STENCIL_TEST`/`GL_COLOR_LOGIC_OP` 及 `GL_CLIP_PLANE1..5`（该驱动仅接受 CLIP_PLANE0）返回带粘滞的 `GL_INVALID_ENUM`，被游戏自己的 `glGetError()` 看到后跳过部分车库 UI 资源。macOS GL2 后端无此错误；`--trace-gl-errors` 曾因每调用前清错误而掩盖该问题（所以当时在 trace 下 UI 正常出现），`--ignore-gl-errors` 可立即复现 UI 正常，确认根因。
- 修复：① 新增 ES 1.1 合法 capability 列表 `ES11_CAPABILITIES`，并在首次解析时用 `glIsEnabled`+`glGetError` 探测驱动实际接受的子集 `msaa_resolve_capabilities()`（跳过被驱动拒绝的枚举）；② `gles_guest.rs` 的 `glResolveMultisampleFramebufferAPPLE` 包在 `without_leaving_errors` 中，PomeHLE 自研模拟产生的 GL 错误不再泄露给 guest，guest 自身挂起错误原样保留；③ 单测 `msaa_resolve_capability_list_is_es11_valid_and_complete`。无游戏名/Bundle ID 特判。
- 验证：默认选项（无 trace/ignore）手机重跑：启动 PAUSED 菜单 → QUIT RACE → 车库主菜单完整（进度条/PLAYER/ROOKIE/底部四标签），点 GARAGE 进入改装界面正常；另一次继续比赛并跑完出现 REWARDS（3RD POS REWARD 等）和 HEALTH/SPEED/HANDLING/ARMOR 界面。`--trace-gl-errors` 重跑日志中 resolve 的 0x500 归零。`cargo test --lib` 427 passed / 0 failed / 20 ignored。APK SHA-256 `b5614dcb0b072166fa34ab808bf5eca34f536cccf8d36520a7bbdf610899004f`（hyperhlesync）。未提交、未推送。
- 片头：Death Rally 无预渲染视频文件（二进制无 MPMoviePlayer/AVPlayer），片头为引擎内 credits+漫画。空沙盒新存档在手机上完整播放：Cornfox & Bros PRESENTS → Remedy Entertainment PRESENTS → DEATH RALLY 标题 → 沙漠开场车队 → 漫画（FROM THE BURNING SHRIEKER…）；已有存档按游戏逻辑跳过片头，属正常。
- 备注：本轮测试中一次 QUIT RACE 被游戏视为完赛（3RD POS REWARD 1400、新纪录 0'56.99），游戏自动把成绩写入真机存档（39710→39722 字节，md5 3609ce02…）；原存档字节无备份无法逐字节还原。`PomeHLE_options.txt` 已恢复默认模板。

### WL-01 · 2026-12-16 · Warlords 2.11 冷启动长时间黑屏：iOS 风格 launch image 选择 + 空帧保持 + setHTTPBodyStream（真机已验证）

- 环境：华为 SUP-AL90a（Android 12 / SDK 31，arm64-v8a，Maleoon 920A），测试包 `org.pomehle.android.hyperhlesync`，默认选项（无游戏特判/包名判断）；游戏 Autumn Dynasty Warlords 2.11（`com.touchdimensions.CTW`，`CTW.app` 已解压，ARMv7，仅 ARMv7 切片），原包与原存档未改动。
- 现象：冷启动 `am start` 后约 8–11 秒纯黑屏才出现标题菜单（`/tmp/wl_splash_10.png`、`/tmp/wl_splash_15.png`）。黑屏期间实际已在运行：进程/SO 加载约 2.1s，984 个 C++ 静态初始化约 2.3–4.4s，进入 main 到首帧/标题约 3s。
- 根因与修改（共享代码，无游戏名/Bundle ID 特判）：
  1. `src/bundle.rs` 的 `launch_image_path()` 旧实现只认 `Default.png` / `UILaunchImageFile + .png` 等单一名字；Warlords 的 Info.plist 使用 `UILaunchImageFile=LaunchImage` 与 `UILaunchImages` 表，磁盘上实际是 `LaunchImage-700-568h@2x.png`（640×1136），因此完全未选中启动图。现改为 iOS 风格解析：按 `UILaunchImages` 的尺寸/方向筛选，回退 `Default-568h@2x`/`@2x` 等传统命名，并新增两个单元测试。
  2. `src/environment.rs` 原先在 `Window::new` 内、设备画像解析前加载启动图；现移到 `Window::new` 解析完 device family / screen size / scale / orientation 后调用 `launch_image_path(...)` 并以 `set_splash_image` 立即显示。
  3. `src/window.rs`：启动图上传前先设置 LINEAR 与 CLAMP_TO_EDGE（非 2 的幂尺寸在严格 ES 1.1 驱动上需要），窗口 Shown/Exposed/Resized/SizeChanged 等事件在 guest 尚未呈现真实内容前重绘启动图。
  4. 启动图出现后仍发现约 6.5–10.5s 又变黑：guest 创建 EAGL 上下文并开始 Ogre 初始化时先呈现若干全黑帧（日志中 5 次 `blank=true`），旧逻辑第一次 `swap_window` 就撤掉启动图。现在 `Window::swap_window()` 在启动图仍激活且尚未出现真实内容时，用 5×5 网格 `glReadPixels` 采样默认帧缓冲（80ms 节流；失败读取用哨兵值判定并按“有内容”回退；不调用 `glGetError` 以免吞掉 guest 的 GL 错误）：全黑帧不交换（继续显示启动图），首次非黑帧才切换并记录 `Guest presented its first non-blank frame; hiding launch image.`。
  5. 另修复：主菜单停留约 50s 后 Airship 网络请求触发未捕获选择器 `NSMutableURLRequest setHTTPBodyStream:`。在 `src/frameworks/foundation/ns_url_request.rs` 增加 `http_body_stream` 存储、`setHTTPBodyStream:`/`HTTPBodyStream` 访问器和 copy 时 retain。
- 实机结果（最终 APK）：冷启动采样 `/private/tmp/warlords-startup-fix/wl_final.txt`：约 2.8s 起窗口持续显示 Touch Dimensions 启动图（`wl_final_5.png`～`wl_final_14.png`，与 Android 启动窗口衔接），约 10.7s 直接切到标题菜单（`wl_final_15.png`），启动图与标题之间不再出现黑屏帧。主菜单停留 >70s 后截图 `wl_final_after50.png` 正常，无崩溃框/无 selector 错误日志，点击 New Game 进入 Select Scenario 界面（`wl_final_scenario.png`），交互正常。日志 `wl_filelog10.txt` 记录启动图路径 `.../CTW.app/LaunchImage-700-568h@2x.png`、`Showing launch image (640x1136)` 和首次非黑帧隐藏。
- 回归：同 APK 启动 Death Rally 4.0.2（`com.remedy.deathrally`）选择到其 `LaunchImage-700-568h@2x.png`，9s 内进入车库主菜单且 UI 正常（`dr9.png`），无 DR-GL-001 回归；`cargo test --lib` 429 passed / 0 failed / 20 ignored。`dev-scripts/format.sh --check` 除既有的未格式化 `src/font_policy.rs`（上一轮 MHP2G 宿主字体改动，未动）外无差异；本轮改动的 `bundle.rs`、`environment.rs`、`window.rs`、`ns_url_request.rs` 已格式化。
- 构建与限制：最终 hyperhlesync APK SHA-256 `86df87dc4b65adf02e964a12ee8037381d797f814aca2508fa3b0c00a08d74b1`，已安装到上述华为。未提交、未推送；未修改原 IPA 或真实存档。未重新跑完场景加载 30s 与整局战役（此前已验证可进入地图），本轮只验证冷启动到标题、菜单交互及 >70s 空闲稳定性。

### DR-02 · 2026-12-16 · Dead Rising Mobile 2.20.01 宿主纹理名映射 + 片头视频黑屏（真机已验证）

- 环境：华为 SUP-AL90a（Android 12 / SDK 31，arm64-v8a，Maleoon 920A），`org.pomehle.android.hyperhlesync`；Dead Rising Mobile 2.20.01（`jp.co.capcom.deadrisingus`，`deadrisingUS.app`，主程序 Mach-O arm_v6）。原包与真实存档未改动。
- 画面（DR-GL-001 关联）：Maleoon 原生 GLES1 驱动 `glGenTextures` 在 74 个纹理后返回高 ID（`0xFFFFFF03` 起），旧实现把宿主纹理名直接透传给 guest，游戏把纹理名当小正数/索引，认为大 UI 纹理不可用而退回白底四边形。修复：`src/frameworks/opengles/eagl.rs` 新增按 sharegroup 共享的 `TextureNameTable`（guest 名从 1 递增，0 恒 0，未知 host 名返回 0），`gles_guest.rs` 在 glGenTextures/glDeleteTextures/glBindTexture/glIsTexture/glGetIntegerv(TEXTURE_BINDING)/glFramebufferTexture*/glGetFramebufferAttachmentParameterivOES 做 guest↔host 映射；EAGL presenter 的固定 `0xFFFFFFxx` 纹理/FBO 改为懒分配。无游戏名/Bundle ID 特判；新增 3 个 `texture_name_table` 单测。
- 片头视频黑屏：`src/frameworks/media_player/movie_player.rs` 的 `start_playback()` 在 embedded 路径只读 `[player_view bounds]`。Dead Rising 把 `MPMoviePlayerController.view` 加进其 superview（320×480）但未给该 view 设 frame，`bounds` 为 0×0，导致 `scale=0`、`video_view` 帧为 0×0，视频解码正常（960×640 帧持续解码并 `setContents:`）却不可见；macOS 同样复现，属共享运行时缺陷。修复：当 embedded 播放视图 bounds 为空时依次回退 superview bounds → window bounds，并在得到非空尺寸时设置 `player_view` 的 frame（保留已有明确尺寸的嵌入播放器行为）。
- 验证：macOS 重建后片头视频正常显示（960×640 解码帧填充窗口，出现完整播放结束日志）；华为安装新 APK 后启动 Dead Rising 直接进入片头视频，连续截图 `/tmp/hu_v1.png`（直升机俯拍）、`/tmp/hu_v2.png`（角色特写）显示正常且帧在推进。APK SHA-256 前缀 `19065d1c5c1d2a0a`。临时诊断日志已移除；未提交、未推送。

### DR-03 · 2026-12-16 · Dead Rising Mobile 2.20.01 华为 Maleoon 原生 ES 1.1 3D 场景全黑：绘制前重发完整雾状态（真机已验证）

- 环境：华为 SUP-AL90a（Android 12 / SDK 31，arm64-v8a，Maleoon 920A，驱动 `OpenGL ES-CM 1.1 B280`），`org.pomehle.android.hyperhlesync`；Dead Rising Mobile 2.20.01（`jp.co.capcom.deadrisingus`，`deadrisingUS.app`，主程序 arm_v6）。默认选项，原包/真实存档未改动；macOS 与高通设备此前渲染正常。
- 现象：进入教程/游戏后 HUD 与 2D UI 正常，但 3D 商场场景与角色区域全黑。诊断实验（`--verbose-gles` 临时日志 + `diag_exp.txt` 开关）：所有 3D draw 均 `GL_FOG` 开启，`glGetIntegerv(GL_FOG_MODE)` 为 `0x2601`（GL_LINEAR）、density=1、start=3400、end=3600、fog color=黑；`nofog`、`whitefog`、`linfog`（draw 前重发 `glFogx(FOG_MODE, GL_LINEAR)` + `glFogf` density/start/end）、`fogd0` 均可让 3D 场景正常/变白，`notex`/`culloff`/`depthoff` 无效。guest 调用顺序（`[FOGSET]`，证据 `arm64-evidence/dead-rising-fog-fogset.log`）：`Fogf(FOG_MODE, 9729.0)`、start 4000、end 5000、density 0、Fogfv 颜色，随后再次 `Fogf(FOG_MODE, 9729.0)`、start 3400、end 3600、density 1.0、Fogfv 黑色。即 guest 状态与查询一致，但 Maleoon 原生 ES 1.1 固定管线实际渲染所用的雾状态未随设置生效。
- 失败尝试（保留以避免重试）：① 仅在 `Fogf(FOG_MODE)` 处额外调用 `Fogx(FOG_MODE, mode)`（setter-time）仍全黑；② 仅在 `DrawArrays`/`DrawElements` 前重发 `Fogx(FOG_MODE)` 仍全黑（日志确认执行）；③ 每 draw 前重发 mode+density+start+end 四个参数后 3D 正常。
- 修复（通用运行时，无游戏名/Bundle ID 特判）：`src/gles/gles1_native.rs` 新增 `reassert_fog_state()`，在 `DrawArrays`/`DrawElements` 开头若 `GL_FOG` 开启则查询当前 mode/density/start/end（mode 非法则跳过以免产生新 GL 错误），并依次 `Fogx(FOG_MODE)`、`Fogf(FOG_DENSITY/FOG_START/FOG_END)` 重发；首次触发打印一行日志。另在 `GLES1Native::Fogf` 对合法 `FOG_MODE` 额外转发 `Fogx` 并加单测 `fogf_fog_mode_is_normalized_only_for_known_modes`（单测覆盖 LINEAR/EXP/EXP2、非 mode 参数及非法/NaN）。
- 真机验证（最终 APK）：冷启动 Game Center OK → 标题 → NEW GAME → FRANK → 片头视频 → 便签×2 → 教程首屏：3D 商场/玻璃门/角色/僵尸全部正常（`dev-docs/arm64-evidence/dead-rising-fog-fixed-tutorial.png`）；点击屏幕进入 gameplay 后角色、尸群、攻击按钮、场景正常（`dead-rising-fog-fixed-gameplay.png`）；日志含 `re-asserting fog state (mode=0x2601 density=1 start=3400 end=3600)`（`dead-rising-fog-fixed-log.txt`），0 panic。修复前同场景黑屏对照 `dead-rising-fog-before-tutorial-black.png`。
- 测试与构建：`cargo test --lib` 432 passed / 0 failed / 20 ignored；本轮修改的 `gles1_native.rs`、`gles_guest.rs`、`eagl.rs` 通过 `rustfmt --check`（全仓 `cargo fmt --check` 仍仅剩既有的 `src/font_policy.rs` 未格式化，未改动）。最终 hyperhlesync APK SHA-256 `9d596b378d29643717de5be17df781ef598f7252fa1b354483f39d126b25d10f`，已 `adb install -r` 到上述华为。手机 `PomeHLE_options.txt` 为原始模板、无诊断开关，`diag_exp.txt` 不存在；临时诊断代码已全部移除。未提交、未推送。
- 未测/限制：未在高通 Android 设备重新回归最终 APK（该路径同样会执行额外雾状态重发；macOS 走 `gles1_on_gl2` 不受 `gles1_native.rs` 影响）；未拆分四个重发参数中哪几个为最小必要集；每 draw 在雾开启时增加 5 次状态查询 + 4 次 setter，性能影响未量化（Dead Rising 教程/gameplay 画面与交互正常）。

### GCARD-01 · 2026-12-17 · MHP2G 公会卡片第 4 页「随从猫的记录」

- 用户报告来自 PomeHLE v1.4.0，日版 1.00.02，ARMv7。附件第 159 行报 src/font.rs:190:50，单个 u16 经 char::from_u32 转换后 unwrap。只有 UTF-16 代理单元能在此返回 None，日志无法区分完整代理对与残缺输入，也没有指出具体姓名或字段。4e7d50ee 仍有相同代码。
- GCARD-02 只读交叉审查确认 CoreText、CGFont 及 CTLine 的不同路径。Lead 改为按 Unicode 标量查主字体和回退字体。依照 Apple SDK CTFont.h，合法代理对在原缓冲区占 [glyph, 0]，占位零不判缺字。残缺单元返回缺字，行布局使用替换字符。行计数、测宽和绘制一致，字符串范围仍按 UTF-16 计。未添加游戏分支。
- 隔离复现旧转换在 0xD83D 上 panic。新映射函数穷举 1,112,064 个合法标量及 2,048 个孤立代理单元后跟 ASCII 的情况通过。cargo test --lib 共 437 通过、0 失败、20 忽略。新增三项回归涵盖代理对、残缺序列与真实字体缺字。rustfmt 和 git diff --check 通过。
- 尚无反馈者的同一存档。待在其角色下打开公会卡片第 4 页，切换随从猫与亲密度记录，翻到下一页再返回，确认没有退出、错位或后续文字丢失。

### FONT-TC01 · P2G 繁体版波凱農場对话色块

- 反馈图中「你、裡、場、下」等字下方出现同色实心块。华为系统字体样本未复现。用 NotoSansCJKtc-VF.otf 的 CFF2 字形复现相同现象。[字体绘制对照，上旧下新](font-tc01.png)
- FONT-TC02 独立审查确认 ttf-parser 0.15.2 可能未闭合末轮廓，导致后续扫描行填充异常。共享绘制层仅对 CFF2 补齐闭合，其他格式沿用 rusttype 原路径。未打包测试字体。
- 23 个字符 × 12 至 80 像素 × 字重 100、400、700、900 共 6348 次对照。底部超过五分之一连续整行覆盖率均大于 70% 的样本由 920 降至 0，无空白字形。cargo test --offline --lib 通过 438，失败 0，忽略 20。独立测试 APK v1.5.0 签名校验通过，arm64 库哈希与构建产物一致。
- 反馈手机实际字体未确认，待用同一设备和字体与农场随从猫对话、翻页，检查白字、橙字与红字。尚未真机验收。

### LIB01 · 荣耀 V20 安装游戏后启动器反复闪退（待原机复测）

- PCT-AL10，HarmonyOS 2.0.0。尚缺游戏名、安装包版本和 Android crash buffer。CodeBuddy LIB02 只读核查，安装成功后和冷启动都会 rescan。游戏进程文件日志不覆盖这段扫描。
- 确认新版读取本地化名称可能触发游戏渲染器加载并长驻系统字体。改为由 Android TextView 处理字体，保留语言顺序和游戏内字体检查。异常 CFBundleName 回退目录名，无效 CFBundleIdentifier 返回错误。加 PomeHLELauncher 日志。上述风险均未证实是用户的崩溃点。
- 439 项通过，20 忽略。LIB01 独立包签名与 arm64 库校验通过。华为 SUP-AL90a API 31 有 37 个 .app 目录，修改前后冷启动均成功，修改后界面树可见 32 个 ImageView，未核实逐项计数。未复现原始安装。Lint 未报 NewApi，第三方 SDL 有 47 项 MissingPermission、1 项 UnspecifiedRegisterReceiverFlag。
- 待反馈设备复现后查 adb logcat -b crash -d 和 PomeHLELauncher 日志。独立包不继承正式版游戏库，需用同一 IPA 复测安装和冷启动。不要清数据或卸载。

### TRI1 · 华为 SUP-AL90a 三款游戏复测

- 旧版本 13:47 两份崩溃日志和覆盖安装前的三个沙盒备份保留在本机临时目录 /private/tmp/pome-three-501/，不提交。独立测试包 TRI1 arm64 库 SHA256 4a88dbff9b1aa31133b2fdd36877a549dcbf10e270bb14fe7fa358b7f0168932 与构建产物相同。旧日志与复测使用相同自动系统版本。
- TRI-PVZ，植物大战僵尸 5027.0.0，iOS 6.0。输入名字时 NSString get_bytes_buffer_inner 遇到 0x9c000100。CodeBuddy 非交互写入失败，Lead 实现 UTF-32 标量编码、字节长度与四字节终止符。pv4.png/log 复测越过崩溃到冒险模式菜单，L3，关卡未验。
- TRI-WAR，Warship 2.1.27.2，iOS 11.1。独立审查确认 0xcdab4 调用 sections[0]，0x10b408 分组键为 nil。未分组查询保留单节，按查询结果提供 objects 和 numberOfObjects，未放宽 NSArray 边界。wa1.png/log 已进入地图，右侧白块。Core Data 持久化仍是桩，船只与战斗未验。
- TRI-NAV，工艺战舰 2.7.0，iOS 6.0。旧 bs270x.log 显示点击触发 presentModalViewController: 无实际呈现。独立核查导航栈已持有子视图，Lead 增加窗口呈现、关闭及生命周期通知。bs1.png 复测到菜单，等单人游戏点击。1.5.2 同 ID，反馈版本未明确。
- 440 项通过、20 忽略。全局 git diff --check 有此前 ns_sort_descriptor.rs:272 空白警告，本轮涉及文件通过。

### TRI5 · 工艺战舰 2.7.0 单人地图

- TRI2 用户已确认能进入。bs8.png 右方空白约 88/568；TRI3 临时视图追踪 tr2.log 观察到 568×320 横屏导航父视图、320×568 子页、480×320 背景和 1024 点设计宽度的按钮栏。切到「演练」时触点已命中不同 UIButton 和 UITableView，但该表没有 cell。未直接确认「建造军舰」是哪种控件。
- Lead 补上 UIView 的 NIB 弹性布局、交互禁用标志和导航内容尺寸，消除重复出现回调。TRI-TABLE 补表格点选委托，Lead 复核并增加 allowsSelection 检查。临时 NIBDBG/VIEWDBG/HITDBG 已移除。
- TRI4 发现重复 setAutoresizesSubviews:，未安装。TRI5 修正后 441 项通过、20 忽略。APK 签名与 arm64 库一致，华为安装成功，主菜单布局已随屏幕宽度伸展。待复测单人地图白条、船坞和建造入口。证据在 /private/tmp/pome-three-501/。

### CTW-ACH-01 · 2026-12-18 · Warlords 2.11 187 年 8 月成就归档崩溃：GKAchievement 实现 NSCoding（修复已装机；187-Aug 路径经同 ABI 客机复现验证，真机原档待复测）

- 现象与日志：用户提供 `/Users/wesley/Downloads/报错日志.txt`（303 行），尾部 panic：`src/objc/messages.rs:244` `Object 0x6b9e280 (class "GKAchievement", 0x364749c0) does not respond to selector "encodeWithCoder:"!`，PC=`0xf55c3c`（HLE `objc_msgSend` stub `0xf55c38+4`），LR=`0x996cd`。
- 静态定位（`/tmp/ctw_inspect/CTW.asm`，主程序 armv7）：`GCHelper -reportAchievement:percentComplete:`（`0x995cc`）创建 `GKAchievement`、设 `percentComplete`/`showsCompletionBanner`、加入 `achievementsToSave_`，随后在 `0x996c8`（LR `0x996cc`）发 `archiveRootObject:toFile:`（selref `0x11082d4`）归档到 `Documents/achievements.archive`；`NSKeyedArchiver` 对数组内每个 `GKAchievement` 发 `encodeWithCoder:`，HLE 的 `GKAchievement` 未实现该方法导致 panic。真实 iOS `GKAchievement` 遵循 NSCoding。
- 修复（`src/frameworks/game_kit/gk_achievement.rs`）：为 `GKAchievement` 增加 `encodeWithCoder:`（`encodeObject:forKey:"identifier"`、`encodeDouble:forKey:"percentComplete"`、`encodeBool:forKey:"showsCompletionBanner"`）和 `initWithCoder:`（对应 decode + `retain(identifier)`）；`conformsToProtocol:` 的 NSCoding 判定由既有逻辑自动转为 true。无游戏名/Bundle ID 特判，无 stub 跳过；日志用 `log_dbg!`。
- 同 ABI 客机测试（新增 `dev-scripts/gk-achievement-coding-test.py`，ARMv7 `--target=armv7-apple-ios5.0` + 现有 `macos-integration-tests.py` 桩与头文件）：构造 3 个 `GKAchievement`（`The_Eternal_Empire` 1.0/YES、`Fortune_and_Glory` 100.0/NO、`Unlocked` 37.5/YES）放入 `NSMutableArray`，`[NSKeyedArchiver archiveRootObject:toFile:]` 写入 `Documents/gk_achievement_coding_test.archive` → `unarchiveObjectWithFile:` 校验 identifier/percent/banner → 再 `archivedDataWithRootObject:` + `unarchiveObjectWithData:` 二次往返校验，缺失文件返回 nil。日志 `dev-docs/logs/warlords-achievement-coding/mac-gkaachievement-nscoding.log`：`PASS GKAchievement NSCoding round trip`，archive 513 字节。同一 App 推到华为 `PomeHLE_apps` 以 `--headless` 运行也生成 513 字节 archive 后正常 exit（测试后已从手机移除该 App 与沙盒）。
- 复现命令：`python3 dev-scripts/gk-achievement-coding-test.py`（需 Xcode iPhoneOS SDK 与 llvm@22 clang）；`PATH=.../rustup/bin:... CMAKE_POLICY_VERSION_MINIMUM=3.5 cargo build --release`；`cargo test --lib` → 451 passed / 0 failed / 20 ignored；`rustfmt --check src/frameworks/game_kit/gk_achievement.rs` 通过。
- 构建与真机：hyperhlesync APK（`android/app/build/outputs/apk/release/app-release.apk`，MD5 `92a82b710c1746a313b9bf918ab03caa`，SHA-256 `5cc5beb511acbf074800f7ba957d4cbd103a22b0aa2fb1195e0e19582eef5348`）`adb install -r` 到华为 SUP-AL90a（`192.168.1.38:5555`）。冷启动 CTW 2.11 到标题菜单正常（`dev-docs/logs/warlords-achievement-coding/phone-ctw-title-2026-12-18.jpg`），日志 0 panic（`phone-ctw-startup-2026-12-18.log`），真实存档 `saveslot1.sav` md5 `75853a3e74f63149db9b1930fcbeb2c3` 安装前后一致、未改动。
- 未闭环/限制：本地 macOS 用测试存档副本自动推进（`/tmp/cw_driver.py`）到 187-May 省份视图后未能继续推进到 187-Aug 触发点（未生成 `achievements.archive`，未直接看到游戏内 `encodeWithCoder:`），故 187-Aug 的具体触发源仍未被端到端复现；已用同一 ARMv7 ABI 的多对象 NSKeyedArchiver 路径直接覆盖该崩溃机制。待用户用新 APK 在 187-Aug 原档复测确认。未提交、未推送。

### HOLDME-01 · 2026-12-19 · 德州扑克 1.1（com.apple.Holdem，ARMv6）Game Music 只响一下 + 载入默认关闭

- 现象：设置中打开 Game Music 后 BGM 只响一下即停；用户机器载入游戏时 Game Music 显示 OFF。游戏用 `AudioPlayer` 通过 AudioQueue 播放 `MenuMusic.caf`/`GameMusic.caf`（CAF 内 AAC-LC，2ch 44100Hz，1024 frames/packet，Magic Cookie 27B）。
- 根因（`src/frameworks/audio_toolbox/audio_queue.rs`）：`is_decodable_queue_format` 已包含 `kAudioFormatMPEG4AAC`/`'aac '`/MP3，`AudioQueueStart→prime_audio_queue` 用该函数入队并解码最初两个缓冲；但 runloop 的 `handle_audio_queue` 开头用 `is_supported_audio_format`（仅未压缩 PCM）判断，AAC 格式直接提前返回，导致已播完的 OpenAL 缓冲永不回收、不调用 guest 的 buffer 回调、不续入队，只响初始两个缓冲后停止。修复：`handle_audio_queue` 两处门控（及 `AudioQueueNewOutput` 告警条件）改用 `is_decodable_queue_format`；新增单测 `compressed_queue_formats_are_decodable_but_not_raw_pcm`。无游戏名/Bundle ID 特判，未改写原包。
- 默认 OFF 来源：不是运行时默认值。Mac 空沙盒首次启动 Settings 四项默认 ON（`dev-docs/logs/holdem-bgm/mac-fresh-settings-on.jpg`）；把手机旧 `Documents/data`（111B，2026-12-16 17:07）放入沙盒后 Game Music 显示 OFF（`mac-old-savedata-settings-off.jpg`）；只保留 `Documents/data` 即可复现。说明旧测试残留的设置文件保存了 OFF。手机端已把 `$F/PomeHLE_sandbox/com.apple.Holdem/Documents/data` 备份到同级 `data.bak-20261219`（并拉回本地 `dev-docs/logs/holdem-bgm/phone-old-documents-data.bin`）后移走；`Documents/game` 未动（md5 `8b77f34ad53bac66db6ae7701b8dc7a2`）。
- 验证（macOS release，临时 `log_dbg` 针对 audio_queue 模块，验证后已还原 `src/log.rs`）：修复后主菜单/牌局 AAC 队列持续回收缓冲、回调 guest `GuestFunction(0x3af11)`、重新解码 `GameMusic.caf`（单次运行 94 次回收、0 解码失败，`mac-fixed-aac-queue.log`）。华为 SUP-AL90a 真机安装同代码带临时 log_dbg 的诊断 APK（MD5 `d714a5e3b04e6df20ad9ec070817f57e`）跑 HoldEm：日志持续出现 `Recyling buffer 0x3002da40... Calling callback GuestFunction(0x3af11)` → `New buffer enqueued` → `Decoding buffer`（`phone-aac-queue-diag.log`，37+ 次回收/39+ 次解码，跨 30s+ 采样持续增长，0 panic）。
- 最终干净构建：已还原 `ENABLED_MODULES=&[]` 后重编。`cargo test --lib` → 452 passed / 0 failed / 20 ignored；`rustfmt --edition 2021 --check src/frameworks/audio_toolbox/audio_queue.rs` 通过；macOS release 构建成功。hyperhlesync APK（`android/app/build/outputs/apk/release/app-release.apk`，MD5 `e04387dc7457d0b0a86587f8ce3dabfd`，SHA-256 `e0df3b9b1a5b3873b0df841c2bddb0f44d609131dbc34d878c8eb23f545bd30d`）`adb install -r` 到华为（`lastUpdateTime=2026-12-19 00:24:25`）。清掉旧 `Documents/data` 后冷启动 → 标题（`phone-final-title.jpg`）→ Settings：Overlays/Prompts/Vibrate/Game Music 均默认 ON（`phone-final-settings-default-on.jpg`）；`dumpsys media.audio_flinger` 显示该 uid 有 2 条 active track。手机最终 APK 无 debug 日志，BGM 连续出声的底层缓冲回收证据来自同代码诊断 APK 日志 + Mac 日志；最终听感待用户确认。
- 证据归档：`dev-docs/logs/holdem-bgm/`（mac-fixed-aac-queue.log、mac-old-savedata.log、mac-fresh-settings-on.jpg、mac-old-savedata-settings-off.jpg、phone-aac-queue-diag.log、phone-diag-settings.jpg、phone-final-title.jpg、phone-final-settings-default-on.jpg、phone-old-documents-data.bin）。未提交、未推送。

### KOF-GALLERY-CG · 2026-12-19 · 拳皇 KOF-i 2012（kofi_t2.app，ARMv7）画廊原画与结局 CG 崩溃

- 用户附件（`/Users/wesley/Downloads/Xcc/111.txt`）：进入画廊原画界面时，大量 `UILabel setAdjustsFontSizeToFitWidth` TODO 后，对 `UIScrollView` 调 `setShowsHorizontalScrollIndicator:false` / `setShowsVerticalScrollIndicator:false`，随即 panic `Object ... (class "UIScrollView") does not respond to selector "setMinimumZoomScale:"!`（R2=0x3f800000=1.0，LR=0x74055）。主程序 Thumb 反汇编确认 KOF 自定义 `ScrollView -setArrayIllustItem:`（0x73f89）在 0x7403c–0x74068 对新建 `UIScrollView` 依次调用 `setMinimumZoomScale:1.0`、`setMaximumZoomScale:2.0`。另一附件（`/Users/wesley/Downloads/Xcc/。。.txt`）：剧情结尾 `MPMoviePlayerController initWithContentURL: ... ed_japan.m4v` → `setScalingMode:1` / `setFullscreen:true` / `setControlStyle:0` → `play` 后随即 panic `does not respond to selector "currentPlaybackTime"!`（R0=0x3003a9e0，LR=0x9374b）；0x93728 是从全局对象表取 `MPMoviePlayerController` 后发 `currentPlaybackTime` 的 Thumb 封装函数。KOF 二进制还使用 `pause/play/playbackState/setInitialPlaybackTime:` 等选择器。
- 修复（无游戏名/Bundle ID 特判，未改原包）：`src/frameworks/uikit/ui_view/ui_scroll_view.rs` 为 `UIScrollView` 增加 `minimumZoomScale` / `setMinimumZoomScale:`、`maximumZoomScale` / `setMaximumZoomScale:`、`zoomScale` / `setZoomScale:` / `setZoomScale:animated:`（默认均 1.0；setter 拒绝非有限值；缩放值按 min/max clamp；对响应 `viewForZoomingInScrollView:` 的 delegate 返回 view 调 `setTransform:` 缩放矩阵，对响应 `scrollViewDidZoom:` 的 delegate 发回调）。`src/frameworks/media_player/movie_player.rs` 增加 `initial_playback_time` 存储及 `initialPlaybackTime` / `setInitialPlaybackTime:`，实现 `currentPlaybackTime`（无 playback 或 player 不匹配返回 0.0；rate==0 返回 elapsed；否则优先读 OpenAL `AL_SEC_OFFSET`，音频时钟不可用时回退墙钟 `elapsed + started.elapsed()*rate`），并保留一行一次性日志 `MPMoviePlayerController currentPlaybackTime queried`。
- 同 ABI 客体回归（临时脚本 `/tmp/kof_movie_scroll_test.py`，ARMv7 `--target=armv7-apple-ios5.0`，PomeHLE `--headless`）：`respondsToSelector:` 对全部新增选择器为 YES；`[movie currentPlaybackTime] == 0.0`、`setInitialPlaybackTime:12.5` / NAN 忽略；`UIScrollView` min=1/max=2 下 `setZoomScale:1.5→1.5`、`5.0→2.0`、`0.25→1.0`、`setZoomScale:1.25 animated:YES→1.25`、NAN 不变，带 `ZoomDelegate` 触发 `viewForZoomingInScrollView:` → `setTransform:` 与 `scrollViewDidZoom:` 无 panic；输出 `MOVIE SCROLL WRAPPER PASS`、`MPMoviePlayerController currentPlaybackTime queried`（`dev-docs/logs/kof-gallery-cg/mac-movie-scroll-wrapper.log`）。
- 华为真机（SUP-AL90a，`192.168.1.38:5555`）复测：hyperhlesync APK（`android/app/build/outputs/apk/release/app-release.apk`，MD5 `fc0506d6e84c39fad141788a1932b4d2`，SHA-256 `11ae0b619fe99d7034b64940068ddec0d580d78bd5b67604e96384bc1edb1c7a`）`adb install -r`。启动（开场片 `kofi2012_s.m4v`）→ 标题 → 主菜单 → GALLERY → ILLUSTRATION：显示 `RELEASED: 0%`，点锁定缩略图出现 `No Data`，日志 0 次 `does not respond to selector`（`phone-kof-illustration-list.png`、`phone-kof-illustration-locked-no-data.png`）；返回 GALLERY → MOVIE 列表，依次选中并播放 5 个已解锁影片 `kofi2012_s.m4v`、`kofi2012_l.m4v`、`ac_openings.m4v`、`PV_S.m4v`、`kof13_PS3XBOX.m4v`，画面均正常、无 panic（`phone-kof-movie-list.png`、`phone-kof-opening-movie-playing.png`、`phone-kof-gallery-movies-2026-12-19.log`）；这 5 条画廊播放路径均未调用 `currentPlaybackTime` 日志，故结尾 CG 的调用方仍以同 ABI 探针覆盖。手机真实存档曾在测试期间被游戏改写，已用测试前副本恢复：`savedata.dat` md5 `3db304f53d636c3eb8c8f1c88783b05a`、`csavadata.dat` md5 `fb7735740e056b33cb6a0bb72dd78cc1`。
- 测试与构建：`cargo test --lib` → 452 passed / 0 failed / 20 ignored；`rustfmt --edition 2021 --check src/frameworks/uikit/ui_view/ui_scroll_view.rs src/frameworks/media_player/movie_player.rs` 通过；macOS release 构建成功。
- 未测/限制：本机 Mac 与手机存档均为 `RELEASED: 0%`，无法进入已解锁原画的缩放查看器实测 `setArrayIllustItem:` 完整 UI 链路（仅覆盖选择器实现、clamp 与 delegate 回调）；未完成 KOF 剧情通关以在真机实际进入 `ed_japan.m4v` 的结尾 CG 路径（`currentPlaybackTime` 由同 ABI ARMv7 探针验证，画廊 5 个影片播放不影响该缺失选择器修复）。未提交、未推送。

### SILENTOPS-01 · 2026-12-21 · 寂静行动 Silent Ops 1.0.0（com.gameloft.ubq，ARMv7）v1.6.0 黑屏回归修复

- 包体与版本：`Silent_Ops_1.0.0_ios_3.1.3.ipa` 解压为 `Ubiquity.app`（`com.gameloft.ubq` 1.0.0，单切片 ARMv7，`UIRequiredDeviceCapabilities = [armv7, opengles-2]`，`MinimumOSVersion=3.1.3`，`DTPlatformVersion=4.3`，`DTSDKName=iphoneos4.3`）。默认自动选版本为 `Effective iOS version: 4.3 (profile 4.2.1)`，无手动版本覆盖、无游戏名/Bundle ID 特判。
- 根因（v1.4.0 → v1.6.0 回归）：v1.4.0 默认系统版本 `< 3.2`，游戏 `isOS32OrLater()`（`0x178914`）返回 `false`，`playMovie`（`0x17a7d0`）会显式调用 `[moviePlayer play]`。引入按 `DTPlatformVersion` 自动选版本后，该游戏以 iOS 4.3 运行，走 iOS 3.2+ 路径：创建 `MPMoviePlayerViewController` 子类并以 `initWithContentURL:LOGO.m4v` 初始化，直接把 `moviePlayer.view` 嵌入窗口而不调 `presentMoviePlayerViewControllerAnimated:`，且 `playMovie` 跳过显式 `[moviePlayer play]`，依赖真机 `MPMoviePlayerViewController` 的 `shouldAutoplay = YES` 自动起播行为。此前 `MPMoviePlayerViewController` 仅在被 `presentMoviePlayerViewControllerAnimated:` 时才自动播放，导致 `LOGO.m4v` 永不播放且不发 `MPMoviePlayerPlaybackDidFinishNotification`，画面卡死在黑屏。
- 修复（`src/frameworks/media_player/movie_player.rs`）：为 `MPMoviePlayerControllerHostObject` 增加 `has_started: bool` 状态（在 `-play` 与 `-stop` 置为 `true`）；在 `handle_players` 发出 `MPMoviePlayerLoadStateDidChangeNotification` 后，若播放器归属于 `MPMoviePlayerViewController`（`view_controller_players`）、尚未成为 `active_player` 且 `should_autoplay && !has_started`，则自动触发 `-[MPMoviePlayerController play]`。
- 验证：
  - 格式与单测：`rustfmt --edition 2021 --check src/frameworks/media_player/movie_player.rs` 通过；`cargo test --lib`（隔离 `CARGO_TARGET_DIR`）456 项通过（1 项失败来自并发会话未提交的 `objc64.rs` WIP，与本次改动无关）。
  - macOS 本地验证：修复后 `LOGO.m4v` 正常播完并释放，进入主菜单贴图加载（`interface.pvr`/`bg.pvr`/`splash.pvr`）并提交绘制，0 panic。
  - 华为 SUP-AL90a（`192.168.1.38:5555`，Maleoon 920A，Native GLES 2.0）真机验证：因主工作区含并发 ARM64 WIP 导致 Android 编译报错，采用 `HEAD` 干净临时 worktree 仅叠加 `movie_player.rs` 构建 `hyperhlesync` 测试 APK（72,251,961 B，`libPomeHLE.so` 三方 SHA-256 一致：`4065f85011ee5b67001d86d5ebe1135589a5f1cd03b62f92a8fc87538048f39b`）并安装；零版本覆盖启动 `Ubiquity.app`，`LOGO.m4v` 自动播放并正常结束，随后进入 `01_patriarch_in.m4v` 开场过场与着色器/贴图加载（`EAGLContext` 32–55 FPS，0 panic，截图确认画面清晰无黑屏）。
- 当前状态：真机 **L5**（2026-12-21 用户在华为 SUP-AL90a 实机确认主菜单、进入关卡、声音及存档均正常，待长期稳定性观察）。

### KOF-TOOLBAR-01 · 2026-12-21 · 拳皇 KOF-i 2012（kofi_t2.app，ARMv7）画廊原画界面缺少右上角返回键

- 现象与定位：用户反馈进入原画界面后无法返回，真机右上角有返回键。反汇编 `-[ScrollView setMenuBar]`（`0x75774`）确认游戏用 `Toolbar`（`UIToolbar` 子类，高度 32pt、`barStyle = 1`、`alpha = 0.6`）并调用 `setItems:` 传入 `[UIBarButtonSystemItemFlexibleSpace(5), UIBarButtonItem(title, style=1, target=self, action=@selector(back))]`。PomeHLE 原 `UIToolbar` 仅挂载带 `customView` 的按钮，未渲染标准文字/图标/系统项 `UIBarButtonItem` 且未做 `FlexibleSpace`/`FixedSpace` 横向排布，导致返回键既不可见也无法点击。
- 修复（通用共享 UIKit 实现，无包名特判）：
  - `src/frameworks/uikit/ui_bar_button_item.rs`：向工具栏暴露 `UIBarButtonItem` 的 `custom_view`/`title`/`image`/`target`/`action`/`style`/`system_item`/`width`/`enabled` 及常见系统项标题与常量。
  - `src/frameworks/uikit/ui_view/ui_toolbar.rs`：绘制工具栏背景色，为标准 `UIBarButtonItem` 创建 `UIButton` 并绑定 `TouchUpInside` 到 `target/action`，按 `FlexibleSpace`/`FixedSpace` 横向排布并在 `setFrame:`/`setBounds:`/`layoutSubviews` 中重排。
- 验证：
  - 同 ABI ARMv7 客机探针（`/tmp/kof_toolbar_test.py`）：`PASS toolbar back button probe`（480×32 工具栏中返回键排布在右上角 `x=400, y=3, w=72, h=26`，`hitTest` 命中、`sendAction` 触发 `back`、旋转缩放至 320pt 后自动重排）。
  - 华为 SUP-AL90a 装机验证：干净临时 worktree 构建 `hyperhlesync` APK（72,317,497 B，`libPomeHLE.so` 三方 SHA-256 一致：`b69d4d6e...`）并启动 `kofi_t2.app` 正常（0 panic）；未在真机原画解锁状态下实测完整 UI 交互，待用户复测确认。

### KOF-PEER-01 · 2026-12-21 · 通用局域网 GKSession / GKPeerPickerController 联机实现（含 KOF-i 2012 蓝牙联机入口）

- 现象与日志：用户提供的 3 份 KOF-i 2012 v1.6.0 报错日志均在同一处 panic：`Object ... (class "GKPeerPickerController") does not respond to selector "setDelegate:"!`（`LR=0x4d58b`）。第 3 份日志亦证实此前修复的结局动画 `ed_elisa.m4v` + `currentPlaybackTime` 已正常播完。反汇编 `0x4d120`、`0x4d210`、`0x4d586–0x4d5a8` 确认游戏走标准 Apple `GKPeerPickerController` → `peerPickerController:sessionForConnectionType:` → `GKSession`（`GKSessionModePeer`）→ `peerPickerController:didConnectPeer:toSession:` → `setDataReceiveHandler:withContext:` 流程。
- 修复与联机实现（`src/frameworks/game_kit/gk_session.rs`、`src/frameworks/game_kit.rs`，通用 GameKit 实现，无包名特判）：
  - 未开启「允许游戏联网」（`!network_access`）时不开任何 socket，`GKPeerPickerController show` 在下一 RunLoop 周期异步取消并回调 `peerPickerControllerDidCancel:`，避免崩溃或卡死。
  - 开启「允许游戏联网」（`network_access`）时，`GKPeerPickerController` 与 `GKSession` 接入 PomeHLE 现有 LAN 基础设施（`rooms::State` 自动发现/建房/防冲突 + `ifaddrs::real_ipv4_interfaces()` 定向子网广播 + `transport::Transport` TCP 可靠与 UDP 不可靠通道），按 `(bundle_id, session_id)` 派生 16 字节兼容标签隔离不同游戏，封装 `GKS1` 协议头完成 `displayName` 握手与原始 `NSData` 收发，补齐 `peerID`、`displayNameForPeer:`、`peersWithConnectionState:`、`sendData:toPeers:withDataMode:error:`、`sendDataToAllPeers:withDataMode:error:`、`disconnectFromAllPeers`、`setDataReceiveHandler:withContext:`（含早到包缓冲队列）及断开回调，并在 `game_kit::pump` 每帧驱动。
- 验证：
  - 离线模式同 ABI 探针（`/tmp/kof_peer_picker_test.py`）：`PASS GKPeerPickerController probe`（异步取消与提前 `dismiss` 竞态通过）。
  - 双进程端到端 LAN 联机探针（`/tmp/kof_lan_p2p_test.py`，两台独立 ARMv7 PomeHLE 进程）：`ALL TWO-INSTANCE LAN P2P TESTS PASSED!`（自动 UDP 发现建房/加入、`peerPickerController:didConnectPeer:toSession:`、双向 TCP 19B 可靠包 + UDP 11B 不可靠包逐字节收发 + `context` 校验 + 断开 `state=3` 通知均通过）。
  - 待双手机/同局域网在真实游戏（如 KOF-i 2012）中开启「允许游戏联网」实机联机验证。

### BS270-FIX-01 · 2026-12-21 · 工艺战舰 2.7.0（com.phyzios.Battleship，ARMv7）三类用户反馈崩溃修复 & 战舰打造架构核查

- 用户反馈日志归类（均来自 PomeHLE v1.6.0，Adreno 740）：
  1. `点设置报错.txt`：`Object ... (class "UISlider") does not respond to selector "setValue:"!`（同时加载了 `UISegmentedControl` / `UISegment`）。
  2. `关于模块列表的调度.txt` & `有关任务界面中天空盒以及可能的光影问题.txt`：`Object ... (class "_PomeHLE_NSMutableSet") does not respond to selector "objectsPassingTest:"!`（`LR=0x7dc3f`）。
  3. `有关模块调取.txt`：`Object ... (class "BSManagedShip") does not respond to selector "addUnitsObject:"!`（`LR=0x8bee9`）。
  4. `战舰打造无法打开.txt`：`com.jsbak.Warship 2.2.1.0`（`MinimumOSVersion=10.0`、`DTPlatformVersion=17.4`、声明 `arm64` 且无 32 位切片），当时的测试构建报错 `Executable is not for an ARM CPU!`；同批下载的 `Warship1（32）.ipa` 为 `com.space.Warship 2.1.27.2`（`armv7`、`MinimumOSVersion=6.1`、`DTPlatformVersion=11.1`），属于 32 位版本。
- 通用共享框架修复（无游戏名/Bundle ID 特判）：
  - `src/frameworks/foundation/ns_set.rs`：为 `NSSet` / `NSMutableSet` 实现 `objectsPassingTest:` 与 `objectsWithOptions:passingTest:`（调用 guest Block 谓词并支持 `*stop = YES` 提前终止）。
  - `src/frameworks/foundation/ns_persistent_store_coordinator.rs`：在 `install_entity_accessors` 中为 Core Data 一对多关系动态合成 `add<Key>Object:`、`remove<Key>Object:`、`add<Key>:`、`remove<Key>:`，同步维护 `NSMutableSet` 与反向关系 `update_inverse_link`；同时在 `context_fetch_objects` 模板过滤中支持空串 `""` 匹配 `nil` 以及 `NSNumber`/`NSString` 数值串比较（修复 `AllShips` 模板 `filters=[type="", foreign="0"]` 误把玩家已有战舰全部过滤掉导致 `Customization` 显示「拥有战舰 0 艘」的问题）。
  - `src/frameworks/uikit/ui_view/ui_control/ui_slider.rs`、`ui_segmented_control.rs`、`ui_control.rs`：实现 `UISlider`（NIB 解码 `UIMinValue`/`UIMaxValue`/`UIValue`/`UIContinuous`、`value`/`setValue:`/`setValue:animated:`/`minimumValue`/`maximumValue`/`continuous`/图片与 tint、滑轨与滑块绘制、拖动触发 `UIControlEventValueChanged`）及 `UISegmentedControl`（NIB 解码、分段增删、选中索引及点击触发 `UIControlEventValueChanged`）。
  - `src/frameworks/avfoundation/av_audio_player.rs`：修复 VBR 音频（如 48 kHz `.m4a` AAC）通过 `AVAudioPlayer` 播放时变快的根因——`_PomeHLE_AVAudioPlayerOutputBufferHelper` 此前给 `AudioFileReadPackets` 与 `AudioQueueEnqueueBuffer` 均传 `NULL`/0 分包描述，导致每个 0.5 秒缓冲区只解出第 1 包、丢弃其余 ~23 包；现对 `bytes_per_packet == 0 || frames_per_packet == 0` 的 VBR 流正确分配并传递 `AudioStreamPacketDescription` 数组。
  - `src/frameworks/foundation/ns_array.rs`：清理 `addObject:` 中遗留的调试 `eprintln!`（在 `object == nil` 时读取 `isa` 导致空页崩溃 `0x0`）并增加 `nil` 保护。
  - `src/frameworks/uikit/ui_view_controller.rs`、`ui_view_controller/ui_navigation_controller.rs`、`ui_navigation_bar.rs`：修复横屏模态 `UINavigationController`（如 `BSModalNavigationController` / `BSOptionViewController`）显示不全、无法点击与无法返回的根因：① `loadView` / `size_nib_view` 按当前 `statusBarOrientation` 调整横屏 frame，`presentModalViewController:animated:` 改为先交由 `UIWindow addSubview:` 完成旋转挂载，不再提前把横屏视图压成竖屏 `320×568`；② `UINavigationController` 真实挂载并排布 `UINavigationBar` 与子 VC 视图，补齐 `navigationBar`、`navigationController`、`parentViewController`、`popViewControllerAnimated:` 及子 VC 内部调用 `dismissModalViewControllerAnimated:` 沿 `navigationController` 向上关闭模态；③ `UINavigationBar` 将标准 `UIBarButtonItem` 渲染为可点击 `UIButton` 并绑定 `target`/`action`。
  - `src/frameworks/uikit/ui_view/ui_control/ui_button.rs`、`ui_control.rs`、`ui_segmented_control.rs`：修复 NIB 解码的 `UIButton` 与 `UISegmentedControl` 两个实机缺陷：① `UIButton::initWithCoder:` 补齐 `Highlighted`/`Disabled`/`Selected` 状态解码并在结尾调用 `layoutSubviews`（同时内部 `titleLabel`/`imageView`/`backgroundImageView` 设 `userInteractionEnabled = false`），修复 `BSPanelViewController+Tab.nib` 顶部 5 个标签按钮子视图停留在 `0×0` 不可见的问题；② `UISegment::initWithCoder:` 设为 `userInteractionEnabled = false` 且 `hidden = true`，防止 NIB 归档的 `UISegment` 子视图吞掉全部 `UISegmentedControl` 点击。
  - `src/frameworks/uikit/ui_image_picker_controller.rs`、`ui_view_controller.rs`：实现 `UIImagePickerController` 的 `delegate`/`sourceType`/`allowsEditing` 并在 `viewDidAppear:`（无系统相册后端时）自动回调 `imagePickerControllerDidCancel:` 并关闭模态（同时在 `presentModalViewController:animated:` 挂载后检查是否已自关闭），避免点击 `Ensign` → `Select` 后透明模态视图盖住全屏导致界面假死。
- 验证：同 ABI ARMv7 探针（`/tmp/battleship_fixes_test.py` → `PASS battleship fixes probe`；`/tmp/modal_settings_probe.py` → `MODAL_SETTINGS_PROBE_PASS`；`/tmp/dump_bs_nibs.py` 直接加载真实 `BSOptionViewController.nib` + `BSPanelViewController+Tab.nib` 验证全部 3 个 `UISegmentedControl`、2 个 `UISlider`、6 个顶部标签/关闭按钮均尺寸正确且 `hitTest:` 精确命中）；`rustfmt --edition 2021` 全部 12 个 Rust 文件通过；干净 worktree 构建 `hyperhlesync` 测试 APK（`libPomeHLE.so` 零未定义 PomeHLE 符号，三方 SHA-256 一致：`c16e06b57c4a423f40a39cbad66ac58ca9416d73fca6a651e636d34a46e26107`）并装机华为 `192.168.1.38:5555`（自测拉起启动器 PID `24079` 存活，0 异常）。2026-12-21 用户在华为 SUP-AL90a 真机确认全部通过：背景音乐语速正常、设置界面滑块/分段开关/顶部标签与关闭返回正常、`Ensign -> Select` 自动取消不卡死、战斗 `Quit` 正常退回、`Customization` 显示已有战舰、模块列表/建造添加模块及天气切换均正常。

### FR-ARM64-014 · 2026-12-21 · Terraria 4.4.14（纯 ARM64 Unity）Android 入口、可移植 Metal→GLES 与华为真机可玩验收

- 范围：Android 上 arm64-only 包走 `arm64_window::run`（`experimental_enabled()` 在 Android 恒真，`bundle_is_arm64_only` 门控），渲染走可移植 Metal→GLES 3.0 后端 `src/arm64_metal_gles.rs`；guest Documents 默认 `<user_data_base_path>/arm64_documents`。32 位 ARM 路径与默认开关不变。
- 性能：ARM64 堆分配器改 `PtrMap` + best-fit `BTreeSet` 并新增不零化分配路径（`_calloc` 保持零化）；`_strcmp`/`_strlen`/`_memcmp` 用 `Mem64::page_tail` 页内切片；调度循环按计数节流时钟查询并用 `OnceLock` 缓存环境变量。macOS 本地世界加载 5m31s→约 85s，in-game 34–36→约 55 fps。
- 华为 SUP-AL90a（Android 12，Maleoon 920A）实测 `PomeHLE_arm64fx_test6_Android_AArch64.apk`（75,594,313 B，SHA-256 `6b5750c5…574e72`，独立包名 `org.pomehle.android.arm64fx`）：冷启动约 48s 到标题；进入已有世界约 90s，约 25 fps，RSS 1.8→2.6 G；3:2 居中两侧黑边。验证左摇杆移动（相机/世界平移）、攻击史莱姆（`Slime: 16/24` 与伤害数字）、玩家死亡文本 `You were slain…` 与自动重生满血、写入 `Hero.plr`/`Hero.plr.bak`/`OldSaves/`、模拟器暂停菜单中文渲染与继续游戏、切后台后恢复。曾因 adb tar 解包目录属主为 shell(2000) 导致游戏写 `OldSaves/` 抛 `UnauthorizedAccessException` 黑屏，`chmod -R 777` 后消失（正常启动器场景无此问题）；另清除了 `._*` AppleDouble 乱码存档条目。
- 未验证：真机音频；另一品牌 Android 机；每帧 5 条 unrecognized selector 的桩化；正式包整合。证据：`dev-docs/arm64-evidence/arm64-s26-*`、`dev-docs/arm64.md` §26。未提交、未推送。
