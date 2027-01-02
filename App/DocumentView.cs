using System;
using System.Collections.Generic;
using System.Linq;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Threading;
using Droping.Core;

namespace Droping;

/// <summary>整篇文档：块的增删合并、光标移动和撤销。</summary>
public class DocumentView : StackPanel
{
    public CompletionEngine Completion { get; }
    public string BaseDirectory { get; set; } = "";
    public BlockView? Current { get; set; }
    public event Action? Changed;

    readonly List<Block> _blocks = new();
    readonly List<(string Markdown, int Block, int Caret)> _undo = new(), _redo = new();
    (string Markdown, int Block, int Caret) _last;
    readonly DispatcherTimer _commit = new() { Interval = TimeSpan.FromMilliseconds(600) };

    public IReadOnlyList<Block> Blocks => _blocks;
    public IEnumerable<BlockView> Views => Children.Cast<BlockView>();
    public string Markdown => MarkdownFile.Serialize(_blocks);

    public DocumentView(CompletionEngine completion)
    {
        Completion = completion;
        _commit.Tick += (_, _) => Commit();
        AddHandler(KeyDownEvent, OnKey, RoutingStrategies.Tunnel);
    }

    public void Load(string markdown)
    {
        _undo.Clear();
        _redo.Clear();
        Rebuild(markdown);
        _last = (Markdown, 0, 0);
        Changed?.Invoke();
    }

    void Rebuild(string markdown)
    {
        _blocks.Clear();
        _blocks.AddRange(MarkdownFile.Parse(markdown));
        // 结尾总留一个可以打字的段落
        if (!_blocks[^1].IsText) _blocks.Add(new Block());
        Children.Clear();
        Current = null;
        for (int i = 0; i < _blocks.Count; i++) Children.Add(Create(i));
    }

    BlockView Create(int index)
    {
        var block = _blocks[index];
        if (block.IsText)
        {
            int number = block.Number;
            for (int i = index - 1; i >= 0 && _blocks[i].IsList && _blocks[i].Indent >= block.Indent; i--)
                if (_blocks[i].Indent == block.Indent)
                {
                    if (_blocks[i].Kind != BlockKind.Ordered) break;
                    number++;
                }
            return new TextBlockView(this, block, number);
        }
        return block.Kind == BlockKind.Code ? new CodeBlockView(this, block) : new StaticBlockView(this, block);
    }

    public void NotifyChanged()
    {
        _redo.Clear();
        _commit.Stop();
        _commit.Start();
        Changed?.Invoke();
    }

    // ---- 撤销 ----
    (string, int, int) Snapshot() =>
        (Markdown, Current == null ? 0 : Math.Max(0, Children.IndexOf(Current)), Current?.Editor?.CaretOffset ?? 0);

    public void Commit()
    {
        _commit.Stop();
        var now = Snapshot();
        if (now.Item1 == _last.Markdown) { _last = now; return; }
        _undo.Add(_last);
        if (_undo.Count > 200) _undo.RemoveAt(0);
        _last = now;
    }

    public void Undo() => Step(_undo, _redo);
    public void Redo() => Step(_redo, _undo);

    void Step(List<(string Markdown, int Block, int Caret)> from, List<(string Markdown, int Block, int Caret)> to)
    {
        Commit();
        if (from.Count == 0) return;
        var target = from[^1];
        from.RemoveAt(from.Count - 1);
        to.Add(_last);
        _last = target;
        Rebuild(target.Markdown);
        FocusLater(Math.Min(target.Block, Children.Count - 1), target.Caret);
        Changed?.Invoke();
    }

    // ---- 块操作 ----
    void FocusLater(int index, int caret) => Dispatcher.UIThread.Post(() =>
    {
        if (index < 0 || index >= Children.Count) return;
        var view = (BlockView)Children[index];
        Current = view;
        view.Focus(caret);
    }, DispatcherPriority.Background);

    void Restructure(Action change, int focus, int caret)
    {
        Commit();
        var views = Views.ToList();
        change();
        Children.Clear();
        Current = null;
        for (int i = 0; i < _blocks.Count; i++)
        {
            // 未变化的块沿用原视图；有序列表要重新编号
            var old = views.FirstOrDefault(v => v.Block == _blocks[i] && _blocks[i].Kind != BlockKind.Ordered);
            Children.Add(old ?? Create(i));
        }
        NotifyChanged();
        FocusLater(focus, caret);
    }

    public void Replace(BlockView view, Block block, int caret)
    {
        int i = Children.IndexOf(view);
        Restructure(() =>
        {
            _blocks[i] = block;
            if (!block.IsText && i == _blocks.Count - 1) _blocks.Add(new Block());
        }, i, caret);
    }

