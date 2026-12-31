// After dotnet build Graver.slnx and cargo build --release -p graver-service:
// dotnet fsi tools/settings-test.fsx [-- path/to/graver-service.exe]
#r "../Graver.UI/bin/Debug/net10.0/Avalonia.Base.dll"
#r "../Graver.UI/bin/Debug/net10.0/CommunityToolkit.Mvvm.dll"
#r "../Graver.UI/bin/Debug/net10.0/Graver.UI.dll"

open System
open System.Buffers.Binary
open System.Diagnostics
open System.IO
open System.Security.Principal
open System.Text
open System.Text.Json
open System.Text.Json.Nodes
open System.Threading
open System.Threading.Tasks
open CommunityToolkit.Mvvm.Input
open Graver.UI
open Graver.UI.ViewModels

let check condition message = if not condition then failwith message
let run (work: Threading.Tasks.Task<'T>) = work.GetAwaiter().GetResult()
let wait (work: Threading.Tasks.ValueTask) = work.AsTask().GetAwaiter().GetResult()
let expected = { Ipc.defaults with page_size = 3; vertical = true; correct_gn = true; fuzzy_retroflex = true }
let wide = { expected with chinese_punctuation = false; full_width = true; auto_pair_punctuation = true }
let phrase = "grv=1,刻字，Graver"
let id = Environment.ProcessId
let pipeName = $"{Ipc.pipeName()}.Test.{id}"
let client = Ipc.Client(pipeName)
let execute (command: System.Windows.Input.ICommand) =
    (command :?> IAsyncRelayCommand).ExecuteAsync(null).GetAwaiter().GetResult()
let vm = MainWindowViewModel(client, fun () -> client.Ping())
let exe =
    match fsi.CommandLineArgs with
    | [| _ |] -> Path.GetFullPath(Path.Combine(__SOURCE_DIRECTORY__, "../target/release/graver-service.exe"))
    | [| _; path |] -> Path.GetFullPath(path)
    | _ -> invalidArg "path" "Expected a single path to graver-service.exe"
let folder = Directory.CreateTempSubdirectory("Graver.Tests.")

let checkPipeOwner () =
    use identity = WindowsIdentity.GetCurrent()
    Ipc.requireUserOwner identity.User
    let group = SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null)
    for owner in [group; null] do
        try
            Ipc.requireUserOwner owner
            failwith "accepted a group or missing pipe owner"
        with :? UnauthorizedAccessException -> ()
    printfn "Pipe ownership requires the current user SID"

let replyOnce (name: string) (delay: int) (payload: string) = task {
    use timeout = new CancellationTokenSource(7000)
    do! Task.Delay(delay, timeout.Token)
    use server = Ipc.createTestServer name
    do! server.WaitForConnectionAsync(timeout.Token)
    let header = Array.zeroCreate<byte> 4
    do! server.ReadExactlyAsync(Memory header, timeout.Token)
    let size = BinaryPrimitives.ReadInt32LittleEndian(ReadOnlySpan header)
    check (size > 0 && size <= 1048576) "invalid test request"
    do! server.ReadExactlyAsync(Memory(Array.zeroCreate<byte> size), timeout.Token)
    let body = Encoding.UTF8.GetBytes(payload)
    BinaryPrimitives.WriteInt32LittleEndian(Span header, body.Length)
    do! server.WriteAsync(ReadOnlyMemory(Array.append header body), timeout.Token)
}

let checkStartup () =
    let name = pipeName + ".Cold"
    let probe = Ipc.Client(name)
    let delayed = replyOnce name 1250 """{"v":1,"id":1,"op":"pong"}"""
    run (LocalService.waitForReady probe (fun () -> false) 5000)
    run delayed
    printfn "Regression GRV-011: late startup passed"
    let timer = Stopwatch.StartNew()
    try
        run (LocalService.waitForReady probe (fun () -> false) 350)
        failwith "missing service reported ready"
    with LocalService.StartupException text ->
        check (text.Contains("超时") && timer.ElapsedMilliseconds < 1500L) "startup budget not enforced"
    printfn "Regression GRV-011: startup deadline passed"

let checkExited (child: Process) =
    try
        run (LocalService.waitForReady client (fun () -> child.HasExited) 5000)
        failwith "accepted an exited process"
    with LocalService.StartupException text -> check (text.Contains("提前退出")) "did not notice early exit"
    printfn "Regression GRV-011: early exit passed"

let checkReplies () =
    let name = pipeName + ".Replies"
    let probe = Ipc.Client(name)
    let legacy = replyOnce name 0 """{"v":1,"id":1,"op":"settings","recovered":false,"settings":{"page_size":3,"vertical":true,"correct_gn":true,"fuzzy_retroflex":true,"learn":false,"fixed_first":false}}"""
    check (run (probe.Read()) = (expected, false)) "legacy settings did not inherit defaults"
    run legacy
    let partial = replyOnce name 0 """{"v":1,"id":1,"op":"settings","recovered":false,"settings":{"page_size":3,"vertical":true,"correct_gn":true,"fuzzy_retroflex":true,"learn":false,"fixed_first":false,"page_tab":true,"fuzzy":{"l_n":true}}}"""
    let mixed = { expected with page_tab = true; fuzzy = { expected.fuzzy with l_n = true } }
    check (run (probe.Read()) = (mixed, false)) "partial fuzzy settings lost legacy or independent flags"
    run partial
    for value in [{ expected with input_mode = "unknown" }; { expected with shuangpin_scheme = "unknown" }] do
        let json = JsonSerializer.Serialize({| v = 1; id = 1; op = "settings"; settings = value; recovered = false |})
        let invalid = replyOnce name 0 json
        try
            run (probe.Read()) |> ignore
            failwith "accepted unknown input mode or scheme"
        with :? InvalidDataException -> ()
        run invalid
    let bad = MainWindowViewModel(probe, fun () -> Task.FromResult(()))
    let respond json command =
        let server = replyOnce name 0 json
        execute command
        run server
    respond """{"v":1,"id":1,"op":"settings","settings":{"page_size":"bad"}}""" bad.LoadCommand
    check (bad.Status = "设置未更新，请检查服务版本或配置权限。" && bad.CanStart) "raw settings JSON error"
    printfn "Regression GRV-016: malformed settings passed"
    respond """{"v":1,"id":1,"op":"phrases","source":42}""" bad.Phrases.LoadCommand
    check (bad.Phrases.Status = "操作未完成。请检查文件、权限和服务版本。") "raw phrase JSON error"
    printfn "Regression GRV-016: malformed phrases passed"
    respond """{"v":1,"id":1,"op":"error","message":"phrases:line:7"}""" bad.Phrases.LoadCommand
    check (bad.Phrases.Status.StartsWith("第 7 行")) "lost localized service rejection"
    respond """{"v":1,"id":1,"op":"error","message":"方括号不能同时用于翻页和以词定字。:untrusted"}""" bad.LoadCommand
    check (bad.Status = "服务拒绝了请求，请检查配置和写入权限。") "displayed an unknown service error"
    respond """{"v":1,"id":1,"op":"shuangpin","source":42,"revision":0,"recovered":false}""" bad.Shuangpin.LoadCommand
    check (not bad.Shuangpin.Ready && bad.Shuangpin.Status = "操作未完成，请检查本地服务版本和配置权限。") "raw scheme JSON error"
    respond """{"v":1,"id":1,"op":"error","message":"shuangpin:invalid:第 7 行：非法键位"}""" bad.Shuangpin.LoadCommand
    check (bad.Shuangpin.Status.Contains("第 7 行：非法键位")) "lost scheme line number"
    respond """{"v":1,"id":1,"op":"error","message":"shuangpin:invalid:第 7 行：非法键位\nuntrusted"}""" bad.Shuangpin.LoadCommand
    check (not (bad.Shuangpin.Status.Contains("untrusted"))) "echoed untrusted scheme diagnostics"
    respond """{"v":1,"id":1,"op":"error","message":"shuangpin:write"}""" bad.Shuangpin.LoadCommand
    check (bad.Shuangpin.Status.Contains("无法写入")) "lost scheme storage rejection"
    respond """{"v":1,"id":1,"op":"pinned","entries":[{"code":"!","word":"untrusted"}],"revision":1,"recovered":false}""" bad.Pinned.LoadCommand
    check (not bad.Pinned.Ready && bad.Pinned.Entries.Length = 0 && not (bad.Pinned.Status.Contains("untrusted"))) "displayed malformed pins"
    respond """{"v":1,"id":1,"op":"error","message":"pinned:write:untrusted"}""" bad.Pinned.LoadCommand
    check (bad.Pinned.Status = "服务拒绝了请求，请检查配置和写入权限。") "displayed unknown pin rejection"
    respond """{"v":1,"id":1,"op":"error","message":"pinned:write"}""" bad.Pinned.LoadCommand
    check (bad.Pinned.Status.Contains("无法写入")) "lost pinned storage rejection"
    let malformed = replyOnce name 0 """{"v":1,"id":1,"op":"learned","entries":[{"word":"untrusted","count":0}]}"""
    try
        run (probe.ListLearning()) |> ignore
        failwith "accepted a zero learning count"
    with :? InvalidDataException -> ()
    run malformed
    respond """{"v":1,"id":1,"op":"dictionaries","entries":[{"name":"bad/name","count":1,"enabled":true}]}""" bad.Dictionaries.LoadCommand
    check (bad.Dictionaries.Entries.Length = 0 && not (bad.Dictionaries.Status.Contains("bad/name"))) "accepted a malformed dictionary listing"
    respond """{"v":1,"id":1,"op":"error","message":"dictionary:write:untrusted"}""" bad.Dictionaries.LoadCommand
    check (bad.Dictionaries.Status = "服务拒绝了请求，请检查配置和写入权限。") "echoed an unknown dictionary error"
    printfn "Regression GRV-016: localized rejection passed"

