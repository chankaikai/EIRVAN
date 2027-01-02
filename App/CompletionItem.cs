using System;
using Avalonia.Media;
using AvaloniaEdit.CodeCompletion;
using AvaloniaEdit.Document;
using AvaloniaEdit.Editing;
using MdStudio.Core;

namespace MdStudio;

public class CompletionItem(Suggestion s, int rank) : ICompletionData
{
    public IImage? Image => null;
    public string Text => s.Text;
    public object Content => $"{Badge}   {s.Text}";
    public object Description => s.Kind switch
    {
        SymbolKind.Class => "类 / 类型",
        SymbolKind.Function => "当前代码块中的函数",
        SymbolKind.Builtin => "内置 / 常用函数",
        SymbolKind.Keyword => "关键字",
        _ => "当前代码块中的标识符"
    };
    public double Priority => -rank;

    string Badge => s.Kind switch
    {
        SymbolKind.Class => "C",
        SymbolKind.Function or SymbolKind.Builtin => "ƒ",
        SymbolKind.Keyword => "K",
        _ => "v"
    };

    public void Complete(TextArea textArea, ISegment segment, EventArgs e) =>
        textArea.Document.Replace(segment, Text);
}