    public void InsertAfter(BlockView view, Block block, int caret)
    {
        int i = Children.IndexOf(view);
        Restructure(() => _blocks.Insert(i + 1, block), i + 1, caret);
    }

    public void Split(TextBlockView view, int caret)
    {
        var b = view.Block;
        int i = Children.IndexOf(view);
        var text = view.Editor!.Document.Text;

        // 段落里输入 ``` 或 ```语言 再回车，变成代码框
        if (b.Kind == BlockKind.Paragraph && text.StartsWith("```") && caret == text.Length)
        {
            var language = text[3..].Trim();
            Replace(view, new Block { Kind = BlockKind.Code, Language = language.Length == 0 ? "" : Languages.Find(language).Id }, 0);
            return;
        }
        if (b.Kind == BlockKind.Paragraph && text is "---" or "***")
        {
            Restructure(() =>
            {
                _blocks[i] = new Block { Kind = BlockKind.Divider };
                _blocks.Insert(i + 1, new Block());
            }, i + 1, 0);
            return;
        }
        if ((b.IsList || b.Kind == BlockKind.Quote) && text.Length == 0)
        {
            Replace(view, new Block(), 0);
            return;
        }

        var next = new Block
        {
            Kind = b.IsList ? b.Kind : BlockKind.Paragraph,
            Indent = b.IsList ? b.Indent : 0,
            Text = text[caret..],
            Spans = Inline.Slice(b.Spans, caret, text.Length)
        };
        Restructure(() =>
        {
            _blocks[i] = Copy(b, text[..caret], Inline.Slice(b.Spans, 0, caret));
            _blocks.Insert(i + 1, next);
        }, i + 1, 0);
    }

    static Block Copy(Block b, string text, List<Span> spans) => new()
    {
        Kind = b.Kind, Level = b.Level, Indent = b.Indent, Number = b.Number, Checked = b.Checked, Text = text, Spans = spans
    };

    public void BackspaceAtStart(TextBlockView view)
    {
        var b = view.Block;
        int i = Children.IndexOf(view);
        if (b.Kind != BlockKind.Paragraph)
        {
            Replace(view, new Block { Text = b.Text, Spans = b.Spans }, 0);
            return;
        }
        if (i == 0) return;
        var previous = _blocks[i - 1];
        if (previous.IsText)
        {
            int join = previous.Text.Length;
            var merged = Copy(previous, previous.Text + b.Text, previous.Spans.Concat(Inline.Shift(b.Spans, join)).ToList());
            Restructure(() =>
            {
                _blocks[i - 1] = merged;
                _blocks.RemoveAt(i);
            }, i - 1, join);
        }
        else if (previous.Kind == BlockKind.Code)
        {
            if (b.Text.Length == 0 && i < _blocks.Count - 1) Restructure(() => _blocks.RemoveAt(i), i - 1, -1);
            else Move(view, -1);
        }
        else
        {
            // 前面是分隔线、图片或表格：删掉它
            Restructure(() => _blocks.RemoveAt(i - 1), i - 1, 0);
        }
    }

    public void Indent(TextBlockView view, int delta)
    {
        int i = Children.IndexOf(view), caret = view.Editor!.CaretOffset;
        var b = view.Block;
        int level = Math.Clamp(b.Indent + delta, 0, 6);
        if (level == b.Indent) return;
        var moved = Copy(b, b.Text, b.Spans);
        moved.Indent = level;
        Restructure(() => _blocks[i] = moved, i, caret);
    }

    public bool Move(BlockView view, int direction)
    {
        for (int i = Children.IndexOf(view) + direction; i >= 0 && i < Children.Count; i += direction)
        {
            var target = (BlockView)Children[i];
            if (target.Editor == null) continue;
            Current = target;
            target.Focus(direction > 0 ? 0 : -1);
            return true;
        }
        return false;
    }

    /// <summary>工具栏：改变当前块的类型。</summary>
    public void SetKind(BlockKind kind, int level = 1)
    {
        if (Current is not TextBlockView view) return;
        var b = view.Block;
        if (kind == BlockKind.Code)
        {
            Replace(view, new Block { Kind = BlockKind.Code, Text = b.Text }, -1);
            return;
        }
        var next = Copy(b, b.Text, b.Spans);
        next.Kind = kind;
        next.Level = level;
        next.Number = 1;
        Replace(view, next, view.Editor!.CaretOffset);
    }

    void OnKey(object? sender, KeyEventArgs e)
    {
        if (!e.KeyModifiers.HasFlag(KeyModifiers.Control)) return;
        bool shift = e.KeyModifiers.HasFlag(KeyModifiers.Shift);
        if (e.Key == Key.Z && !shift) Undo();
        else if (e.Key == Key.Y || (e.Key == Key.Z && shift)) Redo();
        else return;
        e.Handled = true;
    }
}
