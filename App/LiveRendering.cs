using System.Collections.Generic;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using AvaloniaEdit.Document;
using AvaloniaEdit.Rendering;
using MdStudio.Core;

namespace MdStudio;

/// <summary>文档结构缓存，文本变化时重新解析。</summary>
public class DocumentModel
{
    public List<LineInfo> Lines { get; private set; } = new();

    public void Update(TextDocument doc)
    {
        var text = new List<string>(doc.LineCount);
        foreach (var l in doc.Lines) text.Add(doc.GetText(l));
        Lines = MarkdownParser.Parse(text);
    }

    public LineInfo At(int lineNumber) =>
        lineNumber >= 1 && lineNumber <= Lines.Count ? Lines[lineNumber - 1] : new LineInfo(LineKind.Text);
}

public static class Palette
{
    public static readonly IBrush Text = Brush.Parse("#1D1D1F");
    public static readonly IBrush Secondary = Brush.Parse("#86868B");
    public static readonly IBrush Accent = Brush.Parse("#007AFF");
    public static readonly IBrush Sidebar = Brush.Parse("#F5F5F7");
    public static readonly IBrush CodeBack = Brush.Parse("#F6F8FA");
    public static readonly IBrush InlineBack = Brush.Parse("#EEEEF0");
    public static readonly FontFamily Ui = new("Segoe UI Variable Text, Segoe UI, Microsoft YaHei UI");
    public static readonly FontFamily Mono = new("Cascadia Code, Consolas, Microsoft YaHei UI");
}

/// <summary>标题字号、引用颜色、行内样式。</summary>
public class MarkdownColorizer(DocumentModel model) : DocumentColorizingTransformer
{
    static readonly double[] Sizes = { 30, 25, 21, 18, 16, 15 };

    protected override void ColorizeLine(DocumentLine line)
    {
        if (line.Length == 0) return;
        var info = model.At(line.LineNumber);
        int start = line.Offset, end = line.EndOffset;

        if (info.Kind is LineKind.Code or LineKind.FenceOpen or LineKind.FenceClose)
        {
            ChangeLinePart(start, end, e =>
            {
                e.TextRunProperties.SetTypeface(new Typeface(Palette.Mono));
                e.TextRunProperties.SetFontRenderingEmSize(14);
                if (info.Kind != LineKind.Code) e.TextRunProperties.SetForegroundBrush(Palette.Secondary);
            });
            return;
        }

        if (info.Kind == LineKind.Heading)
            ChangeLinePart(start, end, e =>
            {
                e.TextRunProperties.SetTypeface(new Typeface(Palette.Ui, FontStyle.Normal, FontWeight.SemiBold));
                e.TextRunProperties.SetFontRenderingEmSize(Sizes[info.Level - 1]);
                e.TextRunProperties.SetForegroundBrush(Palette.Text);
            });
        else if (info.Kind == LineKind.Quote)
            ChangeLinePart(start, end, e => e.TextRunProperties.SetForegroundBrush(Palette.Secondary));

        var text = CurrentContext.Document.GetText(line);
        foreach (var span in MarkdownParser.Spans(text, info.Indent + info.Prefix))
            ChangeLinePart(start + span.Start, start + span.Start + span.Length, e =>
            {
                var face = e.TextRunProperties.Typeface;
                if (span.Kind == SpanKind.Bold)
                    e.TextRunProperties.SetTypeface(new Typeface(face.FontFamily, face.Style, FontWeight.Bold));
                else if (span.Kind == SpanKind.Italic)
                    e.TextRunProperties.SetTypeface(new Typeface(face.FontFamily, FontStyle.Italic, face.Weight));
                else
                {
                    e.TextRunProperties.SetTypeface(new Typeface(Palette.Mono));
                    e.TextRunProperties.SetBackgroundBrush(Palette.InlineBack);
                }
            });
    }
}

/// <summary>即打即看：光标不在这一行时隐藏标记符号，源文本保持不变。</summary>
public class MarkerHider(DocumentModel model) : VisualLineElementGenerator
{
    public int CaretLine { get; set; } = 1;

    IEnumerable<(int Offset, int Length, bool Bullet)> Markers(DocumentLine line)
    {
        if (line.LineNumber == CaretLine) yield break;
        var info = model.At(line.LineNumber);
        if (info.Kind is LineKind.Code or LineKind.FenceOpen or LineKind.FenceClose) yield break;

        if (info.Prefix > 0)
            yield return (line.Offset + info.Indent, info.Prefix, info.Kind == LineKind.Bullet);

        var text = CurrentContext.Document.GetText(line);
        foreach (var s in MarkdownParser.Spans(text, info.Indent + info.Prefix))
        {
            yield return (line.Offset + s.Start, s.Marker, false);
            yield return (line.Offset + s.Start + s.Length - s.Marker, s.Marker, false);
        }
    }

    public override int GetFirstInterestedOffset(int startOffset)
    {
        var line = CurrentContext.Document.GetLineByOffset(startOffset);
        int best = -1;
        foreach (var m in Markers(line))
            if (m.Offset >= startOffset && (best < 0 || m.Offset < best)) best = m.Offset;
        return best;
    }

    public override VisualLineElement? ConstructElement(int offset)
    {
        var line = CurrentContext.Document.GetLineByOffset(offset);
        foreach (var m in Markers(line))
        {
            if (m.Offset != offset) continue;
            Control shown = m.Bullet
                ? new TextBlock { Text = "•  ", Foreground = Palette.Text, FontSize = 16 }
                : new Border { Width = 0, Height = 1 };
            return new InlineObjectElement(m.Length, shown);
        }
        return null;
    }
}

/// <summary>代码块底色和引用竖线。</summary>
public class BlockBackground(DocumentModel model) : IBackgroundRenderer
{
    public KnownLayer Layer => KnownLayer.Background;

    public void Draw(TextView textView, DrawingContext context)
    {
        if (!textView.VisualLinesValid) return;
        foreach (var visual in textView.VisualLines)
        {
            var info = model.At(visual.FirstDocumentLine.LineNumber);
            double y = visual.VisualTop - textView.VerticalOffset;
            if (info.Kind is LineKind.Code or LineKind.FenceOpen or LineKind.FenceClose)
                context.FillRectangle(Palette.CodeBack, new Rect(0, y, textView.Bounds.Width, visual.Height));
            else if (info.Kind == LineKind.Quote)
                context.FillRectangle(Palette.Accent, new Rect(0, y, 3, visual.Height));
        }
    }
}
