# ARM64（AArch64）实验支持开发记录

状态：**第 1、2 层完成；第 3 层 ARM64 原型通过；Fieldrunners arm64 已在 macOS
宿主上跑到标题页/主菜单 UI，并产生真实像素**。AArch64 CPU、64 位地址空间、ARM64
Mach-O 装载、dyld 绑定、64 位 ObjC 运行时、HLE↔guest 调用桥、自建最小 iOS 11
ARM64 ObjC/UIKit App、EAGLContext/CAEAGLLayer、软件 GLES 光栅化层以及 Foundation
对象模型的第一批子集均已实现并有测试。Fieldrunners 现在能完成 `UIApplicationMain`
→ `NSMainNibFile`（`initWithCoder:` 解档）→ `AppController
applicationDidFinishLaunching:` → `EAGLView updateView` →
`UserInterface renderWithElapsedTime:`，EAGL 上下文成为 current、
`presentRenderbuffer:` 被调用 101 次，100 帧无 blocked，并输出 320×480 的标题页
帧（`/tmp/fr_frames/frame0.png`，仓库副本见 `dev-docs/arm64-evidence/`）。

这只证明 **标题页/主菜单 UI 已经真正绘制**；还没有验证触摸进入菜单或实际玩法，
也没有把游戏事件循环接到宿主 run loop。当前第一阻塞是 **真实帧循环与 UIKit 事件
注入**，其次是标题页背景层/纹理效果和剩余 Foundation/ABI 覆盖。窗口/触摸仍是宿主侧
模型，这不等于通用 iOS 11 兼容。

目标：以 iOS 11 为首个兼容目标，让 PomeHLE 能运行 ARM64 iOS 应用。实验功能默认关闭，
只有设置 `POMEHLE_ARM64_EXPERIMENTAL=1` 才允许 `Arm64Session::boot()/boot_app()` 进入；
现有 ARMv6/ARMv7 路径、32 位默认系统版本、配置与存档不受影响。禁止改游戏
`Info.plist`、按包名特判、改 `system_version` 冒充支持；不提交游戏文件，不自行推送发布。

## 1. 32 位基线（改动前）

```
cargo test --lib
# test result: ok. 362 passed; 0 failed; 1 ignored
```

## 2. 写死 32 位假设的清单

只列会直接影响 ARM64 的假设；“处理”列说明本轮是否已隔离。

| 位置 | 现有假设 | 影响 | 处理 |
| --- | --- | --- | --- |
| `src/mem.rs:26` | `pub type GuestUSize = u32` | 访客地址、长度、分配全部 32 位 | 新增独立 `src/mem64.rs`，未改 `Mem` |
| `src/mem.rs:38` | `type VAddr = GuestUSize` | 页表、区域、分配器按 32 位寻址 | 同上，arm64 不使用该类型 |
| `src/mem.rs:49` | `Ptr<T>(VAddr, PhantomData)` | 所有访客指针 32 位，含 `ConstPtr`/`MutPtr` | arm64 路径暂不暴露 `Ptr`，直接用 `u64` |
| `src/abi.rs:26` | `GuestFunction(ConstVoidPtr)`，PC 含 Thumb 位 | 函数指针 32 位且编码 Thumb 状态 | arm64 分支待做，不得复用 Thumb 位语义 |
| `src/cpu.rs` | `regs: [u32; 16]`、`cpsr`、`fpscr` | ARM32 寄存器组与状态字 | 新增 `src/cpu/arm64.rs`，独立 31×u64 + SP/PC/PSTATE |
| `src/mach_o.rs` | 只接受 `CPU_TYPE_ARM`，`is_64bit()` 直接报错 | 64 位 Mach-O 无法加载 | 新增按架构的 FAT 切片选择；装载器待做 |
| `src/dyld.rs` | 指针宽度、重定位、符号表按 32 位解析 | ARM64 绑定/重定位不可用 | 未开始 |
| `src/objc/objects.rs:50` | `pub type id = MutPtr<objc_object>` | ObjC 对象指针 32 位，`class_t` 布局 32 位 | 未开始 |
| `src/environment.rs:614` | 按 ARMv7 未滑动 Mach-O 处理镜像 | 镜像基址/入口假设 32 位 | 未开始 |

原则：**不全局把 `u32` 换成 `u64`**。位宽相关的东西各走各的类型，共享的框架行为
（文件系统、音频、GLES 等）保持原样。

## 3. 已实现

### 3.1 架构类型与切片分流（第 1 层）

- `src/arch.rs`：`GuestArch::{Arm32, Arm64}`，`pointer_bits()`、`macho_cputype()`。
- `src/mach_o.rs`：`select_fat_slice_for_arch(bytes, arch)`。
  - `Arm32` 分支就是原逻辑（armv7 > armv7s > armv7f > armv6 > all），所以现有游戏选择不变。
  - `Arm64` 分支只接受 `CPU_TYPE_ARM64` 且 64 位小端 thin Mach-O；`arm64e`（subtype 2）
    明确拒绝，因为 JIT 不支持 PAC 指令，宁可报“没有可用 ARM64 切片”也不在运行期崩。
  - `select_fat_slice()` 保留为 `Arm32` 包装，调用点无需改动。
  - `detect_thin_arch()` 按 magic 判断 `0xfeedface` / `0xfeedfacf`。
- 新增 4 个单测：双架构 FAT 下 32 位仍选 armv7、arm64 选 arm64；arm64e/位宽不符被拒；
  magic 检测；以及原有的 ARM32 排序/回退测试全部保留。

### 3.2 AArch64 CPU 后端（第 2 层 a）

- `src/cpu/dynarmic_wrapper/lib64.cpp`：dynarmic A64 JIT 封装。
  - 内存访问走 `A64Bus` 函数指针表，不依赖 32 位 `Mem`。
  - `svc` 停机并返回立即数，作为 HLE 调用入口（与 32 位 `svc` 机制对应）。
  - 未定义指令、断点、解释器回退、内存错误分别映射为不同状态码。
  - store-exclusive 用单线程比较写入实现，失败返回 false，不 abort。
- `src/cpu/dynarmic_wrapper/a64.rs`：Rust FFI 绑定（31 个通用寄存器、SP、PC、PSTATE、FPCR/FPSR）。
- `build.rs`：`DYNARMIC_FRONTENDS=A32;A64`，同时编译 `lib64.cpp`。
- `src/cpu/arm64.rs`：`Cpu64`，以及 Apple ARM64 ABI 的常量
  （x0–x7 参数、x0 返回值、x8 间接结果、x16/x17 过程内暂存、x29/x30 帧/链接、SP 16 字节对齐）。
  总线回调逐字节读写，未对齐访问和跨页访问按真实两次访问处理。

### 3.3 最小 ARM64 Mach-O 装载器

- `src/mach_o64.rs`：`load_arm64_image()`。
  - 从 FAT 中取 arm64 切片，校验 `LC_SEGMENT_64` 文件范围后再写内存。
  - 跳过 `__PAGEZERO`（否则会白白映射低 4 GiB），单段 vmsize 上限 512 MiB。
  - 段先整体零填充再写入文件内容，虚拟尾部保持为零。
  - 入口优先 `LC_MAIN`（按 `__TEXT` 的 fileoff 换算），回退 `LC_UNIXTHREAD` 的 PC。
  - 记录链接的 dylib 名称，供后续 dyld 层使用。
  - 入口必须落在某个段的 `[vmaddr, vmaddr+vmsize)` 内，而不是只看 4 KiB 页是否映射。

### 3.4 dyld 绑定与 HLE trampoline

- `src/dyld64.rs`：解释 `LC_DYLD_INFO_ONLY` 的 rebase / bind / lazy_bind 字节码。
  - 每个导入符号分配一个 8 字节 trampoline：`svc #index; ret`。stub 的
    `ldr x16; br x16` 会跳到 trampoline，`ret` 用调用者设置的 `x30` 返回，
    因此 HLE 调用对 guest 看起来就是普通函数调用。
  - 未实现的符号也会绑定并记录在 `unresolved` 里，让执行能继续到下一个阻塞点，
    而不是第一次缺符号就停住。
  - 支持 `DO_BIND_ULEB_TIMES_SKIPPING_ULEB`、`ADD_ADDR_*` 等压缩形式。
  - `ADD_ADDR_ULEB` 按**有符号 64 位**处理：ld64 会把负数位移写成
    0xffff_ffff_ffff_fce0 这类补码，按无符号解释会直接越界。
  - `LC_DYLD_CHAINED_FIXUPS` 明确报错，不静默跳过。
  - 一个 trampoline arena（0x5_0000_0000，64 KiB）保存 8192 个入口。

### 3.5 64 位访客地址空间（第 2 层 b 的基础）

- `src/mem64.rs`：稀疏页表（4 KiB 页），键是 `u64`；前 4 KiB 为 null guard；
  重叠映射、null guard 内映射显式报错；支持非页对齐段映射。
- 单测直接证明 `0x1_2345_6789` 这类地址读写不会落到低 32 位，且 `highest_mapped_address`
  保留高位。

## 4. 第 3 层：64 位 ObjC 运行时与最小 App

### 4.1 64 位 ObjC 运行时（`src/objc64.rs`）

独立的 64 位实现，不改 `src/objc/` 的 32 位 `id`/`Class`：

- `class_t`：`isa/superclass/cache/vtable/data` 五个 8 字节指针；`class_ro_t` 的
  `instanceSize`、`name`、`baseMethods` 按 64 位偏移读取。
- `method_list_t`：`entsize` 低 2 位是标志，实体大小必须是 24 字节
  （name/types/imp 各 8 字节）；不认识的布局直接报错，不猜测。
- `__objc_classlist` 解析：Fieldrunners arm64 解析到 545 个镜像类，加上 HLE 类与
  未知导入类 stub 后共 688 个；最小 App 为 2 个镜像类 + 36 个 HLE 类 = 38 个。
- 消息分发：`objc_object` 的 `isa` 必须是已知 class_t；沿 `superclass` 链查找，
  先查宿主 native 表，再查镜像 method list。找到 guest 方法时返回 `Dispatch64::Guest`
  和 `imp`，由调用方决定是否进入 guest；找到 native 方法时直接执行。
- 类引用符号：`_OBJC_CLASS_$_Foo` / `_OBJC_METACLASS_$_Foo` 由 dyld 直接写入真实
  class_t/metaclass 地址（`SymbolResolution::Address`），不再写 trampoline。
  这是 Fieldrunners 第一次 trace 中 `x0=0x5000003e0`（trampoline）与现在
  `x0=0x600000050`（真实类对象）的差别。Fieldrunners 6876 个绑定里有 4818 个是
  这种直接绑定。
- 装载顺序修正：先解析 `__objc_classlist` 建立类对象，再执行 dyld bind，最后
  `refresh_superclasses()` 从已绑定的 `class_t.superclass` 回填继承链。若先 bind，
  `_OBJC_CLASS_$_Foo` 只能解析成 stub，镜像里的 classref 和 superclass 都会指向错误对象。
- 常量字符串：`___CFConstantStringClassReference` 解析为 `__NSCFConstantString`，
  否则每个 CFString 的 `isa` 都会是 trampoline，消息分发会报 unknown isa。
- 未知导入类变成继承 `NSObject` 的 stub，仍能响应 `alloc/new/init/release`，
  其余消息返回 nil；不会因为一个缺失的 UIKit 类在启动阶段直接崩溃。
- 核心 native 类：`NSObject`（alloc/new/init/release/retain/autorelease/dealloc/self/class，
  含类方法 `+class`/`+self`）、
  `NSAutoreleasePool`（drain）、`UIResponder`、`UIView`（initWithFrame:/addSubview:）、
  `UIWindow`（makeKeyAndVisible）、`UIApplication`（sharedApplication）、
  `__NSCFConstantString`（作为常量 CFString 的 isa）。
  UIKit 的效果只记录为 `HostEffect::{WindowCreated, WindowBecameVisible, SubviewAdded,
  ApplicationCreated}`，没有绘制、没有事件队列。

`objc_msgSendSuper2` 已实现并验证：x0 指向 `{receiver, class_defining_method}`，
查找从 defining class 的 superclass 开始；最小 App 的 `TouchView -initWithFrame:`
里 `[super initWithFrame:]` 会留下 `_objc_msgSendSuper2` trace。

已知限制：ivar/property/protocol/category、tagged pointer、arm64e PAC、弱引用、
autorelease 池的真实生命周期、类方法 super 调用都未实现。

### 4.2 HLE↔guest 调用桥（`src/arm64_session.rs`）

`Arm64Session` 是原型的宿主：加载一个 ARM64 镜像、绑定、跑 `main`，并在
`objc_msgSend` 上双向桥接。

- guest→HLE：与 32 位一致，stub 跳到 `svc #index; ret` trampoline，宿主按
  `dyld.symbol_for_svc(index)` 分发；HLE 返回后只改 `x0`，其余参数寄存器保持原样。
- HLE→guest：`call_guest(pc, args)` 按 Apple ARM64 ABI 设置 x0–x7，`x30` 指向
  `0xdead_0000_0000` 的哨兵页；`ret` 落到哨兵页执行 `svc #0xfffe`，宿主据此
  结束本次 guest 调用。进入前保存/恢复 x0–x30、SP、PC、PSTATE、FPCR/FPSR。
- 已接的 HLE 函数：`_objc_msgSend`、`_objc_alloc`、`_objc_alloc_init`、
  `_objc_setProperty_nonatomic`、`_objc_autoreleasePoolPush/Pop`、`_UIApplicationMain`、
  C++ `__Znwm`/`__Znam`、C `_malloc`/`_free`/`__ZdlPv`。堆是 `0x8_0000_0000` 起的
  零填充 bump allocator，只分配不回收，足够原型启动使用。
- `objc_msgSend` 对 nil receiver 直接返回 0；否则 Flurry 的 C++ 析构函数会拿
  空 self 写 `+8`，在 null guard 上触发 MemoryError。
- `UIApplicationMain` 读取第 4 个参数（NSString 常量串，`cString` 在 +16 偏移），
  用 `+[UIApplication sharedApplication]` 建 app，`+alloc`/`-init` 建 delegate，
  再发 `application:didFinishLaunchingWithOptions:`；delegate 为空时读取
  `Info.plist` 的 `NSMainNibFile`，按 nib 连接实例化 delegate/window/glView 并调用
  旧式 `applicationDidFinishLaunching:`。真实 App 的 `UIApplicationMain` 不返回；
  原型在 HLE 返回后把 `app_running` 置位，`run_until_return` 直接结束本次调用，
  避免 `main` 落入静态析构函数。

嵌套 guest 调用现在会保存/恢复 x0–x30、SP、PC、PSTATE、FPCR/FPSR 以及
v0–v31（SIMD/FP 寄存器）。这是 Fieldrunners 的 `CGRect`/`CGFloat` 返回和
`EAGLView createFramebuffer` 浮点路径能继续跑的前提。ABI 仍未覆盖栈上传参、
结构体按值返回和变参 ABI 的完整规则。

### 4.3 自建最小 iOS 11 ARM64 App

源码在 `tests/arm64_app/`，`build.sh` 用 Xcode 27.2 的 iPhoneOS SDK、`-arch arm64`、
`-miphoneos-version-min=11.0`、`-fno-objc-arc` 构建，并加 `-Wl,-no_fixup_chains`
（dyld 层目前只认 `LC_DYLD_INFO_ONLY`，不认 `LC_DYLD_CHAINED_FIXUPS`）。

App 只做三件事：

1. `main` 里 `@autoreleasepool` + `UIApplicationMain(..., @"AppDelegate")`；
2. `AppDelegate` 在 `application:didFinishLaunchingWithOptions:` 里创建
   `UIWindow`、`TouchView`，`addSubview:`，`makeKeyAndVisible`；
3. `TouchView` 实现 `touchesBegan:withEvent:`，把 `touchCount` 加一。

运行结果（macOS 宿主机，单测 `arm64_session::tests::minimal_arm64_ios11_app_launches_and_handles_touch`）：

```
objc_classes: 9
main_result: 0
window_visible: true
subviews: 1
touch_count: 1
```

`trace` 里能看到 `_objc_autoreleasePoolPush`、`_UIApplicationMain`、`_objc_alloc`、
多次 `_objc_msgSend`、`_objc_setProperty_nonatomic`、`_objc_autoreleasePoolPop`，
最后 `main returned 0`；触摸通过 guest 的 `touchesBegan:withEvent:` 进入，
`touchCount` getter 返回 1。最小 App 的窗口仍只是宿主侧对象和标志位，没有窗口系统
像素输出；Fieldrunners 的标题页像素来自新增的软件 GLES 光栅化层。因此这里只能算
“ARM64 原型通过”，不是通用 iOS 11 兼容。

### 4.4 Fieldrunners arm64 的真实进度

用 `Arm64Session::boot_app()` 启动 Fieldrunners 1.8.180368 的 `.app` 包
（自动取 arm64 切片、读取 `Info.plist` 与 `MainWindow.nib`）：

```
objc classes: 688
bound: 6876
direct bindings: 4818
unresolved: 0

Main nib delegate=AppController window=Some(19) view=Some(24)
Nib object 21 = AppController at 0x600002ca0
Nib object 19 = UIWindow at 0x600002cd0
Nib object 24 = EAGLView at 0x600002ce0
delegate applicationDidFinishLaunching: returned
main returned 0

report: window_visible=true, subviews=4
```

即：Mach-O 装载 → 6876 个绑定（4818 个直接类引用）→ 688 个 ObjC 类 →
`_main` 的 `+[NSAutoreleasePool alloc]`/`-init`/`-release` →
`UIApplicationMain` → `NSMainNibFile` 对象图（AppController / UIWindow / EAGLView）→
旧式 `applicationDidFinishLaunching:` 跑完。宿主侧窗口可见，`UIWindow` 上有 4 个
子视图；`main returned 0` 是原型在 `UIApplicationMain` 处停止 guest 的结果，
不是真实 App 返回。

#### 4.4.1 这次真正补上的 EAGL/ObjC 环节

- `NSMainNibFile` 的对象现在按 UIKit 的真实路径走 `initWithCoder:`，而不是只发
  `init`。Fieldrunners 的 `EAGLView initWithCoder:` 在这里创建 `EAGLContext`、
  调 `createFramebuffer`；如果只发 `init`，这一步会被整段跳过，`_openGlContext`
  永远是 nil。
- 因此补了 `objc_msgSendSuper2`：`EAGLView` 的 `[super initWithCoder:]` 需要它。
  实现细节见 4.1。
- `EAGLContext` 的 `initWithAPI:`、`+setCurrentContext:`、`+currentContext`、
  `-renderbufferStorage:fromDrawable:`、`-presentRenderbuffer:` 由 `objc64` 承接；
  `CAEAGLLayer` 的 `setOpaque:`/`setDrawableProperties:`/`bounds`/`frame`/
  `contentScaleFactor` 等返回固定 320×480 的宿主模型。
- `UIView -layer` 按视图缓存并分配 `CAEAGLLayer`；`UIScreen +mainScreen`、
  `NSTimer +scheduledTimer...`、`NSThread +sleepForTimeInterval:` 也已有最小实现。
- `src/gles64.rs` 是录制型 GLES 1.1 层：分配/绑定 renderbuffer、framebuffer、
  texture、buffer 名字，记录 `glGetIntegerv`/`glGetString`/`glDrawArrays`/
  `glDrawElements`；它**不做光栅化**，也不产生像素。`first_draw` 只在看到
  `glDrawArrays` 或 `glDrawElements` 时设置。

#### 4.4.2 当前结果（第一帧）

同一 `boot_app` 测试再跑一帧（`render_one_frame()` 手动触发 `updateView`，
不是真实 `NSTimer` 帧循环）：

```
main returned 0
first_draw: Some("glDrawArrays(mode=0x5, first=0, count=4)")
report: SessionReport {
  entry_point: 0x1000070f8,
  segments: 3, sections: 34,
  bound: 6876, direct_bindings: 4818, unresolved: 0,
  objc_classes: 688,
  main_result: 0,
  window_visible: true, subviews: 4,
  gl_calls: 108, first_draw: Some(...), eagl_presents: 2,
  missing_selectors: []
}
```

`glDrawArrays(mode=0x5, first=0, count=4)` 是一个 4 顶点三角形扇（整屏 quad），
说明表单装载和 `UserInterface renderWithElapsedTime:` 已经能提交顶点；但
`src/gles64.rs` 不做光栅化，所以看不到像素。它可能是标题/载入画面的一部分，
目前不能据此宣称“已到菜单”或“已到玩法”。`missing_selectors` 为空表示当前调用链
遇到的 selector 都至少有一个宿主实现或 stub 承接；这不等于这些方法语义完整，很多
stub 仍返回 nil。

#### 4.4.3 Foundation 对象模型（本轮补上的部分）

64 位 ObjC 运行时不再把所有 Foundation 消息都丢给 stub。`src/objc64.rs`
新增了以下宿主类/方法（只覆盖真实调用链用到的子集）：

- `NSString` / `__NSCFConstantString`：`stringWithUTF8String:`、`stringWithFormat:`、
  `initWithFormat:`、`initWithBytes:length:encoding:`、`length`、`UTF8String`/
  `cString`/`cStringUsingEncoding:`、`isEqualToString:`、`hasPrefix:`/`hasSuffix:`、
  `componentsSeparatedByString:`、`compare:`/`compare:options:`、
  `stringByAppendingPathComponent:`、`stringByAppendingString:`、
  `stringByReplacingOccurrencesOfString:withString:`、`copy`/`mutableCopy`、
  `dataUsingEncoding:`、`hash`、`intValue`/`integerValue`/`longLongValue`/
  `unsignedIntValue`、`description`。
- `NSNumber`：`numberWithBool:`、`numberWithUnsignedLongLong:`、`numberWithInteger:`
  等构造，`boolValue`、`unsignedLongLongValue`、`intValue`/`integerValue`、
  `initWithBool:`、`description`。
- `NSDictionary` / `NSMutableDictionary`：`dictionaryWithObjectsAndKeys:`、
  `dictionary`、`dictionaryWithContentsOfFile:`、`dictionaryWithCapacity:`、
  `initWithCapacity:`、`initWithDictionary:`、`objectForKey:`/`valueForKey:`/
  `objectForKeyedSubscript:`、`setObject:forKey:`、`allKeys`、`count`、
  `removeAllObjects`、`mutableCopy`、`objectEnumerator`、`keyEnumerator`、
  `countByEnumeratingWithState:objects:count:`、`resourceId`。
- `NSArray` / `NSMutableArray`：`array`、`arrayWithObjects:`、`addObject:`、
  `objectAtIndex:`、`count`、`removeAllObjects`、`initWithCapacity:`、`mutableCopy`、
  `makeObjectsPerformSelector:`、`objectEnumerator`、`containsObject:`、
  `countByEnumeratingWithState:objects:count:`、`resourceId`。
- `NSEnumerator`：`nextObject`；枚举器保存对象数组和当前索引。
- `NSBundle`：`mainBundle`、`bundleWithPath:`、`bundlePath`、`resourcePath`、
  `pathForResource:ofType:` / `...inDirectory:`、`infoDictionary`、
  `loadNibNamed:owner:options:`（返回空数组，尚未真正装载第二个 nib）。
- `NSUserDefaults`：`standardUserDefaults`、`stringForKey:`、`objectForKey:`、
  `boolForKey:`/`integerForKey:`/`floatForKey:`、`setObject:forKey:`、
  `setInteger:forKey:`、`setBool:forKey:`、`registerDefaults:`、`synchronize`。
- `NSFileManager`：`defaultManager`、`fileExistsAtPath:`、`contentsAtPath:`、
  `createFileAtPath:contents:attributes:`。
- `NSURL`：`fileURLWithPath:`、`URLWithString:`、`path`、`absoluteString`、`host`。
- `NSDate` / `NSLocale` / `NSData` / `NSMutableData` / `NSNotificationCenter` /
  `UIDevice`：`date`/`timeIntervalSince1970`、`currentLocale`/`localeIdentifier`、
  `data`/`dataWithData:`/`dataWithContentsOfFile:`/`dataWithContentsOfURL:options:error:`/
  `initWithData:`/`length`/`bytes`/`getBytes:length:`/`writeToFile:atomically:`、
  `defaultCenter`/`addObserver:...`/`postNotificationName:object:userInfo:`、
  `currentDevice`/`systemVersion`/`model`/`systemName`。
- `NSKeyedArchiver` / `NSKeyedUnarchiver` / `NSNull`：空归档/空字典、单例。
- `NSError`：`errorWithDomain:code:userInfo:`、`domain`/`code`/`userInfo`（空实现）；
  `UIUserNotificationSettings`：`settingsForTypes:categories:`（空实现）。
- `UINavigationController`：`initWithRootViewController:`、
  `initWithNavigationBarClass:toolbarClass:`、`pushViewController:animated:`、
  `setNavigationBarHidden:animated:`、`navigationBar`（最小实现）。
- `UIViewController`：`view`/`setView:`、`initWithNibName:bundle:`；
  `UIApplication`：`delegate`、`keyWindow`、`windows`、状态栏相关 setter；
  `UIWindow`：`setRootViewController:`、`rootViewController`。

`performSelector:` 现在不是简单返回 nil：`src/arm64_session.rs` 会读取参数里的
SEL，按正常方法查找执行；目标是 guest 方法时通过 `call_guest` 进入 guest，目标
是 native 方法时直接调用。这修掉了 Fieldrunners 最后一个未识别 selector，但仍只是
单参数形式，`performSelector:withObject:`、延迟执行和 run loop 语义未实现。

这不是完整 Foundation：`NSString` 只实现了 `%@`/`%d`/`%s` 等少量格式；
`NSData` 现在保存真实字节并支持文件读取，但 `bytes` 返回的是缓存到 ObjC arena 的
副本；`NSDictionary`/`NSArray` 的 `removeObjectForKey:` 仍是写 0 的临时语义；
`NSURL` 的 host 解析只按 `scheme://host/path`；快速枚举只支持对象数组/键数组，
不处理并发修改和 `mutationsPtr` 的真实语义。这些都被记录为下一轮要补的语义，
而不是假装已经兼容。

#### 4.4.4 AudioToolbox 64 位 shim

Fieldrunners 的启动路径会打开音频并分配 `AudioQueueBuffer`。一开始所有
`_Audio*` HLE 都按“未知函数返回 0”处理，guest 把未初始化的 out-parameter 当成
成功，随后在 `ldr x6,[x8,#8]` 上读 `0x8`，`MemoryError`：

```
bus_read fault at 0x8
blocked: Guest -[initWithCoder:] ... -> Guest -[updateWithElapsedTime:] ...
```

修复分两步：

1. `_AudioQueueNewOutput` 在 x6 的 out 指针写入一个 guest 侧 dummy queue；
   `_AudioQueueAllocateBuffer` 在 x2 的 out 指针写入一个 0x40 字节的
   `AudioQueueBuffer`，含容量、`mAudioData` 指针和清零的 packet description 字段。
   这样 guest 至少拿到非空 buffer，不会在 `[x8+8]` 上解空指针。
2. `_AudioFileReadPackets` 和其余 `_Audio*` 返回失败（`u64::MAX`），让游戏走
   无音频/错误路径；不伪造音频数据。当前 ARM64 路径没有真实 AudioToolbox 后端，
   所以这是有意的“实验性无声”行为，音频不在本轮验收范围内。

修复后同一个测试完成 `AudioQueueAllocateBuffer` → 表单装载 →
`UserInterface renderWithElapsedTime:` → `first_draw=Some(...)`。这说明 shim 的作用
只是让不依赖音频的 UI 路径继续，并不代表音频已经可用。

### 4.5 启动链上实际踩到的失败与修复

按出现顺序记录，便于中断后继续：

| 失败日志 | 原因 | 修复 |
| --- | --- | --- |
| `Object at ... has unknown isa 0x500000538`（Flurry `setApiKey:` 内） | 常量 CFString 的 isa 是 `___CFConstantStringClassReference`，被绑定成 trampoline；镜像 classref 也在类解析前绑定 | 先解析 `__objc_classlist` 再 bind；`___CFConstantStringClassReference` 解析为 `__NSCFConstantString` |
| `unrecognized selector +new on ... (FlurryGlobalVariableStorage)` | `NSObject` 只有 `-init`，没有 `+new`；镜像类的 superclass 指针在 bind 前为 0 | 增加 `+new`；bind 后 `refresh_superclasses()` 回填继承链 |
| `unrecognized selector +class on ... (FlurrySession)` | `+class`/`+self` 只注册为实例方法 | `NSObject` 同时注册类方法 `+class`/`+self`；stub 类继承 `NSObject` |
| `A64 write64 fault at 0x0`，随后 `MemoryError` | C++ `__Znwm` 未实现，返回 0；Flurry 在空指针 `+8` 上 memset/写字段 | `__Znwm`/`__Znam`/`_malloc` 走 `0x8_0000_0000` 起的零填充 bump heap |
| `main` 返回后 `MemoryError`（静态析构拿到空 self） | 原型的 `UIApplicationMain` 直接返回，`main` 继续执行 C++ 全局析构 | `UIApplicationMain` 完成后置 `stop_after_ui_main`，只停止当前 guest 调用一次，不落析构 |
| GL 调用只有 47 个、`currentContext` 返回 0、没有 `presentRenderbuffer:` | Nib 对象只发 `init`，`EAGLView initWithCoder:` 从未执行，`_openGlContext` 为 nil | `instantiate_nib_object` 优先发 `initWithCoder:`；`NSObject` 提供 native `initWithCoder:` 兜底 |
| `EAGLView initWithCoder:` 里 `[super initWithCoder:]` 无法分发 | 64 位路径缺少 `objc_msgSendSuper2` | 实现 `objc_msgSendSuper2`；x0 解 `{receiver, defining_class}`，从 defining class 的 superclass 开始查找 |
| `bus_read fault at 0x8`，随后 `MemoryError` | 所有 `_Audio*` 按未知函数返回 0，`AudioQueueAllocateBuffer` 没写 out buffer；guest 读到空 packet description | `AudioQueueNewOutput`/`AudioQueueAllocateBuffer` 写 dummy 对象；`AudioFileReadPackets` 及其余音频函数返回失败 |
| Foundation selector 从 `+dictionaryWithObjectsAndKeys:` 变成 `-objectEnumerator` / `-countByEnumeratingWithState:...` | 第一批 Foundation 对象模型已生效，表单装载进入集合枚举/数据加载 | 增加 `NSEnumerator`、对象/键枚举、快速枚举；14/13 次缺失消失 |
| `-intValue`（28 次） | `NSString` 只有构造和比较，没有数字值解析 | 增加 `intValue`/`integerValue`/`longLongValue`/`unsignedIntValue` 的前缀整数解析 |
| `+errorWithDomain:code:userInfo:`、`+settingsForTypes:categories:`、`-resourceId`、`-initWithRootViewController:` | 只出现在 OpenFeint/通知/导航的次要路径 | 增加 `NSError`、`UIUserNotificationSettings`、`UINavigationController` 和字典 `resourceId` 的最小实现；缺失列表清空 |
| `-performSelector:`（1 次） | `NSObject` 没有实现，guest 传入的 SEL 未执行 | 在 `Arm64Session` 里解析 SEL 并按 native/guest 分流；单参数形式 |
| `+isSubclassOfClass:`（1 次） | `NativeMethod::IsSubclass` 已存在但未注册到 `NSObject` 类方法表 | 注册到 `NSObject`，Fieldrunners 不再报未识别 selector |

## 5. 测试与结果

| 命令 | 结果 |
| --- | --- |
| `cargo test --lib`（改动前基线） | 362 passed / 1 ignored |
| `cargo test --lib`（第 2 层完成时） | 380 passed / 3 ignored |
| `cargo test --lib`（本次最终） | **388 passed / 5 ignored** |
| 最小 App ignored 测试 | 通过：`objc_classes=38, main_result=0, window_visible=true, subviews=1, touch_count=1`；trace 含 `_objc_msgSendSuper2` |
| Fieldrunners `boot_app` ignored 测试 | 通过：688 类 / 6876 绑定 / 4818 直接 / 100 帧无 blocked / `gl_calls=10914` / `eagl_presents=101` / `first_draw=Some("glDrawArrays(mode=0x5, first=0, count=4)")` / `subviews=4` |
| `cargo test --lib objc64` | 5 passed（含新增 Foundation 字符串/字典测试） |
| `cargo test --lib mach_o::segment_tests` | 12 passed |
| `cargo test --lib cpu::arm64` | 4 passed |
| `cargo test --lib mem64` | 3 passed |
| `cargo test --lib mach_o64` | 3 passed + 1 ignored |
| `cargo test --lib dyld64` | 4 passed + 1 ignored |
| `cargo fmt --check` | 通过（只格式化了本轮新增/修改的 Rust 文件） |
| `./dev-scripts/lint.sh` | 仅剩 `src/audio.rs:716` 注释超长（用户既有未提交改动，非本轮引入） |
| `./dev-scripts/format.sh` | 本机没有 `clang-format`，C/C++ 部分未执行 |

需要环境变量的 ignored 测试：

```bash
POMEHLE_ARM64_EXPERIMENTAL=1   POMEHLE_ARM64_SAMPLE=/tmp/fr_arm64   cargo test --lib dyld64::tests::real_arm64_sample_binds_and_reports_first_calls -- --ignored --nocapture

POMEHLE_ARM64_EXPERIMENTAL=1   POMEHLE_ARM64_APP=tests/arm64_app/build/TestApp.app/TestApp   cargo test --lib arm64_session::tests::minimal_arm64_ios11_app_launches_and_handles_touch -- --ignored --nocapture

POMEHLE_ARM64_EXPERIMENTAL=1   POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app   cargo test --lib game_tests::real_arm64_game_reports_first_blocker -- --ignored --nocapture

# 也可以只给 thin 切片，但这样没有 Info.plist，只能测到 UIApplicationMain 入口
POMEHLE_ARM64_EXPERIMENTAL=1   POMEHLE_ARM64_GAME=/tmp/fr_arm64   cargo test --lib game_tests::real_arm64_game_reports_first_blocker -- --ignored --nocapture
```

### 5.1 32 位回归（本轮复测）

- 单元测试：388 passed / 5 ignored，32 位相关用例全部通过。
- macOS 本机（debug 构建，仓库根目录）运行 Fieldrunners 的 armv7 切片：
  8 秒后硬杀（`kill -9`，避免 SIGTERM 被 GUI 捕获后进程不退出），日志 298 行，
  出现 `First glDrawArrays`，没有 panic；只有既有 OpenFeint 空实现提示。
  最近的最终日志 `/tmp/fr32_arm64work.log`。
- 同一构建运行 ARMv6 样本 Texas Hold'em 1.1（`HoldEm.app`）：8 秒后硬杀，
  出现 `First glDrawArrays`，没有 panic。最近的最终日志 `/tmp/th32_arm64work.log`。
- 说明：如果在 Fieldrunners 32 位路径上持续跑数分钟，会命中既有的
  `src/frameworks/foundation/ns_scanner.rs:159` 的 `scanHexInt` 断言
  （`tmp` 以 `0x` 开头）；该文件本轮没有改动，属于长跑才暴露的既有问题，
  不影响上面的 8 秒启动/首绘回归。长跑日志 `/tmp/fr32_regress3.log`。

## 6. 未完成与下一阻塞

1. **真实帧循环与 UIKit 事件（当前第一阻塞）**：`render_one_frame()` 仍是手动钩子；
   `NSTimer` 只返回对象、不触发 `updateView`，没有 CADisplayLink/run loop；
   触摸只接到宿主侧 `HostEffect` 模型，没有 CALayer 命中测试，也没有把游戏触摸
   真正送进 `touchesBegan:withEvent:`。因此 Fieldrunners 只验证到标题页/主菜单 UI，
   还没有验证菜单切换或实际玩法。
2. **标题页背景层/纹理效果**：当前 `frame0.png` 能显示标题 Logo、UI 边框和 PLAY/
   RESUME/HELP/SCORES/MORE 按钮；中央背景是白色，尚未确认是游戏本来就用了额外的
   模糊/背景层，还是纹理混合/UV 仍不完整。`frame100.png` 变灰是游戏后续清屏/转场
   的结果，不能当作玩法画面证据。
3. **完整 ARM64 ABI**：已补浮点参数 v0–v7 转发、浮点/聚合返回值 v0–v3 保留、
   `floatValue`/`doubleValue` 返回，但变参 ABI、栈上传参、结构体按值返回、
   ivar/property、tagged pointer、arm64e PAC 仍未覆盖。
4. **dyld 覆盖**：`LC_DYLD_CHAINED_FIXUPS` 未支持；rebase 只在 slide=0 的真实样本
   上跑过，slide≠0 需要专门构造测试；arm64e 明确拒绝。
5. **接入启动流程**：`Arm64Session` 目前只在测试里使用，`environment`/bundle
   启动流程没有 ARM64 分支；实验功能有一个默认关闭的环境变量 gate
   （`POMEHLE_ARM64_EXPERIMENTAL=1`），但没有用户界面或 CLI 入口。
   接入时需要先确定“双架构包默认选 32 位”的记录方式。
6. **剩余 Foundation/UIKit selector**：Fieldrunners 报告仍有
   `-setDouble:forKey:`（4 次）、`+dateWithTimeIntervalSince1970:`（1 次）、
   `-doubleForKey:`（1 次）、`-timeIntervalSinceDate:`（1 次）；不影响当前标题页，
   但会影响存档/计时/部分 UI 路径。
