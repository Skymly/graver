namespace Graver.UI.ViewModels

open System
open System.Threading.Tasks
open System.Windows.Input
open CommunityToolkit.Mvvm.Input
open Graver.UI

type ShuangpinViewModel(client: Ipc.Client) as this =
    inherit ViewModelBase()

    let templates = Array.map snd Ipc.shuangpinPresets
    let mutable templateIndex = 0
    let mutable loaded: Ipc.SourceDocument option = None
    let mutable source = ""
    let mutable busy = false
    let mutable discardFor = None
    let mutable status = "正在读取双拼方案…"
    let reload = AsyncRelayCommand(Func<Task>(fun () -> this.Replace("custom")))
    let copy = AsyncRelayCommand(Func<Task>(fun () -> this.Replace(fst Ipc.shuangpinPresets[templateIndex])))
    let validate = AsyncRelayCommand(Func<Task>(fun () -> this.Submit(true)))
    let save = AsyncRelayCommand(Func<Task>(fun () -> this.Submit(false)))

    member _.Status = status
    member _.Idle = not busy
    member _.Ready = not busy && loaded.IsSome
    member _.Dirty = loaded |> Option.exists (fun previous -> previous.Source <> source)
    member this.CanSave = this.Ready && (this.Dirty || loaded.Value.Recovered || loaded.Value.Revision = 0UL)
    member _.LoadCommand = reload :> ICommand
    member _.CopyCommand = copy :> ICommand
    member _.ValidateCommand = validate :> ICommand
    member _.SaveCommand = save :> ICommand
    member _.Templates = templates
    member this.TemplateIndex
        with get() = templateIndex
        and set index =
            if index >= 0 && index < templates.Length && index <> templateIndex then
                templateIndex <- index
                if discardFor.IsSome then
                    discardFor <- None
                    status <- "草稿尚未保存。"
                    this.OnPropertyChanged("Status")
                this.OnPropertyChanged("TemplateIndex")
    member this.Source
        with get() = source
        and set (text: string) =
            let value = if isNull text then "" else text.ReplaceLineEndings("\n")
            if not busy && value <> source then
                source <- value
                discardFor <- None
                status <- if this.Dirty then "草稿尚未保存。" else "与读取的方案一致。"
                this.Notify()

    member private this.Notify() =
        for name in ["Source"; "Ready"; "Idle"; "CanSave"; "Dirty"; "Status"] do
            this.OnPropertyChanged(name)

    member private this.Run(action: unit -> Task<string>) : Task =
        task {
            if not busy then
                busy <- true
                discardFor <- None
                this.Notify()
                try
                    let! message = action()
                    status <- message
                with
                | Ipc.ServiceRejectedException message -> status <- message
                | :? TimeoutException | :? OperationCanceledException | :? IO.IOException ->
                    status <- "本地服务未响应。请检查连接后重试。"
                | _ -> status <- "操作未完成，请检查本地服务版本和配置权限。"
                busy <- false
                this.Notify()
        }

    member internal this.AcceptRead(result: Ipc.SourceDocument) =
        loaded <- Some result
        source <- result.Source
        discardFor <- None
        status <-
            if result.Recovered then "方案损坏，已回退。请核对后重新保存。"
            elif result.Revision = 0UL then "尚无自定义方案，已载入小鹤双拼作为起点。"
            else "已读取本机的自定义方案。"
        this.Notify()

    member private this.Replace(scheme) =
        let reloadCustom = scheme = "custom"
        if busy || (not reloadCustom && loaded.IsNone) then Task.CompletedTask
        elif this.Dirty && discardFor <> Some scheme then
            discardFor <- Some scheme
            let label = if reloadCustom then "重新读取" else "复制到草稿"
            status <- $"再次点击「{label}」将放弃当前草稿。"
            this.Notify()
            Task.CompletedTask
        else
            this.Run(fun () -> task {
                if reloadCustom then
                    let! result = client.ReadShuangpin()
                    this.AcceptRead(result)
                    return status
                else
                    let! template = client.ReadShuangpin(scheme)
                    // Copying a preset must not silently rebase an older draft.
                    if template.Revision <> loaded.Value.Revision then return Ipc.schemeConflict
                    else
                        source <- template.Source
                        return "预设已复制到草稿，未更改本机方案。"
            })

    member private this.Submit(validateOnly) =
        match loaded with
        | Some previous when validateOnly || this.CanSave ->
            this.Run(fun () -> task {
                let! result = client.SaveShuangpin(previous.Revision, source, validateOnly)
                if validateOnly && result.Revision <> previous.Revision then return "校验通过。" + Ipc.schemeConflict
                elif validateOnly then return "校验通过，未保存方案。"
                else
                    loaded <- Some result
                    source <- result.Source
                    return "方案已保存。选用自定义双拼后，下次组字生效。"
            })
        | _ -> Task.CompletedTask