let digit (n: int) = JsonSerializer.Serialize({| kind = "digit"; n = n |})
let key (kind: string) = JsonSerializer.Serialize({| kind = kind |})
let printable (ch: char) =
    if Char.IsAsciiDigit(ch) then digit (int ch - int '0')
    elif ch = ' ' then key "space"
    else JsonSerializer.Serialize({| kind = "char"; ch = ch |})

let withServiceThen (directory: DirectoryInfo) stepMs afterExit test =
    let start = ProcessStartInfo(exe, $"--test-instance {id} {stepMs}", UseShellExecute = false)
    start.Environment["LOCALAPPDATA"] <- directory.FullName
    use service = Process.Start(start)
    try
        use pipe = run (Ipc.connectPipe pipeName 5000 CancellationToken.None)
        let mutable id = 0
        let send (op: string) (fields: string) =
            id <- id + 1
            let data = sprintf """{"op":"%s","v":1,"id":%d%s}""" op id fields
            use timeout = new CancellationTokenSource(3000)
            let header = Array.zeroCreate<byte> 4
            let bytes = Encoding.UTF8.GetBytes(data)
            BinaryPrimitives.WriteInt32LittleEndian(Span header, bytes.Length)
            pipe.WriteAsync(ReadOnlyMemory header, timeout.Token) |> wait
            pipe.WriteAsync(ReadOnlyMemory bytes, timeout.Token) |> wait
            pipe.ReadExactlyAsync(Memory header, timeout.Token) |> wait
            let n = BinaryPrimitives.ReadInt32LittleEndian(ReadOnlySpan header)
            check (n > 0 && n <= 1048576) "invalid frame"
            let body = Array.zeroCreate<byte> n
            pipe.ReadExactlyAsync(Memory body, timeout.Token) |> wait
            use reply = JsonDocument.Parse(ReadOnlyMemory<byte> body)
            let root = reply.RootElement
            check (root.GetProperty("v").GetInt32() = 1 && root.GetProperty("id").GetInt32() = id &&
                   root.GetProperty("op").GetString() = "update") $"unexpected reply to {op} #{id}: {root}"
            root.Clone()
        let press payload = send "key" (",\"key\":" + payload)
        let replay (code: string) =
            let reset = send "reset" ""
            (reset, code) ||> Seq.fold (fun _ ch -> press (printable ch))
        let activated = send "start_pinyin" ""
        check (activated.GetProperty("preedit").GetString() = "" && activated.GetProperty("commit").ValueKind = JsonValueKind.Null) "start pinyin"
        test replay press
    finally
        if not service.HasExited then service.Kill()
        service.WaitForExit()
    afterExit service

let withService test = withServiceThen folder 0 ignore test

let committed text back (update: JsonElement) =
    let cursorBack =
        match update.TryGetProperty("commit_cursor_back") with
        | true, value -> value.GetInt32()
        | false, _ -> 0
    check (update.GetProperty("consumed").GetBoolean() && update.GetProperty("commit").GetString() = text && cursorBack = back)
          $"expected commit '{text}' with cursor back {back}: {update}"

let passed (update: JsonElement) =
    check (not (update.GetProperty("consumed").GetBoolean())) $"expected pass-through: {update}"

let verifyPunctuation replay press =
    replay "nihao." |> committed "你好。" 0
    replay "(" |> committed "（" 0
    replay "\\" |> committed "、" 0
    replay "\"" |> committed "“" 0
    for ch in "nihao" do press (printable ch) |> ignore
    press (key "space") |> committed "你好" 0
    press (printable '"') |> committed "”" 0
    replay "3" |> passed
    press (printable '.') |> committed "." 0
    press (digit 1) |> passed
    press (digit 4) |> passed
    press (printable ':') |> committed ":" 0

let defaultModes () = vm.ChinesePunctuation && not vm.FullWidth && not vm.AutoPairPunctuation

let saveSettings settings =
    check vm.CanSave "setting change not detected"
    execute vm.SaveCommand
    check (vm.Ready && not vm.CanSave && run (client.Read()) = (settings, false)) $"settings not applied: {settings}"

let candidateIndex (update: JsonElement) word =
    update.GetProperty("candidates").EnumerateArray()
    |> Seq.tryFindIndex (fun item -> item.GetProperty("text").GetString() = word)

let verify (replay: string -> JsonElement) (settings: Ipc.Settings) =
    let response = replay "shi"
    check (response.GetProperty("candidates").GetArrayLength() = settings.page_size) "candidate count"
    check (response.GetProperty("vertical").GetBoolean() = settings.vertical) "orientation"
    let contains code word = (candidateIndex (replay code) word).IsSome
    check (contains "gognping" "公平" = settings.correct_gn) "correction"
    check (contains "zongguo" "中国" = (settings.fuzzy_retroflex || settings.fuzzy.z_zh)) "retroflex"

let shiftTab = """{"kind":"tab","shift":true}"""

let verifyPaging replay press previous next =
    let page number (update: JsonElement) =
        check (update.GetProperty("consumed").GetBoolean() && update.GetProperty("commit").ValueKind = JsonValueKind.Null &&
               update.GetProperty("preedit").GetString() = "shi" && update.GetProperty("page").GetInt32() = number)
              $"expected page {number} with {previous} / {next}: {update}"
    replay "shi" |> page 0
    press next |> page 1
    press previous |> page 0

let verifyDefaultKeys replay press =
    verifyPaging replay press (key "page_up") (key "page_down")
    verifyPaging replay press (printable '-') (printable '=')
    press (key "tab") |> passed
    press shiftTab |> passed
    let highlighted = press (printable ';')
    check (highlighted.GetProperty("selected").GetInt32() = 1 && highlighted.GetProperty("commit").ValueKind = JsonValueKind.Null) "semicolon did not highlight"
    check ((replay "ni'hao").GetProperty("preedit").GetString() = "ni'hao") "apostrophe did not separate syllables"
    replay "nihao," |> committed "你好，" 0
    replay "nihao." |> committed "你好。" 0
    replay "nihao[" |> committed "你" 0
    replay "nihao]" |> committed "好" 0

let alternateKeys =
    { Ipc.defaults with page_pgup_pgdn = false; page_minus_equal = false; page_comma_period = true
                        page_brackets = true; page_tab = true; bracket_select = false; second_third_semicolon_quote = true }