7. **设备实测**：本轮所有 ARM64 结果都在 macOS 宿主机上；Android 真机未安装
   新的 ARM64 测试包（32 位回归也未上真机，只在本机冒烟）。

## 6.1 本轮新增的关键修复（2026-12-11）

- `src/gles64.rs`：接入 `glFrustumf`；矩阵乘法和顶点变换改为 **OpenGL 列主序**；
  软件光栅化真正写 framebuffer，并能导出 PNG。此前帧全透明/全白的直接原因有两个：
  `glFrustumf` 未实现导致投影是单位阵，以及矩阵按行主序解释导致平移/缩放错位。
- `src/arm64_session.rs`：
  - `objc_msgSend` 现在把 **v0–v7 浮点参数**转发给 guest 方法；`call_guest`
    在恢复寄存器后保留 **v0–v3 浮点/聚合返回值**。这修好了
    `-[EAGLView _screenDimensions]` 返回 CGSize 被丢掉、表单 scale 变成 0 的问题。
  - `_screenDimensions` 对 `EAGLView` 返回真实 drawable 尺寸。
  - `_CGContextDrawImage` 的 CGImage 参数从错误的 x2 改为 **x1**
    （CGRect 占 d0–d3，image 是下一个整型参数）。
- `src/objc64.rs`：`NSString`/`NSNumber` 增加 `floatValue`、`doubleValue`；
  `floatValue`/`doubleValue` 的返回值写入 v0，而不是只写 x0。

## 6.2 本轮验证命令与证据

```bash
export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
cd /Users/wesley/Documents/PomeHLE

cargo test --lib
cargo fmt --check

POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_APP=tests/arm64_app/build/TestApp.app/TestApp \
  cargo test --lib arm64_session::tests::minimal_arm64_ios11_app_launches_and_handles_touch -- --ignored --nocapture

POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app \
  cargo test --lib game_tests::real_arm64_game_reports_first_blocker -- --ignored --nocapture
```

关键输出：

```
minimal app: objc_classes=38 main_result=0 window_visible=true subviews=1 touch_count=1
Fieldrunners: bound=6876 direct_bindings=4818 unresolved=0 objc_classes=688
              window_visible=true subviews=4 eagl_presents=101
              gl_calls=10914 first_draw=Some("glDrawArrays(mode=0x5, first=0, count=4)")
              100 帧无 blocked
frame0.png: 320x480，31458 种颜色，标题 Logo/边框/按钮可见
frame100.png: 320x480，灰色清屏/转场帧
```

证据文件：

- `dev-docs/arm64-evidence/frame0-title.png` — Fieldrunners arm64 标题页帧。
- `dev-docs/arm64-evidence/frame100-gray.png` — 第 100 帧，说明后续转场。
- `dev-docs/arm64-evidence/test-summary.txt` — 本轮测试命令的关键输出摘录。
- `/tmp/arm64_min_app_clean.log`、`/tmp/arm64_game_clean.log` — 完整 ignored 测试日志。
- `/tmp/fr32_arm64work.log`、`/tmp/th32_arm64work.log` — 32 位回归日志。

## 7. 复现命令

```bash
export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
cd /Users/wesley/Documents/PomeHLE

# 最小 App：构建 + 端到端
tests/arm64_app/build.sh
POMEHLE_ARM64_EXPERIMENTAL=1   POMEHLE_ARM64_APP=tests/arm64_app/build/TestApp.app/TestApp   cargo test --lib arm64_session::tests::minimal_arm64_ios11_app_launches_and_handles_touch -- --ignored --nocapture

# 真实样本：完整 .app（Info.plist + MainWindow.nib + arm64 切片）
POMEHLE_ARM64_EXPERIMENTAL=1   POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app   cargo test --lib game_tests::real_arm64_game_reports_first_blocker -- --ignored --nocapture

# 只有 thin 切片时没有 Info.plist，只能测到 UIApplicationMain 入口
lipo -thin arm64 /tmp/fr_inspect/Payload/Fieldrunners.app/Fieldrunners -output /tmp/fr_arm64
POMEHLE_ARM64_EXPERIMENTAL=1   POMEHLE_ARM64_GAME=/tmp/fr_arm64   cargo test --lib game_tests::real_arm64_game_reports_first_blocker -- --ignored --nocapture

# 32 位回归（macOS，仓库根目录；8 秒后 kill -9，因为 GUI 会接住 SIGTERM）
cargo build
(./target/debug/PomeHLE /tmp/fr_inspect/Payload/Fieldrunners.app > /tmp/fr32.log 2>&1 & pid=$!; sleep 8; kill -9 $pid; wait $pid 2>/dev/null || true)
(./target/debug/PomeHLE /tmp/th_inspect/Payload/HoldEm.app > /tmp/th32.log 2>&1 & pid=$!; sleep 8; kill -9 $pid; wait $pid 2>/dev/null || true)
grep "First glDrawArrays" /tmp/fr32.log /tmp/th32.log
```
## 8. 2026-12-11 交互里程碑：真实窗口 PLAY → 地图选择

本轮只验收 **Fieldrunners 1.8.180368 arm64 冷启动 → 可交互标题页 → 真实窗口鼠标事件点 PLAY → 地图选择页**。
GameHUD 白屏和放塔不在本轮范围内；地图能选不等于可玩。

### 8.1 本轮代码

- `src/arm64_window.rs`：默认关闭的 macOS 实验窗口。只有
  `POMEHLE_ARM64_EXPERIMENTAL=1` 且 `POMEHLE_ARM64_WINDOW=1` 才进入；普通启动、
  双架构包的默认 ARMv7 选择完全不变。窗口每 16 ms 调 `session.tick()`，把
  SDL 的 down/move/up 转给 `Arm64Session::dispatch_touch`，再把软件 framebuffer
  上传到窗口。
- 新增 `last_good_frame: Option<Vec<u8>>`：当前 framebuffer 只有一种颜色时，
  复用上一张真正有像素的帧再呈现。**这是窗口从灰屏变成可交互标题页的关键改动**，
  不是测试 hook，不读写 guest 字段，也不强制切换表单。
- `src/arm64_session.rs`：新增严格回归
  `game_tests::arm64_fieldrunners_strict_cold_start_reaches_map_selection`，
  使用 `boot_app` + `run_main` + 正式 `tick`/`dispatch_touch`；隔离 docs 目录，
  启动失败、帧循环不前进、PLAY 后未进入下一状态都会失败。另保留旧的
  `arm64_fieldrunners_strict_interaction_reaches_game_hud` 作为历史诊断，
  其断言已过时，不作为本轮验收。
- `src/objc64.rs`：补了真实窗口链路实际缺的通用 HLE：
  `isKindOfClass:`、`stringByAppendingFormat:`、NSDate 的
  `dateWithTimeIntervalSinceNow:`/`dateWithTimeIntervalSince1970:` 和
  `timeIntervalSinceDate:`（当前返回近似值）。这些都不是 Fieldrunners 包名特判。

### 8.2 根因：此前的“active form 为空”是诊断读错

旧严格测试输出 `bg="" popup=""`，据此误判为 `UserInterface` 没有初始化。实际是
诊断函数把 NSString **对象地址**直接传给了 `read_cstr`。Objc64 的 NSString 布局是：

- `isa +0`
- C 字符串指针 `+16`
- 长度 `+24`

改用 `session.objc.read_string_object(&session.mem, pointer)` 后，冷启动真实状态是
`bg="title_screen" popup="fr2_upsell"`；点击 Cancel 后是
`bg="title_screen" popup=""`；点击 PLAY 后是
`bg="title_screen" popup="map_selection"`。`EAGLView._userInterface` 的偏移也从
错误的 `+40` 修正为 otool 证据支持的 `+24`。

窗口灰屏的第二个根因是**帧生命周期**：guest 在每次 `updateView` 开头清屏，只在
表单切换后的某一帧真正绘制；窗口按 60 fps 呈现时，绝大多数帧只是清屏后的单色
缓冲。严格测试的 `advance` 恰好采样到绘制帧，所以测试有颜色而窗口没有。
`last_good_frame` 解决的正是这个呈现差异。

保留帧策略的边界：guest 主动清屏时窗口会暂时保留上一张有效帧，可能掩盖真实的
转场/白屏。本轮只验收标题页和地图选择；GameHUD 白屏仍是实际阻塞，不能用该策略
当作已修复。

### 8.3 实际窗口验收结果

1. 冷启动约 90 秒后出现 `PomeHLE ARM64 (experimental)` 窗口；初始是 upsell 灰层，
   `forms=("title_screen","fr2_upsell","")`。
2. 宿主机鼠标事件（CGEvent 注入真实 SDL 窗口，非 guest 内部调用）点击 Cancel（guest 坐标约 `(94,432)`），窗口日志出现
   `onButtonReleaseCancel:withTouches:withEvent:`，`forms` 变为
   `("title_screen","","fr2_upsell")`，窗口显示完整标题页：
   FIELDUNNERS Logo、PLAY/RESUME/HELP/SCORES/MORE。
   截图：`dev-docs/arm64-evidence/arm64-window-title-2026-12-11.png`。
3. 宿主机鼠标事件点击 PLAY（guest 坐标约 `(37,432)`），日志出现
   `onButtonReleasePlay:withTouches:withEvent:`，加载
   `map_selection_wide.form`、`map_selection_dialog.jpg` 等资源；约 30 秒资源/
   表单初始化（窗口主循环短暂停顿，CPU 约 99%）后恢复，
   `colors=35614`、`forms=("title_screen","map_selection","")`，窗口显示
   Grasslands/Crossroads/Outlands/Crystal Caves 等地图页。
   截图：`dev-docs/arm64-evidence/arm64-window-map-selection-2026-12-11.png`。
4. 完整日志：`dev-docs/arm64-evidence/arm64-window-title-map-selection-2026-12-11.log`，
   含 `[sdl-mouse] down`、`onButtonRelease*`、`forms`、`timers` 与 framebuffer 颜色数。

标题页作为 background 保留、地图选择作为 popup 是游戏自身设计，不是状态没切换。

### 8.4 严格回归命令与结果

```bash
export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
export CMAKE_POLICY_VERSION_MINIMUM=3.5
cd /Users/wesley/Documents/PomeHLE

cargo test --lib
# 388 passed; 0 failed; 8 ignored

POMEHLE_ARM64_EXPERIMENTAL=1 \
POMEHLE_ARM64_APP=tests/arm64_app/build/TestApp.app/TestApp \
cargo test --lib arm64_session::tests::minimal_arm64_ios11_app_launches_and_handles_touch -- --ignored --nocapture
# 1 passed; touchCount after one touch: 1

POMEHLE_ARM64_EXPERIMENTAL=1 \
POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app \
cargo test --lib game_tests::arm64_fieldrunners_strict_cold_start_reaches_map_selection -- --ignored --nocapture
# 1 passed; 76.72s
# map-selection after PLAY: bg="title_screen" popup="map_selection" colors=35614
```

严格测试截图：`dev-docs/arm64-evidence/arm64-strict-map-selection-2026-12-11.png`；日志 `dev-docs/arm64-evidence/arm64-strict-map-selection-2026-12-11.log`。

实验窗口启动（宿主机鼠标事件驱动真实 SDL 窗口，不使用测试时钟或 `render_one_frame()`）：

```bash
POMEHLE_ARM64_EXPERIMENTAL=1 \
POMEHLE_ARM64_WINDOW=1 \
POMEHLE_ARM64_WINDOW_TRACE=1 \
POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app \
target/debug/PomeHLE /tmp/fr_inspect/Payload/Fieldrunners.app
```

### 8.5 32 位回归

同一 `target/debug/PomeHLE`，不设置任何 ARM64 gate：

```bash
cargo build --bin PomeHLE
(target/debug/PomeHLE /tmp/fr_inspect/Payload/Fieldrunners.app > /tmp/fr32_after_window.log 2>&1 & echo $! > /tmp/fr32.pid)
sleep 15; screencapture -x /tmp/fr32_after_window.png; kill -9 $(cat /tmp/fr32.pid)
(target/debug/PomeHLE /tmp/th_inspect/Payload/HoldEm.app > /tmp/th32_after_window.log 2>&1 & echo $! > /tmp/th32.pid)
sleep 12; screencapture -x /tmp/th32_after_window.png; kill -9 $(cat /tmp/th32.pid)
```

结果：

- Fieldrunners（双架构包）：日志明确 `Loading armv7 slice for "Fieldrunners"`，
  默认仍走 ARMv7，标题页 Logo 和 PLAY/RESUME/HELP/SCORES/MORE 可见，无 panic。
  截图：`dev-docs/arm64-evidence/fieldrunners-armv7-title-2026-12-11.png`。
- HoldEm：日志明确 `Loading armv6 slice for "HoldEm"`，Texas Hold'em 标题和
  Single Player/Multiplayer/Settings/Statistics/Help 菜单可见，无 panic。
  截图：`dev-docs/arm64-evidence/holdem-armv6-menu-2026-12-11.png`。

### 8.6 第一个剩余阻塞

本轮目标停在**地图选择页**，已经通过真实窗口鼠标事件验收。再往下（选 Grasslands → Start →
GameHUD → 放塔）仍有此前记录的阻塞：GameHUD 世界画面白屏，`Map` 的可建造网格
`isValidBuildLocation:` 对测试范围全部返回 false，塔无法真正放下。本轮按用户要求
不修 GameHUD/放塔，也不把“能选地图”写成“已可玩”。下一轮应从 GameHUD 世界渲染和
Map 地形/可建造网格初始化入手，而不是继续改标题页或表单状态。

### 8.7 证据文件

- `dev-docs/arm64-evidence/arm64-window-title-2026-12-11.png` — 真实窗口标题页。
- `dev-docs/arm64-evidence/arm64-window-map-selection-2026-12-11.png` — 真实窗口地图选择页。
- `dev-docs/arm64-evidence/arm64-window-title-map-selection-2026-12-11.log` — 真实窗口鼠标事件完整日志。
- `dev-docs/arm64-evidence/arm64-strict-map-selection-2026-12-11.png` — 严格回归的地图页 framebuffer。
- `dev-docs/arm64-evidence/fieldrunners-armv7-title-2026-12-11.png` — 同包 ARMv7 回归。
- `dev-docs/arm64-evidence/holdem-armv6-menu-2026-12-11.png` — ARMv6 HoldEm 回归。
- `dev-docs/arm64-evidence/fieldrunners-strict-blocker.log` — **旧误报日志**，其中
  `bg=""` 来自 NSString 读取错误，已由 8.2 和最新严格测试推翻，仅保留作排查记录。

## 9. 2026-12-11 横屏修正（Fieldrunners 实际为横屏 App）

### 9.1 根因

此前 ARM64 实验窗口一直按 `320x480` 竖屏布局，但 Fieldrunners 的
`Info.plist` 声明的是横屏（`UIInterfaceOrientationLandscapeRight`，同时支持左右横屏）。
被写死或误报的四处共同造成“竖屏适配”：

1. `Gles64` 初始 framebuffer 固定为 `320x480`，`EaglRenderbufferStorage` 又把
   drawable 重置为 `320x480`。
2. `UIApplication statusBarOrientation` 固定返回 `0`，不是合法的
   `UIInterfaceOrientation`；`UIViewController shouldAutorotateToInterfaceOrientation:`
   被误映射到返回 0 的日期方法，等于拒绝横屏。
3. `present_arm64_frame` 对已经是逻辑横屏的 guest framebuffer 又做了一次
   `rotation_matrix()`，画面被旋转 90°。
4. `Window` 的鼠标坐标仍按旧竖屏旋转映射，横屏下点 PLAY 会落到别的按钮。

### 9.2 修复

- `bundle_orientation()` 同时返回设备方向、逻辑尺寸和 iOS
  `UIInterfaceOrientation`（3=左横，4=右横），从 `Info.plist` 的
  `UIInterfaceOrientation` / `UISupportedInterfaceOrientations` 读取，不按包名特判。
- ARM64 session 在 `set_screen_size()` 中调用 `Gles64::resize()`，把 guest
  framebuffer、viewport 和 `EAGL` drawable 一起切到 `480x320`；`EaglRenderbufferStorage`
  不再重置为竖屏。
- `statusBarOrientation` 返回实际方向，`shouldAutorotateToInterfaceOrientation:`
  返回 YES。
- ARM64 呈现只做 Y 翻转，不再叠加 `rotation_matrix()`；32 位路径保持原逻辑不变。
- ARM64 窗口启用 `set_ios8_coords(true)`，鼠标坐标直接落在旋转后的界面空间。
- `GL_MAX_TEXTURE_SIZE` 从 1024 提到 4096（地图 `grasslands.jpg` 为 1440x960）。

### 9.3 实际窗口验收

同一双架构 `.app`、隔离存档、真实 SDL 窗口和宿主机鼠标事件：

- 标题页：横屏、正向，`FIELDUNNERS` Logo 与 PLAY/RESUME/HELP/SCORES/MORE 可见。
- 点击 Cancel 关闭 `fr2_upsell`，点击 PLAY 后进入地图选择；Grasslands 等缩略图和
  LOCKED/BUY 标记正常显示。
- 点击 Grasslands（guest `105,111`）进入地图配置；点击 Start（guest `245,275`）后
  加载 `grasslands.map`、`grasslands.jpg` 和 HUD 资源，进入 `game_hud/loading`。
- 首局 HUD 已出现（暂停/设置/四类塔按钮/快进），但世界地图仍为黑色，
  `loading` popup 背景未绘制；尚未验证放塔和第一波推进。

证据：

- `dev-docs/arm64-evidence/fieldrunners-arm64-landscape-title-2026-12-11.png`
- `dev-docs/arm64-evidence/fieldrunners-arm64-landscape-map-selection-2026-12-11.png`
- `dev-docs/arm64-evidence/fieldrunners-arm64-landscape-map-config-2026-12-11.png`
- `dev-docs/arm64-evidence/fieldrunners-arm64-landscape-game-hud-2026-12-11.png`
- `dev-docs/arm64-evidence/fieldrunners-arm64-landscape-2026-12-11.log`

### 9.4 复现命令

```bash
export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
export CMAKE_POLICY_VERSION_MINIMUM=3.5
cd /Users/wesley/Documents/PomeHLE
cargo build

POMEHLE_ARM64_EXPERIMENTAL=1 \
POMEHLE_ARM64_WINDOW=1 \
POMEHLE_ARM64_WINDOW_TRACE=1 \
POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app \
target/debug/PomeHLE /tmp/fr_inspect/Payload/Fieldrunners.app
```

窗口为 `480x352`（内容 `480x320`），guest 坐标与窗口内容坐标一一对应
（宿主机屏幕坐标 = 窗口左上角 + 标题栏 32 + guest 坐标）。地图选择页的
Grasslands 使用 guest `(105,111)`，地图配置 Start 使用 `(245,275)`。

### 9.5 测试状态

- `cargo test --lib`：392 passed / 0 failed / 8 ignored（含新增
  `gles64::tests::resize_switches_drawable_to_landscape`）。
- 最小 ARM64 iOS 11 App：1 passed，`touchCount after one touch: 1`。
- 同包 ARMv7 Fieldrunners：`Loading armv7 slice for "Fieldrunners"`，标题页正常。
- ARMv6 HoldEm：`Loading armv6 slice for "HoldEm"`，菜单正常。
- 严格冷启动回归（竖屏基线）仍通过：`1 passed; 79.06s`，
  `bg="title_screen" popup="map_selection" colors=78559`；本轮横屏验收以真实窗口
  截图和日志为准。

### 9.6 下一阻塞（已由第 10 节修复）

HUD 已进入，但世界地图全黑、`loading` popup 背景没有绘制。需要继续沿
`Map` 地形纹理/FBO 绘制和 `loading_dialog.png` 纹理绑定排查，而不是再调窗口方向；
在可见地图上完成真实拖拽放塔和第一波推进之前，不标记为“可玩”。

## 10. 2026-12-11 首局地图可见：GL 客户端颜色数组状态修复

### 10.1 先分流：不是 FBO 丢画面

在同一双架构 `.app`、隔离存档和真实 SDL 横屏窗口上复现到
`forms=("game_hud", "", "loading")`。`POMEHLE_ARM64_GLES_RECENT=1` 的每帧
诊断显示地图纹理 51 的 draw 一直存在：

```
51:1[0,0-480,320 a0.00]
[gles-target] tex=51 count=4 first_vertices=[[0,0],[480,0],[0,320],[480,320]]
first_colors=[[1,1,1,1], ...]        # 修复后
```

标题页 frame 0 也绑定 `framebuffer=2`，`fbos=2:4`；进入 `game_hud` 后每帧
`fbos=2:23`。因此 FBO 2 是 EAGL 主 framebuffer，不是未实现的离屏 FBO。
`glFramebufferRenderbuffer` 仍未记录附件、`glCheckFramebufferStatus` 仍固定
返回 COMPLETE，但本轮 trace 没有证明它们导致黑屏，故没有改 FBO 代码，也没有
加 FBO 回归。

结论：地图绘制已经提交，问题在提交后的顶点颜色/Alpha 状态，而不是地图未初始化。

### 10.2 根因：禁用的颜色数组仍被读取

`Gles64` 的 `glEnableClientState` / `glDisableClientState` 原先是 no-op，
`color_at()` 只要存在 `color_pointer` 就读取数组，不检查 `GL_COLOR_ARRAY`
是否启用。游戏在地图绘制前关闭颜色数组，但指针仍指向上一次绘制留下的数组；
该数组的 alpha 为 0，地图在混合阶段被整片丢弃。HUD 图标使用另一组颜色数据，
所以 HUD 仍可见。

这也解释了为什么标题页和地图选择页的部分背景此前缺失：同一类残留状态还会让
其他纹理 draw 读到错误的颜色数组。

### 10.3 修复

- `Gles64` 增加 `color_array_enabled`，只在
  `glEnableClientState(GL_COLOR_ARRAY)` / `glDisableClientState(GL_COLOR_ARRAY)`
  时改变。
- `color_at()` 在颜色数组禁用时返回 `current_color`，启用时才读
  `color_pointer`。
- 顶点和纹理坐标数组仍沿用原有指针行为，避免改变游戏实际依赖的提交方式。
- 没有按游戏名、Bundle ID 或 `Info.plist` 特判，也没有写 guest 内存或强制切表单。

单元测试：`gles64::tests::color_array_enable_controls_color_source`。

### 10.4 真实窗口验收

同一 `.app`、隔离存档、真实鼠标事件：

1. 冷启动标题页；Cancel 关闭 `fr2_upsell`。
2. PLAY（guest `117,280`）→ 地图选择。
3. Grasslands（guest `105,111`）→ 地图配置。
4. Start（guest `245,275`）→ 加载页 → 地图与 HUD。

证据：

- `dev-docs/arm64-evidence/fieldrunners-arm64-map-selection-final-2026-12-11.png`
- `dev-docs/arm64-evidence/fieldrunners-arm64-map-config-final-2026-12-11.png`
- `dev-docs/arm64-evidence/fieldrunners-arm64-first-game-loading-2026-12-11.png`
- `dev-docs/arm64-evidence/fieldrunners-arm64-first-game-map-visible-2026-12-11.png`
- `dev-docs/arm64-evidence/fieldrunners-arm64-first-game-map-visible-2026-12-11.log`

加载页退出后，地图与 HUD 连续 45 秒、120 秒保持可见；`forms` 的 popup 层为空，
`last=loading` 只是最后一次表单名，不能单独作为完成判据。以画面从加载页切到地图/
HUD、地图持续可见和 popup 为空判定本轮加载完成。地图上的第一波推进和放塔仍未验收。

### 10.5 测试与回归

- `cargo test --lib`：393 passed / 0 failed / 9 ignored。
- `gles64::tests::color_array_enable_controls_color_source`：通过。
- 严格首局地图回归：`arm64_fieldrunners_strict_start_draws_visible_map` 通过，
  `1 passed; 186.39s`，`form="game_hud" green_pixels=58753 colors=35556`，2 秒后仍为 `green_pixels=58753`。
  断言中心/全屏绿色地图像素数，而不是 `loading` 字符串或仅 HUD 表单名。
- 最小 ARM64 iOS 11 App：1 passed，`touchCount after one touch: 1`。
- 同包 ARMv7 Fieldrunners：`Loading armv7 slice`，`First glDrawArrays`，无 panic。
- ARMv6 HoldEm：`Loading armv6 slice`，`First glDrawArrays`，无 panic。
- 双架构包默认仍走 ARMv7；ARM64 仍需显式设置
  `POMEHLE_ARM64_EXPERIMENTAL=1` 和 `POMEHLE_ARM64_WINDOW=1`。

复现命令见 9.4。严格回归：

```bash
POMEHLE_ARM64_EXPERIMENTAL=1 \
POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app \
cargo test --lib arm64_session::game_tests::arm64_fieldrunners_strict_start_draws_visible_map \
  -- --ignored --nocapture
```

### 10.6 下一阻塞

地图已画出，但还不能称为“可玩”。下一步是在真实窗口里正常拖拽放下一座塔，
确认格子判定和塔的落点，然后观察第一波敌人是否由游戏自己的定时器推进；
在此之前不标记为可玩。

### 10.7 首局放塔：真实触摸已到 buildTower，卡在 `_isValidBuildLocation`

结论已按 2026-12-12 的反汇编和 probe 修正：`_selectedTowerTileGridIndex == -1`
不是阻塞，而是建塔模式的正常前置条件。`buildTower` 入口在
`0x1000e9714` 判断 `selected != -1` 才返回，等于 `-1` 才继续。

真实调用链已经打通：

- 第一座塔按钮中心在测试视图坐标 `(205,442)`，不是窗口横屏的 `(291,288)`。
- `touchesBegan` 到 `GameHudForm`，触发
  `onButtonPressBuildTower:withTouches:withEvent:`；它解析按钮名并把
  `_towerCursorIndex`（offset 476）设为 0。
- 按住拖出按钮后触发
  `onButtonExitBuildTower:withTouches:withEvent:`，再调用
  `buildTower:withTouches:withEvent:`。
- `buildTower` 在 `0x1000e97e8` 比较 `Player._resources` 和塔 `_cost`，通过后
  在 `0x1000e984c` 新建 Tower cursor 写到 `_towerCursor`（offset 168），并在
  `0x1000e98e4` 把触摸点换成 tile grid index，在 `0x1000e9a0c` 调
  `-[Map isValidBuildLocation:]`，结果写到 `_isValidBuildLocation`（offset 494）。

当前失败点在最后一步：probe 在完整视图坐标范围
`x=40..280`、`y=40..440`（步长 40）逐点“按下塔按钮 → 直接拖到该点 → 松手”，
共 96 次，`buildTower` 每次都创建 cursor，但 `isValidBuildLocation:` 始终返回
false。`touchesEnded` 在 `0x1000ed9f0` 检查 cursor、`0x1000ed9fc` 检查 valid；
valid 为 0 时跳到 `0x1000edb18` 的非法分支，释放 cursor、把
`_towerCursorIndex` 和 `_selectedTowerTileGridIndex` 都置 -1，所以没有
`buyTower:`、金币不变、地图无塔。

拖拽移动本身也没有修正 valid：`GameHudForm touchesMoved` 开头在
`0x1000ed390` 读 `_modifyTowerMenu._trackParentPos`（offset 232）；为 false 直接
返回。`buildTower` 设置的是 `_buildTowerMenu._trackParentPos`（offset 224）。
本作这两个对象分别叫 `BuildParent` 和 `ModifyTower`（probe 已读 `_name`），
不是同一个 button，所以移动阶段不会重算格子。

当前不应做：写 guest 字段强行置 valid、强制 `_selectedTowerTileGridIndex`、
直接调 `buyTower:`、按包名特判或延长等待。下一步要查清 iOS 上拖拽建塔时
由哪个通用 button/touch 分发更新 `buildTower` 的 exit 位置或
`_modifyTowerMenu._trackParentPos`，再补共享逻辑。

本轮 probe 关键日志：

```text
buildMenu=0x6002c7b20 name=Some("BuildParent")
modifyMenu=0x6002e6c00 name=Some("ModifyTower")
before drag resources=15
placed=None
resources 15 -> 15; towers at []
```

`resources=15` 是 Player 的 16 位 `_resources` 实际值（`set_resources:` 参数低
16 位为 0xf），不是诊断读错；这轮不把它当作唯一阻塞，因为 `buildTower` 已越过
资源比较并创建了 cursor。

证据：

- `dev-docs/arm64-evidence/fieldrunners-arm64-tower-blocked-2026-12-12.png`
- `dev-docs/arm64-evidence/fieldrunners-arm64-tower-blocked-2026-12-12.log`
- `dev-docs/arm64-evidence/fieldrunners-arm64-tower-probe-2026-12-12.log`

本轮实际执行：

- `cargo test --lib`：通过（见 §10.8 的最终数字）。
- `arm64_fieldrunners_strict_start_draws_visible_map`：通过。
- `arm64_fieldrunners_tower_drag_probe`：每次都到 `buildTower`，96 个候选落点
  valid 均为 false，`placed=None`。
- 最小 ARM64 App、同包 ARMv7 Fieldrunners、ARMv6 HoldEm：未在本轮改动核心
  渲染/启动链；最终复测结果见 §10.8。

金币数字仍因 `drawInRect:withFont:lineBreakMode:alignment:` 未实现而不显示；
本轮不处理。放塔、扣金币、第一波推进和非法落点均未验收，不能称为可玩。

## 11. 2026-12-12 放塔阻塞复测与诊断收口

本轮没有改 CPU、Mach-O、dyld、ObjC 启动链，也没有改地图/HUD 渲染。唯一改动是
`arm64_fieldrunners_tower_drag_probe` 的诊断逻辑，以及把 verbose touch 日志收到
`POMEHLE_ARM64_TOUCH_TRACE=1` 后面；正常实验窗口不输出这些日志。

最终实际执行：

- `cargo test --lib`：`398 passed; 0 failed; 10 ignored`。
- `cargo fmt --check`：通过。
- `arm64_fieldrunners_strict_start_draws_visible_map`：通过，`164.92s`，
  `green_pixels=58753`，2 秒后仍为 `58753`。
- `minimal_arm64_ios11_app_launches_and_handles_touch`：通过，
  `window_visible: true`，`touchCount after one touch: 1`。
- `arm64_fieldrunners_tower_drag_probe`：到 `buildTower`，96 个候选落点
  `isValidBuildLocation` 全为 false，`placed=None`；金币 15 → 15，塔列表为空。
- 同包 ARMv7 Fieldrunners、ARMv6 HoldEm 本轮没有重跑真机/窗口启动；它们不在
  ARM64 分支上，且本轮未改共享 32 位代码。上一次运行仍为
  `Loading armv7/armv6 slice`、`First glDrawArrays`、无 panic，不能把“未重跑”
  写成“本轮通过”。

复现：

```bash
export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
export CMAKE_POLICY_VERSION_MINIMUM=3.5
POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app \
  cargo test --lib arm64_fieldrunners_tower_drag_probe -- --ignored --nocapture
```

当前结论：首局地图和 HUD 已可见，真实触摸能启动建塔并创建 cursor，但
`isValidBuildLocation:` 在测试覆盖的所有视图坐标都返回 false，松手走非法分支。
在查清这个判定和拖拽移动重算路径前，不把本轮写成“可放塔”或“可玩”。

## 12. 2026-12-15 第一波推进的根因：libSystem 的 memset/memcpy 家族缺失

### 12.1 现象

首局地图、HUD 都已可见，第一波敌人会在 34.4 虚拟秒生成，但敌人
`_health=0.000`、`_currentPathNode` 恒为 24、`_pathProgress` 恒为 0，
即敌人站在出生点不动。

### 12.2 证据链（全部来自 `otool -arch arm64 -tv/-oV` 与探针实测）

1. `-[Enemy updateMoveStateWithElapsedTime:]`（imp `0x100013e28`）在
   `0x100013f6c` 读 `_health` 后 `fcmp s0, #0.0; b.hi 0x100014038`：
   health 不大于 0 就跳过移动。
2. `-[Enemy initWithClass:withMap:]`（`0x1000120b8`）在 `0x100012288` 用
   `[_enemyClass _maxHealth]` 写 `_health`（100）；随后
   `-[Enemy applyHealthModifier:]`（`0x100012538`）执行 `_health *= s0`。
3. 生成路径 `beginWave:forceLoad:`（`0x1000dbc5c..0x1000dbcb4`）：
   `s9 = 常量 float 表[w8]` → `s9 *= [stream _healthModifier]` →
   `s0 = [wave _healthModifiers][w8]`（裸 float 数组）→ `s0 = s9 * s0` →
   `[enemy applyHealthModifier:s0]`。
4. `-[Wave init]`（`0x1000cb2dc`）里：`_streams = [[NSMutableArray alloc] init]`、
   `malloc(12)` 存入 `_healthModifiers`（ivar 偏移 24）、
   **`_memset_pattern16(dst, 0x1001cdd00, 12)`**。`0x1001cdd00` 处的 16 字节是
   `0000803f`×4，即四个 `1.0f`。
5. `nm -arch arm64 -u` 显示 `_memset_pattern16`/`_memset`/`_memcpy`/
   `_memmove`/`_bzero`/`_strlen`/`_strcmp`/`___memcpy_chk` 都在导入表里，
   而 ARM64 的 HLE 符号分发表只实现了 `_malloc`/`_free`，其余全部落到
   “未知函数返回 0”的兜底分支：`malloc(12)` 拿到的是零，于是每个 wave 的
   修饰表都是 0，敌人血量被乘成 0。

探针 `arm64_fieldrunners_wave_probe` 的实测对照（日志已归档到
`dev-docs/arm64-evidence/fieldrunners-arm64-wave-probe-{before,after}-memset-2026-12-15.log`）：

| 字段 | 修复前 | 修复后 |
| --- | --- | --- |
| `wave._healthModifiers` | `0x0`，表读出 `NaN` | `0x8053a4620`，表 `[1.0, 1.0, 1.0, 0.0]` |
| `enemy._health` | `0.000` | `35.000` |
| `enemy._currentPathNode` | 恒 `24` | `24 → 23 → … → 17` |
| `enemy._pathProgress` | 恒 `0.000000` | `0.257 → 0.471 → 0.686 …` |
| `enemy._destinationTileGridIndex` | `4294967295` | `201 → 202 → … → 208` |
| 敌人数量 | 1 | t=17.0 时第二个敌人入场 |

### 12.3 修改

`src/arm64_session.rs` 的 `dispatch_svc` 新增 libSystem 的内存/字节串原语：
`_memset`、`_bzero`、`_memset_pattern4`、`_memset_pattern8`、
`_memset_pattern16`、`_memcpy`、`_memmove`、`___memcpy_chk`、`_strlen`、
`_strcmp`，外加 `fill_guest_pattern` 辅助函数（按 pattern 重复填充，分块写入）。

两条保护：

- 单次长度超过 `LIBC_LENGTH_LIMIT`（64 MiB）时**拒绝并记日志**，不写内存。
  实测 Flurry 的 `flurryReachabilityForInternetConnection` 会用
  `0x100273448`（约 4.3 GiB）去 `_bzero` 一个栈地址；不设上限时它会把整个
  guest 地址空间写坏，随后在 reachability 里死循环到 wall-clock deadline。
  这是 Flurry 统计代码自己的 bug（长度来自一个我们没实现的系统调用），
  不在本轮里程碑范围内，只做隔离。
- `POMEHLE_ARM64_LIBC_TRACE=1` 打印前 64 次 libc 调用的参数，默认关闭。

### 12.4 复现

```bash
export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
export CMAKE_POLICY_VERSION_MINIMUM=3.5
POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app \
  cargo test --lib arm64_fieldrunners_wave_probe -- --ignored --nocapture
POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app \
  cargo test --lib arm64_fieldrunners_strict_tower_placement -- --ignored --nocapture
```

### 12.5 探针修正

`guest_path_nodes` 原先用 `-unsignedIntValue` 读敌人的 `_pathNodes`，但那些
节点是游戏自己的 `Point2i` 对象（只实现 `x`/`y`/`setX:`/`setY:`），于是整条
路被读成 25 个 `(0, 0)`，严格测试报 “no tile next to the road is inside the
build bounds”。改为发 `-x`/`-y`，并在全部节点都是原点时回退到
`guest_waypoints`。这只改测试辅助函数，不改 guest 行为。

### 12.6 放塔被拒的真正原因：路比敌人路径宽一圈

`arm64_fieldrunners_strict_tower_placement` 之前只在“紧贴敌人路径”的格子上落塔，
38 个候选全部被游戏拒绝。新增只读探针
`arm64_fieldrunners_build_scan_probe`：按下第一座塔按钮后，用 `touchesMoved:`
扫过 23×15 个视图坐标，读回游戏自己算出的 `[_towerCursor _tileGridIndex]`
和 `_isValidBuildLocation`（GameHudForm ivar 494）。实测结论：

- 视图坐标到格子的换算是对的：`tile_to_view` 给出的 (74.67, 74.67) 与扫描里
  视图 (80,80) → tile (4,3) 落在同一格。
- 合法落点一共 220 个，集中在 tile y=3..6、x=3..21。
- **tile y=7 和 y=9（紧贴敌人路径中心线 y=8 的那一圈）全部非法**：敌人路径节点
  只是这条路的中心线，路的实际宽度是 3 格，中心线两侧那一圈仍然是路面。

