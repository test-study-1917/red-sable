# Red Sable

Red Sable 是独立维护的 [Sable](https://git.sable.moe/SableClient/sable-next) 分支。它保留 Sable 的 Matrix 聊天与通话功能，并提供选区引用、专注收件箱、聊天记录导出等定制功能。

## 本次更新：同步 Sable 26.12.3

`11-1206upgrade` 已合入 Sable 26.12.3 及其后的更新，至上游提交 `70aaeff99`。

- **更快看到群消息。** 打开有未读消息的群时，如果需要加载更早的消息才能找到未读位置，先显示最新消息。等待期间可以继续浏览；想回到第一条未读消息时，点击「跳到未读」。
- **切换通话前先确认。** 正在通话时加入另一场通话，默认会询问是否离开当前通话。也可以从房间列表双击语音房入会，或在通话中关闭和恢复声音。
- **房间与消息操作。** 同步了上游的房间详情、空间排序和可自定义的消息滑动、双击动作。普通通知会区分主会话和消息线程的已读状态，读完主会话不会顺带清除线程里的未读提醒。

想试一下首屏加载？[启动本地开发服务](#getting-started-with-development)，打开一个积累了较多未读消息的群，试着滚动，再点「跳到未读」。

## 一、主要修改内容

### 1. 消息引用回复

改进消息引用功能。

- 支持选择消息中的部分文字。
- 选中文字后，可在菜单中插入 Markdown 引用，或创建关联原消息的引用回复。
- Markdown 引用后可以继续输入；引用回复保留选中文本在原消息中的位置。
- 收到的引用回复支持展开原文、突出显示选中片段及跳转到原消息。
- 调整消息菜单及文本选择相关逻辑。

### 2. 通知中心

修改通知中心的界面与相关处理逻辑。

- 增加集中查看通知的界面。
- 改进表情回应相关通知的显示。
- 调整通知的已读状态和历史记录展示。
- 改进通知入口及未读提示。
- 调整通知列表的布局和显示密度。

通知功能仍在持续完善中。

### 3. 书签功能

调整消息书签的管理与显示方式。

- 优化书签列表布局。
- 缩小书签内容预览占用的空间。
- 采用更加紧凑的书签展示形式。
- 改进书签入口与相关界面。

### 4. 视频及语音通话

Red Sable 保留与 **Element Call** 兼容的语音及视频通话。聊天和通话可左右并排或上下排列，查看消息时不用离开通话。通话还保留「结束所有人的通话」和折叠参与者面板的功能。

### 5. 消息媒体显示

改进尚未预览的图片消息的显示方式。

- 调整未预览图片的占位区域。
- 增强图片消息的视觉辨识度。
- 避免未加载的图片消息过于狭小而被忽略。
- 优化相关消息布局。

### 6. 中文本地化

对简体中文语言文件和部分界面文字进行了调整。

- 补充和修改简体中文翻译。
- 调整部分按钮、菜单及通知文字。
- 改善中文界面的使用体验。

部分翻译及语言切换问题仍需进一步检查。

### 7. 自定义主题及界面

增加和调整自定义界面样式。

主要包括：

- Light - Large Rooms 自定义主题。
- 房间和消息区域的布局调整。
- 部分按钮、面板和菜单的显示优化。
- 通知中心和书签列表的紧凑化设计。

### 8. 聊天记录导出

在房间中打开搜索面板，点击「聊天记录」，再选择导出格式。

- 按日期时间、发送者、关键词和消息类型筛选记录。
- 支持 TXT、Markdown 和 HTML 格式。
- 可逐步加载更早的记录，并在导出前自动补载历史。
- 未加载完整历史时，导出文件会标明记录范围。
- 支持查看媒体和跳转至原消息。

## 二、分支说明

| 分支 | 说明 |
|---|---|
| `main` | Red Sable 主分支 |
| `11-1206upgrade` | Sable 26.12.3 及后续更新的同步分支 |
| `sable-custom` | 早期自定义修改版快照 |
| `sable-custom-upgrade-review` | 基于 Sable 2.3.9 的本地修改版快照 |

后续开发通过功能分支合并到 `main`；历史快照分支保留用于对照。

# <img src="src/lib/assets/res/svg/logo.svg" alt="Sable" width="32" height="32"> Sable 上游参考

[上游英文说明](https://git.sable.moe/SableClient/sable-next/src/branch/main/README.md) | [上游简体中文说明](README_zh.md)

下方的官网、应用商店和下载链接均指向 Sable 官方版本。要体验 Red Sable 的定制功能，请使用本仓库的[开发服务](#getting-started-with-development)。

An almost stable Matrix client, written from scratch in Rust and Svelte.  
Trying to be feature-complete while enhancing the user experience with quality-of-life features, cosmetics, utilities and sheer usability.

Join the Matrix space at [#sable:sable.moe](https://link.sable.moe/#/#sable:sable.moe) for project & feature discussions, help with issues, and meowing.

The **web build** is deployed to [app.sable.moe](https://app.sable.moe/) and the nightly beta is at [dev.sable.moe](https://dev.sable.moe/). Read on for installation instructions.

# Installation

<a href="https://git.sable.moe/SableClient/sable-next/releases/latest"><img alt="Windows" src="https://img.shields.io/badge/Windows-0078D6?style=for-the-badge"></a>
&nbsp;
<a href="https://play.google.com/store/apps/details?id=moe.sable.client"><img alt="Google Play" src="https://img.shields.io/badge/Google_Play-3DDC84?style=for-the-badge&logo=googleplay&logoColor=white"></a>
&nbsp;
<a href="https://flathub.org/apps/moe.sable.client"><img alt="Flathub" src="https://img.shields.io/badge/Flathub-4A86CF?style=for-the-badge&logo=flathub&logoColor=white"></a>
&nbsp;
<a href="https://apt.izzysoft.de/packages/moe.sable.client"><img alt="IzzyOnDroid" src="https://img.shields.io/badge/IzzyOnDroid-1A73E8?style=for-the-badge&logo=fdroid&logoColor=white"></a>
&nbsp;
<a href="https://apps.obtainium.imranr.dev/redirect?r=obtainium://app/%7B%22id%22%3A%22moe.sable.client%22%2C%22url%22%3A%22https%3A%2F%2Fgit.sable.moe%2FSableClient%2Fsable-next%22%2C%22author%22%3A%22SableClient%22%2C%22name%22%3A%22Sable%22%2C%22preferredApkIndex%22%3A0%2C%22additionalSettings%22%3A%22%7B%5C%22about%5C%22%3A%5C%22The%20next%20Sable%20Matrix%20client%5C%22%2C%5C%22apkFilterRegEx%5C%22%3A%5C%22android-universal%5C%5C%5C%5C.apk%24%5C%22%2C%5C%22fallbackToOlderReleases%5C%22%3Atrue%7D%22%2C%22overrideSource%22%3A%22Codeberg%22%7D"><img alt="Add to Obtainium" src="https://img.shields.io/badge/Add_to_Obtainium-6750A3?style=for-the-badge"></a>

## Android

### Google Play

<a href="https://play.google.com/store/apps/details?id=moe.sable.client"><img alt="Google Play" src="https://img.shields.io/badge/Google_Play-3DDC84?style=for-the-badge&logo=googleplay&logoColor=white"></a>

Click the button above or [this link](https://play.google.com/store/apps/details?id=moe.sable.client) to download Sable from Google Play.

### IzzyOnDroid

<a href="https://apt.izzysoft.de/packages/moe.sable.client"><img alt="IzzyOnDroid" src="https://img.shields.io/badge/IzzyOnDroid-1A73E8?style=for-the-badge&logo=fdroid&logoColor=white"></a>

Use an F-Droid client, like [Neo Store](https://github.com/NeoApplications/Neo-Store) or [Droid-ify](https://droidify.app/), to download Sable from the [IzzyOnDroid repository](https://apt.izzysoft.de/packages/moe.sable.client).

### Obtainium

APKs ship with every build, and [Obtainium](https://obtainium.imranr.dev) updates them straight from Forgejo. Each build also publishes an `obtainium.json` app config.

#### Stable

<a href="https://apps.obtainium.imranr.dev/redirect?r=obtainium://app/%7B%22id%22%3A%22moe.sable.client%22%2C%22url%22%3A%22https%3A%2F%2Fgit.sable.moe%2FSableClient%2Fsable-next%22%2C%22author%22%3A%22SableClient%22%2C%22name%22%3A%22Sable%22%2C%22preferredApkIndex%22%3A0%2C%22additionalSettings%22%3A%22%7B%5C%22about%5C%22%3A%5C%22The%20next%20Sable%20Matrix%20client%5C%22%2C%5C%22apkFilterRegEx%5C%22%3A%5C%22android-universal%5C%5C%5C%5C.apk%24%5C%22%2C%5C%22fallbackToOlderReleases%5C%22%3Atrue%7D%22%2C%22overrideSource%22%3A%22Codeberg%22%7D"><img alt="Add to Obtainium" src="https://img.shields.io/badge/Add_to_Obtainium-6750A3?style=for-the-badge"></a>
&nbsp;
<a href="https://git.sable.moe/SableClient/sable-next/releases/download/latest/obtainium.json"><img alt="App config" src="https://img.shields.io/badge/App_config-6B7280?style=for-the-badge"></a>

```
moe.sable.client
BC:9F:83:A1:AC:9C:33:2D:F7:39:75:96:2E:78:B5:57:24:D0:6A:EE:E7:3E:FF:8B:7B:78:52:61:AD:48:62:8B
```

#### Nightly

<a href="https://apps.obtainium.imranr.dev/redirect?r=obtainium://app/%7B%22id%22%3A%22moe.sable.next.nightly%22%2C%22url%22%3A%22https%3A%2F%2Fgit.sable.moe%2FSableClient%2Fsable-next%22%2C%22author%22%3A%22SableClient%22%2C%22name%22%3A%22Sable%20Next%20Nightly%22%2C%22preferredApkIndex%22%3A0%2C%22additionalSettings%22%3A%22%7B%5C%22about%5C%22%3A%5C%22The%20next%20Sable%20Matrix%20client%20(nightly)%5C%22%2C%5C%22apkFilterRegEx%5C%22%3A%5C%22android-universal%5C%5C%5C%5C.apk%24%5C%22%2C%5C%22includePrereleases%5C%22%3Atrue%2C%5C%22filterReleaseTitlesByRegEx%5C%22%3A%5C%22%5ENightly%20build%20%5C%22%7D%22%2C%22overrideSource%22%3A%22Codeberg%22%7D"><img alt="Add to Obtainium" src="https://img.shields.io/badge/Add_to_Obtainium-6750A3?style=for-the-badge"></a>
&nbsp;
<a href="https://git.sable.moe/SableClient/sable-next/releases/download/nightly/obtainium.json"><img alt="App config" src="https://img.shields.io/badge/App_config-6B7280?style=for-the-badge"></a>
```
moe.sable.next.nightly
BC:9F:83:A1:AC:9C:33:2D:F7:39:75:96:2E:78:B5:57:24:D0:6A:EE:E7:3E:FF:8B:7B:78:52:61:AD:48:62:8B
```

#### Setup & install

1. Install [Obtainium](https://obtainium.imranr.dev).
2. Tap **Add to Obtainium** above. Choose the nightly config if you want to receive pre-releases. Alternatively, download `obtainium.json` and import it with **Import/Export → Import from file**.
3. (Optional) Verify the download is genuine using [**AppVerifier**](https://github.com/soupslurpr/AppVerifier).

Apps added before the move to per-build prereleases have to be removed and re-added.

## Desktop

### Windows

<a href="https://git.sable.moe/SableClient/sable-next/releases/latest"><img alt="Windows" src="https://img.shields.io/badge/Windows-0078D6?style=for-the-badge"></a>

The Windows build automatically checks for updates. Download and run [the setup](https://git.sable.moe/SableClient/sable-next/releases/latest).

### Linux

#### Flatpak

<a href="https://flathub.org/apps/moe.sable.client"><img alt="Flathub" src="https://img.shields.io/badge/Flathub-4A86CF?style=for-the-badge&logo=flathub&logoColor=white"></a>

Stable builds are on [Flathub](https://flathub.org/apps/moe.sable.client). Nightly builds have their own Flatpak remote, rebuilt from `main` on every push:

```bash
flatpak remote-add --if-not-exists sable-next-nightly https://sableclient.github.io/sable-next/sable-next-nightly.flatpakrepo
flatpak install sable-next-nightly moe.sable.next.electron.Nightly
```

#### Arch Linux

<a href="https://archlinux.org/packages/extra/x86_64/sable/"><img alt="Arch Linux extra" src="https://img.shields.io/badge/Arch_Linux-extra-1793D1?style=for-the-badge&logo=archlinux&logoColor=white"></a>

Install from the official repositories:

```bash
sudo pacman -S sable
```

For nightly builds, install `sable-nightly-bin` from the AUR with your preferred AUR helper. See the
[AUR upgrade notes](packaging/aur/README.md) when upgrading older packages.

#### Nix

```bash
nix run git+https://git.sable.moe/SableClient/sable-next#sable-desktop
```

#### Using Forgejo Repositories

Packages are published to the Forgejo repositories at `git.sable.moe`. Use `nightly` instead of `stable` for nightly builds; the package is then `sable-nightly`.

##### Debian, Ubuntu

```bash
sudo curl https://git.sable.moe/api/packages/SableClient/debian/repository.key -o /etc/apt/keyrings/forgejo-SableClient.asc
echo "deb [arch=amd64,arm64 signed-by=/etc/apt/keyrings/forgejo-SableClient.asc] https://git.sable.moe/api/packages/SableClient/debian stable main" | sudo tee /etc/apt/sources.list.d/sable.list
sudo apt update && sudo apt install sable
```

##### Fedora, RHEL, openSUSE
```bash
sudo dnf config-manager addrepo --from-repofile=https://git.sable.moe/api/packages/SableClient/rpm/stable.repo
sudo dnf install sable
```

### FreeBSD

Stable releases ship `sable-<version>-freebsd-x64.tar.gz`, which runs on the system Electron. It does not update itself, and screen sharing cannot capture a single app's audio.

```sh
sudo pkg install electron45
tar -xzf sable-<version>-freebsd-x64.tar.gz
./sable-<version>/sable
```

### MacOS (Homebrew)

<a href="https://git.sable.moe/SableClient/homebrew-sable"><img alt="Homebrew" src="https://img.shields.io/badge/Homebrew-FBB040?style=for-the-badge&logo=homebrew&logoColor=black"></a>

Install using Homebrew:

```bash
brew install --cask SableClient/sable/sable
```

The cask is published to the GitHub tap, which `brew install` taps by default, and to a Forgejo mirror: `brew tap SableClient/sable https://git.sable.moe/SableClient/homebrew-sable.git`.

## iOS

### App Store

<a href="https://apps.apple.com/us/app/sable-chat/id6820482696"><img alt="Download on the App Store" src="https://img.shields.io/badge/App_Store-0D96F6?style=for-the-badge&logo=appstore&logoColor=white"></a>

To try new versions early, join the [TestFlight beta](https://testflight.apple.com/join/PT2DSC3f).

### AltStore PAL

In the EU, [AltStore PAL](https://altstore.io) installs the same notarized build as the App Store.

<a href="https://intradeus.github.io/http-protocol-redirector?r=altstore-pal://source?url=https://git.sable.moe/SableClient/sable-next/releases/download/latest/altstore-pal-source.json"><img alt="Add to AltStore PAL" src="https://img.shields.io/badge/Add_to_AltStore_PAL-7C3AED?style=for-the-badge"></a>
&nbsp;
<a href="https://git.sable.moe/SableClient/sable-next/releases/download/latest/altstore-pal-source.json"><img alt="Direct URL" src="https://img.shields.io/badge/Direct_URL-6B7280?style=for-the-badge"></a>

The [`altstore-pal.yml`](.forgejo/workflows/altstore-pal.yml) workflow publishes each version once Apple approves it and AltStore has processed it.

To add the source manually, paste this URL into AltStore PAL:

```text
https://git.sable.moe/SableClient/sable-next/releases/download/latest/altstore-pal-source.json
```

If PAL reports a missing `marketplaceID`, check that you used `altstore-pal-source.json`.

### AltStore Classic / SideStore

iOS builds are unsigned IPAs distributed through [AltStore Classic](https://altstore.io) and [SideStore](https://sidestore.io). Each release publishes its IPA with an `altstore-source.json` that lists it.

#### Stable source

<a href="https://intradeus.github.io/http-protocol-redirector?r=altstore://source?url=https://git.sable.moe/SableClient/sable-next/releases/download/latest/altstore-source.json"><img alt="Add to AltStore Classic" src="https://img.shields.io/badge/Add_to_AltStore_Classic-7C3AED?style=for-the-badge"></a>
&nbsp;
<a href="https://intradeus.github.io/http-protocol-redirector?r=sidestore://source?url=https://git.sable.moe/SableClient/sable-next/releases/download/latest/altstore-source.json"><img alt="Add to SideStore" src="https://img.shields.io/badge/Add_to_SideStore-2563EB?style=for-the-badge"></a>
&nbsp;
<a href="https://git.sable.moe/SableClient/sable-next/releases/download/latest/altstore-source.json"><img alt="Direct URL" src="https://img.shields.io/badge/Direct_URL-6B7280?style=for-the-badge"></a>

#### Nightly source

<a href="https://intradeus.github.io/http-protocol-redirector?r=altstore://source?url=https://git.sable.moe/SableClient/sable-next/releases/download/nightly/altstore-source.json"><img alt="Add to AltStore Classic" src="https://img.shields.io/badge/Add_to_AltStore_Classic-7C3AED?style=for-the-badge"></a>
&nbsp;
<a href="https://intradeus.github.io/http-protocol-redirector?r=sidestore://source?url=https://git.sable.moe/SableClient/sable-next/releases/download/nightly/altstore-source.json"><img alt="Add to SideStore" src="https://img.shields.io/badge/Add_to_SideStore-2563EB?style=for-the-badge"></a>
&nbsp;
<a href="https://git.sable.moe/SableClient/sable-next/releases/download/nightly/altstore-source.json"><img alt="Direct URL" src="https://img.shields.io/badge/Direct_URL-6B7280?style=for-the-badge"></a>

#### Setup & install

1. Set up [AltStore Classic](https://faq.altstore.io/altstore-classic/altserver) or [SideStore](https://docs.sidestore.io) on your device.
2. Tap a button above, or add the source manually (swap `latest` for `nightly` in the URL for the nightly channel):
   - AltStore Classic: `altstore://source?url=https://git.sable.moe/SableClient/sable-next/releases/download/latest/altstore-source.json`
   - SideStore: `sidestore://source?url=https://git.sable.moe/SableClient/sable-next/releases/download/latest/altstore-source.json`
3. Install Sable v2 from the source. AltStore/SideStore re-sign the unsigned IPA with your personal development certificate at install time, so apps refresh every 7 days on a free account.

Both configs come from the `obtainium` and `altstore` jobs in [`tauri-build.yml`](.forgejo/workflows/tauri-build.yml).

## Other Releases
<a href="https://git.sable.moe/SableClient/sable-next/releases/latest"><img alt="Latest Releases" src="https://img.shields.io/badge/Download-181717?style=for-the-badge&logo=forgejo"></a>
&nbsp;
<a href="https://git.sable.moe/SableClient/sable-next/releases/latest"><img alt="Download APK" src="https://img.shields.io/badge/Download_APK-6B7280?style=for-the-badge&logo=android&logoColor=white"></a>

If your platform is not listed or you would like to download packages directly, check the [latest releases](https://git.sable.moe/SableClient/sable-next/releases/latest).

# Getting Started with Development

> You can read more about getting started [on the developer wiki](https://git.sable.moe/SableClient/sable-next/wiki/Getting-started).

安装 [mise](https://mise.jdx.dev/installing-mise.html) 后，在 Red Sable 仓库目录运行：

```bash
mise run setup    # 安装工具、项目依赖和 Git hooks
mise run dev      # 构建开发版 WASM 并启动服务
```

在浏览器打开 [http://localhost:3001/](http://localhost:3001/)。修改 Rust 时可在另一个终端运行 `mise run wasm:watch`，自动重建开发版 WASM。运行 `pnpm build` 会先生成优化后的 WASM，再打包前端。

`pnpm test:e2e` generates its WASM bundle in `src/generated/wasm-e2e/`, so it
can run while the development server is using `src/generated/wasm/`.

Run `mise tasks` for the full list.

## Building without mise

Put Node, pnpm, Rust (with the `wasm32-unknown-unknown` target),
`wasm-bindgen-cli` (the version in `Cargo.lock`), and binaryen
on your `PATH`, then run `pnpm install` and `pnpm build`.

## Self-hosting

See the [web client guide](https://docs.sable.moe/installation/self-hosting/) for
Docker and client configuration, or the
[server mode guide](https://docs.sable.moe/installation/server-mode/) to run Sable
and its Matrix stores on your server.

## Apps

Desktop builds (**Windows**, **macOS**, **Linux**) use [Electron](https://www.electronjs.org); see [`electron/README.md`](electron/README.md). **Android** and **iOS** use [Tauri](https://v2.tauri.app).

```bash
mise run electron             # Build the web assets and start the desktop app
mise run electron:package     # Package the desktop app for this platform
mise run tauri:setup          # Shared Rust/system dependencies, including Linux packages
mise run tauri:icons          # Regenerate native icons after changing the logo SVG
mise run tauri:setup:macos    # macOS: Xcode
mise run tauri:setup:android  # Android: SDK packages + NDK
mise run tauri:setup:ios      # iOS: Xcode project + CocoaPods (macOS)
```

Every push to `main` publishes bundles for all targets as a distinct
[nightly prerelease](https://git.sable.moe/SableClient/sable-next/releases).
Linux x86_64, macOS arm64, Android and iOS build here; Windows, Linux aarch64
and, for stable releases only, macOS x86_64 build on the GitHub mirror and
attach their bundles, with attestations, to the same release. Pushing a `v*`
tag publishes a stable release the same way. Stable releases also get a
FreeBSD bundle from the GitHub mirror.

The web build ships with every release as `sable-<version>-web.tar.gz`.
Extract it into your web root to serve the app yourself; see
[`Caddyfile`](Caddyfile) for an example configuration.

## Contributing

See [`CONTRIBUTING.md`](CONTRIBUTING.md).

## Translations

<a href="https://translate.ow-ops.eu/projects/sable-next/"><img alt="Translation status" src="https://translate.ow-ops.eu/widget/sable-next/svg-badge.svg"></a>

Help translate Sable on [Weblate](https://translate.ow-ops.eu/projects/sable-next/). Translations sync back to this repository, so don't edit the locale files directly.

## License

AGPL-3.0-or-later, with an additional permission for App Store executables under MPL 2.0 (See [`LICENSE`](LICENSE)). The Sable name and logo are covered by [`TRADEMARKS.md`](TRADEMARKS.md).