let checkKeySettings replay press =
    execute vm.LoadCommand
    verifyDefaultKeys replay press
    replay "shi" |> ignore
    run (client.Save { Ipc.defaults with page_comma_period = true }) |> ignore
    press (printable '.') |> committed "是。" 0
    // Do not reset: the commit itself must pick up the new bindings.
    for ch in "shi" do press (printable ch) |> ignore
    let next = press (printable '.')
    check (next.GetProperty("page").GetInt32() = 1 && next.GetProperty("commit").ValueKind = JsonValueKind.Null) "stale bindings after commit"
    run (client.Reset()) |> ignore
    let conflict = "方括号不能同时用于翻页和以词定字。"
    vm.PageBrackets <- true
    check (vm.Status = conflict && not vm.CanSave && not (vm.SaveCommand.CanExecute(null))) "bracket conflict allowed saving"
    try
        run (client.Save { Ipc.defaults with page_brackets = true }) |> ignore
        failwith "service accepted conflicting brackets"
    with Ipc.ServiceRejectedException message -> check (message = conflict) "wrong bracket conflict message"
    check (run (client.Read()) = (Ipc.defaults, false)) "conflict changed persisted settings"
    vm.BracketSelect <- false
    check (vm.CanSave && vm.SaveCommand.CanExecute(null) && vm.Status <> conflict) "bracket conflict not cleared"
    vm.PageBrackets <- false
    saveSettings { Ipc.defaults with bracket_select = false }
    replay "nihao[" |> committed "你好【" 0
    replay "nihao]" |> committed "你好】" 0
    vm.PagePgUpPgDn <- false
    vm.PageMinusEqual <- false
    vm.PageCommaPeriod <- true
    vm.PageBrackets <- true
    vm.PageTab <- true
    vm.SecondThirdSemicolonQuote <- true
    saveSettings alternateKeys
    verifyPaging replay press (printable ',') (printable '.')
    verifyPaging replay press (printable '[') (printable ']')
    verifyPaging replay press shiftTab (key "tab")
    press (key "page_up") |> passed
    press (key "page_down") |> passed
    press """{"kind":"tab","ctrl":true}""" |> passed
    press """{"kind":"char","ch":".","alt":true}""" |> passed
    press """{"kind":"char","ch":";","ctrl":true}""" |> passed
    press """{"kind":"char","ch":"'","alt":true}""" |> passed
    press (key "space") |> committed "是" 0
    replay "nihao-" |> committed "你好-" 0
    replay "nihao=" |> committed "你好=" 0
    for ch, index in [';', 1; '\'', 2] do
        replay "shi" |> ignore
        let page = press (key "tab")
        let text = page.GetProperty("candidates").[index].GetProperty("text").GetString()
        press (printable ch) |> committed text 0
    let short = replay "iPhone"
    check (short.GetProperty("candidates").GetArrayLength() = 1) "expected a one-item page"
    for ch in ";'" do
        let held = press (printable ch)
        check (held.GetProperty("consumed").GetBoolean() && held.GetProperty("commit").ValueKind = JsonValueKind.Null &&
               held.GetProperty("preedit").GetString() = "iPhone" && held.GetProperty("selected").GetInt32() = 0)
              $"short page changed on {ch}: {held}"
    press (key "space") |> committed "iPhone" 0

let fuzzyCases =
    let off = Ipc.defaults.fuzzy
    [ "zongguo", "中国", { off with z_zh = true }, (fun value -> vm.FuzzyZZh <- value)
      "cenggong", "成功", { off with c_ch = true }, (fun value -> vm.FuzzyCCh <- value)
      "surufa", "输入法", { off with s_sh = true }, (fun value -> vm.FuzzySSh <- value)
      "niangge", "两个", { off with l_n = true }, (fun value -> vm.FuzzyLN <- value)
      "hazhan", "发展", { off with f_h = true }, (fun value -> vm.FuzzyFH <- value)
      "liben", "日本", { off with r_l = true }, (fun value -> vm.FuzzyRL <- value)
      "fanfa", "方法", { off with an_ang = true }, (fun value -> vm.FuzzyAnAng <- value)
      "penyou", "朋友", { off with en_eng = true }, (fun value -> vm.FuzzyEnEng <- value)
      "minbai", "明白", { off with in_ing = true }, (fun value -> vm.FuzzyInIng <- value)
      "xiangzai", "现在", { off with ian_iang = true }, (fun value -> vm.FuzzyIanIang <- value)
      "guanzhou", "广州", { off with uan_uang = true }, (fun value -> vm.FuzzyUanUang <- value) ]

let allGroups =
    { alternateKeys with page_size = 9; learn = true
                         fuzzy = { z_zh = true; c_ch = true; s_sh = true; l_n = true; f_h = true; r_l = true
                                   an_ang = true; en_eng = true; in_ing = true; ian_iang = true; uan_uang = true } }

let verifyGroups replay enabled =
    for code, word, _, _ in fuzzyCases do
        check ((candidateIndex (replay code) word).IsSome = enabled) $"{code} -> {word}, expected fuzzy={enabled}"

let checkFuzzySettings replay press =
    let legacy = { alternateKeys with fuzzy_retroflex = true; fuzzy = { Ipc.defaults.fuzzy with l_n = true } }
    run (client.Save legacy) |> ignore
    execute vm.LoadCommand
    check (vm.FuzzyZZh && vm.FuzzyCCh && vm.FuzzySSh && vm.FuzzyLN && not vm.CanSave) "missing effective legacy groups"
    for code, word in ["zongguo", "中国"; "cenggong", "成功"; "surufa", "输入法"; "niangge", "两个"] do
        check ((candidateIndex (replay code) word).IsSome) $"legacy and independent groups did not combine: {code}"
    vm.FuzzyZZh <- false
    saveSettings { alternateKeys with fuzzy = { legacy.fuzzy with c_ch = true; s_sh = true } }
    check ((candidateIndex (replay "zongguo") "中国").IsNone && vm.FuzzyCCh && vm.FuzzySSh && vm.FuzzyLN) "legacy flag locked single-group edits"
    vm.FuzzyCCh <- false
    vm.FuzzySSh <- false
    vm.FuzzyLN <- false
    vm.SizeIndex <- 6
    vm.Learn <- true
    let baseline = { alternateKeys with page_size = 9; learn = true }
    saveSettings baseline
    verifyGroups replay false
    for code, word, group, toggle in fuzzyCases do
        toggle true
        saveSettings { baseline with fuzzy = group }
        let page = replay code
        let index = candidateIndex page word |> Option.defaultWith (fun () -> failwith $"missing {word} for {code}: {page}")
        if code = "fanfa" then
            check (candidateIndex page "犯法" |> Option.exists (fun exact -> exact < index)) "fuzzy candidate displaced an exact match"
        press (digit (index + 1)) |> committed word 0
        check (run (client.LearningCount()) = 0) $"learned fuzzy candidate {word}"
        toggle false
    for _, _, _, toggle in fuzzyCases do toggle true
    saveSettings allGroups
    for _, _, _, toggle in fuzzyCases do toggle false
    vm.PageTab <- false

let checkRestoredGroups replay press =
    execute vm.LoadCommand
    check (vm.Ready && not vm.CanSave && run (client.Read()) = (allGroups, false)) "key or fuzzy settings lost on restart"
    check (vm.PageTab && vm.FuzzyZZh && vm.FuzzyCCh && vm.FuzzySSh && vm.FuzzyLN && vm.FuzzyFH && vm.FuzzyRL &&
           vm.FuzzyAnAng && vm.FuzzyEnEng && vm.FuzzyInIng && vm.FuzzyIanIang && vm.FuzzyUanUang) "group reload"
    verifyPaging replay press shiftTab (key "tab")
    verifyGroups replay true
    execute vm.ResetCommand
    check (vm.Ready && not vm.CanSave && run (client.Read()) = (Ipc.defaults, false)) "key or fuzzy defaults not restored"
    verifyDefaultKeys replay press
    verifyGroups replay false
    printfn "Paging, shortcut safety, bracket conflict and 11 fuzzy groups passed"

let schemePath = Path.Combine(folder.FullName, "Graver", "shuangpin-v1.json")
let customMode = { Ipc.defaults with input_mode = "shuangpin"; shuangpin_scheme = "custom" }

let swapInitials (source: string) =
    source.Replace("initial n n", "initial n m").Replace("initial m m", "initial m n")