`-[Map isValidBuildLocation:]`（`0x1000d1334`）的判定顺序是：`_tileGrid[index]`
的 `_blockBuilding` → build bounds → 临时把该格换成 `+[Entity blockedTile]`
再重跑寻路 → 还原。它对 y=7/y=9 返回 false，所以这不是模拟器的问题，而是测试
辅助函数选错了格子。

修法：`tiles_next_to_road` 改为按距离 2、3、1 的顺序给出候选（仍然是游戏自己
判定合法与否，没有强制格子合法）。

`-[GameHudForm touchesEnded:withEvent:]`（`0x1000ed988`）的落塔条件是
`_towerCursor != NULL`、`_isValidBuildLocation != 0`、`_towerCursorIndex != -1`，
三者满足才会扣钱并创建塔；`_isValidBuildLocation` 由 `touchesMoved:` 里最后一次
移动后的 `isValidBuildLocation:` 决定，所以松手前必须先移动到落点。

## 13. 2026-12-15 落塔通过、塔不开火的根因：libm 缺失

### 13.1 落塔已实测通过

严格回归 `arm64_fieldrunners_strict_tower_placement` 现在打印：

```
drag: cursor=0x6003108b0 valid=1 cursorIndex=0 towerList 0 -> 1 after Some(3) ticks
placed tile (3, 6) at view (53.33, 138.67): towers=[153] resources 15 -> 10 (cost 5)
```

松手后塔留在格子上、金币按塔自身 cost 扣除（15 → 10，cost 5）、第一波敌人沿路推进
（`enemy_advanced` 断言通过）。**塔开火当时仍失败**，见 13.3。

### 13.2 落塔此前“被拒绝”的真实原因：测试少等一帧

`-[GameHudForm touchesEnded:withEvent:]`（`0x1000ed988`）本身既不写 `_tileGrid`
也不在成功路径释放 cursor：塔是**之后由游戏自己的帧循环**提交进 `_towerList` 的。
只读探针 `arm64_fieldrunners_drop_probe` 用 `advance(0.3)`（3 tick）成功，严格测试
用 `advance(0.2)`（2 tick）失败，差一帧。

修法不是延长等待，而是让测试轮询地图自己的 `_towerList` 计数（最多 20 tick）：
测试辅助 `drag_reported()`。拒绝分支同样用 `drag_reported()`，所以“被拒绝”是游戏
自己的回答，而不是测试提前停止观察。

§12.6 结尾“修法：`tiles_next_to_road` 改为按距离 2、3、1”的结论**不完整**：
候选顺序仍然按距离 2、3、1，但真正让落塔失败的是等待帧数。候选现在在每一圈内部
按 (y, x) 排序，从出生点一端开始，先给出第一波确实会走过的格子。

### 13.3 塔不开火的根因：libm 缺失

`-[Tower cacheAliveEnemiesWithinAttackRange]`（`0x10001e128`）用
`countByEnumeratingWithState:objects:count:` 遍历 `_enemyList`，返回最后一个射程内
的敌人。补上 libm 之前，塔**从未对任何敌人造成伤害**；补上之后，同一条测试里：

```
[damage] t=2.8 enemy=0x60030e850 health 35.000 -> 33.800
[damage] t=2.9 enemy=0x60030e850 health 33.800 -> 32.600
[damage] t=3.0 enemy=0x60030e850 health 32.600 -> 31.400
...
wave summary: damage_events=189 projectiles_seen=false lives 0 -> 0
```

即落塔后约 2.8 s 开始，每 0.1 s 稳定扣 1.2 点血，60 s 观察窗内共 189 次伤害事件，
敌人被打死。

`-[Vector2f computeAngleBetweenVector:]`（调用点 `0x1000e1bd4`）最后一步是
`fcvt d0, s0` + `bl _acos`。**ARM64 HLE 当时没有实现任何 libm 函数**，未知符号的
兜底分支直接 `x0 = 0`（注意：不是 `d0`），于是 `acos` 恒返回 0，所有向量夹角恒为 0，
炮塔的朝向、弹道和落点预测全部退化。

> 更正：本轮中途的诊断曾用 `guest_int(tower, "_state")` 和
> `guest_int(tower, "_targetWithinLineOfSight")` 读塔的状态机，并据此得出
> “炮塔永远对不准”的解释。**这是错的**：Tower 类没有这两个访问器
> （`-[Tower ...]` 方法表里只有 `_towerClass _target _techLevel
> _enemiesWithinAttackRange _techLevelIndex _orientationAngle _discretizedAngle
> _mirrorType _removeFromList _hasBeenSimulated _reloadTimer _reloadTimer2`），
> 运行时只能报 `unrecognized selector` 并返回 0。日志里确实有这两条
> `unrecognized selector`，所以那两个 0 是探针读不到值，不是游戏状态。
> 根因的证据只有一条，但足够：**补 libm 之前 0 次伤害，补之后 189 次**。

### 13.4 修复

`src/arm64_session.rs` 的宿主符号分发表补上 libm，参数和返回值按 Apple ARM64 ABI
走 SIMD 寄存器（`d0`/`d1` 返回 `d0`，`s0`/`s1` 返回 `s0`，`_lround` 返回 `x0`）：

- 单参 double：`_acos _asin _atan _cos _sin _tan _exp _log _log10 _sqrt _cbrt
  _ceil _floor _trunc _round _fabs`
- 双参 double：`_atan2 _pow _fmod _hypot _fmin _fmax`
- 单参 float：`_acosf _asinf _atanf _cosf _sinf _tanf _expf _logf _log10f _sqrtf
  _cbrtf _ceilf _floorf _truncf _roundf _fabsf`
- 双参 float：`_atan2f _powf _fmodf _hypotf _fminf _fmaxf`
- 取整：`_lround _llround _lroundf _llroundf`

这是共享缺口，不针对 Fieldrunners：任何用向量夹角、距离、幂运算的游戏都会踩到。

### 13.5 同轮附带修复

- **CFBinaryHeap 比较回调**：`CFBinaryHeapCallBacks` 实际布局是
  `{ CFIndex version; retain; release; copyDescription; compare; }`，**compare 在
  偏移 32**（不是 24）；`CFBinaryHeapCreate` 第 4 个参数是
  `const CFBinaryHeapCompareContext *`，回调第三参取其 `info`（偏移 8）。
  原实现按插入顺序保存、`GetMinimum` 返回最旧值，guest 比较回调从不执行；现在
  `add` 上浮、`remove-min` 下沉，比较经 `call_guest(compare, [left, right, info])`
  调用 guest。**只改 ARM64 路径**，32 位
  `frameworks/core_foundation/cf_binary_heap.rs` 未动。
- **NSSet 快速枚举**：`countByEnumeratingWithState:objects:count:` 之前只装在
  NSDictionary/NSArray 上，NSSet/NSMutableSet 没有；已补装（`touchesMoved:`
  里的触摸集合用的就是它）。

### 13.6 非法落点：已占格子拒绝且不扣钱；道路格子在本图可建

`arm64_fieldrunners_strict_tower_rejection`：

```
first tower at tile (3, 6): towers=[153] resources 15 -> 10
reject occupied tile (3, 6): valid=0 towers=[153] resources=10
probe tile (21, 7): isValidBuildLocation=1
probe tile (21, 8): isValidBuildLocation=1
probe tile (21, 9): isValidBuildLocation=1
... (全部道路格子都是 1)
```

- **已占格子**：游戏自己报 `isValidBuildLocation=0`，松手后塔数不变、金币不变。这是
  “拒绝且不扣钱”的硬断言。
- **道路格子**：Grasslands 的路足够宽，单座塔压上去仍有路可走，
  `-[Map isValidBuildLocation:]`（`0x1000d1334`）临时把该格换成
  `+[Entity blockedTile]` 重跑寻路后判定**合法**，敌人路径绕行。所以这条不能断言
  “必须被拒绝”，改为断言不变量：要么拒绝且塔数/金币都不变，要么接受且恰好加一座塔
  并扣掉这座塔自己的 cost，不允许“半拒绝”。

> 这条同时更正 FR-ARM64-003 的扫描结论。之前“tile y=7 和 y=9 全部非法”是在
> CFBinaryHeap 还是 FIFO 时测的：`isValidBuildLocation:` 每次都要重跑 A*，优先队列
> 顺序错乱时它的答案本身就不可信。堆修好之后同一批格子全部合法。

测试用 `drag_until_refused()` 在移动阶段逐个读游戏自己的 `_isValidBuildLocation`
（GameHudForm ivar 494），而不是由测试假设哪一格是路；松手前的最后一次
`touchesMoved:` 决定合法性。

### 13.7 真实窗口 + 真鼠标：落塔、非法落点、第一波推进都实测通过

用 CGEvent 脚本（`/tmp/winctl.swift`，按窗口 bounds 把 480x320 guest 坐标换算成屏幕
坐标）在 macOS 实验窗口里真鼠标操作，隔离存档 `/tmp/fr_win_docs3`：

| 步骤 | 真实结果 |
| --- | --- |
| 冷启动 | Fieldrunners 2 推广弹窗 → 点 CANCEL(126,265) → 标题页正常 |
| PLAY(45,295) | 进入地图选择 |
| Grasslands(110,112) | 进入地图配置页，缩略图正常绘制 |
| START(245,275) | LOADING 约 30–70 s 后进入 Grasslands，HUD 正常 |
| 点 (240,160) | 游戏解暂停，`state 1 → 2`，倒计时开始递减 |
| 拖塔 (291,288) → (53.3,138.7) = tile (3,6) | `touchesEnded … cursor=0x6002ffb80 type=0 valid=1` |
| 再拖到同一格 | `touchesEnded … valid=0`，游戏拒绝 |
| 之后 | 敌人沿路推进，`wave` 0 → 1（第一波被打完） |

第二次拖到同一格被拒绝（`valid=0`）就是第一座塔确实落地的证据——游戏自己知道那格
被占了。倒计时归零后 `_waveIndex` 从 0 走到 1，说明第一波被清掉。

**更正上一版结论**：之前把“倒计时恒为 10.0000”写成真实窗口的阻塞点，那是操作顺序
问题——地图还在 LOADING 时就点了 (240,160)，触摸落在加载页上。地图出来之后再点一次
就正常解暂停。`-[Map updateWithElapsedTime:]`（`0x1000db5dc`）里的倒计时递减
（`0x1000db74c`）要求 `_gameState == 2`，而 `_gameState` 由 HUD 的第一次触摸推进
（`0x1000d9f40` 写 2）。模拟器没有缺口。

真实窗口里 HUD 的金币数字仍不显示（`drawInRect:withFont:lineBreakMode:alignment:`
未实现），所以扣钱只能在严格回归里核对（15 → 10）；塔落在 (3,6) 被树冠遮住，窗口
截图里看不到塔体。

### 13.8 复现命令

```sh
export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
export CMAKE_POLICY_VERSION_MINIMUM=3.5
cargo test --lib --no-run
POMEHLE_ARM64_RUN_DEADLINE=900 \
POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app \
  cargo test --lib arm64_fieldrunners_strict_tower_placement -- --ignored --nocapture
POMEHLE_ARM64_RUN_DEADLINE=900 \
POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app \
  cargo test --lib arm64_fieldrunners_strict_tower_rejection -- --ignored --nocapture
```

真实窗口 + 真鼠标（`/tmp/winctl.swift` 是 CGEvent 小工具：按窗口 bounds 把 480x320
guest 坐标换算成屏幕坐标，提供 `bounds` / `click` / `drag` / `shot`）：

```sh
cargo build --bin PomeHLE
rm -rf /tmp/fr_win_docs3 && mkdir -p /tmp/fr_win_docs3
POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_WINDOW=1 \
POMEHLE_ARM64_COUNTDOWN_TRACE=1 POMEHLE_ARM64_TOUCH_TRACE=1 \
POMEHLE_ARM64_DOCUMENTS=/tmp/fr_win_docs3 \
POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app \
target/debug/PomeHLE /tmp/fr_inspect/Payload/Fieldrunners.app > /tmp/fr64w3.log 2>&1 &
# 窗口出现后：CANCEL(126,265) → PLAY(45,295) → Grasslands(110,112) → START(245,275)
# 等日志出现 [countdown]（地图已加载）后，点一次 (240,160) 解暂停
# 拖塔：winctl PomeHLE drag 291 288 53.33 138.67 24 500
# 再拖同一格验证被拒；看 [countdown] 里 wave 0 → 1
```

注意顺序：地图还在 LOADING 时点 (240,160) 无效，必须等 `[countdown]` 出现后再点。

## 14. 2026-12-15 文字绘制：NSString → 灰度位图 → GL_ALPHA 纹理

### 14.1 现象与范围

首局 HUD 的金币 / 分数 / 生命 / 倒计时、地图选择页的标题与模式标签、塔按钮价格全部不显示；
日志里 `-drawInRect:withFont:lineBreakMode:alignment:` 每次都报 unrecognized selector。
本节只补共享的 UIKit / Core Graphics / Foundation 行为：没有改 `Info.plist`、没有按包名或
Bundle ID 特判、没有写 guest 内存、没有改 `system_version` 选择。

### 14.2 真实调用链（`otool -arch arm64 -tv`，唯一调用点 `0x1000c7ec8`）

```
+[UIFont fontWithName:size:]            (x0 = classref 0x1002f89f8, d0 = 字号)
  → 取 2 的幂宽高
  → _CGColorSpaceCreateDeviceGray
  → _calloc(h, w)
  → _CGBitmapContextCreate(data, w, h, bitsPerComponent=8, bytesPerRow=w, colorspace, 0)
  → _CGColorSpaceRelease
  → _CGContextSetGrayFillColor(ctx, 1.0, 1.0)
  → _CGContextTranslateCTM(ctx, 0, h) + _CGContextScaleCTM(ctx, 1.0, -1.0)
  → _UIGraphicsPushContext(ctx)
  → -drawInRect:withFont:lineBreakMode:alignment:   (rect 在 d0–d3)
  → _UIGraphicsPopContext
  → +[RawTextureData alloc]/init → set_data: / set_pixelFormat:4 / set_width: / set_height:
  → initWithData: → glTexImage2D(format=0x1906 GL_ALPHA, type=0x1401)
```

`RawTextureData` 只是容器（ivar `_data` 8 / `_pixelFormat` 16 / `_width` 20 / `_height` 24），
上传发生在别处，所以「字形写进位图」和「纹理拿到数据」是两个独立故障点。

### 14.3 四个根因

1. **选择器缺失**：`drawInRect:withFont:lineBreakMode:alignment:` 没有实现。新增
   `text_selector`，只在 receiver 确实是 HLE 字符串时拦截（`read_string_object` 返回 `None`
   就回落正常派发），不劫持 guest 自己的覆盖实现。
2. **字号恒为 0**：`send_starting_at` 里早就有一段 `fontWithName:size:` /
   `systemFontOfSize:` / `boldSystemFontOfSize:` 处理，但它读的是
   `f32::from_bits(vector_reg(0)[0] as u32)`——把 double 位模式的低 32 位当 float。
   改为 `f64::from_bits(vector_reg(0)[0]) as f32` 后实测字号为 Arial 37.91666 / 30.333328 /
   26.541662 / 20.854164。
3. **纹理没有数据**：`_calloc` 未实现，6 次调用走兜底返回 0，guest 把 0 传给
   `CGBitmapContextCreate`；我的实现自行分配宿主缓冲并画好字形，但 `RawTextureData set_data:`
   拿到的是 0，`glTexImage2D` 的 `ptr=0x0`。实现 `_calloc`（bump 分配器只发新映射的零页，
   无需显式清零）后：`ptr=0x804f805f0 nonzero=65536 colors=239`。
4. **文字上下颠倒**：32 位 drawer 的行约定是「CG 原点在左下、内存行仍自上而下」，
   `CGBitmapContextData::put_pixel` 用 `height - 1 - y`；我的 blitter 直接拿 device y 当内存行。
   改成 `row = height - 1 - pixel_y` 后 Classic / Extended / Endless 正向。
   `_CGContextDrawImage` **保持源行序**：游戏合成缓存纹理时已经自己翻转过 CTM，
   改成 CG 约定后 MAP SELECTION / EASY / NORMAL / HARD / DESCRIPTION 反而倒置，已回退。

### 14.4 同轮带出的两个共享缺口

- **`NSBundle localizedStringForKey:value:table:` 从不加载 `.strings` 表**，直接回退到
  `value` 或 key，所以界面上全是原始 key。新增 `bplist00` 读取器（字典 + ASCII / UTF-16BE /
  UTF-8 字符串），并复用 32 位已有的标准 `.strings` 解析器
  （`ns_bundle/strings.rs` 的 `parse` 改为 `pub(crate)`）。查找顺序改为 Foundation 语义：
  先查表，再回退 `value`，最后回退 key。实测
  `OfficialMapDescription01` → "Prevent enemies from crossing the grassy field and
  infiltrating the base."、`ClassicModeDescription` → "Defend your territory using 4 towers
  over 100 rounds."。
- **`format_string` 忽略宽度 / 精度 / 标志**，只解析不应用，所以 `%02d` 产出
  `OfficialMapName1`，而表里的 key 是 `OfficialMapName01`——地图名永远查不到。改为完整解析
  flags / width / `*` / precision / 长度修饰符，并按 C 语义处理符号、零填充（补在符号之后）、
  `0x` 前缀、指数至少两位。修好后 `OfficialMapName01` → "Grasslands"。

### 14.5 验证

- 单元测试 7 个全过：`arm64_text_rasteriser_*`（3）、`arm64_strings_table_*`（3）、
  `arm64_format_string_honours_width_flags_and_precision`（1）。
- 诊断探针 `arm64_fieldrunners_text_probe`（约 96 s）：地图配置页文字全部正向，
  `draws=6 gray_contexts=6`。
- 严格回归 `arm64_fieldrunners_strict_start_draws_visible_map`（约 170 s，已加文字断言）：
  `draws=14 gray_contexts=14`，`drawInRect:withFont:lineBreakMode:alignment:` 不在
  unrecognized 列表；HUD 出现 `15` / `0` / `20`、塔价 `$5 $10 $20 $70` 和
  "Touch the screen to begin play"。
- 本轮改动后复跑首局里程碑回归（防止文字 / 本地化 / 格式化改动影响玩法）：
  `arm64_fieldrunners_strict_tower_placement`（319 s，`drag: ... valid=1 towerList 0 -> 1`，
  `wave summary: damage_events=189`）与 `arm64_fieldrunners_strict_tower_rejection`
  （291 s，占用格子 `valid=0`、金币不变）均通过；最小 ARM64 iOS 11 App
  `minimal_arm64_ios11_app_launches_and_handles_touch` 通过。
- 全量 `cargo test --lib`：409 通过 / 0 失败 / 20 跳过（此前 402 / 0 / 19，差值正好是新增
  7 个测试和 1 个 ignored 探针）。
- `cargo fmt --check` 干净（`cargo fmt` 只改动了 `src/arm64_session.rs` 与 `src/objc64.rs`，
  其余未提交文件未被触碰）。

### 14.6 已知限制（未处理，不影响本轮结论）

- `appendFormat:` / `stringByAppendingFormat:` 的浮点变参没有从 d0–d7 取；本轮 trace 中
  没有任何浮点格式串，未触发。
- `stringWithFormat:` / `initWithFormat:` 的变参取自栈：trampoline 的 x2–x7 不携带变参，
  实测栈值正确（`POMEHLE_ARM64_FORMAT_TRACE=1` 可复核），与 Apple ABI 的寄存器传参不同。
- 语言选择固定优先 `en.lproj`，没有 per-user 语言偏好。
- `_realloc` 未实现（无法得知旧块大小，会越界读）。
- 仍未实现的符号（trace 实测次数）：`_CFAbsoluteTimeGetCurrent` 361、`_objc_sync_enter` /
  `_objc_sync_exit` 各 90、`_UIImagePNGRepresentation` 41、`_CGImageRelease` 41、
  `_printf` 11、`_dispatch_async` 10、`_SecItemCopyMatching` 7、`_dispatch_once` 5、
  `_setxattr` 4、`_SecItemDelete` 2、`_objc_lookUpClass` 2、`_NSLog` 2 等。

### 14.8 真实 macOS 窗口 + 真鼠标复测（2026-12-15）

同一 `.app`、隔离存档 `/tmp/fr_win_docs4`、`POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_WINDOW=1`、
CGEvent 真鼠标（`/tmp/winctl.swift`）：

- 冷启动 → CANCEL → PLAY → Grasslands：地图配置页文字完整可见
  （`dev-docs/arm64-evidence/fieldrunners-arm64-window-map-config-text-2026-12-15.png`）：
  `MAP SELECTION` / `Grasslands` / `EASY` / `NORMAL` / `HARD` / `DESCRIPTION` + 真实描述 /
  `MODES` / `Classic` / `Extended` / `Endless` / `START`，地图缩略图正常。
- START 之后先进 LOADING。本轮驱动脚本把 `[countdown]` 的**第一行**当成了「地图已加载」，
  提前点了触摸，所以脚本自己截图时仍在 LOADING——这是驱动脚本的误判，不是模拟器缺口：
  复查时 `[countdown]` 已连续输出 184 行，停在 `state=1 countdown=10.0000`（等待
  "Touch the screen to begin play"）。
- 地图真正加载完后点一次 (240,160)：`state=1 → state=2`，倒计时
  `10.0000 → 9.0286 → 9.0000 → 7.9429 → 7.9143 → 6.9143`，游戏靠自己的定时器推进。
- 拖塔到 (3,6)：塔留在格子上，金币 **15 → 10**（窗口里可以直接读数，不再需要靠回归推断），
  顶部显示 `Game will begin in 8`，`$5` 按钮变灰；再拖同一格被拒，金币仍为 10、
  地图上仍只有一座塔（`fieldrunners-arm64-window-tower-and-coins-2026-12-15.png`、
  `fieldrunners-arm64-window-rejected-placement-2026-12-15.png`）。
- 32 位回归（不设任何 ARM64 gate）：同包 ARMv7 Fieldrunners
  （`Loading armv7 slice for "Fieldrunners"`、有 glDrawArrays、0 panic）与 ARMv6 HoldEm
  （`Loading armv6 slice for "HoldEm"`、0 panic）窗口均正常，日志与截图已归档。

### 14.7 复现命令

```sh
export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
export CMAKE_POLICY_VERSION_MINIMUM=3.5
cargo test --lib arm64_text_rasteriser
cargo test --lib arm64_strings_table
cargo test --lib arm64_format_string
POMEHLE_ARM64_RUN_DEADLINE=900 \
POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app \
  cargo test --lib arm64_fieldrunners_text_probe -- --ignored --nocapture
POMEHLE_ARM64_RUN_DEADLINE=900 \
POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app \
  cargo test --lib arm64_fieldrunners_strict_start_draws_visible_map -- --ignored --nocapture
```

诊断开关：`POMEHLE_ARM64_FORMAT_TRACE=1`（格式串的寄存器 / 栈 / 向量变参）、
`POMEHLE_ARM64_GLES_TRACE=1`（纹理与未知 GL）、`POMEHLE_ARM64_UNKNOWN_TRACE=1`（未知符号）。

## 15. 2026-12-16 启动后 Foundation/UIKit 缺口层：根因、实现与默认关闭的开关

本节记录 dispatch 之后新暴露的那一层 Foundation/UIKit 选择器：上一轮补了 14 个选择器和
7 个会话拦截后，四个严格回归同时失败；本轮定位根因、补上真正的缺口，并把整层放到
默认关闭的能力开关后面。全部改动仍在工作区，未提交、未推送。

### 15.1 先让 halt 自己说话

- `src/cpu/arm64.rs`：8 个 bus 回调在访问失败时记录地址与访问类型
  （`last_memory_fault()` / `clear_memory_fault()`）。
- `src/arm64_session.rs`：halt 错误现在带 `insn at pc <word>`、
  `last fault: <kind> at <addr>`、最近 12 条 host call、最近 16 条消息，以及新增的
  `nil_sends` 环（最近 24 条「非 nil receiver 却返回 0」的发送，含类名、选择器、
  receiver、调用点 lr）。

改动前 `Error(MemoryError)` 只能说明「挂了」；改动后能直接读出「谁在哪个地址解引用了什么」。

### 15.2 上一轮回归的根因：两个新注册的类

| 改动 | 结果 |
| --- | --- |
| 关掉上一轮全部会话拦截 | 同一 halt（35–45 s） |
| 只从会话 HLE 类表去掉 `NSUUID` / `NSTimeZone` | 探针恢复（96.7 s，`draws=6 gray_contexts=6 form="title_screen"`） |

触发点不是某个拦截，而是**新注册的两个类**：`+[NSUUID UUID]`、
`+[NSTimeZone localTimeZone]` 开始成功之后，Flurry / HockeyApp 的初始化走得更深，
撞上下一层缺口。

halt 现场（新增诊断后，`arm64-deep-foundation-sel_probe8.log`）：

```
last fault: read64 at 0x28   （x19 = 0x28）
last nil sends: -[NSMutableArray count] / -[NSMutableData appendBytes:length:] /
  -[NSMutableData appendData:] / -[NSMutableArray countByEnumeratingWithState:objects:count:] /
  -[NSMutableDictionary countByEnumeratingWithState:objects:count:] /
  +[FlurryDataSender instance]（类对象 0x100307668，otool -arch arm64 -ov 确认）
```

更下面的根因：`[[NSMutableArray alloc] init]` 这类对象从来没有 backing store——
`+alloc` 只写 isa，`-init` 直接返回 receiver，于是 `-count`、
`-appendBytes:length:`、快速枚举全部从空表里读出 nil。

当前树里 `NSUUID` / `NSTimeZone` **不在**会话的 HLE 类表里，镜像的 classref 会落到
`objc64::stub_class`（日志 `Using stub class NSTimeZone (all messages return nil)`），
所以 `objc64::register_hle_class` 里这两个类的 arm 在本配置下不可达。

### 15.3 本轮实现（共享、通用，无包名 / Bundle ID 特判）

- `objc64::ensure_backing(instance, class_name)`：`+alloc`（`alloc_for_class`）与 `-init`
  （`NativeMethod::Init`）给 NSArray/NSMutableArray、NSDictionary/NSMutableDictionary、
  NSSet/NSMutableSet、NSData/NSMutableData、NSNumber 建空 backing。
- 新增/补齐的选择器：`+arrayWithObject:`、`+dictionaryWithObject:forKey:`、
  `+numberWithUnsignedLong:`、`-willChangeValueForKey:` / `-didChangeValueForKey:`（KVO 空实现）、
  `+distantPast`、`-timeIntervalSinceReferenceDate`（新增 `dates` 表）、
  `-addObserverForName:object:queue:usingBlock:`、`-initWithLocaleIdentifier:`、
  `+timeZoneForSecondsFromGMT:`、`-applicationState`（0 = active）、
  `-stringByTrimmingCharactersInSet:`、`+bundleForClass:`、NSUserDefaults `-valueForKey:`。
- 会话拦截：`-bundleIdentifier`、`-executablePath`（读 Info.plist，新增 `bundle_info_string`）、
  `+cancelPreviousPerformRequestsWithTarget:selector:object:`（真的从 `pending_performs` 里剔除）、
  `-URLsForDirectory:inDomains:`（只答 NSDocumentDirectory = 9，其余返回空数组）；
  新增 `alloc_file_url`。
- double 返回值现在写 d0：`doubleValue`、`timeIntervalSinceReferenceDate`、
  `timeIntervalSince1970`、`timeIntervalSinceDate:`、`timeIntervalSinceNow`。

### 15.4 开关：`POMEHLE_ARM64_DEEP_FOUNDATION=1`（默认关）

`objc64::is_deep_foundation_method()`（方法查找过滤 + `ensure_backing`）与会话侧 7 处拦截
共用同一个门。默认行为 = 已验证的启动 / 选图 / 落塔路径。

### 15.5 打开整层后的第一个真实阻塞（已复现）

`POMEHLE_ARM64_DEEP_FOUNDATION=1` 跑标题探针，guest 走得更深，停在 HockeyApp 的崩溃上报 SDK：

```
___assert_rtn -[BITPLCrashReporter setCrashCallbacks:]
  /Users/andreaslinde/Sourcecode/HA/PLCrashReporter/Source/PLCrashReporter.m:810  callbacks->version == 0
```

断言之后不再进入标题页（探针一直跑到被 kill 仍无进展）。
日志：`arm64-deep-foundation-deep-on-2026-12-16.log`。

同时暴露一个结构性缺口：`NSOperationQueue`、`NSDateFormatter`、`UIColor` 在运行时里是
`objc64::stub_class` 建的（镜像里未绑定的 classref），不是会话注册的 HLE 类，
`register_hle_class` 里新加的 arm 对它们不生效。打开开关后的 unrecognized 列表：

- `+mainQueue`（NSOperationQueue，5 次）
- `-setLocale:` / `-setDateFormat:` / `-setTimeZone:`（NSDateFormatter，6 个实例）
- `+colorWithRed:green:blue:alpha:`（UIColor，6 次）
- `+timeZoneForSecondsFromGMT:`（stub NSTimeZone，6 次）、`+UUID`（stub NSUUID，1 次）
- `+stringWithString:`（NSMutableString）、`-localizedInfoDictionary`（NSBundle）、
  `-copy`（NSDate）

### 15.6 顺带修掉的一个真实分发 bug

`install_native` 除了写 `self.native`，还会往类的方法表塞一条 `imp: 0` 的占位 `Method64`。
原生方法被开关过滤掉之后，分发会落到这条占位上，变成「调用地址 0」：

```
Guest -[initWithObjects:forKeys:] at 0x0 failed: ... last fault: read32 at 0x0
```

修复：guest 方法搜索改为 `method.name == selector && method.imp != 0`，
`responds_to_selector` 的方法表扫描同样要求 `imp != 0`，且其 native 表查询尊重 deep 过滤。
（`arm64-deep-foundation-sel_probe12.log` 是修复前的失败，`sel_probe13.log` 是修复后的通过。）

### 15.7 验证（默认行为，2026-12-16）

| 测试 | 结果 |
| --- | --- |
| `arm64_fieldrunners_title_probe` | 通过，97.18 s，`draws=6 gray_contexts=6 form="title_screen"` |
| `arm64_fieldrunners_strict_start_draws_visible_map` | 通过，172.37 s，`green_pixels=58687`，`draws=14 gray_contexts=14` |
| `arm64_fieldrunners_strict_tower_placement` | 通过，344.90 s，`damage_events=189`，`lives 20 → 20` |
| `arm64_fieldrunners_strict_tower_rejection` | 通过，365.01 s，道路落点被拒，`towers=[153, 228] resources=6 spent=4 cost=5` |
| `minimal_arm64_ios11_app_launches_and_handles_touch` | 通过，`main returned 0`，`touchCount after one touch: 1` |
| `cargo test --lib` | 410 passed，0 failed，20 ignored |
| `cargo fmt --check` | 无差异 |

批处理原始输出：`arm64-deep-foundation-regression-batch-2026-12-16.log`。

32 位窗口回归（不设任何 ARM64 环境变量）：

- 同包 ARMv7 Fieldrunners：横屏标题页，PLAY / RESUME / HELP / SCORES / MORE 文字正常
  （`fieldrunners-armv7-window-deep-round-2026-12-16.png`）。
- ARMv6 HoldEm：竖屏菜单，Single Player / Multiplayer / Settings / Statistics / Help 文字正常
  （`holdem-armv6-window-deep-round-2026-12-16.png`）。

### 15.8 复现命令

```sh
export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
export CMAKE_POLICY_VERSION_MINIMUM=3.5
export POMEHLE_ARM64_RUN_DEADLINE=900
export POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app

cargo test --lib                                   # 410 passed
cargo test --lib arm64_fieldrunners_title_probe -- --ignored --nocapture
cargo test --lib arm64_fieldrunners_strict_start_draws_visible_map -- --ignored --nocapture
cargo test --lib arm64_fieldrunners_strict_tower_placement -- --ignored --nocapture
cargo test --lib arm64_fieldrunners_strict_tower_rejection -- --ignored --nocapture
cargo test --lib minimal_arm64_ios11_app_launches_and_handles_touch -- --ignored --nocapture

# 打开实验层（默认关），会停在 PLCrashReporter 断言：
POMEHLE_ARM64_DEEP_FOUNDATION=1 POMEHLE_ARM64_RUN_DEADLINE=300 \
  cargo test --lib arm64_fieldrunners_title_probe -- --ignored --nocapture

# 32 位窗口回归（不设任何 ARM64 环境变量）：
cargo build --bin PomeHLE
target/debug/PomeHLE /tmp/fr_inspect/Payload/Fieldrunners.app   # ARMv7
target/debug/PomeHLE /tmp/th_inspect/Payload/HoldEm.app        # ARMv6
```

### 15.9 下一步

要打开这一层，先解决两件事：

1. PLCrashReporter `setCrashCallbacks:` 的 `callbacks->version` 断言与随后的停滞；
2. 把 `NSOperationQueue` / `NSDateFormatter` / `UIColor` 从 `stub_class` 升级为 HLE 类
   （或加会话拦截），并补上 `+stringWithString:`（NSMutableString）、
   `-localizedInfoDictionary`（NSBundle）、`-copy`（NSDate）——否则这些选择器永远拿不到实现。


## 16. deep foundation 层：从 PLCrashReporter 断言到标题页 / 选图 / 地图

本节记录 `POMEHLE_ARM64_DEEP_FOUNDATION=1`（默认关闭）这条实验路径的下一批通用修复。
默认 ARM64 路径（不设该变量）、双架构包默认 ARMv7、32 位系统版本选择与存档逻辑均未改动。

### 16.1 根因

1. **ObjC 非脆弱 ivar 布局没有滑动**：`BITCrashManager` 的父类 `BITHockeyBaseManager` 在镜像里
   编译时大小是 72，访客父类被 HLE 实现替换后运行时布局不同，`BITCrashManager._crashCallBacks`
   的静态偏移 56 与父类 `_appIdentifier`(56) 重叠，`setCrashCallbacks:` 读到被覆盖的
   `callbacks->version`，触发 PLCrashReporter 断言 `callbacks->version == 0`。
2. **libclosure 块捕获的 `__block` 栈单元悬空**：`copy_block` 只做了 raw memcpy，没有执行
   descriptor 的 copy helper，也没有 `_Block_object_assign`；排到后台的 block 在调用者栈帧
   结束后仍指向已失效的 `__block` 栈转发单元，在 Flurry 的 dispatch_sync 块里读到 0x28 崩溃。
3. **weak 运行时语义错误**：`_objc_copyWeak` 把 `from` 槽地址当对象写入，且缺少
   `_objc_initWeak` / `_objc_storeWeak` / `_objc_loadWeakRetained`，导致弱引用对象读回 0。
4. **导出数据符号被绑成 trampoline**：`_NSLocaleIdentifier` 等 Foundation 常量在 dyld 绑定阶段
   没有数据符号槽，被写成了 HLE trampoline 地址；guest 执行 `ldr x2, [x8]` 后把
   `svc; ret` 的 8 字节指令 (`0xd65f03c0d4001481`) 当成字符串对象，随后报
   `ObjC read at 0xd65f03c0d4001481 is unmapped`。
5. **deep 层仍缺一批选择器与类**：`NSUUID` / `NSTimeZone` / `UIColor` / `NSOperationQueue` /
   `NSDateFormatter` / `NSMutableString` / `NSJSONSerialization` 以及 HockeyApp/Flurry 初始化
   路径用到的 Foundation/UIKit API 未注册或返回了错误类型。

### 16.2 修复（全部在共享的 ARM64 运行时层，无包名 / Bundle ID 特判）

- `src/objc64.rs`
  - `realize_class_layout` / `realize_one_class`：在 `refresh_superclasses` 之后按 libobjc
    `moveIvars` 语义滑动访客子类的 ivar 偏移；只滑动访客父类，跳过 HLE/stub 父类。
  - `prepare_deep_data_symbols` 与 `data_symbols`：仅在 deep 层为 Foundation/UIKit/Security
    字符串常量分配真实 Guest 字符串对象与 8 字节指针槽，`resolve_symbol` 返回槽地址，guest
    解引用得到字符串对象而不是 trampoline 代码字节。
  - 新增/补齐选择器与类：`NSBundle` `localizedInfoDictionary` / `preferredLocalizations`、
    `NSFileManager` `contentsOfDirectoryAtPath:error:` /
    `contentsOfDirectoryAtURL:includingPropertiesForKeys:options:error:`、
    `NSLocale` `objectForKey:`、`NSDate` `copy`、`NSDateFormatter` `stringFromDate:`、
    `NSThread` `currentThread` / `threadDictionary`、`NSJSONSerialization`
    `isValidJSONObject:` / `dataWithJSONObject:options:error:`、`NSString`
    `insertString:atIndex:` / `stringByStandardizingPath` / `initWithData:encoding:`、
    `NSMutableDictionary` `addEntriesFromDictionary:` / `setValuesForKeysWithDictionary:` /
    `copy`、`NSMutableString`、`NSArray` `objectAtIndexedSubscript:` / `arrayWithArray:` /
    `arrayWithObjects:count:` / `enumerateObjectsUsingBlock:`、NSObject KVO
    `addObserver:forKeyPath:options:context:` 等空实现。
  - deep 层下 `NSKeyedUnarchiver` 在没有真实存档写入时返回 nil，避免把字典当成已归档的
    `NSData` 交给调用方。
