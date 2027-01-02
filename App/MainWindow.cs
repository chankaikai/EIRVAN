using System;
using System.Collections.Generic;
using System.IO;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Platform.Storage;
using Avalonia.Threading;
using AvaloniaEdit;
using AvaloniaEdit.CodeCompletion;
using AvaloniaEdit.TextMate;
using MdStudio.Core;
using TextMateSharp.Grammars;

namespace MdStudio;

public class MainWindow : Window
{
    record Heading(int Line, string Title) { public override string ToString() => Title; }

    readonly TextEditor _editor = new();
    readonly ListBox _outline = new();
    readonly DocumentModel _model = new();
    readonly CompletionEngine _completion =
        CompletionEngine.LoadFile(Path.Combine(AppContext.BaseDirectory, "languages.json"));
    readonly MarkerHider _hider;
    CompletionWindow? _popup;
    string? _path;

    const string Welcome = "# 欢迎使用 MdStudio\n\n直接输入 **Markdown**，离开这一行后标记会*自动隐藏*。\n\n- 支持 `行内代码`\n- Ctrl+O 打开，Ctrl+S 保存\n\n> 在下面的代码块里输入几个字母试试补全\n\n```python\ndef load_users():\n    return []\n\n\n```\n";

    public MainWindow()
    {
        Title = "MdStudio";
        Width = 1100;
        Height = 760;
        FontFamily = Palette.Ui;
        Background = Brushes.White;

        _editor.FontFamily = Palette.Ui;
        _editor.FontSize = 16;
        _editor.Foreground = Palette.Text;
        _editor.Background = Brushes.White;
        _editor.WordWrap = true;
        _editor.ShowLineNumbers = false;
        _editor.Padding = new Thickness(48, 32);
        _editor.Options.ConvertTabsToSpaces = true;
        _editor.Options.IndentationSize = 4;

        // TextMate 的 Markdown 语法自带代码块内嵌语言高亮
        var registry = new RegistryOptions(ThemeName.LightPlus);
        var textMate = _editor.InstallTextMate(registry);
        textMate.SetGrammar(registry.GetScopeByLanguageId(registry.GetLanguageByExtension(".md").Id));

        _hider = new MarkerHider(_model);
        var view = _editor.TextArea.TextView;
        view.LineTransformers.Add(new MarkdownColorizer(_model));
        view.ElementGenerators.Add(_hider);
        view.BackgroundRenderers.Add(new BlockBackground(_model));

        _editor.TextChanged += (_, _) => Refresh();
        _editor.TextArea.Caret.PositionChanged += (_, _) =>
        {
            if (_hider.CaretLine == _editor.TextArea.Caret.Line) return;
            _hider.CaretLine = _editor.TextArea.Caret.Line;
            view.Redraw();
        };
        _editor.TextArea.TextEntered += OnTextEntered;

        _outline.Background = Brushes.Transparent;
        _outline.SelectionChanged += (_, _) =>
        {
            if (_outline.SelectedItem is not Heading h) return;
            _editor.TextArea.Caret.Line = h.Line;
            _editor.TextArea.Caret.Column = 1;
            _editor.ScrollToLine(h.Line);
            _editor.TextArea.Focus();
        };

        var sidebar = new DockPanel { Margin = new Thickness(8) };
        var label = new TextBlock
        {
            Text = "大纲", FontSize = 12, FontWeight = FontWeight.SemiBold,
            Foreground = Palette.Secondary, Margin = new Thickness(12, 12, 0, 8)
        };
        DockPanel.SetDock(label, Avalonia.Controls.Dock.Top);
        sidebar.Children.Add(label);
        sidebar.Children.Add(_outline);

        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("230,1,*") };
        var side = new Border { Background = Palette.Sidebar, Child = sidebar };
        var splitter = new GridSplitter { Background = Palette.InlineBack, ResizeDirection = GridResizeDirection.Columns };
        Grid.SetColumn(splitter, 1);
        Grid.SetColumn(_editor, 2);
        grid.Children.Add(side);
        grid.Children.Add(splitter);
        grid.Children.Add(_editor);
        Content = grid;

