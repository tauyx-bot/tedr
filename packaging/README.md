# tedr Windows x64 离线包

## 安装、更新、回退

从可信渠道取得 ZIP 和 SHA-256，先用 `Get-FileHash .\tedr-版本-win-x64.zip` 核对，再**完整解压到独立目录**。在包含 `setup.cmd` 的目录打开普通用户 PowerShell。安装器不下载文件、不要求管理员权限、不修改 PATH、注册表或快捷方式。程序使用 Herdr，运行前仍需已有可用的 `hc`。系统无需另装 Node。

```powershell
.\setup.cmd install                 # 首次安装到 %LOCALAPPDATA%\Programs\tedr 并启动
.\setup.cmd status                  # JSON：current、previous（若有）
.\setup.cmd update                  # 在新版解压目录执行
.\setup.cmd rollback                # 切回上一版，再执行一次可切回
.\setup.cmd start                   # 校验并启动当前版本
```

各命令可加 `--root "D:\Apps\tedr"` 指定同一专用本地目录。安装、更新和回退默认运行所选版本的 `tedr.cmd`，加 `--no-start` 只切换不启动。日常直接运行安装根目录的 `tedr.cmd`。也可从已安装的 `versions\版本号\setup.cmd` 执行回退。不要将安装目录设为 `TEDR_HOME`、工作区或解压目录。

首次安装要求目标不存在。`versions\<version>` 并排存放完整版本，版本来自包根的 `release.json`。更新先校验 `sha256.json`，再复制到同卷临时目录并复核，最后重命名版本目录并原子替换根 `tedr.cmd`。该入口同时记录当前及上一版。相同版本仅复用清单与文件都一致的目录；不合并、不覆盖已有版本，不自动清理旧版。非托管入口、损坏文件或并发更新会报错。校验和用于识别损坏，不能代替可信签名。

安装器不结束进程、不控制后台排空、不迁移用户数据。切换前失败时保持原入口；切换成功后若启动失败，先查 `status`，再按需 `rollback`。突然断电可能留下 `.tedr-update.lock`，须先确认其中 PID 和其他安装进程均已退出，再移除该锁。用户数据、草稿和后台状态继续由启动器管理。

## 从源码构建

在仓库根目录运行，需现成的 `app/target/release/tedr.exe`、Windows 自带的 `tar.exe` 和固定版本 Node。构建器不会调用 Cargo 或联网。使用新的 `主.次.修订` 版本号，可带 `-rc.1` 等后缀。

```powershell
& 'C:\Program Files\nodejs\node.exe' packaging/build.mjs 1.0.0
& 'C:\Program Files\nodejs\node.exe' --test packaging/packaging.test.mjs
```

产物在 `packaging/out/tedr-1.0.0-win-x64/`，内有 ZIP、`.sha256` 和打包目录。`release.json` 的内容为 `{"version":"1.0.0"}`。测试在 `packaging/.test-*` 的临时目录准备两版模拟程序，实际运行打包的 `runtime/node.exe` 与 `tedr.cmd`，不打开真实界面、后台或用户会话。

## 发行材料

- `runtime/node.exe` 源自构建时的 `process.execPath`，要求 Windows x64 Node.js v26.15.1，SHA-256 对照 [官方发布清单](https://nodejs.org/dist/v26.15.1/SHASUMS256.txt) 的 `win-x64/node.exe`。
- `runtime/LICENSE` 为随源码保存的 [Node.js v26.15.1 LICENSE](https://github.com/nodejs/node/blob/v26.15.1/LICENSE)，含 Node 及其第三方许可。两者摘要均固定在 `setup.mjs`。
- 发行包保留 `THIRD_PARTY_NOTICES.md`、`app/THIRD_PARTY_NOTICES.md`、Sheprd 各组件的 `LICENSE`、`NOTICE`、`UPSTREAM.md` 和 Alma 的 `TRANSCRIPT-LICENSE.txt` 与来源记录。构建器不从 Rust 二进制推导其他依赖的许可证。