let checkShuangpin replay press =
    let editor = vm.Shuangpin
    execute editor.LoadCommand
    let initial = run (client.ReadShuangpin())
    check (editor.Ready && not editor.Dirty && initial.Revision = 0UL && not initial.Recovered && editor.Source = initial.Source) "first scheme load"
    let other = ShuangpinViewModel(Ipc.Client(pipeName))
    execute other.LoadCommand
    vm.InputModeIndex <- 1
    let presets =
        [| "xiaohe", ["nihc", "你好"; "vsgo", "中国"; "nihk", "你好"; "vsgb", "中国"]
           "ms2003", [("bzj;", "北京")]
           "ziranma", [("bzjy", "北京")]
           "sougou", [("bzj;", "北京")]
           "abc", ["asgo", "中国"; "bqjy", "北京"] |]
    for index, (scheme, cases) in Array.indexed presets do
        let secondThird = scheme = "ms2003" || scheme = "sougou"
        vm.SchemeIndex <- index
        vm.SecondThirdSemicolonQuote <- secondThird
        saveSettings { customMode with shuangpin_scheme = scheme; second_third_semicolon_quote = secondThird }
        let template = run (client.ReadShuangpin(scheme))
        check (template.Revision = 0UL && template.Source.Contains("initial ") && template.Source.Contains("final ") &&
               template.Source.Contains("zero ")) $"missing template: {scheme}"
        let validated = run (client.SaveShuangpin(0UL, template.Source, validateOnly = true))
        check (validated.Source = template.Source && validated.Revision = 0UL) $"template validation: {scheme}"
        for code, word in cases do
            let update: JsonElement = replay code
            check (update.GetProperty("input_mode").GetString() = "shuangpin" && update.GetProperty("shuangpin_scheme").GetString() = scheme)
                  $"wrong input mode in update: {scheme} {code}"
            press (key "space") |> committed word 0
        if scheme = "xiaohe" then
            check (template = initial) "new custom scheme did not start from Xiaohe"
        if scheme = "ms2003" then
            editor.TemplateIndex <- index
            execute editor.CopyCommand
            check (editor.Dirty && editor.Source = template.Source) "copy preset into custom draft"
    editor.TemplateIndex <- 0
    execute editor.CopyCommand
    check (editor.Dirty && editor.Source <> initial.Source) "copy discarded a draft without confirmation"
    execute editor.CopyCommand
    check (editor.Source = initial.Source && not editor.Dirty) "confirmed preset copy failed"
    for replacement, reason in ["initial n m", "键位冲突"; "initial n !", "非法键位"; "", "缺少声母"] do
        let broken = initial.Source.Replace("initial n n", replacement)
        editor.Source <- broken
        for command in [editor.ValidateCommand; editor.SaveCommand] do
            execute command
            check (editor.Status.Contains(reason) && editor.Source = broken && editor.CanSave) $"bad scheme accepted or draft lost: {reason}"
    editor.Source <- "# " + String.replicate 5500 "字" + "\n" + initial.Source
    execute editor.ValidateCommand
    check (editor.Status.Contains("16 KiB") && editor.Dirty) "scheme size limit did not count UTF-8 bytes"
    let swapped = swapInitials initial.Source
    editor.Source <- swapped
    execute editor.ValidateCommand
    check (editor.Status.Contains("校验通过") && editor.Dirty && editor.CanSave) "validation discarded or saved a draft"
    check (not (File.Exists schemePath) && run (client.ReadShuangpin()) = initial) "validation or rejection wrote a scheme"
    execute editor.SaveCommand
    let saved = run (client.ReadShuangpin())
    check (not editor.CanSave && saved.Revision > 0UL && saved.Source = swapped && not saved.Recovered) "custom scheme not saved"
    check ((run (client.ReadShuangpin("xiaohe"))).Revision = saved.Revision) "preset did not carry current custom revision"
    other.Source <- "# stale draft\n" + initial.Source
    execute other.ValidateCommand
    check (other.Status.Contains("其他窗口") && other.Dirty) "validation missed a newer revision"
    execute other.SaveCommand
    check (other.Status = Ipc.schemeConflict && other.Dirty) "stale scheme save was not rejected"
    execute other.CopyCommand
    execute other.CopyCommand
    check (other.Status.Contains("其他窗口") && other.Source.StartsWith("# stale draft")) "template copy adopted another window's revision"
    execute other.LoadCommand
    check other.Dirty "reload discarded a draft without confirmation"
    execute other.LoadCommand
    check (not other.Dirty && other.Source = swapped && run (client.ReadShuangpin()) = saved) "stale writer changed saved scheme"
    vm.SchemeIndex <- 5
    saveSettings customMode
    replay "mihc" |> ignore
    press (key "space") |> committed "你好" 0
    vm.InputModeIndex <- 0
    vm.SchemeIndex <- 0

let checkShuangpinRestart replay press =
    execute vm.LoadCommand
    check (vm.IsShuangpin && vm.SchemeIndex = 5 && run (client.Read()) = (customMode, false)) "custom input mode lost on restart"
    let current = run (client.ReadShuangpin())
    let template = run (client.ReadShuangpin("xiaohe"))
    check (not current.Recovered && current.Revision > 0UL && current.Source = swapInitials template.Source) "custom source lost on restart"
    replay "mihc" |> ignore
    press (key "space") |> committed "你好" 0
    let next = run (client.SaveShuangpin(current.Revision, template.Source))
    check (next.Revision <> current.Revision && File.Exists(Path.ChangeExtension(schemePath, ".bak"))) "missing prior version"
    replay "nihc" |> ignore
    press (key "space") |> committed "你好" 0

let checkShuangpinRecovery replay press =
    let editor = vm.Shuangpin
    execute editor.LoadCommand
    let recovered = run (client.ReadShuangpin())
    check (recovered.Recovered && recovered.Source = swapInitials (run (client.ReadShuangpin("xiaohe"))).Source &&
           editor.Source = recovered.Source && editor.CanSave && not editor.Dirty && editor.Status.Contains("回退")) "scheme backup not recovered"
    replay "mihc" |> ignore
    press (key "space") |> committed "你好" 0
    execute editor.SaveCommand
    let repaired = run (client.ReadShuangpin())
    check (not repaired.Recovered && repaired.Source = recovered.Source && not editor.CanSave) "scheme repair not acknowledged"
    vm.InputModeIndex <- 0
    saveSettings { customMode with input_mode = "full_pinyin" }
    replay "nihao" |> ignore
    press (key "space") |> committed "你好" 0
    execute vm.ResetCommand
    check (not vm.IsShuangpin && vm.SchemeIndex = 0 && run (client.Read()) = (Ipc.defaults, false) &&
           run (client.ReadShuangpin()) = repaired) "reset changed the custom scheme or lost full pinyin defaults"
    printfn "Shuangpin presets, validation, stale writers, custom input and recovery passed"

let shiPage (replay: string -> JsonElement) =
    (replay "shi").GetProperty("candidates").EnumerateArray()
    |> Seq.map (fun item -> item.GetProperty("text").GetString())
    |> Seq.toArray

let checkRank replay expected =
    let page = shiPage replay
    check (Array.truncate (Array.length expected) page = expected && not (Array.contains "不在候选中" page))
          $"expected shi prefix {expected}, got {page}"

let addPin (editor: PinnedViewModel) code word =
    editor.Code <- code
    editor.Word <- word
    check editor.CanAdd $"cannot pin {code} / {word}"
    editor.AddCommand.Execute(null)

let checkUndo replay press =
    let words = shiPage replay
    let undo () =
        let update = press (key "backspace")
        passed update
        check (update.GetProperty("commit").ValueKind = JsonValueKind.Null && update.GetProperty("preedit").GetString() = "") "undo edited host text"
    press (digit 2) |> committed words[1] 0
    undo()
    check ((run (client.ListLearning())).Length = 0) "immediate backspace left a new word learned"
    checkRank replay words
    press (digit 2) |> committed words[1] 0
    checkRank replay [| words[1]; words[0] |]
    press (key "space") |> committed words[1] 0
    undo()
    undo()
    check (run (client.ListLearning()) = [| { Word = words[1]; Count = 1u } |]) "repeated backspace removed more than one occurrence"
    words

