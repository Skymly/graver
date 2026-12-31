# Graver Windows 开发包

未签名，仅供可恢复的 x64 Windows 测试机使用。此包不代表已通过安装、系统按键路由或记事本验收。仅运行自己构建或确认来源可信的版本。请完整解压，不要从压缩包中直接运行。

1. **普通用户**打开 `app\Graver.UI.exe`，选择「本机服务 → 启动并连接」。也可以运行 `app\Graver.UI.exe --start-service`，只启动组字服务。设置界面包含 .NET 运行时。登录启动默认关闭，在「本机服务」中单独启用或关闭，作用于当前用户。不要以管理员运行服务和界面。
2. 用 64 位 PowerShell 在解压目录执行 `.\tools\dev-ime.ps1 Status` 和 `.\tools\dev-ime.ps1 Install -IncludeX86 -WhatIf`。预演不改系统。仅在确认需要安装后，管理员执行 `.\tools\dev-ime.ps1 Install -IncludeX86`。安装脚本将两个 TSF DLL 复制至 Program Files 并注册，不改变默认键盘。服务和设置仍从解压目录启动。
3. 在 Windows 简体中文语言选项中添加 Graver，切换至新键盘。输入 `nihao`，空格选首词，数字选词，回车保留原拼写，Esc 取消。不能出现候选或上屏时，请记录系统、程序版本和输入法列表，再切回原键盘。不要放宽管道权限。
4. 移动包、升级或卸载前，先从原包关闭登录启动，切换回其他键盘，在系统设置移除 Graver，退出设置并在任务管理器中结束本包的 `graver-service.exe`。管理员执行 `.\tools\dev-ime.ps1 Uninstall -IncludeX86`，用 `Status` 确认两个视图，注销并重新登录释放 DLL。脚本保留 DLL、解压目录与 `%LOCALAPPDATA%\Graver` 的设置、短语和可选词频。不会自动替换不同版本的 DLL；尚不支持原地升级。
