namespace Graver.UI

open System
open System.Diagnostics
open System.IO
open System.Security.Principal
open System.Threading.Tasks
open Microsoft.Win32

module LocalService =
    let private service = Path.Combine(AppContext.BaseDirectory, "graver-service.exe")
    let private runKey = @"Software\Microsoft\Windows\CurrentVersion\Run"
    let private entry = "Graver Input Service"
    let private command = $"\"{Environment.ProcessPath}\" --start-service"

    let packaged =
        OperatingSystem.IsWindows()
        && String.Equals(Path.GetFileName(Environment.ProcessPath), "Graver.UI.exe", StringComparison.OrdinalIgnoreCase)
        && File.Exists(service)

    let private checkUser () =
        if not packaged then invalidOp "请从开发包打开设置。"
        use current = WindowsIdentity.GetCurrent()
        if WindowsPrincipal(current).IsInRole(WindowsBuiltInRole.Administrator) then
            invalidOp "请使用普通权限运行设置和组字服务。"

    let private online (client: Ipc.Client) = task {
        try
            do! client.Ping()
            return true
        with
        | :? TimeoutException | :? IOException | :? OperationCanceledException -> return false
    }

    let start () = task {
        checkUser ()
        let client = Ipc.Client(Ipc.pipeName())
        let! running = online client
        if not running then
            let options = ProcessStartInfo(service, "--pipe", UseShellExecute = false, CreateNoWindow = true,
                                           WorkingDirectory = AppContext.BaseDirectory)
            use child = Process.Start(options)
            let! ready = online client
            if not ready then invalidOp "启动失败，未收到组字服务应答。"
    }

    let private ownsEntry (key: RegistryKey) =
        match key.GetValue(entry, null, RegistryValueOptions.DoNotExpandEnvironmentNames) with
        | null -> false
        | :? string as value when String.Equals(value, command, StringComparison.OrdinalIgnoreCase) -> true
        | _ -> invalidOp "登录启动项已指向其他位置，请先在原版本中关闭。"

    let loginEnabled () =
        checkUser ()
        use key = Registry.CurrentUser.OpenSubKey(runKey)
        not (isNull key) && ownsEntry key

    let setLogin enabled =
        checkUser ()
        if enabled && command.Length > 260 then invalidOp "安装目录过长，无法添加登录启动项。"
        use key = Registry.CurrentUser.CreateSubKey(runKey)
        if ownsEntry key <> enabled then
            if enabled then key.SetValue(entry, command, RegistryValueKind.String)
            else key.DeleteValue(entry, false)
        ownsEntry key