let checkPins replay (baseWords: string array) =
    let editor = vm.Pinned
    let stale = PinnedViewModel(Ipc.Client(pipeName))
    execute editor.LoadCommand
    execute stale.LoadCommand
    check (editor.Ready && editor.Entries.Length = 0 && not editor.CanSave) "initial pinned list"
    editor.Code <- "Shi"
    editor.Word <- baseWords[2]
    check (not editor.CanAdd) "accepted uppercase pin code"
    editor.Code <- "shi"
    editor.Word <- String.replicate 17 "\U00020000"
    check (not editor.CanAdd) "pin length did not count UTF-16 units"
    addPin editor "shi" baseWords[2]
    editor.Word <- baseWords[2]
    check (not editor.CanAdd) "duplicate pin allowed"
    addPin editor "shi" baseWords[3]
    addPin editor "shi" "不在候选中"
    editor.SelectedIndex <- 1
    editor.MoveUpCommand.Execute(null)
    check (editor.SelectedIndex = 0 && not editor.CanMoveUp && editor.CanMoveDown) "move-up selection or bounds"
    execute editor.SaveCommand
    let first = run (client.ReadPinned())
    check (first.Revision > 0UL && first.Entries = editor.Entries && not editor.CanSave) "pin save acknowledgement"
    checkRank replay [| baseWords[3]; baseWords[2]; baseWords[0]; baseWords[1] |]
    let phrases = run (client.ReadPhrases())
    let custom = run (client.SavePhrases(phrases.Revision, "shi=2,指定短语"))
    checkRank replay [| baseWords[3]; "指定短语"; baseWords[2]; baseWords[0]; baseWords[1] |]
    run (client.SavePhrases(custom.Revision, phrases.Source)) |> ignore
    addPin stale "shi" baseWords[0]
    execute stale.SaveCommand
    check (stale.Status.Contains("其他窗口") && stale.CanSave) "stale pin save lost draft"
    execute stale.LoadCommand
    check stale.CanSave "reloaded over unsaved pins without confirmation"
    execute stale.LoadCommand
    check (not stale.CanSave && stale.Entries = first.Entries) "confirmed pin reload"
    try
        run (client.SavePinned(first.Revision, [| first.Entries[0]; first.Entries[0] |])) |> ignore
        failwith "service accepted duplicate pin"
    with Ipc.ServiceRejectedException message -> check (message.Contains("无效")) "wrong duplicate pin rejection"
    check (run (client.ReadPinned()) = first) "rejected save changed pins"
    editor.SelectedIndex <- 0
    editor.MoveDownCommand.Execute(null)
    check (editor.SelectedIndex = 1 && editor.CanSave) "move-down did not change pin order"
    execute editor.SaveCommand
    checkRank replay [| baseWords[2]; baseWords[3]; baseWords[0]; baseWords[1] |]

let checkTraditional replay press learnedWord =
    let pairs =
        [ "头发", "頭髮"; "发现", "發現"; "干燥", "乾燥"; "干活", "幹活"
          "皇后", "皇后"; "后面", "後面"; "面条", "麵條"; "软件", "軟件" ]
        |> List.mapi (fun i (word, expected) -> "gr" + string (char (int 'a' + i)), word, expected)
    let phrases = run (client.ReadPhrases())
    let source = pairs |> List.map (fun (code, word, _) -> $"{code}=1,{word}") |> String.concat "\n"
    let custom = run (client.SavePhrases(phrases.Revision, source))
    for code, word, _ in pairs do check (candidateIndex (replay code) word = Some 0) $"simplified {word}"
    vm.Traditional <- true
    saveSettings { Ipc.defaults with learn = true; fixed_first = true; traditional = true }
    for code, _, expected in pairs do
        let update = replay code
        check (candidateIndex update expected = Some 0 && update.GetProperty("preedit").GetString() = code) $"traditional {expected}"
        press (key "space") |> committed expected 0
    check (run (client.ReadPhrases()) = custom) "display conversion changed phrase storage"
    run (client.SavePhrases(custom.Revision, phrases.Source)) |> ignore
    check (candidateIndex (replay "zhongguo") "中國" = Some 0) "dictionary candidate did not convert"
    press (key "space") |> committed "中國" 0
    execute vm.ListLearningCommand
    let china = { Word = "中国"; Count = 1u }
    let previous = { Word = learnedWord; Count = 1u }
    check (vm.Learned.Length = 2 && Array.contains china vm.Learned && Array.contains previous vm.Learned) "learned traditional or custom words"
    vm.LearnedIndex <- Array.findIndex ((=) china) vm.Learned
    execute vm.DeleteLearningCommand
    check (vm.Learned = [| previous |] && not vm.CanDeleteLearning && vm.Frequency.Contains("1 个词")) "single deletion did not refresh list and count"

let checkPinRestart replay (words: string array) =
    execute vm.LoadCommand
    execute vm.Pinned.LoadCommand
    check (vm.Traditional && vm.FixedFirst && vm.Learn && not vm.CanSave) "traditional and learning settings lost on restart"
    check (candidateIndex (replay "zhongguo") "中國" = Some 0) "traditional output lost on restart"
    check (run (client.ListLearning()) = [| { Word = words[1]; Count = 1u } |]) "deleted word returned or another score was lost"
    check (vm.Pinned.Entries.Length = 3 && not vm.Pinned.CanSave) "pin list lost on restart"
    vm.Traditional <- false
    saveSettings { Ipc.defaults with learn = true; fixed_first = true }
    check (candidateIndex (replay "zhongguo") "中国" = Some 0) "simplified output not restored"
    checkRank replay [| words[2]; words[3]; words[0]; words[1] |]
    vm.FixedFirst <- false
    saveSettings { Ipc.defaults with learn = true }
    checkRank replay [| words[2]; words[3]; words[1]; words[0] |]

let checkPinRecovery replay press (words: string array) =
    let editor = vm.Pinned
    execute editor.LoadCommand
    check (editor.CanSave && not editor.Dirty && editor.Status.Contains("回退")) "pin backup recovery not surfaced"
    checkRank replay [| words[3]; words[2]; words[1]; words[0] |]
    for _ in 1 .. editor.Entries.Length do
        editor.SelectedIndex <- 0
        editor.RemoveCommand.Execute(null)
    execute editor.SaveCommand
    let removed = run (client.ReadPinned())
    check (not removed.Recovered && removed.Entries.Length = 0 && not editor.CanSave) "unpin and repair failed"
    checkRank replay [| words[1]; words[0] |]
    execute vm.ListLearningCommand
    vm.LearnedIndex <- 0
    execute vm.DeleteLearningCommand
    checkRank replay words
    press (digit 2) |> committed words[1] 0
    // This instance advances its learning clock by 3001 ms per input frame.
    press (key "backspace") |> passed
    execute vm.ListLearningCommand
    check (vm.Learned = [| { Word = words[1]; Count = 1u } |]) "late backspace undid learning"
    execute vm.ClearCommand
    check (vm.ConfirmingClear && vm.Learned.Length = 1 && run (client.LearningCount()) = 1) "clear bypassed confirmation"
    execute vm.ClearCommand
    check (not vm.ConfirmingClear && vm.Learned.Length = 0 && run (client.LearningCount()) = 0) "cleared list still visible"
    printfn "Traditional candidates and commits, pin precedence, revision recovery, single deletion and learning undo passed"
    let action kind index =
        let update = press (JsonSerializer.Serialize({| kind = kind; n = index |}))
        check (update.GetProperty("consumed").GetBoolean() && update.GetProperty("commit").ValueKind = JsonValueKind.Null &&
               update.GetProperty("preedit").GetString() = "shi" && update.GetProperty("cursor").GetInt32() = 3) "context action edited text"
        update.GetProperty("candidates")[0]
    checkRank replay words
    press (digit 2) |> committed words[1] 0
    checkRank replay [| words[1]; words[0] |]
    let first = action "pin" 1
    check (first.GetProperty("pinned").GetBoolean() && first.GetProperty("learned").GetBoolean()) "menu pin did not refresh actions"
    let forgotten = action "forget" 1
    execute vm.ListLearningCommand
    check (forgotten.GetProperty("pinned").GetBoolean() && vm.Learned.Length = 0) "menu forget changed pin or retained count"
    check ((action "unpin" 1).GetProperty("text").GetString() = words[0] && (run (client.ReadPinned())).Entries.Length = 0) "menu unpin did not restore base order"
    printfn "Candidate menu pin, forget and unpin refreshed the same preedit without a commit"

