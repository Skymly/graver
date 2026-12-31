namespace Graver.UI.ViewModels

open System
open System.IO
open System.Threading.Tasks
open System.Windows.Input
open Avalonia.Platform.Storage
open CommunityToolkit.Mvvm.Input
open Graver.UI

type DictionariesViewModel(client: Ipc.Client) as this =
    inherit ViewModelBase()

    let mutable entries: DictionaryPack array = [||]
    let mutable selected = -1
    let mutable name = ""
    let mutable busy = false
    let mutable loaded = false
    let mutable confirming = false
    let mutable status = "正在读取分类词库…"
    let load = AsyncRelayCommand(Func<Task>(fun () -> this.Reload()))
    let toggle = AsyncRelayCommand(Func<Task>(fun () -> this.Toggle()))
    let delete = AsyncRelayCommand(Func<Task>(fun () -> this.Delete()))
    let cancel = RelayCommand(Action(fun () -> this.SetConfirmation(false)))

    member _.Entries = entries
    member _.Loaded = loaded
    member _.Idle = not busy
    member _.Status = status
    member _.ConfirmingDelete = confirming
    member _.LoadCommand = load :> ICommand
    member _.ToggleCommand = toggle :> ICommand
    member _.DeleteCommand = delete :> ICommand
    member _.CancelCommand = cancel :> ICommand
    member _.CanManage = not busy && selected >= 0 && selected < entries.Length
    member _.ToggleLabel = if selected >= 0 && selected < entries.Length && entries[selected].Enabled then "停用" else "启用"
    member _.CanInstall = entries.Length < Ipc.packLimit && (String.IsNullOrEmpty(name) || Ipc.validPackName name)
    member this.Name
        with get() = name
        and set value =
            name <- value
            this.OnPropertyChanged("Name")
            this.OnPropertyChanged("CanInstall")

    member private this.SetConfirmation(value) =
        confirming <- value
        this.OnPropertyChanged("ConfirmingDelete")

    member this.SelectedIndex
        with get() = selected
        and set value =
            selected <- if value >= 0 && value < entries.Length then value else -1
            this.SetConfirmation(false)
            for field in ["SelectedIndex"; "CanManage"; "ToggleLabel"] do this.OnPropertyChanged(field)

    member private this.Accept(result, keep) =
        entries <- result
        loaded <- true
        this.OnPropertyChanged("Entries")
        this.SelectedIndex <- Array.tryFindIndex (fun item -> item.Name = keep) entries |> Option.defaultValue -1
        this.OnPropertyChanged("CanInstall")

    member private this.Notify() =
        for field in ["Status"; "Idle"; "CanManage"] do this.OnPropertyChanged(field)

    member private this.Run(action: unit -> Task<string>) = task {
        if not busy then
            busy <- true
            this.SetConfirmation(false)
            this.Notify()
            try
                let! message = action()
                status <- message
            with e -> status <- PackageFile.error e
            busy <- false
            this.Notify()
    }

    member private this.Reload() =
        this.Run(fun () -> task {
            let! result = client.ListDictionaries()
            this.Accept(result, "")
            return $"已安装 {entries.Length} / {Ipc.packLimit} 个分类词库。"
        })

    member private this.Install(pack, source) = task {
        if not (Ipc.validPackName pack) then return "词库名无效，请填写名称后重新导入。"
        else
            let! result = client.InstallDictionary(pack, source)
            this.Accept(result, pack)
            this.Name <- ""
            return "词库已安装并启用，下次组字生效。"
    }

    member this.InstallFrom(pack, input: Stream) =
        this.Run(fun () -> task {
            let! source = PackageFile.read Ipc.dictionaryLimit input
            return! this.Install(pack, source)
        })

    member this.Import(storage: IStorageProvider) =
        this.Run(fun () -> task {
            let! file = PackageFile.choose storage "导入 UTF-8 分类词库" Ipc.dictionaryLimit
            match file with
            | None -> return status
            | Some(filename, source) ->
                let pack = if String.IsNullOrEmpty(name) then Path.GetFileNameWithoutExtension(filename) else name
                return! this.Install(pack, source)
        })

    member private this.Toggle() =
        if not this.CanManage then Task.CompletedTask
        else
            let pack = entries[selected]
            this.Run(fun () -> task {
                let! result = client.EnableDictionary(pack.Name, not pack.Enabled)
                this.Accept(result, pack.Name)
                return if pack.Enabled then "已停用，下次组字生效。" else "已启用，下次组字生效。"
            }) :> Task

    member private this.Delete() =
        if not this.CanManage then Task.CompletedTask
        elif not confirming then
            this.SetConfirmation(true)
            Task.CompletedTask
        else
            let pack = entries[selected].Name
            this.Run(fun () -> task {
                let! result = client.DeleteDictionary(pack)
                this.Accept(result, "")
                return "已删除分类词库，基础词库不受影响。"
            }) :> Task
