<img src="assets/Gridbox-128.png" width="80" alt="Gridbox">

# 方格工具箱 · Gridbox

用 Rust 和 Slint 编写的桌面批量重命名工具。文件在本地处理。

[下载正式版及 SHA-256 校验文件](https://github.com/cut-hand/Gridbox/releases/latest)

- macOS 12 及以上的 Apple 芯片机型（arm64）解压后将 Gridbox.app 拖入应用程序。使用本地签名，未经 Apple 公证，系统可能提示无法验证开发者。
- Windows x64 解压后运行 Gridbox.exe。程序没有商业代码签名。

## 从首页选择工具

1. **重命名文件**　参考 [RFile](https://github.com/cut-hand/RFile) 的规则顺序。支持时间识别、DJI 色彩模式、模板、正则、替换和增删文字。模板默认 `{original}_{camera}`。设备字段缺失时留空，部分视频或相机格式无法识别，请检查预览。
2. **重命名文件夹**　支持替换、添加文字、编号和删除首尾字符。两个方向可以分别设置数量，例如从“01旅行原图”前后各去掉两个字符，得到“旅行”。只改文件夹名。
3. **行序 · [LineRename](https://github.com/cut-hand/LineRename)**　将逐行命名流程移植到桌面端。选目录或拖入同目录的多个文件，只处理顶层。左侧每行一个新名称，忽略空行。右侧按自然顺序排列，可用箭头调序。默认保留扩展名，粘贴完整文件名时取消勾选。允许批次内互换，跳过重名、无效、已占用或缺少名称的项目。

## 执行与恢复

先用副本试跑，核对目录、预览和待改数量后再确认。处理期间请勿关闭程序、同步或编辑文件。程序分两步改名，出错后尝试回退。如回退受阻，请保留临时项和备份。

三个工具均支持撤销上一次操作，切换工具前请先确认结果。仅行序会在源目录创建 `.linerename-backup-*` 完整备份，需额外磁盘空间。大文件复制和 SHA-256 校验可能耗时。

重启后进入行序，点击“从备份恢复”，选择原文件夹。程序会查找最近一份校验通过的 Gridbox 备份，确认后恢复文件名。此格式与网页版独立。文件缺失或内容改变时无法自动还原该批次，可按 journal.json 的 records 数组顺序，从 0.bin 开始手动取回文件副本。确认不再需要时可自行清理备份。

## 本地构建

使用 Rust 1.90.0 和 Cargo.lock。Windows 使用 MSVC、C++ 生成工具及 Windows SDK，确保 rc.exe 位于 PATH。macOS 安装 Xcode 命令行工具。

```sh
cargo test --release --locked
cargo build --release --locked
```

Apple 芯片 Mac 可运行 `bash scripts/package-macos.sh` 生成应用压缩包。参见 [第三方说明](THIRD_PARTY.md)。
