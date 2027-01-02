using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using Avalonia.Threading;
using AvaloniaEdit;
using AvaloniaEdit.CodeCompletion;
using AvaloniaEdit.Document;
using AvaloniaEdit.Rendering;
using AvaloniaEdit.TextMate;
using Droping.Core;

namespace Droping;

/// <summary>一个块对应一个视图。Editor 为空表示该块不能放光标。</summary>
public abstract class BlockView : Border
{
    public Block Block { get; }
    public DocumentView Owner { get; }
    public TextEditor? Editor { get; protected set; }

    protected BlockView(DocumentView owner, Block block)
    {
        Owner = owner;
        Block = block;
    }

    public virtual void Focus(int caret)
    {
        if (Editor == null) return;
        Editor.TextArea.Focus();
        Editor.CaretOffset = Math.Clamp(caret < 0 ? Editor.Document.TextLength : caret, 0, Editor.Document.TextLength);
        this.BringIntoView();
    }

    protected TextEditor CreateEditor(string text, FontFamily font, double size, bool wrap)
    {
        var editor = new TextEditor
        {
            FontFamily = font, FontSize = size, Foreground = Design.Label, Background = Brushes.Transparent,
            WordWrap = wrap, ShowLineNumbers = false,
            VerticalScrollBarVisibility = ScrollBarVisibility.Disabled,
            HorizontalScrollBarVisibility = wrap ? ScrollBarVisibility.Disabled : ScrollBarVisibility.Auto,
            Document = new TextDocument(text)
        };
        editor.Options.EnableHyperlinks = false;
        editor.Options.EnableEmailHyperlinks = false;
        editor.Options.AllowScrollBelowDocument = false;
        editor.Options.ConvertTabsToSpaces = true;
        editor.Options.IndentationSize = 4;
        // 撤销由整篇文档统一管理
        editor.Document.UndoStack.SizeLimit = 0;
        editor.TextArea.GotFocus += (_, _) => Owner.Current = this;
        return editor;
    }

    protected bool CaretOnEdgeLine(bool first)
    {
        var area = Editor!.TextArea;
        var line = Editor.Document.GetLineByNumber(area.Caret.Line);
        if (first ? line.LineNumber != 1 : line.LineNumber != Editor.Document.LineCount) return false;
        var visual = area.TextView.GetOrConstructVisualLine(line);
        var row = visual.GetTextLine(area.Caret.VisualColumn);
        return ReferenceEquals(row, first ? visual.TextLines[0] : visual.TextLines[visual.TextLines.Count - 1]);
    }
}

/// <summary>段落、标题、列表、引用、待办。编辑器里只有纯文字，样式另存。</summary>
public class TextBlockView : BlockView
{
    static readonly double[] Sizes = { 32, 26, 21, 18, 16, 15 };
    int _noExtendAt = -1;

    public TextBlockView(DocumentView owner, Block block, int number) : base(owner, block)
    {
        bool heading = block.Kind == BlockKind.Heading;
        double size = heading ? Sizes[block.Level - 1] : 16;
        Editor = CreateEditor(block.Text, Design.Ui, size, wrap: true);
        if (heading) Editor.FontWeight = FontWeight.SemiBold;
        if (block.Kind == BlockKind.Quote) Editor.Foreground = Design.Secondary;
        Editor.TextArea.TextView.LineTransformers.Add(new SpanColorizer(block));

        Editor.Document.Changed += OnChanged;
        Editor.TextArea.TextEntered += OnTextEntered;
        Editor.TextArea.AddHandler(KeyDownEvent, OnKey, RoutingStrategies.Tunnel);

        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("Auto,*") };
        Control? marker = block.Kind switch
        {
            BlockKind.Bullet => Marker(block.Indent % 2 == 0 ? "•" : "◦"),
            BlockKind.Ordered => Marker($"{number}."),
            BlockKind.Todo => CheckMark(),
            _ => null
        };
        if (marker != null) grid.Children.Add(marker);
        Grid.SetColumn(Editor, 1);
        grid.Children.Add(Editor);
        Child = grid;