module Offline =
    let settings = { Ipc.defaults with page_size = 9; vertical = true; shuangpin_scheme = "custom" }
    let pins = [| { Code = "shi"; Word = "时" } |]
    let phrases = "grv=1,刻字，Graver\nqyz=1,\"迁移\"\\测试"
    let stream (text: string) = new MemoryStream(Encoding.UTF8.GetBytes(text))
    let model () = MainWindowViewModel(client, fun () -> failwith "config migration must not start a service")

    let checkVMode (replay: string -> JsonElement) (press: string -> JsonElement) =
        for code, first, second in
            [ "v10050", "一万零五十", "壹万零伍拾"
              "v123.45", "人民币壹佰贰拾叁元肆角伍分", "壹佰贰拾叁元肆角伍分"
              "v(12+3)*4/2", "30", "(12+3)*4/2=30"
              "v2024.2.29", "2024年2月29日", "二〇二四年二月二十九日"
              "v2026-12-31", "2026年12月31日", "二〇二六年十二月三十一日"
              "v12:30:05", "12时30分05秒", "十二时三十分零五秒" ] do
            let page = replay code
            check (page.GetProperty("preedit").GetString() = code && candidateIndex page first = Some 0 && candidateIndex page second = Some 1)
                  $"unexpected V-mode candidates for {code}: {page}"
            press (key "space") |> committed first 0
        for code in ["v2025.2.29"; "v2026.13.1"; "v1/0"] do
            check ((replay code).GetProperty("candidates").GetArrayLength() = 0) $"invalid V input accepted: {code}"
        for index, symbol in Seq.indexed "、①±℃α→─○※" do
            let code = $"v{index + 1}"
            let page = replay code
            check (page.GetProperty("candidates").GetArrayLength() = 9 && candidateIndex page (string symbol) = Some 0) $"symbol group {code}"
            let next = press (key "page_down")
            check (next.GetProperty("page").GetInt32() = 1) $"no second page for {code}"
            let text = next.GetProperty("candidates").[0].GetProperty("text").GetString()
            if code = "v2" then check (text = "⑩") "numbered symbol order"
            press (digit 1) |> committed text 0
        check (run (client.LearningCount()) = 0) "V-mode learned a tool output"
        run (client.Save { Ipc.defaults with input_mode = "shuangpin" }) |> ignore
        replay "vsgb" |> ignore
        press (key "space") |> committed "中国" 0
        printfn "V-mode numbers, money, arithmetic, dates, times, nine symbol groups and shuangpin passed"

    let exportProfile output replay press =
        let enabled = { settings with learn = true }
        run (client.Save enabled) |> ignore
        checkVMode replay press
        run (client.Save enabled) |> ignore
        replay "zhongguo" |> ignore
        press (key "space") |> committed "中国" 0
        check (run (client.LearningCount()) = 1) "source learning fixture missing"
        run (client.InstallDictionary("仅源端", "yuan\t源端专词")) |> ignore
        run (client.SavePhrases((run (client.ReadPhrases())).Revision, phrases)) |> ignore
        run (client.SavePinned((run (client.ReadPinned())).Revision, pins)) |> ignore
        let scheme = run (client.ReadShuangpin())
        run (client.SaveShuangpin(scheme.Revision, swapInitials scheme.Source)) |> ignore
        let source = model()
        execute source.LoadCommand
        run (source.Migration.ExportTo(output))

    let reject label operation =
        try
            operation() |> ignore
            failwith $"invalid {label} was accepted"
        with Ipc.ServiceRejectedException _ -> ()

    let checkInvalidPackages (target: MainWindowViewModel) (source: string) =
        let before = run (client.ExportConfig())
        let invalid label mutate =
            let package = JsonNode.Parse(source).AsObject()
            mutate package
            reject label (fun () -> run (client.ImportConfig(package.ToJsonString())))
            check (run (client.ExportConfig()) = before) $"{label} partially replaced the target"
        invalid "version" (fun root -> root["schema_version"] <- JsonValue.Create(2))
        invalid "unknown field" (fun root -> root["extra"] <- JsonValue.Create(true))
        invalid "unknown setting" (fun root -> root["settings"].["extra"] <- JsonValue.Create(true))
        invalid "phrases" (fun root -> root["phrases"] <- JsonValue.Create("bad line"))
        invalid "bracket conflict" (fun root -> root["settings"].["page_brackets"] <- JsonValue.Create(true))
        invalid "custom scheme" (fun root -> root["custom_shuangpin"] <- JsonValue.Create("initial n !"))
        invalid "duplicate pins" (fun root -> root["pinned"].AsArray().Add(root["pinned"].[0].DeepClone()))
        // The source fits 512 KiB but default escaping of every Chinese character would exceed the 1 MiB frame.
        let large = String.replicate (512 * 1024 / 3) "字"
        reject "large UTF-8 package" (fun () -> run (client.ImportConfig(large)))
        use oversized = stream (large + "字")
        run (target.Migration.PrepareImport(oversized))
        check (not target.Migration.Pending && target.Migration.Status.Contains("512 KiB")) "oversized import reached confirmation"
        let wire = JsonSerializer.Serialize({| v = 1; id = 1; op = "import_config"; source = source.PadRight(524289) |})
        reject "oversized package" (fun () -> run (client.Exchange(wire)))
        check (run (client.ExportConfig()) = before) "size rejection changed the target"

    let exerciseDrafts (target: MainWindowViewModel) source =
        let before = run (client.ExportConfig())
        let stage () =
            use input = stream source
            run (target.Migration.PrepareImport(input))
            check (target.Migration.Pending && run (client.ExportConfig()) = before) "package applied before confirmation"
        stage()
        target.Migration.CancelCommand.Execute(null)
        check (not target.Migration.Pending && run (client.ExportConfig()) = before) "cancelled import changed configuration"
        stage()
        let blocked () =
            execute target.Migration.ConfirmCommand
            check (target.Migration.Pending && run (client.ExportConfig()) = before) "overwrote a dirty editor"
        target.PageBrackets <- true
        blocked()
        check (target.PageBrackets && not target.CanSave) "lost conflicting settings draft"
        target.PageBrackets <- false
        let original = target.Phrases.Source
        target.Phrases.Source <- "draft=1,草稿"
        blocked()
        check target.Phrases.Dirty "lost phrase draft"
        target.Phrases.Source <- original
        let template = target.Shuangpin.Source
        target.Shuangpin.Source <- template + "\n# draft"
        blocked()
        check target.Shuangpin.Dirty "lost scheme draft"
        target.Shuangpin.Source <- template
        addPin target.Pinned "shi" "时"
        blocked()
        check target.Pinned.Dirty "lost pin draft"
        target.Pinned.RemoveCommand.Execute(null)
        execute target.Migration.ConfirmCommand
        check (not target.Migration.Pending && target.Ready && not target.CanSave && not target.Learn &&
               target.Vertical && target.SizeIndex = 6 && target.SchemeIndex = 5 && target.Phrases.Source = phrases &&
               target.Pinned.Entries = pins && target.Shuangpin.Source = swapInitials template)
              $"import did not refresh all four editors: {target.Migration.Status}"

    let firstPack = "天文_1"
    let secondPack = "工具-2"
    let checkDictionaries (packs: DictionariesViewModel) replay =
        let install name source =
            use input = stream source
            run (packs.InstallFrom(name, input))
        execute packs.LoadCommand
        check (packs.Entries.Length = 0) "source dictionaries leaked to target"
        install firstPack "\uFEFFxingyun\t星云引擎\t9999\r\nxinghe\t星河工具"
        check (packs.Entries.Length = 1 && packs.Entries[0].Count = 2 && packs.Entries[0].Enabled) "UTF-8 pack not enabled by default"
        install firstPack "xingyun\t替代内容"
        check (packs.Status.Contains("同名")) "duplicate dictionary replaced an installed pack"
        install secondPack "xingyun\t星云助手\t500\nzhongguo\t星云中国\t500"
        check (candidateIndex (replay "xingyun") "星云引擎" = Some 0) "high frequency dictionary entry was not first"
        let before = run (client.ListDictionaries())
        for invalid in ["Xingyun\t星云"; "xingyun\t星云\t0"; "xingyun\t星云\t4294967296"] do
            reject "dictionary row" (fun () -> run (client.InstallDictionary("错误包", invalid)))
        install "bad/name" "foo\t非法包名"
        install "超限" (String.replicate 87382 "字")
        check (packs.Status.Contains("256 KiB") && run (client.ListDictionaries()) = before) "invalid dictionary changed installed packages"
        packs.SelectedIndex <- Array.findIndex (fun item -> item.Name = firstPack) packs.Entries
        execute packs.ToggleCommand
        let page = replay "xingyun"
        check (candidateIndex page "星云引擎" = None && candidateIndex page "星云助手" = Some 0) "dictionary disable did not take effect"

    let checkTarget replay press =
        check (run (client.Read()) = (settings, false)) "imported settings not retained or learning silently enabled"
        check (run (client.ListLearning()) = [| { Word = "你好"; Count = 1u } |]) "target learning history changed"
        check ((run (client.ReadPhrases())).Source = phrases && (run (client.ReadPinned())).Entries = pins) "phrases or pins did not transfer"
        let scheme = run (client.ReadShuangpin("xiaohe"))
        check ((run (client.ReadShuangpin())).Source = swapInitials scheme.Source) "scheme did not transfer"
        replay "qyz" |> ignore
        press (key "space") |> committed "\"迁移\"\\测试" 0
        checkRank replay [| "时"; "是" |]
        let page = replay "xingyun"
        check (candidateIndex page "星云引擎" = None && candidateIndex page "星云助手" = Some 0) "import or restart changed target packs"

    let importProfile directory source replay press =
        run (client.Save { Ipc.defaults with learn = true; page_size = 3 }) |> ignore
        replay "nihao" |> ignore
        press (key "space") |> committed "你好" 0
        run (client.SavePhrases((run (client.ReadPhrases())).Revision, "old=1,原短语")) |> ignore
        run (client.SavePinned((run (client.ReadPinned())).Revision, [| { Code = "shi"; Word = "是" } |])) |> ignore
        let scheme = run (client.ReadShuangpin())
        run (client.SaveShuangpin(scheme.Revision, scheme.Source)) |> ignore
        let target = model()
        for command in [target.LoadCommand; target.Phrases.LoadCommand; target.Shuangpin.LoadCommand; target.Pinned.LoadCommand] do execute command
        checkDictionaries target.Dictionaries replay
        let previous =
            ["settings-v1.json"; "phrases-v1.txt"; "pinned-v1.json"; "shuangpin-v1.json"]
            |> List.map (fun file ->
                let path = Path.Combine(directory, "Graver", file)
                Path.ChangeExtension(path, ".bak"), File.ReadAllBytes(path))
        checkInvalidPackages target source
        exerciseDrafts target source
        for path, bytes in previous do check (File.ReadAllBytes(path) = bytes) $"backup missing previous content: {path}"
        checkTarget replay press

    let afterRestart replay press =
        checkTarget replay press
        run (client.Save { settings with input_mode = "shuangpin" }) |> ignore
        replay "mihc" |> ignore
        press (key "space") |> committed "你好" 0
        check (candidateIndex (replay "vsgo") "星云中国" = Some 0) "decoded shuangpin missed a dictionary entry"
        press (key "space") |> committed "星云中国" 0
        run (client.Save settings) |> ignore
        let packs = (model()).Dictionaries
        execute packs.LoadCommand
        check (packs.Entries.Length = 2) "dictionary count after restart"
        packs.SelectedIndex <- Array.findIndex (fun item -> item.Name = firstPack) packs.Entries
        check (not packs.Entries[packs.SelectedIndex].Enabled) "disabled pack re-enabled after restart"
        execute packs.ToggleCommand
        check (candidateIndex (replay "xingyun") "星云引擎" = Some 0) "re-enabling did not restore entries"
        press (key "space") |> committed "星云引擎" 0
        execute packs.DeleteCommand
        check (packs.ConfirmingDelete && packs.Entries.Length = 2) "dictionary deleted without confirmation"
        execute packs.DeleteCommand
        check (packs.Entries.Length = 1 && packs.Entries[0].Name = secondPack) "deleted wrong dictionary"

    let runAll () =
        let a = folder.CreateSubdirectory("Source")
        let b = folder.CreateSubdirectory("Target")
        use output = new MemoryStream()
        withServiceThen a 0 ignore (exportProfile output)
        let source = UTF8Encoding(false, true).GetString(output.ToArray())
        let root = JsonNode.Parse(source).AsObject()
        check (root.Count = 5 && root["schema_version"].GetValue<int>() = 1 && root["settings"].["learn"].GetValue<bool>()) "invalid migration fixture"
        withServiceThen b 0 ignore (importProfile b.FullName source)
        withServiceThen b 0 ignore afterRestart
        withServiceThen b 0 ignore (fun replay _ ->
            let entries = run (client.ListDictionaries())
            check (entries.Length = 1 && entries[0].Name = secondPack && entries[0].Enabled) "deleted pack returned"
            let page = replay "xingyun"
            check (candidateIndex page "星云引擎" = None && candidateIndex page "星云助手" = Some 0) "uninstalled entries leaked into base dictionary")
        printfn "Cross-profile config import, backups, consent, drafts and offline dictionary management passed"

