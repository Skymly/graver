namespace Graver.UI

open System
open Avalonia

module Program =

    [<CompiledName "BuildAvaloniaApp">] 
    let buildAvaloniaApp () = 
        AppBuilder
            .Configure<App>()
            .UsePlatformDetect()
            .WithInterFont()
#if DEBUG
            .WithDeveloperTools()
#endif
            .LogToTrace(areas = Array.empty)

    [<EntryPoint; STAThread>]
    let main argv =
        if argv = [| "--start-service" |] then
            try
                LocalService.start().GetAwaiter().GetResult()
                0
            with _ -> 1
        else
            buildAvaloniaApp().StartWithClassicDesktopLifetime(argv)