        Margin = new Thickness(block.Indent * 24, heading ? 16 : block.IsList ? 2 : 6, 0, heading ? 4 : block.IsList ? 2 : 6);
        if (block.Kind == BlockKind.Quote)
        {
            BorderBrush = Design.Separator;
            BorderThickness = new Thickness(3, 0, 0, 0);
            Padding = new Thickness(16, 0, 0, 0);
        }
    }

    static Control Marker(string text) => new TextBlock
    {
        Text = text, Foreground = Design.Secondary, FontSize = 16, MinWidth = 24,
        VerticalAlignment = VerticalAlignment.Top
    };

    Control CheckMark()
    {
        var box = new CheckBox { IsChecked = Block.Checked, MinWidth = 32, MinHeight = 22, Padding = new Thickness(0), VerticalAlignment = VerticalAlignment.Top };
        box.IsCheckedChanged += (_, _) =>
        {
            Block.Checked = box.IsChecked == true;
            Owner.NotifyChanged();
        };
        return box;
    }

    void OnChanged(object? sender, DocumentChangeEventArgs e)
    {
        bool extend = e.Offset != _noExtendAt;
        Block.Spans = Inline.ApplyEdit(Block.Spans, e.Offset, e.RemovalLength, e.InsertionLength, extend);
        _noExtendAt = -1;
        Block.Text = Editor!.Document.Text;
        Owner.NotifyChanged();
    }

    void OnTextEntered(object? sender, TextInputEventArgs e)
    {
        var doc = Editor!.Document;
        int caret = Editor.CaretOffset;

        if (Block.Kind == BlockKind.Paragraph && e.Text == " "
            && MarkdownFile.Shortcut(doc.GetText(0, caret)) is { } shortcut)
        {
            var next = shortcut.Block;
            next.Text = doc.Text[shortcut.Remove..];
            next.Spans = Inline.Slice(Block.Spans, shortcut.Remove, doc.TextLength);
            Owner.Replace(this, next, 0);
            return;
        }

        if (Inline.AutoFormat(doc.Text, caret) is not { } f) return;
        doc.Remove(f.Close, f.Marker);
        doc.Remove(f.Open, f.Marker);
        int length = f.Close - f.Open - f.Marker;
        Block.Spans = Inline.Toggle(Block.Spans, doc.TextLength, f.Open, length, f.Style);
        Editor.CaretOffset = f.Open + length;
        _noExtendAt = f.Open + length;
        Editor.TextArea.TextView.Redraw();
        Owner.NotifyChanged();
    }

    public void Format(Style style)
    {
        if (Editor!.SelectionLength == 0) return;
        Block.Spans = Inline.Toggle(Block.Spans, Editor.Document.TextLength, Editor.SelectionStart, Editor.SelectionLength, style);
        Editor.TextArea.TextView.Redraw();
        Owner.NotifyChanged();
    }

    void OnKey(object? sender, KeyEventArgs e)
    {
        var editor = Editor!;
        int caret = editor.CaretOffset;
        bool noSelection = editor.SelectionLength == 0;
        var mods = e.KeyModifiers;

        if (mods == KeyModifiers.Control && e.Key is Key.B or Key.I or Key.E)
        {
            Format(e.Key == Key.B ? Style.Bold : e.Key == Key.I ? Style.Italic : Style.Code);
            e.Handled = true;
        }
        else if (e.Key == Key.Enter && mods == KeyModifiers.None)
        {
            if (!noSelection) editor.Document.Remove(editor.SelectionStart, editor.SelectionLength);
            Owner.Split(this, editor.CaretOffset);
            e.Handled = true;
        }
        else if (e.Key == Key.Back && noSelection && caret == 0)
        {
            Owner.BackspaceAtStart(this);
            e.Handled = true;
        }
        else if (e.Key == Key.Tab && Block.IsList)
        {
            Owner.Indent(this, mods.HasFlag(KeyModifiers.Shift) ? -1 : 1);
            e.Handled = true;
        }
        else if (mods == KeyModifiers.None && e.Key == Key.Up && CaretOnEdgeLine(true)) e.Handled = Owner.Move(this, -1);
        else if (mods == KeyModifiers.None && e.Key == Key.Down && CaretOnEdgeLine(false)) e.Handled = Owner.Move(this, 1);
    }

    class SpanColorizer(Block block) : DocumentColorizingTransformer
    {
        protected override void ColorizeLine(DocumentLine line)
        {
            foreach (var span in block.Spans)
            {
                int from = Math.Max(span.Start, line.Offset), to = Math.Min(span.End, line.EndOffset);
                if (from >= to) continue;
                ChangeLinePart(from, to, e =>
                {
                    var face = e.TextRunProperties.Typeface;
                    var family = span.Style.HasFlag(Style.Code) ? Design.Mono : face.FontFamily;
                    e.TextRunProperties.SetTypeface(new Typeface(family,
                        span.Style.HasFlag(Style.Italic) ? FontStyle.Italic : face.Style,
                        span.Style.HasFlag(Style.Bold) ? FontWeight.Bold : face.Weight));
                    if (span.Style.HasFlag(Style.Code)) e.TextRunProperties.SetBackgroundBrush(Design.Hover);
                    if (span.Url != null) e.TextRunProperties.SetForegroundBrush(Design.Accent);
                    if (span.Style.HasFlag(Style.Strike)) e.TextRunProperties.SetTextDecorations(TextDecorations.Strikethrough);
                    else if (span.Url != null) e.TextRunProperties.SetTextDecorations(TextDecorations.Underline);
                });
            }
        }
    }
}