        _editor.Text = Welcome;
        Refresh();
    }

    void Refresh()
    {
        _model.Update(_editor.Document);
        var headings = new List<Heading>();
        for (int i = 0; i < _model.Lines.Count; i++)
        {
            var info = _model.Lines[i];
            if (info.Kind != LineKind.Heading) continue;
            var text = _editor.Document.GetText(_editor.Document.GetLineByNumber(i + 1));
            headings.Add(new Heading(i + 1, new string(' ', (info.Level - 1) * 3) + text.Substring(info.Prefix)));
        }
        _outline.ItemsSource = headings;
        _editor.TextArea.TextView.Redraw();
    }

    void OnTextEntered(object? sender, TextInputEventArgs e)
    {
        if (string.IsNullOrEmpty(e.Text) || !(char.IsLetterOrDigit(e.Text[0]) || e.Text[0] == '_'))
        {
            _popup?.Close();
            return;
        }
        if (_popup != null) return;
        // 等文档和解析结果更新后再取候选
        Dispatcher.UIThread.Post(ShowCompletion);
    }

    void ShowCompletion()
    {
        if (_popup != null) return;
        var doc = _editor.Document;
        int caret = _editor.CaretOffset;
        var line = doc.GetLineByOffset(caret);
        var info = _model.At(line.LineNumber);
        if (info.Kind != LineKind.Code) return;

        // 只把当前代码块的内容交给补全
        int first = info.FenceLine + 2, last = line.LineNumber;
        while (last < _model.Lines.Count && _model.At(last + 1).Kind == LineKind.Code) last++;
        int start = doc.GetLineByNumber(first).Offset;
        var code = doc.GetText(start, doc.GetLineByNumber(last).EndOffset - start);

        var suggestions = _completion.Suggest(info.Language, code, caret - start);
        if (suggestions.Count == 0) return;

        _popup = new CompletionWindow(_editor.TextArea)
        {
            StartOffset = caret - CompletionEngine.PrefixAt(code, caret - start).Length
        };
        for (int i = 0; i < suggestions.Count; i++)
            _popup.CompletionList.CompletionData.Add(new CompletionItem(suggestions[i], i));
        _popup.Closed += (_, _) => _popup = null;
        _popup.Show();
        _popup.CompletionList.SelectItem(CompletionEngine.PrefixAt(code, caret - start));
    }

    protected override async void OnKeyDown(KeyEventArgs e)
    {
        base.OnKeyDown(e);
        if (!e.KeyModifiers.HasFlag(KeyModifiers.Control) || e.Key is not (Key.O or Key.S)) return;
        e.Handled = true;
        try
        {
            var types = new[] { new FilePickerFileType("Markdown") { Patterns = new[] { "*.md", "*.markdown" } } };
            if (e.Key == Key.O)
            {
                var files = await StorageProvider.OpenFilePickerAsync(new FilePickerOpenOptions { FileTypeFilter = types });
                if (files.Count == 0 || files[0].TryGetLocalPath() is not { } opened) return;
                _editor.Text = await File.ReadAllTextAsync(opened);
                _path = opened;
            }
            else
            {
                if (_path == null)
                {
                    var file = await StorageProvider.SaveFilePickerAsync(new FilePickerSaveOptions
                        { DefaultExtension = "md", FileTypeChoices = types });
                    _path = file?.TryGetLocalPath();
                    if (_path == null) return;
                }
                await File.WriteAllTextAsync(_path, _editor.Text);
            }
            Title = $"{Path.GetFileName(_path)} — MdStudio";
        }
        catch (Exception ex)
        {
            Title = $"文件操作失败：{ex.Message}";
        }
    }
}
