namespace Graver.UI

module Ipc =

    open System
    open System.Buffers.Binary
    open System.IO
    open System.IO.Pipes
    open System.Security.Principal
    open System.Text
    open System.Text.Json
    open System.Threading

    // The service assigns the pipe to the user SID. On Windows the .NET
    // CurrentUserOnly check compares the default token owner, which can be a group.
    let requireUserOwner (owner: IdentityReference) =
        use identity = WindowsIdentity.GetCurrent()
        let user = identity.User
        if isNull user || not (user.Equals(owner)) then
            raise (UnauthorizedAccessException("The pipe owner must be the current user."))

    let connectPipe (name: string) (timeoutMs: int) (token: CancellationToken) = task {
        let pipe = new NamedPipeClientStream(".", name, PipeDirection.InOut, PipeOptions.Asynchronous,
                                             TokenImpersonationLevel.Anonymous)
        try
            do! pipe.ConnectAsync(timeoutMs, token)
            requireUserOwner (pipe.GetAccessControl().GetOwner(typeof<SecurityIdentifier>))
            return pipe
        with ex ->
            pipe.Dispose()
            return raise ex
    }

#if DEBUG
    // Give the F# test servers the same owner and single-user DACL as the service.
    let createTestServer (name: string) =
        use identity = WindowsIdentity.GetCurrent()
        let user = identity.User
        let security = PipeSecurity()
        security.SetOwner(user)
        security.SetAccessRuleProtection(true, false)
        let allow = Security.AccessControl.AccessControlType.Allow
        security.AddAccessRule(PipeAccessRule(user, PipeAccessRights.FullControl, allow))
        NamedPipeServerStreamAcl.Create(name, PipeDirection.InOut, 1, PipeTransmissionMode.Byte,
                                        PipeOptions.Asynchronous, 0, 0, security)