- `src/arm64_session.rs`
  - `copy_block` 读取 block flags：全局块直接返回；堆拷贝带 `HAS_COPY_DISPOSE` 时调用
    descriptor 的 copy helper。`block_object_assign` 按 libclosure 语义处理 BYREF（arm64
    extended byref：flags/refcount@0x10、size@0x14、keep/destroy、value@0x28）、BLOCK、OBJECT，
    将 `__block` 栈单元复制到 heap 并更新 forwarding 指针。
  - `dispatch_svc` 增加 `__Block_object_assign` 调用与 `__Block_object_dispose` no-op；
    修正 `_objc_copyWeak` 槽到槽语义并补 `_objc_initWeak` / `_objc_storeWeak` /
    `_objc_loadWeakRetained`。
  - `-rangeOfString:` 按 UTF-16 code unit 返回 `NSRange`（x0=location，x1=length）。
  - deep 层额外注册上述类；`POMEHLE_ARM64_MSG_TRACE=1` 保留为逐条消息诊断开关（默认关闭）。

### 16.3 验证（2026-12-16，均为实际运行结果）

| 测试 | 结果 |
| --- | --- |
| deep-ON `arm64_fieldrunners_title_probe` | 通过，84.17 s，`title_screen -> map_selection`，`unrecognized=[]` |
| deep-ON `arm64_fieldrunners_strict_start_draws_visible_map` | 通过，170.73 s，`green_pixels=58687`，`draws=14`，`unrecognized=[]` |
| 默认（deep-off）`arm64_fieldrunners_title_probe` | 通过，83.35 s，`map_selection` |
| 默认（deep-off）`arm64_fieldrunners_strict_start_draws_visible_map` | 通过，170.69 s，`green_pixels=58687`，`draws=14` |
| `minimal_arm64_ios11_app_launches_and_handles_touch` | 通过，0.17 s，`main returned 0`，`touchCount after one touch: 1` |
| `cargo test --lib` | 412 passed，0 failed，20 ignored |
| `rustfmt --edition 2021 --check src/objc64.rs src/arm64_session.rs` | 无差异 |

证据日志（`dev-docs/arm64-evidence/`）：

- `arm64-deep-foundation-fix7-title-2026-12-16.log`
- `arm64-deep-foundation-fix7-strict-map-2026-12-16.log`
- `arm64-deep-foundation-fix7-default-title-2026-12-16.log`
- `arm64-deep-foundation-fix7-default-map-2026-12-16.log`
- `arm64-deep-foundation-fix7-minimal-app-2026-12-16.log`
- `arm64-deep-foundation-fix7-unit-after-fmt-2026-12-16.log`

未验证（明确保留）：

- deep-ON 的落塔 / 非法落点严格回归与真实 macOS 窗口触摸尚未在本轮重跑；
- 上述验证只覆盖 Fieldrunners 1.8.180368 的 ARM64 启动 / 标题 / 选图 / 地图阶段，
  不代表通用 iOS 11 兼容，也不代表完整可玩；
- Android、chained fixups、arm64e、GLES 全量重写均不在本轮范围；未提交、未推送。

### 16.4 复现命令

```sh
export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
export CMAKE_POLICY_VERSION_MINIMUM=3.5
export POMEHLE_ARM64_RUN_DEADLINE=900
export POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app

# deep foundation 层（默认关闭）
POMEHLE_ARM64_DEEP_FOUNDATION=1 cargo test --lib arm64_fieldrunners_title_probe -- --ignored --nocapture
POMEHLE_ARM64_DEEP_FOUNDATION=1 cargo test --lib arm64_fieldrunners_strict_start_draws_visible_map -- --ignored --nocapture

# 默认（deep-off）回归
cargo test --lib arm64_fieldrunners_title_probe -- --ignored --nocapture
cargo test --lib arm64_fieldrunners_strict_start_draws_visible_map -- --ignored --nocapture

# 单元测试与最小 ARM64 App
cargo test --lib
POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib minimal_arm64_ios11_app_launches_and_handles_touch -- --ignored --nocapture
```


## 17. 2026-12-16 deep foundation 对照：Fieldrunners 首局玩法与回归

本轮固定同一 Fieldrunners 1.8.180368 双架构包，验证
`POMEHLE_ARM64_DEEP_FOUNDATION=1` 与默认 deep-off 的对照，并在真实 macOS 横屏窗口里
用系统鼠标完成首局落塔、非法落点、第一波推进与 `wave 0 → 1`。保留已有未提交改动，
不改包内容、ARM64 实验默认关闭、双架构包默认 ARMv7、32 位版本选择与真实存档逻辑；
未提交、未推送。

### 17.1 构建标识、固定包与开关

- 仓库 `/Users/wesley/Documents/PomeHLE`，分支 `trunk`，HEAD
  `ca1a279afecb730c806bbfc1f7aff510857d1bef`（`ca1a279a`）。
- 本轮命令日志记录的 working tree diff SHA-256：
  `43f7ad19ebca6d8c2c3eee48d6dc2d4bdcb658155015afcdee80074870183630`
  （随后只追加 §17 与兼容性文档，不再改运行时代码或二进制）。
- 最终主程序 `target/debug/PomeHLE` SHA-256：
  `f8ce2497152a0c91068b403462bb19ef0de38dfef8634bad54b1267e4159da66`。
- 最终测试二进制 `target/debug/deps/PomeHLE-c0b0ce2013f1931f` SHA-256：
  `90e12eab45a501ea562c298a2676f2dd23d00e98e3fa30b7fbf81ef009895452`。
- 运行时源文件 SHA-256：
  `src/arm64_session.rs` `64bbafe687ba947d9cf9e88fcef2c1f03e8410da725e4afff0e2bb522f0de48a`，
  `src/arm64_window.rs` `ad4df9d85c146ef239158d3371c7b261099ffb6cd21ac9b98b4a31175e3b80a1`，
  `src/objc64.rs` `bca000a3cae5f8efaaabfb6a8d6933ed6df6f9e49fb26218cb3722538c3a24ca`。
- 固定包：`/tmp/fr_inspect/Payload/Fieldrunners.app`，`CFBundleIdentifier=com.subatomicstudios.Fieldrunners`，
  `CFBundleShortVersionString=CFBundleVersion=1.8.180368`，`MinimumOSVersion=8.0`，
  横屏 `UIInterfaceOrientationLandscapeRight`；`file` 为
  `Mach-O universal binary with 2 architectures: arm_v7, arm64`。
  真实窗口日志实际选中切片：
  `ARM64 guest: selected arm64 slice offset=0x2c0000 size=0x3323a0`。
- 实际开关值：
  - 严格测试 deep-ON：`POMEHLE_ARM64_DEEP_FOUNDATION=1 POMEHLE_ARM64_EXPERIMENTAL=1`；
  - 严格测试 deep-OFF：`POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_EXPERIMENTAL=1`；
  - 真实窗口 deep-ON：`POMEHLE_ARM64_DEEP_FOUNDATION=1 POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_WINDOW=1`
    另加诊断开关 `COUNTDOWN_TRACE=1 TOUCH_TRACE=1 WINDOW_TRACE=1 GAME_TRACE=1`。
- 隔离存档：由同一个空干净基线 `/tmp/fr-arm64-deep-baseline-clean`（0 项）分别复制：
  `/tmp/fr-arm64-deep-on-placement-docs`、`/tmp/fr-arm64-deep-off-placement-docs`、
  `/tmp/fr-arm64-deep-on-rejection-docs`、`/tmp/fr-arm64-deep-off-rejection-docs`，
  各自运行前 0 项；窗口用 `/tmp/fr-arm64-deep-on-window-docs`，同样来自该基线（0 项）。

### 17.2 本轮代码改动（仅诊断与测试隔离，无玩法特判）

- `src/arm64_session.rs`：
  - `boot_app()` 输出实际选中的 ARM64 切片日志；测试 helper 支持
    `POMEHLE_ARM64_TEST_DOCUMENTS`，让 deep-on/deep-off 严格测试各自使用一份从干净基线
    复制的隔离存档，不删除、不共享。
  - `debug_hud_state()` 增加只读采样：map 的 state/countdown/wave，`_player._resources`，
    `_towerList count`，`_enemyList count`，`_projectileList` 计数与首个敌人 `_health`；
    全部是只读 getter/当前已知 ivar，不写 guest 内存、不调用建塔或波次函数。
- `src/arm64_window.rs`：在 `POMEHLE_ARM64_WINDOW_TRACE=1` 且
  `POMEHLE_ARM64_GAME_TRACE=1` 时，每 5 帧输出一次 `[arm64-game]` 只读快照；默认关闭，
  不使用 `render_one_frame()`、不强制 `updateView`、不切 form。
- 未发现 deep-ON 与 deep-OFF 的玩法差异，因此本轮没有改运行时语义、没有包名/Bundle ID
  特判，也没有强化格子判定或跳时钟。

### 17.3 deep-on / deep-off 严格对照（同一测试二进制）

四个严格测试使用同一最终测试二进制（SHA-256 见 17.1），各自使用干净基线副本：

| 测试 | deep-ON | deep-OFF | 结果 |
| --- | --- | --- | --- |
| `arm64_fieldrunners_strict_tower_placement` | 通过，479.03 s | 通过，477.45 s | 两边均为 `placed tile (3, 6) at view (53.33, 138.67): towers=[153] resources 15 -> 10 (cost 5)`；`damage_events=189`，`lives 20 -> 20` |
| `arm64_fieldrunners_strict_tower_rejection` | 通过，450.43 s | 通过，450.02 s | 两边均为 `reject occupied tile (3, 6) ... valid=0 towers=[153] resources=10`；道路结果 `refused=None towers=[153, 228] resources=6 spent=4 cost=5 (offered 57 road tiles)` |

两边放置测试的 `_projectileList` 诊断计数同样为 0（`projectiles_seen=false`，这是既有
观测盲点）；严格测试和窗口验收中的“开火”证据来自敌人生命下降与击杀，而不是 projectile
计数。结论：**未发现只在 `POMEHLE_ARM64_DEEP_FOUNDATION=1` 出现的首局玩法回归**。

### 17.4 deep-ON 真实 macOS 横屏窗口 + 系统鼠标

窗口配置：`POMEHLE_ARM64_DEEP_FOUNDATION=1 POMEHLE_ARM64_EXPERIMENTAL=1
POMEHLE_ARM64_WINDOW=1`，隔离存档 `/tmp/fr-arm64-deep-on-window-docs`；窗口 bounds
`495,286 480x352`（480x320 guest + 标题栏），用 `/tmp/winctl` 的 CGEvent 真鼠标事件按
480x320 坐标换算。

| 步骤 | 真实结果 |
| --- | --- |
| 冷启动 | 窗口 title `PomeHLE ARM64 (experimental)`；日志选中 `arm64 slice offset=0x2c0000 size=0x3323a0`；frame=0 计时器：`heartBeat interval=1.0 repeats=true`、`updateView interval=0.007143 repeats=true`；推广弹窗 CANCEL(126,265) 后标题页正常（`fieldrunners-arm64-deep-on-title-2026-12-16.png`） |
| PLAY(45,295) → Grasslands(110,112) | 经 `MapSelectionForm` 到 `map_configuration`，地图选择 UI 正常；`fieldrunners-arm64-deep-on-map-config-2026-12-16.png` |
| START(245,275) | 等待到 `state=1 countdown=10.0000`（没有把第一条 `state=0` 的 countdown 当日志加载完成）；截图 HUD 可见、金币 15、生命 20、提示 `Touch the screen to begin play`（`fieldrunners-arm64-deep-on-map-ready-2026-12-16.png`） |
| 点 (240,160) 解暂停 | `[arm64-game]` 出现 `state=2 countdown=9.8857 resources=15 towers=0` |
| 系统鼠标拖 $5 塔：`291,288 → 53.33,138.67`（24 步，hold 500 ms） | `[touch] touchesEnded ... GameHudForm ... valid=1`；前后快照 `resources=15 towers=0` → `resources=10 towers=1`；松手数秒后仍 `resources=10 towers=1`（窗口金币显示 10；`fieldrunners-arm64-deep-on-tower-placed-2026-12-16.png`） |
| 再拖同一格 | `[touch] touchesEnded ... valid=0`；快照保持 `resources=10 towers=1`（未扣钱、未新增塔；`fieldrunners-arm64-deep-on-rejected-2026-12-16.png`） |
| 自行推进第一波 | countdown 归零后 `wave=0`；frame1330 enemy health `32.600` → frame1335 `26.600` → frame1340 `20.600` → frame1345 `14.600` → frame1350 `8.600` → frame1355 `2.600` → frame1360 `-1.000`，同时 `resources 10 → 11`；后续 frame1600 `wave=1 resources=12`。截图 `fieldrunners-arm64-deep-on-wave0-2026-12-16.png`（Round 1）、`fieldrunners-arm64-deep-on-wave1-2026-12-16.png`（Round 2） |

窗口日志：`dev-docs/arm64-evidence/arm64-s17-deep-on-window-2026-12-16.log`。
证据截图均在 `dev-docs/arm64-evidence/`，前缀 `fieldrunners-arm64-deep-on-*-2026-12-16.png`。

说明：窗口里敌人 sprite 周围可见黑色矩形底块，与既有证据图
`fieldrunners-arm64-tower-placed-2026-12-15.png` 一致（既有渲染/透明问题，不是本轮 deep
开关差异；本轮未改 GLES）。`_projectileList` 诊断计数在窗口同样为 0；塔开火/伤害由敌人
health 持续下降、击杀奖励和 `wave 0 → 1` 佐证。

### 17.5 回归

| 回归 | 结果 | 证据 |
| --- | --- | --- |
| 最小 iOS 11 ARM64 App 启动 + 一次触摸 | 通过，0.28 s，`main returned 0`，`touchCount after one touch: 1` | `arm64-s17-minimal-app-2026-12-16.log` |
| 同包默认 ARMv7 Fieldrunners | 不设 ARM64 环境变量，日志 `Loading armv7 slice for "Fieldrunners"`；真实窗口标题页 PLAY/RESUME/HELP/SCORES/MORE 文字正常 | `arm64-s17-default-armv7-fieldrunners-2026-12-16.log`、`fieldrunners-armv7-window-s17-2026-12-16.png` |
| ARMv6 HoldEm | 不设 ARM64 环境变量，日志 `Loading armv6 slice for "HoldEm"`；真实窗口竖屏菜单正常 | `arm64-s17-default-armv6-holdem-2026-12-16.log`、`holdem-armv6-window-s17-2026-12-16.png` |
| `cargo test --lib` | 412 passed，0 failed，20 ignored | `arm64-s17-cargo-test-lib-2026-12-16.log` |
| `rustfmt --edition 2021 --check src/arm64_session.rs src/arm64_window.rs` | 无差异 | 终端输出 `FMT_OK` |

### 17.6 可选第二款纯 ARM64 App：首次失败（未修）

现成候选：`/Users/wesley/Downloads/Reynard(1).ipa`，解压到
`/tmp/reynard_arm64_app/Payload/Reynard.app`；`CFBundleIdentifier=com.minh-ton.Reynard`，
版本 `0.22.1`（build `2222a37`），`MinimumOSVersion=13.0`，主程序 `Mach-O 64-bit executable arm64`
thin 切片（7,121,720 字节，`LC_BUILD_VERSION minos 13.0 sdk 26.5`，链接 XUL / GeckoView 等）。
用默认 deep-OFF 的同一实验窗口路径启动（`POMEHLE_ARM64_EXPERIMENTAL=1
POMEHLE_ARM64_WINDOW=1 POMEHLE_ARM64_DEEP_FOUNDATION=0`，隔离文档目录
`/tmp/reynard_arm64_docs`）：

- 第一个失败点：ObjC 类扫描记录 241 次 `Skipping ObjC class at ...: ObjC read at 0x10064 is unmapped`，
  随后在任何窗口/首屏出现前 guest 崩溃：
  `Guest execution halted at 0x500000e84 ... Error(MemoryError); insn at pc 0xd4000b61; last fault: read64 at 0x40`，
  最近 host calls 含 `_$s10Foundation3URLVMa`、`_objc_release`、`_SecTaskCreateFromSelf`、
  `_swift_once` 等；没有可交互首屏，也没有完成点击。
- 日志：`dev-docs/arm64-evidence/arm64-s17-second-app-reynard-2026-12-16.log`。
- 未据此铺开新框架或修改运行时；第二款 App 验证记为未通过（首次失败已记录）。

### 17.7 未验证与边界

- 只验证 Fieldrunners 1.8.180368 的 ARM64 首局玩法、第一波和回归；不代表通用 iOS 11
  兼容，也不宣称完整可玩或长期稳定。
- deep foundation 层默认关闭、双架构包默认 ARMv7、32 位版本选择规则均未改；未修改真实
  存档或包内容；Android、chained fixups、arm64e、GLES 全量重写未涉及；未提交、未推送。
- 第二款纯 ARM64 App（Reynard）停在冷启动 ObjC/Swift 运行前，未到首屏；未做修复。

### 17.8 复现命令

```sh
export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
export CMAKE_POLICY_VERSION_MINIMUM=3.5
export POMEHLE_ARM64_RUN_DEADLINE=900
export POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app

# 同一空基线复制四份隔离存档
for d in /tmp/fr-arm64-deep-on-placement-docs /tmp/fr-arm64-deep-off-placement-docs \
         /tmp/fr-arm64-deep-on-rejection-docs /tmp/fr-arm64-deep-off-rejection-docs; do
  rm -rf "$d"; cp -R /tmp/fr-arm64-deep-baseline-clean "$d"
done

# deep-ON / deep-OFF 对照（同一测试二进制）
POMEHLE_ARM64_DEEP_FOUNDATION=1 POMEHLE_ARM64_EXPERIMENTAL=1 \
POMEHLE_ARM64_TEST_DOCUMENTS=/tmp/fr-arm64-deep-on-placement-docs \
  cargo test --lib arm64_fieldrunners_strict_tower_placement -- --ignored --nocapture
POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_EXPERIMENTAL=1 \
POMEHLE_ARM64_TEST_DOCUMENTS=/tmp/fr-arm64-deep-off-placement-docs \
  cargo test --lib arm64_fieldrunners_strict_tower_placement -- --ignored --nocapture
POMEHLE_ARM64_DEEP_FOUNDATION=1 POMEHLE_ARM64_EXPERIMENTAL=1 \
POMEHLE_ARM64_TEST_DOCUMENTS=/tmp/fr-arm64-deep-on-rejection-docs \
  cargo test --lib arm64_fieldrunners_strict_tower_rejection -- --ignored --nocapture
POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_EXPERIMENTAL=1 \
POMEHLE_ARM64_TEST_DOCUMENTS=/tmp/fr-arm64-deep-off-rejection-docs \
  cargo test --lib arm64_fieldrunners_strict_tower_rejection -- --ignored --nocapture

# 真实 macOS 横屏窗口（系统鼠标脚本 /tmp/winctl；隔离存档同样从空基线复制）
cargo build --bin PomeHLE
rm -rf /tmp/fr-arm64-deep-on-window-docs && cp -R /tmp/fr-arm64-deep-baseline-clean /tmp/fr-arm64-deep-on-window-docs
POMEHLE_ARM64_DEEP_FOUNDATION=1 POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_WINDOW=1 \
POMEHLE_ARM64_COUNTDOWN_TRACE=1 POMEHLE_ARM64_TOUCH_TRACE=1 \
POMEHLE_ARM64_WINDOW_TRACE=1 POMEHLE_ARM64_GAME_TRACE=1 \
POMEHLE_ARM64_DOCUMENTS=/tmp/fr-arm64-deep-on-window-docs \
POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app \
  target/debug/PomeHLE /tmp/fr_inspect/Payload/Fieldrunners.app \
  > dev-docs/arm64-evidence/arm64-s17-deep-on-window-2026-12-16.log 2>&1 &
# 窗口出现后：
/tmp/winctl PomeHLE click 126 265          # 仅当出现推广弹窗
/tmp/winctl PomeHLE click 45 295           # PLAY
/tmp/winctl PomeHLE click 110 112          # Grasslands
/tmp/winctl PomeHLE click 245 275          # START
# 等日志出现 state=1 countdown=10.0000 后再点：
/tmp/winctl PomeHLE click 240 160          # 解暂停
/tmp/winctl PomeHLE drag 291 288 53.33 138.67 24 500  # $5 塔 -> tile (3,6)
/tmp/winctl PomeHLE drag 291 288 53.33 138.67 24 500  # 再拖同格，应 valid=0

# 回归
POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib minimal_arm64_ios11_app_launches_and_handles_touch -- --ignored --nocapture
cargo test --lib
target/debug/PomeHLE /tmp/fr_inspect/Payload/Fieldrunners.app   # 默认 ARMv7
target/debug/PomeHLE /tmp/th_inspect/Payload/HoldEm.app        # 默认 ARMv6

# 可选第二款 ARM64 App（仅记录首次失败，不修）
rm -rf /tmp/reynard_arm64_app /tmp/reynard_arm64_docs && mkdir -p /tmp/reynard_arm64_app /tmp/reynard_arm64_docs
unzip -q "/Users/wesley/Downloads/Reynard(1).ipa" -d /tmp/reynard_arm64_app
POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_WINDOW=1 \
POMEHLE_ARM64_DOCUMENTS=/tmp/reynard_arm64_docs \
POMEHLE_ARM64_APP_BUNDLE=/tmp/reynard_arm64_app/Payload/Reynard.app \
  target/debug/PomeHLE /tmp/reynard_arm64_app/Payload/Reynard.app
```


## 18. 2026-12-16 Terraria 4.4.14（纯 ARM64）实验窗口首次启动

用户提供的 64 位游戏包已移至 `PomeHLE_apps/Terraria_v4.4.14_arm64.ipa`，解压到 `/tmp/terraria_arm64_app/Payload/Terraria.app`：

- `CFBundleDisplayName=Terraria`，`CFBundleIdentifier=com.505games.terraria`，
  `CFBundleShortVersionString=4.4.14`，`CFBundleVersion=101081`，`MinimumOSVersion=11.0`，
  横屏 LandscapeRight/Left，`UIRequiredDeviceCapabilities=arm64, metal, gamekit`，
  `UIDeviceFamily=iPhone, iPad`，带 `From DumpDecrypter=true` 标记。
- 主程序 `Terraria` 为 **thin arm64**，仅 70,704 字节；它只是 Unity launcher，本身没有
  `__objc_classlist`，链接 `NSBundle`、`objc_msgSend` 等，负责加载
  `Frameworks/UnityFramework.framework` 并调用 `runUIApplicationMainWithArgc:argv:`。
  内嵌 `UnityFramework`（43 MB）和 `PlayFabParty` 均为 thin arm64。
- 运行环境：`POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_EXPERIMENTAL=1
  POMEHLE_ARM64_WINDOW=1`，隔离目录 `/tmp/terraria_arm64_docs`，同一实验窗口路径。

### 18.1 首次失败与最小通用修复

首次运行在窗口出现前退出（exit 1）：

```text
PomeHLE::arm64_session: ARM64 guest: using thin image (70704 bytes)
Error: "Image has no __objc_classlist section"
```

根因：`Objc64Runtime::load_image()` 把缺少 `__objc_classlist` 当成错误；但合法的纯 C/ObjC
启动器或类放在内嵌 framework 的 App 可以没有任何 Objective-C 类。已做最小通用修复：
缺少该 section 时记录日志并按 0 个类返回，保留 section 存在但大小非 8 字节倍数的错误；
新增单元测试 `objc64::tests::image_without_objc_classlist_loads_zero_classes`。无包名/Bundle ID
特判。修复后主程序 `target/debug/PomeHLE` SHA-256：
`96f8383b84cfe32491a709a2b0bbb8dcbc42fe0bb39da9fed82a5763349bb795`。

### 18.2 修复后的首个阻塞点

重新运行后（`arm64-s18-terraria-after-classlist-fix-2026-12-16.log`）：

```text
PomeHLE::objc64: ObjC64 image "TestApp" has no __objc_classlist section; loading 0 classes
PomeHLE::objc64: objc_msgSend: unrecognized selector -isLoaded on ... (NSBundle)
PomeHLE::objc64: objc_msgSend: unrecognized selector -load on ... (NSBundle)
PomeHLE::objc64: objc_msgSend: unrecognized selector -principalClass on ... (NSBundle)
PomeHLE::gles: Creating an OpenGL ES 1.1 context ... Success
PomeHLE::window: Driver info: OpenGL 2.1 Metal - 91.7 / Apple / Apple M4
```

进程保持运行并创建 480x352 的 `PomeHLE ARM64 (experimental)` 窗口，但画面为纯黑
（`terraria-arm64-window-black-2026-12-16.png`）：因为主程序是 Unity launcher，而当前
`arm64_session` 只加载主 Mach-O，没有实现 `.app/Frameworks` 内嵌 Mach-O/framework 的加载、
`NSBundle -isLoaded/-load/-principalClass` 及 `UnityFramework` 的 ObjC/符号绑定；因此
`runUIApplicationMainWithArgc:argv:` 没有进入，Unity 的 UI/渲染/触摸均未启动。该阻塞点属于
内嵌 framework 加载，不是本轮小修复范围，未铺开新框架。

### 18.3 结果与边界

- Terraria 4.4.14 本轮验证：**未到可交互首屏，未完成点击，未通过**；记录首个阻塞点为
  内嵌 `UnityFramework`/NSBundle 加载缺失。
- 最小通用修复后 `cargo test --lib`：413 passed，0 failed，20 ignored；
  `rustfmt --check src/objc64.rs` 无差异。
- 证据：`dev-docs/arm64-evidence/arm64-s18-terraria-before-classlist-fix-2026-12-16.log`、
  `arm64-s18-terraria-after-classlist-fix-2026-12-16.log`、
  `terraria-arm64-window-black-2026-12-16.png`。
- 未改包内容、未提交、未推送；ARM64 实验默认关闭、双架构包默认 ARMv7 不变。


## 19. 2026-12-16 最小 ARM64 内嵌 framework 加载链路：Tiny.framework 通过，Terraria 停在 PlayFabParty 初始化

本轮在保留既有未提交改动、不提交不推送的前提下，实现并实测了最小多镜像
framework 加载链路。**结论分开看：自制 `Tiny.framework` 测试 App 通过；
Terraria 4.4.14（build 101081）仍未通过，停在依赖 `PlayFabParty` 的 C++ 运行时
初始化，未进入 Unity / `runUIApplicationMainWithArgc:argv:`。**

### 19.1 基线、构建标识与开关

- 仓库：`/Users/wesley/Documents/PomeHLE`，分支 `trunk`，HEAD `ca1a279afecb730c806bbfc1f7aff510857d1bef`；
  保留原有未提交改动（`src/arm64_session.rs`、`src/arm64_window.rs`、`src/objc64.rs`、
  `src/mach_o64.rs`、`src/dyld64.rs`、`dev-docs/arm64.md`、`dev-docs/game-compatibility.md`），
  未提交、未推送。
- 最终构建：`target/debug/PomeHLE` SHA-256
  `210e2063ab537fd376921ceda0cb57b915f53e67ad579f33a9cda7c41f8b2ab7`。
- 测试 App：`tests/arm64_framework_app/build/FrameworkTestApp.app/FrameworkTestApp`
  SHA-256 `077e198fa7d108dcd2ebded527ed54f09bb1bd681cfbef4f3fa0660ce3e96b7a`；
  内嵌 `Tiny.framework/Tiny` SHA-256
  `d30dd63ef1e1b470a0b8ee86073b24dffacb0181d42ead1496bef4bde5c23339`。
- `POMEHLE_ARM64_EXPERIMENTAL` 与 `POMEHLE_ARM64_DEEP_FOUNDATION` 默认关闭不变；
  双架构包默认仍选 ARMv7，未改 32 位版本选择；未改 Fieldrunners/Terraria 原包和真实存档。
- 构建环境：
  `export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"`；
  `CMAKE_POLICY_VERSION_MINIMUM=3.5`（沿用）。
- 格式检查：`rustfmt --edition 2021 --check src/arm64_session.rs src/objc64.rs src/mach_o64.rs src/dyld64.rs`
  通过；未动并行会话的 `src/frameworks/audio_toolbox/audio_queue.rs`，未做全局 `cargo fmt`。

### 19.2 本轮实现（通用路径，无包名/Bundle ID 特判）

- `src/mach_o64.rs`：`LoadedImage64` 增加 `filetype`；dylib/bundle（filetype 6/8）
  允许没有 `LC_MAIN`/`LC_UNIXTHREAD` entry；新增 `preferred_arm64_text_vmaddr()` 供独立
  slide 计算。
- `src/dyld64.rs`：把绑定拆为 `rebase_image()`（仅 slide 本地指针）与
  `bind_symbols()`（仅 bind/lazy/weak），`bind_image()` 保留为组合。framework 加载按
  “映射 → rebase → ObjC 注册 → bind” 的顺序执行。
- `src/objc64.rs`：新增 `load_image_names()`、`class_method_guest_imp()`、
  `register_bundle_object()`/`bundle_object_path()`；`NSBundle` 的
  `isLoaded`/`load`/`principalClass` 原生 fallback 返回 0，由 session 拦截执行真实逻辑；
  `__objc_empty_cache`/`__objc_empty_vtable` 解析为零初始化数据槽，不再被误报为缺失符号。
- `src/arm64_session.rs`：
  - `Arm64Session` 增加按镜像的 `GuestImageRecord`（路径、可执行路径、类型、是否映射、
    加载地址、slide、ObjC 类数/类名、绑定统计、首个未解析符号、模块初始化器数、
    `+load` 数、`load_calls`、错误）与 `loaded_frameworks`/`failed_frameworks` 状态。
  - 新增多镜像装载：读取 framework `Info.plist`、选择 arm64 slice、独立映射/slide
    （起始 `0x2_0000_0000`，避开主镜像与 HLE 区域）、递归解析包内 `@rpath`/`@loader_path`/
    `@executable_path` 依赖（系统库交给 HLE 符号层，不支持路径明确报错）、rebase、
    ObjC 类注册、符号绑定、superclass/layout 刷新、`+load` 与 `__mod_init_func` 初始化器。
    重复 `-load` 只累加 `load_calls` 并跳过映射/初始化；失败缓存错误并生成失败镜像记录。
  - `dispatch_ns_bundle()` 接入 `send_starting_at()`，实现 `+bundleWithPath:`（缺失/无
    Info.plist 返回 nil 并打印原因）、`-isLoaded`、`-load`（不支持/损坏的 framework 明确
    返回 NO）、`-principalClass`；并补 `read_framework_info()` 与
    `is_known_arm64_hle_symbol()`（按 `dispatch_svc` 现有 179 个 HLE 符号生成分类）。
  - 未使用宿主 `dlopen`，未写 guest 字段，未调用游戏内部方法。
- 测试 App：新增 `tests/arm64_framework_app/`（`main.m`、`Tiny.m`、`Tiny-Info.plist`、
  `Bad-Info.plist`、`Info.plist`、`build.sh`）。主程序不静态链接 `Tiny.framework`
  （`nm -u FrameworkTestApp | grep Tiny` 为空），完全由 guest 代码通过 `NSBundle` 真实路径
  加载。`Bad.framework` 为合法 Info.plist + 非 Mach-O 可执行文件，用于验证不支持格式。

### 19.3 Tiny.framework 测试 App：通过

构建与运行命令：

```sh
cd /Users/wesley/Documents/PomeHLE
./tests/arm64_framework_app/build.sh
export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
cargo test --lib arm64_embedded_framework_loads_tiny_framework -- --nocapture
```

guest 内实际路径与断言（`FrameworkTestResult` 全局结果由测试读取）：

- `[NSBundle bundleWithPath:.../Frameworks/Tiny.framework]` 返回非 nil；
- `isLoaded` 初始 `NO` → `load` 返回 `YES` → `isLoaded` 变 `YES`；
- `principalClass` 加载前为 nil，加载后返回 framework 真实注册类 `TinyAnswer`
  （地址 `0x200008140`，独立映射基址 `0x200000000`，slide `0x200000000`）；
- `[(id)principal answer] == 4242`，`initializerCount == 1`，`loadCount == 1`；
- 第二次 `load` 仍返回 `YES`，`initializerCount`/`loadCount` 仍为 1，镜像记录只有一条
  `Tiny.framework`，`load_calls == 2`，没有重复映射或重复初始化；
- 缺失路径 `Missing.framework` 的 `bundleWithPath:` 返回 nil；
- `Bad.framework`（非 Mach-O）`load` 返回 `NO`、`isLoaded` 保持 `NO`、`principalClass`
  为 nil，失败镜像记录 `mapped=false`、`error="Could not parse ARM64 Mach-O file"`。
- 主机侧镜像记录：`load_address=0x200000000`，`slide=0x200000000`，`objc_classes=1`，
  `class_names=["TinyAnswer"]`，`bound=5`，`direct=5`，`first_missing=None`，
  `module_initializers=1`，`load_methods=1`，`load_calls=2`。

测试结果：`1 passed; 0 failed`（日志 `arm64-s19-tiny-framework.log`）。

### 19.4 Terraria 4.4.14（build 101081）复测：未通过，首个阻塞在 PlayFabParty 初始化

固定包：`PomeHLE_apps/Terraria_v4.4.14_arm64.ipa`（解压到
`/tmp/terraria_arm64_app/Payload/Terraria.app`）；`CFBundleIdentifier=com.505games.terraria`，
主程序 thin arm64，内嵌 thin arm64 `UnityFramework.framework` 与
`PlayFabParty.framework`。隔离存档目录 `/tmp/terraria_arm64_docs`（运行前清空重建）。
运行命令（deep-off）：

```sh
cd /Users/wesley/Documents/PomeHLE
rm -rf /tmp/terraria_arm64_docs && mkdir -p /tmp/terraria_arm64_docs
POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_WINDOW=1 \
POMEHLE_ARM64_DOCUMENTS=/tmp/terraria_arm64_docs \
POMEHLE_ARM64_APP_BUNDLE=/tmp/terraria_arm64_app/Payload/Terraria.app \
  target/debug/PomeHLE /tmp/terraria_arm64_app/Payload/Terraria.app
```

18 节之前的 NSBundle 未识别问题已打通：日志显示主程序调用
`+bundleWithPath:.../UnityFramework.framework` 成功注册 bundle 对象，`-isLoaded` 初始为
`NO`，随后 `-load` 进入 framework 加载器。`-load` 最终返回 `NO`，`-principalClass` 为 nil。

实际日志关键行（`arm64-s19-terraria-framework.log`）：

```text
[NSBundle] +bundleWithPath: ".../UnityFramework.framework" -> bundle object 0x600001080
[NSBundle] -isLoaded path=".../UnityFramework.framework" receiver=0x600001080 -> NO
[arm64-image] mapped framework path=.../UnityFramework.framework ... load_address=0x200000000 slide=0x200000000 segments=3
[arm64-image] mapped framework path=.../PlayFabParty.framework ... load_address=0x203000000 slide=0x203000000 segments=3
[arm64-image] bound framework path=.../PlayFabParty.framework classes=1 bound=2779 direct=43 unresolved=545 first_missing=Some("__ZNKSt11logic_error4whatEv")
[arm64-image] framework load failed path=.../PlayFabParty.framework: ... module initializer #313 at 0x203298184 failed: Guest execution halted at 0x5000004bc ... Error(MemoryError); insn at pc 0xa9bf7bfd; last fault: write64 at 0x20; last host calls: ["__ZNSt3__112basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEC1ERKS5_ ...", "__Znwm ...", ...]
[arm64-image] failed image record kind=framework path=.../PlayFabParty.framework mapped=true ... objc_classes=1 bound=2779 direct=43 first_missing=Some("__ZNKSt11logic_error4whatEv") module_initializers=0 error=...
[arm64-image] failed image record kind=framework path=.../UnityFramework.framework mapped=true load_address=0x200000000 slide=0x200000000 objc_classes=0 bound=0 direct=0 first_missing=None module_initializers=0 error=...
[NSBundle] -load path=".../UnityFramework.framework" -> NO (...)
[NSBundle] -principalClass path=".../UnityFramework.framework" -> ""@0x0
```

首个确切阻塞：

- **依赖顺序**：`UnityFramework` 的 Mach-O 被映射到 `0x200000000` 后，解析其硬依赖
  `@rpath/PlayFabParty.framework/PlayFabParty`，后者先被映射到 `0x203000000`，进行了
  rebase、ObjC 加载（1 个类）和符号绑定：2779 个符号、43 个直接绑定、**545 个未解析符号**，
  首个未解析符号为 `__ZNKSt11logic_error4whatEv`（`std::logic_error::what() const`）。
- `PlayFabParty` 的 `__mod_init_func` 执行到第 313 个非空初始化器（地址 `0x203298184`）时，
  调用 guest 尚未实现的 C++ stdlib 符号（日志显示 `std::string` 拷贝构造等通过 SVC
  trampoline 返回，随后 guest 在 `0x203294eec` 执行 `write64` 到 `0x20` 触发
  `Error(MemoryError)`）。这不是跳过 stub 的假成功，也不是 Unity 渲染问题。
