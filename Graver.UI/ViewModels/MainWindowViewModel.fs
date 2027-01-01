namespace Graver.UI.ViewModels

open System
open System.Threading.Tasks
open System.Windows.Input
open CommunityToolkit.Mvvm.Input
open Graver.UI

type MainWindowViewModel(client: Ipc.Client, startService: unit -> Task<unit>) as this =
    inherit ViewModelBase()

    let phrases = PhrasesViewModel(client)
    let pinned = PinnedViewModel(client)
    let shuangpin = ShuangpinViewModel(client)
    let dictionaries = DictionariesViewModel(client)
    let migration = MigrationViewModel(client, (fun () -> this.ImportBlock()), (fun () -> this.RefreshImported()))
    let modes = Array.map snd Ipc.inputModes
    let schemes = Array.map snd Ipc.shuangpinSchemes
    let mutable settings = Ipc.defaults
    let mutable saved = None
    let mutable connected = false
    let mutable needsRepair = false
    let mutable status = "正在连接本地服务…"
    let mutable busy = false
    let mutable confirmingClear = false
    let mutable frequency = "尚未读取词频"
    let mutable learned: LearnedEntry array = [||]
    let mutable learnedIndex = -1
    let mutable startup = false
    let mutable startupStatus = ""
    let load = AsyncRelayCommand(Func<Task>(fun () -> this.Run(client.Read, "已连接本地服务")))
    let save =
        AsyncRelayCommand(
            Func<Task>(fun () ->
                if this.CanSave then this.Run((fun () -> client.Save settings), "已保存，下次组字生效")
                else Task.CompletedTask),
            Func<bool>(fun () -> this.CanSave))
    let reset = AsyncRelayCommand(Func<Task>(fun () -> this.Run(client.Reset, "已恢复默认设置")))
    let clear = AsyncRelayCommand(Func<Task>(fun () -> this.ClearFrequency()))
    let cancel = RelayCommand(Action(fun () -> this.ConfirmClear(false)))
    let listLearning = AsyncRelayCommand(Func<Task>(fun () -> this.ReadLearning(client.ListLearning)))
    let hideLearning = RelayCommand(Action(fun () -> this.SetLearned([||])))
    let deleteLearning = AsyncRelayCommand(Func<Task>(fun () ->
        if this.CanDeleteLearning then
            let word = learned[learnedIndex].Word
            this.ReadLearning(fun () -> client.DeleteLearning(word))
        else Task.CompletedTask))
    let start = AsyncRelayCommand(Func<Task>(fun () ->
        this.Run((fun () -> task {
            do! startService()
            return! client.Read()
        }), "组字服务已就绪", preserveDraft = true)))
    let toggleLogin = RelayCommand(Action(fun () -> this.UpdateLogin(true)))

    do if LocalService.packaged then this.UpdateLogin(false)

    new() = MainWindowViewModel(Ipc.Client(Ipc.pipeName()), LocalService.start)

    member private _.HasBracketConflict = settings.page_brackets && settings.bracket_select
    member this.Status = if this.Ready && this.HasBracketConflict then Ipc.BracketConflict else status
    member _.Packaged = LocalService.packaged
    member _.StartCommand = start :> ICommand
    member _.StartupStatus = startupStatus
    member _.ToggleLoginCommand = toggleLogin :> ICommand
    member _.LoginLabel = if startup then "关闭登录启动" else "启用登录启动"
    member this.CanStart = this.Idle && not connected
    member _.Phrases = phrases
    member _.Pinned = pinned
    member _.Shuangpin = shuangpin
    member _.Dictionaries = dictionaries
    member _.Migration = migration
    member _.Ready = not busy && connected && Option.isSome saved
    member _.Idle = not busy
    member this.CanSave = this.Ready && not this.HasBracketConflict && (needsRepair || saved <> Some settings)
    member _.Sizes = [| 3 .. 9 |]
    member _.LoadCommand = load :> ICommand
    member _.SaveCommand = save :> ICommand
    member _.ResetCommand = reset :> ICommand
    member _.ClearCommand = clear :> ICommand
    member _.CancelClearCommand = cancel :> ICommand
    member _.ConfirmingClear = confirmingClear
    member _.Frequency = frequency
    member _.ListLearningCommand = listLearning :> ICommand
    member _.HideLearningCommand = hideLearning :> ICommand
    member _.DeleteLearningCommand = deleteLearning :> ICommand
    member _.Learned = learned
    member _.HasLearned = learned.Length > 0
    member this.LearnedIndex
        with get() = learnedIndex
        and set index =
            learnedIndex <- index
            this.OnPropertyChanged("LearnedIndex")
            this.OnPropertyChanged("CanDeleteLearning")
    member this.CanDeleteLearning = this.Ready && learnedIndex >= 0 && learnedIndex < learned.Length
    member _.InputModes = modes
    member _.Schemes = schemes
    member _.IsShuangpin = settings.input_mode = "shuangpin"
    member this.InputModeIndex
        with get() = Ipc.inputModes |> Array.findIndex (fun (id, _) -> id = settings.input_mode)
        and set index =
            if index >= 0 && index < modes.Length then
                this.Change({settings with input_mode = fst Ipc.inputModes[index]}, "InputModeIndex")
    member this.SchemeIndex
        with get() = Ipc.shuangpinSchemes |> Array.findIndex (fun (id, _) -> id = settings.shuangpin_scheme)
        and set index =
            if index >= 0 && index < schemes.Length then
                this.Change({settings with shuangpin_scheme = fst Ipc.shuangpinSchemes[index]}, "SchemeIndex")
    member _.SchemeHint =
        match settings.shuangpin_scheme with
        | "xiaohe" -> "小鹤双拼：nihc 输入“你好”，vsgo 输入“中国”。这两个词也可用 nihk、vsgb。"
        | "custom" -> "在「双拼方案」中编辑并保存自定义方案。首次使用时采用小鹤键位。"
        | "ms2003" | "sougou" -> "分号可以用作韵母键。能拼成音节时，优先组字，不触发二三选。"
        | _ -> "双拼用两个按键输入一个音节，零声母按所选方案输入。"
    member this.SizeIndex
        with get() = settings.page_size - 3
        and set index =
            if index >= 0 && index <= 6 then
                this.Change({settings with page_size = index + 3}, "SizeIndex")
    member this.Vertical
        with get() = settings.vertical
        and set value = this.Change({settings with vertical = value}, "Vertical")
    member this.Traditional
        with get() = settings.traditional
        and set value = this.Change({settings with traditional = value}, "Traditional")
    member this.CorrectGn
        with get() = settings.correct_gn
        and set value = this.Change({settings with correct_gn = value}, "CorrectGn")
    member this.PagePgUpPgDn
        with get() = settings.page_pgup_pgdn
        and set value = this.Change({settings with page_pgup_pgdn = value}, "PagePgUpPgDn")
    member this.PageMinusEqual
        with get() = settings.page_minus_equal
        and set value = this.Change({settings with page_minus_equal = value}, "PageMinusEqual")
    member this.PageCommaPeriod
        with get() = settings.page_comma_period
        and set value = this.Change({settings with page_comma_period = value}, "PageCommaPeriod")
    member this.PageBrackets
        with get() = settings.page_brackets
        and set value = this.Change({settings with page_brackets = value}, "PageBrackets")
    member this.PageTab
        with get() = settings.page_tab
        and set value = this.Change({settings with page_tab = value}, "PageTab")
    member this.BracketSelect
        with get() = settings.bracket_select
        and set value = this.Change({settings with bracket_select = value}, "BracketSelect")
    member this.SecondThirdSemicolonQuote
        with get() = settings.second_third_semicolon_quote
        and set value = this.Change({settings with second_third_semicolon_quote = value}, "SecondThirdSemicolonQuote")

    // Keep the legacy switch intact until one of its three pairs is edited.
    member private _.EffectiveFuzzy =
        if settings.fuzzy_retroflex then {settings.fuzzy with z_zh = true; c_ch = true; s_sh = true}
        else settings.fuzzy
    member private this.ChangeRetroflex(fuzzy, name) =
        if fuzzy <> this.EffectiveFuzzy then
            this.Change({settings with fuzzy_retroflex = false; fuzzy = fuzzy}, name)
    member this.FuzzyZZh
        with get() = this.EffectiveFuzzy.z_zh
        and set value = this.ChangeRetroflex({this.EffectiveFuzzy with z_zh = value}, "FuzzyZZh")
    member this.FuzzyCCh
        with get() = this.EffectiveFuzzy.c_ch
        and set value = this.ChangeRetroflex({this.EffectiveFuzzy with c_ch = value}, "FuzzyCCh")
    member this.FuzzySSh
        with get() = this.EffectiveFuzzy.s_sh
        and set value = this.ChangeRetroflex({this.EffectiveFuzzy with s_sh = value}, "FuzzySSh")
    member this.FuzzyLN
        with get() = settings.fuzzy.l_n
        and set value = this.Change({settings with fuzzy = {settings.fuzzy with l_n = value}}, "FuzzyLN")
    member this.FuzzyFH
        with get() = settings.fuzzy.f_h
        and set value = this.Change({settings with fuzzy = {settings.fuzzy with f_h = value}}, "FuzzyFH")
    member this.FuzzyRL
        with get() = settings.fuzzy.r_l
        and set value = this.Change({settings with fuzzy = {settings.fuzzy with r_l = value}}, "FuzzyRL")
    member this.FuzzyAnAng
        with get() = settings.fuzzy.an_ang
        and set value = this.Change({settings with fuzzy = {settings.fuzzy with an_ang = value}}, "FuzzyAnAng")
    member this.FuzzyEnEng
        with get() = settings.fuzzy.en_eng
        and set value = this.Change({settings with fuzzy = {settings.fuzzy with en_eng = value}}, "FuzzyEnEng")
    member this.FuzzyInIng
        with get() = settings.fuzzy.in_ing
        and set value = this.Change({settings with fuzzy = {settings.fuzzy with in_ing = value}}, "FuzzyInIng")
    member this.FuzzyIanIang
        with get() = settings.fuzzy.ian_iang
        and set value = this.Change({settings with fuzzy = {settings.fuzzy with ian_iang = value}}, "FuzzyIanIang")
    member this.FuzzyUanUang
        with get() = settings.fuzzy.uan_uang
        and set value = this.Change({settings with fuzzy = {settings.fuzzy with uan_uang = value}}, "FuzzyUanUang")

    member this.ChinesePunctuation
        with get() = settings.chinese_punctuation
        and set value = this.Change({settings with chinese_punctuation = value}, "ChinesePunctuation")
    member this.FullWidth
        with get() = settings.full_width
        and set value = this.Change({settings with full_width = value}, "FullWidth")
    member _.CanPair = settings.chinese_punctuation || settings.full_width
    member this.AutoPairPunctuation
        with get() = settings.auto_pair_punctuation
        and set value = this.Change({settings with auto_pair_punctuation = value}, "AutoPairPunctuation")
    member this.Learn
        with get() = settings.learn
        and set value = this.Change({settings with learn = value}, "Learn")
    member this.FixedFirst
        with get() = settings.fixed_first
        and set value = this.Change({settings with fixed_first = value}, "FixedFirst")

    member private this.Change(value, name: string) =
        if value <> settings then
            this.ConfirmClear(false)
            settings <- value
            status <- if this.CanSave then "有未保存的更改" else "与已保存设置一致"
            this.OnPropertyChanged(name)
            if name = "FullWidth" || name = "ChinesePunctuation" then this.OnPropertyChanged("CanPair")
            if name = "InputModeIndex" then this.OnPropertyChanged("IsShuangpin")
            if name = "SchemeIndex" then this.OnPropertyChanged("SchemeHint")
            this.OnPropertyChanged("Status")
            this.OnPropertyChanged("CanSave")
            this.OnPropertyChanged("CanStart")
            save.NotifyCanExecuteChanged()

    member private this.UpdateLogin(toggle) =
        try
            startup <- if toggle then LocalService.setLogin(not startup) else LocalService.loginEnabled()
            startupStatus <- if startup then "已设置当前用户登录启动" else "未设置登录启动"
        with
        | LocalService.StartupException message -> startupStatus <- message
        | _ -> startupStatus <- "无法访问当前用户的启动项。"
        this.OnPropertyChanged("StartupStatus")
        this.OnPropertyChanged("LoginLabel")

    member private this.UpdateState() =
        for name in ["Ready"; "Idle"; "CanSave"; "CanStart"; "Status"; "Frequency"; "CanDeleteLearning"] do
            this.OnPropertyChanged(name)
        save.NotifyCanExecuteChanged()

    member private this.ConfirmClear(value) =
        confirmingClear <- value
        this.OnPropertyChanged("ConfirmingClear")

    member private this.SetLearned(value) =
        learned <- value
        this.OnPropertyChanged("Learned")
        this.OnPropertyChanged("HasLearned")
        this.LearnedIndex <- -1

    member private this.ReadLearning(operation: unit -> Task<LearnedEntry array>) : Task =
        task {
            if this.Ready then
                this.ConfirmClear(false)
                busy <- true
                this.UpdateState()
                try
                    let! entries = operation()
                    this.SetLearned(entries)
                    frequency <- $"本地词频：{entries.Length} 个词"
                with
                | Ipc.ServiceRejectedException message -> frequency <- message
                | _ ->
                    this.SetLearned([||])
                    connected <- false
                    status <- "未连接，请重新连接本地服务。"
                    frequency <- "词条未更新，请重新读取。"
                busy <- false
                this.UpdateState()
        }

    member private this.ClearFrequency() : Task =
        task {
            if this.Ready && not confirmingClear then
                this.ConfirmClear(true)
            elif this.Ready then
                this.ConfirmClear(false)
                busy <- true
                this.UpdateState()
                try
                    let! count = client.ClearLearning()
                    this.SetLearned([||])
                    frequency <- $"已清除，剩余 {count} 个词"
                with
                | Ipc.ServiceRejectedException message -> frequency <- message
                | _ ->
                    connected <- false
                    status <- "未连接，请重新连接本地服务。"
                    frequency <- "未能确认清除，请重新读取"
                busy <- false
                this.UpdateState()
        }

    member private this.Loaded(value, recovered, message, preserveDraft) =
        let keep = preserveDraft && saved.IsSome && saved <> Some settings
        connected <- true
        if not keep then settings <- value
        elif recovered then settings <- { settings with learn = false }
        saved <- Some value
        needsRepair <- recovered
        status <-
            if recovered then "配置损坏，已回退并关闭词频学习。请检查并重新保存。"
            elif keep && settings <> value then "已重新连接，保留了未保存的更改。请核对后保存。"
            else message
        for name in ["SizeIndex"; "Vertical"; "CorrectGn"; "Learn"; "FixedFirst"
                     "Traditional"; "InputModeIndex"; "IsShuangpin"; "SchemeIndex"; "SchemeHint"
                     "PagePgUpPgDn"; "PageMinusEqual"; "PageCommaPeriod"; "PageBrackets"; "PageTab"
                     "BracketSelect"; "SecondThirdSemicolonQuote"
                     "FuzzyZZh"; "FuzzyCCh"; "FuzzySSh"; "FuzzyLN"; "FuzzyFH"; "FuzzyRL"
                     "FuzzyAnAng"; "FuzzyEnEng"; "FuzzyInIng"; "FuzzyIanIang"; "FuzzyUanUang"
                     "ChinesePunctuation"; "FullWidth"; "CanPair"; "AutoPairPunctuation"] do
            this.OnPropertyChanged(name)

    member private this.ImportBlock() =
        if not (this.Ready && phrases.Idle && pinned.Idle && shuangpin.Idle) then
            Some "请先连接服务并等待各页面操作完成。"
        elif saved <> Some settings then Some "「输入与候选」有未保存的设置，请先处理。"
        elif phrases.Dirty then Some "「自定义短语」有未保存的草稿，请先处理。"
        elif shuangpin.Dirty then Some "「双拼方案」有未保存的草稿，请先处理。"
        elif pinned.Dirty || not (String.IsNullOrEmpty(pinned.Word)) then Some "「候选固顶」有未保存的更改，请先处理。"
        else None

    member private this.RefreshImported() = task {
        // The package has no local revisions. Fetch every editor's new baseline before publishing any of them.
        let! value, recovered = client.Read()
        let! phraseData = client.ReadPhrases()
        let! schemeData = client.ReadShuangpin()
        let! pinData = client.ReadPinned()
        if value.learn || this.ImportBlock().IsSome then raise (InvalidOperationException())
        this.ConfirmClear(false)
        this.SetLearned([||])
        this.Loaded(value, recovered, "已导入配置，词频学习已关闭。", false)
        phrases.AcceptRead(phraseData)
        shuangpin.AcceptRead(schemeData)
        pinned.AcceptRead(pinData, false)
        this.UpdateState()
    }

    member private this.Run(operation: unit -> Task<Ipc.Settings * bool>, message: string, ?preserveDraft: bool) : Task =
        task {
            if not busy then
                this.ConfirmClear(false)
                this.SetLearned([||])
                busy <- true
                status <- "正在连接本地服务…"
                this.UpdateState()
                try
                    let! value, recovered = operation()
                    this.Loaded(value, recovered, message, defaultArg preserveDraft false)
                    try
                        let! count = client.LearningCount()
                        frequency <- $"本地词频：{count} 个词"
                    with Ipc.ServiceRejectedException message -> frequency <- message
                with
                | Ipc.ServiceRejectedException message -> status <- message
                | LocalService.StartupException message ->
                    connected <- false
                    status <- message
                | :? TimeoutException | :? OperationCanceledException | :? IO.IOException ->
                    connected <- false
                    status <- if LocalService.packaged then "未连接，请在「本机服务」中启动。" else "未连接，请启动 graver-service 后重新读取。"
                | _ ->
                    connected <- false
                    status <- "设置未更新，请检查服务版本或配置权限。"
                busy <- false
                this.UpdateState()
        }