try
    checkPipeOwner()
    checkStartup()
    checkReplies()
    withServiceThen folder 0 checkExited (fun replay press ->
        execute vm.LoadCommand
        check (vm.Ready && defaultModes()) "view model did not load the default input modes"
        vm.Vertical <- true
        check vm.CanSave "draft not detected"
        check (run (client.Read()) = (Ipc.defaults, false)) "initial settings"
        verify replay Ipc.defaults
        verifyPunctuation replay press
        replay "shi" |> ignore
        press (digit 2) |> ignore
        check (run (client.LearningCount()) = 0) "learning must be opt-in"
        check (run (client.Save expected) = (expected, false)) "save acknowledgement"
        let rejected =
            try
                client.Exchange("""{"v":1,"id":1,"op":"save_settings","settings":{"page_size":10,"vertical":false,"correct_gn":false,"fuzzy_retroflex":false}}""")
                |> run |> ignore
                false
            with Ipc.ServiceRejectedException _ -> true
        check rejected "server accepted invalid page size"
        check (run (client.Read()) = (expected, false)) "failed save changed settings"
        verify replay expected
        let initial = run (client.ReadPhrases())
        check (initial.Source = "" && not initial.Recovered) "new profile is not empty"
        let saved = run (client.SavePhrases(initial.Revision, phrase + "\n" + phrase))
        check (saved.Source = phrase) "duplicate phrase"
        let verifyRejected revision source =
            try
                client.SavePhrases(revision, source) |> run |> ignore
                failwith "invalid or stale phrase write succeeded"
            with Ipc.ServiceRejectedException _ -> ()
        verifyRejected initial.Revision "grv=1,stale"
        verifyRejected saved.Revision (phrase + "\ngrV=2,error")
        let first = (replay "grv").GetProperty("candidates").[0]
        check (first.GetProperty("text").GetString() = "刻字，Graver") "custom rank was not applied"
        execute vm.LoadCommand
        vm.FullWidth <- true
        saveSettings { expected with full_width = true }
        replay "" |> ignore
        for ch in ' ' .. '~' do
            let full = if ch = ' ' then '\u3000' else char (int ch + 0xFEE0)
            press (printable ch) |> committed (string full) 0
        vm.FullWidth <- false
        vm.AutoPairPunctuation <- true
        saveSettings { expected with auto_pair_punctuation = true }
        replay "(" |> committed "（）" 1
        vm.ChinesePunctuation <- false
        check (not vm.CanPair) "pairing must not intercept plain ASCII"
        saveSettings { wide with full_width = false }
        replay "." |> passed
        replay "(" |> passed
        vm.FullWidth <- true
        check vm.CanPair "full-width pairing should be available"
        saveSettings wide
        vm.FullWidth <- false
        vm.ChinesePunctuation <- true
        vm.AutoPairPunctuation <- false
        vm.SizeIndex <- 2)
    execute vm.SaveCommand
    check (vm.CanStart && not vm.CanSave && vm.Vertical && defaultModes()) "disconnect locked out recovery or discarded edits"
    withService (fun replay press ->
        execute vm.StartCommand
        check (vm.Ready && not vm.CanStart && vm.Vertical && vm.SizeIndex = 2 && defaultModes() && vm.CanSave) "reconnect overwrote draft"
        printfn "Regression GRV-010: disconnect and reconnect with draft passed"
        check (run (client.Read()) = (wide, false)) "settings lost on restart"
        execute vm.LoadCommand
        check (vm.Ready && not vm.CanSave && not vm.ChinesePunctuation && vm.FullWidth && vm.AutoPairPunctuation) "mode reload"
        replay "7" |> committed "７" 0
        vm.FullWidth <- false
        saveSettings { wide with full_width = false }
        verify replay expected
        vm.FullWidth <- true
        saveSettings wide
        execute vm.ResetCommand
        check (vm.Ready && not vm.CanSave && defaultModes() && run (client.Read()) = (Ipc.defaults, false)) "reset acknowledgement"
        verify replay Ipc.defaults
        verifyPunctuation replay press
        let loaded = run (client.ReadPhrases())
        check (loaded.Source = phrase) "restart or settings reset changed phrases"
        check ((replay "grv").GetProperty("candidates").[0].GetProperty("text").GetString() = "刻字，Graver") "phrase lost after restart"
        run (client.SavePhrases(loaded.Revision, "")) |> ignore)
    withService (fun replay press ->
        check (run (client.Read()) = (Ipc.defaults, false)) "reset settings lost on restart"
        checkKeySettings replay press
        checkFuzzySettings replay press)
    let learning = { Ipc.defaults with learn = true }
    let winner (replay: string -> JsonElement) =
        (replay "shi").GetProperty("candidates").[0].GetProperty("text").GetString()
    withService (fun replay press ->
        checkRestoredGroups replay press
        verify replay Ipc.defaults
        check ((run (client.ReadPhrases())).Source = "") "deleted phrase reappeared"
        checkShuangpin replay press)
    withService checkShuangpinRestart
    File.WriteAllText(schemePath, "{")
    withService (fun replay press ->
        checkShuangpinRecovery replay press
        run (client.Save learning) |> ignore
        for code, expected in ["https://example.org/a?b=1", "https://example.org/a?b=1"; "a@b.cn", "a@b.cn"; "xiaoCase", "小Case"; "iPhone", "iPhone"] do
            let page = replay code
            check (page.GetProperty("preedit").GetString() = code) $"lost raw input: {code}"
            press (key "space") |> committed expected 0
        let longCode = String.replicate 24 "nihao"
        replay longCode |> ignore
        for _ in 1..60 do press (key "left") |> ignore
        press (printable 'x') |> ignore
        press (key "left") |> ignore
        check ((press (key "delete")).GetProperty("preedit").GetString() = longCode) "long input reordered"
        press (key "space") |> committed (String.replicate 24 "你好") 0
        check (run (client.LearningCount()) = 0) "address, mixed case or generated sentence learned"
        printfn "Address, mixed-case and 120-key editing replay passed"
        let initial = run (client.ReadPhrases())
        let custom = run (client.SavePhrases(initial.Revision, phrase))
        replay "grv" |> ignore
        check ((press (key "space")).GetProperty("commit").GetString() = "刻字，Graver") "custom commit"
        run (client.SavePhrases(custom.Revision, "")) |> ignore
        replay "nihao" |> ignore
        check ((press (digit 2)).GetProperty("preedit").GetString() = "你hao") "segment"
        press (key "space") |> ignore
        replay "nihao" |> ignore
        press (key "escape") |> ignore
        replay "nihao" |> ignore
        check ((press (key "enter")).GetProperty("commit").GetString() = "nihao") "literal commit"
        check (run (client.LearningCount()) = 0) "learned custom, segmented, cancelled or literal input"
        let completion = replay "shuruf"
        check (completion.GetProperty("candidates").[0].GetProperty("text").GetString() = "输入法") "multi-syllable prefix"
        check ((press (key "space")).GetProperty("commit").GetString() = "输入法") "completion not committed"
        check (run (client.LearningCount()) = 0) "prefix completion treated as exact input"
        replay "shi" |> ignore
        press (key "page_down") |> ignore
        press (key "down") |> ignore
        check (run (client.LearningCount()) = 0) "previewing and paging must not count as selection"
        check (winner replay = "是") "unexpected baseline"
        check ((press (digit 2)).GetProperty("commit").GetString() = "时") "unexpected selection"
        check (winner replay = "时") "selected word not promoted"
        check ((press (key "space")).GetProperty("commit").GetString() = "时") "second explicit selection"
        replay "shi" |> ignore
        check ((press (digit 2)).GetProperty("commit").GetString() = "是") "base candidate missing"
        check (winner replay = "时") "frequency should outrank recency"
        run (client.Save Ipc.defaults) |> ignore
        press (digit 3) |> ignore
        check (winner replay = "是") "learning switch should also disable ranking"
        run (client.Save learning) |> ignore
        check (run (client.LearningCount()) = 2) "distinct learning count")
    withService (fun replay press ->
        check (not (run (client.ReadShuangpin())).Recovered) "repaired scheme failed on restart"
        check (winner replay = "时") "learned rank not retained"
        run (client.Save { learning with fixed_first = true }) |> ignore
        check (winner replay = "是") "fixed first was displaced"
        check ((press (digit 2)).GetProperty("commit").GetString() = "时") "learned alternative missing"
        check (winner replay = "是") "repeated selection displaced a fixed winner"
        run (client.Save learning) |> ignore
        check (run (client.ClearLearning()) = 0) "clear acknowledgement"
        check (winner replay = "是") "clear did not restore base order")
    let mutable originalShi = [||]
    withService (fun replay press ->
        check (winner replay = "是" && run (client.LearningCount()) = 0) "cleared score returned"
        execute vm.LoadCommand
        originalShi <- checkUndo replay press
        vm.FixedFirst <- true
        saveSettings { learning with fixed_first = true }
        checkPins replay originalShi
        checkTraditional replay press originalShi[1])
    withService (fun replay _ -> checkPinRestart replay originalShi)
    File.WriteAllText(Path.Combine(folder.FullName, "Graver", "pinned-v1.json"), "{")
    withServiceThen folder 3001 ignore (fun replay press ->
        checkPinRecovery replay press originalShi
        let previous = run (client.SavePhrases((run (client.ReadPhrases())).Revision, phrase))
        run (client.SavePhrases(previous.Revision, "grv=1,新版")) |> ignore
        run (client.Save { learning with page_size = 7 }) |> ignore
        run (client.Save Ipc.defaults) |> ignore)
    // The previous backup opted in, but the user subsequently opted out.
    File.WriteAllText(Path.Combine(folder.FullName, "Graver", "settings-v1.json"), "{")
    File.WriteAllText(Path.Combine(folder.FullName, "Graver", "phrases-v1.txt"), "bad line")
    withService (fun replay press ->
        let pins = run (client.ReadPinned())
        check (not pins.Recovered && pins.Entries.Length = 0) "removed pins returned on restart"
        checkRank replay originalShi
        let restored, recovered = run (client.Read())
        check (recovered && restored.page_size = 7) "valid settings backup not recovered"
        check (not restored.learn) "recovery silently restored obsolete learning consent"
        let phrases = run (client.ReadPhrases())
        check (phrases.Recovered && phrases.Source = phrase) "valid phrase backup not recovered"
        replay "grv" |> ignore
        check ((press (digit 1)).GetProperty("commit").GetString() = "刻字，Graver") "recovered phrase unavailable"
        replay "shi" |> ignore
        press (digit 2) |> ignore
        check (run (client.LearningCount()) = 0) "recovered settings recorded personal data")
    Offline.runAll()
    printfn "Settings, phrases, learning, input, restart and reset passed"
finally
    folder.Delete(true)