- 因此 `PlayFabParty` 加载失败被向上传播，`UnityFramework` 的 rebase、ObjC 类注册、
  `+load`、初始化器与 `principalClass` 均未执行（失败记录 `objc_classes=0`、`bound=0`）；
  `NSBundle -principalClass` 返回 nil；Terraria launcher 未进入
  `runUIApplicationMainWithArgc:argv:`。窗口出现 480x352
  `PomeHLE ARM64 (experimental)` 黑窗（`arm64-s19-terraria-window-black.png`），
  黑窗只代表主程序创建了窗口，**不等于 Unity 启动或到达首屏**。未完成首屏交互/点击。
- 结论：Tiny.framework 链路通过；Terraria 本轮未通过。下一阶段的最小缺口是 PlayFabParty
  初始化所需的 C++ 运行时 ABI 符号（545 个未解析符号）或调整依赖加载策略；本轮按要求
  不追 Metal、完整 Unity 渲染，不用 stub 掩盖，也未写死游戏特判。

### 19.5 回归结果

| 项目 | 运行方式 | 结果 |
| --- | --- | --- |
| `cargo test --lib` | 全量库测试（含新 `arm64_embedded_framework_loads_tiny_framework`） | **414 passed / 0 failed / 20 ignored** |
| 最小 ARM64 iOS 11 App | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib minimal_arm64_ios11_app_launches_and_handles_touch -- --ignored --nocapture` | **PASS**，`touchCount after one touch: 1` |
| Fieldrunners ARM64 严格冷启动 → 标题 → 选图 | `POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app POMEHLE_ARM64_TEST_DOCUMENTS=/tmp/fr-arm64-s19-deep-off-docs cargo test --lib arm64_fieldrunners_strict -- --ignored --nocapture --test-threads=1` | `arm64_fieldrunners_strict_cold_start_reaches_map_selection` **通过** |
| Fieldrunners ARM64 严格地图可见 | 同上 | `arm64_fieldrunners_strict_start_draws_visible_map` **通过**：`visible map: form="game_hud" green_pixels=58687 colors=35970`，2 秒后 `green_pixels=58687` |
| Fieldrunners ARM64 严格落塔与第一波 | 同上 | `arm64_fieldrunners_strict_tower_placement` **通过**：落塔 `(3,6)`，`towers=[153]`，`resources 15 -> 10 (cost 5)`，`damage_events=189`，`lives 20 -> 20`，`lowest health -1.0000098` |
| Fieldrunners ARM64 严格拒绝非法落点 | 同上 | `arm64_fieldrunners_strict_tower_rejection` **通过**：同格 `valid=0 towers=[153] resources=10`；道路候选按测试语义（道路宽、允许改道）`refused=None towers=[153,228] resources=6 spent=4 cost=5`，同格拒绝严格成立 |
| 历史诊断测试 `arm64_fieldrunners_strict_interaction_reaches_game_hud` | 同上（随 strict 过滤一并执行） | **FAIL**：`after play: bg="title_screen" popup="map_selection"`；该断言已在 §8.1 标记为过时历史诊断，不作为本轮验收；本轮验收使用 §17/§19 的严格测试 |
| 同包默认 ARMv7 Fieldrunners 真实窗口 | `target/debug/PomeHLE /tmp/fr_inspect/Payload/Fieldrunners.app`（未设 ARM64 env）；8 秒后截图 | **PASS**：日志 `Loading armv7 slice for "Fieldrunners"`，窗口 `495,286 480x352`，标题页截图正常 |
| ARMv6 HoldEm 真实窗口 | `target/debug/PomeHLE /tmp/th_inspect/Payload/HoldEm.app`（未设 ARM64 env）；7 秒后截图 | **PASS**：日志 `Loading armv6 slice for "HoldEm"`，窗口 `575,206 320x512`，菜单截图正常 |
| 格式 | `rustfmt --edition 2021 --check src/arm64_session.rs src/objc64.rs src/mach_o64.rs src/dyld64.rs` | 通过 |

说明：strict 过滤运行耗时 960.74s（4 passed, 1 failed, 0 ignored）。完整日志中
`FAILED` 仅来自 §8.1 已标注过时的 `arm64_fieldrunners_strict_interaction_reaches_game_hud`；
四个验收项 `cold_start_reaches_map_selection`、`start_draws_visible_map`、
`tower_placement`、`tower_rejection` 均为 `ok`。`Fieldrunners` 与 `HoldEm` 真实窗口
使用最终二进制的同一构建，未设置任何 ARM64 实验 env；双架构包仍默认选 ARMv7。

### 19.6 证据归档

- `dev-docs/arm64-evidence/arm64-s19-tiny-framework.log`（Tiny 加载验收日志及镜像记录）
- `dev-docs/arm64-evidence/arm64-s19-cargo-test-lib.log`（414 passed）
- `dev-docs/arm64-evidence/arm64-s19-minimal-app.log`（最小 App 启动 + 一次触摸）
- `dev-docs/arm64-evidence/arm64-s19-fieldrunners-strict-deep-off.log`（严格进图/落塔/拒绝 + 历史诊断失败）
- `dev-docs/arm64-evidence/arm64-s19-terraria-framework.log`（Terraria deep-off 复测）
- `dev-docs/arm64-evidence/arm64-s19-terraria-window-black.png`（Terraria 黑窗）
- `dev-docs/arm64-evidence/arm64-s19-fieldrunners-armv7-window.log` / `.png`
- `dev-docs/arm64-evidence/arm64-s19-holdem-armv6-window.log` / `.png`
- 测试源码：`tests/arm64_framework_app/`；构建命令 `./tests/arm64_framework_app/build.sh`。

## 20. 2026-12-16 PlayFabParty 第 313 个初始化器：libc++ std::string ARM64 ABI 修复，推进到 #318

本轮以 §19 为基线，只修复 PlayFabParty 初始化器 #313 实际调用链上的 ARM64 ABI
缺口。**结论分开看：自制同 ABI C++ 测试通过；#313 已正常返回、旧的 `write64 at 0x20`
故障消失，PlayFabParty 继续执行并停在 #318 的 `___cxa_guard_acquire`；Terraria 仍未进入
Unity / `runUIApplicationMainWithArgc:argv:`，窗口仍是黑窗。** 本轮没有顺手实现
`___cxa_guard_acquire`/`___cxa_guard_release`/`___cxa_guard_abort`，也没有扩展 Swift 或 Metal。

### 20.1 基线、构建标识与开关

- 仓库：`/Users/wesley/Documents/PomeHLE`，分支 `trunk`，HEAD
  `ca1a279afecb730c806bbfc1f7aff510857d1bef`；保留全部既有未提交改动
  （`src/arm64_session.rs`、`src/arm64_window.rs`、`src/objc64.rs`、`src/mach_o64.rs`、
  `src/dyld64.rs`、`dev-docs/arm64.md`、`dev-docs/game-compatibility.md`），
  新增未提交 `tests/arm64_cpp_string_app/`（含构建产物）。未提交、未推送。
- 最终构建 `target/debug/PomeHLE` SHA-256
  `4fb16f62f19f481a863c69ad1db4940b6750684a378f9c7b8a00c7f7ad1570a5`。
- 自制 C++ guest 测试 App
  `tests/arm64_cpp_string_app/build/StringTestApp.app/StringTestApp` SHA-256
  `d3158fc49b1ffca49a325c67493d0d3127271419194979066274a2a28f76fa82`。
- 回归测试 App：`FrameworkTestApp` SHA-256
  `077e198fa7d108dcd2ebded527ed54f09bb1bd681cfbef4f3fa0660ce3e96b7a`，内嵌
  `Tiny.framework/Tiny` SHA-256
  `d30dd63ef1e1b470a0b8ee86073b24dffacb0181d42ead1496bef4bde5c23339`；最小 ARM64
  App `TestApp` SHA-256
  `c83f6752056e03b40022fcd43a7de537f620c13da55d8cf54b6110f2de1ffc69`。
- 构建环境沿用：
  `export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"`，
  `CMAKE_POLICY_VERSION_MINIMUM=3.5`。
- 开关实际值：
  - Terraria 复测/真实窗口：`POMEHLE_ARM64_EXPERIMENTAL=1`、
    `POMEHLE_ARM64_DEEP_FOUNDATION=0`、`POMEHLE_ARM64_WINDOW=1`；
    trace 运行另设 `POMEHLE_ARM64_CPP_TRACE=1`，未知符号统计运行另设
    `POMEHLE_ARM64_UNKNOWN_TRACE=1`；最终干净日志不设 trace。
  - Fieldrunners 严格回归：`POMEHLE_ARM64_EXPERIMENTAL=1`、
    `POMEHLE_ARM64_DEEP_FOUNDATION=0`；不设 `POMEHLE_ARM64_WINDOW`。
  - 32 位真实窗口回归：不设任何 `POMEHLE_ARM64_*` 环境变量。
  - `POMEHLE_ARM64_EXPERIMENTAL` 与 `POMEHLE_ARM64_DEEP_FOUNDATION` 默认关闭、
    双架构包默认 ARMv7、32 位版本选择均未改；未改 Terraria/Fieldrunners 原包或真实存档。

### 20.2 #313 根因证据

固定包仍为 `PomeHLE_apps/Terraria_v4.4.14_arm64.ipa`（解压副本
`/tmp/terraria_arm64_app/Payload/Terraria.app`，`CFBundleVersion=101081`，主程序与内嵌
`UnityFramework`、`PlayFabParty` 均为 thin arm64）；每次运行前重建隔离存档
`/tmp/terraria_arm64_docs`。

- `PlayFabParty` 映射基址 `0x203000000`、slide `0x203000000`。第 313 个模块初始化器
  位于 RVA `0x298184`（`__GLOBAL__sub_I_DefaultLanguageHelper.mm`），调用
  `___cxx_global_var_init`（RVA `0x29668c`，函数范围到 `0x298184`）。
- 静态调用与反汇编显示 #313 依赖 libc++ 字符串导入
  `basic_string::__initEPKcm`、`C1ERKS5_`、`D1Ev`。其中
  `std::__1::pair<const std::__1::string, std::__1::vector<std::__1::string>>` 拷贝构造函数
  （RVA `0x294690`）在 `0x2946a4` 调用 `basic_string::C1ERKS5_`，返回地址
  `0x2946a8`；调用者直接把返回的 `x0` 加 `0x18` 作为 `vector` 的 `this`。
  旧实现没有这些符号，unknown-SVC 分支让 `x0` 保持 0，后续对象写入落到低地址，
  形成 §19 的 PC `0x203294eec`、`write64 at 0x20`。
- 从 guest 侧验证的布局是 24 字节 alternate-layout libc++ `basic_string<char>`：
  - 短串：bytes 0..22 保存字符，byte 23 低 7 位为 size、bit 7 为 `is_long`；
  - 长串：`+0` 为独立堆 buffer 指针、`+8` 为 size、`+16` 低 63 位为 capacity、
    bit 63 为 `is_long`。
  没有把宿主 `std::string` 布局套进 guest。
- `POMEHLE_ARM64_UNKNOWN_TRACE=1` 还发现 #313 实际调用了 `_memcmp` 102 次
  （字符串键 map 比较）。此前 unknown-SVC 返回 0 会让所有不同键比较为相等，
  因此同步补了通用无符号字节比较的 `_memcmp` HLE（不是游戏特判）。修复前
  `bound=2779 direct=43 unresolved=545`，修复后 3 个字符串符号加 `_memcmp` 后为
  `unresolved=541`。
- 日志中的首个未解析符号 `__ZNKSt11logic_error4whatEv` 不是本次崩溃点；它仍留在
  `first_missing` 记录中。

### 20.3 本轮实现（通用运行时语义，无包名/Bundle ID 特判）

- `src/arm64_session.rs`：
  - 增加 `GUEST_STRING_SIZE=24`、`GUEST_STRING_SHORT_CAPACITY=22`、
    `GUEST_STRING_LONG_FLAG=1<<63`、`GUEST_STRING_CAPACITY_MASK` 与三个 mangled
    字符串符号常量。
  - 新增 `Arm64Session::guest_basic_string_init_char_len()`、
    `guest_basic_string_copy_construct()`、`guest_basic_string_destroy()`：
    短串直接写 24 字节对象；长串通过 `alloc_heap` 分配独立 guest buffer；
    拷贝构造深拷贝内容并保留短/长表示，返回 `x0=this`；析构只把 24 字节对象重置为
    空短串，不写相邻字节。涉及 bump allocator 的长 buffer 释放保持 no-op。
  - 在 `dispatch_svc` 中精确匹配三个字符串符号；新增 `_memcmp` HLE，按 C 语义返回
    无符号字节差的负/零/正结果，加入 `is_known_arm64_hle_symbol()`。
  - 新增只读诊断 trace：`POMEHLE_ARM64_CPP_TRACE=1` 时打印模块初始化器
    `enter/leave/fail`（镜像、RVA、地址、调用前后寄存器、返回 `x0`）以及字符串
    `enter/leave`（调用者镜像+相对偏移、LR、对象地址和 24 字节前后摘要、字段写入）；
    默认关闭。
- 自制同 ABI guest 测试 App：`tests/arm64_cpp_string_app/`
  （`main.cpp`、`Info.plist`、`build.sh`），用 iOS SDK clang++ 编译：
  `-arch arm64 -miphoneos-version-min=11.0 -std=c++17 -O0 -fno-exceptions -fno-rtti
  -nostdlib++ -Wl,-undefined,dynamic_lookup -Wl,-no_fixup_chains`。
  源码覆盖 24 字节布局、22/23 字节短长边界、40 字节堆串、拷贝深拷贝与独立所有权、
  源 buffer 修改不影响副本、空串、带 `0xA5` guard 的相邻对象析构安全，以及
  `memcmp` 的无符号顺序/相等/后续字节差异。`nm -u` 仅见三个目标 libc++ 字符串符号、
  `_memcmp`、`_strlen`、栈保护符号与 `dyld_stub_binder`。

### 20.4 自制 C++ ABI 测试：通过

```sh
cd /Users/wesley/Documents/PomeHLE
./tests/arm64_cpp_string_app/build.sh
export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib \
  arm64_cpp_basic_string_abi_matches_guest_layout -- --nocapture
```

结果：`1 passed; 0 failed`（`arm64-s20-cpp-string-abi.log`，构建日志
`arm64-s20-cpp-string-build.log`）。测试断言 guest `main` 返回 0，并确认 trace 中确实
走过了 `__initEPKcm`、`C1ERKS5_`、`D1Ev` 三个 HLE 符号。

### 20.5 Terraria 4.4.14（build 101081）复测：#313 通过，停在 #318

复现命令（deep-off；清空隔离存档后运行，失败后重建干净日志）：

```sh
cd /Users/wesley/Documents/PomeHLE
rm -rf /tmp/terraria_arm64_docs && mkdir -p /tmp/terraria_arm64_docs
POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_WINDOW=1 \
POMEHLE_ARM64_DOCUMENTS=/tmp/terraria_arm64_docs \
POMEHLE_ARM64_APP_BUNDLE=/tmp/terraria_arm64_app/Payload/Terraria.app \
  target/debug/PomeHLE /tmp/terraria_arm64_app/Payload/Terraria.app
```

最终状态（`arm64-s20-terraria-framework.log`，356 行）：

- `#313` 进入并正常返回：trace enter 在 `arm64-s20-terraria-trace-excerpt.log` 首段
  （完整日志行 1502，`addr=0x203298184`），leave 返回 `returned_x0=0x0`（完整日志行
  2553）。旧的 `write64 at 0x20`、PC `0x203294eec` 故障已消失，实际故障变为后面的
  #318 `read64 at 0x40`。
- 逐项 trace 证据：`C1ERKS5_` 在 `PlayFabParty+0x294dd8` 返回 `x0=0x800002180` 并写入
  短串 `"EG"`（对象 24 字节 `rep=...0002`）；pair 构造调用点 `+0x2946a8` 返回
  `x0=0x7000ff898`，对象写入 `"ar"`；`D1Ev` 正常把对象重置为空短串，且未覆盖相邻内存。
- `#314`（RVA `0x298580`）返回 `x0=0x20366f8d0`；`#315`（RVA `0x29db18`）返回 `0`；
  `#316`（RVA `0x3022bc`）返回 `0`；`#317`（RVA `0x320e40`）返回 `0x20363f660`。
- 未知符号统计（`arm64-s20-terraria-unknown-calls-final.log`）为
  `___cxa_atexit` 321 次、`_clock_getres` 2 次、`___cxa_guard_acquire` 1 次；
  与修复前 `arm64-s20-terraria-unknown-calls-before-memcmp.log` 相比，`_memcmp` 的
  102 次未知调用已消失。

**下一个独立阻塞（本轮未修）**：#318，RVA `0x325d20`
（`__GLOBAL__sub_I_XrneGlobal.cpp`），调用 `___cxx_global_var_init` 后进入
`BumblelionLogger::GetInstance()`（RVA `0x2a1ccc`）。该函数读取 guard byte（RVA
`0x673e90`）后调用 `___cxa_guard_acquire`（svc #228）；由于该符号未实现，
unknown-SVC 返回 0，函数把它当作“已初始化”，直接返回零初始化的静态存储
`RVA 0x673e70`（运行时 `0x203673e70`）。随后
`BumblelionLogger::DbgLogAreaFlags_FnInOut()`（RVA `0x2a2398`）对 `+8` 的
`shared_ptr` 调用 `operator->` 得到空指针，并在 RVA `0x2a23a8` 执行
`ldr x0, [x0, #0x40]`，触发 `Error(MemoryError); last fault: read64 at 0x40`
（日志 `x0=0x0, x19=0x20366f960, x22=0x0, sp=0x7000ffed0`，调用者返回地址
`lr=0x203284d9c`，即 `_DbgLogAreaFlags_FnInOut` RVA `0x284d8c` 内 `bl` 之后）。
`nm -u` 同时列出 `___cxa_guard_acquire`、`___cxa_guard_release`、
`___cxa_guard_abort`，下一步应实现完整 guard 语义，而不是跳过 #318。

本轮实际到达阶段（不越级声明）：

- PlayFabParty：完成映射 `0x203000000`、绑定 `bound=2779 direct=43 unresolved=541`、
  ObjC 类 1 个；初始化器 #1–#317 正常，停在 #318；最终失败镜像记录
  `mapped=true ... module_initializers=0 error=#318 ...`。
- UnityFramework：完成 Mach-O 映射 `0x200000000`，但因依赖 PlayFabParty 加载失败，
  最终记录 `objc_classes=0 bound=0 direct=0 module_initializers=0`；未完成
  rebase/绑定/ObjC 注册/初始化。
- `NSBundle -load .../UnityFramework.framework -> NO`；
  `-principalClass -> ""@0x0`；**未进入 `runUIApplicationMainWithArgc:argv:`**，
  未进入 Unity 启动或首屏交互。实验窗口仍为 480×352 黑色窗口
  （`arm64-s20-terraria-window-black.png`），黑窗不算 Unity 启动。

### 20.6 回归结果

| 项目 | 实际命令/开关 | 结果 |
| --- | --- | --- |
| `cargo test --lib` | `POMEHLE_ARM64_EXPERIMENTAL=0 cargo test --lib` | **415 passed / 0 failed / 20 ignored**（`arm64-s20-cargo-test-lib.log`） |
| 自制 C++ string ABI 测试 | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_cpp_basic_string_abi_matches_guest_layout -- --nocapture` | **1 passed**（`arm64-s20-cpp-string-abi.log`） |
| Tiny.framework（含重复加载/缺失/坏包） | `./tests/arm64_framework_app/build.sh` 后 `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_embedded_framework_loads_tiny_framework -- --nocapture` | **1 passed**；重复 `load` 返回 YES 且初始化计数保持 1，`Bad.framework` 返回 NO（`arm64-s20-tiny-framework.log`） |
| 最小 ARM64 iOS 11 App 启动＋一次触摸 | `./tests/arm64_app/build.sh` 后 `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib minimal_arm64_ios11_app_launches_and_handles_touch -- --ignored --nocapture` | **1 passed**，`main returned 0`，`touchCount after one touch: 1`（`arm64-s20-minimal-app.log`） |
| Fieldrunners ARM64 严格冷启动→选图 | `POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app POMEHLE_ARM64_TEST_DOCUMENTS=/tmp/fr-arm64-s20-deep-off-docs-0 cargo test --lib arm64_session::game_tests::arm64_fieldrunners_strict_cold_start_reaches_map_selection -- --ignored --exact --nocapture --test-threads=1` | **PASS**，87.13 s；`title_screen`/`fr2_upsell` → PLAY 后 `popup="map_selection"`（日志逐项记录） |
| Fieldrunners ARM64 严格进图可见 | 同上，测试名 `arm64_fieldrunners_strict_start_draws_visible_map`，docs 目录 `...-docs-1` | **PASS**，236.28 s；`visible map: form="game_hud" green_pixels=58687 colors=35970`，2 s 后 `green_pixels=58687` |
| Fieldrunners ARM64 严格落塔与第一波 | 同上，测试名 `arm64_fieldrunners_strict_tower_placement`，docs 目录 `...-docs-2` | **PASS**，337.31 s；`placed tile (3, 6) ... towers=[153] resources 15 -> 10 (cost 5)`；`damage_events=189`，`lives 20 -> 20`，`lowest health -1.0000098`，出现 Round 2 / wave 推进 |
| Fieldrunners ARM64 严格拒绝同格 | 同上，测试名 `arm64_fieldrunners_strict_tower_rejection`，docs 目录 `...-docs-3` | **PASS**，299.98 s；`reject occupied tile (3, 6) ... valid=0 towers=[153] resources=10`；道路候选按既有测试语义 `refused=None towers=[153, 228] resources=6 spent=4 cost=5 (offered 57 road tiles)` |
| 同包默认 ARMv7 Fieldrunners 真实窗口 | 不设 ARM64 env；临时工作目录 `/tmp/pomehle-s20-fr32`（软链 `PomeHLE_dylibs`/`PomeHLE_fonts`，隔离 sandbox）运行同一最终二进制 25 s | **PASS**；日志 `Loading armv7 slice for "Fieldrunners"`、`MinimumOSVersion=8.0`、有效 iOS 11.2；窗口 `495,286 480x352` 标题页截图正常（`arm64-s20-fieldrunners-armv7-window.log/.png`） |
| ARMv6 HoldEm 真实窗口 | 不设 ARM64 env；临时工作目录 `/tmp/pomehle-s20-th32`（同样隔离 sandbox）运行 20 s | **PASS**；日志 `Loading armv6 slice for "HoldEm"`、有效 iOS 7.1.2；窗口 `575,206 320x512` 菜单截图正常（`arm64-s20-holdem-armv6-window.log/.png`） |
| 格式检查 | `rustfmt --edition 2021 --check src/arm64_session.rs src/arm64_window.rs src/objc64.rs src/mach_o64.rs src/dyld64.rs` | 通过（`fmt_rc=0`） |

说明：Fieldrunners 四个测试按完整测试名逐个显式运行，未使用宽泛 `strict` 过滤，
因此没有混入 §8.1 已标注过时的历史诊断测试。32 位窗口回归在临时工作目录运行并仅
软链只读资源目录，未触碰仓库内 `PomeHLE_sandbox` 的真实存档；两次窗口过程中均未设置
`POMEHLE_ARM64_*`。`POMEHLE_ARM64_EXPERIMENTAL` / `POMEHLE_ARM64_DEEP_FOUNDATION`
默认值仍为关闭，双架构包默认 ARMv7。

### 20.7 证据归档

- `dev-docs/arm64-evidence/arm64-s20-terraria-framework.log`（最终二进制 deep-off 干净日志）
- `dev-docs/arm64-evidence/arm64-s20-terraria-trace.log.gz`（完整 CPP trace）
- `dev-docs/arm64-evidence/arm64-s20-terraria-trace-excerpt.log`（#313 进入/字符串/返回及 #314–#318 摘录）
- `dev-docs/arm64-evidence/arm64-s20-terraria-unknown-calls-before-memcmp.log`（修复前 102 次 `_memcmp` 未知调用）
- `dev-docs/arm64-evidence/arm64-s20-terraria-unknown-calls-final.log`（修复后只剩 321 次 `___cxa_atexit`、2 次 `_clock_getres`、1 次 `___cxa_guard_acquire`）
- `dev-docs/arm64-evidence/arm64-s20-terraria-window-black.png`（480×352 黑窗，未进入 Unity）
- `dev-docs/arm64-evidence/arm64-s20-cpp-string-abi.log` / `arm64-s20-cpp-string-build.log`
- `dev-docs/arm64-evidence/arm64-s20-cargo-test-lib.log`
- `dev-docs/arm64-evidence/arm64-s20-tiny-framework.log`
- `dev-docs/arm64-evidence/arm64-s20-minimal-app.log`
- `dev-docs/arm64-evidence/arm64-s20-fieldrunners-strict-deep-off.log`
- `dev-docs/arm64-evidence/arm64-s20-fieldrunners-armv7-window.log` / `.png`
- `dev-docs/arm64-evidence/arm64-s20-holdem-armv6-window.log` / `.png`
- 测试源码：`tests/arm64_cpp_string_app/`；构建命令 `./tests/arm64_cpp_string_app/build.sh`。

本轮未测/未修：Terraria 未进入 Unity 或首屏（仅确认到 #318 阻塞）；#318 所需的 C++
局部静态 guard 语义（`___cxa_guard_acquire`/`release`/`abort`）尚未实现；未补完整
libc++/Swift/Metal；未在 deep-on 下重跑 Terraria（本轮按要求固定 deep-off）；未提交、
未推送。

## 21. 2026-12-16 PlayFabParty 第 318 初始化器：C++ 局部静态 guard HLE，PlayFabParty 加载完成，UnityFramework 停在 #37

### 21.1 基线、构建标识与开关

- 基线：沿用 §20 的 `basic_string` 24 字节 ABI 修复与完整未提交工作树；未重做
  Fieldrunners 标题、选图、地图、横屏、FBO、颜色数组或文字修复，未改原 Terraria
  IPA、真实存档或既有未提交改动。
- 构建环境：

```sh
export PATH="/opt/homebrew/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
cd /Users/wesley/Documents/PomeHLE
CMAKE_POLICY_VERSION_MINIMUM=3.5 cargo build
```

- 最终二进制：`target/debug/PomeHLE`
  SHA-256 `3b233c758599680e9d4ba2cd918a7935a2bda2091ccaa149a3c72c96593966dd`。
- 显式开关：`POMEHLE_ARM64_EXPERIMENTAL=1`、`POMEHLE_ARM64_DEEP_FOUNDATION=0`、
  `POMEHLE_ARM64_WINDOW=1`；可选 trace 开关 `POMEHLE_ARM64_CPP_TRACE=1`（默认关闭）。
  `POMEHLE_ARM64_EXPERIMENTAL` 与 `POMEHLE_ARM64_DEEP_FOUNDATION` 的默认值仍为关闭，
  双架构包默认仍走 ARMv7；未改 32 位版本选择逻辑。
- 固定 Terraria 4.4.14（build 101081）纯 ARM64 解压副本
  `/tmp/terraria_arm64_app/Payload/Terraria.app`，隔离存档
  `/tmp/terraria_arm64_docs`（每次运行前清空重建）。
- 自制测试 App：`tests/arm64_cpp_guard_app/build/GuardTestApp.app/GuardTestApp`
  SHA-256 `7e3b498336a360cf92735c8685ed478ff0964e7679fc5cfc72106164349ab2d4`；
  其余回归 App 哈希：`StringTestApp` `d3158fc49b1ffca49a325c67493d0d3127271419194979066274a2a28f76fa82`，
  `FrameworkTestApp` `077e198fa7d108dcd2ebded527ed54f09bb1bd681cfbef4f3fa0660ce3e96b7a`，
  `TestApp` `c83f6752056e03b40022fcd43a7de537f620c13da55d8cf54b6110f2de1ffc69`。

### 21.2 #318 根因与通用 guard 实现

- 上一轮停在 PlayFabParty 第 318 个模块初始化器（RVA `0x325d20`，运行时地址
  `0x203325d20`，`__GLOBAL__sub_I_XrneGlobal.cpp`）。其 `BumblelionLogger::GetInstance()`
  （RVA `0x2a1ccc`）读取 guard 对象（RVA `0x673e90`，运行时 `0x203673e90`）后调用
  `___cxa_guard_acquire`；旧实现将其当成未知 SVC 并返回 0，函数误以为静态对象已经
  初始化，返回零初始化存储，随后在日志路径触发 `read64 at 0x40`。
- 在 `src/arm64_session.rs` 按 Itanium/libc++ 局部静态 guard 语义，只操作 guest
  guard 对象 byte 0（保留其余 7 字节）：
  - `CPP_GUARD_INITIALIZED = 0x01`、`CPP_GUARD_INITIALIZING = 0x02`；
  - `___cxa_guard_acquire`：已置 `0x01` 时不写入并返回 `0`；正在初始化（`0x02`）
    时返回明确错误；否则置 `0x02` 并返回 `1`；
  - `___cxa_guard_release`：清 `0x02`、置 `0x01`，返回 `0`；
  - `___cxa_guard_abort`：清 `0x02`，返回 `0`。
  - guard 地址不可读/不可写时返回明确错误，不静默成功。
- 三个符号均加入 `is_known_arm64_hle_symbol()`；没有按游戏名或 Bundle ID 特判，没有
  跳过初始化器，没有伪造成功返回值，也没有在 guest 内存中预置静态对象。
- 新增可选 trace `trace_cpp_guard`（仅 `POMEHLE_ARM64_CPP_TRACE=1` 开启）：记录
  `op=___cxa_guard_*`、stub、caller（镜像 + RVA / 完整路径）、`lr`、guard 地址、
  `state_before`/`state_after`、`returned_x0`，并同时写入既有 libc trace。

### 21.3 自制 C++ guard ABI 测试：通过

- 新增 `tests/arm64_cpp_guard_app/`（`main.cpp`、`Info.plist`、`build.sh`），由真实
  iOS ARM64 SDK clang++ 编译：
  `-arch arm64 -miphoneos-version-min=11.0 -std=c++17 -O0 -fno-exceptions -fno-rtti
  -nostdlib++ -Wl,-undefined,dynamic_lookup -Wl,-no_fixup_chains`。
- 测试覆盖：编译器生成的函数局部 static 动态初始化只执行一次；直接调用
  acquire（`0→0x02`、返回 1）→ abort（`0x02→0`）→ 重试 acquire → release
  （`0x02→0x01`）→ 再次 acquire 返回 0；guard 两侧 `0xA5` canary 不被破坏；第二个
  guard 独立；预初始化 guard=1 返回 0 且不写入。`nm -u` 只剩三个 guard 符号、
  栈保护符号与 `dyld_stub_binder`。
- 在 `src/arm64_session.rs` 新增 Rust 测试
  `arm64_cpp_guard_acquire_release_abort_match_guest_abi`，断言 guest `main` 返回 0
  且 trace 确实经过三个 guard HLE 符号。

```sh
cd /Users/wesley/Documents/PomeHLE
./tests/arm64_cpp_guard_app/build.sh
POMEHLE_ARM64_CPP_TRACE=1 POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib \
  arm64_cpp_guard_acquire_release_abort_match_guest_abi -- --nocapture
```

结果：`1 passed; 0 failed`（1.37s，`arm64-s21-cpp-guard-abi.log`，构建日志
`arm64-s21-cpp-guard-build.log`）。trace 显示编译器生成的静态路径与 abort 重试路径
都经过 HLE，例如 `guard=0x7000fffc8 state_before=0x00 state_after=0x02
returned_x0=0x1` → abort `0x02→0x00` → acquire/release → 再次 acquire `0x01` 返回
`returned_x0=0x0`。

### 21.4 Terraria 4.4.14（build 101081）复测：PlayFabParty 完整加载，UnityFramework #37 失败

复现命令（deep-off；清空隔离存档，启用 trace 时加 `POMEHLE_ARM64_CPP_TRACE=1`）：

```sh
cd /Users/wesley/Documents/PomeHLE
rm -rf /tmp/terraria_arm64_docs && mkdir -p /tmp/terraria_arm64_docs
POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_WINDOW=1 \
POMEHLE_ARM64_DOCUMENTS=/tmp/terraria_arm64_docs \
POMEHLE_ARM64_APP_BUNDLE=/tmp/terraria_arm64_app/Payload/Terraria.app \
  target/debug/PomeHLE /tmp/terraria_arm64_app/Payload/Terraria.app
```

实际到达阶段（不越级声明）：

- **PlayFabParty：加载通过，321 个模块初始化器全部返回。**
  - 映射 `0x203000000`、slide `0x203000000`；绑定 `classes=1 bound=2779 direct=43
    unresolved=538 first_missing=Some("__ZNKSt11logic_error4whatEv")`；
  - `#318`（RVA `0x325d20`，`addr=0x203325d20`）进入后，trace 记录 acquire
    `caller=PlayFabParty+0x2a1d08 guard=0x203673e90 state_before=0x00
    state_after=0x02 returned_x0=0x1`，release
    `caller=PlayFabParty+0x2a1d40 state_before=0x02 state_after=0x01
    returned_x0=0x0`；
  - `#318` 正常返回 `returned_x0=0x0`；`#319`–`#321` 继续进入并正常返回；旧的
    `read64 at 0x40` 故障消失；
  - 最终记录：`loaded framework path=.../PlayFabParty.framework
    load_address=0x203000000 slide=0x203000000 rebased=20290 objc_classes=1 bound=2779
    direct=43 first_missing=Some("__ZNKSt11logic_error4whatEv") +load=0
    module_initializers=321 principal="AudioFocusHandleObjC"@0x203668ce0`。
- **UnityFramework：已映射并绑定，但初始化 #37 失败，未启动 Unity。**
  - 映射 `load_address=0x200000000 slide=0x200000000 segments=3`；绑定
    `classes=61 bound=2235 direct=734 unresolved=656 first_missing=Some("_NDR_record")`；
  - module initializers `#1`–`#36` 正常返回；`#37`（RVA `0x16c6f8`，
    `addr=0x20016c6f8`）失败：
    `Guest execution halted at 0x500001b4c (now 0x500000788, lr 0x2006f139c,
    sp 0x7000fff10, x0 0x0, x19 0x0, x22 0x0): Error(MemoryError); insn at pc
    0xd4001e41; last fault: write32 at 0x8; last host calls:
    ["_dispatch_semaphore_create (svc #874) at 0x500001b48", "_abort (svc #242)
    at 0x500000788", ...]`；
  - 最终失败镜像记录：`mapped=true load_address=0x200000000 slide=0x200000000
    objc_classes=61 bound=2235 direct=734 first_missing=Some("_NDR_record")
    module_initializers=0 error=... module initializer #37 ... failed`；
  - `NSBundle -load .../UnityFramework.framework -> NO`；`-principalClass -> ""@0x0`；
    **未进入 `runUIApplicationMainWithArgc:argv:`**，未进入 Unity 启动或首屏交互。
    实验窗口仍为 480×352 黑色窗口（`arm64-s21-terraria-window-black.png`），黑窗
    不算 Unity 启动。
- **下一独立阻塞（本轮未修）：`_dispatch_semaphore_create` / `_dispatch_semaphore_*`
  与 `_abort` 未实现。**
  - `nm -u UnityFramework` 导入 `_dispatch_semaphore_create`、`_dispatch_semaphore_signal`、
    `_dispatch_semaphore_wait`；`dispatch_svc` 对它们与 `_abort` 均无实现，未知符号
    分支返回 0。
  - 反汇编 initializer #37 在 `0x16c77c`、`0x16c798` 调用 `0x6f139c`；该 helper 保存
    `x0` 到 `x19`，调用 `_dispatch_semaphore_create(0)`（stub `0x21c9f24`），将返回值
    存回 `[x19]`、清 `[x19+8]`，随后 `cbz x0, 0x6f13d0`。由于 HLE 返回 0，走失败
    路径 `0x6f13d0 → 0x6f1390 → bl 0x21c9d68`（应为 `_abort`）；`_abort` 同样未实现
    并返回 0，异常路径继续执行，随后在 `0x8` 触发 `write32` 故障。此阻塞需要按
    dispatch semaphore 与 abort 的真实语义补共享运行时实现，不应跳过 initializer
    或伪造返回对象。

### 21.5 回归结果

