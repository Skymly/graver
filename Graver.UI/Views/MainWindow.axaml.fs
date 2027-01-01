namespace Graver.UI.Views

open Avalonia
open Avalonia.Controls
open Avalonia.Markup.Xaml
open Graver.UI.ViewModels

type MainWindow () as this = 
    inherit Window ()

    do
        this.InitializeComponent()
        let sections = this.FindControl<TabControl>("Sections")
        sections.SelectionChanged.Add(fun _ ->
            match this.DataContext with
            | :? MainWindowViewModel as vm when sections.SelectedIndex = 1 && not vm.Phrases.Ready ->
                vm.Phrases.LoadCommand.Execute(null)
            | :? MainWindowViewModel as vm when sections.SelectedIndex = 2 && not vm.Shuangpin.Ready ->
                vm.Shuangpin.LoadCommand.Execute(null)
            | :? MainWindowViewModel as vm when sections.SelectedIndex = 3 && not vm.Pinned.Ready ->
                vm.Pinned.LoadCommand.Execute(null)
            | :? MainWindowViewModel as vm when sections.SelectedIndex = 4 && not vm.Dictionaries.Loaded ->
                vm.Dictionaries.LoadCommand.Execute(null)
            | _ -> ())
        this.FindControl<Button>("ImportPhrases").Click.Add(fun _ ->
            let vm = this.DataContext :?> MainWindowViewModel
            vm.Phrases.Import(this.StorageProvider) |> ignore)
        this.FindControl<Button>("ExportPhrases").Click.Add(fun _ ->
            let vm = this.DataContext :?> MainWindowViewModel
            vm.Phrases.Export(this.StorageProvider) |> ignore)
        this.FindControl<Button>("ImportDictionary").Click.Add(fun _ ->
            let vm = this.DataContext :?> MainWindowViewModel
            vm.Dictionaries.Import(this.StorageProvider) |> ignore)
        this.FindControl<Button>("ExportConfig").Click.Add(fun _ ->
            let vm = this.DataContext :?> MainWindowViewModel
            vm.Migration.Export(this.StorageProvider) |> ignore)
        this.FindControl<Button>("ImportConfig").Click.Add(fun _ ->
            let vm = this.DataContext :?> MainWindowViewModel
            vm.Migration.ChooseImport(this.StorageProvider) |> ignore)
        this.Opened.Add(fun _ ->
            match this.DataContext with
            | :? MainWindowViewModel as vm -> vm.LoadCommand.Execute(null)
            | _ -> ())

    member private this.InitializeComponent() =
        AvaloniaXamlLoader.Load(this)
