namespace Graver.UI.ViewModels

open System
open System.Threading.Tasks
open System.Windows.Input
open CommunityToolkit.Mvvm.Input
open Graver.UI

type PinnedViewModel(client: Ipc.Client) as this =
    inherit ViewModelBase()

    let mutable loaded: Ipc.Pinned option = None
    let mutable entries: PinnedEntry array = [||]
    let mutable selected = -1
    let mutable code = ""
    let mutable word = ""
    let mutable busy = false
    let mutable discard = false
    let mutable status = "正在读取固顶候选…"
    let load = AsyncRelayCommand(Func<Task>(fun () -> this.Sync(false)))
    let save = AsyncRelayCommand(Func<Task>(fun () -> this.Sync(true)))
    let add = RelayCommand(Action(fun () -> this.Add()))
    let remove = RelayCommand(Action(fun () -> this.Remove()))
    let up = RelayCommand(Action(fun () -> this.Move(-1)))
    let down = RelayCommand(Action(fun () -> this.Move(1)))

    // Other clients may interleave entries for different codes.
    let adjacent step =
        let mutable index = selected + step
        while index >= 0 && index < entries.Length && entries[index].Code <> entries[selected].Code do
            index <- index + step
        index

    member _.Entries = entries
    member _.Status = status
    member _.Idle = not busy
    member _.Ready = not busy && loaded.IsSome
    member _.Dirty = loaded |> Option.exists (fun value -> value.Entries <> entries)
    member this.CanSave = this.Ready && (this.Dirty || loaded.Value.Recovered)
    member this.CanRemove = this.Ready && selected >= 0 && selected < entries.Length
    member this.CanMoveUp = this.CanRemove && adjacent -1 >= 0
    member this.CanMoveDown = this.CanRemove && adjacent 1 < entries.Length
    member _.LoadCommand = load :> ICommand
    member _.SaveCommand = save :> ICommand
    member _.AddCommand = add :> ICommand
    member _.RemoveCommand = remove :> ICommand
    member _.MoveUpCommand = up :> ICommand
    member _.MoveDownCommand = down :> ICommand

    member this.SelectedIndex
        with get() = selected
        and set index =
            selected <- if index >= 0 && index < entries.Length then index else -1
            for name in ["SelectedIndex"; "CanRemove"; "CanMoveUp"; "CanMoveDown"] do
                this.OnPropertyChanged(name)

    member this.Code
        with get() = code
        and set value =
            code <- value
            this.OnPropertyChanged("Code")
            this.NotifyInput()
    member this.Word
        with get() = word
        and set value =
            word <- value
            this.OnPropertyChanged("Word")
            this.NotifyInput()

    member _.InputHint =
        if entries.Length >= Ipc.pinLimit then $"最多固顶 {Ipc.pinLimit} 项，请先取消部分固顶。"
        elif not (Ipc.validPinCode code) then "编码为 1 至 64 位，以小写字母开头，可含半角分号和单引号。"
        elif not (Ipc.validPinWord word) then "请输入简体候选词，最多 32 个 UTF-16 单元，不能含控制字符。"
        elif entries |> Array.contains { Code = code; Word = word } then "此编码下已固顶该词。"
        else ""
    member this.CanAdd = this.Ready && this.InputHint = ""

    member private this.NotifyInput() =
        this.OnPropertyChanged("InputHint")
        this.OnPropertyChanged("CanAdd")

    member private this.Notify() =
        for name in ["Ready"; "Idle"; "CanSave"; "Dirty"; "Status"; "CanRemove"; "CanMoveUp"; "CanMoveDown"] do
            this.OnPropertyChanged(name)
        this.NotifyInput()

    member private this.SetEntries(next, index) =
        entries <- next
        this.OnPropertyChanged("Entries")
        this.SelectedIndex <- index

    member private this.Edit(next, index) =
        this.SetEntries(next, index)
        discard <- false
        status <- if this.CanSave then "有未保存的固顶更改。" else "与已保存的固顶一致。"
        this.Notify()

    member private this.Add() =
        if this.CanAdd then
            let index =
                match Array.tryFindIndexBack (fun item -> item.Code = code) entries with
                | Some last -> last + 1
                | None -> entries.Length
            let entry = { Code = code; Word = word }
            this.Word <- ""
            this.Edit(Array.insertAt index entry entries, index)

    member private this.Remove() =
        if this.CanRemove then
            this.Edit(Array.removeAt selected entries, min selected (entries.Length - 2))

    member private this.Move(step) =
        if this.CanRemove then
            let target = adjacent step
            if target >= 0 && target < entries.Length then
                let next = Array.copy entries
                next[selected] <- entries[target]
                next[target] <- entries[selected]
                this.Edit(next, target)

    member internal this.AcceptRead(result: Ipc.Pinned, saving) =
        loaded <- Some result
        discard <- false
        this.SetEntries(result.Entries, -1)
        status <-
            if result.Recovered then "固顶文件损坏，已回退。请核对后重新保存。"
            elif saving then "已保存固顶，下次组字生效。"
            else $"已读取 {entries.Length} 项固顶候选。"
        this.Notify()

    member private this.Sync(saving) : Task =
        task {
            if not busy && (not saving || this.CanSave) then
                if not saving && this.Dirty && not discard then
                    discard <- true
                    status <- "再次点击「重新读取」将放弃未保存的固顶更改。"
                else
                    busy <- true
                    discard <- false
                    this.Notify()
                    try
                        let! result =
                            if saving then client.SavePinned(loaded.Value.Revision, entries)
                            else client.ReadPinned()
                        this.AcceptRead(result, saving)
                    with
                    | Ipc.ServiceRejectedException message -> status <- message
                    | :? TimeoutException | :? OperationCanceledException | :? IO.IOException ->
                        status <- "本地服务未响应，请检查连接后重试。"
                    | _ -> status <- "固顶候选未更新，请检查服务版本和配置权限。"
                    busy <- false
                this.Notify()
        }