/// <summary>可视化代码框：语言下拉、行号、高亮、补全。不显示任何围栏符号。</summary>
public class CodeBlockView : BlockView
{
    public LanguagePicker Picker { get; } = new();
    public CompletionWindow? Popup { get; private set; }
    TextMate.Installation? _textMate;

    public CodeBlockView(DocumentView owner, Block block) : base(owner, block)
    {
        Editor = CreateEditor(block.Text, Design.Mono, 14, wrap: false);
        Editor.ShowLineNumbers = true;
        Editor.LineNumbersForeground = Design.Tertiary;
        Editor.Document.Changed += (_, _) =>
        {
            Block.Text = Editor.Document.Text;
            Owner.NotifyChanged();
        };
        Editor.TextArea.TextEntered += OnTextEntered;
        Editor.TextArea.AddHandler(KeyDownEvent, OnKey, RoutingStrategies.Tunnel);

        var language = Languages.Find(block.Language);
        Picker.Show(language);
        Apply(language);
        Picker.Picked += picked =>
        {
            Block.Language = picked.Id;
            Picker.Show(picked);
            Apply(picked);
            Owner.NotifyChanged();
            Dispatcher.UIThread.Post(() => Editor.TextArea.Focus());
        };

        var header = new DockPanel { Margin = new Thickness(8, 6, 8, 2) };
        DockPanel.SetDock(Picker, Avalonia.Controls.Dock.Right);
        header.Children.Add(Picker);
        header.Children.Add(new Panel());

        var panel = new StackPanel();
        panel.Children.Add(header);
        panel.Children.Add(new Border { Child = Editor, Padding = new Thickness(12, 0, 12, 12) });
        Child = panel;
        Background = Design.Fill;
        CornerRadius = new CornerRadius(10);
        Margin = new Thickness(0, 10);
    }

    void Apply(CodeLanguage language)
    {
        _textMate?.Dispose();
        _textMate = null;
        if (language.Scope != null)
        {
            _textMate = Editor!.InstallTextMate(Languages.Registry);
            _textMate.SetGrammar(language.Scope);
        }
        Editor!.TextArea.TextView.Redraw();
    }

    void OnKey(object? sender, KeyEventArgs e)
    {
        if (Popup != null) return;
        var editor = Editor!;
        if (e.Key == Key.Enter && e.KeyModifiers == KeyModifiers.Control)
        {
            Owner.InsertAfter(this, new Block(), 0);
            e.Handled = true;
        }
        else if (e.Key == Key.Back && editor.Document.TextLength == 0)
        {
            Owner.Replace(this, new Block(), 0);
            e.Handled = true;
        }
        else if (e.KeyModifiers == KeyModifiers.None && e.Key == Key.Up && CaretOnEdgeLine(true)) e.Handled = Owner.Move(this, -1);
        else if (e.KeyModifiers == KeyModifiers.None && e.Key == Key.Down && CaretOnEdgeLine(false)) e.Handled = Owner.Move(this, 1);
    }