| 项目 | 实际命令/开关 | 结果 |
| --- | --- | --- |
| `cargo test --lib` | `POMEHLE_ARM64_EXPERIMENTAL=0 cargo test --lib` | **416 passed / 0 failed / 20 ignored**（0.53s，`arm64-s21-cargo-test-lib.log`） |
| 自制 C++ string ABI | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_cpp_basic_string_abi_matches_guest_layout -- --nocapture` | **1 passed**（0.35s，`arm64-s21-cpp-string-abi.log`） |
| 自制 C++ guard ABI | 见 §21.3，`POMEHLE_ARM64_CPP_TRACE=1` | **1 passed**（1.37s，`arm64-s21-cpp-guard-abi.log`） |
| Tiny.framework（含重复加载/坏包） | `./tests/arm64_framework_app/build.sh` 后 `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_embedded_framework_loads_tiny_framework -- --nocapture` | **1 passed**（0.31s，`arm64-s21-tiny-framework.log`）；重复 load 返回 YES 且初始化计数保持 1，`Bad.framework` 返回 NO |
| 最小 ARM64 iOS 11 App 启动＋一次触摸 | `./tests/arm64_app/build.sh` 后 `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib minimal_arm64_ios11_app_launches_and_handles_touch -- --ignored --nocapture` | **1 passed**（0.17s，`arm64-s21-minimal-app.log`）；`main returned 0`，`touchCount after one touch: 1` |
| Fieldrunners ARM64 严格冷启动→选图 | `POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app POMEHLE_ARM64_TEST_DOCUMENTS=/tmp/fr-arm64-s21-deep-off-docs-0 cargo test --lib arm64_session::game_tests::arm64_fieldrunners_strict_cold_start_reaches_map_selection -- --ignored --exact --nocapture --test-threads=1` | **PASS**，87.25s；选中 ARM64 slice offset `0x2c0000` size `0x3323a0` |
| Fieldrunners ARM64 严格进图可见 | 同上，测试名 `arm64_fieldrunners_strict_start_draws_visible_map`，docs 目录 `...-docs-1` | **PASS**，180.00s；选中 ARM64 slice |
| Fieldrunners ARM64 严格落塔与第一波 | 同上，测试名 `arm64_fieldrunners_strict_tower_placement`，docs 目录 `...-docs-2` | **PASS**，459.91s；选中 ARM64 slice |
| Fieldrunners ARM64 严格拒绝同格 | 同上，测试名 `arm64_fieldrunners_strict_tower_rejection`，docs 目录 `...-docs-3` | **PASS**，544.19s；选中 ARM64 slice |
| 同包默认 ARMv7 Fieldrunners 真实窗口 | 不设 ARM64 env；临时工作目录 `/tmp/pomehle-s21-fr32`（软链 `PomeHLE_dylibs`/`PomeHLE_fonts`，隔离 sandbox）运行同一最终二进制；启动后 10 s 用正常点击 CANCEL 关闭启动推广页再截图 | **PASS**；日志 `Loading armv7 slice for "Fieldrunners"`、Version 1.8.180368、有效 iOS 11.2；窗口 `495,286 480x352`，标题页截图正常（`arm64-s21-fieldrunners-armv7-window.log/.png`） |
| ARMv6 HoldEm 真实窗口 | 不设 ARM64 env；临时工作目录 `/tmp/pomehle-s21-th32`（同样隔离 sandbox）运行 20 s | **PASS**；日志 `Loading armv6 slice for "HoldEm"`、Version 1.1、有效 iOS 7.1.2；窗口 `980,227 320x512`，菜单截图正常（`arm64-s21-holdem-armv6-window.log/.png`） |
| 格式检查 | `rustfmt --edition 2021 --check src/arm64_session.rs src/arm64_window.rs src/objc64.rs src/mach_o64.rs src/dyld64.rs` | 通过（`fmt_rc=0`） |

说明：Fieldrunners 四个测试按完整测试名逐个显式运行，未使用宽泛 `strict` 过滤，
因此没有混入 §8.1 已标注过时的历史诊断测试。32 位窗口回归在临时工作目录运行并仅
软链只读资源目录，未触碰仓库内 `PomeHLE_sandbox` 的真实存档；两次窗口过程中均未设置
`POMEHLE_ARM64_*`。`POMEHLE_ARM64_EXPERIMENTAL` / `POMEHLE_ARM64_DEEP_FOUNDATION`
默认值仍为关闭，双架构包默认仍为 ARMv7。

### 21.6 证据归档

- `dev-docs/arm64-evidence/arm64-s21-terraria-framework.log`（最终二进制 deep-off 干净日志）
- `dev-docs/arm64-evidence/arm64-s21-terraria-trace.log.gz`（完整 CPP trace）
- `dev-docs/arm64-evidence/arm64-s21-terraria-trace-excerpt.log`（#318 guard/release、#319–#321、PlayFabParty loaded、UnityFramework #37 失败摘录）
- `dev-docs/arm64-evidence/arm64-s21-terraria-window-black.png`（480×352 黑窗，未进入 Unity）
- `dev-docs/arm64-evidence/arm64-s21-cpp-guard-abi.log` / `arm64-s21-cpp-guard-build.log`
- `dev-docs/arm64-evidence/arm64-s21-cargo-test-lib.log`
- `dev-docs/arm64-evidence/arm64-s21-cpp-string-abi.log`
- `dev-docs/arm64-evidence/arm64-s21-tiny-framework.log`
- `dev-docs/arm64-evidence/arm64-s21-minimal-app.log`
- `dev-docs/arm64-evidence/arm64-s21-fieldrunners-strict-deep-off.log`
- `dev-docs/arm64-evidence/arm64-s21-fieldrunners-armv7-window.log` / `.png`
- `dev-docs/arm64-evidence/arm64-s21-holdem-armv6-window.log` / `.png`
- 测试源码：`tests/arm64_cpp_guard_app/`；构建命令 `./tests/arm64_cpp_guard_app/build.sh`。

### 21.7 本轮未测/未修

- 自制 C++ guard 测试通过；Terraria 的 PlayFabParty 已完整加载（321 个 initializer
  全部返回），但 UnityFramework 在 module initializer #37 失败，**未进入
  `runUIApplicationMainWithArgc:argv:` / Unity 启动 / 首屏交互**，480×352 窗口为黑窗。
- 下一独立阻塞为 UnityFramework 导入的 `_dispatch_semaphore_create` /
  `_dispatch_semaphore_signal` / `_dispatch_semaphore_wait` 与 `_abort` 的通用运行时
  语义，本轮只记录证据未实现；不顺手补完整 libc++、Swift 或 Metal。
- 未在 deep-on 下重跑 Terraria；未重跑 ARM64 Fieldrunners 的真实 macOS 窗口（本轮以
  既有 §17 基线和四个严格回归测试为准）；未提交、未推送。

## 22. 2026-12-19 Terraria #538：posix_memalign / pthread mutex / mach time HLE，UnityFramework 初始化完成并进入 runUIApplicationMain

### 22.1 根因证据：#538 的 write64 at 0x78

承接 §21 的未提交工作树，Terraria 固定包
`PomeHLE_apps/Terraria_v4.4.14_arm64.ipa`（4.4.14 / build 101081，纯 ARM64），
解压到 `/tmp/terraria_arm64_app/Payload/Terraria.app`，隔离存档
`/tmp/terraria_arm64_docs`，deep-off。§21 中 UnityFramework 在 module initializer
#538（RVA `0x83126c`）失败，报 `write64 at 0x78`。

unknown trace 与反汇编证据：

- `_posix_memalign` 走 unknown fallback，调用后返回 0，但没有写回
  `*memptr`（`x0` 为 `memptr` 时仍为调用前的 0 或未初始化值）；随后 #538 把
  `memptr` 中的对象指针当作有效对象并写字段，触发 `write64 at 0x78`。
- `_pthread_mutex_init` / `_pthread_mutex_lock` / `_pthread_mutex_unlock` /
  `_pthread_mutex_destroy` / `_pthread_mutexattr_*`、`_getpagesize`、
  `_mach_timebase_info`、`_mach_absolute_time`、`___cxa_atexit` 等同时走未知符号
  分支。仅把符号绑定到 stub 或返回 0 不能修复；`_posix_memalign` 必须分配 guest
  内存并把真实 guest 地址写回 `*memptr`，mutex 必须有真实状态语义。

### 22.2 最小通用修复

在 `src/arm64_session.rs` 的 `Arm64Session` 增加通用 HLE（不按包名或游戏特判）：

- **`_getpagesize`**：返回 4096，与 guest 可见页大小一致。
- **`_posix_memalign(memptr, alignment, size)`**：校验 `memptr != 0`、alignment
  为 2 的幂且 `>= 8`，非法时返回 `EINVAL(22)` 且不写 `*memptr`；合法时用
  `alloc_heap(size, alignment)` 分配 guest 内存，成功把 64 位 guest 地址写回
  `*memptr` 返回 0，失败返回 `ENOMEM(12)` 且不写 `*memptr`。
- **`_mach_timebase_info(info*)`**：写入 `{numer: 1, denom: 1}` 返回
  `KERN_SUCCESS(0)`，空指针返回 1；**`_mach_absolute_time()`** 返回
  session `timer_epoch` 已过纳秒数。
- **pthread mutex**：新增 `GuestMutexState { kind, locked, depth }`、
  `pthread_mutexes` 与 `pthread_mutex_attrs` 映射；guest 头写
  `PTHREAD_MUTEX_SIGNATURE = 0x32aaaba7`。`attr_init/settype/destroy` 维护 attr
  kind（默认 normal，recursive=2）；`mutex_init` 写 signature 并登记状态；
  `lock/trylock` 对内存中已是 static signature 的 mutex 懒登记，未初始化零内存
  返回 `EINVAL(22)`；normal 重复 lock 返回 `EDEADLK(11)`，trylock 冲突返回
  `EBUSY(16)`，recursive 支持 depth 重入；`unlock` 未持有/未锁返回
  `EPERM(1)`/`EINVAL`；`destroy` 锁定中返回 `EBUSY`，成功则移除登记并把 guest
  signature 清零。
- 将这些符号加入 `is_known_arm64_hle_symbol()`。`___cxa_atexit` 等仍走既有
  unknown 分支，不顺手扩展完整 libc++/pthread。

### 22.3 自制同 ABI C++/POSIX 测试

新增 `tests/arm64_posix_app/`：`main.c` 用真实 iOS ARM64 SDK clang 编译
（`-arch arm64 -miphoneos-version-min=11.0 -isysroot ... -O0
-Wl,-undefined,dynamic_lookup -Wl,-no_fixup_chains`），`build.sh` 生成
`tests/arm64_posix_app/build/PosixTestApp.app`。`llvm-nm -u` 确认导入
`_getpagesize`、`_mach_absolute_time`、`_mach_timebase_info`、`_posix_memalign`、
`_pthread_mutex_*`、`_pthread_mutexattr_*` 等。

测试覆盖：`getpagesize()`；`mach_timebase_info` 与 `mach_absolute_time`；
`posix_memalign` 非法 alignment 不覆盖 sentinel；64 字节对齐写入/读回/free；
`PTHREAD_MUTEX_INITIALIZER` 静态 mutex；零内存未初始化 mutex 返回 EINVAL；
normal mutex trylock 返回 EBUSY、unlock 返回 EPERM、destroy 返回 EBUSY；
recursive attr depth。Rust 测试
`arm64_posix_memalign_pthread_and_mach_time_abi` 启动该 App，断言 `main=0`
且 trace 经过各 HLE 符号。

```sh
cd /Users/wesley/Documents/PomeHLE
./tests/arm64_posix_app/build.sh
POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib \
  arm64_posix_memalign_pthread_and_mach_time_abi -- --nocapture
```

结果：**1 passed**（`arm64-s22-posix-abi.log`，构建日志
`arm64-s22-posix-app-build.log`）。

### 22.4 构建与 Terraria 复测

```sh
cd /Users/wesley/Documents/PomeHLE
rustfmt --edition 2021 src/arm64_session.rs
CMAKE_POLICY_VERSION_MINIMUM=3.5 cargo build
# 最终 target/debug/PomeHLE SHA-256:
# 5472397c6dbea65b3087411565bb3f775b375b927eaa9018ddbf04732bda0628
rm -rf /tmp/terraria_arm64_docs && mkdir -p /tmp/terraria_arm64_docs
POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_WINDOW=1 \
POMEHLE_ARM64_DOCUMENTS=/tmp/terraria_arm64_docs \
POMEHLE_ARM64_APP_BUNDLE=/tmp/terraria_arm64_app/Payload/Terraria.app \
  target/debug/PomeHLE /tmp/terraria_arm64_app/Payload/Terraria.app
```

实际到达阶段（只声明日志证明的阶段）：

- **PlayFabParty：完整加载。** `load_address=0x203000000`、
  `rebased=20290 objc_classes=1 bound=2779 direct=43
  first_missing=Some("__ZNKSt11logic_error4whatEv") module_initializers=321
  principal="AudioFocusHandleObjC"`；321 个初始化器全部通过。
- **UnityFramework：完整加载、566 个 module initializers 全部返回。**
  `load_address=0x200000000 slide=0x200000000 rebased=189997 objc_classes=61
  bound=2235 direct=734 first_missing=Some("_NDR_record")
  module_initializers=566 principal="UnityFramework"@0x20269c2e0`。
  `#538` 进入并正常返回，旧 `write64 at 0x78` 故障消失；`#539`–`#566`
  全部进入并正常返回；记录到 `loaded framework`。
- **已进入 `runUIApplicationMainWithArgc:argv:`。** `NSBundle -principalClass`
  返回 `UnityFramework@0x20269c2e0`；主程序 Terraria RVA `0x7c90` 反汇编确认
  `__objc_stubs` `0x7e80`（selref `0x7f54` 指向字符串
  `runUIApplicationMainWithArgc:argv:`）被调用且无 unrecognized selector。
- **尚未进入 Unity 游戏主循环/首屏。** 之后 post-load 路径失败，进程 rc -6，未
  截取游戏窗口，不能宣称 Unity 已启动或进入首屏。

**下一独立阻塞（本轮只记录，未修）：**

- post-load 在 `runUIApplicationMainWithArgc:argv:` 内部继续执行后，unknown
  trace 依次出现 `_NSGetUncaughtExceptionHandler`、`_NSSetUncaughtExceptionHandler`；
  `+instancesRespondToSelector:` 在 `UIScreen`/`UIView` 上 unrecognized；
  `_imp_implementationWithBlock`、`_class_replaceMethod` 未知（返回 0）；`_getpid`
  未知；`-URLForResource:withExtension:` 在 `NSBundle`（receiver
  `0x600000fa0`）上 unrecognized；随后 `_strdup`、`_vsnprintf`（2 次）未知。
- 之后出现 `fopen:  mode=rb -> not found`、guest 输出
  `assertion failed: false` / `Message:segfaultlibc++abi: terminating`，dynarmic
  `Segfault happened within JITted code` / `Segfault wasn't at a fastmem patch
  location!`，rc -6。
- 初始化器期间另有非阻塞未知调用（未修）：`___cxa_atexit` 1466、
  `_pthread_self` 70、`_pthread_key_create` 29、`_pthread_cond_init` 5、
  `_clock_getres` 2、`_clock_gettime_nsec_np` 2、`_time` 1。
- 证据：`dev-docs/arm64-evidence/arm64-s22-terraria-framework.log`、
  `arm64-s22-terraria-unknown.log.gz`、`arm64-s22-terraria-excerpt.log`。

### 22.5 回归结果

| 项目 | 实际命令/开关 | 结果 |
| --- | --- | --- |
| `cargo test --lib` | `POMEHLE_ARM64_EXPERIMENTAL=0 cargo test --lib` | **455 passed / 0 failed / 20 ignored**（0.55s，`arm64-s22-cargo-test-lib.log`） |
| 自制 POSIX/mach ABI | 见 §22.3 | **1 passed**（0.19s，`arm64-s22-posix-abi.log`） |
| 自制 dispatch semaphore ABI | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_dispatch_semaphores_match_libdispatch_abi -- --nocapture` | **1 passed**（0.18s，`arm64-s22-dispatch-abi.log`） |
| 自制 abort ABI | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_abort_stops_execution_with_call_site -- --nocapture` | **1 passed**（0.17s，`arm64-s22-abort-abi.log`） |
| Tiny.framework（含重复加载/坏包） | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_embedded_framework_loads_tiny_framework -- --nocapture` | **1 passed**（0.19s，`arm64-s22-tiny-framework.log`） |
| 最小 ARM64 App 一次触摸 | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib minimal_arm64_ios11_app_launches_and_handles_touch -- --ignored --nocapture` | **1 passed**（0.17s，`arm64-s22-minimal-app.log`）；`main returned 0`，`touchCount after one touch: 1` |
| Fieldrunners ARM64 严格冷启动→选图 | `POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app POMEHLE_ARM64_TEST_DOCUMENTS=/tmp/fr-arm64-s22-deep-off-docs-0 cargo test --lib arm64_session::game_tests::arm64_fieldrunners_strict_cold_start_reaches_map_selection -- --ignored --exact --nocapture --test-threads=1` | **PASS**，84s（`arm64-s22-fieldrunners-strict-cold-start.log`） |
| Fieldrunners ARM64 严格进图可见 | 同上，测试名 `arm64_fieldrunners_strict_start_draws_visible_map`，docs 目录 `...-docs-1` | **PASS**，172s（`arm64-s22-fieldrunners-strict-visible-map.log`） |
| Fieldrunners ARM64 严格落塔 | 同上，测试名 `arm64_fieldrunners_strict_tower_placement`，docs 目录 `...-docs-2` | **PASS**，323s（`arm64-s22-fieldrunners-strict-tower-placement.log`） |
| Fieldrunners ARM64 严格拒绝同格 | 同上，测试名 `arm64_fieldrunners_strict_tower_rejection`，docs 目录 `...-docs-3` | **PASS**，294s（`arm64-s22-fieldrunners-strict-tower-rejection.log`） |
| 同包默认 ARMv7 Fieldrunners 真实窗口 | 不设任何 `POMEHLE_ARM64_*`；临时 cwd `/tmp/pomehle-s22-fr32`（仅软链 `PomeHLE_dylibs`，隔离 sandbox）运行最终二进制；点击 CANCEL 后重截 | **PASS**；`Loading armv7 slice for "Fieldrunners"`、Version 1.8.180368、有效 iOS 11.2；窗口 `495,286 480x352`，标题页正常（`arm64-s22-fieldrunners-armv7-window.log/.png`） |
| ARMv6 HoldEm 真实窗口 | 不设 `POMEHLE_ARM64_*`；临时 cwd `/tmp/pomehle-s22-th32` 运行 | **未通过环境前置校验**：运行中 panic `Attempted null-page access at 0x0 (0x1 bytes)`，栈为 `ns_timer::handle_timer → objc_msgSend → guest _strlen`；检查发现 `/tmp/th_inspect/Payload/HoldEm.app` 仅剩二进制与 `Info.plist`（`find -type f` 仅 2 个文件，`Characters/*` 等资源目录为空），历史通过日志曾成功 `fopen` 读取资源（stale-address 警告说明资源存在），因此本次 HoldEm 失败是临时解压包缺资源，未定位为代码回归；未拿到完整 IPA 无法公平复测（`arm64-s22-holdem-armv6-window.log/.png`、`arm64-s22-holdem-debug.log`） |
| 格式检查 | `rustfmt --edition 2021 --check src/arm64_session.rs` | 通过 |

说明：Fieldrunners 四个测试按完整测试名逐个显式运行，未使用宽泛 `strict` 过滤，
没有混入已知过时诊断。实验开关默认关闭、双架构包默认 ARMv7 未改；未改真实存档、
未改原 IPA、未提交、未推送。

### 22.6 证据归档

`dev-docs/arm64-evidence/` 下：

- `arm64-s22-build.log`（最终构建）
- `arm64-s22-cargo-test-lib.log`
- `arm64-s22-posix-app-build.log`、`arm64-s22-posix-abi.log`
- `arm64-s22-dispatch-abi.log`、`arm64-s22-abort-abi.log`
- `arm64-s22-tiny-framework.log`、`arm64-s22-minimal-app.log`
- `arm64-s22-terraria-framework.log`、`arm64-s22-terraria-unknown.log.gz`、
  `arm64-s22-terraria-excerpt.log`
- `arm64-s22-fieldrunners-summary.txt`
- `arm64-s22-fieldrunners-strict-cold-start.log`、
  `arm64-s22-fieldrunners-strict-visible-map.log`、
  `arm64-s22-fieldrunners-strict-tower-placement.log`、
  `arm64-s22-fieldrunners-strict-tower-rejection.log`
- `arm64-s22-fieldrunners-armv7-window.log` / `.png`
- `arm64-s22-holdem-armv6-window.log` / `.png`、`arm64-s22-holdem-debug.log`
- 测试源码：`tests/arm64_posix_app/`；`tests/arm64_dispatch_app/`（沿用 §21）。

### 22.7 本轮未测/未修

- **未进入 Unity 游戏主循环/首屏**：Terraria 仅到 UnityFramework 完整加载与
  `runUIApplicationMainWithArgc:argv:` 入口，随后在 post-load 的
  `-[NSBundle URLForResource:withExtension:]`、`+instancesRespondToSelector:`、
  `_imp_implementationWithBlock` 等缺失/未知符号导致 guest assertion + JIT
  segfault（rc -6）；未顺手补完整 Foundation/UIKit/libc++/Swift/Metal。
- **ARMv6 HoldEm 未有效复测**：当前 `/tmp/th_inspect` 为缺资源的临时解压包；
  需重新提供完整 HoldEm IPA 后才能重做该项回归。
- 未在 deep-on 下重跑 Terraria；未重跑 ARM64 Fieldrunners 的真实 macOS 窗口
  （以四个严格测试为准）；未提交、未推送。

## 23. 2026-12-19 继续推进 Terraria ARM64：pthread_key_t 8 字节/TSD 槽语义与 realloc/malloc_size，越过 #313 到 Enlighten 线程创建

### 23.1 根因证据：UnityFramework RVA `0x158df8` 的 `write64 at 0x1800000000`

承接 §22 的未提交工作树，继续使用固定包
`PomeHLE_apps/Terraria_v4.4.14_arm64.ipa`（4.4.14 / build 101081，纯 ARM64），
解压到 `/tmp/terraria_arm64_app/Payload/Terraria.app`，隔离存档
`/tmp/terraria_arm64_docs`（运行前清空重建），`POMEHLE_ARM64_DEEP_FOUNDATION=0`
（deep-off），打开 `POMEHLE_ARM64_UNKNOWN_TRACE=1`。此前的 §20 已修复 PlayFabParty
#313 的 libc++ `std::string` 路径；本轮首先遇到的是独立故障：

- 崩溃在 `UnityFramework` module initializer #21 `0x200159e68`（RVA
  `0x159e68`）内部的 RVA `0x158df8`：
  `str x20, [x9, x8, lsl #3]`，`last fault: write64 at 0x1800000000`；
  `x20=0x800c63010`、`x8=0x200000000`、`TPIDRRO_EL0=0x800000000`。
- 在 `Mem64::write_u8` / `bus_write64` 临时埋点（已还原）后，`run17` 日志给出
  对象指针来源：PC `0x200159d38` 先向 `[0x2027ef4b8]` 写 `0xffffffffffffffff`，
  PC `0x200159d54` 再向同一地址写 `0x200000000`。
- 反汇编 `/tmp/unity_arm64`（`image_base=0x200000000`）确认：
  - `0x159d38` 是该局部静态对象（`0x2027ef4b8`）的构造函数：
    `str -1, [x0]`（字段 0），随后 `bl 0x6f1530`，再 `str x0, [x8], #8`
    把包装器返回值写入字段 8。该字段是 `pthread_key_t`。
  - `0x6f1530` 包装器把栈上 8 字节 out 参数 `sp+8` 传给
    `_pthread_key_create`（GOT stub `0x21ca770`），成功后用
    `ldr x0, [sp, #8]` 一次性读回 8 字节 key（实现是 64 位 `pthread_key_t`）。
  - 旧的 ARM64 HLE `_pthread_key_create` 只把 32 位 key 写 4 字节，栈上高 4
    字节残留 `0x00000002`，于是构造器写入 `0x0000000200000000`（即
    `0x200000000`）。
  - `0x158de8` 从 `[0x2027ef4b8]` 读出该 key，`0x158df0` 取
    `TPIDRRO_EL0`，`0x158df4` 清低 3 位，`0x158df8` 按
    `pthread_self + key*8` 写 TSD 槽；代入 `0x800000000 + 0x200000000*8`
    得到 `0x1800000000`，正好是 fault 地址。
- 宿主校验与此一致：宿主 macOS `sizeof(pthread_key_t)=8`；宿主
  `pthread_key_create` 实测返回 `0x102/0x103/0x104`；`libsystem_pthread.dylib`
  的 `_pthread_getspecific` 直接 `mrs TPIDRRO_EL0; ldr [x8, key, lsl #3]`，
  动态 key 从 `0x100` 起、有效到 `0x2ff`。
- 因此本轮首个 ABI 缺口不是 `std::string` 或 `logic_error::what`，也不是
  “没有绑定符号”；绑定到 trampoline 但 HLE 只实现了 4 字节 key，后续 guest
  按 Darwin 真实布局解释返回值即崩溃。

### 23.2 最小通用修复

在 `src/arm64_session.rs`（不按包名/游戏特判，不改 IPA）：

- **pthread key ABI**：
  - `next_pthread_key` 改为 `u64`，从 `0x100` 起；`GUEST_PTHREAD_SIZE = 0x2000`
    覆盖 `0x300` 个 8 字节 TSD 槽（原 `0x200` 不够），`Arm64Session::new` 与
    `_pthread_self` 懒创建都分配 `0x2000` 字节。
  - `_pthread_key_create` 写满 8 字节小端 key；`key >= 0x300` 返回 `EAGAIN(35)`；
    空 out 指针不再写内存，返回 0；destructor 参数暂不调用（原型无线程退出）。
  - `_pthread_key_delete` 清 `[pthread_self + key*8]` 8 字节；越界 key 返回
    `EINVAL(22)`。
  - `_pthread_getspecific` / `_pthread_setspecific` 改为直接读写
    `pthread_self + key*8` 的 guest 内存（不再用旧的独立 `HashMap`），无效 key
    返回 0 / `EINVAL`；移除旧 `pthread_key_values` 映射。`_pthread_self` 返回的
    guest pthread 结构首位与 `TPIDRRO_EL0` 一致。
- **`_realloc` / `_malloc_size`**：修复 key 后 `run18` 立即遇到新的独立缺口：
  UnityFramework RVA `0x15eca4` 调 `_realloc(0x800ca1020, 0x37)`、
  `0x160c44` 调 `_malloc_size(0x800ca1030)` 均走 unknown 返回 0，随后
  RVA `0x15f32c` 的 `ldr x8,[x26]` 在 `x26=0` 处 `read64 at 0x0`。
  - 新增 `heap_allocations: BTreeMap<u64, u64>`，在 `alloc_heap` 返回前登记
    `start -> size`。
  - `_realloc(ptr, size)`：`ptr == 0` 等价 `malloc`；`size == 0` 返回 0；已知
    guest 指针则在 bump 堆分配新块并复制 `min(old_size, size)`（bump 堆不回收
    旧块，语义对 guest 等价）；未知指针在 trace 开启时记录并返回 0。支持
    alignment 16。
  - `_malloc_size(ptr)` 返回登记请求大小（未登记返回 0）。
- 新符号加入 `is_known_arm64_hle_symbol()` 及 trace 断言；其他 libc++/pthread/
  Swift/Metal 符号仍保持未知，不顺手扩展。
- 上述修复后 `run22` 不再在 `0x158df8` 或 `0x15f32c` 崩溃。

### 23.3 同 iOS ARM64 ABI 的自制测试

`tests/arm64_posix_app/main.c` 用真实 iOS ARM64 SDK clang 编译（见
`build.sh`），本轮扩展并重跑：

- **pthread key 布局**：预填两个 8 字节栈槽为 `0x1122334455667788` /
  `0xaaaaaaaaaaaaaaaa`，调用 `pthread_key_create` 后断言高 4 字节被清零、key
  落在 `0x100..=0x2ff` 且单调递增；用内联 `mrs TPIDRRO_EL0` 得到
  `slots = (tp & ~7)`，直接检查 `slots[key]` 与
  `pthread_getspecific/setspecific` 交叉一致；`pthread_key_delete` 后断言
  `slots[key] == 0`。
- **realloc / malloc_size**：`realloc(NULL, 32)`、扩容与缩容内容保留、
  `malloc_size` 返回 `>=` 请求大小、释放后不崩溃。
- Rust 测试 `arm64_posix_memalign_pthread_and_mach_time_abi` 的 trace 断言新增
  `_pthread_key_create`、`_pthread_key_delete`、`_pthread_getspecific`、
  `_pthread_setspecific`、`_realloc`、`_malloc_size`。

```sh
cd /Users/wesley/Documents/PomeHLE
./tests/arm64_posix_app/build.sh
POMEHLE_ARM64_EXPERIMENTAL=1 CMAKE_POLICY_VERSION_MINIMUM=3.5 cargo test --lib \
  arm64_posix_memalign_pthread_and_mach_time_abi -- --nocapture
```

结果：**1 passed**（`arm64-s23-posix-abi.log`，构建日志
`arm64-s23-posix-app-build.log`）。

### 23.4 构建与 Terraria 同包复测

```sh
cd /Users/wesley/Documents/PomeHLE
export PATH="/opt/homebrew/opt/rustup/bin:/opt/homebrew/opt/llvm@22/bin:/opt/homebrew/bin:/Users/wesley/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin:$PATH"
rustfmt --edition 2021 --check src/arm64_session.rs
CMAKE_POLICY_VERSION_MINIMUM=3.5 cargo build
# 最终 target/debug/PomeHLE SHA-256:
# 583e4a2b2ed7e3ba2621daf99ba84ee552b8d28ad06f9b18cc99a9e711e89ecc
rm -rf /tmp/terraria_arm64_docs && mkdir -p /tmp/terraria_arm64_docs
POMEHLE_ARM64_UNKNOWN_TRACE=1 POMEHLE_ARM64_DEEP_FOUNDATION=0 \
POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_WINDOW=1 \
POMEHLE_ARM64_DOCUMENTS=/tmp/terraria_arm64_docs \
POMEHLE_ARM64_APP_BUNDLE=/tmp/terraria_arm64_app/Payload/Terraria.app \
  target/debug/PomeHLE /tmp/terraria_arm64_app/Payload/Terraria.app \
  > /tmp/s23-terraria-run22.log 2>&1
```

实际到达阶段（只声明日志证明的阶段，rc=1）：

- **PlayFabParty：完整加载、321 个 module initializer 全部返回。**
  `#313`（`0x203298184`）进入并正常推进到 `#314`，`#321`（`0x2033ab050`）
  进入并返回；`loaded framework ... PlayFabParty ... load_address=0x203000000
  rebased=20290 objc_classes=1 bound=2779 direct=43
  first_missing=Some("__ZNKSt11logic_error4whatEv") module_initializers=321
  principal="AudioFocusHandleObjC"`。§20 的 `#313` 路径保持正常，旧
  `write64 at 0x1800000000` 已消失。
- **UnityFramework：完整加载、566 个 module initializer 全部返回。**
  `#313`（`0x200439930`）进入并推进到 `#314`，`#566`（`0x2008b79a8`）进入并
  返回；`loaded framework ... UnityFramework ... load_address=0x200000000
  slide=0x200000000 rebased=189997 objc_classes=61 bound=2235 direct=734
  first_missing=Some("_NDR_record") module_initializers=566
  principal="UnityFramework"@0x20269c2e0`。
- **已进入 `runUIApplicationMainWithArgc:argv:` 与 `frameworkWarmup:argv:`。**
  `NSBundle -principalClass` 返回 `UnityFramework@0x20269c2e0`；最终错误栈
  明确为 `Guest -[runUIApplicationMainWithArgc:argv:] at 0x2000159ac failed:
  Guest -[frameworkWarmup:argv:] at 0x200015968 failed: ...`，说明两层方法都已
  调用；随后读到 `Data/boot.config`（49 字节）、输出 UnityMemory 配置并尝试创建
  `EnlightenRuntime.m_TCSHandle` 线程。
- **尚未进入 Unity 游戏主循环/首屏，未验证窗口或可玩性。** 进程随后在
  `_dispatch_semaphore_wait` 报错退出（rc=1），没有首帧/黑窗可验收，不宣称
  Unity 已启动。

**下一独立阻塞（本轮只记录，未修）：**

- `frameworkWarmup` 在创建 Enlighten 线程时调用未知 `_pthread_create`：
  `lr=UnityFramework+0x29f2a4`，参数 `out=0x800e65a58`、`attr=0x7000ffd10`、
  `start=0x20029d580`、`arg=0x800e65a50`；相邻的 `_pthread_attr_init` /
  `_pthread_attr_setschedpolicy` / `_pthread_attr_setschedparam` /
  `_pthread_attr_destroy` / `_pthread_getschedparam` 也未实现。
- `start=0x20029d580` 的 trampoline 会从 `arg+0x18` 取参数、`arg+0x20` 取
  callback（`0x200216c9c`）并调用到 `0x200210c28` 的 Enlighten worker loop；
  该循环不是一次性函数，依赖线程并发/调度，不能用伪造返回值或返回 `EAGAIN`
  绕过（临时试过返回 `EAGAIN(35)`，guest 忽略返回值后仍死等同一 semaphore，
  已还原）。
- 主线程最终阻塞在
  `_dispatch_semaphore_wait: semaphore 0x800e65bb0 wait at pc 0x500001b58
  (lr UnityFramework+0x6f13f0) would block forever with no queued guest work`。
  因此下一项需要实现真正的 guest pthread 创建与协作式线程调度（或等价线程
  执行模型），不是继续补零散 libc++/Swift/Metal 符号。
- 证据：`dev-docs/arm64-evidence/arm64-s23-terraria-framework.log`（完整）、
  `arm64-s23-terraria-unknown.log.gz`（同次 unknown trace）、
  `arm64-s23-terraria-rootcause.log`（写点与指针来源摘录）。

### 23.5 回归结果

| 项目 | 实际命令/开关 | 结果 |
| --- | --- | --- |
| `cargo test --lib` | `POMEHLE_ARM64_EXPERIMENTAL=0 CMAKE_POLICY_VERSION_MINIMUM=3.5 cargo test --lib` | **457 passed / 0 failed / 20 ignored**（0.64s，`arm64-s23-cargo-test-lib.log`） |
| 自制 POSIX/pthread key/mach/realloc ABI | 见 §23.3；`POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_posix_memalign_pthread_and_mach_time_abi -- --nocapture` | **1 passed**（`arm64-s23-posix-abi.log`） |
| 自制 dispatch semaphore ABI | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_dispatch_semaphores_match_libdispatch_abi -- --nocapture` | **1 passed**（`arm64-s23-dispatch-abi.log`） |
| 自制 abort ABI | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_abort_stops_execution_with_call_site -- --nocapture` | **1 passed**（`arm64-s23-abort-abi.log`） |
| Tiny.framework（含重复加载/坏包） | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_embedded_framework_loads_tiny_framework -- --nocapture` | **1 passed**（`arm64-s23-tiny-framework.log`） |
| 最小 ARM64 App 一次触摸 | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib minimal_arm64_ios11_app_launches_and_handles_touch -- --ignored --nocapture` | **1 passed**；`main returned 0`，`touchCount after one touch: 1`（`arm64-s23-minimal-app.log`） |
| Fieldrunners ARM64 严格冷启动→选图 | `POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app POMEHLE_ARM64_TEST_DOCUMENTS=/tmp/fr-arm64-s23-deep-off-docs-0 cargo test --lib arm64_session::game_tests::arm64_fieldrunners_strict_cold_start_reaches_map_selection -- --ignored --exact --nocapture --test-threads=1` | **PASS**，83s（`arm64-s23-fieldrunners-strict-cold_start_reaches_map_selection.log`；测试自身清空并重建 `/tmp/pomehle-arm64-map-selection-docs`） |
| Fieldrunners ARM64 严格进图可见 | 同上，测试名 `arm64_fieldrunners_strict_start_draws_visible_map`，docs 目录 `...-docs-1` | **PASS**，172s（`arm64-s23-fieldrunners-strict-start_draws_visible_map.log`；测试自身清空并重建 `/tmp/pomehle-arm64-visible-map-docs`） |
| Fieldrunners ARM64 严格落塔 | 同上，测试名 `arm64_fieldrunners_strict_tower_placement`，docs 目录 `...-docs-2` | **PASS**，324s（`arm64-s23-fieldrunners-strict-tower_placement.log`；使用隔离 `/tmp/fr-arm64-s23-deep-off-docs-2`） |
| Fieldrunners ARM64 严格拒绝同格 | 同上，测试名 `arm64_fieldrunners_strict_tower_rejection`，docs 目录 `...-docs-3` | **PASS**，295s（`arm64-s23-fieldrunners-strict-tower_rejection.log`；使用隔离 `/tmp/fr-arm64-s23-deep-off-docs-3`） |
| 同包默认 ARMv7 Fieldrunners 真实窗口 | 不设任何 `POMEHLE_ARM64_*`（`env -u ...`）；临时 cwd `/tmp/pomehle-s23-fr32`（仅软链 `PomeHLE_dylibs`/`PomeHLE_fonts`，隔离 sandbox）运行最终二进制；对 `495,286 480x352` 窗口截屏，点击 upsell 的 CANCEL 后重截 | **PASS**；日志 `Loading armv7 slice for "Fieldrunners"`、Version 1.8.180368、有效 iOS 11.2（profile 11.2, Darwin 17.3.0）；窗口标题 `Fieldrunners (PomeHLE v1.6.0)`，标题页正常（`arm64-s23-fieldrunners-armv7-window.log/.png`） |
| ARMv6 HoldEm 真实窗口 | 不设任何 `POMEHLE_ARM64_*`；临时 cwd `/tmp/pomehle-s23-th32` 运行最终二进制 | **未通过环境前置校验**：二进制为 `Mach-O executable arm_v6` 且日志确认 `Loading armv6 slice for "HoldEm"`，但 `/tmp/th_inspect` 仅含 `HoldEm` 与 `Info.plist` 两个文件，复跑仍 panic `Attempted null-page access at 0x0 (0x1 bytes)`（PC `0x4481c`，LR `0xbe37`），与 §22 相同；缺完整 HoldEm IPA/资源，未定位为代码回归（`arm64-s23-holdem-armv6-window.log`、`arm64-s23-holdem-files.txt`） |
| 格式检查 | `rustfmt --edition 2021 --check src/arm64_session.rs`、`src/cpu/arm64.rs` | **通过**（`arm64-s23-rustfmt-check.log`） |

