using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Platform.Storage;
using Droping.Core;

namespace Droping;

public class MainWindow : Window
{
    record Heading(BlockView View, string Title) { public override string ToString() => Title; }

    public DocumentView Document { get; }
    readonly ListBox _outline = new() { Background = Brushes.Transparent, FontSize = 13 };
    string? _path;
    string _saved = "";
    bool _closing;

    const string Welcome = "# 欢迎使用 Droping\n\n直接打字就行。输入 **加粗** 或 *斜体* 后，符号会立即变成样式。\n\n## 快捷输入\n\n- 行首输入 # 加空格得到标题，- 加空格得到列表\n- 输入三个反引号后回车得到代码框\n\n> Ctrl+B 加粗，Ctrl+I 斜体，Ctrl+Enter 跳出代码框\n\n```python\ndef load_users():\n    return []\n```\n";

    public MainWindow()
    {
        Width = 1120;
        Height = 780;
        FontFamily = Design.Ui;
        Background = Brushes.White;
        Document = new DocumentView(CompletionEngine.LoadFile(Path.Combine(AppContext.BaseDirectory, "languages.json")))
        {
            MaxWidth = 760, Margin = new Thickness(48, 24, 48, 160)
        };

        var toolbar = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 2, HorizontalAlignment = HorizontalAlignment.Center };
        void Tool(string label, Action action) => toolbar.Children.Add(Design.PlainButton(label, action));
        Tool("正文", () => Document.SetKind(BlockKind.Paragraph));
        Tool("标题 1", () => Document.SetKind(BlockKind.Heading, 1));
        Tool("标题 2", () => Document.SetKind(BlockKind.Heading, 2));
        Tool("列表", () => Document.SetKind(BlockKind.Bullet));
        Tool("编号", () => Document.SetKind(BlockKind.Ordered));
        Tool("待办", () => Document.SetKind(BlockKind.Todo));
        Tool("引用", () => Document.SetKind(BlockKind.Quote));
        Tool("代码框", () => Document.SetKind(BlockKind.Code));
        Tool("打开", () => Run(Open));
        Tool("保存", () => Run(Save));

        var bar = new Border
        {
            Child = toolbar, Padding = new Thickness(8), BorderBrush = Design.Separator, BorderThickness = new Thickness(0, 0, 0, 1)
        };
        var main = new DockPanel();
        DockPanel.SetDock(bar, Avalonia.Controls.Dock.Top);
        main.Children.Add(bar);
        main.Children.Add(new ScrollViewer { Content = Document });

        var title = new TextBlock { Text = "大纲", FontSize = 11, FontWeight = FontWeight.SemiBold, Foreground = Design.Secondary, Margin = new Thickness(12, 16, 0, 8) };
        var side = new DockPanel { Margin = new Thickness(8, 0) };
        DockPanel.SetDock(title, Avalonia.Controls.Dock.Top);
        side.Children.Add(title);
        side.Children.Add(_outline);
        _outline.SelectionChanged += (_, _) =>
        {
            if (_outline.SelectedItem is Heading h) h.View.Focus(0);
        };

        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("232,1,*") };
        grid.Children.Add(new Border { Background = Design.Sidebar, Child = side });
        var splitter = new GridSplitter { Background = Design.Separator, ResizeDirection = GridResizeDirection.Columns };
        Grid.SetColumn(splitter, 1);
        Grid.SetColumn(main, 2);
        grid.Children.Add(splitter);
        grid.Children.Add(main);
        Content = grid;

        Document.Changed += Refresh;
        Document.Load(Welcome);
        _saved = Document.Markdown;
        Refresh();
    }

    bool Dirty => Document.Markdown != _saved;

    void Refresh()
    {
        Title = $"{(_path == null ? "未命名" : Path.GetFileName(_path))}{(Dirty ? " — 已编辑" : "")}";
        var headings = Document.Views.Where(v => v.Block.Kind == BlockKind.Heading)
            .Select(v => new Heading(v, new string(' ', (v.Block.Level - 1) * 3) + v.Block.Text)).ToList();
        _outline.ItemsSource = headings;
    }

    async void Run(Func<System.Threading.Tasks.Task> action)
    {
        try { await action(); }
        catch (Exception ex) { Title = $"文件操作失败：{ex.Message}"; }
    }

    static FilePickerFileType[] Types => new[] { new FilePickerFileType("Markdown") { Patterns = new[] { "*.md", "*.markdown" } } };

    async System.Threading.Tasks.Task Open()
    {
        if (Dirty && !await Confirm("当前文档有未保存的修改", "打开其他文件会丢掉这些修改。", "丢弃并打开")) return;
        var files = await StorageProvider.OpenFilePickerAsync(new FilePickerOpenOptions { FileTypeFilter = Types });
        if (files.Count == 0 || files[0].TryGetLocalPath() is not { } path) return;
        var text = await File.ReadAllTextAsync(path);
        _path = path;
        Document.BaseDirectory = Path.GetDirectoryName(path) ?? "";
        Document.Load(text);
        _saved = Document.Markdown;
        Refresh();
    }

    async System.Threading.Tasks.Task Save()
    {
        var path = _path;
        if (path == null)
        {
            var file = await StorageProvider.SaveFilePickerAsync(new FilePickerSaveOptions { DefaultExtension = "md", FileTypeChoices = Types });
            path = file?.TryGetLocalPath();
            if (path == null) return;
        }
        var text = Document.Markdown;
        await File.WriteAllTextAsync(path, text);
        _path = path;
        _saved = text;
        Refresh();
    }

    async System.Threading.Tasks.Task<bool> Confirm(string heading, string detail, string action)
    {
        var dialog = new Window
        {
            Width = 340, SizeToContent = SizeToContent.Height, CanResize = false, Title = "",
            WindowStartupLocation = WindowStartupLocation.CenterOwner, Background = Brushes.White, FontFamily = Design.Ui
        };
        var panel = new StackPanel { Margin = new Thickness(24), Spacing = 8 };
        panel.Children.Add(new TextBlock { Text = heading, FontWeight = FontWeight.SemiBold, TextWrapping = TextWrapping.Wrap });
        panel.Children.Add(new TextBlock { Text = detail, Foreground = Design.Secondary, FontSize = 13, TextWrapping = TextWrapping.Wrap });
        var buttons = new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right, Spacing = 8, Margin = new Thickness(0, 12, 0, 0) };
        buttons.Children.Add(Design.PlainButton("取消", () => dialog.Close(false)));
        var confirm = Design.PlainButton(action, () => dialog.Close(true));
        confirm.Foreground = Brush.Parse("#FF3B30");
        buttons.Children.Add(confirm);
        panel.Children.Add(buttons);
        dialog.Content = panel;
        return await dialog.ShowDialog<bool>(this);
    }

    protected override async void OnClosing(WindowClosingEventArgs e)
    {
        base.OnClosing(e);
        if (_closing || !Dirty) return;
        e.Cancel = true;
        if (!await Confirm("要关闭而不保存吗？", "未保存的修改会丢失。", "不保存")) return;
        _closing = true;
        Close();
    }

    protected override void OnKeyDown(KeyEventArgs e)
    {
        base.OnKeyDown(e);
        if (e.KeyModifiers != KeyModifiers.Control || e.Key is not (Key.O or Key.S)) return;
        e.Handled = true;
        Run(e.Key == Key.O ? Open : Save);
    }
}