    void OnTextEntered(object? sender, TextInputEventArgs e)
    {
        if (string.IsNullOrEmpty(e.Text) || !(char.IsLetterOrDigit(e.Text[0]) || e.Text[0] == '_'))
        {
            Popup?.Close();
            return;
        }
        if (Popup == null) ShowCompletion();
    }

    void ShowCompletion()
    {
        var editor = Editor!;
        var code = editor.Document.Text;
        int caret = editor.CaretOffset;
        var suggestions = Owner.Completion.Suggest(Block.Language, code, caret);
        if (suggestions.Count == 0) return;
        var prefix = CompletionEngine.PrefixAt(code, caret);

        Popup = new CompletionWindow(editor.TextArea) { StartOffset = caret - prefix.Length };
        for (int i = 0; i < suggestions.Count; i++)
            Popup.CompletionList.CompletionData.Add(new CompletionItem(suggestions[i], i));
        Popup.Closed += (_, _) => Popup = null;
        Popup.Show();
        Popup.CompletionList.SelectItem(prefix);
    }
}

/// <summary>分隔线、图片、表格，以及原样保留的内容。</summary>
public class StaticBlockView : BlockView
{
    public StaticBlockView(DocumentView owner, Block block) : base(owner, block)
    {
        Margin = new Thickness(0, 10);
        Child = block.Kind switch
        {
            BlockKind.Divider => new Border { Height = 1, Background = Design.Separator, Margin = new Thickness(0, 8) },
            BlockKind.Image => Picture(),
            BlockKind.Table => Table(),
            _ => new Border
            {
                Background = Design.Fill, CornerRadius = new CornerRadius(10), Padding = new Thickness(16, 10),
                Child = new TextBlock { Text = "这部分内容暂不支持编辑，保存时原样保留", Foreground = Design.Secondary, FontSize = 13 }
            }
        };
    }

    Control Picture()
    {
        try
        {
            var path = Path.Combine(Owner.BaseDirectory, Uri.UnescapeDataString(Block.Url));
            if (File.Exists(path))
                return new Image { Source = new Bitmap(path), MaxHeight = 480, Stretch = Stretch.Uniform, StretchDirection = StretchDirection.DownOnly, HorizontalAlignment = HorizontalAlignment.Left };
        }
        catch (Exception) { /* 图片损坏时显示占位文字 */ }
        return new TextBlock { Text = $"图片无法显示：{(Block.Text.Length > 0 ? Block.Text : Path.GetFileName(Block.Url))}", Foreground = Design.Secondary };
    }

    Control Table()
    {
        int columns = Block.Rows.Max(r => r.Count);
        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions(string.Join(",", Enumerable.Repeat("*", columns))) };
        for (int r = 0; r < Block.Rows.Count; r++)
        {
            grid.RowDefinitions.Add(new RowDefinition(GridLength.Auto));
            for (int c = 0; c < columns; c++)
            {
                var row = Block.Rows[r];
                while (row.Count < columns) row.Add("");
                int column = c;
                var (text, spans) = Inline.Parse(row[c]);
                var cell = new TextBox
                {
                    Text = text, BorderThickness = new Thickness(0), Background = Brushes.Transparent, CornerRadius = new CornerRadius(0),
                    FontWeight = r == 0 ? FontWeight.SemiBold : FontWeight.Normal, TextWrapping = TextWrapping.Wrap
                };
                // 没改过的单元格保留原有样式；改过的按纯文字保存
                cell.TextChanged += (_, _) =>
                {
                    var now = cell.Text ?? "";
                    if (now == text) return;
                    text = now;
                    row[column] = Inline.Serialize(now, new());
                    Owner.NotifyChanged();
                };
                var border = new Border { Child = cell, BorderBrush = Design.Separator, BorderThickness = new Thickness(0, 0, c < columns - 1 ? 1 : 0, r < Block.Rows.Count - 1 ? 1 : 0) };
                Grid.SetRow(border, r);
                Grid.SetColumn(border, c);
                grid.Children.Add(border);
            }
        }
        return new Border { Child = grid, BorderBrush = Design.Separator, BorderThickness = new Thickness(1), CornerRadius = new CornerRadius(8) };
    }
}