#endif

    let pipeName () =
        use identity = WindowsIdentity.GetCurrent()
        $"Graver.{identity.User.Value}"

    type FuzzyPairs =
        { z_zh: bool; c_ch: bool; s_sh: bool
          l_n: bool; f_h: bool; r_l: bool
          an_ang: bool; en_eng: bool; in_ing: bool
          ian_iang: bool; uan_uang: bool }

    type Settings =
        { page_size: int
          vertical: bool
          correct_gn: bool
          fuzzy_retroflex: bool
          learn: bool
          fixed_first: bool
          chinese_punctuation: bool
          full_width: bool
          auto_pair_punctuation: bool
          page_pgup_pgdn: bool
          page_minus_equal: bool
          page_comma_period: bool
          page_brackets: bool
          page_tab: bool
          bracket_select: bool
          second_third_semicolon_quote: bool
          fuzzy: FuzzyPairs }

    let defaults =
        { page_size = 5; vertical = false; correct_gn = false; fuzzy_retroflex = false
          learn = false; fixed_first = false
          chinese_punctuation = true; full_width = false; auto_pair_punctuation = false
          page_pgup_pgdn = true; page_minus_equal = true; page_comma_period = false
          page_brackets = false; page_tab = false; bracket_select = true; second_third_semicolon_quote = false
          fuzzy = { z_zh = false; c_ch = false; s_sh = false; l_n = false; f_h = false; r_l = false
                    an_ang = false; en_eng = false; in_ing = false; ian_iang = false; uan_uang = false } }

    type Phrases = { Source: string; Revision: uint64; Recovered: bool }

    exception ServiceRejectedException of string

    [<Literal>]
    let BracketConflict = "方括号不能同时用于翻页和以词定字。"

    let private errorText (message: string) =
        match message.Split(':') with
        | [| BracketConflict |] -> BracketConflict
        | [| "phrases"; "line"; "0" |] -> "短语文件过大，最多 128 KiB。"
        | [| "phrases"; "line"; line |] ->
            match Int32.TryParse(line) with
            | true, n -> $"第 {n} 行格式错误，或同一编码的位置或内容冲突。"
            | _ -> "短语格式错误。"
        | [| "phrases"; "conflict" |] -> "短语已被其他窗口修改。请先导出草稿，再重新读取。"
        | [| "learning"; "storage" |] -> "词频文件损坏或无法写入。请检查本地文件和权限。"
        | _ -> "服务拒绝了请求，请检查配置和写入权限。"

    type Client(pipeName: string) =
        member _.Exchange(request: string, ?timeoutMs: int) = task {
            let budget = defaultArg timeoutMs 1800
            use timeout = new CancellationTokenSource(budget)
            let token = timeout.Token
            use! pipe = connectPipe pipeName (min 1000 budget) token
            let payload = Encoding.UTF8.GetBytes(request)
            if payload.Length = 0 || payload.Length > 1048576 then raise (InvalidDataException())
            let header = Array.zeroCreate<byte> 4
            BinaryPrimitives.WriteInt32LittleEndian(Span header, payload.Length)
            do! pipe.WriteAsync(ReadOnlyMemory header, token)
            do! pipe.WriteAsync(ReadOnlyMemory payload, token)
            do! pipe.ReadExactlyAsync(Memory header, token)
            let length = BinaryPrimitives.ReadInt32LittleEndian(ReadOnlySpan header)
            if length <= 0 || length > 1048576 then raise (InvalidDataException())
            let body = Array.zeroCreate<byte> length
            do! pipe.ReadExactlyAsync(Memory body, token)
            use document = JsonDocument.Parse(ReadOnlyMemory<byte> body)
            let root = document.RootElement
            if root.GetProperty("v").GetInt32() <> 1 || root.GetProperty("id").GetInt64() <> 1L then
                raise (InvalidDataException())
            if root.GetProperty("op").GetString() = "error" then
                raise (ServiceRejectedException(errorText (root.GetProperty("message").GetString())))
            return root.Clone()
        }

        member this.Ping(?timeoutMs: int) = task {
            let! root = this.Exchange("""{"v":1,"id":1,"op":"ping"}""", ?timeoutMs = timeoutMs)
            if root.GetProperty("op").GetString() <> "pong" then raise (InvalidDataException())
        }

        member private this.Settings(request: string) = task {
            let! root = this.Exchange request
            if root.GetProperty("op").GetString() <> "settings" then raise (InvalidDataException())
            let data = root.GetProperty("settings")
            let boolOr (source: JsonElement) (name: string) fallback =
                match source.TryGetProperty(name) with
                | true, field -> field.GetBoolean()
                | false, _ -> fallback
            let optionalBool = boolOr data
            let fuzzy =
                match data.TryGetProperty("fuzzy") with
                | false, _ -> defaults.fuzzy
                | true, pairs ->
                    let pair name = boolOr pairs name false
                    { z_zh = pair "z_zh"; c_ch = pair "c_ch"; s_sh = pair "s_sh"
                      l_n = pair "l_n"; f_h = pair "f_h"; r_l = pair "r_l"
                      an_ang = pair "an_ang"; en_eng = pair "en_eng"; in_ing = pair "in_ing"
                      ian_iang = pair "ian_iang"; uan_uang = pair "uan_uang" }
            let value =
                { page_size = data.GetProperty("page_size").GetInt32()
                  vertical = data.GetProperty("vertical").GetBoolean()
                  correct_gn = data.GetProperty("correct_gn").GetBoolean()
                  fuzzy_retroflex = data.GetProperty("fuzzy_retroflex").GetBoolean()
                  learn = data.GetProperty("learn").GetBoolean()
                  fixed_first = data.GetProperty("fixed_first").GetBoolean()
                  chinese_punctuation = optionalBool "chinese_punctuation" defaults.chinese_punctuation
                  full_width = optionalBool "full_width" defaults.full_width
                  auto_pair_punctuation = optionalBool "auto_pair_punctuation" defaults.auto_pair_punctuation
                  page_pgup_pgdn = optionalBool "page_pgup_pgdn" defaults.page_pgup_pgdn
                  page_minus_equal = optionalBool "page_minus_equal" defaults.page_minus_equal
                  page_comma_period = optionalBool "page_comma_period" defaults.page_comma_period
                  page_brackets = optionalBool "page_brackets" defaults.page_brackets
                  page_tab = optionalBool "page_tab" defaults.page_tab
                  bracket_select = optionalBool "bracket_select" defaults.bracket_select
                  second_third_semicolon_quote = optionalBool "second_third_semicolon_quote" defaults.second_third_semicolon_quote
                  fuzzy = fuzzy }
            if value.page_size < 3 || value.page_size > 9 then raise (InvalidDataException())
            return value, root.GetProperty("recovered").GetBoolean()
        }

        member this.Read() = this.Settings("""{"v":1,"id":1,"op":"get_settings"}""")
        member this.Reset() = this.Settings("""{"v":1,"id":1,"op":"reset_settings"}""")
        member private this.Learning(request: string) = task {
            let! root = this.Exchange request
            if root.GetProperty("op").GetString() <> "learning" then raise (InvalidDataException())
            return root.GetProperty("count").GetInt32()
        }
        member this.LearningCount() = this.Learning("""{"v":1,"id":1,"op":"learning_count"}""")
        member this.ClearLearning() = this.Learning("""{"v":1,"id":1,"op":"clear_learning"}""")
        member this.Save(value: Settings) =
            if value.page_size < 3 || value.page_size > 9 then invalidArg "value" "每页候选词数应为 3 到 9。"
            this.Settings("""{"v":1,"id":1,"op":"save_settings","settings":""" + JsonSerializer.Serialize(value) + "}")

        member private this.Phrases(request: string) = task {
            let! root = this.Exchange request
            if root.GetProperty("op").GetString() <> "phrases" then raise (InvalidDataException())
            let source = root.GetProperty("source").GetString()
            if isNull source || Encoding.UTF8.GetByteCount(source) > 131072 then raise (InvalidDataException())
            return { Source = source
                     Revision = root.GetProperty("revision").GetUInt64()
                     Recovered = root.GetProperty("recovered").GetBoolean() }
        }

        member this.ReadPhrases() = this.Phrases("""{"v":1,"id":1,"op":"get_phrases"}""")
        member this.SavePhrases(revision: uint64, source: string) =
            if Encoding.UTF8.GetByteCount(source) > 131072 then
                raise (ServiceRejectedException(errorText "phrases:line:0"))
            this.Phrases(JsonSerializer.Serialize({| op = "save_phrases"; v = 1; id = 1; revision = revision; source = source |}))
