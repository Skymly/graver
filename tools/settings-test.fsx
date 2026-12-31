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
    check (run (probe.Read()) = (expected, false)) "legacy settings did not inherit punctuation defaults"
    run legacy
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
    printfn "Regression GRV-016: localized rejection passed"

let digit (n: int) = JsonSerializer.Serialize({| kind = "digit"; n = n |})
let key (kind: string) = JsonSerializer.Serialize({| kind = kind |})
let printable (ch: char) =
    if Char.IsAsciiDigit(ch) then digit (int ch - int '0')
    elif ch = ' ' then key "space"
    else JsonSerializer.Serialize({| kind = "char"; ch = ch |})

let withServiceThen afterExit test =
    let start = ProcessStartInfo(exe, $"--test-instance {id}", UseShellExecute = false)
    start.Environment["LOCALAPPDATA"] <- folder.FullName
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

let withService test = withServiceThen ignore test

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

let verify (replay: string -> JsonElement) (settings: Ipc.Settings) =
    let response = replay "shi"
    check (response.GetProperty("candidates").GetArrayLength() = settings.page_size) "candidate count"
    check (response.GetProperty("vertical").GetBoolean() = settings.vertical) "orientation"
    let contains code word =
        (replay code).GetProperty("candidates").EnumerateArray()
        |> Seq.exists (fun item -> item.GetProperty("text").GetString() = word)
    check (contains "gognping" "公平" = settings.correct_gn) "correction"
    check (contains "zongguo" "中国" = settings.fuzzy_retroflex) "retroflex"

try
    checkPipeOwner()
    checkStartup()
    checkReplies()
    withServiceThen checkExited (fun replay press ->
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
    let learning = { Ipc.defaults with learn = true }
    let winner (replay: string -> JsonElement) =
        (replay "shi").GetProperty("candidates").[0].GetProperty("text").GetString()
    withService (fun replay press ->
        check (run (client.Read()) = (Ipc.defaults, false)) "reset settings lost on restart"
        verify replay Ipc.defaults
        check ((run (client.ReadPhrases())).Source = "") "deleted phrase reappeared"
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
        check (winner replay = "时") "learned rank not retained"
        run (client.Save { learning with fixed_first = true }) |> ignore
        check (winner replay = "是") "fixed first was displaced"
        check ((press (digit 2)).GetProperty("commit").GetString() = "时") "learned alternative missing"
        check (winner replay = "是") "repeated selection displaced a fixed winner"
        run (client.Save learning) |> ignore
        check (run (client.ClearLearning()) = 0) "clear acknowledgement"
        check (winner replay = "是") "clear did not restore base order")
    withService (fun replay _ ->
        check (winner replay = "是" && run (client.LearningCount()) = 0) "cleared score returned"
        let previous = run (client.SavePhrases((run (client.ReadPhrases())).Revision, phrase))
        run (client.SavePhrases(previous.Revision, "grv=1,新版")) |> ignore
        run (client.Save { learning with page_size = 7 }) |> ignore
        run (client.Save Ipc.defaults) |> ignore)
    // The previous backup opted in, but the user subsequently opted out.
    File.WriteAllText(Path.Combine(folder.FullName, "Graver", "settings-v1.json"), "{")
    File.WriteAllText(Path.Combine(folder.FullName, "Graver", "phrases-v1.txt"), "bad line")
    withService (fun replay press ->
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
    printfn "Settings, phrases, learning, input, restart and reset passed"
finally
    folder.Delete(true)