说明：Fieldrunners 四个测试按完整测试名逐个显式运行，未使用宽泛 `strict` 过滤，
未混入已知过时诊断；cold/visible 测试按原有实现自行清空固定 docs 目录，tower
两项使用本轮新建的隔离 docs 目录。实验开关默认关闭、双架构默认 ARMv7 未改；
未改动真实存档、未改动原 IPA、未提交、未推送。

### 23.6 证据归档

`dev-docs/arm64-evidence/` 下本轮新增：

- `arm64-s23-build.log`（最终构建）
- `arm64-s23-binary-sha256.txt`（最终 `target/debug/PomeHLE` 校验和）
- `arm64-s23-cargo-test-lib.log`
- `arm64-s23-rustfmt-check.log`
- `arm64-s23-posix-app-build.log`、`arm64-s23-posix-abi.log`
- `arm64-s23-dispatch-abi.log`、`arm64-s23-abort-abi.log`
- `arm64-s23-tiny-framework.log`、`arm64-s23-minimal-app.log`
- `arm64-s23-terraria-framework.log`、`arm64-s23-terraria-unknown.log.gz`、
  `arm64-s23-terraria-rootcause.log`
- `arm64-s23-fieldrunners-summary.txt`
- `arm64-s23-fieldrunners-strict-cold_start_reaches_map_selection.log`、
  `arm64-s23-fieldrunners-strict-start_draws_visible_map.log`、
  `arm64-s23-fieldrunners-strict-tower_placement.log`、
  `arm64-s23-fieldrunners-strict-tower_rejection.log`
- `arm64-s23-fieldrunners-armv7-window.log` / `.png`
- `arm64-s23-holdem-armv6-window.log`、`arm64-s23-holdem-files.txt`
- `arm64-s23-git-status.txt`
- 测试源码：`tests/arm64_posix_app/`（本轮扩展 pthread key/realloc 用例）。

### 23.7 本轮未测/未修

- **未进入 Unity 游戏主循环/首屏**：Terraria 到达
  `runUIApplicationMainWithArgc:argv:` / `frameworkWarmup:argv:` 并完成
  PlayFabParty 321 与 UnityFramework 566 个初始化器，但随后在
  `EnlightenRuntime.m_TCSHandle` 的 `_pthread_create` 与
  `_dispatch_semaphore_wait` 阻塞处退出；未拿到首帧/窗口，也未在 deep-on 下复跑。
- **下一阻塞未修**：需要 guest pthread/协作式线程执行模型，以及
  `pthread_attr` / `getschedparam` 等相邻语义；未顺手补完整 libc++、Swift 或
  Metal。
- **ARMv6 HoldEm 未有效复测**：当前 `/tmp/th_inspect` 为缺资源的临时解压包
  （仅 2 个文件）；需要完整 HoldEm IPA 后才能重做该项回归。
- 未修改原 IPA、真实存档；未提交、未推送；需要用户操作的设备项按要求跳过。

## 24. ARM64 Terraria：IL2CPP 元数据加载、Unity 启动与渲染 API 阻塞

本轮从 §23 的基线继续：Terraria 4.4.14 / build 101081（纯 ARM64、deep-off、
隔离存档 `/tmp/terraria_arm64_docs`）已经越过 PlayFabParty 321 个和
UnityFramework 566 个模块初始化器，但停在 `_pthread_create` 与
`_dispatch_semaphore_wait`。本轮只沿真实日志调用链补齐最小通用 HLE / ABI
语义，没有按游戏或 Bundle ID 特判，也没有跳过初始化器、伪造返回值或改动 IPA。

### 24.1 根因证据与修复

1. **IL2CPP 打开 `global-metadata.dat` 但读到全零**（run10–run15）
   - 补齐 `_access`、`_dup`、`std::__1::basic_string` 拷贝赋值、`_strncmp`、
     `_strlcpy`、`_strcpy` 等基础符号后，首次成功打开
     `Data/Managed/Metadata/global-metadata.dat`；随后仍然在
     `UnityFramework+0x862280`（`il2cpp_assembly_get_image`）读取空指针崩溃。
   - `POMEHLE_ARM64_IL2CPP_TRACE=1` 显示 `UnityFramework+0x28e5f28` 的 codegen
     module 计数为 0；运行期确认 `+0x891594` 的 MetadataLoader 调用
     `_open`（fd=5）后紧接 `_mmap(addr=0, len=0x767000, prot=1, flags=1)`
     （文件映射，不是 `MAP_ANON`）。旧 `_mmap` 无条件分配清零匿名内存，没有把
     文件内容读入 guest 地址，metadata header 全 0，导致模块向量为空。
   - 修复：`_mmap` 仅对 Darwin `MAP_ANON (0x1000)` 清零；否则用
     `try_clone` 的 fd 按 offset seek 并读入最多 length 字节写入返回的 guest
     地址。重跑后 `[il2cpp-data] ... 0x2028e5f28=0x1f0000001f`，metadata
     解析开始推进（version 0x1d，文件大小 0x766ea0）。

2. **IL2CPP 初始化链的 libc++ / 线程缺口**（run15–run24）
   - `basic_string`：补齐 `reserve`、`append`（char*、char*+len、count/c）、
     `assign`、`compare(substr,char*,len)`、`resize`，以及本轮新增的子串拷贝
     构造 `C1ERKS5_mmRKS4_` 与 `rfind(char, pos)`。仍使用 libc++ 的 24 字节
     guest 布局（SSO byte23 bit7 与 long ptr/size），不套用宿主布局。
   - 文件与字符串：补齐 `_open/_read/_write/_close/_lseek/_fstat/_access/_dup`、
     `__NSGetExecutablePath`、`_strncmp/_strcpy/_strncpy/_strcat/_strlcpy`、
     `_stat/_lstat`、`_time`，以及通过 `call_guest` 调用 guest comparator 的
     `_bsearch`。
   - 线程：新增协作式 condvar（`_pthread_cond_init/destroy/wait/signal/broadcast`，
     generation 计数）、`_pthread_get_stackaddr_np/_pthread_get_stacksize_np/
     _pthread_setcancelstate`、`_mach_thread_self/_mach_port_deallocate` 等；
     修复了 Boehm GC 因 guest 线程栈基址缺失打印
     `Bad stack base in GC_register_my_thread` 后 `abort()` 的问题。
   - 其余小缺口：`___tolower/___toupper`、`_clock_gettime_nsec_np`、
     `_clock_getres`、`_setenv`、`_sched_get_priority_min/max` 返回有效值、
     `_getenv/_clock/_signal`；`___assert_rtn` 改为按 noreturn 语义返回错误，
     不再让 guest 继续执行到断言后的非法指令。

3. **`_stat` 未写 Darwin stat 导致 24GB 假分配**（run24，根因已修）
   - run24 日志最后出现未知 `_stat`（`pc=0x500000be0`，返回点
     `UnityFramework+0x28e518`，参数 `statbuf=0x7000ff130`）。未知 HLE 分支
     只返回 0 不填出参，调用方从栈垃圾读到大尺寸，随后
     `ARM64 guest heap exhausted (used 107 MiB of 256 MiB, request 25769813096
     bytes at pc 0x5000009bc)`。
   - 修复 `_stat/_lstat` 填写 144 字节 Darwin arm64 `struct stat`（mode @4、
     size @96、blksize @112），成功返回 0，失败写 guest errno 并返回 -1；
     同时补上 `_tolower` 等相邻解析依赖。run25 立即越过该点并完成 IL2CPP
     初始化与 `data.unity3d` 加载。

### 24.2 Terraria 复测：实际到达的阶段

复现命令（最终二进制，隔离存档，Terraria 4.4.14 / build 101081 纯 ARM64）：

```sh
export PATH="/opt/homebrew/opt/rustup/bin:/opt/homebrew/opt/llvm@22/bin:/opt/homebrew/bin:/Users/wesley/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin:$PATH"
CMAKE_POLICY_VERSION_MINIMUM=3.5 cargo build
rm -rf /tmp/terraria_arm64_docs && mkdir -p /tmp/terraria_arm64_docs
POMEHLE_ARM64_THREAD_TRACE=1 POMEHLE_ARM64_UNKNOWN_TRACE=1 \
POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_EXPERIMENTAL=1 \
POMEHLE_ARM64_WINDOW=1 POMEHLE_ARM64_DOCUMENTS=/tmp/terraria_arm64_docs \
POMEHLE_ARM64_APP_BUNDLE=/tmp/terraria_arm64_app/Payload/Terraria.app \
  target/debug/PomeHLE /tmp/terraria_arm64_app/Payload/Terraria.app
```

- **PlayFabParty**：映射并绑定 `PlayFabParty.framework`（16,360,256 字节，
  load_address `0x203000000`），321 个模块初始化器全部进入并完成；首个未解析
  的 `__ZNKSt11logic_error4whatEv` 未再触发本次崩溃（按日志仅记录为未解析项）。
- **UnityFramework**：映射并绑定 `UnityFramework.framework`（43,418,384 字节，
  load_address `0x200000000`），566 个模块初始化器全部进入并完成；IL2CPP
  完成 `global-metadata.dat` 解析，UnityMemory 参数初始化，并打印
  `Loading player data from .../Data/data.unity3d`。
- **是否真正进入 `runUIApplicationMainWithArgc:argv:`**：是。日志错误链明确
  为 `runUIApplicationMainWithArgc:argv:`（`0x2000159ac`）→
  `application:didFinishLaunchingWithOptions:`（`0x2000110a8`）→
  `selectRenderingAPI`（`0x200016214`）→ 断言失败。
- **下一个独立阻塞（未修，属于 Metal 渲染路径）**：
  `[NSBundle] +bundleWithPath: "/System/Library/Frameworks/Metal.framework"
  failed: missing Info.plist`，随后
  `___assert_rtn SelectRenderingAPIImpl UnityAppController+Rendering.mm:208: false`。
  最终报错：
  `arm64 guest assertion failed at pc 0x5000006d0: SelectRenderingAPIImpl UnityAppController+Rendering.mm:208: false`。
  这是 Terraria 4.4.14（Info.plist `Required device capabilities: arm64, metal,
  gamekit`）走 Metal-only 渲染选择的真实缺口；按本轮约束不顺手补完整 Metal、
  Swift 或 libc++。**尚未进入 Unity 游戏主循环/首帧/窗口，不能算 Unity 启动或
  可游玩。**
  - 进一步静态核对（`arm64-s24-terraria-metal-only.txt`）：`selectRenderingAPI`
    （`UnityFramework+0x16214`）要求 `SelectRenderingAPIImpl`（`+0x617cdc`）
    返回 `w0=4`（Metal），随后强制查找 `Metal.framework` bundle，再通过
    `dlopen(NULL, 5)` / `dlsym("MTLCreateSystemDefaultDevice")` 取函数并调用；
    bundle 或 device 为 nil 都直接跳到同一断言。二进制包含
    `GfxDeviceMetalBase` / `GfxDeviceMetal` / `PresentMTL` / `MetalHelper`，
    没有任何 `GfxDeviceGLES`/`PresentGLES`/`UnityGLES` 或 `_gl*` 导入，且断言
    字符串为 `UnitySelectedRenderingAPI() == apiMetal`。因此该包没有 OpenGL ES
    渲染回退，真正进入可玩画面必须新增 ARM64 Metal 兼容/翻译层，不是继续补
    libc++ 或 HLE 基础函数能越过的阻塞。

### 24.3 本轮补充的自制同 ABI 测试

- `tests/arm64_cpp_string_app/main.cpp`（iOS ARM64 SDK、`-nostdlib++` 编译）：
  在原有短/长字符串、拷贝独立所有权、析构、相邻内存 guard 基础上，新增子串
  拷贝构造 `std::string(src, pos, n)`（长/短两种表示）与 `rfind(char,pos)`
  （命中、限制 pos、npos、短串）测试，并确认导入符号确为
  `__ZNSt3__112basic_string...C1ERKS5_mmRKS4_` 与 `...5rfindEcm`。
- `tests/arm64_posix_app/main.c`（真实 iOS SDK 编译）：新增
  `open/read/lseek/close` 真实字节往返与 `stat`（真实文件 size/mode、
  不存在路径返回 -1 且 errno=ENOENT）测试。

### 24.4 回归结果

