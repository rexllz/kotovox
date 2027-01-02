<h1 align="center"><img src="docs/images/kotovox.svg" alt="Kotovox" width="100%"></h1>

<p align="center"><b>打字、说话都行，两边互相学习，全程离线。</b></p>

<p align="center">
  <a href="#安装"><img src="docs/images/badges/linux.svg" alt="Linux · Fcitx 5"></a>
  <a href="docs/guide.zh.md#听写如何利用上下文"><img src="docs/images/badges/voice.svg" alt="离线听写"></a>
  <a href="#许可证"><img src="docs/images/badges/source.svg" alt="许可证 · GPL-3.0-only"></a>
  <a href="#已经验证了什么"><img src="docs/images/badges/status.svg" alt="开发者预览版"></a>
</p>

<p align="center">
  <a href="README.md">English</a> ·
  <a href="https://rexllz.github.io/kotovox/zh.html">交互演示</a> ·
  <a href="#安装">安装</a> ·
  <a href="docs/guide.zh.md">使用指南</a> ·
  <a href="#已经验证了什么">性能实测</a> ·
  <a href="#参与开发">参与开发</a> ·
  <a href="#致谢">致谢</a>
</p>

给在 Linux 上写中文和英文的人用的输入法，带离线语音输入。拼音、英文和项目名一口气打完；装上听写后，按住 <kbd>右 Alt</kbd> 就在同一个输入框里直接说。

![正在输入 yongrustxieapi，候选窗首选是「用Rust写API」](docs/images/typing-mixed.png)

![真实速度的听写。录音播放时预览逐渐变长，最后是：昨天是Monday，today is礼拜二，the day after tomorrow是星期三。](site/dictation.webp)

上面都是 0.1.0 版的实录，没有个人词。全程离线，只用本机 CPU，不需要显卡、账号或云端服务。背后是两个小模型：**Evil-1** 是把拼音变成句子的语言模型，**X-ASR** 是可选听写用的语音识别模型。打字和语音共享同一份词表和前文。

### 打字和听写互相学习

常见的做法是输入法之外再装一个语音转写工具，文字经剪贴板传过来，两套词库互不相通。Kotovox 把打字和听写放在同一个 Fcitx 5 引擎里：

| 方向 | 实际发生了什么 |
|---|---|
| **打字帮听写** | 你打过的项目名、英文术语，以及这一行里已经写好的名字，会进入共享词表。下次开口说到时，X-ASR 和 Evil-1 更容易认出来。 |
| **在原来的框里说** | 按住 <kbd>右 Alt</kbd> 在原输入框边说边出预览、松开上屏，不走剪贴板中转；打字用的 Evil-1 会同步结合前文帮 X-ASR 挑选更顺口的候选。 |
| **改一次，两边都记住** | 听写把项目名 **Kotovox** 误写成 `code box`？直接在框里改好按 <kbd>回车</kbd>。应用传回编辑内容时，打字和下次听写都会记住哪种前文该用哪种写法。 |

| 试试这样输入 | 上屏示例 |
|---|---|
| `yongrustxieapi` + <kbd>空格</kbd> | 用**Rust**写**API** |
| `niaho` + <kbd>空格</kbd> | 你好 |
| `woquxi'an` + <kbd>空格</kbd> | 我去西安 |
| `NewProject` + <kbd>回车</kbd> | NewProject |

第一行全用小写，输入法会为 Rust 和 API 补上大小写。最后一行按回车，保留你输入的原文。

## 核心特点

