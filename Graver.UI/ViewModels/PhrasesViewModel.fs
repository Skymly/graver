namespace Graver.UI.ViewModels

open System
open System.IO
open System.Text
open System.Threading.Tasks
open System.Windows.Input
open Avalonia.Platform.Storage
open CommunityToolkit.Mvvm.Input
open Graver.UI

exception private DraftException of string

type PhrasesViewModel(client: Ipc.Client) as this =
    inherit ViewModelBase()

    let mutable loaded: Ipc.SourceDocument option = None
    let mutable source = ""
    let mutable busy = false
    let mutable discard = false
    let mutable status = "正在读取短语…"
    let reload = AsyncRelayCommand(Func<Task>(fun () -> this.Reload()))
    let save = AsyncRelayCommand(Func<Task>(fun () -> this.Save()))
    let utf8 = UTF8Encoding(false, true)

    member _.Status = status
    member _.Idle = not busy
    member _.Ready = not busy && loaded.IsSome
    member _.Dirty = loaded |> Option.exists (fun value -> value.Source <> source)
    member this.CanSave = this.Ready && (this.Dirty || loaded.Value.Recovered)
    member _.LoadCommand = reload :> ICommand
    member _.SaveCommand = save :> ICommand
    member this.Source
        with get() = source
        and set (text: string) =
            let value = if isNull text then "" else text.ReplaceLineEndings("\n")
            if source <> value then
                source <- value
                discard <- false
                status <- if this.Dirty then "草稿尚未保存" else "与本地短语一致"
                this.Notify()

    member private this.Notify() =
        for name in ["Source"; "Ready"; "Idle"; "CanSave"; "Dirty"; "Status"] do
            this.OnPropertyChanged(name)

    member private this.Run(action: unit -> Task<string>) : Task =
        task {
            if not busy then
                busy <- true
                this.Notify()
                try
                    let! message = action()
                    status <- message
                with
                | Ipc.ServiceRejectedException message | DraftException message -> status <- message
                | :? DecoderFallbackException -> status <- "文件不是有效的 UTF-8 文本。"
                | :? TimeoutException | :? OperationCanceledException ->
                    status <- "服务未响应。请确认服务已启动，再重新读取。"
                | _ -> status <- "操作未完成。请检查文件、权限和服务版本。"
                busy <- false
                this.Notify()
        }

    member internal this.AcceptRead(result: Ipc.SourceDocument) =
        loaded <- Some result
        source <- result.Source
        discard <- false
        status <- if result.Recovered then "文件损坏，已回退。请核对后重新保存。" else "仅保存在本机，不上传。"
        this.Notify()

    member private this.Reload() =
        if this.Dirty && not discard then
            discard <- true
            status <- "再次点击「重新读取」将放弃草稿。可先导出备份。"
            this.Notify()
            Task.CompletedTask
        else
            this.Run(fun () -> task {
                let! result = client.ReadPhrases()
                this.AcceptRead(result)
                return status
            })

    member private this.Save() =
        match loaded with
        | None -> Task.CompletedTask
        | Some previous ->
            this.Run(fun () -> task {
                let! result = client.SavePhrases(previous.Revision, source)
                loaded <- Some result
                source <- result.Source
                discard <- false
                return "短语已保存并去重，下次组字生效。"
            })

    member this.Import(storage: IStorageProvider) =
        this.Run(fun () -> task {
            let! files = storage.OpenFilePickerAsync(FilePickerOpenOptions(Title = "合并 UTF-8 短语文件"))
            if files.Count = 0 then return status
            else
                use file = files[0]
                use! stream = file.OpenReadAsync()
                if not stream.CanSeek || stream.Length > 131072L then
                    raise (DraftException "请选择不超过 128 KiB 的本地文件。")
                let bytes = Array.zeroCreate<byte> (int stream.Length)
                do! stream.ReadExactlyAsync(Memory bytes)
                let text = (utf8.GetString bytes).TrimStart('\uFEFF').ReplaceLineEndings("\n")
                let merged = if source = "" then text else source + "\n" + text
                if utf8.GetByteCount(merged) > 131072 then
                    raise (DraftException "合并后超过 128 KiB，未更改草稿。")
                this.Source <- merged
                return "已追加到草稿。核对后点击「保存短语」校验并应用。"
        })

    member this.Export(storage: IStorageProvider) =
        this.Run(fun () -> task {
            let options = FilePickerSaveOptions(Title = "导出当前草稿", SuggestedFileName = "Graver-phrases.txt",
                                                DefaultExtension = "txt")
            let! result = storage.SaveFilePickerAsync(options)
            if isNull result then return status
            else
                use file = result
                let path = file.TryGetLocalPath()
                if String.IsNullOrEmpty(path) || File.Exists(path) then
                    raise (DraftException "请选择一个新的本地文件名，不覆盖已有文件。")
                use output = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None, 4096, true)
                do! output.WriteAsync(ReadOnlyMemory(utf8.GetBytes source))
                return "已导出当前草稿（UTF-8），未更改已保存的短语。"
        })
