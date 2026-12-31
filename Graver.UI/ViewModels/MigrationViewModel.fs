namespace Graver.UI.ViewModels

open System
open System.IO
open System.Text
open System.Threading.Tasks
open System.Windows.Input
open Avalonia.Platform.Storage
open CommunityToolkit.Mvvm.Input
open Graver.UI

module internal PackageFile =
    let utf8 = UTF8Encoding(false, true)

    let read limit (input: Stream) = task {
        let bytes = Array.zeroCreate<byte> (limit + 1)
        let! count = input.ReadAtLeastAsync(Memory bytes, bytes.Length, throwOnEndOfStream = false)
        if count > limit then raise (Ipc.ServiceRejectedException $"文件不能超过 {limit / 1024} KiB。")
        let text = utf8.GetString(bytes, 0, count)
        return if text.StartsWith('\uFEFF') then text.Substring(1) else text
    }

    let choose (storage: IStorageProvider) title limit = task {
        let! files = storage.OpenFilePickerAsync(FilePickerOpenOptions(Title = title))
        if files.Count = 0 then return None
        else
            use file = files[0]
            use! input = file.OpenReadAsync()
            let! text = read limit input
            return Some(file.Name, text)
    }

    let error (e: exn) =
        match e with
        | Ipc.ServiceRejectedException message -> message
        | :? DecoderFallbackException -> "文件不是有效的 UTF-8 文本。"
        | :? Json.JsonException -> "JSON 格式无效，请检查迁移包。"
        | :? TimeoutException | :? OperationCanceledException -> "本地服务未响应，请重新读取并核对。"
        | _ -> "操作未完成，请检查文件、权限和服务版本。"

type MigrationViewModel(client: Ipc.Client, blocked: unit -> string option, refresh: unit -> Task<unit>) as this =
    inherit ViewModelBase()

    let mutable busy = false
    let mutable pending: string option = None
    let mutable status = "仅导出已保存的配置。请妥善保管明文文件。"
    let confirm = AsyncRelayCommand(Func<Task>(fun () -> this.Confirm()))
    let cancel = RelayCommand(Action(fun () -> this.Cancel()))

    member _.Status = status
    member _.Idle = not busy
    member _.Pending = pending.IsSome
    member _.ConfirmCommand = confirm :> ICommand
    member _.CancelCommand = cancel :> ICommand

    member private this.Notify() =
        for name in ["Status"; "Idle"; "Pending"] do this.OnPropertyChanged(name)

    member private this.Run(action: unit -> Task<string>) = task {
        if not busy then
            busy <- true
            this.Notify()
            try
                let! message = action()
                status <- message
            with e -> status <- PackageFile.error e
            busy <- false
            this.Notify()
    }

    member private _.Stage(source) =
        Ipc.checkPackage source |> ignore
        // Keep the selected content, not a path that could change before confirmation.
        pending <- Some source

    member this.PrepareImport(input: Stream) =
        this.Run(fun () -> task {
            pending <- None
            let! source = PackageFile.read Ipc.configLimit input
            this.Stage(source)
            return "迁移包已读取，尚未覆盖本机配置。"
        })

    member this.ChooseImport(storage: IStorageProvider) =
        this.Run(fun () -> task {
            pending <- None
            let! file = PackageFile.choose storage "选择 UTF-8 JSON 迁移包" Ipc.configLimit
            match file with
            | None -> return "未选择迁移包。"
            | Some(name, source) ->
                this.Stage(source)
                return $"已选择「{name}」，尚未覆盖本机配置。"
        })

    member private this.Cancel() =
        if not busy then
            pending <- None
            status <- "已取消导入。"
            this.Notify()

    member private this.Confirm() =
        this.Run(fun () -> task {
            match pending, blocked() with
            | None, _ -> return "请先选择迁移包。"
            | _, Some reason -> return reason
            | Some source, None ->
                let! _ = client.ImportConfig(source)
                pending <- None
                try
                    do! refresh()
                    return "已导入并关闭词频学习。本机学习记录、分类词库和登录启动设置未改变。"
                with _ -> return "配置已导入，但页面未能刷新。请重新读取各页后再编辑。"
        })

    member private _.Write(source: string, output: Stream) = task {
        do! output.WriteAsync(ReadOnlyMemory(PackageFile.utf8.GetBytes(source)))
        return "已导出 UTF-8 明文迁移包，请妥善保管。"
    }

    member this.ExportTo(output: Stream) =
        this.Run(fun () -> task {
            let! source = client.ExportConfig()
            return! this.Write(source, output)
        })

    member this.Export(storage: IStorageProvider) =
        this.Run(fun () -> task {
            let options = FilePickerSaveOptions(Title = "导出明文配置迁移包", SuggestedFileName = "Graver-config.json",
                                                DefaultExtension = "json")
            let! result = storage.SaveFilePickerAsync(options)
            if isNull result then return status
            else
                use file = result
                let path = file.TryGetLocalPath()
                if String.IsNullOrEmpty(path) || File.Exists(path) then
                    return "请选择新的本地文件名，不覆盖已有文件。"
                else
                    let! source = client.ExportConfig()
                    use output = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None, 4096, true)
                    return! this.Write(source, output)
        })