| 项目 | 命令/说明 | 结果 |
|---|---|---|
| `cargo test --lib` | `POMEHLE_ARM64_EXPERIMENTAL=0 CMAKE_POLICY_VERSION_MINIMUM=3.5 cargo test --lib` | **457 passed / 0 failed / 20 ignored**（`arm64-s24-cargo-test-lib.log`） |
| 自制 C++ basic_string ABI | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_cpp_basic_string_abi -- --nocapture` | **PASS**（退出码 0，`arm64-s24-cpp-string-abi.log`） |
| 自制 POSIX/pthread/mach 文件 ABI | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_posix_memalign_pthread_and_mach_time_abi -- --nocapture` | **PASS**（退出码 0，`arm64-s24-posix-abi.log`） |
| dispatch semaphore ABI | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_dispatch_semaphores_match_libdispatch_abi -- --nocapture` | **PASS**（`arm64-s24-dispatch-abi.log`） |
| abort ABI | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_abort_stops_execution_with_call_site -- --nocapture` | **PASS**（`arm64-s24-abort-abi.log`） |
| Tiny.framework（含重复加载/坏包） | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib arm64_embedded_framework_loads_tiny_framework -- --nocapture` | **PASS**（`arm64-s24-tiny-framework.log`） |
| 最小 ARM64 App 一次触摸 | `POMEHLE_ARM64_EXPERIMENTAL=1 cargo test --lib minimal_arm64_ios11_app_launches_and_handles_touch -- --ignored --nocapture` | **PASS**（`arm64-s24-minimal-app.log`） |
| Fieldrunners ARM64 严格冷启动→选图 | `POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_DEEP_FOUNDATION=0 POMEHLE_ARM64_APP_BUNDLE=/tmp/fr_inspect/Payload/Fieldrunners.app POMEHLE_ARM64_TEST_DOCUMENTS=/tmp/fr-arm64-s24-deep-off-docs-0 CMAKE_POLICY_VERSION_MINIMUM=3.5 cargo test --lib arm64_session::game_tests::arm64_fieldrunners_strict_cold_start_reaches_map_selection -- --ignored --exact --nocapture --test-threads=1` | **PASS**，rc=0，85s（`arm64-s24-arm64_fieldrunners_strict_cold_start_reaches_map_selection.log`） |
| Fieldrunners ARM64 严格进图可见 | 同上，测试名 `arm64_fieldrunners_strict_start_draws_visible_map`，docs 目录 `...-docs-1` | **PASS**，rc=0，172s（`arm64-s24-arm64_fieldrunners_strict_start_draws_visible_map.log`） |
| Fieldrunners ARM64 严格落塔 | 同上，测试名 `arm64_fieldrunners_strict_tower_placement`，docs 目录 `...-docs-2` | **PASS**，rc=0，325s（`arm64-s24-arm64_fieldrunners_strict_tower_placement.log`） |
| Fieldrunners ARM64 严格拒绝同格 | 同上，测试名 `arm64_fieldrunners_strict_tower_rejection`，docs 目录 `...-docs-3` | **PASS**，rc=0，296s（`arm64-s24-arm64_fieldrunners_strict_tower_rejection.log`）；四项逐一显式 `--exact` 运行，未用宽泛 `strict` 过滤，汇总见 `arm64-s24-fieldrunners-summary.txt` |
| 同包默认 ARMv7 Fieldrunners | 不设 `POMEHLE_ARM64_*`，隔离 cwd `/tmp/pomehle-s24-fr32`；日志 `Loading armv7 slice for "Fieldrunners"`、iOS 11.2、窗口 `495,286 480x352` 标题 `Fieldrunners (PomeHLE v1.6.0)`，截图 `arm64-s24-fieldrunners-armv7-window.png` | **PASS**（`arm64-s24-fieldrunners-armv7-window.log`） |
| ARMv6 HoldEm | 不设 `POMEHLE_ARM64_*`，隔离 cwd `/tmp/pomehle-s24-th32` | **未通过环境前置校验**：`Loading armv6 slice for "HoldEm"` 后仍因 `/tmp/th_inspect/Payload/HoldEm.app` 缺完整资源而 `Attempted null-page access at 0x0 (0x1 bytes)`（`arm64-s24-holdem-armv6-window.log`、`arm64-s24-holdem-files.txt`），与 §22/§23 相同，不是本轮代码回归 |
| 格式检查 | `rustfmt --edition 2021 --check src/arm64_session.rs src/cpu/arm64.rs` | **通过**（先 `rustfmt` 格式化本轮改动，随后重建并重跑 quick tests；Fieldrunners/Terraria 日志与重建后二进制逻辑相同，仅调试行号表因空白格式化有差异；`arm64-s24-rustfmt-check.log`、`arm64-s24-build.log`） |

实验开关仍默认关闭、双架构默认 ARMv7；未修改真实存档、原 IPA；未提交、未推送。

### 24.5 证据归档与未测项

`dev-docs/arm64-evidence/` 新增 `arm64-s24-*`：最终 Terraria 日志
`arm64-s24-terraria-framework.log`（run26，2766 行）、修正断言前日志
`arm64-s24-terraria-before-assert-fix.log`（run25）、`_stat` 崩溃日志
`arm64-s24-terraria-il2cpp-heap-exhausted.log.gz`（run24）、构建产物
`arm64-s24-binary-sha256.txt`、quick 回归与 Fieldrunners 日志、ARMv7 窗口日志
与截图、HoldEm 日志与文件清单、git status。

未测/未修：Terraria 未进入游戏场景、没有首帧/窗口，不宣称 Unity 已启动可玩；
下一阻塞为 Metal 渲染路径（见 §24.2）；未实现完整 libc++、Swift 或 Metal；
ARMv6 HoldEm 因本地仅有不完整临时包无法有效复测；deep-on 未复测。

## 25. 2026-12-21 Terraria 4.4.14 ARM64：FMOD 音频链路、`_qsort` 修复与可玩验收

- 游戏在 §24 之后已能通过 Metal 兼容层进入已有世界；本轮补齐 FMOD 初始化所需的
  AudioToolbox 最小层（`_AudioComponentFindNext` / `_AudioComponentInstanceNew` /
  `_AudioUnitSetProperty` / `_AudioUnitInitialize` / `_AudioOutputUnitStart` 等），
  在 `arm64_session.rs` 用 OpenAL Soft 以 `AL_FORMAT_STEREO16` 实时播放 guest
  渲染回调（UnityFramework `+0x7d7814`）输出的 PCM，并加 `AVAudioSession` HLE
  类（`sampleRate` 按头文件返回 `double`）。
- 音频泵调度修正为落后超过 3 个块时长就重同步，稳定约 48 块/秒（24 kHz、512 帧）。
- 补齐 libm/运行时 HLE：`sincos`/`sincosf`（HFA 返回）、`exp10`/`exp2f`/`ldexp`/
  `logb`/`modf`/`scalbn`、`arc4random_buf`、`strstr`、`strtol`/`strtoul`、`nanosleep`、
  `std::mutex`（复用 guest mutex 状态）、`_qsort`（堆排序 + guest comparator 回调）。
  **关键发现**：菜单音频长期呈宽带噪声（硬削 65%、diff/rms 1.3–1.7）的根因是
  `_qsort` 未被 HLE（未知 SVC 返回 0 且不排序），补齐后标题曲 PCM 变为以 1 kHz
  以下为主的谐波谱（削波 0%，diff/rms 0.13–0.71，频谱图出现清晰泛音线）。
- 运行验证（`/tmp/terraria_launch_audio.sh run218`，隔离 docs，原 IPA 只读）：
  - 标题曲完整播放约 109 s（Overworld 自然长度）；进入世界约 2 分钟后白天曲与
    跳跃等音效出现（峰值 2.3k–12k，无削波）；世界曲会间隔静音后再次出现，与
    Terraria iOS 已知的音乐循环停止反馈一致；继续游玩时 34–36 fps。
  - 实际操作验收：进入已有世界（Hero，100 HP）、左右移动/跳跃、持铜镐挖掘泥土并
    拾取（快捷栏出现泥土 ×2）、打开背包（合成/装备栏完整）、受到敌怪伤害（生命
    数值与心形同步变化）与自然回血、昼夜天色变化、首次自动存档（`config.json`、
    `VirtualControls.json`、`InterfaceProfiles.json`、`Worlds/*.wld` 2993103→2996552
    字节、`Players/Hero.plr` 均更新），全程无崩溃。
  - 回归启动（run219，全新 docs）标题音乐仍正常播放，确认 `_qsort` 改动无回归。
  - 未改动 ARMv7 默认路径与实验开关默认值；未提交、未推送。

### 25.1 证据

- 截图：`arm64-s25-world-start.png`（世界加载完成）、`arm64-s25-mining-dirt.png`
  （镐子挥动与泥土入包）、`arm64-s25-inventory.png`（背包/合成界面）、
  `arm64-s25-chat-input.png`（聊天输入框）、`arm64-s25-hud-life.png`（生命数值）。
- 日志：`arm64-s25-terraria-run218-tail.log`（关键事件摘录）。
- 音频分析：`arm64-s25-audio-analysis.txt`（标题曲/世界曲分段 RMS、频段占比、
  削波与频谱图 `/tmp/spec_world.png`）。

### 25.2 已知限制（不影响可玩）

- 世界加载约 2–2.5 分钟（主要耗在 “Settling liquids 99%”），进入后 34–36 fps。
- 世界音乐在曲目结束后有一段静音再恢复，与官方 iOS 版反馈的音频循环问题一致，
  属游戏自身行为而非宿主音频输出中断（静音期间音频泵仍以 48 块/秒运行）。
- 存档 `config.json` 中浮点设置项（音量/灵敏度等）被游戏写为 0.0，但本次未确认会
  影响再次启动时的实际音量（隔离脚本每次重置 docs）。
- 未在 Android/真机复测；未运行全量 `cargo test`（本轮只重建 release 并做上述实机
  窗口验证）。

## 26. 2026-12-21 Terraria 4.4.14 ARM64：Android 入口、可移植 Metal→GLES、HLE 性能优化与华为真机可玩验收

- Android ARM64 入口：`Arm64Session::experimental_enabled()` 在 Android 恒为真，`lib.rs`
  仅在 `bundle_is_arm64_only(bundle_path)` 时进入 `arm64_window::run`（32 位 ARM 路径
  不变）；guest Documents 目录在 Android 默认取
  `user_data_base_path()/arm64_documents`。`POMEHLE_ARM64_DOCUMENTS` 仍可覆盖。
- 可移植渲染后端（`src/arm64_metal_gles.rs`，入口在 `src/arm64_window.rs`）：
  `arm64_metal::portable_backend_selected()` 在 Android 恒选 GLES3.0（macOS 需显式
  `POMEHLE_ARM64_METAL_BACKEND=gles` 走 GL 3.3 core），把 Unity 的 Metal 调用翻译为
  GLES，帧由 `present_arm64_frame` 上传为纹理呈现。Metal 直连仅 macOS。
- HLE 性能优化（`src/arm64_session.rs`、`src/mem64.rs`，仅 ARM64 实验路径）：
  - 堆分配器 `heap_allocations` 从 BTreeMap 改为 `PtrMap<u64>`（FastIntHasher），
    新增 `heap_free_sizes: BTreeSet<(size, base)>` best-fit 索引，拆分/合并同步维护；
    `POMEHLE_ARM64_HEAP_WATCH` 解析用 `OnceLock` 缓存。新增不零化的
    `alloc_heap_uninit`/`alloc_heap_inner`：`_malloc`/`__Znwm`/`__Znam`/`_posix_memalign`/
    `_realloc` 走回收块不零化，`_calloc` 与需要零化的内部路径仍走 `alloc_heap`。
  - `_strcmp`/`_strlen`/`_memcmp` 改用新增的 `Mem64::page_tail(addr)` 页内切片循环。
  - 调度：`run_worker_thread`/`run_until_return` 不再每轮 SVC 调 `Instant::now()` 与
    `std::env::var`，改每 16 轮查一次时钟（Normal 长切片返回后立即查），
    `POMEHLE_ARM64_RUN_QUANTUM`/`POMEHLE_ARM64_PREEMPT_US` 用 `OnceLock` 缓存。
  - 效果：macOS 本地世界加载 5m31s → 4m19s（分配器/字符串）→ 约 85s（调度），
    in-game 约 55 fps（原 34–36 fps）。
- 华为真机（SUP-AL90a，Android 12/API 31，arm64-v8a，Maleoon 920A，2760×1320）：
  独立品牌包 `org.pomehle.android.arm64fx`（`POMEHLE_BRANDING=arm64fx`，避开同机并发
  会话的 `hyperhlesync` 覆盖/抢前台），APK
  `PomeHLE_arm64fx_test6_Android_AArch64.apk`（75,594,313 B，SHA-256
  `6b5750c54a5373b91d5799aad396d3b18539e03a57eb6941c91991c3ef574e72`）。
  `am start -a org.pomehle.android.action.PLAY -n
  org.pomehle.android.arm64fx/org.pomehle.android.LauncherActivity --es
  org.pomehle.android.APP_PATH <P>/PomeHLE_apps/Terraria.app --es
  org.pomehle.android.BUNDLE_ID com.505games.terraria --es
  org.pomehle.android.APP_NAME Terraria` 启动。
  - 黑屏根因：adb tar 解包的 `arm64_documents` 属主是 shell(2000)，app 进程写
    `OldSaves/Players` 被拒（`System.UnauthorizedAccessException`）后停在 60 fps 黑屏；
    `chmod -R 777` 后恢复（正常用户/启动器创建的目录无此问题）。
  - 真机实测：冷启动约 48s 到标题；选 Hero→Play→真实世界 Play（按钮有时单击只高亮，
    再点一次生效）后约 90s 进入白天世界；日志约 125 行/秒（每帧 5 条 selector 日志）
    ≈ 25 fps；RSS 1.8 G→2.6 G。左摇杆拖动世界/相机平移；攻击史莱姆显示
    `Slime: 16/24` 与伤害数字；玩家 6/100 HP 被击杀显示 `You were slain…` 并自动重生满血；
    游戏写入 `Players/Hero.plr`/`Hero.plr.bak`、`OldSaves/`、`PersistentUserData.dat`；
    右上角暂停气泡弹出模拟器菜单（快进/按键保持/截图/发送问题日志/返回游戏库/继续游戏，
    中文渲染正常），继续游戏恢复；被其他 App 切后台后进程存活并可恢复渲染。
  - 清理了 tar 解包带出的 AppleDouble `._Hero.plr`、`._The_Fabulous_Run_of_Bodies.wld`
    乱码条目（macOS 打包应加 `COPYFILE_DISABLE=1`）。
- 未做/未验证：真机音频（OpenAL Soft 在 Android 输出）、另一种品牌 Android 机复测、
  每帧 5 条 unrecognized selector（CMMotionManager ×3、GCController、UIApplication）
  的桩化、Android 正式包与文档整理、提交与推送。证据见
  `dev-docs/arm64-evidence/arm64-s26-*`（summary、华为/macOS 截图、日志摘录、cargo test 日志）。
- 回归：`cargo test --lib` 459 passed / 0 failed / 20 ignored（更新了一处过时的
  `objc64` release 断言：非 String 对象按现有设计不回收）；`cargo fmt --check` 对这些
  ARM64 未提交 WIP 文件仍有既有差异，未统一格式化。

## 27. 2026-12-22 Terraria 模糊修复（自适应 screen_scale + 直呈）与“世界下方纯黑”复查结论

- 模糊根因：Unity 按 `UIScreen.scale × bounds` 决定 drawable 尺寸，默认 scale=1 时
  480×320 绘制后被拉伸 4.125 倍（华为 2760×1320）。修复：`src/arm64_window.rs`
  Android 默认 `screen_scale = min(display_w/480, display_h/320).clamp(1.0, 4.5)`
  （华为 2760×1320 → 4.125，drawable 1980×1320 与 Window Fit 视口 1:1），可用
  `POMEHLE_ARM64_SCREEN_SCALE` 覆盖；每 5 s `log!` 输出 fps/tick/present/scale。
- 直呈路径：`src/arm64_metal_gles.rs` 的 `DirectPresent`/`init_direct_present`/
  `draw_direct_present` 与 `src/arm64_metal.rs` 的 `HostMetal.direct_present`/
  `latest_present_texture`/`frame_texture`/`drawable_texture`、
  `src/window.rs` 的 `present_arm64_gl_texture` 转发，跳过 CPU 回读+上传（省约
  15 ms/帧）；回退路径复用缓冲/原地翻转/`TexSubImage2D` 缓存。华为真机：标题/选世界
  50–60 fps，世界 21–23 fps（tick ≈38–40 ms），scale 4.125 画面清晰。APK 06:47 构建并
  已装华为验收。
- 任务 #46“世界场景只渲染在顶部 ~186.5 pt、下方纯黑”复查结论：**不是视口裁剪，是
  Terraria 正常的光照表现**。本地 macOS 新建 Small 世界（Spring of Caves，白天日出）：
  世界层铺满 480 pt 宽全屏，地表在 ~53% 屏高处，草下约 5 行土块亮度逐行衰减到纯黑
  （像素采样 158→138→110→82→55→25→0），与真机 1.4.4.9 参照截图
  `/tmp/ref_nxacc.jpg` 的“地表 + 数行渐暗土带 + 下方黑底 + 虚拟控件”完全一致；
  华为截图 `hw_final_04_world.png` 为黄昏（天光低，透入更浅，仅 1–2 行）。逐 draw
  抓帧里所谓“黑色覆盖层”（prog 12，顶点色 (0,0,0,255)）是地下背景墙 tile 在
  light=0 时的合并绘制，tile 颜色 (22,22,22,255) 是 tile×0 光照；全部 draw 共用
  1114×742 全屏 VP，无 scissor/viewport 改变。未改代码，任务 #46 以“非缺陷”关闭。
- 遗留：`arm64_metal_gles.rs` 中为本轮调查加的 `POMEHLE_ARM64_MTL_CAPDRAW`/
  `VERTDUMP_QUADS2`/`TEXDUMP2`/prim+blend 摘要探针保留（均受环境变量门控，默认不生效）。
  本轮复查时华为无线 ADB（192.168.1.38:5555）不在局域网，未能再抓白天真机截图。

## 28. 2026-12-22 ARM64 Vulkan 渲染后端（`POMEHLE_ARM64_METAL_BACKEND=vulkan`）

- 目标与边界：仅作用于 ARM64 实验路径（32 位 ARM 零改动）；保留 macOS 原生 `metal`
  与可移植 `gles` 后端，默认值不变（Android 仍默认 `gles`，macOS 仍默认 `metal`）；
  `POMEHLE_ARM64_METAL_BACKEND=vulkan|gles|metal` 或命令行
  `--arm64-metal-backend=vulkan` 可切换；Vulkan 初始化失败时记录日志并回退 `gles-fallback`。
  不按游戏名或 Bundle ID 加渲染特判。
- 代码结构与接口：
  - `src/arm64_metal.rs`：新增内部 `MetalBackend` trait 与统一 `HostMetal` 分发，
    `portable_dispatch` 同时覆盖 Android 与 macOS aarch64；`portable_backend_selected()`
    在 macOS 上按 `gles|vulkan` 为真（窗口需要创建 GL 上下文做呈现），Android 恒为真
    （GL 上下文同时服务 GLES 后端和 Vulkan 的 CPU 回读呈现）。
  - `src/arm64_metal_vulkan.rs` + `src/arm64_metal_vulkan/vk_state.rs`：纯 Rust 动态加载
    Vulkan（`ash 0.38` 的 `loaded` 特性：macOS 走 MoltenVK `libvulkan.dylib`，Android 走
    系统 `libvulkan.so`），不新增 C++ 工具链依赖；`naga 31`（`glsl-in` + `spv-out`）
    在进程内把 GLSL 450 编译为 SPIR-V。
  - `src/arm64_msl.rs`：新增 `Dialect::Vulkan450`，输出 `#version 450` 的 GLSL；
    `src/lib.rs`：模块注册与 `--arm64-metal-backend=` 参数处理。
  - Android 测试入口：`LauncherActivity` 识别 `org.pomehle.android.ARM64_BACKEND` 的
    intent extra（`--es org.pomehle.android.ARM64_BACKEND vulkan`），把它作为
    `--arm64-metal-backend=vulkan` 追加到 `MainActivity.EXTRA_ARGS`，解决 adb 无法给
    `:game` 进程注入环境变量的问题（`Os.setenv` 在 `:game` 中调用也未被 Rust 读到）。
- 方案决策：
  1. **Shader 链路**：`arm64_msl.rs` 生成 GLSL 450，再交给 `naga` 输出 SPIR-V，运行时
     不依赖 `shaderc`/glslang；固定 `set=0` 绑定布局：vertex UBO 0..15、fragment UBO
     16..31、vertex 采样图 32..47、fragment 采样图 48..63、vertex sampler 64..79、
     fragment sampler 80..95。Metal 的 `[[texture(N)]]`/`[[sampler(N)]]` 合并的
     `texture2D` 拆成独立的 sampled image + sampler，按阶段映射到上述绑定。
     保持 Metal 深度 `[0,1]` 与 Y-up NDC，用负高度 viewport 在光栅化阶段完成 Y 翻转；
     UBO 转换按 std140 对齐（含 `half`/`mat2` 列步长 16）。
  2. **呈现链路**：第一版采用离屏 `VkImage` 渲染后在 commit 时回读 RGBA8 到
     `latest_frame`，复用现有 `present_arm64_frame` 路径（macOS GL 纹理上传、Android
     GLES direct-present 纹理通道）；`direct_present`/`frame_texture()` 暂未返回
     Vulkan 图像，零回读的 `AHardwareBuffer`/swapchain 合成留待后续优化。
  3. **`steelbrain/metal2vulkan` 评估**：浅克隆 `/tmp/metal2vulkan` 后确认它消费 Metal
     AIR/metallib bitcode 并提供 Metal API on Vulkan runtime，**没有 MSL 文本前端**
     （`RenderPipelineState` 需要 AIR `Function`，不支持 `newLibraryWithSource:`）。
     PomeHLE 的 Unity 游戏在运行时给出 MSL 文本，Android 上也没有 Metal 编译器生成
     AIR；此外它要求 Vulkan 1.3 + `bufferDeviceAddress`/`shaderInt64`，许可证
     GPL-2.0-or-later OR LGPL-3.0-or-later 与本项目 MPL-2.0 链接分发存在合规冲突。
     因此只把它作为 Metal→Vulkan 语义参考，不引入为依赖。
- Metal 对象模型与命令编码覆盖（`src/arm64_metal_vulkan.rs`）：
  Buffer（含 guest 内存影子/同步）、Texture（2D/Cube/sRGB/Depth/压缩格式映射，
  `replaceRegion:` 上传）、Sampler、RenderPipelineState（SPIR-V 编译与管线缓存字典）、
  DepthStencilState、RenderCommandEncoder（viewport/scissor/cull/blend/vertex/index/draw、
  批量纹理/采样器绑定）、BlitCommandEncoder（`copyFromBuffer`→Texture 的整/分区拷贝；
  `copyFromTexture` 目前仅记录日志，`generateMipmaps` 为 no-op）。
  每次 commit 用 `queue_submit` + `queue_wait_idle` 同步；描述符池与动态 UBO 偏移按帧
  重置。
- 本轮定位并修复的问题：
  1. **A8 蒙版纹理显示为白色块**：`MTLPixelFormatA8Unorm` 原映射到 `R8_UNORM` +
     view swizzle `{ZERO,ZERO,ZERO,R}`，MoltenVK 对 swizzle 未按预期生效导致 alpha=1；
     改为 `R8G8B8A8_UNORM` + identity swizzle，上传时把 A8 源字节展开为 `[0,0,0,a]`
     RGBA8（与 GLES 后端语义一致，代价是 4 倍显存）。
  2. **标题/字模白屏与 `_MainPalTex` 丢失（核心根因）**：Unity 大量调用
     `setFragmentTextures:withRange:`（一次运行约 264,251 次），参数是 guest 内存里
     的 C 数组 `id<MTLTexture> *`，原实现按 `Obj::ObjectArray` 查表永远 miss，导致
     批量绑定的纹理全落到 1×1 白色 dummy；改为 `mem.read_bytes(a0, count * 8)` 解析
     u64 对象数组后解决。`setVertexTextures:withRange:`、
     `setVertexSamplerStates:withRange:`、`setFragmentSamplerStates:withRange:` 同类
     修复。
  3. `convert_ubo` 的 `mat2` std140 列步长由 8 改为 16；忽略
     `setAlphaToCoverageEnabled:`、`setPixelFormat:`/`pixelFormat` 等无害 selector
     日志噪音。
- macOS（Apple M4，MoltenVK + Khronos Validation Layers）验证：
  - 启动命令（在仓库根目录）：
    `VK_LAYER_PATH=/tmp/vk_layers POMEHLE_ARM64_DEEP_FOUNDATION=0
    POMEHLE_ARM64_EXPERIMENTAL=1 POMEHLE_ARM64_WINDOW=1
    POMEHLE_ARM64_METAL_BACKEND=vulkan POMEHLE_ARM64_DOCUMENTS=/tmp/terraria_local_docs
    POMEHLE_ARM64_APP_BUNDLE=/tmp/terraria_arm64_app/Payload/Terraria.app
    target/release/PomeHLE /tmp/terraria_arm64_app/Payload/Terraria.app`
    （`/tmp/vk_layers/VkLayer_khronos_validation.json` 需指向
    `/opt/homebrew/lib/libVkLayer_khronos_validation.dylib` 绝对路径；相对路径会
    `ERROR_LAYER_NOT_PRESENT`）。
  - 日志确认 `[metal-vulkan] loaded Vulkan from /opt/homebrew/lib/libvulkan.dylib`、
    `[metal-vulkan] initialized: Apple M4 (MoltenVK) validation=true`、
    `[arm64-metal] backend selected: vulkan`，Validation **0 ERROR**（仅 3 条
    ASTC 解压降级 WARNING 为 guest 日志）。
  - 画面：标题（logo/天空/树/菜单/版本号）、选角（Hero）、选世界（两张世界卡片）、
    世界加载（`Settling liquids 41%`）与实际游戏内（地表/树/云/天空/角色/热键栏/
    红心魔力星/触控摇杆按钮）均正确渲染。截图归档：
    `dev-docs/arm64-evidence/arm64-s28-vulkan-title.png`、
    `arm64-s28-vulkan-player.png`、`arm64-s28-vulkan-world-select.png`、
    `arm64-s28-vulkan-ingame.png`、`arm64-s28-vulkan-title-night.png`；GLES 同时段
    对照 `arm64-s28-gles-title-night.png`。
  - 性能对照（同一存档、`scale=1`，标题画面 5 s 窗口均值）：
    | 后端 | FPS | 每帧 tick | 每帧 present |
    | --- | --- | --- | --- |
    | macOS GLES | 59.8 | 9.8 ms | 1.8 ms |
    | macOS Vulkan (MoltenVK) | 58.9 | 11.1 ms | 2.1 ms |
    Vulkan 略慢约 1 fps，主要来自每帧 CPU 回读与 `vkQueueWaitIdle`。
- Android 状态：已用 `POMEHLE_BRANDING=arm64fx` 构建独立测试包
  `PomeHLE_arm64fx_vulkan_Android_AArch64.apk`（78,395,977 B，SHA-256
  `2dc23c8130c28b3bb2289fdf617a180a3332aa9de11130119f9127d67a8d1138`，包名
  `org.pomehle.android.arm64fx`，debug signing）。手机恢复局域网后已真机验收：
  `adb install -r` 成功，以
  `am start -a org.pomehle.android.action.PLAY -n
  org.pomehle.android.arm64fx/org.pomehle.android.LauncherActivity --es
  org.pomehle.android.APP_PATH <Terraria.app> --es org.pomehle.android.BUNDLE_ID
  com.505games.terraria --es org.pomehle.android.APP_NAME Terraria --es
  org.pomehle.android.ARM64_BACKEND vulkan` 启动。
  - 日志确认 `[metal-vulkan] initialized: Maleoon 920A (Vulkan) validation=false`、
    `[arm64-metal] backend selected: vulkan`，guest 输出 `Initializing Metal device
    caps: PomeHLE Vulkan`；无 `Vk* failed`、`record_draw failed` 或 panic。
  - 画面：直接续玩上次世界（夜晚、死亡界面），地形/树木/墓地/背景/HUD/触控摇杆与按钮、
    死亡提示 `Hero's journey was ended by Zombie.` 均正确渲染，scale=4.125 清晰；
    截图 `dev-docs/arm64-evidence/arm64-s28-huawei-vulkan-ingame.png`。进程稳定存活。
  - 性能：世界/死亡画面约 **10.8 fps**（每 5 s 均值，tick 83 ms、present 4 ms，
    `dumpsys meminfo` TOTAL RSS 1.73 GB），明显低于 §27 GLES 同机世界 21–23 fps；
    主要瓶颈是每帧全屏 RGBA（1980×1320）CPU 回读 + GL 上传 + 每次 commit
    `vkQueueWaitIdle`，需后续优化。冷启动标题未单独计时（启动后直接进入上次世界）。
  - Android 默认后端仍保持 `gles`，仅显式选择时走 Vulkan。
- 已知限制/后续：`read_texture_region` 对 A8 仍按 RGBA8 原始字节读取（未做反向转换）；
  A8 展开带来约 4 倍显存占用；无直接呈现（`direct_present` 未返回 Vulkan 图像，
  仍走 CPU 回读 + GL 上传），Android 端尚未接 `AHardwareBuffer`/EGLImage；
  每帧 `vkQueueWaitIdle`、管线缓存/多帧 fence 复用待优化；`copyFromTexture` 与
  mipmap 生成未实现；macOS/Android 的 GLES vs Vulkan 世界内逐项性能对照、暂停菜单/
  切后台恢复/设置界面/地下光照验证待补；未提交、未推送。

## 29. 2026-12-22 Vulkan 后端性能优化（AHB 直呈 / 帧环复用 / 纹理引用清理）与清洁版真机验收

- 目标与边界不变：32 位 ARM 零改动；macOS 默认 `metal`、Android 默认 `gles`；
  `POMEHLE_ARM64_METAL_BACKEND=vulkan` 显式开启；不按游戏名/Bundle ID 加特判；
  无 `AHardwareBuffer` 的平台继续走 CPU 回读回退。
- Phase 1 分项统计：`POMEHLE_ARM64_VK_PROFILE=1` 每 5 s 输出
  `profile: N frames/s; per frame: encode=... submit_wait=... readback=... draws=... desc=... upload=... staging=... cmds=... dyn=...`，
  同时在 `debug:` 行输出 `pages/objects` 与各 Metal 对象存活计数、autorelease push/pop、
  retain/release 计数。诊断用的 `src/alloc_track.rs`（全局 allocator）、逐纹理
  `texwatch/texlife` 日志与 `dbg_recent_textures` 已删除；仅保留 `mem64::mapped_pages()`、
  `objc64::debug_stats()` 等轻量计数。
- Phase 2 零拷贝直呈（Android）：检测 `VK_ANDROID_external_memory_android_hardware_buffer`
  与 `EGL_ANDROID_image_native_buffer`/`GL_OES_EGL_image` 后，Drawable 维护 3 张轮转
  `AHardwareBuffer`，分别导入为 Vulkan 渲染目标 `VkImage` 与 GLES `EGLImage`→纹理，直接
  接入现有 `DirectPresent`（`present_arm64_gl_texture`）；`uniform int u_flip` /
  `frame_texture_flip_y` 修正上下颠倒。不支持 AHB 的 macOS 等平台回退 CPU 回读。
  - 效果：华为真机 `readback` 由每帧 ~10.45 MB 降为 **0.00 ms**，`present` 降至
    `submit_wait=0.11–0.21 ms`。
- Phase 3 帧环与同步：`FrameSlot` 2 槽帧环（每槽独立 `VkCommandPool`、
  per-frame `VkDescriptorPool`、16 MB 动态 uniform/vertex 环、staging 与 `VkFence`）；
  commit 不再 `vkQueueWaitIdle`，只在复用槽位前等待其上一轮 fence；双缓冲延迟一帧呈现；
  Metal `addCompletedHandler:`/`waitUntilCompleted` 按 fence 排队，并在
  `arm64_session.rs::send_starting_at` 入队前把栈 block `copy_block` 到 guest heap，
  修复栈 block 延迟回调崩溃。
- 内存/纹理引用模型修复（清洁版保留）：
  - 补齐 ObjC `autorelease`/`retain`/`release`/`autoreleasePoolPush/Pop` 的 ARM64 HLE 转发，
    让 guest 的 `MTLRenderPassDescriptor`/`MTLCommandBuffer` 等按引用计数释放；
    transient 对象改 eviction，RenderPassDesc 子对象显式 `refs=1`，`objc64::push_call`
    上限 4096 防止无界增长。
  - Texture 引入 refcount 模型（初始 1，Attachment/ObjectArray/Encoder retain），
    `pending_texture_destroy` 延迟 6 帧销毁；补齐 `Obj::Encoder`/`Obj::CommandBuffer`
    drop 时释放 `vt_textures/ft_textures`；`destroy_texture` 顺序
    `destroy_image_view → destroy_image → free_memory`。
  - 调查结论：guest 会对新建纹理 autorelease 并保留 1 个长期引用（约 180 个创建纹理中
    仅 7 个自然归零），Unity/公共层大量 `mmap 0x7f000` 内存池不 `munmap`（`_munmap`
    目前 no-op），因此 RSS 增长主要来自公共层/guest 内存池，而非 Vulkan 后端单独泄漏。
- macOS 清洁版验证（Apple M4，MoltenVK + Khronos Validation Layers，25 s）：
  `ERROR=0 VALID=0`；标题 `60.2 → 43.2 fps`，`encode=0.49/1.77 ms`、
  `submit_wait=3.92/2.86 ms`、`readback=1.37/1.12 ms`、`draws=3 → 24.1`。
- Android 清洁版验证（`POMEHLE_BRANDING=arm64fx`，SUP-AL90a / Maleoon 920A，
  2760×1320，Terraria 4.4.14，`scale=4.125`，同一存档夜色墓园世界）：
  | 场景/后端 | FPS（5 s 均值） | encode | submit_wait | readback | draws | 备注 |
  | --- | --- | --- | --- | --- | --- | --- |
  | 标题 Vulkan | 58.8–58.9 | 1.62–1.78 ms | 0.11 ms | 0 ms | 28.5 | Texture=95，dyn≈150 KB |
  | 选角 Vulkan | 51.1 | 2.74 ms | 0.10 ms | 0 ms | 48.1 | dyn≈1.4 MB |
  | 世界 Vulkan | 18.7–21.1 | 3.6–5.4 ms | 0.12–0.21 ms | 0 ms | 58–62 | 世界加载后 `3.1 fps` 为瞬时读档 |
  | 世界 GLES（同会话复测） | 13.4（67 帧/5 s，tick=69 ms，present=0.6 ms） | — | — | — | — | 同一存档夜色墓地场景；场景负载与 §27 的 21–23 fps 不同 |
  | 优化前 Vulkan（§28） | 10.8（tick 83 ms，present 4 ms） | — | — | 每帧 10.45 MB | — | 旧版 CPU 回读 + `vkQueueWaitIdle` |
  - 画面与交互：标题、选角、选世界、进入世界（夜色墓园、树/墓碑/角色/HUD/触控按钮）
    均正确渲染；暂停菜单叠加层（快进/按键保持/截图/发送问题日志/返回游戏库/继续游戏）
    正常显示并可继续，截图归档：
    `dev-docs/arm64-evidence/hw_vk_clean_title.png`、
    `hw_vk_clean_step1.png`、`hw_vk_clean_world3.png`、`hw_vk_clean_pause.png`、
    `hw_gles_clean_world.png`。
  - 内存采样（真机 `dumpsys meminfo :game`）：Vulkan 世界内 55 s 间隔
    Native Heap `1,098,778 → 1,118,961 KB`、GL mtrack `202,244 → 227,236 KB`、
    Unknown `175,718 → 210,358 KB`（`pages=134607 objects=2460 Texture=187`）；
    GLES 同会话 Native Heap `1,204,052 KB`、GL mtrack `235,652 KB`、
    Unknown `101,169 KB`。Native Heap 增长在 GLES 同样存在；Unknown 增量与 Vulkan
    纹理/驱动相关，仍需后续惰性回收或 Mem64 `unmap_range` 决策。
- 未提交、未推送；Android 默认后端仍为 `gles`。

## 30. 2026-12-22 继续降卡顿：快速 TLS stub 默认启用 + HLE 热点分析 + 帧循环去扫描

- 诊断补齐：`--arm64-tick-profile`（Android Intent extra
  `org.pomehle.android.ARM64_TICK_PROFILE=true`，macOS 环境变量
  `POMEHLE_ARM64_TICK_PROFILE=1`）每 5 s 输出
  `[tick-prof] tick / link / cpu_run / hle/other / runs/frame / ns/run`；
  `--arm64-hle-profile` / `POMEHLE_ARM64_HLE_PROFILE=1` 每 50k 次 SVC 输出 top 12
  HLE 符号计数（已改为写入 `PomeHLE_log`）。
- 热点定位（华为 SUP-AL90a，Terraria 4.4.14，`scale=4.125`，夜色墓园世界）：
  - 世界内原 tick 35–52 ms；HLE 计数显示 `_pthread_getspecific` 占约 64% 的 SVC
    （每 50k 桶 32k 次，IL2CPP 线程静态读取），其余为 `_objc_release/_objc_msgSend/
    _memcpy/_objc_retain/_pthread_mutex_lock` 等。
  - `dyld64.rs` 已有 `_pthread_getspecific`/`_pthread_self` 的 10 指令 guest stub
    （`mrs x1, tpidr_el0; 范围检查 0x100..0x300; ldr x0,[x1,x2,lsl#3]; ret`），
    此前被 `POMEHLE_ARM64_FAST_TLS` 环境变量门控；本次改为默认启用（`=0` 可回退），
    并把 `_objc_unsafeClaimAutoreleasedReturnValue` 一并映射为单指令 `ret`。
  - `arm64_window.rs` 每帧对 1980×1320 软件 framebuffer 做全量颜色集合扫描（仅用于
    调试日志/软件呈现回退）；改为仅 trace 帧或实际软件呈现回退时扫描，直呈路径零扫描。
- 优化后实测（同一存档/场景，清洁版 `POMEHLE_BRANDING=arm64fx` APK）：
  - 标题 58.8–59 fps（不变）；世界 **27.4–27.7 fps**（优化前 18.7–21.1 fps，+35%），
    `tick=35.5–36.8 ms`，`encode=4.3–4.6 ms`、`submit_wait=0.13 ms`、`readback=0`。
  - `[tick-prof]`：`cpu_run=22–27 ms`、`hle/other=10–11 ms`、`runs/frame≈5.9–6.5k`；
    `hle/other` 内 Vulkan encode 约 4.5 ms。剩余瓶颈是 guest ARM64 JIT 执行本身
    （约占 tick 70%），不是 Vulkan 命令编码/呈现。
  - 同期对比：GLES 同场景 13.4 fps（tick 69 ms）。
- 无效/回退实验：关闭 dynarmic `enable_cycle_counting` 后 macOS 标题从 60 掉到
  16–18 fps（guest 线程抢占/让出依赖 cycle budget），已回退；开启
  `Unsafe_ReducedErrorFP/Unsafe_InaccurateNaN/Unsafe_IgnoreStandardFPCRValue` +
  `wall_clock_cntpct` 对华为世界实测无收益（27.4–27.7 fps），已回退保持默认安全配置。
  macOS MoltenVK + Validation 复核：`ERROR=0 VALID=0`。
- 截图归档：`dev-docs/arm64-evidence/hw_vk_fasttls_world.png`。
- 未提交、未推送；Android 默认后端仍为 `gles`（Vulkan 需显式选择）。

## §31 Fieldrunners ARM64 回归修复

- 回归现象：Fieldrunners（`Fieldrunners_v1.8.180368_armv7+arm64.ipa`，arm64 slice）
  的 ARM64 冷启动测试在 `setDrawableProperties:` 处触发 ObjC
  `doesNotRecognizeSelector:` → `Rust cannot catch foreign exceptions` abort。
- 根因：`arm64_metal.rs` / `arm64_metal_gles.rs` / `arm64_metal_vulkan.rs` 的
  `is_metal_layer_selector` 把 `setOpaque:` / `setContentsScale:` / `contentsScale`
  等 `CAEAGLLayer` 与 `CAMetalLayer` 共有的 selector 也当作“guest CAEAGLLayer
  应接管为宿主 CAMetalLayer”的触发条件；Fieldrunners 首次调用
  `[CAEAGLLayer setOpaque:]` 即被接管，后续 EAGL selector 发到宿主 `CAMetalLayer`
  上崩溃。
- 修复：三处 `is_metal_layer_selector` 只保留 Metal 专属 selector（`setDevice:` /
  `device` / `setPixelFormat:` / `pixelFormat` / `setFramebufferOnly:` /
  `framebufferOnly` / `setDrawableSize:` / `drawableSize` / `nextDrawable` /
  `setAllowsNextDrawableTimeout:` / `setMaximumDrawableCount:`），不再抢占 EAGL。
- 第二现象：修复后调试测试线程（默认 2 MiB 栈）在 guest 调用深度 15 处宿主栈溢出；
  属 debug 构建下 `send_starting_at -> call_guest` 大栈帧 + 正常嵌套深度，并非
  guest 无限递归（`RUST_MIN_STACK=33554432` 即可通过；真实应用主线程 8 MiB / release
  无影响）。临时 `[depth N]` 诊断已从 `arm64_session.rs` 移除。
- 回归测试（macOS，`RUST_MIN_STACK=33554432 POMEHLE_ARM64_DEEP_FOUNDATION=0`，
  `POMEHLE_ARM64_APP_BUNDLE` 指向解压的 Fieldrunners.app）：
  `arm64_fieldrunners_strict_cold_start_reaches_map_selection`、
  `arm64_fieldrunners_strict_interaction_reaches_game_hud`、
  `arm64_fieldrunners_strict_start_draws_visible_map`、
  `arm64_fieldrunners_strict_tower_placement`、
  `arm64_fieldrunners_strict_tower_rejection` 全部通过；interaction 测试改为与
  cold-start 一致地同时检查 `bg`/`popup` 字段是否到达 `map_selection`。
- 未改动 32 位 ARM、macOS 原生 `metal` 与 `gles` 后端；未按游戏名/Bundle ID 加特判；
  未提交、未推送。

## §32 2026-12-23 新版 Unity Terraria（com.idreamsky.terraria 1.4.58003）真机启动打通

- 目标：在既有 `org.pomehle.android.hyperhlesync` 测试包中启动 `/Users/wesley/Downloads/30d7928f194bfe01c499ebd8f42aefe2.ipa`（Unity 2021.3.45f2，主二进制 `Terraria`），不新建独立包、不动旧存档、不按游戏/Bundle ID 特判。
- 启动链路修复：
  - 将 `Window`、portable GL context 与 `gles30::load_with` 初始化提前到 `session.run_main()?` 之前；新 Unity 在 `didFinishLaunching` 阶段就创建/上传 Metal 纹理，此前 GL 函数表未加载导致 `gles2 function was not loaded` panic。
  - `window.rs` Android `cached_gl_proc_address` 增加 `dlsym` 回退（`RTLD_DEFAULT` / `libGLESv3.so` / `libGLESv2.so`），保留 `make_gl_context_current` 复用。
  - `arm64_msl.rs`：清理源字符串中的 NUL；支持 MSL 复合字面量 `(Type){ .field = expr, ... }` 与 `Type{...}` 指定初始化；新增顶层入口扫描 `find_entry_functions` 与 `translate_msl_library`，把同一份 MSL 中多个 `vertex`/`fragment` 入口拆成独立 stage 分别翻译；新增 `rint` → `pome_rint`（`roundEven`）重载，适配 GLES 3.00 无 `rint` 内建函数。
  - `arm64_metal_gles.rs`：`LibraryData` 改为多函数列表、`newFunctionWithName:` 按名查找；`TextureData.depth` getter；支持非索引 `drawPrimitives:vertexStart:vertexCount[:instanceCount:]`；补充 ASTC/ETC 压缩纹理、cube 纹理、RGBA16F、`copyFromTexture:toBuffer:`、FBO slice 上传等新 Unity 纹理路径。
- macOS 本地验证：`cargo test --lib arm64_msl::tests` 通过；抓取的 shader 4（含结尾 NUL、`clear_vprog` + `clear_fshader` 双入口）可成功拆分并翻译出两个 stage。
- 华为真机（SUP-AL90a，Maleoon 920A，Android 12，`scale=4.125`）：
  - 新版 Terraria 不再在 shader 4 翻译处报错，成功越过 `Initializing Metal device caps: PomeHLE GLES3`、Unity 引擎初始化与 ASTC 纹理上传，进入帧循环。
  - 日志：`[arm64-window] fps 29.6 (148 frames in 5.0s) tick=26.9ms present=6.6ms scale=4.125`（启动早期有若干秒级加载帧，随后 29.6 fps）；`PomeHLE_log.txt` 中无未捕获异常。
  - 仍有非阻塞未实现日志：`setDepthAttachment:` / `setStencilAttachment:` / `setDepthFailureOperation:`、`+currentHandler`、`-physicalMemory`、`-batteryState`、`-objectForInfoDictionaryKey:`、`+sharedManager` 等。
  - `hyperhlesync` 清洁版 APK 已安装（`POMEHLE_BRANDING=hyperhlesync`，md5 `30a10e4d652aea2845ee50093151caf2`）；安装时手机正切在其他前台应用，未抢占屏幕做二次截图/2 分钟 RSS 采样，视觉与稳定性复测待用户切回后进行。
- 未改动 32 位 ARM、macOS 原生 `metal` 与 `gles` 后端；Android 默认后端仍为 `gles`；未提交、未推送。

### §32.1 黑屏与同意协议崩溃修复（2026-12-23 16:39 真机验收）

- 黑屏根因：新版 Unity 只调用一次 `nextDrawable` 并复用同一 drawable 纹理，但从不调用 `presentDrawable:`；`latest_present_texture` 始终为 0。修复：`commit_command_buffer` 在 `direct_present && presents.is_empty() && screen_tex != 0` 时调用 `texture_present_info(screen_tex)`，直接把当前渲染目标作为 present 纹理；同时撤销了会触发 dynarmic `invoke_block` 断言的 `addScheduledHandler:` 块执行尝试。
- 同意协议流程崩溃根因：新版 Unity 的 `httpGet` 路径使用空集合字面量 `@{}` / `@[]`，编译产物会加载 Foundation 数据符号 `___NSDictionary0__` / `___NSArray0__` 后解引用为 ObjC 对象；此前缺失符号被绑定到 HLE trampoline 代码地址，解引用得到指令字节 `0xd65f03c0d400dbe1` 作为 receiver，报 `objc_msgSend mutableCopy on unmapped receiver`。修复：`prepare_deep_data_symbols` 为这两个符号分配真实空 `NSDictionary` / `NSArray` 对象并写入指针槽。
- 真机验证：标题画面正常显示（含泰拉瑞亚 logo、昼夜山林背景、XDSDK 同意协议勾选项与暂停按钮），帧循环稳定 `fps 58.4–60.8 (292–304 frames in 5.0s) tick=13.0–16.0ms present=0.3–0.5ms scale=4.125`，无 `errored` / panic；截图 `/tmp/hw_fix3c.png`、`/tmp/hw_fix3e.png`。触摸注入在本机未切换勾选框，后续玩法/进入世界待用户在真机点击“同意”后确认。
- 未改动 32 位 ARM、macOS 原生 `metal` 与 `gles` 后端；未按游戏名/Bundle ID 特判；未提交、未推送。


## §33 华为 53 款真机跑测后续：MHP2G CoreText HLE 与原生会话并发根因修复（2026-12-28，fix38–fix46）

### 背景与边界
- 测试对象为华为真机 `SUP-AL90a`（adb `192.168.1.38:5555`）上既有包 `org.pomehle.android.hyperhlesync`（`:game` 子进程）内 53 款游戏；全量基线证据保存在 `test-builds/huawei-sweep-20261228/runs_baseline` 与 `sheets_baseline`（未覆盖）。
- 全程只对 `org.pomehle.android.hyperhlesync` 执行 `adb install -r` 覆盖安装（未卸载、未清存档、未装新图标包、未改游戏文件、未改用户 `PomeHLE_options.txt`）；所有修复均落在通用运行时 / API 层，无按游戏名或 Bundle ID 特判；32 位 ARM 路径与 macOS 原生 `metal`/`gles` 后端未改动；未 `git add`/commit/push。

### 1. MHP2G 文字缺失：CoreText 最小 HLE（fix37–fix38）
- 现象：进入条款界面后花纹框与绿高亮正常绘制，但中文条款与按钮文字全空；FBO ReadPixels 证实字体 `GL_ALPHA` 纹理 alpha 全为 0。
- 根因：MHP2G 只依赖 5 个 `_CTFont*` C API（`_CTFontCreateWithName`、`_CTFontGetGlyphsForCharacters`、`_CTFontGetBoundingRectsForGlyphs`、`_CTFontGetDescent`、`_CTFontDrawGlyphs`），此前在 ARM64 `dispatch_svc` 中未实现，落入空 trampoline 返回 0，字形数永远为 0。另需 `NSString` / `NSMutableString` 的 UTF-8 与文件 URL 初始化方法及 `NSRunLoop +currentRunLoop`（fix37 补齐，`.bdt` 音频读取随之恢复）。
- 修复：
  - `src/font.rs` 新增 `Font::raster_glyph_bitmap(font_size, glyph_id)`，返回 `(left, bottom_above, w, h, pixels: Vec<f32>)`（行优先自顶向下、覆盖率 0..1），附单测 `raster_glyph_bitmap_baseline_and_orientation`。
  - `src/arm64_session.rs` 新增 `CtFont64`（`size`、`plan`、`glyph_sources: HashMap<u16, (usize, u16)>`）与 `ct_fonts` / `ct_font_face` 及上述 5 个 `dispatch_svc` 分支（加入 `symbol_index_follows_runtime_handlers` 单测符号列表）：
    - `_CTFontGetGlyphsForCharacters` 经 `plan_for_text` 按宿主机可用字体查找字符对应 glyph（真机宿主字体 `PingFang SC Medium`，size 36），返回字形数并写入 guest 缓冲。
    - `_CTFontGetBoundingRectsForGlyphs` 返回光栅位图实际偏移与尺寸，使游戏侧 `pos = target - rect.origin` 与绘制侧 `pos + (left, bottom_above)` 像素级抵消。
    - `_CTFontDrawGlyphs` 写入 `BitmapContext64` 时做垂直翻转 `row = height - 1 - pixel_y`（位图上下文行序自底向上，保证 CoreText 绘制结果正立），`bytes_per_pixel == 1` 时写单通道 alpha。
    - 句柄为 `alloc_heap` 分配（`isa=0`），`_CFRelease` 对其不触发 ObjC release，避免误释放。

### 2. 间歇性 `unknown isa <Unix 时间戳>` 与连带 SIGSEGV：完整因果链与通用修复（fix39–fix46）
- 现象：文字修好后，运行约 15–40 秒随机出现 `Object at 0x6000070c0 has unknown isa 0x6b31xxxx`（`0x6b31xxxx` 零扩展后恰好等于崩溃那一秒的 Unix 秒），随后主循环 `PomeHLE errored` 退出并伴随 guest worker 线程 SIGSEGV。
- 为什么 worker 会次生 SIGSEGV：主循环 `main` 返回 `Err` 打印 `PomeHLE errored` 后触发 `Drop for Mem64` 对全部 `native_regions` `munmap`，仍在运行的 guest worker 在已卸载代码页取指 → `SEGV_MAPERR`。修掉首因后该次生崩溃随之消失。
- 写入者定位（临时探针链）：
  1. 固定受害地址 `0x6000070c0` 是启动时 `initial layoutSubviews target`（`ViewController`，仍在 `self.objects` 中、未被释放，`refcount=1`）；其偏移 0 的 `isa` 被 8 字节当前 Unix 秒覆盖，与 Darwin ARM64 `struct timeval { i64 tv_sec; i32 tv_usec }` 的 `tv_sec` 写入完全吻合。
  2. fix40–fix41 抓到写入现场为 `_gettimeofday`：`ptr=0x6000070c0`、`lr_rel=MHP2G+0x45ea24`（单次超时等待封装函数内 `0x10045ea20 bl _gettimeofday` 的返回地址），宿主线程名为 `guest-...`（原生 guest worker 线程）。
  3. fix44 在 `set_reg(0, f.x[0])` 同步 bridge 寄存器之后、进入 `dispatch_svc` 之前对比快照，抓到 `bridge_x0=0x721381c690`（正确的栈指针）而 `predispatch_cpu_r0=0x6000070c0`，且 `owns=true`（本线程持锁）。证明**有另一个线程在未持有 `NATIVE_SESSION_LOCK` 的情况下改写了共享 `session.cpu.regs[0]`**，导致本 worker 的 `_gettimeofday` 用被污染的 `x0` 把 Unix 秒写进了 `ViewController.isa`。
  4. fix45 在 `Cpu64::set_reg`/`set_regs` 对「未持锁且写入该地址」抓完整 Backtrace，24/24 条全部指向 `Arm64Session::debug_form_names` / `Arm64Session::debug_hud_state` ← `arm64_window::run`（主线程，`owns=false`）。
- 完整根因（三环相扣）：
  1. 用户 `PomeHLE_options.txt` 首行配置 `jp.co.capcom.mhp2gjp.tb.9K6HTZG27T: --arm64-env=POMEHLE_ARM64_WINDOW_TRACE=1`，使 `arm64_window::run` 每 60 帧触发窗口诊断快照。fix36 只给 `run_main`/触摸/`text_input`/`tick` 加了 `with_native_session_lock`，**漏掉了窗口循环里的 `debug_form_names` / `timer_debug` / `debug_hud_state` / `last_timer_fire`**。
  2. `debug_form_names` 与 `debug_hud_state` 注释虽写“只读”，内部却会 `alloc_string`（分配 `"game_hud"` 等临时字符串）并 `self.send(...)` 调用 guest IMP（涉及 `ViewController 0x6000070c0`、`0x600010020`），走 `call_guest_with_stack`。
  3. `call_guest_with_stack` 原本假定调用者已持有 `NATIVE_SESSION_LOCK`：内部调用 `lock.without_lock(|| call_native_guest_frame_with_stack(...))` 后**无条件**执行 `for i in 0..9 { self.cpu.set_reg(i, frame.x[i]); }`。未持锁调用时 `without_lock` 的 `was_held=false`（不会重新拿锁），于是主线程诊断代码在 worker 持锁跑 `_gettimeofday` 的间隙无锁覆盖 `session.cpu.regs[0..9]`，把 `0x6000070c0`（ receiver / 参数）灌进 worker 的 `reg(0)`。
  4. 同类隐患（非本例直接触发但机制相同）：`_pthread_cond_wait`/`_pthread_cond_timedwait`、`mutex_op` 慢路径、`_dispatch_semaphore_wait` 等阻塞型 HLE 会经 `without_lock` 释放锁等待，返回前慢路径回写 `f.x[0..9]`/`f.q[0..8]` 时会把其他线程在共享 `session.cpu` 中留下的残留寄存器值灌回本 guest 线程。
- 正式三层通用修复（fix46）：
  1. **窗口循环与诊断入口加锁**：`src/arm64_window.rs` 中 `text_input_active`、`debug_form_names`、`timer_debug`、`debug_hud_state`、`last_timer_fire` 均放入 `session.with_native_session_lock(...)`；`Arm64Session::debug_form_names` 与 `debug_hud_state` 自身也用 `with_native_session_lock` 包装（实际逻辑移入 `*_inner`），防止未来任何新调用点漏锁（`with_native_session_lock` 自带 `is_held_by_current_thread()` 检查，支持同线程重入不死锁）。
  2. **`call_guest_with_stack` 入口自持锁**：公共入口在 `aarch64` 上先 `self.with_native_session_lock(|this| this.call_guest_with_stack_locked(...))` 再进入原逻辑。保证内部 `lock.without_lock` 的 `was_held` 必为 `true`，guest 执行结束由 `Relock::drop` 重新持有锁后才回写 `self.cpu.set_reg` / `set_vector_reg`。
  3. **跨 `without_lock` 的返回寄存器隔离**：`RawSessionLock::without_lock` 仅在实际释放了已持有锁（`was_held == true`）时递增线程局部计数 `WITHOUT_LOCK_RELEASES`；`arm64_native_hle_dispatch` 慢路径在 `dispatch_with_boundary` 前记录 `pre_dispatch_x`/`pre_dispatch_q` 与计数，结束时若计数变化（说明处理期间释放过锁、共享 `session.cpu` 可能被其他线程改写），只从持锁状态下的 `session.cpu` 取 `x0`（`reg(0)`）与 `v0`（`vector_reg(0)`，兼顾浮点返回值）作为返回寄存器，`x1..x8` 与 `q1..q7` 恢复为本次 HLE 进入前的原值，避免串入其他线程数据。
- 测试与探针清理：
  - 新增单测 `without_lock_release_counter_tracks_only_real_unlocks`（验证未持锁时不增加计数、持锁释放-重拿只增 1 次、嵌套重拿后 `OWNS` 与 `locked` 状态一致）。
  - fix39–fix45 的全部临时探针（`mem64` watch 包装器与 `ARENA_WATCH_*`、`objc64` arena 日志与 `debug_arena_info`、`cpu/arm64` `set_reg`/`set_regs` hook、`arm64_session` 的 `TL_GTV_SNAP`/`diag_unlocked_reg0_write`/`send_starting_at_inner`/时间函数探针/watch 线程、`arm64_native` 的 `is_locked`）已全部移除，`src/` 下对应标记 grep 0 匹配；真机不再生成 `watch_diag.log`。
  - macOS 本机验证：`cargo check --lib --target aarch64-apple-darwin` 通过；`cargo test --lib --target aarch64-apple-darwin arm64_native`（5 个，含新增单测）、`raster_glyph_bitmap`、`symbol_index_follows_runtime_handlers` 全部通过；`python3 dev-scripts/repo_checks.py` 通过。

### 3. 华为真机验收数据（fix46 干净版，保留 `WINDOW_TRACE=1`）
- 安装包：`POMEHLE_BRANDING=hyperhlesync` 构建产物 77,888,069 字节，通过 `adb -s 192.168.1.38:5555 install -r` 覆盖安装到 `org.pomehle.android.hyperhlesync`。
- 用户 `PomeHLE_options.txt` 原样保留（含 `--arm64-env=POMEHLE_ARM64_WINDOW_TRACE=1`）——这是修复前 15–40 秒必现 `unknown isa` 的最严苛配置。

| 指标 | 修复前（fix38–fix44 同配置） | 修复后（fix46） |
| --- | --- | --- |
| 存活时长 | 约 15–40 秒随机触发 `unknown isa` 后退出 | 连续运行 >10 分钟无退出（首轮 185 秒连续监控 + 后续 130 秒交互与静置 + 规约页滚动交互全程同一 `:game` PID 11221） |
| `unknown isa` / `PomeHLE errored` | 间歇必现 | 0 次 |
| worker SIGSEGV / 锁 `STALL` | 主进程报错后连带出现 | 0 次 |
| 帧率与 tick | 崩溃前 60 fps | 稳定 `fps 60.2–60.4`，`tick 3.6–3.8 ms`，`present 12.0–12.7 ms`（开启 `WINDOW_TRACE` 下 native host 视口呈现） |
| `:game` RSS | 崩溃前 200 MB 左右 | 首轮 201–209 MB 区间往复波动；持续 10+ 分钟后约 213–220 MB（正常分配器波动，无单调增长） |
| 画面 | 文字在 fix38 后清晰，但随时崩退 | 中/日/英文条款清晰正立（`PingFang SC Medium` size 36），阅读器滚动 13 条全文至「2014年 1月 20日 発効」无花屏、无错位 |

- 真机交互与 32 位回归：
  - 触摸点击可选中并高亮「阅读条约」与「同意」，可打开日文利用规约阅读器并触屏滚动全文；未改动游戏协议同意状态（未替用户点同意跳过条款）。阅读器关闭返回后界面恢复正常。
  - 同一 fix46 APK 启动 32 位 ARM（`armv7`）游戏 `CTW.app`（`com.rockstargames.gtachinatownwars`）：35 秒进程存活、RSS 稳定约 244–248 MB、0 崩溃/报错，正常进入 `SELECT SLOT` 与自动存档 `Notice` 弹窗（与 fix4 基线画面一致），确认 32 位路径无回归。
- 证据路径（`test-builds/huawei-sweep-20261228/` 下）：
  - 根因写入栈铁证：`diag_fix45/watch_diag.log`（24 条非持锁写 `regs[0]` Backtrace）。
  - fix46 185 秒监控与画面：`diag_fix46/t30.png`、`t90.png`、`t175.png`、`final_log.txt`、`log_t30.txt`；日文规约首页与末页：`diag_fix46/after_o.png`、`step_scrolled.png`。
  - 32 位冒烟：`diag_fix46_32bit/ctw_t35.png`、`ctw_log.txt`。

### 4. 已知非阻塞余项（未处理，不混同根因）
- CoreText 字符横向间距略宽（`CTFontGetAdvance` 未单独处理，当前宽度来自光栅位图 rect）；`CTFontCreateWithName` 仅创建单一宿主字体，极生僻字符未接入字体栈回退（常规简中与本文日文汉字/假名均正常）。
- 启动期两次非致命 `unrecognized selector`（`+controllers on GCController`、`+colorWithRed:green:blue:alpha: on UIColor`）不影响当前流程。
- 53 款游戏全量回归中其余候选的交互深测与 `ARMv6/v7` 更大范围回归仍在 task #58 继续跟踪。
