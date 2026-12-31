namespace Graver.UI

open System.Text.Json.Serialization

type PinnedEntry =
    { [<JsonPropertyName("code")>] Code: string
      [<JsonPropertyName("word")>] Word: string }

type LearnedEntry = { Word: string; Count: uint32 }

type DictionaryPack =
    { Name: string; Count: int; Enabled: bool }
    member this.State = if this.Enabled then "已启用" else "已停用"

module Ipc =

    open System
    open System.Buffers.Binary
    open System.Collections.Generic
    open System.IO
    open System.IO.Pipes
    open System.Security.Principal
    open System.Text
    open System.Text.Encodings.Web
    open System.Text.Json
    open System.Text.RegularExpressions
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

    let inputModes = [| "full_pinyin", "全拼"; "shuangpin", "双拼" |]
    let shuangpinPresets =
        [| "xiaohe", "小鹤双拼"; "ms2003", "微软双拼 2003"; "ziranma", "自然码"
           "sougou", "搜狗双拼"; "abc", "智能 ABC" |]
    let shuangpinSchemes = Array.append shuangpinPresets [| "custom", "自定义" |]
    let private schemeLimit = 16 * 1024
    let configLimit = 512 * 1024
    let dictionaryLimit = 256 * 1024
    let packLimit = 32

    // Pipe-only JSON: retain UTF-8 Chinese rather than expanding it to \uXXXX per character.
    let private pipeJson = JsonSerializerOptions(Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping)

    let validPackName (name: string) =
        not (String.IsNullOrEmpty(name)) && name.Length <= 48 &&
        (name.EnumerateRunes() |> Seq.forall (fun r ->
            Rune.IsLetter(r) || Rune.IsNumber(r) || r.Value = int '_' || r.Value = int '-'))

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
          traditional: bool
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
          fuzzy: FuzzyPairs
          input_mode: string
          shuangpin_scheme: string }

    let defaults =
        { page_size = 5; vertical = false; correct_gn = false; fuzzy_retroflex = false
          learn = false; fixed_first = false; traditional = false
          chinese_punctuation = true; full_width = false; auto_pair_punctuation = false
          page_pgup_pgdn = true; page_minus_equal = true; page_comma_period = false
          page_brackets = false; page_tab = false; bracket_select = true; second_third_semicolon_quote = false
          fuzzy = { z_zh = false; c_ch = false; s_sh = false; l_n = false; f_h = false; r_l = false
                    an_ang = false; en_eng = false; in_ing = false; ian_iang = false; uan_uang = false }
          input_mode = "full_pinyin"; shuangpin_scheme = "xiaohe" }

    type SourceDocument = { Source: string; Revision: uint64; Recovered: bool }
    type Pinned = { Entries: PinnedEntry array; Revision: uint64; Recovered: bool }

    let pinLimit = 1024
    let validPinCode code = not (isNull code) && Regex.IsMatch(code, @"\A[a-z][a-z;']{0,63}\z")
    let validPinWord word =
        not (String.IsNullOrWhiteSpace(word)) && word.Length <= 32 && not (Seq.exists Char.IsControl word)

    exception ServiceRejectedException of string

    [<Literal>]
    let BracketConflict = "方括号不能同时用于翻页和以词定字。"

    let schemeConflict = "双拼方案已被其他窗口修改。请先保留草稿，再重新读取。"

    let private schemeError (reason: string) =
        let line = Regex.Match(reason, @"\A第 ([1-9][0-9]{0,4}) 行：(格式错误|未知音素|非法键位|重复定义)\z")
        if line.Success then $"第 {line.Groups[1].Value} 行：{line.Groups[2].Value}。"
        else
            match reason.Split('：') with
            | [| "双拼方案不能超过 16 KiB" |] -> "双拼方案不能超过 16 KiB。"
            | [| "键位冲突"; _ |] -> "键位冲突：多个音节使用了同一组按键。请检查映射。"
            | [| ("缺少声母" | "缺少韵母" | "缺少零声母") as issue; _ |] -> $"{issue}映射，请对照预设补齐。"
            | _ -> "双拼方案校验失败，请检查格式和键位。"

    let private errorText (message: string) =
        match message.Split(':') with
        | [| BracketConflict |] -> BracketConflict
        | [| "phrases"; "line"; "0" |] -> "短语文件过大，最多 128 KiB。"
        | [| "phrases"; "line"; line |] ->
            match Int32.TryParse(line) with
            | true, n -> $"第 {n} 行格式错误，或同一编码的位置或内容冲突。"
            | _ -> "短语格式错误。"
        | [| "phrases"; "conflict" |] -> "短语已被其他窗口修改。请先导出草稿，再重新读取。"
        | [| "shuangpin"; "conflict" |] -> schemeConflict
        | [| "shuangpin"; "write" |] -> "无法写入双拼方案，请检查本地文件和权限。"
        | [| "shuangpin"; "invalid"; reason |] -> schemeError reason
        | [| "pinned"; "invalid" |] -> "固顶条目无效，请检查编码、词长和重复项。"
        | [| "pinned"; "conflict" |] -> "固顶候选已被其他窗口修改。请先保留草稿，再重新读取。"
        | [| "pinned"; "write" |] -> "无法写入固顶候选，请检查本地文件和权限。"
        | [| "learning"; "invalid" |] -> "学习词条无效，请重新读取。"
        | [| "learning"; "storage" |] -> "词频文件损坏或无法写入。请检查本地文件和权限。"
        | [| "config"; "invalid" |] -> "迁移包版本、格式或配置内容无效。请检查原文件。"
        | [| "config"; "write" |] -> "无法写入迁移配置，请检查本地文件和权限。"
        | [| "config"; "too_large" |] -> "迁移包不能超过 512 KiB。"
        | [| "dictionary"; "invalid" |] -> "词库格式或名称无效，或已达到容量上限。"
        | [| "dictionary"; "exists" |] -> "已安装同名词库，请更换名称。"
        | [| "dictionary"; "missing" |] -> "找不到该词库，请重新读取。"
        | [| "dictionary"; "write" |] -> "无法写入分类词库，请检查本地文件和权限。"
        | _ -> "服务拒绝了请求，请检查配置和写入权限。"

    let checkPackage (source: string) =
        if isNull source || Encoding.UTF8.GetByteCount(source) > configLimit then
            raise (ServiceRejectedException(errorText "config:too_large"))
        use document = JsonDocument.Parse(source)
        let root = document.RootElement
        let names = root.EnumerateObject() |> Seq.map (fun field -> field.Name) |> Seq.sort |> Seq.toList
        if names <> ["custom_shuangpin"; "phrases"; "pinned"; "schema_version"; "settings"] ||
           root.GetProperty("schema_version").GetInt32() <> 1 ||
           root.GetProperty("settings").ValueKind <> JsonValueKind.Object ||
           root.GetProperty("phrases").ValueKind <> JsonValueKind.String ||
           root.GetProperty("pinned").ValueKind <> JsonValueKind.Array ||
           root.GetProperty("custom_shuangpin").ValueKind <> JsonValueKind.String then
            raise (ServiceRejectedException(errorText "config:invalid"))
        root.GetProperty("settings").GetProperty("learn").GetBoolean()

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
            let choice (name: string) fallback options =
                match data.TryGetProperty(name) with
                | false, _ -> fallback
                | true, field ->
                    let id = field.GetString()
                    if not (options |> Array.exists (fun (key, _) -> key = id)) then raise (InvalidDataException())
                    id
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
                  traditional = optionalBool "traditional" defaults.traditional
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
                  fuzzy = fuzzy
                  input_mode = choice "input_mode" defaults.input_mode inputModes
                  shuangpin_scheme = choice "shuangpin_scheme" defaults.shuangpin_scheme shuangpinSchemes }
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

        member private this.Learned(request) = task {
            let! root = this.Exchange request
            let items = root.GetProperty("entries")
            if root.GetProperty("op").GetString() <> "learned" || items.GetArrayLength() > 4096 then
                raise (InvalidDataException())
            let seen = HashSet<string>()
            return
                [| for item in items.EnumerateArray() do
                       let word = item.GetProperty("word").GetString()
                       let count = item.GetProperty("count").GetUInt32()
                       if String.IsNullOrEmpty(word) || Encoding.UTF8.GetByteCount(word) > 48 ||
                          Seq.exists Char.IsControl word || count = 0u || not (seen.Add(word)) then
                           raise (InvalidDataException())
                       yield { Word = word; Count = count } |]
        }

        member this.ListLearning() = this.Learned("""{"v":1,"id":1,"op":"list_learning"}""")
        member this.DeleteLearning(word: string) =
            this.Learned(JsonSerializer.Serialize({| op = "delete_learning"; v = 1; id = 1; word = word |}))

        member private this.Config(request, importing) = task {
            let! root = this.Exchange(request, timeoutMs = 5000)
            if root.GetProperty("op").GetString() <> "config_package" then raise (InvalidDataException())
            let source = root.GetProperty("source").GetString()
            if checkPackage source && importing then raise (InvalidDataException())
            return source
        }

        member this.ExportConfig() = this.Config("""{"v":1,"id":1,"op":"export_config"}""", false)
        member this.ImportConfig(source: string) =
            if Encoding.UTF8.GetByteCount(source) > configLimit then
                raise (ServiceRejectedException(errorText "config:too_large"))
            let request = {| op = "import_config"; v = 1; id = 1; source = source |}
            this.Config(JsonSerializer.Serialize(request, pipeJson), true)

        member private this.Dictionaries(request) = task {
            let! root = this.Exchange(request, timeoutMs = 5000)
            let items = root.GetProperty("entries")
            if root.GetProperty("op").GetString() <> "dictionaries" || items.GetArrayLength() > packLimit then
                raise (InvalidDataException())
            let seen = HashSet<string>(StringComparer.OrdinalIgnoreCase)
            return
                [| for item in items.EnumerateArray() do
                       let name = item.GetProperty("name").GetString()
                       let count = item.GetProperty("count").GetInt32()
                       if not (validPackName name && seen.Add(name)) || count < 1 || count > dictionaryLimit / 4 then
                           raise (InvalidDataException())
                       yield { Name = name; Count = count; Enabled = item.GetProperty("enabled").GetBoolean() } |]
        }

        member this.ListDictionaries() = this.Dictionaries("""{"v":1,"id":1,"op":"list_dictionaries"}""")
        member this.InstallDictionary(name: string, source: string) =
            if Encoding.UTF8.GetByteCount(source) > dictionaryLimit then
                raise (ServiceRejectedException "词库文件不能超过 256 KiB。")
            let request = {| op = "install_dictionary"; v = 1; id = 1; name = name; source = source |}
            this.Dictionaries(JsonSerializer.Serialize(request, pipeJson))
        member this.EnableDictionary(name: string, enabled: bool) =
            this.Dictionaries(JsonSerializer.Serialize({| op = "enable_dictionary"; v = 1; id = 1; name = name; enabled = enabled |}))
        member this.DeleteDictionary(name: string) =
            this.Dictionaries(JsonSerializer.Serialize({| op = "delete_dictionary"; v = 1; id = 1; name = name |}))

        member private this.Pinned(request) = task {
            let! root = this.Exchange request
            let items = root.GetProperty("entries")
            if root.GetProperty("op").GetString() <> "pinned" || items.GetArrayLength() > pinLimit then
                raise (InvalidDataException())
            let seen = HashSet<PinnedEntry>()
            let entries =
                [| for item in items.EnumerateArray() do
                       let entry = { Code = item.GetProperty("code").GetString(); Word = item.GetProperty("word").GetString() }
                       if not (validPinCode entry.Code && validPinWord entry.Word && seen.Add(entry)) then
                           raise (InvalidDataException())
                       yield entry |]
            return { Entries = entries
                     Revision = root.GetProperty("revision").GetUInt64()
                     Recovered = root.GetProperty("recovered").GetBoolean() }
        }

        member this.ReadPinned() = this.Pinned("""{"v":1,"id":1,"op":"get_pinned"}""")
        member this.SavePinned(revision: uint64, entries: PinnedEntry array) =
            this.Pinned(JsonSerializer.Serialize({| op = "save_pinned"; v = 1; id = 1; revision = revision; entries = entries |}))

        member this.Save(value: Settings) =
            if value.page_size < 3 || value.page_size > 9 then invalidArg "value" "每页候选词数应为 3 到 9。"
            this.Settings("""{"v":1,"id":1,"op":"save_settings","settings":""" + JsonSerializer.Serialize(value) + "}")

        member private this.Document(op, maxBytes, request) = task {
            let! root = this.Exchange request
            if root.GetProperty("op").GetString() <> op then raise (InvalidDataException())
            let source = root.GetProperty("source").GetString()
            if isNull source || Encoding.UTF8.GetByteCount(source) > maxBytes then raise (InvalidDataException())
            return { Source = source
                     Revision = root.GetProperty("revision").GetUInt64()
                     Recovered = root.GetProperty("recovered").GetBoolean() }
        }

        member this.ReadPhrases() = this.Document("phrases", 131072, """{"v":1,"id":1,"op":"get_phrases"}""")
        member this.SavePhrases(revision: uint64, source: string) =
            if Encoding.UTF8.GetByteCount(source) > 131072 then
                raise (ServiceRejectedException(errorText "phrases:line:0"))
            this.Document("phrases", 131072, JsonSerializer.Serialize({| op = "save_phrases"; v = 1; id = 1; revision = revision; source = source |}))

        member this.ReadShuangpin(?scheme: string) =
            let request =
                match scheme with
                | None -> """{"v":1,"id":1,"op":"get_shuangpin"}"""
                | Some id -> JsonSerializer.Serialize({| op = "get_shuangpin"; v = 1; id = 1; scheme = id |})
            this.Document("shuangpin", schemeLimit, request)

        member this.SaveShuangpin(revision: uint64, source: string, ?validateOnly: bool) =
            if Encoding.UTF8.GetByteCount(source) > schemeLimit then
                raise (ServiceRejectedException(schemeError "双拼方案不能超过 16 KiB"))
            let request =
                {| op = "save_shuangpin"; v = 1; id = 1; revision = revision
                   source = source; validate_only = defaultArg validateOnly false |}
            this.Document("shuangpin", schemeLimit, JsonSerializer.Serialize(request))