- **一个引擎，不再拼凑两个工具。** 打字和离线听写同属一个 Fcitx 5 插件，共用 Evil-1 语言模型、个人词表与当前输入框上下文，无需独立听写软件或剪贴板中转。
- **沿用项目名的大小写。** 如果光标前已经写了「现在我们使用 AxonPing，」，接着输入全小写的 `dakaiaxonping`，首选就可以是「打开**AxonPing**」。只要应用提供前文，个人词表为空也能用。
- **认识你电脑上的名字。** 你一开口，Kotovox 就去查已安装的应用、正在运行的程序，以及主目录下两层以内的 Git 项目，留意你有没有说到。不需要设置，它只看名字，也不保存这份名单。打字要用的话，`kotovox words --scan 文件夹` 会列出项目里的常用名字，由你决定留下哪些。
- **一个字没选对，整句不用重打。** 按 <kbd>Page Down</kbd> 找另一种整句读法，再按 <kbd>空格</kbd> 确定。[看候选窗里怎样把「烂杯子」换成「蓝杯子」](docs/guide.zh.md#翻页选整句)。
- **说到一半改口，也保留原话。** 装好听写后，按住 <kbd>右 Alt</kbd> 边说边看预览，松开就通过 Fcitx 上屏，按 <kbd>Esc</kbd> 取消。原话模式会保留识别到的重复、语气词和改口。
- **打字和听写按需安装。** Rust 打字引擎运行在 Fcitx 5 里，独立的语音进程空闲五分钟后退出。听写不占用剪贴板。

**每天都用得上的小功能**

- 选中学错的词，按 <kbd>Ctrl</kbd> + <kbd>Delete</kbd> 就能忘掉。
- 文字里已经有 `96kHz` 时，说「九十六千赫兹」可以再写成 `96kHz`。[单位怎么处理](docs/guide.zh.md#听写如何利用上下文)
- `niaho` 的首选还是「你好」。有南方口音，可以让 zh 和 z、sh 和 s、n 和 l 等不分。
- `kotovox-voice --file talk.wav` 列出录音里说的话。
- 一个文本文件存放你自己的名字和改词，打字和语音都用。
- 每页 3 到 9 个候选，任意 Fcitx 主题，中文标点，中英文之间可以自动加空格。
- 标为敏感的输入框不转换、不听写、不学习。

[全部按键和设置](docs/guide.zh.md)

### 模型和引擎

- **两个小模型。** tsubaki39 的 [Evil-1](https://huggingface.co/tsubaki39/Evil-1) 有 7,600 万参数，占 81 MB，判断哪一句和你前面写的最通顺。Gilgamesh-J 的 [X-ASR](https://github.com/Gilgamesh-J/X-ASR) 占 175 MB，一句话里混着中英文也能听。听写时，[每个猜测由两个模型一起打分](docs/design.md#hearing-and-understanding-at-the-same-time)。
- **专为打字写的 Rust 引擎。** 前面按键算过的结果都留着，只算新的一键，[中位数约 1.5 毫秒](docs/benchmarks.md#results-on-one-machine)。AVX-512、AVX2 和普通处理器的版本结果相同。
- **电脑忙的时候也跟手。** 一个线程被拖住，别的线程就接手。另有 4 个线程在持续计算时，95% 的转换在 13.5 毫秒内完成，[改进前约 70 毫秒](docs/benchmarks.md#comparing-the-same-work-under-contention)。

## 安装

**x86-64 电脑**需要已经能用的 Fcitx 5.1.12 或更高版本，例如 Debian 13、Ubuntu 26.04、Fedora 43 和 Arch Linux。第一次用 Fcitx 5，请先[把它设置好](https://fcitx-im.org/wiki/Setup_Fcitx_5/zh-cn)。不需要编译：

```sh
curl -LO https://github.com/rexllz/kotovox/releases/download/v0.1.0/kotovox-0.1.0-linux-x86_64.tar.gz
tar -xzf kotovox-0.1.0-linux-x86_64.tar.gz
cd kotovox-0.1.0-linux-x86_64
./install.sh
~/.local/bin/kotovox convert niaho zhegefunctionyouwenti
```

最后一条命令的两个首选应为「**你好**」和「**这个function有问题**」。需要听写时，把 `./install.sh` 换成 `./install.sh --voice`，也可以以后再加。安装器以当前用户运行，按固定的 SHA-256 校验下载资源，保留现有输入法组，不重启 Fcitx。

1. 等 Fcitx 下次启动时发现插件。如果已经装了 `gdbus`，也可以直接刷新运行中的 Fcitx。

   ```sh
   gdbus call --session --dest org.fcitx.Fcitx5 --object-path /controller \
     --method org.fcitx.Fcitx.Controller1.Refresh
   ```

2. 打开 `fcitx5-configtool`，保留原键盘，把 **Kotovox** 加入当前组并应用。在输入法菜单选中它，或运行 `fcitx5-remote -s kotovox`。
3. 用 `~/.local/bin/kotovox status` 检查插件是否加载。在编辑器里输入 `niaho` 并按 <kbd>空格</kbd>。如果安装了听写，还可以在原输入框按住 <kbd>右 Alt</kbd> 说话，松开后等文字上屏。

**卸载时**先切换到其他键盘，从输入法组移除 Kotovox，再运行 `./install.sh --uninstall`。设置和个人数据会保留。
[升级与卸载](docs/guide.zh.md#语音升级和卸载) · [GTK 3 和 X11 排查](docs/guide.zh.md#gtk-3-和-x11-输入)

- **只装打字，约 101 MiB。** `./install.sh` 安装中英混输、Evil-1 和雾凇拼音词典。
- **加上听写，共约 273 MiB。** `./install.sh --voice` 同时安装 X-ASR。两种体积都不含个人数据。

### Arch Linux 软件包

想让 pacman 管理 Kotovox（打字和听写都包含），可以自己打包：

```sh
sudo pacman -S --needed git base-devel
git clone --depth 1 https://github.com/rexllz/kotovox.git
cd kotovox/packaging/arch
makepkg -si
```

[打包配方](packaging/arch/PKGBUILD)会以当前用户编译已发布的版本、跑一遍测试，安装时才要求输入密码。过程中会下载约 230 MB 的模型和词典。以前用过 `./install.sh` 的话，先运行 `./install.sh --uninstall`，因为用户目录里的那份会优先使用。装好后从上面的第 1 步继续，并把 `~/.local/bin/kotovox` 换成 `kotovox`。卸载时先从输入法组移除 Kotovox，再运行 `sudo pacman -R kotovox`。

### 从源码编译

需要 Git、Rust 1.90+、C++20 编译器、`pkg-config` 和 Fcitx 5.1.12+ 开发文件。听写还需要 Rust 1.94+ 和 ALSA 开发文件。如果系统自带的 Rust 版本太旧，请从 [rustup.rs](https://rustup.rs) 安装。

| 系统 | 软件包（已含听写所需） |
|---|---|
| Arch Linux、CachyOS | `sudo pacman -S --needed git gcc pkgconf fcitx5 fcitx5-configtool alsa-lib` |
| Fedora 43 或更新 | `sudo dnf install git gcc-c++ pkgconf fcitx5-devel fcitx5-configtool alsa-lib-devel bzip2` |
| Debian 13、Ubuntu 26.04 或更新 | `sudo apt install git curl g++ pkg-config fcitx5 fcitx5-config-qt libfcitx5core-dev fcitx5-modules-dev libasound2-dev bzip2` |

```sh
git clone https://github.com/rexllz/kotovox.git
cd kotovox
./install.sh
```

## 下一句能用上哪些信息

假如你说的是项目名 **Kotovox**，听写却打成了 `code box`，在输入框里直接改好，再按 <kbd>回车</kbd>。下次如果你确实想写两个英文单词，也可以改回来。应用能把两次编辑都传给输入法时，Kotovox 可以学习哪种写法更符合前文。

| 光标前的文字 | 确认过两种用法后，可能选中的写法 |
|---|---|
| 今天启动 | **Kotovox** |
| 这两个单词是 | **code box** |

这组[受控解码示例](docs/benchmarks.md#choosing-between-a-name-and-the-literal-words)固定了声音候选，只改变前文。真人听写仍可能听错。学习会调整个人偏好，两个基础模型的权重保持不变。

### 隐私与控制

- **最近话题。** 内存里最多保留八轮，换输入框或超过十分钟后失效。
- **用词偏好。** 默认开启。选词、名字和确认的改词可能明文保存在本机。选中学过的候选，按 <kbd>Ctrl</kbd> + <kbd>Delete</kbd> 可删除这条记忆。
- **个人发音模板。** 默认关闭。开启后，词级声音特征可辅助判断分数接近的候选。
- **听写录音和改词样本。** 两项默认都关闭。要保存改词片段，还需要开启录音采样。两者共用 256 MiB 本地上限。

语音进程还可以参考本机应用、进程和 Git 项目名称。运行 `~/.local/bin/kotovox-voice --status` 可查看三个开关。标为敏感的输入框会跳过转换、听写和学习。X11 的 XIM 通道只用公共词汇，关闭学习和采样，但可能收不到密码框标记。**在未标记的输入框里输入密码时，请切到直接键盘布局。**

[听写如何学习](docs/guide.zh.md#听写如何利用上下文) · [清除本地数据](docs/guide.zh.md#隐私与本地文件) · [安全边界](docs/security.md)

## 已经验证了什么

**开发者预览版。** 已在 CachyOS、niri、Wayland 和 Fcitx 5.1.25 上验证。同一台机器上的 Alpine Linux 3.25 隔离环境也通过了离线安装、升级、卸载和缩放后的 GTK 3 XIM 回放测试。以下测试负载不同，换一台机器或换一个人说话，结果也会变化。

- **[项目名](docs/benchmarks.md#project-names)。** 前文提到项目名后，12 个虚构名称的首选全部保留了正确的大小写。清空前文和个人词表后，命中 0 个。
- **[打字延迟](docs/benchmarks.md#comparing-the-same-work-under-contention)。** 固定 4 个核心，每轮转换 862 键。无竞争线程时，95% 的转换不超过 **4.09 毫秒**，另有 4 个线程持续计算时为 **13.28–13.45 毫秒**，超过 10 毫秒目标。不含绘制。
- **[语速与准确率](docs/benchmarks.md#speech-rate-and-pauses)。** 18 人的 2,606 段纯中文录音，整体字符错误率 **5.71%**。其中每秒 6 字及以上的 294 段为 **7.16%**。
- **[拼接长句](docs/benchmarks.md#short-clips-and-joined-speech)。** 61 段测试录音中，最后一次解码耗时中位数 **173 毫秒**，P95 为 **342 毫秒**。[松键到绘制](docs/benchmarks.md#release-to-application-drawing)另测。

**上下文也会把错误带到下一句。** 在[一次较早的连续回放](docs/benchmarks.md#carrying-mistakes-into-the-next-turn)中，沿用前文使 2,471 段录音的字符错误率从 8.38% 降到 8.27%。另一组 222 段录音里，目标词命中从 9/14 降到 6/14。还有一组 5,067 段录音，加入[个人发音模板](docs/benchmarks.md#spelling-without-an-active-topic)后最终文字没有变化。

[复现打字测试](docs/benchmarks.md#run-locally) · [评估听写](docs/benchmarks.md#speech) · [中英混说测试](docs/benchmarks.md#mixed-language-conversations)

## 参与开发

可以先看[架构设计](docs/design.md)、[扩展方式](docs/extending.md)和[贡献指南](CONTRIBUTING.md)。下面这组测试无需模型、麦克风或桌面环境。

```sh
cargo test --locked -p kotovox-core -p kotovox-lm -p kotovox-cli
```

欢迎用中英文[反馈输入问题](https://github.com/rexllz/kotovox/issues/new?template=bug_report.md)。请用虚构文字复现，避免上传私人录音或个人词表。安全问题请走[私密报告渠道](SECURITY.md)。

## 致谢

Kotovox 用到了这些项目：

- tsubaki39 的 [Fcitx5 Nuiro](https://github.com/tsubaki39/fcitx5-nuiro) 和 [Evil-1](https://huggingface.co/tsubaki39/Evil-1) 模型，部分打字解码代码移植自 Nuiro。
- [雾凇拼音](https://github.com/iDvel/rime-ice)词库和 [Fcitx 5](https://github.com/fcitx/fcitx5)。
- 听写用 [X-ASR](https://github.com/Gilgamesh-J/X-ASR) 模型（k2-fsa 的 [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) 导出），由 [rten](https://github.com/robertknight/rten) 运行。

## 许可证

Copyright (C) 2026 rexllz。Kotovox 源码采用 [GPL-3.0-only](LICENSE)。
部分代码[移植自 Fcitx5 Nuiro](THIRD_PARTY_NOTICES.md#derived-code-gpl-30-only-5-notice)，原作者同时保留其版权。
外部模型、词库、依赖及参考项目各自保留原许可。
重新分发前请查看[第三方说明](THIRD_PARTY_NOTICES.md)。

如果你基于它开发，请注明出处并附上链接：

```md
Based on [Kotovox](https://github.com/rexllz/kotovox) by rexllz
```
